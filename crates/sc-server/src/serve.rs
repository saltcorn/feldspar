//! Binding the listener and running the server with graceful shutdown
//! (technical design §16), over TLS where it is configured (§13.5).
//!
//! Two signals matter to a running server: `SIGTERM` (or Ctrl-C) stops it, and
//! `SIGHUP` reloads the catalog and the applications in place without building
//! anything — see [`crate::reload`].
//!
//! The service manager is told when both of those are true: `READY=1` goes out
//! once every listener is bound and accepting, and `STOPPING=1` when the
//! shutdown signal arrives, so a unit may say `Type=notify` and `WatchdogSec`
//! and mean them (see [`crate::systemd`]). Where there is no service manager —
//! every development run, and every platform without one — the notifications are
//! no-ops and this function behaves exactly as it did before.
//!
//! With TLS on there are **two** listeners: the configured bind address, which
//! answers plain HTTP, and the TLS port beside it. What the plain one serves is
//! the admin's choice — a permanent redirect to HTTPS (the default) or the
//! application itself, for a deployment that is also reachable over a private
//! network. Both stop together on the one shutdown signal.

use std::net::SocketAddr;
use std::sync::Arc;

use sc_api::EndpointSet;
use sc_auth::SessionStore;
use sc_error::{Context, Error, Result};

use crate::apps::AppMounts;
use crate::config::ServerConfig;
use crate::handler::HandlerRegistry;
use crate::router::build_router_with_apps;
use crate::systemd::ServiceManager;
use crate::tls::{TlsSettings, graceful_shutdown, https_addr, redirect_router};

/// Build the router, bind the configured address, and serve until a shutdown
/// signal (Ctrl-C or, on Unix, `SIGTERM`) arrives.
///
/// The session store is supplied by the caller so its lifetime (and, later, a
/// shared handle for the handlers) is under the caller's control. `apps` is the
/// live [`AppMounts`] registry the caller has already mounted the stored
/// applications into (see [`mount_all`](crate::mount_all)); the caller keeps a
/// clone of the handle to mount/unmount apps at runtime.
pub async fn serve(
    config: ServerConfig,
    endpoints: EndpointSet,
    handlers: HandlerRegistry,
    sessions: Arc<SessionStore>,
    apps: Arc<AppMounts>,
) -> Result<()> {
    // `SIGHUP` reloads the catalog and the applications in place, building
    // nothing (see `crate::reload`). Installed here beside the shutdown signals
    // because this is the function that owns the process's signal behaviour, and
    // it holds the registry a reload mutates.
    crate::reload::spawn_sighup_reload(apps.clone(), Some(sessions.clone()));
    // What the other processes on this database say changed (TODO-bus B1–B2):
    // sessions ended, configuration, the catalog, workflow wakeups.
    crate::bus::BusListener::new(apps.clone(), sessions.clone()).spawn();
    // Where administrators' sessions run (TODO-security-monitoring SM5). A
    // runner that is not up yet is not a reason to refuse to start: each
    // session says so when it is opened.
    sc_proc::set_runner(config.runner.clone());
    #[cfg(unix)]
    if let sc_proc::Runner::Socket(socket) = &config.runner {
        if let Err(e) = std::os::unix::net::UnixStream::connect(socket) {
            sc_log::log_warn!(
                "feldspar: the session runner at {} is not answering ({e}); terminals and agent commands fail until it is: `systemctl status feldspar-runner`",
                socket.display()
            );
        }
    }
    // Settings → System's uptime, where the kernel cannot say when this started.
    crate::system::started_at();
    // Previews a crashed run left behind go when idle (TODO §7b).
    spawn_preview_sweep(apps.clone());
    // Uploads abandoned for a day go, with their bytes (TODO F2, §2.3).
    crate::uploads::spawn_upload_sweep(apps.clone());
    // Change-log entries sync and history are done with go, and with them the
    // files of rows whose history expired (§14.12).
    crate::change_log_cleanup::spawn_change_log_cleanup(apps.clone());
    crate::llm_usage_cleanup::spawn_llm_usage_cleanup(apps.clone());
    // The marketing link (WA10): shared previews end, old calls go.
    crate::marketing::spawn_marketing(apps.clone());

    // The headless browser of the coding agent and `pdf.render`, and the
    // loopback listener it reaches previews through (TODO §7b), where this
    // host has a browser.
    let browser = serve_browser(&config, &endpoints, &handlers, &sessions, &apps).await?;
    // And `call_api`'s way into the applications, which needs no browser.
    crate::requests::install_app_requests(&config, &endpoints, &handlers, &sessions, &apps)?;
    // An application mounted from here on is served on a subdomain the
    // certificate has to cover, so the mount registry is given the certificate
    // before the first request can arrive (§13.5). Only ACME has anything to
    // order: a pasted certificate covers the names the admin's certificate
    // covers, and is installed only so it can be asked which those are.
    match &config.tls {
        TlsSettings::Acme { certificate, .. } => apps.set_certificate(certificate.clone()),
        // A pasted certificate orders nothing, but the admin UI's move to a
        // subdomain of its own asks whether it names the new host.
        TlsSettings::Custom { certificate, .. } => {
            apps.set_certificate(Arc::new(crate::tls::PastedCertificate::new(certificate)));
        }
        TlsSettings::Off => {}
    }
    // This server's outbox to the others on its database (TODO-bus B5): what
    // is written or published here reaches their pages' subscriptions. One
    // that cannot start leaves a single server's live updates, not a refusal.
    if let Some(catalog) = apps.catalog()
        && catalog.live_outbox().is_none()
        && catalog.bus().is_some()
        && let Err(e) = catalog.install_live_outbox().await
    {
        sc_log::log_warn!("feldspar: live updates are not relayed to the other servers: {e}");
    }
    let app = build_router_with_apps(&endpoints, handlers, sessions, &config, apps)?;

    // The service manager that started this process, if one did. Read here
    // rather than passed in: it is a property of the process's environment, and
    // every caller of `serve` would otherwise have to plumb the same thing.
    let service = ServiceManager::from_env();

    let TlsSettings::Off = &config.tls else {
        let result = serve_with_tls(config, app, service).await;
        sc_agent_builtins::kill_all_processes();
        if let Some(browser) = &browser {
            browser.shutdown();
        }
        return result;
    };

    let listener = tokio::net::TcpListener::bind(config.addr)
        .await
        .with_context(|| format!("binding to {}", config.addr))?;

    // Bound, therefore ready: a connection to the address now completes, so this
    // is the moment `systemctl start` may return and dependent units may run.
    let watchdog = service.spawn_watchdog();
    service.notify_ready(&format!("serving on http://{}", config.addr));

    // Served **with connect info**, so a handler can ask who the peer is. The
    // one that does is the MCP route's loopback check (§13.6), which treats an
    // unknown peer as remote — so without this, `mcp_loopback_only` would refuse
    // the local client it exists to admit.
    let result = match proxy_acceptor(&config) {
        None => axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal(service))
        .await
        .map_err(|e| Error::msg(format!("server error: {e}"))),
        Some(proxy) => serve_plain_proxied(listener, app, proxy, shutdown_signal(service))
            .await
            .map_err(|e| Error::msg(format!("server error: {e}"))),
    };
    if let Some(watchdog) = watchdog {
        watchdog.abort();
    }
    // The coding agents' managed processes stop with the server (TODO 6a.4),
    // and so does their browser.
    sc_agent_builtins::kill_all_processes();
    if let Some(browser) = &browser {
        browser.shutdown();
    }
    result
}

/// Start the headless browser `view_app` and `pdf.render` drive, where this
/// host has one: the one found at boot for the agents, or else the configured
/// or detected one. Installs the PDF renderer on the catalog (TODO-pdf §7.3)
/// and, where there is a base domain and agents, the driver into the agents'
/// view services with the listener it reaches previews through. Returns the
/// driver, so the server can shut the browser down.
///
/// Without a base domain the browser reaches nothing at all: a PDF's HTML is
/// answered by interception, and `view_app` and an application's page are
/// refused naming the setting.
///
/// **The listener is the browser's own**: bound on the loopback address only,
/// on a port the system picks, serving the same routes as the public one. The
/// browser maps every host under the base domain onto it and no other name
/// resolves, so a page cannot reach anything but this server (TODO §7b).
///
/// **It speaks TLS, whatever the public listener does**, with a certificate made
/// here ([`crate::tls::throwaway_certificate`]) that this browser alone is told
/// to accept. Plain HTTP does not work for every domain: Chromium has a built-in
/// list of names it only opens over HTTPS — all of `.app` and `.dev`, and many
/// single domains — and rewrites `http://` to `https://` for them, port kept.
/// (It ignores the list once its build is ten weeks old, so an outdated browser
/// hides the failure.)
#[allow(
    clippy::disallowed_methods,
    reason = "tokio::spawn: a background loop for the life of the process, at no caller's behalf, so it must not inherit the starting task's scope"
)]
pub async fn serve_browser(
    config: &ServerConfig,
    endpoints: &EndpointSet,
    handlers: &HandlerRegistry,
    sessions: &Arc<SessionStore>,
    apps: &Arc<AppMounts>,
) -> Result<Option<Arc<crate::browser::ChromiumDriver>>> {
    let agents = apps.agents();
    let executable = match agents {
        Some(agents) => agents.registry().host().browser.clone(),
        None => crate::browser::detect_browser(config.browser.as_deref()),
    };
    let Ok(executable) = executable else {
        return Ok(None);
    };
    let (base_domain, port, certificate_pin) = match &config.base_domain {
        Some(base_domain) => {
            let (port, pin) = serve_loopback(config, endpoints, handlers, sessions, apps)?;
            (Some(base_domain.clone()), port, pin)
        }
        None => (None, 0, String::new()),
    };
    let driver = Arc::new(crate::browser::ChromiumDriver::new(
        crate::browser::DriverConfig {
            executable,
            sandbox: config.browser_sandbox,
            contexts: config.browser_contexts,
            pdf_renders: config.pdf_renders,
            base_domain: base_domain.clone(),
            port,
            certificate_pin,
        },
        sessions.clone(),
        apps.clone(),
    ));
    if let Some(catalog) = apps.catalog() {
        crate::browser::install_pdf_renderer(catalog, &driver);
    }
    if let (Some(agents), Some(_)) = (agents, &base_domain) {
        agents
            .registry()
            .view_services()
            .set_browser(driver.clone());
        sc_log::log_info!("view_app's browser reaches previews through 127.0.0.1:{port}");
    }
    Ok(Some(driver))
}

/// The browser's loopback listener, serving this server's routes over TLS:
/// its port, and the pin of its certificate.
#[allow(
    clippy::disallowed_methods,
    reason = "tokio::spawn: a background loop for the life of the process, at no caller's behalf, so it must not inherit the starting task's scope"
)]
fn serve_loopback(
    config: &ServerConfig,
    endpoints: &EndpointSet,
    handlers: &HandlerRegistry,
    sessions: &Arc<SessionStore>,
    apps: &Arc<AppMounts>,
) -> Result<(u16, String)> {
    let loopback = ServerConfig {
        // The scheme pages are reached by here, for cookies and absolute links.
        secure_cookies: true,
        ..config.clone()
    };
    let (certificate, certificate_pin) = crate::tls::throwaway_certificate()?;
    let router = build_router_with_apps(
        endpoints,
        handlers.clone(),
        sessions.clone(),
        &loopback,
        apps.clone(),
    )?;
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .context("binding the browser's loopback listener")?;
    let port = listener
        .local_addr()
        .context("reading the browser's loopback listener's address")?
        .port();
    tokio::spawn(async move {
        let served = crate::tls::serve_https_with(
            listener,
            router,
            certificate,
            axum_server::Handle::new(),
            None,
        )
        .await;
        if let Err(e) = served {
            sc_log::log_error!("the browser's loopback listener stopped: {e}");
        }
    });
    Ok((port, certificate_pin))
}

/// Serve `app` over both listeners: TLS on the configured HTTPS port, and plain
/// HTTP on the bind address.
///
/// Both are bound **before** either serves, so a port that cannot be had — 443
/// without the capability to bind it is the usual one — is an error at startup
/// naming the address, rather than a server that is up on one protocol and
/// silently missing on the other.
#[allow(
    clippy::disallowed_methods,
    reason = "tokio::spawn: a background loop for the life of the process, at no caller's behalf, so it must not inherit the starting task's scope"
)]
async fn serve_with_tls(
    config: ServerConfig,
    app: axum::Router,
    service: ServiceManager,
) -> Result<()> {
    let port = config
        .tls
        .port()
        .ok_or_else(|| Error::config("TLS is enabled but has no port"))?;
    let tls_addr = https_addr(config.addr, port);

    let tls_listener = std::net::TcpListener::bind(tls_addr)
        .with_context(|| format!("binding the TLS listener to {tls_addr}"))?;
    let http_listener = tokio::net::TcpListener::bind(config.addr)
        .await
        .with_context(|| format!("binding to {}", config.addr))?;

    // What the plain-HTTP port answers with. A redirect is the default (an IDE
    // terminal's MCP traffic from this machine is still served); serving the
    // application there too is the deployment that is reachable both ways on
    // purpose.
    // The redirect goes where browsers reach HTTPS, which behind a port
    // forward is not the port bound here.
    let http_app = if config.tls.redirect_http() {
        redirect_router(config.public_https_port.unwrap_or(port), app.clone())
    } else {
        app.clone()
    };

    let handle = axum_server::Handle::new();
    // One signal, both servers: the TLS server stops through its handle and the
    // plain one through this channel, so a `SIGTERM` does not leave half the
    // process listening.
    let (stop_http, http_stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn({
        let handle = handle.clone();
        let service = service.clone();
        async move {
            shutdown_signal(service).await;
            let _ = stop_http.send(());
            graceful_shutdown(&handle);
        }
    });

    eprintln!("feldspar: serving TLS on https://{tls_addr}");
    // Both listeners are bound by now — the TLS one synchronously above, the
    // plain one just after it — so readiness is not a claim about the TLS
    // handshake (whose certificate may still be being ordered from an ACME CA)
    // but about the ports, which is what a dependent unit waits on.
    let watchdog = service.spawn_watchdog();
    service.notify_ready(&format!(
        "serving TLS on https://{tls_addr} and http://{}",
        config.addr
    ));
    let proxy = proxy_acceptor(&config);
    let http = tokio::spawn({
        let proxy = proxy.clone();
        async move {
            let stopped = async move {
                let _ = http_stopped.await;
            };
            match proxy {
                None => axum::serve(
                    http_listener,
                    http_app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(stopped)
                .await
                .map_err(|e| Error::msg(format!("{e}"))),
                Some(proxy) => serve_plain_proxied(http_listener, http_app, proxy, stopped).await,
            }
        }
    });

    let tls_result =
        crate::tls::serve_https_proxied(tls_listener, app, &config.tls, handle, proxy).await;
    if let Some(watchdog) = watchdog {
        watchdog.abort();
    }
    // The plain listener is awaited whichever way the TLS one ended, so its
    // error is reported rather than dropped with the task.
    match http.await {
        Ok(Ok(())) => tls_result,
        Ok(Err(e)) => {
            tls_result?;
            Err(Error::msg(format!("server error: {e}")))
        }
        Err(e) => {
            tls_result?;
            Err(Error::msg(format!("the HTTP listener panicked: {e}")))
        }
    }
}

/// The PROXY protocol acceptor `config` asks for, if any.
fn proxy_acceptor(config: &ServerConfig) -> Option<crate::proxy_protocol::ProxyAcceptor> {
    crate::proxy_protocol::ProxyAcceptor::new(config.proxy_protocol, config.trusted_proxies.clone())
}

/// Serve plain HTTP on `listener`, reading a PROXY protocol header first on
/// each connection, until `stop` resolves. Through `axum_server` rather than
/// `axum::serve`, which has no seam before HTTP; the drain on stop is the same
/// graceful one the TLS listener gets.
#[allow(
    clippy::disallowed_methods,
    reason = "tokio::spawn: the stop watcher lives as long as this listener and acts for no request"
)]
pub(crate) async fn serve_plain_proxied(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    proxy: crate::proxy_protocol::ProxyAcceptor,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let listener = listener
        .into_std()
        .map_err(|e| Error::msg(format!("preparing the listener: {e}")))?;
    let handle = axum_server::Handle::new();
    let watcher = tokio::spawn({
        let handle = handle.clone();
        async move {
            stop.await;
            crate::tls::graceful_shutdown(&handle);
        }
    });
    let served = axum_server::from_tcp(listener)
        .map_err(|e| Error::msg(format!("serving: {e}")))?
        .acceptor(proxy)
        .handle(handle)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .map_err(|e| Error::msg(e.to_string()));
    watcher.abort();
    served
}

/// Resolve when the process is asked to stop: Ctrl-C on every platform, plus
/// `SIGTERM` on Unix (the signal an orchestrator sends).
///
/// The service manager is told before this resolves, so the unit shows
/// `deactivating` for the length of the graceful drain that follows rather than
/// looking hung — and so a `WatchdogSec` unit is not restarted for the drain.
async fn shutdown_signal(service: ServiceManager) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            // If the handler can't be installed, fall back to Ctrl-C only.
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }

    service.notify_stopping("draining in-flight requests");
}

/// Sweep idle previews once a minute, for the life of the process.
/// Supervised ([`sc_catalog::supervise`]): a sweep that panics is logged and
/// the loop starts again.
fn spawn_preview_sweep(apps: Arc<AppMounts>) {
    sc_catalog::supervise("the preview sweep", move || {
        let apps = Arc::clone(&apps);
        async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tick.tick().await;
                for label in apps.sweep_previews(std::time::Instant::now()) {
                    sc_log::log_info!("unmounted the idle preview `{label}`");
                }
            }
        }
    });
}
