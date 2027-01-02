//! Router assembly and endpoint dispatch (technical design §13.1, §16).
//!
//! [`build_router`] turns an [`EndpointSet`] into an axum [`Router`]. Rather than
//! registering one axum route per endpoint, all routes — the compile-time admin
//! API and any runtime-registered application routes — are dispatched through a
//! single [`matchit`] router built from the endpoint values, exactly the "routes
//! need not be known at compile time" machinery the design calls for. A request
//! is matched to an endpoint, its [`AuthRequirement`] is enforced against the
//! session, and its handler is resolved from the [`HandlerRegistry`]; anything
//! that isn't an API route falls through to the static `ui/admin` bundle (via
//! `tower-http`'s [`ServeDir`]) or the minimal bootstrap document — except under
//! [`IDE_PREFIX`], which is the file-store IDE's own bundle, served admin-only and
//! under its own Content-Security-Policy (design §12.1).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::Cookie;
use sc_api::{
    ApiRequest, AuthRequirement, Endpoint, EndpointSet, HandlerRef, Method as ApiMethod,
    SessionAction,
};
use sc_app::AppRequest;
use sc_auth::{SessionStore, User};
use sc_error::{Error, ErrorKind, Repr, Result};
use sc_i18n::t;
use serde_json::Value;
use tower::ServiceExt;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate};
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::admin_session::{AdminSession, Caller, Who};
use crate::apps::{AppMounts, MountedApp, local_network_domain, subdomain_in};
use crate::chat::agent_chat_upgrade;
use crate::config::ServerConfig;
use crate::fit_progress::fit_progress_upgrade;
use crate::handler::{HandlerCtx, HandlerRegistry, HandlerResponse};
use crate::lsp::{ServerSlots, language_server_upgrade, server_slots};
use crate::observe::stream_observe_upgrade;
use crate::security::{
    ANALYTICS_CONTENT_SECURITY_POLICY, AnonymousCaller, CONTENT_SECURITY_POLICY, CsrfPolicy,
    GUEST_COOKIE, IDE_CONTENT_SECURITY_POLICY, PREVIEW_COOKIE, SESSION_COOKIE,
    admin_content_security_policy, build_cookie, csrf_middleware, is_native_client,
    upgrade_origin_allowed, upgrade_origin_refused,
};
use crate::terminal::{
    SessionTokens, TerminalHost, TerminalQuery, TerminalSlots, loopback_origin, terminal_slots,
    terminal_upgrade,
};
use sc_api::auth::CSRF_HEADER;
use sc_backup::{BACKUP_CREATE_ROUTE, BACKUP_UPLOAD_ROUTE};

/// A WebSocket upgrade, **if this request is one** — the extractor the fallback
/// needs and axum does not provide (TODO "Streams" §10, task 8.2).
///
/// An application's routes are not axum routes: every one of them arrives at
/// the single [`dispatch`] fallback, because an app's paths are its own and
/// change while the server runs. An upgrade therefore has to be taken there,
/// and `WebSocketUpgrade` rejects a request that is not one rather than
/// answering `None` (it has no `OptionalFromRequestParts` impl). So this wraps
/// it: extracted from the parts, *before* the body is read, which is the one
/// ordering rule an upgrade has.
pub(crate) struct MaybeUpgrade(Option<axum::extract::ws::WebSocketUpgrade>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for MaybeUpgrade {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> std::result::Result<MaybeUpgrade, Self::Rejection> {
        Ok(MaybeUpgrade(
            axum::extract::ws::WebSocketUpgrade::from_request_parts(parts, state)
                .await
                .ok(),
        ))
    }
}

/// The document served for a navigation when there is **no admin bundle to
/// serve** — no `--static-dir`, or a directory with no `index.html` in it.
///
/// It links no assets, and that is the whole point of it. The bundle's entry
/// points carry a content hash in their names (see `ui/admin/vite.config.ts`),
/// so this constant *cannot* name them; a document that guessed would be served
/// for the guessed path too, and the browser would report a module with a
/// `text/html` MIME type — the blank page with a puzzling console error that
/// this says out loud instead. No inline script or style, so the strict CSP
/// holds here as it does everywhere else.
pub const BOOTSTRAP_HTML: &str = "<!doctype html>\n\
<html lang=\"en\">\n\
<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>Saltcorn</title>\n\
</head>\n\
<body>\n\
<div id=\"root\"></div>\n\
<p>The Saltcorn admin UI is not built. Run <code>npm ci &amp;&amp; npm run build</code>\n\
in <code>ui/admin</code>, and start the server with <code>--static-dir</code> pointing\n\
at <code>ui/admin/dist</code> (or rebuild <code>sc-cli</code>, which does both).</p>\n\
</body>\n\
</html>\n";

/// `Cache-Control` for a file whose name carries a content hash: a year, and
/// never revalidated. Changing the file changes its name, so a stale copy of
/// this exact URL cannot exist.
const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// `Cache-Control` for everything else a bundle holds — above all the document,
/// which keeps its URL across every rebuild and is what names the hashed assets.
/// `no-cache` is "revalidate", not "do not store": the browser still gets its
/// 304s, but it can never show yesterday's document (and so yesterday's app)
/// without asking.
const REVALIDATE_CACHE_CONTROL: &str = "no-cache";

/// Whether a bundle-relative path is one of Vite's content-hashed outputs.
///
/// Everything the build emits apart from `index.html` lands in `assets/` with a
/// hash in its name, so the prefix is the test.
fn is_hashed_asset(path: &str) -> bool {
    path.starts_with("/assets/")
}

/// The path prefix the file-store IDE is served under (design §12.1).
pub const IDE_PREFIX: &str = "/ide";

/// The route prefix the Analytics UI's bundle is served under (analytics TODO
/// A1.14): admin-only, under its own CSP, like the IDE.
pub const ANALYTICS_PREFIX: &str = "/analytics";

/// Shared server state threaded through dispatch.
#[derive(Clone)]
pub(crate) struct AppState {
    /// Path pattern → the endpoints registered at that path (one per method).
    routes: Arc<matchit::Router<Vec<Endpoint>>>,
    /// Name → handler resolution for `HandlerRef::Named`.
    handlers: Arc<HandlerRegistry>,
    /// The session store backing login/logout and per-request auth.
    pub(crate) sessions: Arc<SessionStore>,
    /// Directory holding the built `ui/ide` bundle, if configured.
    ide_dir: Option<Arc<PathBuf>>,
    /// Directory holding the built `ui/analytics` bundle, if configured.
    analytics_dir: Option<Arc<PathBuf>>,
    /// Directory holding the built `ui/admin` bundle, if configured.
    static_dir: Option<Arc<PathBuf>>,
    /// Directory holding the built `ui/builder` bundle, if configured.
    builder_dir: Option<Arc<PathBuf>>,
    /// Whether to set `Secure` on the session cookie.
    pub(crate) secure_cookies: bool,
    /// The applications served on their own subdomains, if any.
    ///
    /// `pub(crate)` because it is also where the catalog and the trigger
    /// dispatcher live, which the MCP route needs (§13.6).
    pub(crate) apps: Arc<AppMounts>,
    /// The domain apps are served under; `None` disables app routing.
    pub(crate) base_domain: Option<Arc<String>>,
    /// How many more language servers the IDE may start (design §12.1).
    lsp_slots: ServerSlots,
    /// The language server the IDE runs ([`ServerConfig::language_server`]).
    language_server: Arc<std::path::PathBuf>,
    /// How many more terminals the IDE may open (design §12.1).
    terminal_slots: TerminalSlots,
    /// The MCP credentials of the open terminals, which the MCP route accepts
    /// beside the token table (§12.1).
    pub(crate) terminal_tokens: SessionTokens,
    /// The loopback URL a terminal's Claude Code uses to reach this server
    /// (`http://127.0.0.1:<port>`), or the reason there is none.
    terminal_origin: Arc<std::result::Result<String, String>>,
    /// The tier-2 MCP tools: one per endpoint tagged
    /// [`Endpoint::mcp`](sc_api::Endpoint::mcp), built once here because
    /// dispatching one needs the handler registry (§13.6).
    ///
    /// Built even when the MCP server is switched off, and that costs nothing:
    /// it is a projection of values already in memory, and the switch is read
    /// per request rather than at boot precisely so that turning it on is a save
    /// rather than a restart.
    pub(crate) mcp_endpoint_tools: Arc<Vec<Arc<dyn sc_api::mcp::AdminTool>>>,
    /// The largest body read into memory (`--max-request-body`, TODO F2.5).
    pub(crate) max_request_body: usize,
    /// The largest upload (`--max-upload-bytes`): the admin file manager's and
    /// the backup upload's ceiling, and the cap on every upload slot's own.
    pub(crate) max_upload_bytes: u64,
    /// The proxies whose `X-Forwarded-For` is believed (`--trusted-proxies`,
    /// TODO F4.2).
    pub(crate) trusted_proxies: Arc<sc_ratelimit::TrustedProxies>,
}

/// Build the axum router for an endpoint set, serving no applications.
///
/// Fails only if the endpoint paths cannot be assembled into a [`matchit`]
/// router (a duplicate/conflicting route pattern — a registration bug).
///
/// The [`AppMounts`] this builds with carries **no catalog**, so the router it
/// returns serves no administration MCP surface — `/mcp` answers `404`, which is
/// the same answer the switch being off gives (§13.6). A server that wants one
/// calls [`build_router_with_apps`] with mounts that hold the catalog, which is
/// what [`serve`](crate::serve) does.
pub fn build_router(
    endpoints: &EndpointSet,
    handlers: HandlerRegistry,
    sessions: Arc<SessionStore>,
    config: &ServerConfig,
) -> Result<Router> {
    build_router_with_apps(
        endpoints,
        handlers,
        sessions,
        config,
        Arc::new(AppMounts::none()),
    )
}

/// Build the axum router, also serving `apps` on their own subdomains
/// (design §13.2).
///
/// A request is routed to an app by its `Host`: `blog.<base_domain>` reaches the
/// app whose subdomain is `blog`. Anything else — the base domain, an unknown
/// subdomain, or any host when no base domain is configured — is the admin, so
/// mounting an app cannot take the admin away from an operator.
///
/// `apps` is a **shared, live** [`AppMounts`] handle (design §13.2): the caller
/// keeps a clone to mount/unmount apps at runtime, and this router resolves each
/// request against the registry's current contents — an app mounted after the
/// router was built serves immediately, with no restart.
#[allow(clippy::too_many_lines)]
pub fn build_router_with_apps(
    endpoints: &EndpointSet,
    handlers: HandlerRegistry,
    sessions: Arc<SessionStore>,
    config: &ServerConfig,
    apps: Arc<AppMounts>,
) -> Result<Router> {
    if !apps.is_empty() && config.base_domain.is_none() {
        return Err(Error::config(format!(
            "applications are mounted ({}) but no --base-domain is set, so no request \
             could ever reach them",
            apps.subdomains().join(", ")
        )));
    }
    if !apps.is_empty() && apps.catalog().is_none() {
        return Err(Error::config(
            "applications are mounted but no catalog was given for their APIs to run against",
        ));
    }

    // A sign-out on this node closes that session's live sockets at once
    // rather than at their next re-check (TODO.md "Live updates" §3 rule 6).
    // Weakly held: the hub lives as long as the registry does.
    let live_listener: Arc<dyn sc_auth::SessionListener> = apps.live().hub().clone();
    sessions.add_listener(Arc::downgrade(&live_listener));
    // The hub's other two seams (TODO.md "Live updates" L2): Saltcorn's own
    // publishers reach it through the catalog's live host — the `publish`
    // action, `live.publish` in a code body — and it hears the writes that
    // could change a row topic's access through the catalog's write seam,
    // beside the trigger dispatcher rather than instead of it.
    if let Some(catalog) = apps.catalog() {
        let hub = apps.live().hub().clone();
        if let Some(streams) = apps.streams() {
            hub.set_streams(streams.supervisor().clone());
        }
        // `live.document` in a code body loads and persists through it (L5.5).
        hub.set_catalog(catalog);
        // What is written or published on the other servers (TODO-bus B5.2).
        hub.set_outbox(catalog.live_outbox());
        catalog.set_live_host(hub.clone() as Arc<dyn sc_expr::LiveHost>)?;
        catalog.add_table_events(
            sc_catalog::LIVE_EVENTS,
            hub as Arc<dyn sc_catalog::TableEvents>,
        )?;
    }

    // The terminal route and the applications list's "Build with Claude" both
    // ask the registry, so there is one answer to "which Claude Code".
    if let Some(program) = &config.claude_cli {
        apps.set_claude_cli(program.clone());
    }

    let routes = Arc::new(build_matchit(endpoints)?);
    let mut handlers = handlers;
    crate::builder::register_status_handler(&mut handlers, config.builder_dir.clone());
    // An admin endpoint's handler takes admin authority, and an Analytics
    // application's endpoints are served by Analytics handlers: refused here,
    // before anything is served, rather than found by a request (Q2.4).
    handlers.check_gates(endpoints)?;
    crate::analytics_app::check_app_gates(&handlers)?;
    let handlers = Arc::new(handlers);
    let mcp_endpoint_tools = Arc::new(crate::mcp::endpoint_tools(endpoints, &handlers));
    // The administrative tools create applications and file stores through
    // these same handlers (§13.6), so the router that serves them installs them.
    if let Some(catalog) = apps.catalog() {
        crate::mcp::AdminHandlers::install(catalog, &apps)?;
        // So `describe_applications` and `update_application` can say what an
        // upload slot really takes.
        sc_app::set_upload_ceiling(catalog, config.max_upload_bytes);
    }
    let state = AppState {
        routes,
        handlers,
        sessions,
        static_dir: config.static_dir.clone().map(Arc::new),
        ide_dir: config.ide_dir.clone().map(Arc::new),
        analytics_dir: config.analytics_dir.clone().map(Arc::new),
        builder_dir: config.builder_dir.clone().map(Arc::new),
        secure_cookies: config.secure_cookies,
        apps,
        base_domain: config.base_domain.clone().map(Arc::new),
        lsp_slots: server_slots(),
        language_server: Arc::new(
            config
                .language_server
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from(crate::lsp::SERVER_BIN)),
        ),
        terminal_slots: terminal_slots(),
        terminal_tokens: SessionTokens::default(),
        terminal_origin: Arc::new(loopback_origin(config.addr)),
        mcp_endpoint_tools,
        max_request_body: config.max_request_body,
        max_upload_bytes: config.max_upload_bytes,
        trusted_proxies: Arc::new(config.trusted_proxies.clone()),
    };
    // The code body's file bounds are process-wide, like the code workers:
    // every `fs` a run is handed starts from them (TODO F2.8).
    sc_api::code_host::set_file_limits(config.code_max_file_bytes, config.code_max_copy_bytes);

    // Every route outside the typed endpoint set, each with how it
    // authenticates, is in `crate::raw_routes` (H6.1): this mounts exactly
    // those, and a test holds the list to a pinned copy.
    let logging = crate::logging::RequestLogging {
        trusted_proxies: Arc::new(config.trusted_proxies.clone()),
        access_log: config.access_log,
    };
    let app = crate::raw_routes::mount(Router::new())
        .fallback(dispatch)
        // Explicit rather than axum's implicit 2 MiB (TODO F2.5): every `Bytes`
        // extractor above reads at most `--max-request-body`. The fallback reads
        // its body itself, under the same limit, because an application's upload
        // slot must stream past it (`crate::uploads`).
        .layer(axum::extract::DefaultBodyLimit::max(
            config.max_request_body,
        ))
        .with_state(state.clone())
        // The panic boundary (security review 2026-11 F-3, TODO-type-hardening
        // H5.2): a handler that panics is answered with a 500 — the standard
        // `{error}` body, with every header below — rather than a connection
        // reset, and the panic hook has logged where. Innermost, so the
        // changeset and the request log around it see the answer.
        .layer(tower_http::catch_panic::CatchPanicLayer::custom(
            panic_response,
        ))
        // Every request is one changeset (§14.12): what it writes, and what the
        // triggers its writes fire write, is one action to read back or undo.
        .layer(axum::middleware::from_fn(request_changeset))
        // A checklist run's browser names its run: what the request sends is
        // kept on the run's outbox instead (TODO-checklists C4.1).
        .layer(axum::middleware::from_fn(request_outbox))
        // CSRF runs outside dispatch so it guards every route and can mint the
        // double-submit cookie on the way out. It asks the live app registry
        // whether a failing request is for an endpoint open to the public role,
        // which it lets through as an anonymous caller.
        .layer(axum::middleware::from_fn_with_state(
            CsrfPolicy {
                secure: config.secure_cookies,
                open_to_public: Arc::new(move |request| open_to_public(&state, request)),
            },
            csrf_middleware,
        ))
        // Strict security headers on every response (design §16). CSP is
        // `if_not_present`, not `overriding`: an application carries its own
        // `CspPolicy` (§13.2) and sets it on its own responses, and this must not
        // replace it. Everything that does not set one — the whole admin surface —
        // still gets the strict default.
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            // Computed rather than static because one directive depends on the
            // base domain: the applications this admin may frame beside a
            // builder agent's chat (`admin_content_security_policy`). A header
            // that will not parse is not a reason to serve none, so the strict
            // policy is the fallback.
            HeaderValue::from_str(&admin_content_security_policy(
                config.base_domain.as_deref(),
            ))
            .unwrap_or_else(|_| HeaderValue::from_static(CONTENT_SECURITY_POLICY)),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        // `if_not_present`, like CSP: one document states its own. The builder's
        // is `same-origin`, because its canvas's image requests must say which
        // application they are for (`builder::redirect_file`).
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        // Compression for every client that asks for it with `Accept-Encoding`:
        // brotli or gzip. tower-http's default predicate already leaves alone
        // Server-Sent Events (a compressor would hold events back until its
        // buffer filled), images, gRPC and bodies under 32 bytes, and the layer
        // skips any response that is already encoded or answers a range. Zip
        // archives (backups, exports) are left alone too: they are compressed
        // already, so a second pass costs CPU and saves nothing. The reason this
        // is here at all is an application's first load: a JSON snapshot of
        // its content, sent uncompressed over a slow mobile connection, took
        // over a minute.
        .layer(
            CompressionLayer::new()
                .no_deflate()
                .no_zstd()
                .compress_when(
                    DefaultPredicate::new().and(NotForContentType::const_new("application/zip")),
                ),
        )
        // Request logging goes on **last**, which in axum is outermost: it
        // therefore sees every request — including the ones that never reach
        // `dispatch` (uploads, backups, the WebSocket upgrades, an application's
        // own routes) — and reports the status the client actually got, after
        // CSRF and the header layers have had their say. What it prints is the
        // stored log verbosity (Settings → Development): nothing below Info,
        // one line per request at Info (`sc_log::Verbosity`).
        // axum answers an oversize `Bytes` body with a plain-text 413; every
        // other refusal this server makes is `{error}` JSON, and a client should
        // not need a second parser for this one.
        .layer(axum::middleware::from_fn(json_payload_too_large))
        // Outside everything that reads `Host` — routing, CSRF, the handlers
        // that build links from it — and inside logging, so a refusal is logged.
        .layer(axum::middleware::from_fn(
            crate::security::host_header_guard,
        ))
        .layer(axum::middleware::from_fn(move |req, next| {
            crate::logging::log_requests_with(logging.clone(), req, next)
        }));

    Ok(app)
}

/// The answer to a request whose handler panicked: a 500 in the shape of every
/// other error. What the panic said is logged, not sent — it is a bug's
/// message, written for whoever fixes it.
fn panic_response(panic: Box<dyn std::any::Any + Send + 'static>) -> Response {
    sc_log::log_error!(
        "feldspar: a request handler panicked ({}); answered 500",
        sc_log::panic_message(panic.as_ref())
    );
    json_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the server hit a bug answering this request; it has been logged",
    )
}

/// Run the request inside a changeset of its own (§14.12), keyed to its
/// session cookie when it carries one.
///
/// Minted here rather than where the caller is known because a request has
/// many ways to learn its caller and one way in. The cookie is not checked
/// here: a changeset records its session only for a writer with a user, and a
/// cookie that names no live session has none. Minting costs nothing that is
/// kept: the `_fd_changesets` row is written with the first recorded change.
async fn request_changeset(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let session = CookieJar::from_headers(request.headers())
        .get(SESSION_COOKIE)
        .map(|cookie| sc_auth::changeset_session_key(cookie.value()));
    let changeset =
        sc_catalog::Changeset::new(sc_catalog::ChangesetSource::Request).session(session);
    sc_catalog::changeset::scope(Arc::new(changeset), next.run(request)).await
}

/// Run a request whose [`CHECK_RUN_COOKIE`](sc_catalog::outbox::CHECK_RUN_COOKIE)
/// names an **open** checklist run on behalf of that run, so the mail, the
/// webhooks and the payment calls it causes go to the run's outbox. A cookie
/// naming anything else is ignored: it only ever withholds, and only while the
/// run it names is running.
async fn request_outbox(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let outbox = CookieJar::from_headers(request.headers())
        .get(sc_catalog::outbox::CHECK_RUN_COOKIE)
        .and_then(|cookie| cookie.value().parse::<uuid::Uuid>().ok())
        .and_then(sc_catalog::outbox::open_run);
    sc_catalog::outbox::scope_if(outbox, next.run(request)).await
}

/// The `413` every body over a limit gets, as `{error}` JSON.
fn too_large(limit: impl std::fmt::Display, flag: &str) -> Response {
    json_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("the request body is over this server's {limit} byte limit ({flag})"),
    )
}

/// Rewrite axum's own plain-text `413` (a `Bytes` extractor over the
/// [`DefaultBodyLimit`](axum::extract::DefaultBodyLimit)) as the JSON one.
async fn json_payload_too_large(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let response = next.run(request).await;
    let plain = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|ct| ct.starts_with("text/plain"));
    if response.status() == StatusCode::PAYLOAD_TOO_LARGE && plain {
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the request body is over this server's limit (--max-request-body)",
        );
    }
    response
}

/// Read a whole body into memory, refusing it — as soon as it passes `limit`,
/// without reading the rest — with the JSON `413`.
pub(crate) async fn read_body(
    body: Body,
    limit: u64,
    flag: &str,
) -> std::result::Result<Bytes, Box<Response>> {
    use futures::StreamExt;
    let mut stream = body.into_data_stream();
    let mut out = bytes::BytesMut::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            Box::new(json_error(
                StatusCode::BAD_REQUEST,
                format!("could not read the request body: {e}"),
            ))
        })?;
        if (out.len() + chunk.len()) as u64 > limit {
            return Err(Box::new(too_large(limit, flag)));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out.freeze())
}

/// Stream a request body into a spool file ([`sc_backup::SpoolFile`]),
/// refusing it once it passes `limit` bytes — [`read_body`] for a body that is
/// a file and may be larger than is sensible to hold in memory: an uploaded
/// backup. The file is deleted if anything goes wrong on the way, by its guard.
pub(crate) async fn spool_body(
    body: Body,
    limit: u64,
    flag: &str,
) -> std::result::Result<sc_backup::SpoolFile, Box<Response>> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;
    let failed = |e: String| {
        Box::new(json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("could not keep the upload: {e}"),
        ))
    };
    let spool = sc_backup::SpoolFile::new("upload");
    let file = spool.create().map_err(|e| failed(e.to_string()))?;
    let mut file = tokio::fs::File::from_std(file);
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            Box::new(json_error(
                StatusCode::BAD_REQUEST,
                format!("could not read the request body: {e}"),
            ))
        })?;
        total += chunk.len() as u64;
        if total > limit {
            return Err(Box::new(too_large(limit, flag)));
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| failed(e.to_string()))?;
    }
    file.shutdown().await.map_err(|e| failed(e.to_string()))?;
    Ok(spool)
}

/// The operational health check. Always `200 {"status":"ok"}`; reaching it at
/// all is the signal that the server booted and is accepting requests.
pub(crate) async fn health() -> Response {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" }))).into_response()
}

/// How long `/health/ready` waits for the database before saying it is
/// unreachable.
const READY_DATABASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Readiness (TODO-security-monitoring SM8.2): `/health` and the database.
/// `200 {"status":"ok"}` when the primary database answers within
/// [`READY_DATABASE_TIMEOUT`], `503 {"status":"unavailable"}` when it does not.
/// The details (Feldspar's version, the database's, how long it took to
/// answer) are given only to a caller on this host (its address after the
/// trusted proxies) or to an administrator, so a stranger is not told which
/// release to aim at.
pub(crate) async fn health_ready(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    jar: CookieJar,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    let started = std::time::Instant::now();
    let database = match state.apps.catalog() {
        None => Ok(None),
        Some(catalog) => {
            let driver = catalog.primary(sc_catalog::Unchecked::system(
                "/health/ready: is the database answering",
            ));
            match tokio::time::timeout(READY_DATABASE_TIMEOUT, driver.server_version()).await {
                Ok(Ok(version)) => Ok(Some(format!("{} {}", version.product, version.version))),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err(format!(
                    "no answer within {}s",
                    READY_DATABASE_TIMEOUT.as_secs()
                )),
            }
        }
    };
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let ready = database.is_ok();
    let mut body = serde_json::json!({ "status": if ready { "ok" } else { "unavailable" } });
    let local =
        request_client_ip(&state, peer.map(|p| p.0.0), &headers).is_some_and(|ip| ip.is_loopback());
    let details = local
        || crate::admin_session::AdminSession::of_request(&state, &headers, &jar)
            .await
            .is_ok();
    if details {
        body["version"] = serde_json::Value::from(crate::system::VERSION);
        body["database"] = match &database {
            Ok(Some(version)) => serde_json::json!({
                "status": "ok", "version": version, "elapsed_ms": elapsed_ms,
            }),
            Ok(None) => serde_json::json!({ "status": "none" }),
            Err(e) => serde_json::json!({ "status": "unreachable", "error": e }),
        };
        // The message bus (TODO-bus B0.4): which driver, whether it is
        // connected, when it last delivered.
        if let Some(catalog) = state.apps.catalog()
            && let Some(bus) = catalog.bus()
        {
            body["bus"] = serde_json::to_value(bus.status()).unwrap_or_default();
            // The other live servers, with their buses (TODO-bus B6.2): one on
            // a different setting is heard late, or not at all.
            if let Some(outbox) = catalog.live_outbox() {
                body["bus"]["others"] = serde_json::to_value(outbox.others()).unwrap_or_default();
            }
        }
    }
    if let Err(e) = &database {
        sc_log::log_warn!("/health/ready: the database is unreachable: {e}");
    }
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// Stream a request body straight into a file store (see the route's comment for
/// why this lives outside the typed endpoint set).
///
/// The store and destination come from the URL rather than a JSON body, because
/// there is no JSON body — the body *is* the file. `{*path}` is a greedy capture,
/// so a nested destination like `assets/img/logo.png` arrives whole.
///
/// The work itself is done by the `uploadFile` handler in the registry, not here.
/// That is deliberate: the handler already closes over the catalog and applies
/// the same access rule as every other file operation, so routing around the
/// `EndpointSet` does not also mean routing around the access model. All this
/// function adds is the plumbing dispatch would otherwise have done — session
/// lookup, the admin check, and reading the body.
pub(crate) async fn upload(
    State(state): State<AppState>,
    admin: AdminSession,
    jar: CookieJar,
    AxumPath((store_name, path)): AxumPath<(String, String)>,
    body: axum::body::Body,
) -> Response {
    let session_token = Some(admin.token().to_owned());

    let Some(handler) = state.handlers.get("uploadFile").cloned() else {
        return json_error(
            StatusCode::NOT_FOUND,
            "this server has no file-upload handler registered",
        );
    };

    // Bounded rather than unbounded: the cap is what keeps a single request from
    // exhausting memory. An application's upload slots stream to disk instead
    // (`crate::uploads`); this is already far above what base64-in-JSON could
    // carry.
    let bytes = match read_body(body, state.max_upload_bytes, "--max-upload-bytes").await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };

    // Kept for the `error` event, which needs to say where it happened and to
    // whom; the originals move into the handler's context below.
    let (store_for_event, path_for_event) = (store_name.clone(), path.clone());
    let caller = Some(admin.user().clone().into_user());
    let ctx = HandlerCtx {
        raw_body: Some(bytes),
        raw_file: None,
        analytics_app: None,
        client_ip: None,
        path_params: HashMap::from([("store".to_owned(), store_name), ("path".to_owned(), path)]),
        query: Vec::new(),
        body: serde_json::Value::Null,
        who: Caller::Admin(admin.into()),
        // A route outside the endpoint set that serves bytes, not prose: the
        // installation default is the honest answer, and nothing here renders a
        // message for a person to read.
        locale: sc_i18n::active().default_locale().clone(),
    };
    match handler(ctx).await {
        // No `SessionClient::of` the request: this handler never starts or ends
        // a session, which is all the client matters for (`apply_session`).
        Ok(resp) => {
            apply_response(&state, jar, session_token, SessionClient::default(), resp).await
        }
        Err(e) => {
            error_out(
                &state,
                &e,
                Audience::Admin,
                "POST",
                &format!("/upload/{store_for_event}/{path_for_event}"),
                caller.as_ref(),
            )
            .await
        }
    }
}

/// Serve one store file as a download (`GET /download/{store}/{*path}`), behind
/// the same session lookup and admin check as the typed endpoints.
pub(crate) async fn download(
    State(state): State<AppState>,
    admin: AdminSession,
    jar: CookieJar,
    method: axum::http::Method,
    uri: Uri,
    headers: axum::http::HeaderMap,
    AxumPath((store_name, path)): AxumPath<(String, String)>,
) -> Response {
    let session_token = Some(admin.token().to_owned());
    let Some(handler) = state.handlers.get("downloadFile").cloned() else {
        return json_error(
            StatusCode::NOT_FOUND,
            "this server has no file-download handler registered",
        );
    };
    let route = format!("/download/{store_name}/{path}");
    let caller = Some(admin.user().clone().into_user());
    let ctx = HandlerCtx {
        raw_body: None,
        raw_file: None,
        analytics_app: None,
        client_ip: None,
        path_params: HashMap::from([("store".to_owned(), store_name), ("path".to_owned(), path)]),
        query: Vec::new(),
        body: serde_json::Value::Null,
        who: Caller::Admin(admin.into()),
        // As `upload`: bytes, not prose.
        locale: sc_i18n::active().default_locale().clone(),
    };
    match handler(ctx).await {
        // The file itself, through the shared builder: streamed, with Range.
        Ok(HandlerResponse {
            serve: Some(file), ..
        }) => crate::file_response::serve(&file, &method, &uri, &headers).await,
        Ok(resp) => {
            apply_response(&state, jar, session_token, SessionClient::default(), resp).await
        }
        Err(e) => error_out(&state, &e, Audience::Admin, "GET", &route, caller.as_ref()).await,
    }
}

/// Build a backup and serve it as a file (see [`BACKUP_CREATE_ROUTE`]).
///
/// The request body is JSON — the selection — and the response is a zip, which is
/// the half the endpoint model cannot describe. The work is the `createBackup`
/// handler's: it holds the catalog, it persists the selection, and it is where an
/// admin-only check has already been applied by the time the bytes exist.
pub(crate) async fn create_backup(
    State(state): State<AppState>,
    admin: AdminSession,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    let session_token = Some(admin.token().to_owned());
    let Some(handler) = state.handlers.get("createBackup").cloned() else {
        return json_error(
            StatusCode::NOT_FOUND,
            "this server has no backup handler registered",
        );
    };
    let selection = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(e) => {
                return json_error(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}"));
            }
        }
    };
    let caller = Some(admin.user().clone().into_user());
    let ctx = HandlerCtx {
        raw_body: None,
        raw_file: None,
        analytics_app: None,
        client_ip: None,
        path_params: HashMap::new(),
        query: Vec::new(),
        body: selection,
        who: Caller::Admin(admin.into()),
        // As `upload_file`: this route's response is an archive.
        locale: sc_i18n::active().default_locale().clone(),
    };
    match handler(ctx).await {
        // No `SessionClient::of` the request: this handler never starts or ends
        // a session, which is all the client matters for (`apply_session`).
        Ok(resp) => {
            apply_response(&state, jar, session_token, SessionClient::default(), resp).await
        }
        Err(e) => {
            error_out(
                &state,
                &e,
                Audience::Admin,
                "POST",
                BACKUP_CREATE_ROUTE,
                caller.as_ref(),
            )
            .await
        }
    }
}

/// Take delivery of a backup file (see [`BACKUP_UPLOAD_ROUTE`]).
///
/// The body is the zip. Nothing is restored here: the response says what the file
/// holds and hands back a token the typed `restoreBackup` names once the admin has
/// chosen from it. That is one upload rather than two — the alternative, sending
/// the file again with the choice, means a browser holding a large archive twice
/// and an admin waiting for it twice.
pub(crate) async fn upload_backup(
    State(state): State<AppState>,
    admin: AdminSession,
    jar: CookieJar,
    body: Body,
) -> Response {
    upload_to(state, admin, jar, body, "uploadBackup", BACKUP_UPLOAD_ROUTE).await
}

/// Take delivery of a structure zip (see
/// [`STRUCTURE_ZIP_UPLOAD_ROUTE`](crate::raw_routes::STRUCTURE_ZIP_UPLOAD_ROUTE)),
/// as a backup is taken: spooled, kept, and named by the token the typed
/// `planSyncZipDeploy` and `syncZipDeploy` take.
pub(crate) async fn upload_structure_zip(
    State(state): State<AppState>,
    admin: AdminSession,
    jar: CookieJar,
    body: Body,
) -> Response {
    upload_to(
        state,
        admin,
        jar,
        body,
        "uploadStructureZip",
        crate::raw_routes::STRUCTURE_ZIP_UPLOAD_ROUTE,
    )
    .await
}

/// Spool an uploaded body to disk and hand it to the handler `name`, which
/// answers what the file holds.
async fn upload_to(
    state: AppState,
    admin: AdminSession,
    jar: CookieJar,
    body: Body,
    name: &str,
    route: &str,
) -> Response {
    let session_token = Some(admin.token().to_owned());
    let Some(handler) = state.handlers.get(name).cloned() else {
        return json_error(
            StatusCode::NOT_FOUND,
            format!("this server has no `{name}` handler registered"),
        );
    };
    // To disk, not to memory: a backup can be larger than this process is
    // allowed to be, and it waits there to be restored.
    let spool = match spool_body(body, state.max_upload_bytes, "--max-upload-bytes").await {
        Ok(spool) => spool,
        Err(response) => return *response,
    };
    let caller = Some(admin.user().clone().into_user());
    let ctx = HandlerCtx {
        raw_body: None,
        raw_file: Some(std::sync::Arc::new(spool)),
        analytics_app: None,
        client_ip: None,
        path_params: HashMap::new(),
        query: Vec::new(),
        body: Value::Null,
        who: Caller::Admin(admin.into()),
        // As `upload_file`: this route takes an archive and answers a manifest.
        locale: sc_i18n::active().default_locale().clone(),
    };
    match handler(ctx).await {
        // No `SessionClient::of` the request: this handler never starts or ends
        // a session, which is all the client matters for (`apply_session`).
        Ok(resp) => {
            apply_response(&state, jar, session_token, SessionClient::default(), resp).await
        }
        Err(e) => error_out(&state, &e, Audience::Admin, "POST", route, caller.as_ref()).await,
    }
}

/// The IDE's language-server socket (design §12.1): admin-only, one process per
/// connection.
///
/// The auth check is the same one every admin surface applies, and it is the
/// *only* refusal answered with an HTTP status: a browser cannot read the body of
/// a failed WebSocket handshake, so every other reason a store cannot be
/// type-checked is carried by the close frame instead (see [`crate::lsp`]).
///
/// CSRF does not apply — this is a `GET`, and the middleware leaves safe methods
/// alone — so the handshake's `Origin` is checked instead
/// ([`upgrade_origin_allowed`]): `SameSite=Strict` keeps a cross-*site* page's
/// cookie off the request, but not a sibling subdomain's.
pub(crate) async fn language_server(
    State(state): State<AppState>,
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    AxumPath(store): AxumPath<String>,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Response {
    if !upgrade_origin_allowed(&headers) {
        return upgrade_origin_refused();
    }
    let who = admin.console().spawn_proof();
    language_server_upgrade(
        ws,
        state.apps.catalog(),
        &state.lsp_slots,
        Arc::clone(&state.language_server),
        store,
        admin.watch(state.sessions.clone()),
        who,
    )
    .await
}

/// The IDE's terminal (§12.1): admin-only, one program per connection.
///
/// The language server's auth story again: this is a route that hands its
/// holder a process on the server, so the admin check is answered before the
/// upgrade and the handshake's `Origin` must be this host's own. The socket
/// holds the session, so a sign-out, a disabled account or a demotion closes
/// it and ends the program (#42).
pub(crate) async fn ide_terminal(
    State(state): State<AppState>,
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    AxumPath(store): AxumPath<String>,
    axum::extract::Query(query): axum::extract::Query<TerminalQuery>,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Response {
    if !upgrade_origin_allowed(&headers) {
        return upgrade_origin_refused();
    }
    terminal_upgrade(
        ws,
        TerminalHost {
            catalog: state.apps.catalog(),
            slots: &state.terminal_slots,
            tokens: &state.terminal_tokens,
            origin: &state.terminal_origin,
            program: state.apps.claude_cli(),
        },
        admin.watch(state.sessions.clone()),
        store,
        query,
    )
    .await
}

/// The admin chat socket (§11.4): admin-only, one conversation per connection.
///
/// The auth story is the language server's, word for word — this is the *other*
/// route that hands its holder something that runs on the server, and the same
/// two facts apply: a failed handshake carries no readable body, so the auth
/// refusal is the one answered with a status; and the handshake's `Origin` must
/// be this host's own ([`upgrade_origin_allowed`]).
pub(crate) async fn agent_chat(
    State(state): State<AppState>,
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Response {
    if !upgrade_origin_allowed(&headers) {
        return upgrade_origin_refused();
    }
    // The socket holds the session, re-reads it for every turn and is told
    // when it ends, so a sign-out, a disabled account or a demotion closes it
    // (#42).
    agent_chat_upgrade(
        ws,
        state.apps.catalog(),
        state.apps.agents(),
        state.apps.evaluator(),
        state.apps.triggers().cloned(),
        admin.watch(state.sessions.clone()),
    )
    .await
}

/// A stream's Observe socket (TODO "Streams" §9, task 6.3): admin-only, one
/// subscription per connection.
///
/// The auth story is the chat socket's and the language server's, word for
/// word, and the reason to repeat it rather than share it is that it is the one
/// refusal that has to be an HTTP **status**: a browser cannot read the body of
/// a failed WebSocket handshake, so everything decided after the upgrade — no
/// stream support, no such stream, not running here — is a close frame instead
/// (see [`crate::observe`]). The handshake's `Origin` must be this host's own
/// ([`upgrade_origin_allowed`]).
pub(crate) async fn stream_observe(
    State(state): State<AppState>,
    // This is a real axum route, so it wins over the fallback every
    // application's request goes through — including an app whose API is
    // mounted at `/api`. An application observes its streams over its live
    // socket (`{mount}/live`), so a path spelled like this one on an
    // application's host is nothing: the `AdminSession` says so.
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    // Optional, so a plain `GET` of this path is answered by this handler with
    // a sentence rather than by the extractor's own rejection: the path is one
    // an admin may well try in a browser tab.
    MaybeUpgrade(ws): MaybeUpgrade,
) -> Response {
    if !upgrade_origin_allowed(&headers) {
        return upgrade_origin_refused();
    }
    // A path segment that is not a uuid is answered with a status rather than
    // an upgrade: there is no stream it could be, and the handshake has not
    // happened yet, so this is still a request whose body can be read.
    let Ok(id) = id.parse::<uuid::Uuid>() else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "the stream id in the path is not a uuid",
        );
    };
    let Some(ws) = ws else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "this path is a WebSocket: connect to it with `ws:`/`wss:` rather than fetching it",
        );
    };
    stream_observe_upgrade(
        ws,
        state.apps.streams().map(sc_server_stream_supervisor),
        Arc::clone(state.apps.live().hub()),
        sc_stream::StreamId(id),
        admin.watch(state.sessions.clone()),
        state.apps.catalog().and_then(|catalog| {
            catalog
                .live_outbox()
                .and(catalog.leases())
                .map(|leases| leases.holder().to_owned())
        }),
    )
    .await
}

/// `GET /api/model-instances/{id}/progress`: a fit's progress socket
/// (analytics TODO A3.3). Admin only, decided before the upgrade as the
/// Observe socket's is.
pub(crate) async fn fit_progress(
    State(state): State<AppState>,
    // An application's request on a path spelled like this one is not a fit's
    // (applications have no model editor): the `AdminSession` refuses it.
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    MaybeUpgrade(ws): MaybeUpgrade,
) -> Response {
    if !upgrade_origin_allowed(&headers) {
        return upgrade_origin_refused();
    }
    let Ok(id) = id.parse::<uuid::Uuid>() else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "the fit id in the path is not a uuid",
        );
    };
    let Some(catalog) = state.apps.catalog().cloned() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no catalog, so it has no fits",
        );
    };
    let Some(ws) = ws else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "this path is a WebSocket: connect to it with `ws:`/`wss:` rather than fetching it",
        );
    };
    fit_progress_upgrade(
        ws,
        catalog,
        sc_model::InstanceId(id),
        admin.watch(state.sessions.clone()),
    )
}

/// `GET /api/checklists/{id}/run/live`: run a checklist, its progress pushed
/// as it goes (TODO-checklists C5.1). Admin only, decided before the upgrade
/// as the fit's progress socket's is; everything after it is a frame
/// ([`crate::checklist_live`]).
pub(crate) async fn checklist_run_live(
    State(state): State<AppState>,
    // An application's request on a path spelled like this one is not a
    // checklist's: the `AdminSession` refuses it.
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    MaybeUpgrade(ws): MaybeUpgrade,
) -> Response {
    let Ok(id) = id.parse::<uuid::Uuid>() else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "the checklist id in the path is not a uuid",
        );
    };
    run_live(
        state,
        admin,
        &headers,
        ws,
        crate::checklist_live::LiveRun::One(id),
    )
}

/// `GET /api/checklist-runs/live?application=`: run the enabled checklists of
/// an application (`none`: the data-only ones; absent: all), pushing their
/// progress as [`checklist_run_live`] does.
pub(crate) async fn checklists_run_live(
    State(state): State<AppState>,
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    MaybeUpgrade(ws): MaybeUpgrade,
) -> Response {
    let application = query.get("application").cloned();
    run_live(
        state,
        admin,
        &headers,
        ws,
        crate::checklist_live::LiveRun::All(application),
    )
}

/// What the two run sockets share: the origin, the catalog, the upgrade. A
/// plain `GET` of either runs nothing — only an upgrade does.
fn run_live(
    state: AppState,
    admin: AdminSession,
    headers: &axum::http::HeaderMap,
    ws: Option<axum::extract::ws::WebSocketUpgrade>,
    what: crate::checklist_live::LiveRun,
) -> Response {
    if !upgrade_origin_allowed(headers) {
        return upgrade_origin_refused();
    }
    let Some(catalog) = state.apps.catalog().cloned() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no catalog, so it has no checklists",
        );
    };
    let Some(ws) = ws else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "this path is a WebSocket: connect to it with `ws:`/`wss:` rather than fetching it",
        );
    };
    crate::checklist_live::run_live_upgrade(
        ws,
        catalog,
        Arc::clone(&state.apps),
        what,
        admin.watch(state.sessions.clone()),
    )
}

/// `GET /api/settings/email/test/live?to=`: send a test message through the
/// stored email settings, each step pushed as it happens
/// ([`crate::test_email_live`]). Admin only, decided before the upgrade as
/// the checklist sockets' is; a plain `GET` sends nothing.
pub(crate) async fn test_email_live(
    State(state): State<AppState>,
    admin: AdminSession,
    headers: axum::http::HeaderMap,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
    MaybeUpgrade(ws): MaybeUpgrade,
) -> Response {
    if !upgrade_origin_allowed(&headers) {
        return upgrade_origin_refused();
    }
    let Some(catalog) = state.apps.catalog().cloned() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no catalog, so it has no email settings",
        );
    };
    let Some(ws) = ws else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "this path is a WebSocket: connect to it with `ws:`/`wss:` rather than fetching it",
        );
    };
    let own = admin
        .user()
        .user()
        .get(sc_auth::COL_EMAIL)
        .and_then(sc_query::Value::as_text)
        .map(str::to_owned);
    crate::test_email_live::test_email_upgrade(
        ws,
        catalog,
        query.get("to").cloned(),
        own,
        admin.watch(state.sessions.clone()),
    )
}

/// The supervisor inside a server's stream services — a named function rather
/// than a closure so the `Option::map` above reads as what it is.
fn sc_server_stream_supervisor(
    services: &crate::StreamServices,
) -> &std::sync::Arc<sc_stream::StreamSupervisor> {
    services.supervisor()
}

/// Group endpoints by path pattern and insert them into a `matchit` router.
fn build_matchit(endpoints: &EndpointSet) -> Result<matchit::Router<Vec<Endpoint>>> {
    // Preserve registration order while grouping same-path endpoints together
    // (e.g. GET and POST on `/api/tables`).
    let mut by_path: Vec<(String, Vec<Endpoint>)> = Vec::new();
    for ep in endpoints {
        let pattern = ep.path.pattern();
        match by_path.iter_mut().find(|(p, _)| *p == pattern) {
            Some((_, eps)) => eps.push(ep.clone()),
            None => by_path.push((pattern, vec![ep.clone()])),
        }
    }

    let mut router = matchit::Router::new();
    for (pattern, eps) in by_path {
        router
            .insert(pattern.clone(), eps)
            .map_err(|e| Error::config(format!("cannot mount route `{pattern}`: {e}")))?;
    }
    Ok(router)
}

/// The single fallback that dispatches every request: API routes via `matchit`,
/// everything else to the static bundle / bootstrap document.
// One handler for every request there is, so its arguments are the request's:
// each one is an extractor axum fills in, not a parameter a caller chose.
#[allow(clippy::too_many_arguments)]
async fn dispatch(
    State(state): State<AppState>,
    method: axum::http::Method,
    uri: Uri,
    headers: axum::http::HeaderMap,
    jar: CookieJar,
    csrf: Option<axum::Extension<crate::security::CsrfToken>>,
    anonymous: Option<axum::Extension<AnonymousCaller>>,
    // The socket's peer, when the listener attached one (an in-process
    // request has none): what the client's address is decided from.
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    // Before `body`, and it has to be: an upgrade lives in the request's
    // extensions and must be taken while the parts are still in hand.
    MaybeUpgrade(ws): MaybeUpgrade,
    // Not `Bytes`: an application's upload slot streams its body to disk, so
    // the body is read here, once the route is known (TODO F2.5, F2.7).
    body: Body,
) -> Response {
    let resolved = resolve_app(&state, &headers, &jar);
    if let Resolved::App(app) = &resolved {
        sc_events::set_request_app(&app.app.subdomain);
    }
    let client_ip = request_client_ip(&state, peer.map(|p| p.0.0), &headers);
    // An upload slot's tus route (§2.3), before anything reads the body: a
    // chunk is streamed into the store, under the slot's own limit rather than
    // `--max-request-body`.
    if let Resolved::App(app) = &resolved
        && let Some(route) = sc_app::upload_route(&app.app, uri.path())
    {
        let csp = state.apps.app_csp(&app.app);
        let anonymous = anonymous.is_some();
        let origin = request_origin(&state, app, &headers, &jar);
        let response = sc_catalog::with_origin(
            origin,
            crate::uploads::handle(&state, app, route, &method, &headers, &jar, anonymous, body),
        )
        .await;
        return with_csp(response, &csp);
    }
    let body = match read_body(body, state.max_request_body as u64, "--max-request-body").await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    // An application claims the whole of its subdomain, so this comes first: on
    // `blog.example.com` every path is the blog's, not the admin's.
    match resolved {
        Resolved::App(app) => {
            let csrf = csrf.map(|axum::Extension(token)| token.0);
            let anonymous = anonymous.is_some();
            // The values the request presents to ownership formulas, from its
            // `X-Sc-Request-<key>` headers (TODO-type-hardening H7.6).
            let presented = match presented_values(&headers, client_ip) {
                Ok(presented) => presented,
                Err(response) => return *response,
            };
            let private = !presented.is_empty();
            // Everything the request does runs inside its origin: the events it
            // raises carry the application (TODO-payments P1.3).
            let mut origin = request_origin(&state, &app, &headers, &jar);
            origin.request = presented;
            // Where the visitor is (TODO-web-analytics WA1.9): a proxy's header
            // is believed from a trusted proxy only.
            let location = visitor_location(&state, &headers, peer.map(|p| p.0.0), client_ip);
            let response = sc_catalog::with_origin(
                origin,
                dispatch_app(
                    &state, &app, method, &uri, &headers, jar, csrf, anonymous, client_ip,
                    location, ws, &body,
                ),
            )
            .await;
            return if private {
                no_store(response)
            } else {
                response
            };
        }
        // A run's preview, asked for without that run's session: the answer is
        // the one a host that serves nothing gets, so a preview shows nobody
        // else unreviewed code (TODO §7b).
        Resolved::HiddenPreview => return json_error(StatusCode::NOT_FOUND, "not found"),
        Resolved::Admin => {}
    }
    if let Some(moved) = moved_admin_redirect(&state, &method, &uri, &headers) {
        return moved;
    }

    match state.routes.at(uri.path()) {
        Ok(matched) => {
            // Decoded here, once, for every endpoint: a handler that forgot to
            // would look up `Admin%20copilot` and quietly find nothing.
            let params: HashMap<String, String> = matched
                .params
                .iter()
                .map(|(k, v)| (k.to_owned(), path_decode(v)))
                .collect();
            let endpoints = matched.value;

            let Some(api_method) = map_method(method.as_str()) else {
                return json_error(StatusCode::METHOD_NOT_ALLOWED, "unsupported method");
            };
            match endpoints.iter().find(|e| e.method == api_method) {
                Some(ep) => {
                    handle_api(&state, ep, params, &uri, &headers, jar, client_ip, &body).await
                }
                None => json_error(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "method not allowed for this route",
                ),
            }
        }
        // Not an API route: the IDE or the builder under its own prefix,
        // otherwise the SPA bundle / bootstrap for navigations.
        Err(_) => {
            if method == axum::http::Method::GET || method == axum::http::Method::HEAD {
                if is_ide_path(uri.path()) {
                    serve_ide(&state, &uri, &headers, &jar).await
                } else if is_analytics_path(uri.path()) {
                    serve_analytics(&state, &uri, &headers, &jar).await
                } else if crate::builder::is_builder_path(uri.path())
                    || crate::builder::is_files_serve_path(uri.path())
                {
                    let csrf = csrf.map(|axum::Extension(token)| token.0);
                    serve_builder(&state, &uri, &headers, &jar, csrf).await
                } else {
                    serve_static(&state, &uri).await
                }
            } else {
                json_error(StatusCode::NOT_FOUND, "not found")
            }
        }
    }
}

/// Whether `request` goes to an application API endpoint open to the public
/// role — the question [`csrf_middleware`] asks of a mutating request that
/// failed its check. Only an API provider's endpoints qualify: an
/// application's own pages and everything on the admin host keep the check.
fn open_to_public(state: &AppState, request: &axum::extract::Request) -> bool {
    // A module's webhook is called by a provider's server, which has no CSRF
    // token to send; the route reads no cookie, so it lends no session to a
    // forged request (TODO-payments P1.1).
    if request
        .uri()
        .path()
        .starts_with(&format!("{}/", sc_module::HOOKS_PREFIX))
    {
        return true;
    }
    // A module route that declared v1's `noCsrf`: served as nobody, unless the
    // request carries a session, which the check above then still demands
    // the token for.
    if crate::module_routes::no_csrf_route(state, request) {
        return true;
    }
    let jar = CookieJar::from_headers(request.headers());
    let Resolved::App(app) = resolve_app(state, request.headers(), &jar) else {
        return false;
    };
    let path = request.uri().path();
    map_method(request.method().as_str()).is_some_and(|method| {
        app.provider_for(path)
            .is_some_and(|provider| provider.open_to_public(method, path))
    })
}

/// The application a request's `Host` names, if any.
///
/// Returns an owned [`Arc`] so the live registry's read lock is released before
/// the request is served: a concurrent mount/unmount never blocks on an in-flight
/// request, and a request in flight against a since-replaced app keeps serving the
/// version it resolved.
pub(crate) fn resolve_app(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> Resolved {
    let Some((base, host)) = state.base_domain.as_ref().and_then(|base| {
        let host = headers.get(header::HOST)?.to_str().ok()?;
        Some((base.as_str(), host))
    }) else {
        return Resolved::Admin;
    };
    let admin = state.apps.admin().subdomain();
    let Some(label) = subdomain_in(host, Some(base)) else {
        // The base domain itself. Once the admin UI has moved to a subdomain of
        // its own, this is the `@` application's when there is one; otherwise
        // (and always before the move) it is the admin's, as any host that
        // names no application is.
        if admin.is_some()
            && is_base_host(host, base)
            && let Some(app) = state.apps.get(sc_config::ROOT_SUBDOMAIN)
        {
            return Resolved::App(app);
        }
        return Resolved::Admin;
    };
    // The admin UI's own subdomain is the admin's, whatever is mounted.
    if admin.as_deref() == Some(label) {
        return Resolved::Admin;
    }
    let tokens = || -> Vec<&str> {
        [SESSION_COOKIE, PREVIEW_COOKIE]
            .iter()
            .filter_map(|name| jar.get(name).map(|c| c.value()))
            .collect()
    };
    // `<label>--<subdomain>` is a preview when the label is one. Anything else
    // with a `--` in it is an ordinary subdomain.
    let preview = label.split_once("--");
    if let Some((preview, subdomain)) = preview {
        match state.apps.resolve_preview(preview, subdomain, &tokens()) {
            Ok(Some(app)) => return Resolved::App(app),
            Err(()) => return Resolved::HiddenPreview,
            Ok(None) => {}
        }
    }
    match state.apps.get(label) {
        Some(app) => Resolved::App(app),
        // The shape of a preview of a served application, and not one (any
        // more): answered as a hidden one is, so an unmounted preview and a
        // label that never existed read the same.
        None if preview.is_some_and(|(_, subdomain)| state.apps.get(subdomain).is_some()) => {
            Resolved::HiddenPreview
        }
        // A preview of the application on the base domain is the label alone,
        // having no subdomain to put after the `--`.
        None if preview.is_none() => {
            match state
                .apps
                .resolve_preview(label, sc_config::ROOT_SUBDOMAIN, &tokens())
            {
                Ok(Some(app)) => Resolved::App(app),
                Err(()) => Resolved::HiddenPreview,
                Ok(None) => Resolved::Admin,
            }
        }
        None => Resolved::Admin,
    }
}

/// The request's `Host` as a [`sc_catalog::TrustedHost`], when it is one this
/// server serves ([`is_served_host`]) — what a flow that sends a token back to
/// where it began (OAuth) may link to (TODO-code-quality Q4.2).
pub(crate) fn served_request_host(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> Option<sc_catalog::TrustedHost> {
    if !is_served_host(state, headers, jar) {
        return None;
    }
    served_host(headers)
}

/// Whether the request's `Host` is one this server serves **by name**: an
/// application's host, or the admin UI's own (under the base domain or an extra
/// one).
///
/// [`resolve_app`] answers any host that names no application as the admin, so
/// a request with `Host: attacker.example` reaches the admin's routes. That is
/// harmless for a page, but not for anything that sends a browser back to the
/// host the request came in on carrying a credential — an OAuth flow's
/// completion token. Without a base domain there is one host and nothing to
/// compare it with; such a flow's way home is its own callback address, which
/// the provider checks.
pub(crate) fn is_served_host(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> bool {
    let Some(base) = state.base_domain.as_ref().map(|b| b.as_str()) else {
        return true;
    };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    match resolve_app(state, headers, jar) {
        Resolved::App(_) => true,
        Resolved::HiddenPreview => false,
        Resolved::Admin => {
            let name = crate::admin_host::hostname(host);
            let admin = state.apps.admin().subdomain();
            std::iter::once(base)
                .chain(local_network_domain(host, Some(base)))
                .any(|domain| match &admin {
                    Some(subdomain) => name.eq_ignore_ascii_case(&format!("{subdomain}.{domain}")),
                    None => name.eq_ignore_ascii_case(domain),
                })
        }
    }
}

/// Every host this instance serves by name (TODO-web-analytics WA1.5): the
/// base domains, the admin UI's own host under each, and each mounted
/// application's — what a module's webhook is told as `req.hosts`, so a
/// referrer on any of them is the instance's own. Lower-case, without ports,
/// sorted. Without a base domain there is one host, the request's.
pub(crate) fn instance_hosts(state: &AppState, headers: &axum::http::HeaderMap) -> Vec<String> {
    let Some(base) = state.base_domain.as_deref() else {
        return headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(|host| vec![crate::admin_host::hostname(host).to_ascii_lowercase()])
            .unwrap_or_default();
    };
    let admin = state.apps.admin().subdomain();
    let subdomains = state.apps.subdomains();
    let mut hosts = std::collections::BTreeSet::new();
    // A local network name the request came in on is one of them too.
    let request_domain = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|host| local_network_domain(host, Some(base.as_str())));
    for domain in std::iter::once(base.as_str()).chain(request_domain) {
        let domain = domain.to_ascii_lowercase();
        if let Some(admin) = &admin {
            hosts.insert(format!("{admin}.{domain}"));
        }
        for subdomain in &subdomains {
            if subdomain != sc_config::ROOT_SUBDOMAIN {
                hosts.insert(format!("{subdomain}.{domain}"));
            }
        }
        hosts.insert(domain);
    }
    hosts.into_iter().collect()
}

/// The application a request to a module's webhook came to, as the webhook is
/// told it (`req.app`, TODO-web-analytics WA1.5): its name, its id and its
/// origin as this request reached it. `None` on the admin host, and for a
/// preview the request may not see.
pub(crate) fn webhook_app(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> Option<sc_module::WebhookApp> {
    let Resolved::App(app) = resolve_app(state, headers, jar) else {
        return None;
    };
    Some(webhook_app_of(state, headers, &app.app))
}

/// `app` as a module is told it.
fn webhook_app_of(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    app: &sc_app::Application,
) -> sc_module::WebhookApp {
    let links = RequestLinks::new(state, headers);
    sc_module::WebhookApp {
        name: app.name.clone(),
        id: app.id.to_string(),
        url: sc_api::AppDirectory::own_origin(&links)
            .map(String::from)
            .unwrap_or_default(),
        page_scripts: app.page_scripts(),
    }
}

/// Whether `host` is the base domain itself, or a local network name for it
/// ([`local_network_domain`]) — the hosts the `@` application answers on.
fn is_base_host(host: &str, base: &str) -> bool {
    let name = crate::admin_host::hostname(host);
    name.eq_ignore_ascii_case(base)
        || local_network_domain(host, Some(base))
            .is_some_and(|domain| name.eq_ignore_ascii_case(domain))
}

/// The redirect a browser gets for the admin UI's **old** address, once it has
/// moved to a subdomain of its own and nothing else is served on the base
/// domain: a bookmark of `example.com` lands on `admin.example.com`.
///
/// Only a page navigation is redirected, so the admin UI still open at the old
/// address — waiting for the move to be ready — keeps its API. And only once
/// the new host has a certificate: until then the old address is where the
/// admin UI is reachable, and a redirect would be to a page a browser refuses.
/// Temporary (307), because the admin may move it again.
fn moved_admin_redirect(
    state: &AppState,
    method: &axum::http::Method,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
) -> Option<Response> {
    if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return None;
    }
    state.apps.admin().subdomain()?;
    let base = state.base_domain.as_deref()?;
    let host = headers.get(header::HOST)?.to_str().ok()?;
    if !crate::admin_host::hostname(host).eq_ignore_ascii_case(base) || !accepts_html(headers) {
        return None;
    }
    let admin_host = state.apps.admin_host()?;
    if !state.apps.certificate_status(&admin_host).is_ready() {
        return None;
    }
    // The port the browser used, kept; the scheme it used, kept by leaving it
    // out (a scheme-relative `Location`).
    let port = host
        .rsplit_once(':')
        .map(|(_, port)| port)
        .filter(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    let path = uri.path_and_query().map_or("/", |pq| pq.as_str());
    let location = match port {
        Some(port) => format!("//{admin_host}:{port}{path}"),
        None => format!("//{admin_host}{path}"),
    };
    let location = HeaderValue::from_str(&location).ok()?;
    Some(
        (
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, location)],
        )
            .into_response(),
    )
}

/// Redeem a handoff token minted on the admin UI's old host: a session for the
/// same user, here, and on to the Settings screen the move started from.
///
/// A token that is spent, expired or for another host is not an error page — it
/// is the login screen, which is where the admin would have been without one.
pub(crate) async fn admin_handoff(
    State(state): State<AppState>,
    uri: Uri,
    headers: axum::http::HeaderMap,
    jar: CookieJar,
) -> Response {
    let token = parse_query(&uri)
        .into_iter()
        .find_map(|(key, value)| (key == "token").then_some(value));
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(crate::admin_host::hostname)
        .unwrap_or_default();
    let Some(user) = token.and_then(|token| state.apps.admin().redeem_handoff(&token, &host))
    else {
        return Redirect::to("/").into_response();
    };
    let policy = state.apps.current_session_policy().await;
    // Past the second factor, named: the token was minted from this
    // administrator's own session on the old host (security review 2026-11,
    // §2).
    let who = sc_auth::FullyAuthenticated::waived(user, sc_auth::SecondFactorWaiver::AdminHandoff);
    match state
        .sessions
        .start(who, policy.ttl, sc_auth::SessionScope::Admin)
        .await
    {
        Ok(token) => {
            let domain = session_cookie_domain(&state, Some(&host));
            let mut cookie = session_cookie(&state, token, domain.as_deref());
            // The same session the admin had on the old host: it lasts there as
            // a sign-in would (TODO A1.1).
            if policy.persistent {
                persist(&mut cookie, policy.ttl);
            }
            (jar.add(cookie), Redirect::to("/#/settings")).into_response()
        }
        Err(e) => {
            log_failure("could not start the handed-off session", &e);
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "could not start session")
        }
    }
}

/// A code query's `response({ headers })` (TODO F1.4), added to `out`.
/// Checked again here, where they are written: the server's own headers
/// (cookies, CSP, framing, the content type) are never a body's. A header the
/// response already has — a file response's `cache-control` — is replaced.
fn with_code_headers(mut out: Response, extra: Vec<(String, String)>) -> Response {
    let pairs: Vec<(header::HeaderName, HeaderValue)> = extra
        .into_iter()
        .filter(|(name, value)| sc_expr::allowed_header(name, value))
        .filter_map(|(name, value)| {
            Some((
                header::HeaderName::from_bytes(name.as_bytes()).ok()?,
                HeaderValue::from_str(&value).ok()?,
            ))
        })
        .collect();
    for (name, _) in &pairs {
        out.headers_mut().remove(name);
    }
    for (name, value) in pairs {
        out.headers_mut().append(name, value);
    }
    out
}

/// The headers a code query's `request.headers` shows (TODO F2.9): every one,
/// lower-cased, except those that carry the caller's credentials — a body is
/// told who is calling through `user`, never handed what would let it act as
/// them elsewhere.
fn code_request_headers(headers: &axum::http::HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| {
            !matches!(
                name.as_str(),
                "cookie" | "authorization" | "proxy-authorization"
            ) && !name.as_str().eq_ignore_ascii_case(CSRF_HEADER)
        })
        .filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        })
        .collect()
}

/// The address a request came from (TODO F4.2): its socket's peer, or the
/// client a trusted proxy names in `X-Forwarded-For`. `None` for a request
/// with no socket, which no per-IP limit then counts.
pub(crate) fn request_client_ip(
    state: &AppState,
    peer: Option<std::net::SocketAddr>,
    headers: &axum::http::HeaderMap,
) -> Option<std::net::IpAddr> {
    let forwarded: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    sc_ratelimit::client_ip(peer.map(|p| p.ip()), &forwarded, &state.trusted_proxies)
}

/// What a request's `Host` resolves to.
pub(crate) enum Resolved {
    /// An application, or a run's preview of one.
    App(Arc<MountedApp>),
    /// A run's preview, without that run's session.
    HiddenPreview,
    /// Not an application: the admin.
    Admin,
}

/// Serve one request against an application: its API providers first, then its
/// framework (design §13.2/§13.3).
///
/// Providers win over the framework for the paths they claim, so an app's
/// `/api/*` is its data and everything else is its UI. Both answers carry the
/// app's own CSP.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
async fn dispatch_app(
    state: &AppState,
    app: &Arc<MountedApp>,
    method: axum::http::Method,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: CookieJar,
    csrf: Option<String>,
    anonymous: bool,
    client_ip: Option<std::net::IpAddr>,
    location: crate::location::Location,
    ws: Option<axum::extract::ws::WebSocketUpgrade>,
    body: &Bytes,
) -> Response {
    let csp = state.apps.app_csp(&app.app);
    let path = uri.path();
    let unsupported = || {
        with_csp(
            json_error(StatusCode::METHOD_NOT_ALLOWED, "unsupported method"),
            &csp,
        )
    };
    // `HEAD` of a page or a file is a `GET` whose body the HTTP layer drops
    // (RFC 9110 §9.3.2): link checkers, uptime monitors and proxies ask it. An
    // endpoint is not one: a code query run for its headers would do its work
    // for nobody.
    let api_method = match map_method(method.as_str()) {
        Some(method) => method,
        None if method == axum::http::Method::HEAD
            && !sc_app::is_live_path(&app.app, path)
            && sc_app::agent_route(&app.app, path).is_none()
            && app.provider_for(path).is_none()
            && !is_analytics_api(app, path) =>
        {
            sc_api::Method::Get
        }
        None => return unsupported(),
    };

    // Switched off by an operator (SM7.5): the whole app, its writes or one
    // route. First, so nothing below answers for an app that is off. Only
    // applications are switched: the admin interface never comes here.
    let writes = !matches!(
        method,
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    if let Some(refusal) = state
        .apps
        .switches()
        .refusal(&app.app.id.0.to_string(), writes, path)
    {
        let mut response = json_error(StatusCode::SERVICE_UNAVAILABLE, refusal.message());
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("60"),
        );
        return with_csp(response, &csp);
    }

    // The live socket, before the API providers: the path sits *beside* the
    // endpoint set (`{mount}/live`), so on an app whose API is at `/api` it is
    // under a provider's mount and would otherwise be answered by the
    // provider's "no such endpoint" (TODO.md "Live updates" §4).
    if sc_app::is_live_path(&app.app, path) {
        return with_csp(
            app_live(state, app, headers, &jar, client_ip, ws).await,
            &csp,
        );
    }

    // An exposed agent (§11.7), beside the endpoint set for the live socket's
    // reason: `{mount}/_agents/…` sits under a provider's mount.
    if let Some(request) = sc_app::agent_route(&app.app, path) {
        return with_csp(
            crate::app_agents::handle(
                state, app, request, &method, uri, headers, &jar, anonymous, client_ip, body,
            )
            .await,
            &csp,
        );
    }

    // The app's catalogue, in the same place and for the same reason
    // (`{mount}/i18n/{locale}.json`, §16.1 D7). An application with no locales
    // never reaches the store: the guard is the first thing
    // [`app_i18n_catalog`] does, which is what D11 costs.
    if let Some(tag) = sc_app::i18n_locale_in_path(&app.app, path) {
        return with_csp(
            app_i18n_catalog(state, app, tag, &method, headers).await,
            &csp,
        );
    }

    // The app's data: an API provider that claims this path.
    if let Some(provider) = app.provider_for(path) {
        // An app is mounted only with a catalog (checked at build time), so this
        // is a server bug rather than a request problem.
        let Some(catalog) = state.apps.catalog() else {
            return with_csp(
                json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "no catalog for application APIs",
                ),
                &csp,
            );
        };

        let AppCaller {
            session: session_token,
            user,
            refused,
            ..
        } = match app_caller(
            state,
            &app.app,
            &jar,
            Some(Bearer::of(headers, method.as_str(), uri)),
            anonymous,
        )
        .await
        {
            Ok(caller) => caller,
            Err(rejection) => return with_csp(*rejection, &csp),
        };
        // A caller the application does not let in (TODO F9) reaches its
        // sign-in endpoints, as nobody, and nothing else.
        if let Some(refused) = refused
            && !provider.is_sign_in(api_method, path)
        {
            return with_csp(refused.response(), &csp);
        }

        // The declared content type decides how the body reaches the provider:
        // JSON (or an unlabelled body, which every JSON caller before file
        // uploads existed sent) is parsed as before; anything else — a file
        // upload's bytes — is handed over raw and unparsed (§4).
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let is_json = content_type.is_empty() || content_type.starts_with("application/json");
        let mut parsed_body = Value::Null;
        let mut raw_body = None;
        if !body.is_empty() {
            if is_json {
                parsed_body = match serde_json::from_slice(body) {
                    Ok(v) => v,
                    Err(e) => {
                        return with_csp(
                            json_error(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")),
                            &csp,
                        );
                    }
                };
            }
            // The bytes as they arrived, whatever they were labelled: a `File`
            // field's upload and a `bytes` code query's body (TODO F2.9) both
            // read them, and a clone of `Bytes` shares rather than copies.
            raw_body = Some(body.clone());
        }

        let req = ApiRequest {
            method: api_method,
            path: path.to_owned(),
            query: parse_query(uri),
            body: parsed_body,
            raw: raw_body,
            headers: code_request_headers(headers),
            // What an emailed password link is built from: this request's own
            // origin, and the applications served beside it.
            links: Some(sc_api::AppLinks(Arc::new(RequestLinks::new(
                state, headers,
            )))),
            client_ip,
            preview: app.is_preview(),
        };

        // The guest session the request carries (TODO-payments P1.5), for a
        // caller who is not signed in: everything the provider does runs inside
        // it, so `session.id` is what ownership, defaults, RLS and triggers see.
        let guest = guest_session_for(state, &app.app, &jar, anonymous, user.is_some()).await;
        let mut origin = sc_catalog::current_origin();
        origin.session = guest;

        // The provider enforces the endpoint's auth itself (§7), so unlike the
        // admin path there is no separate check here.
        let handled =
            sc_catalog::with_origin(origin, provider.handle(req, catalog, user.as_ref())).await;
        return match handled {
            // A store file — a `File` field's download — through the shared
            // builder (TODO F2, §2.2): streamed, ranged, and named.
            // A code query's `response({ file })` (TODO F2.10) takes this
            // road too, with the headers it chose.
            Ok(sc_api::ApiResponse {
                file: Some(file),
                headers: extra,
                ..
            }) => {
                let out = crate::file_response::serve(&file, &method, uri, headers).await;
                // Last, so neither the code's headers nor the app's CSP undo it.
                crate::file_response::as_user_content(with_csp(with_code_headers(out, extra), &csp))
            }
            // A raw-bytes response — a file download (§4), a code query's
            // `response({ body: bytes })` (TODO F2.9) — goes out as-is under
            // its own content type; there is no JSON body and no session change
            // a download could carry.
            Ok(sc_api::ApiResponse {
                raw: Some(raw),
                status,
                headers: extra,
                ..
            }) => {
                let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
                let mut out = (status, raw.bytes).into_response();
                if let Ok(ct) = HeaderValue::from_str(&raw.content_type) {
                    out.headers_mut().insert(header::CONTENT_TYPE, ct);
                }
                with_csp(with_code_headers(out, extra), &csp)
            }
            // A provider's response is shaped exactly like a handler's — body,
            // status, session change — so it goes out through the same
            // `apply_response`: an app's `login` sets its session cookie the very
            // same way the admin's does.
            Ok(resp) => {
                let extra = resp.headers;
                let out = apply_response(
                    state,
                    jar,
                    session_token,
                    SessionClient::of(headers).for_app(app),
                    HandlerResponse {
                        body: resp.body,
                        status: resp.status,
                        // Nor may it change one: an endpoint open to the public
                        // role does not log anybody in or out, and a forged
                        // request is exactly the one that must not.
                        session: if anonymous {
                            sc_api::SessionAction::Keep
                        } else {
                            resp.session
                        },
                        // A provider's raw body is served above, before this
                        // point: an application's download never reaches here.
                        download: None,
                        serve: None,
                    },
                )
                .await;
                with_csp(with_code_headers(out, extra), &csp)
            }
            Err(e) => with_csp(
                error_out(
                    state,
                    &e,
                    Audience::for_app(&app.app),
                    api_method.as_str(),
                    path,
                    user.as_ref(),
                )
                .await,
                &csp,
            ),
        };
    }

    // The app's assets: a static directory that claims this path (§13.2). It
    // sits between the providers and the framework because the framework's SPA
    // fallback answers every path, so a directory behind it would never be
    // reached.
    if let Some((dir, rest)) = app.app.static_dir_for(path) {
        return with_csp(
            serve_static_dir(state, app, dir, rest, &method, uri, headers, &jar).await,
            &csp,
        );
    }

    // An Analytics application's API (analytics TODO A9.3): the Analytics UI's
    // own endpoints the bundle calls, on the application's host, under the
    // application's role floor and with what it allows handed to the handler.
    // After the providers and the static directories, which the admin stated
    // and so win; before the framework, whose document would otherwise answer.
    if is_analytics_api(app, path) {
        return with_csp(
            dispatch_analytics_api(
                state, app, api_method, uri, headers, jar, anonymous, client_ip, body,
            )
            .await,
            &csp,
        );
    }

    // The app's UI: its framework serves the built bundle. No catalog access
    // happens here for a code framework — the app reaches data only through the
    // API above.
    let Some(catalog) = state.apps.catalog() else {
        return with_csp(
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "no catalog"),
            &csp,
        );
    };
    // The page of a marketing brief that has ended sends its visitors on
    // (TODO-web-analytics WA10.6).
    if api_method == sc_api::Method::Get
        && !app.is_preview()
        && let Some(to) = crate::marketing::Marketing::of(catalog)
            .after_end(catalog, app.app.id.0, path)
            .await
    {
        return with_csp(Redirect::to(&to).into_response(), &csp);
    }
    // What a server-rendered framework reads (TODO "Saltcorn UI" §8): who is
    // looking, the query, the body, a few headers and the app's own origin. A
    // code framework reads the method and the path and ignores the rest.
    let AppCaller {
        session: session_token,
        user,
        refused,
        ..
    } = match app_caller(
        state,
        &app.app,
        &jar,
        Some(Bearer::of(headers, method.as_str(), uri)),
        false,
    )
    .await
    {
        Ok(caller) => caller,
        Err(rejection) => return with_csp(*rejection, &csp),
    };
    // The locale, negotiated once for this request (§16.1, D8): an application's
    // own pages, its view runtime and anything it fires are served in one
    // language, and it is the one this response's `Content-Language` names.
    // Against the *application's* locales when it declares any: they belong to
    // the thing the admin built, not to the installation serving it.
    let settings = crate::i18n::app_settings(&app.app, &sc_i18n::active());
    let negotiated = crate::i18n::negotiate(&settings, uri, headers, &jar, user.as_ref());
    let mut req = match app_request(state, api_method, uri, headers, body, user.clone()) {
        Ok(req) => req,
        Err(rejection) => return with_csp(*rejection, &csp),
    };
    req.locale = crate::i18n::locale_or_default(&settings, negotiated.as_ref());
    // A caller the application does not let in is served as nobody, and the
    // framework is told so: a bundle is served all the same (it is what draws
    // the sign-in), and a framework that renders data refuses them (TODO F9).
    req.admitted = refused.is_none();
    req.client_ip = client_ip;
    // The token the CSRF middleware checked this request against, or minted for
    // it: what a rendered form carries, and what `req.csrfToken()` answers.
    req.csrf_token = csrf
        .or_else(|| {
            jar.get(sc_api::auth::csrf_cookie(state.secure_cookies))
                .map(|c| c.value().to_owned())
        })
        .unwrap_or_default();
    req.cookies = app_cookies(&jar);
    req.country.clone_from(&location.country);
    req.region.clone_from(&location.region);
    // The page scripts its admin switched on (TODO-web-analytics WA1.4): a
    // revalidation of a page that carried them is compared without them.
    // Looking at a preview is not a visit.
    let page_scripts = (!app.is_preview())
        .then(|| crate::page_scripts::tags_for(state, &app.app, &jar, &location))
        .flatten();
    let revalidated = page_scripts
        .as_ref()
        .is_some_and(|tags| tags.unsuffix_request(&mut req));
    // The anonymous visitor id an A/B test assigns by (TODO-astro W3.1): the
    // cookie's — the shared one first when visitor ids are shared
    // (TODO-web-analytics WA1.8) — or a new one, which is only kept if the
    // answer used it.
    let visitor = crate::visitor::Visitor::of(state, headers, &jar);
    req.visitor = visitor.id_or_new();
    let kept_visitor = req.visitor.clone();
    // What a page may ask about its visitor, and who hears what they do
    // (TODO-web-analytics WA9): the modules whose page scripts are switched on.
    let visitor_host = (!app.is_preview() && !app.app.page_scripts().is_empty())
        .then(|| webhook_app_of(state, headers, &app.app))
        .and_then(|of| {
            crate::visitor_host::host_for(state, of, headers, &jar, client_ip, &location, &visitor)
        });
    let handled =
        sc_catalog::visitor_host::scope(visitor_host, app.framework.handle(req, catalog)).await;
    match handled {
        // A store file (`/files/serve/*`) through the shared builder.
        Ok(sc_app::AppResponse {
            file: Some(file), ..
        }) => crate::file_response::as_user_content(with_csp(
            crate::file_response::serve(&file, &method, uri, headers).await,
            &csp,
        )),
        Ok(mut resp) => {
            // An HTML page gets the page scripts, after the framework answered
            // and so after its render cache kept the page it made.
            if let Some(tags) = &page_scripts {
                tags.apply(&mut resp, revalidated);
            }
            let status = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::OK);
            // The same session code an API provider's response goes through, so
            // an application's rendered login sets the same cookie the same way.
            let mut client = SessionClient::of(headers).for_app(app);
            // A rendered sign-in form answers with a redirect to where it goes
            // next: a second factor is asked for on a page, which goes there.
            if resp.session.starts().is_some() {
                let next = resp
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("location"))
                    .map_or("/", |(_, value)| value.as_str());
                client = client.returning_to(next);
            }
            let cookies = match apply_session(state, jar, session_token, client, resp.session).await
            {
                Ok(cookies) => cookies,
                Err(rejection) => return with_csp(*rejection, &csp),
            };
            let jar = if resp.keeps_visitor {
                visitor
                    .keep(&kept_visitor, state.secure_cookies)
                    .into_iter()
                    .fold(cookies.jar, CookieJar::add)
            } else {
                cookies.jar
            };
            let mut out = (status, jar, cookies.stale, resp.body).into_response();
            if let Ok(ct) = HeaderValue::from_str(&resp.content_type) {
                out.headers_mut().insert(header::CONTENT_TYPE, ct);
            }
            for (name, value) in &resp.headers {
                // The server's own cookies are the router's: a framework's
                // `Set-Cookie` for an `sc_*` name is dropped (WA1.8).
                if name.eq_ignore_ascii_case("set-cookie") && sets_server_cookie(value) {
                    continue;
                }
                if let (Ok(name), Ok(value)) = (
                    header::HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(value),
                ) {
                    out.headers_mut().append(name, value);
                }
            }
            with_csp(crate::i18n::with_language(out, negotiated.as_ref()), &csp)
        }
        Err(e) => with_csp(
            crate::i18n::with_language(
                error_out(
                    state,
                    &e,
                    Audience::for_app(&app.app),
                    api_method.as_str(),
                    path,
                    user.as_ref(),
                )
                .await,
                negotiated.as_ref(),
            ),
            &csp,
        ),
    }
}

/// An Analytics application's call to one of the Analytics UI's endpoints
/// (analytics TODO A9.3): the admin dispatcher's work, with three differences.
///
/// - **Only [`APP_ENDPOINTS`](crate::analytics_app::APP_ENDPOINTS).** Anything
///   else under `/api/` is a 404, as an endpoint an application does not
///   expose is anywhere.
/// - **The application's role floor**, not the admin's: the endpoints are
///   declared admin-only for the admin host, and here the floor is the
///   application's `min_role`. Signing in and out keep their own requirement.
/// - **The handler is told the application** ([`HandlerCtx::analytics_app`]),
///   loaded here from the stored record and the workspaces as they are now, so
///   what it allows is the server's answer and never the client's.
#[allow(clippy::too_many_arguments)]
async fn dispatch_analytics_api(
    state: &AppState,
    app: &Arc<MountedApp>,
    api_method: ApiMethod,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: CookieJar,
    anonymous: bool,
    client_ip: Option<std::net::IpAddr>,
    body: &Bytes,
) -> Response {
    use crate::analytics_app::{APP_AUTH_ENDPOINTS, APP_ENDPOINTS};
    let path = uri.path();
    let Ok(matched) = state.routes.at(path) else {
        return json_error(StatusCode::NOT_FOUND, "not found");
    };
    let Some(ep) = matched
        .value
        .iter()
        .find(|e| e.method == api_method && APP_ENDPOINTS.contains(&e.name.as_str()))
    else {
        return json_error(StatusCode::NOT_FOUND, "not found");
    };
    let path_params: HashMap<String, String> = matched
        .params
        .iter()
        .map(|(k, v)| (k.to_owned(), path_decode(v)))
        .collect();
    let Some(catalog) = state.apps.catalog() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "no catalog");
    };
    // A request the CSRF middleware let through as anonymous is nobody's.
    let AppCaller {
        session: session_token,
        user,
        signed_in,
        refused,
    } = match app_caller(
        state,
        &app.app,
        &jar,
        Some(Bearer::of(headers, api_method.as_str(), uri)),
        anonymous,
    )
    .await
    {
        Ok(caller) => caller,
        Err(rejection) => return *rejection,
    };
    // Signing in and out are open to a caller the application does not let
    // in; nothing else is (TODO F9).
    if let Some(refused) = refused
        && !APP_AUTH_ENDPOINTS.contains(&ep.name.as_str())
    {
        return refused.response();
    }
    let scope = match sc_analytics::app::AppScope::load(
        catalog,
        app.app.id.0,
        &app.app.name,
        &app.app.framework.config,
        app.app.tables.iter().cloned(),
    )
    .await
    {
        Ok(scope) => scope,
        Err(e) => {
            return error_out(
                state,
                &e,
                Audience::for_app(&app.app),
                api_method.as_str(),
                path,
                user.as_ref(),
            )
            .await;
        }
    };
    let requirement = if APP_AUTH_ENDPOINTS.contains(&ep.name.as_str()) {
        ep.auth.clone()
    } else {
        AuthRequirement::MinRole(scope.config.min_role)
    };
    if let Some(rejection) = enforce_auth(&requirement, user.as_ref()) {
        return rejection;
    }
    let parsed_body = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => {
                return json_error(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}"));
            }
        }
    };
    let handler = match &ep.handler {
        HandlerRef::Named(name) => match state.handlers.get(name) {
            Some(h) => h.clone(),
            None => return json_error(StatusCode::NOT_IMPLEMENTED, "handler not implemented"),
        },
        HandlerRef::GuestCode { .. } | HandlerRef::Custom(_) => {
            return json_error(
                StatusCode::NOT_IMPLEMENTED,
                "custom handlers not yet supported",
            );
        }
    };
    // In the application's languages, as its pages are (§16.1).
    let settings = crate::i18n::app_settings(&app.app, &sc_i18n::active());
    let negotiated = crate::i18n::negotiate(&settings, uri, headers, &jar, user.as_ref());
    let locale = crate::i18n::locale_or_default(&settings, negotiated.as_ref());
    let caller = user;
    let ctx = HandlerCtx {
        path_params,
        query: parse_query(uri),
        body: parsed_body,
        // Never admin authority on an application's host, whatever the role.
        who: Caller::in_app(signed_in),
        locale,
        raw_body: None,
        raw_file: None,
        analytics_app: Some(Arc::new(scope)),
        client_ip,
    };
    let out = match handler(ctx).await {
        Ok(resp) => {
            apply_response(
                state,
                jar,
                session_token,
                SessionClient::of(headers).for_app(app),
                resp,
            )
            .await
        }
        Err(e) => {
            error_out(
                state,
                &e,
                Audience::for_app(&app.app),
                ep.method.as_str(),
                path,
                caller.as_ref(),
            )
            .await
        }
    };
    crate::i18n::with_language(out, negotiated.as_ref())
}

/// One of an application's static directories: the bytes of a file under
/// [`StaticDir::path`] in [`StaticDir::store`] (design §13.2).
///
/// A mount is **not a grant**. It says where in the URL space a store's
/// subdirectory appears; it does not say that everything under it is public.
/// Every read goes through the same [`sc_files::check_access`] the file manager
/// and the REST provider go through, as the *request's* user — so a file (or a
/// folder) closed to a guest is not served to one, and the refusal is the same
/// 404 an unknown path gets, because a 403 would confirm the file exists to
/// somebody not allowed to know.
///
/// The content type is [`sc_app::asset_content_type`], the code framework's own
/// answer, so a `.png` in a bundle and a `.png` in a static directory are served
/// identically. The response is the shared builder's ([`crate::file_response`]):
/// streamed, ranged, and validated by an ETag over size, time and path.
#[allow(clippy::too_many_arguments)]
async fn serve_static_dir(
    state: &AppState,
    app: &MountedApp,
    dir: &sc_app::StaticDir,
    rest: &str,
    method: &axum::http::Method,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> Response {
    // Every refusal below is this one: a path that escapes, a store this
    // application does not have, a file that is not there, and a file the
    // viewer may not read all say the same thing to the same stranger.
    let missing = || json_error(StatusCode::NOT_FOUND, "not found");

    if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return json_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "a static directory is read, not written",
        );
    }
    let Some(mut path) = dir.resolve(rest) else {
        return missing();
    };
    // A directory is served by its `index.html`, so a site of plain files — a
    // `none` application's — has a front page at `/`.
    if rest.is_empty() || rest.ends_with('/') {
        path = match path.is_empty() {
            true => "index.html".to_owned(),
            false => format!("{path}/index.html"),
        };
    }
    // The application's declared subset is the whole truth about which stores it
    // touches (§13.2): a directory naming a store outside it serves nothing,
    // whatever the record says. `save_application` refuses to store one.
    if !app.app.can_access_file_store(&dir.store) {
        return missing();
    }
    let Some(catalog) = state.apps.catalog() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "no catalog");
    };
    if !matches!(catalog.has_file_store(&dir.store.0), Ok(true)) {
        return missing();
    }

    // A caller the application does not let in (TODO F9) is served as nobody:
    // a file open to the public role is part of the sign-in surface (a page
    // and the assets it is drawn with), and every other file is refused.
    let signed_in = match app_caller(
        state,
        &app.app,
        jar,
        Some(Bearer::of(headers, method.as_str(), uri)),
        false,
    )
    .await
    {
        Ok(caller) => caller.signed_in,
        Err(rejection) => return *rejection,
    };
    // The viewer, from their session's proof (TODO-type-hardening H3.1).
    let caller = match &signed_in {
        Some(user) => sc_catalog::Principal::of(user),
        None => sc_catalog::Principal::anonymous(),
    };

    // The store with the viewer bound (TODO-code-quality Q3.6): the read is
    // checked by the store, against the floor the catalog reads (H3.2), not by
    // a call made beside it.
    let store = match sc_catalog::open_checked_store(catalog, &dir.store.0, &caller).await {
        Ok(store) => store,
        Err(e) => {
            log_failure("reading a static directory's file store", &e);
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "file store unreadable");
        }
    };
    let Ok(file) = store.serve(&path).await else {
        return missing();
    };

    // The shared builder (TODO F2, §2.2): streamed, with Range (so a video
    // seeks), the cheap ETag and the file's own name. The content type is the
    // framework's own answer, so a `.png` here and in a bundle are served alike.
    // Revalidated rather than cached blind: an admin who replaces a logo must
    // not have to explain a stale one, and the ETag makes the second request
    // cheap anyway.
    let file = file
        .content_type(sc_app::asset_content_type(&path))
        .cache_control("private, no-cache, must-revalidate");
    crate::file_response::serve(&file, method, uri, headers).await
}

/// An application's catalogue: `GET {mount}/i18n/{locale}.json` (§16.1, D7).
///
/// Served rather than bundled, which is the decision this route exists to keep:
/// an admin who fixes a mistranslation must not have to wait for a bundler, and
/// "translate this application into Spanish" must not be a deploy. The file
/// still lives in the admin's repository (or, for a Saltcorn UI app, in
/// `_fd_translations`) — it is just read at request time instead of compiled in.
/// The instance's shared catalogue is laid under it here (TODO F6), so lookup
/// is app → instance → key with no change to the generated client.
///
/// Three things make that affordable:
///
/// - **The per-mount cache.** The store is read once per locale per mount, and
///   the mount's cache is dropped when a translation is saved and is born empty
///   on a remount, so a `SIGHUP` re-reads without knowing this cache exists.
/// - **The ETag.** The catalogue is a static file to the browser, so the second
///   page load is a 304 with no body.
/// - **The locale guard.** An application with no locales answers 404 without
///   touching a file store or the database, which is what D11 promises. There is
///   no loading state to design around either: the key is the English source
///   text (D1), so the application renders correct English before the fetch
///   lands.
async fn app_i18n_catalog(
    state: &AppState,
    app: &MountedApp,
    tag: &str,
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
) -> Response {
    if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return json_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "a catalogue is read, not written; save a translation through the admin API",
        );
    }
    // Every refusal below is the same 404, deliberately: a locale this
    // application does not serve and a locale that is not a locale are both
    // "there is nothing here", and neither is worth a sentence that tells a
    // stranger which locales an application has.
    let missing = || {
        json_error(
            StatusCode::NOT_FOUND,
            format!("this application has no `{tag}` catalogue"),
        )
    };
    // The zero-cost check, first (D11).
    if !sc_app::app_is_translated(&app.app) {
        return missing();
    }
    let Ok(locale) = sc_i18n::Locale::parse(tag) else {
        return missing();
    };
    let enabled = match sc_app::app_locales(&app.app) {
        Ok(locales) => locales,
        Err(e) => {
            log_failure("reading an application's locales", &e);
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "this application's locales are misconfigured",
            );
        }
    };
    if !enabled.iter().any(|l| l.as_str() == locale.as_str()) {
        return missing();
    }

    let served = match app.cached_catalog(locale.as_str()) {
        Some(served) => served,
        None => {
            let Some(catalog) = state.apps.catalog() else {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "no catalog");
            };
            // The app's own catalogue over the instance's (TODO F6): a key the
            // app translates wins, and one it lacks or left blank is the
            // shared one. Merged here, so the client and `useT` never know.
            let messages = match sc_app::merged_app_catalogue(catalog, &app.app, &locale).await {
                Ok(Some(messages)) => messages,
                // Enabled but not yet translated is an *empty* catalogue rather
                // than a 404: the locale is one the application serves, and the
                // runtime that asked has a well-formed answer to cache. English
                // renders either way.
                Ok(None) => sc_i18n::Catalog::new(locale.clone()),
                Err(e) => {
                    log_failure("reading an application's catalogue", &e);
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "this application's catalogue could not be read",
                    );
                }
            };
            let body = match serde_json::to_vec(&messages.to_json()) {
                Ok(body) => Bytes::from(body),
                Err(e) => {
                    log_failure(
                        "serialising an application's catalogue",
                        &sc_error::Error::msg(e.to_string()),
                    );
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "this application's catalogue could not be read",
                    );
                }
            };
            let served = crate::apps::ServedCatalog::new(body);
            app.cache_catalog(locale.as_str(), served.clone());
            served
        }
    };

    let matched = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == served.etag));

    let mut response = if matched {
        StatusCode::NOT_MODIFIED.into_response()
    } else if method == axum::http::Method::HEAD {
        StatusCode::OK.into_response()
    } else {
        (StatusCode::OK, served.body.clone()).into_response()
    };
    let out = response.headers_mut();
    if let Ok(etag) = HeaderValue::from_str(&served.etag) {
        out.insert(header::ETAG, etag);
    }
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Ok(lang) = HeaderValue::from_str(locale.as_str()) {
        out.insert(header::CONTENT_LANGUAGE, lang);
    }
    // A catalogue changes when an admin saves one, and the ETag is what
    // notices. Caching it without revalidation would be the bundling this route
    // exists to avoid, one layer out.
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, must-revalidate"),
    );
    response
}

/// Who is calling an application: the session token the request carries and
/// who the request is served as — **the** function an application
/// authenticates with, for its REST providers, its pages, its static
/// directories, its uploads and its live socket alike, so no surface can be
/// more permissive than another.
///
/// A request the CSRF middleware let through without a token, for an endpoint
/// open to the public role (`anonymous`), is nobody's: its cookie is not read,
/// so the session it may carry lends it no authority. A token that names no
/// live session is an anonymous caller, and the token is returned anyway (a
/// REST response may need to clear its cookie).
///
/// The application's own access settings (TODO F9) are applied here: a caller
/// it does not let in is served as nobody, with [`AppCaller::refused`] saying
/// so, and a caller it does let in holds at most its `max_role`.
pub(crate) async fn app_caller(
    state: &AppState,
    app: &sc_app::Application,
    jar: &CookieJar,
    bearer: Option<Bearer<'_>>,
    anonymous: bool,
) -> std::result::Result<AppCaller, Box<Response>> {
    // An API token (TODO AT1), before the cookie and **instead of** it: a
    // bearer request is exempt from the CSRF check, so a cookie beside it must
    // lend it nothing, or the exemption would be a way round the check.
    //
    // Only a credential of ours is one: a proxy in front of an application
    // (oauth2-proxy) may forward a bearer token of its own, and such a request
    // is served by its cookie, as it was before applications took tokens.
    if let Some(bearer) = bearer
        && let Some(presented) = crate::security::bearer_token(bearer.headers)
        && is_feldspar_token(&presented)
    {
        let signed_in = app_token_user(state, app, bearer, &presented).await?;
        return Ok(admitted(state, app, None, Some(signed_in)).await);
    }
    let session = jar
        .get(SESSION_COOKIE)
        .filter(|_| !anonymous)
        .map(|c| c.value().to_owned());
    // Its own session, or one a shared sign-in cookie brings from the admin
    // host or another application (`crate::session::AppSession`): either is
    // the user here, at most at the application's `max_role`.
    let signed_in = match &session {
        Some(_) => crate::session::AppSession::of_request(&state.sessions, app.id.0, jar)
            .await
            .map_err(|failed| Box::new(failed.into_response()))?
            .map(crate::session::AppSession::into_user),
        None => None,
    };
    Ok(admitted(state, app, session, signed_in).await)
}

/// Whether a bearer credential is one of this server's API tokens, of either
/// kind, by its prefix.
fn is_feldspar_token(presented: &str) -> bool {
    presented.starts_with(sc_auth::APP_API_TOKEN_PREFIX)
        || presented.starts_with(sc_auth::TOKEN_PREFIX)
}

/// Where [`app_caller`] reads an API token from: the request's headers, with
/// its method and path for the audit line. `None` for a surface that takes a
/// session only — the live socket.
#[derive(Clone, Copy)]
pub(crate) struct Bearer<'a> {
    pub(crate) headers: &'a axum::http::HeaderMap,
    pub(crate) method: &'a str,
    pub(crate) path: &'a str,
}

impl<'a> Bearer<'a> {
    pub(crate) fn of(headers: &'a axum::http::HeaderMap, method: &'a str, uri: &'a Uri) -> Self {
        Bearer {
            headers,
            method,
            path: uri.path(),
        }
    }
}

/// The user an application token presented to `app` runs as, or the `401`
/// that says why it does not. An application that does not take tokens says
/// so without reading the token table.
async fn app_token_user(
    state: &AppState,
    app: &sc_app::Application,
    bearer: Bearer<'_>,
    presented: &str,
) -> std::result::Result<sc_auth::AuthenticatedUser, Box<Response>> {
    let locale = crate::i18n::locale_for_user(None);
    if !app.api_tokens_enabled() {
        sc_events::emit(
            "api_token_refused",
            sc_events::fields! { "app" => app.subdomain.as_str(), "status" => 401, "reason" => "the application accepts no API tokens" },
        );
        return Err(Box::new(bearer_refusal(t!(
            locale,
            "this application does not accept API tokens; an administrator can turn them on in its Security settings"
        ))));
    }
    let Some(catalog) = state.apps.catalog() else {
        return Err(Box::new(json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "no catalog for application APIs",
        )));
    };
    match sc_auth::authenticate_app_token(catalog, app.id.0, presented).await {
        Ok(caller) => {
            sc_log::log_info!(
                "API token [{}] ({}) of user {} on {}: {} {}",
                caller.token.label,
                caller.token.id,
                caller.user.id(),
                app.subdomain,
                bearer.method,
                bearer.path
            );
            Ok(caller.user)
        }
        Err(e) if e.auth_message().is_some() => {
            let why = e.auth_message().unwrap_or_default().to_owned();
            sc_log::log_info!(
                "API token refused on {}: {} {}: {why}",
                app.subdomain,
                bearer.method,
                bearer.path
            );
            // The reason is ours (unknown, revoked, expired), never the token.
            sc_events::emit(
                "api_token_refused",
                sc_events::fields! { "app" => app.subdomain.as_str(), "status" => 401, "reason" => why.as_str() },
            );
            Err(Box::new(bearer_refusal(why)))
        }
        Err(e) => {
            log_failure("could not check an API token", &e);
            Err(Box::new(json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not check the API token",
            )))
        }
    }
}

/// A `401` for a bearer credential that did not authenticate, with the
/// challenge RFC 6750 asks for.
fn bearer_refusal(why: impl Into<String>) -> Response {
    let why = why.into();
    let mut response = json_error(StatusCode::UNAUTHORIZED, why.clone());
    let challenge = format!(
        "Bearer realm=\"feldspar\", error=\"invalid_token\", error_description=\"{}\"",
        why.replace(['"', '\\'], "'")
    );
    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The caller `signed_in` is once `app` has admitted them (or not).
async fn admitted(
    state: &AppState,
    app: &sc_app::Application,
    session: Option<String>,
    signed_in: Option<sc_auth::AuthenticatedUser>,
) -> AppCaller {
    let (user, refused) = admit_caller(
        state,
        app,
        signed_in.clone().map(sc_auth::AuthenticatedUser::into_user),
    )
    .await;
    // The admitted user, still carrying the proof the session gave: admission
    // only ever lowers the role.
    let signed_in = match (&user, signed_in) {
        (Some(admitted), Some(signed_in)) => Some(signed_in.capped_at(admitted.role())),
        _ => None,
    };
    // What this request writes, it writes in this application.
    if let Some(changeset) = sc_catalog::changeset::current() {
        changeset.set_application(app.id.0);
    }
    AppCaller {
        session,
        user,
        signed_in,
        refused,
    }
}

/// The public id of the guest session a request to `app` carries, when it may
/// use one (TODO-payments P1.5, design C9): the application keeps guest
/// sessions, the caller is not signed in, and the request passed the CSRF check
/// — a mutating request that did not is served as a session-less anonymous
/// caller, the rule §7.3 has for a signed-in one. A cookie that names no live
/// session of this application — lapsed, ended, another application's — is
/// nobody.
pub(crate) async fn guest_session_for(
    state: &AppState,
    app: &sc_app::Application,
    jar: &CookieJar,
    anonymous: bool,
    signed_in: bool,
) -> Option<String> {
    if anonymous || signed_in || app.guest_session_days().is_none() {
        return None;
    }
    let token = jar.get(GUEST_COOKIE)?.value().to_owned();
    let catalog = state.apps.catalog()?;
    match sc_auth::guest_session(catalog, app.id.0, &token).await {
        Ok(found) => found.map(|g| g.public_id),
        Err(e) => {
            log_failure("guest session lookup failed", &e);
            None
        }
    }
}

/// [`sc_app::admit`] for a request: `(served as, refused)`. An application
/// with no access settings costs nothing here.
pub(crate) async fn admit_caller(
    state: &AppState,
    app: &sc_app::Application,
    user: Option<User>,
) -> (Option<User>, Option<Refused>) {
    if !app.is_gated() && !app.caps_role() {
        return (user, None);
    }
    let refused = match &user {
        Some(_) => Refused::SignedIn,
        None => Refused::Anonymous,
    };
    let evaluator = state.apps.evaluator();
    match sc_app::admit(app, user, evaluator.as_deref()).await {
        sc_app::Admission::Admitted(user) => (user, None),
        sc_app::Admission::Refused => (None, Some(refused)),
    }
}

/// The caller of one application request, as [`app_caller`] decided.
pub(crate) struct AppCaller {
    /// The session cookie's token, when the request carried one.
    pub(crate) session: Option<String>,
    /// Who the request is served as: the user, their role capped at the
    /// application's `max_role`; `None` when anonymous **or refused**.
    pub(crate) user: Option<User>,
    /// The same user with the proof their session gave
    /// ([`AuthenticatedUser`](sc_auth::AuthenticatedUser)), for a handler
    /// that is handed a [`Caller`].
    pub(crate) signed_in: Option<sc_auth::AuthenticatedUser>,
    /// `Some` when the application does not let this caller in. They may
    /// reach its sign-in surface, as nobody, and nothing else.
    pub(crate) refused: Option<Refused>,
}

/// Why an application does not let a caller in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Nobody is signed in, and the application does not admit the public.
    Anonymous,
    /// Somebody is signed in whose role or `access_if` the application
    /// refuses.
    SignedIn,
}

impl Refused {
    /// The answer to a request this caller may not make: a 401 inviting a
    /// sign-in, or a 403 saying the account may not use the application.
    pub(crate) fn response(self) -> Response {
        let locale = crate::i18n::locale_for_user(None);
        match self {
            Refused::Anonymous => json_error(
                StatusCode::UNAUTHORIZED,
                t!(
                    locale,
                    "sign in with an account that may use this application"
                ),
            ),
            Refused::SignedIn => json_error(
                StatusCode::FORBIDDEN,
                t!(locale, "your account may not use this application"),
            ),
        }
    }
}

/// Refuse a sign-in to `app` as `user` when the application does not let them
/// in (TODO F9): `Some(403)` before any session exists, so an account an
/// application refuses never holds one started there.
pub(crate) async fn refuse_sign_in(
    state: &AppState,
    app: &sc_app::Application,
    user: &User,
) -> Option<Response> {
    let (_, refused) = admit_caller(state, app, Some(user.clone())).await;
    refused.map(Refused::response)
}

/// An application's live socket: `GET {mount}/live` (TODO.md "Live updates"
/// L1.4). One per page, carrying every subscription it makes.
///
/// Three refusals are answered **before** the upgrade, with a status, because
/// a browser cannot read the body of a failed handshake: not an upgrade at all
/// (400), an `Origin` that is not this host's own (403), and a session store
/// that cannot answer (500). Who the caller is comes from [`app_caller`], the
/// function the application's REST API uses; an anonymous caller is let in
/// holding the public role, and every subscription decides for itself
/// ([`crate::live`]).
async fn app_live(
    state: &AppState,
    app: &Arc<MountedApp>,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
    client_ip: Option<std::net::IpAddr>,
    ws: Option<axum::extract::ws::WebSocketUpgrade>,
) -> Response {
    let Some(ws) = ws else {
        // The path is a socket's and the request is not one: an ordinary GET
        // here is a mistake worth naming rather than a 404 that looks like a
        // routing bug.
        return json_error(
            StatusCode::BAD_REQUEST,
            "this path is a WebSocket: connect to it with `ws:`/`wss:` rather than fetching it",
        );
    };
    if !upgrade_origin_allowed(headers) {
        return upgrade_origin_refused();
    }
    let AppCaller {
        session,
        user,
        refused,
        ..
    } = match app_caller(state, &app.app, jar, None, false).await {
        Ok(caller) => caller,
        Err(rejection) => return *rejection,
    };
    // A socket is not part of anybody's sign-in (TODO F9).
    if let Some(refused) = refused {
        return refused.response();
    }
    let Some(catalog) = state.apps.catalog().cloned() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "no catalog");
    };
    // The live mount is followed through remounts; a preview is what it is.
    let subdomain = app.app.subdomain.clone();
    let handle = match state.apps.get(&subdomain) {
        Some(mounted) if Arc::ptr_eq(&mounted, app) => crate::live::AppHandle::Mounted {
            apps: state.apps.clone(),
            subdomain: subdomain.clone(),
        },
        _ => crate::live::AppHandle::Fixed(app.clone()),
    };
    let env = crate::live::LiveEnv {
        hub: state.apps.live().hub().clone(),
        sessions: state.sessions.clone(),
        catalog,
        supervisor: state
            .apps
            .streams()
            .map(|streams| streams.supervisor().clone()),
        evaluator: state.apps.evaluator(),
        app: handle,
        subdomain,
        client_ip,
    };
    // A visitor's guest session, as the REST API would resolve it (TODO-payments
    // P2.8). An upgrade is a GET, and a cross-site one is refused above by its
    // `Origin`, which is what the CSRF check is for on a mutating request.
    let guest = match guest_session_for(state, &app.app, jar, false, user.is_some()).await {
        Some(public_id) => jar
            .get(GUEST_COOKIE)
            .map(|cookie| crate::live::GuestCaller {
                token: cookie.value().to_owned(),
                public_id,
            }),
        None => None,
    };
    // A session is held only when it named somebody: an anonymous caller with
    // a dead cookie has no session to be signed out of.
    let caller = crate::live::LiveCaller {
        session: session.filter(|_| user.is_some()),
        user,
        guest,
        origin: sc_catalog::current_origin(),
    };
    crate::live::live_upgrade(ws, env, caller)
}

/// The headers an application framework is shown (§8): what v1's patterns read,
/// `if-none-match` for a framework that answers its own files with an ETag, and
/// `user-agent` for a server-rendered page — and not the cookie, which is the
/// router's.
const APP_REQUEST_HEADERS: [&str; 5] = [
    "referer",
    "x-requested-with",
    "accept",
    "if-none-match",
    "user-agent",
];

/// The cookies an application framework is shown: every one but the server's
/// own. Those are named `sc_*` (the session, the CSRF token, the guest session,
/// a preview, an OAuth binding) or are the shared session cookie, and they are
/// credentials a page has no use for and must not be able to echo.
fn app_cookies(jar: &CookieJar) -> std::collections::BTreeMap<String, String> {
    jar.iter()
        .filter(|cookie| {
            let name = cookie.name();
            !name.starts_with("sc_") && name != sc_config::authentication::SHARED_SESSION_COOKIE
        })
        .map(|cookie| (cookie.name().to_owned(), cookie.value().to_owned()))
        .collect()
}

/// The [`AppRequest`] for one live request to an application's framework.
///
/// The body is read by its declared content type: a form's pairs, a JSON
/// document, or nothing. A JSON body that does not parse is refused here, as it
/// is for an API provider; any other body (an upload) is not a framework's yet.
fn app_request(
    state: &AppState,
    method: ApiMethod,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    body: &Bytes,
    user: Option<User>,
) -> std::result::Result<AppRequest, Box<Response>> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let body = if body.is_empty() {
        sc_app::RequestBody::Empty
    } else if content_type.starts_with("application/x-www-form-urlencoded") {
        sc_app::RequestBody::Form(parse_form(&String::from_utf8_lossy(body)))
    } else if content_type.starts_with("application/json") {
        match serde_json::from_slice(body) {
            Ok(value) => sc_app::RequestBody::Json(value),
            Err(e) => {
                return Err(Box::new(json_error(
                    StatusCode::BAD_REQUEST,
                    format!("invalid JSON body: {e}"),
                )));
            }
        }
    } else {
        sc_app::RequestBody::Empty
    };
    let mut req = AppRequest::new(method, uri.path());
    req.query = parse_query(uri).into_iter().collect();
    req.body = body;
    req.headers = APP_REQUEST_HEADERS
        .iter()
        .filter_map(|name| {
            let value = headers.get(*name)?.to_str().ok()?;
            Some(((*name).to_owned(), value.to_owned()))
        })
        .collect();
    req.user = user;
    // The application's own origin: a served host (TODO-code-quality Q4.2).
    req.base_url = served_host(headers)
        .map(|host| sc_catalog::PublicBaseUrl::new(state.secure_cookies, &host).into())
        .unwrap_or_default();
    Ok(req)
}

/// The header prefix a request presents a value to ownership formulas with:
/// `X-Sc-Request-Token: …` is `_request.token` (TODO-type-hardening H7.6).
/// A header rather than the query string, so a token stays out of access logs,
/// browser history and `Referer`.
pub const REQUEST_HEADER_PREFIX: &str = "x-sc-request-";

/// How many requests presenting a value one address may make: automatic, with
/// no setting, so a share link's token cannot be guessed at speed. Generous
/// beside a token's 122 random bits, and beside a page that presents its
/// token with each of a dozen calls.
pub const PRESENTED_VALUES_RATE: sc_ratelimit::Rate = sc_ratelimit::Rate {
    max: 120,
    window: std::time::Duration::from_secs(60),
};

/// The values a request presents, from its `X-Sc-Request-<key>` headers, or
/// the response refusing it: a name or a value that is not one (`400`), or
/// one request too many from this address (`429`).
fn presented_values(
    headers: &axum::http::HeaderMap,
    client_ip: Option<std::net::IpAddr>,
) -> Result<sc_expr::RequestValues, Box<Response>> {
    let mut pairs = Vec::new();
    for (name, value) in headers {
        let Some(key) = name.as_str().strip_prefix(REQUEST_HEADER_PREFIX) else {
            continue;
        };
        let Ok(value) = value.to_str() else {
            return Err(Box::new(json_error(
                StatusCode::BAD_REQUEST,
                format!("the `{}` header is not text", name.as_str()),
            )));
        };
        pairs.push((key.to_owned(), value.to_owned()));
    }
    let presented = sc_expr::RequestValues::new(pairs)
        .map_err(|e| Box::new(json_error(StatusCode::BAD_REQUEST, e.to_string())))?;
    if !presented.is_empty()
        && let Some(ip) = client_ip
        && let Err(limited) =
            sc_ratelimit::global().hit(&format!("presented:{ip}"), PRESENTED_VALUES_RATE)
    {
        let secs = limited.retry_after_secs();
        let mut response = json_error(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many requests presenting a value from this address; retry in {secs} s"),
        );
        if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return Err(Box::new(response));
    }
    Ok(presented)
}

/// `response` marked for nobody's cache but the caller's: it was computed
/// with a value the caller presented, so a shared cache must not hand it to
/// someone who did not.
fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

/// The attribute naming the URL scheme an application's native apps open
/// (`myshop`), which an event's `app.scheme` reports (TODO-payments P1.3).
pub const URL_SCHEME_ATTRIBUTE: &str = "url_scheme";

/// Where a request to `app` comes from: the application, at the base URL this
/// request reached it on, with its native apps' URL scheme
/// (TODO-payments P1.3, design C5).
fn request_origin(
    state: &AppState,
    app: &MountedApp,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> sc_catalog::Origin {
    let links = RequestLinks::new(state, headers);
    let scheme = app
        .app
        .attributes
        .get(URL_SCHEME_ATTRIBUTE)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    sc_catalog::Origin {
        app: Some(sc_catalog::CallingApp {
            id: app.app.id.0,
            url: sc_api::AppDirectory::own_origin(&links)
                .map(String::from)
                .unwrap_or_default(),
            scheme,
        }),
        session: None,
        // The visitor the request carried (TODO-web-analytics WA1.10): what a
        // write it makes carries to an action's argument and `visitor()`. Only
        // an id the browser already has: a write is not a reason to mint one.
        visitor: crate::visitor::Visitor::of(state, headers, jar)
            .id()
            .map(str::to_owned),
        request: sc_expr::RequestValues::default(),
    }
}

/// Where the visitor of a request is (TODO-web-analytics WA1.9): `peer` is the
/// socket's, whose headers are believed when it is a trusted proxy, and
/// `client` the client's address through the trusted proxies.
pub(crate) fn visitor_location(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    peer: Option<std::net::SocketAddr>,
    client: Option<std::net::IpAddr>,
) -> crate::location::Location {
    let trusted = peer.is_some_and(|p| state.trusted_proxies.contains(p.ip()));
    state
        .apps
        .visitor_location()
        .locate(headers, trusted, client)
}

/// Whether a `Set-Cookie` value sets one of the server's own cookies: an
/// `sc_*` name, or the shared session cookie's.
pub(crate) fn sets_server_cookie(value: &str) -> bool {
    let name = value.split_once('=').map_or(value, |(name, _)| name).trim();
    name.starts_with("sc_") || name == sc_config::authentication::SHARED_SESSION_COOKIE
}

/// The applications an application's API request can link to
/// ([`sc_api::AppDirectory`]): its own origin, and the origin of any other
/// application this server serves, reached the way this request was — same
/// scheme, same base domain, same port.
///
/// Only built for a request [`resolve_app`] matched to a served application,
/// so its `Host` is one of the served hosts ([`sc_catalog::TrustedHost::served`]),
/// and only a **served** subdomain has an origin: a link is never built to a
/// host a caller made up (TODO-code-quality Q4.2).
struct RequestLinks {
    secure: bool,
    host: Option<sc_catalog::TrustedHost>,
    base_domain: Option<Arc<String>>,
    apps: Arc<AppMounts>,
}

impl RequestLinks {
    fn new(state: &AppState, headers: &axum::http::HeaderMap) -> RequestLinks {
        RequestLinks {
            secure: state.secure_cookies,
            host: served_host(headers),
            base_domain: state.base_domain.clone(),
            apps: state.apps.clone(),
        }
    }
}

/// The `Host` of a request [`resolve_app`] matched to an application this
/// server serves, as a [`sc_catalog::TrustedHost`]; `None` when it has none.
fn served_host(headers: &axum::http::HeaderMap) -> Option<sc_catalog::TrustedHost> {
    headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|host| sc_catalog::TrustedHost::served(host).ok())
}

/// The origin of the application served at `subdomain`, reached the way this
/// request was.
pub(crate) fn app_origin(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    subdomain: &str,
) -> Option<String> {
    let links = RequestLinks::new(state, headers);
    sc_api::AppDirectory::app_origin(&links, subdomain).map(String::from)
}

/// The origin of `host`, which this server chose (a preview's), reached the way
/// this request was.
pub(crate) fn origin_of(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    host: &str,
) -> Option<String> {
    let host = sc_catalog::TrustedHost::configured(host).ok()?;
    let host = match served_host(headers) {
        Some(own) => host.on_port_of(&own),
        None => host,
    };
    Some(sc_catalog::PublicBaseUrl::new(state.secure_cookies, &host).into())
}

impl sc_api::AppDirectory for RequestLinks {
    fn own_origin(&self) -> Option<sc_catalog::PublicBaseUrl> {
        let host = self.host.as_ref()?;
        Some(sc_catalog::PublicBaseUrl::new(self.secure, host))
    }

    fn app_origin(&self, subdomain: &str) -> Option<sc_catalog::PublicBaseUrl> {
        let base = self.base_domain.as_deref()?;
        self.apps.get(subdomain)?;
        let name = if subdomain == sc_config::ROOT_SUBDOMAIN {
            base.to_owned()
        } else {
            format!("{subdomain}.{base}")
        };
        let host = sc_catalog::TrustedHost::configured(&name).ok()?;
        let host = match &self.host {
            Some(own) => host.on_port_of(own),
            None => host,
        };
        Some(sc_catalog::PublicBaseUrl::new(self.secure, &host))
    }

    fn app_identity(&self, subdomain: &str) -> Option<(uuid::Uuid, String)> {
        let mounted = self.apps.get(subdomain)?;
        Some((mounted.app.id.0, mounted.app.name.clone()))
    }
}

/// Stamp an application's own CSP onto its response (design §13.2).
pub(crate) fn with_csp(mut resp: Response, csp: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(csp) {
        resp.headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, value);
    }
    resp
}

/// Enforce auth, parse the request, run the handler, and apply its session
/// action — the full API request lifecycle for one matched endpoint.
#[allow(clippy::too_many_arguments)]
async fn handle_api(
    state: &AppState,
    ep: &Endpoint,
    path_params: HashMap<String, String>,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: CookieJar,
    client_ip: Option<std::net::IpAddr>,
    body: &Bytes,
) -> Response {
    // Who is calling, from the session cookie: admin authority only for an
    // administrator's session issued on the admin host (`crate::admin_session`).
    let session_token = jar.get(SESSION_COOKIE).map(|c| c.value().to_owned());
    let who = match Caller::on_admin_host(state, &jar).await {
        Ok(who) => who,
        Err(response) => return *response,
    };
    let user = who.user().cloned();

    // Enforce the endpoint's authorization requirement (design §7).
    if let Some(rejection) = enforce_auth(&ep.auth, user.as_ref()) {
        return rejection;
    }

    // Parse the JSON body (empty body → null).
    let parsed_body = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => {
                return json_error(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}"));
            }
        }
    };

    // Resolve the handler; unimplemented / non-Rust handlers are 501.
    let handler = match &ep.handler {
        HandlerRef::Named(name) => match state.handlers.get(name) {
            Some(h) => h.clone(),
            None => return json_error(StatusCode::NOT_IMPLEMENTED, "handler not implemented"),
        },
        HandlerRef::GuestCode { .. } | HandlerRef::Custom(_) => {
            return json_error(
                StatusCode::NOT_IMPLEMENTED,
                "custom handlers not yet supported",
            );
        }
    };

    // The locale, negotiated once for this request now that the user is known
    // (§16.1, D8), and `None` on a monolingual installation — which is what makes
    // this cost nothing there (D11).
    let settings = sc_i18n::active();
    let negotiated = crate::i18n::negotiate(&settings, uri, headers, &jar, user.as_ref());
    let locale = crate::i18n::locale_or_default(&settings, negotiated.as_ref());

    // As above: the event reports the route and the caller, and both move into
    // the handler's context.
    let caller = user;
    let ctx = HandlerCtx {
        raw_body: None,
        raw_file: None,
        analytics_app: None,
        client_ip,
        path_params,
        query: parse_query(uri),
        body: parsed_body,
        who,
        locale,
    };

    // Both arms carry the language headers: a refusal an admin reads is text in
    // a language too, and a cache in front of this must vary on the same things
    // whether the answer was a 200 or a 403.
    let out = match handler(ctx).await {
        Ok(resp) => {
            apply_response(state, jar, session_token, SessionClient::of(headers), resp).await
        }
        Err(e) => {
            error_out(
                state,
                &e,
                Audience::Admin,
                ep.method.as_str(),
                uri.path(),
                caller.as_ref(),
            )
            .await
        }
    };
    crate::i18n::with_language(out, negotiated.as_ref())
}

/// Check a user against an [`AuthRequirement`]. Returns `Some(rejection)` when
/// the request is not authorized, `None` when it may proceed.
pub(crate) fn enforce_auth(auth: &AuthRequirement, user: Option<&User>) -> Option<Response> {
    // A caller who passes is answered before the locale is asked for: the
    // overwhelmingly common call costs what it always did.
    if auth.admits(user) {
        return None;
    }
    // Two sentences a person reads, in the language that person reads (§16.1,
    // D5). The locale is the signed-in user's, which is all this function is
    // given and all a refusal needs — see `i18n::locale_for_user`.
    let locale = crate::i18n::locale_for_user(user);
    Some(match user {
        None => json_error(
            StatusCode::UNAUTHORIZED,
            t!(locale, "authentication required"),
        ),
        Some(_) => json_error(StatusCode::FORBIDDEN, t!(locale, "insufficient privilege")),
    })
}

/// Turn a [`HandlerResponse`] into an HTTP response, applying its session action
/// (start/end) to the cookie jar and the store.
///
/// This is also where the **`login` event** is raised (§10.2), because it is the
/// one place a session actually starts: the admin API's login and an
/// application's own both come through here, so a trigger that records logins
/// sees both without either handler knowing triggers exist.
async fn apply_response(
    state: &AppState,
    jar: CookieJar,
    session_token: Option<String>,
    client: SessionClient,
    resp: HandlerResponse,
) -> Response {
    let status = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::OK);
    let SessionCookies { jar, stale } =
        match apply_session(state, jar, session_token, client, resp.session).await {
            Ok(cookies) => cookies,
            Err(rejection) => return *rejection,
        };
    // A response that *is* a file: the bytes under their own content type, named
    // so a browser's save dialog offers the right thing. There is no JSON body to
    // send alongside them, which is why this is a separate arm rather than a
    // header on the one below.
    if let Some(file) = resp.download {
        let mut out = match &file.body {
            crate::handler::DownloadBody::Bytes(bytes) => {
                (status, jar, stale, bytes.clone()).into_response()
            }
            // Streamed from the spool file with its length known, so the
            // browser shows progress and the file is never read whole. The
            // stream owns the file (and, where it could not be unlinked, the
            // guard that deletes it), so a download that is abandoned half-way
            // frees it as surely as one that finishes.
            crate::handler::DownloadBody::File(spooled) => {
                let Some((handle, guard)) = spooled.take() else {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "this download has already been sent",
                    );
                };
                use futures::StreamExt;
                let reader: sc_files::BoxAsyncRead = Box::new(tokio::fs::File::from_std(handle));
                let body = axum::body::Body::from_stream(sc_files::read_chunks(reader).map(
                    move |chunk| {
                        let _keep = &guard;
                        chunk
                    },
                ));
                let mut out = (status, jar, stale, body).into_response();
                out.headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(spooled.size()));
                out
            }
        };
        if let Ok(value) = HeaderValue::from_str(&file.content_type) {
            out.headers_mut().insert(header::CONTENT_TYPE, value);
        }
        // A download with no name is not for saving (a map's vector tile), so
        // it is not marked as an attachment. A name is a `DownloadName`, so it
        // renders as a header whatever it was built from (security review
        // 2026-11 D7): no quote or CR/LF of its can reach the header.
        if let Some(name) = &file.filename {
            out.headers_mut()
                .insert(header::CONTENT_DISPOSITION, name.header_value(true));
        }
        return out;
    }
    // A throttled answer (TODO F4.4) says when to come back in the header a
    // client reads, as well as in the body.
    let retry_after = (status == StatusCode::TOO_MANY_REQUESTS)
        .then(|| resp.body.get("retry_after").and_then(Value::as_u64))
        .flatten();
    let mut out = (status, jar, stale, Json(resp.body)).into_response();
    if let Some(secs) = retry_after {
        out.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    }
    out
}

/// Apply a [`SessionAction`] to the cookie jar and the session store: the half of
/// [`apply_response`] an application framework's response goes through too, so
/// there is one session story (TODO "Saltcorn UI" §8).
///
/// A signed-in session's cookie lasts as long as the session (a `Max-Age` of its
/// lifetime) unless Settings → Authentication turned that off or the sign-in
/// left "Remember me" unticked ([`SessionAction::StartUntilBrowserCloses`]);
/// then it ends when the browser closes (TODO A1.1). A native app's lasts as
/// long as the session whatever the setting says, because an app's cookie
/// store may drop a session cookie whenever the app closes. `client` says who
/// the cookie is for, and the request's host is what a shared session cookie is
/// scoped from ([`session_cookie_domain`]).
///
/// `Err` is the response to send instead, when a session could not be started.
pub(crate) async fn apply_session(
    state: &AppState,
    jar: CookieJar,
    session_token: Option<String>,
    client: SessionClient,
    session: SessionAction,
) -> std::result::Result<SessionCookies, Box<Response>> {
    let host = client.host.as_deref();
    let domain = session_cookie_domain(state, host);
    // A response that sets or clears the session cookie also expires it in the
    // scope it is *not* in now. Both can be in the browser at once — the scope
    // changed since one was set (Settings → Authentication) — and a request then
    // carries two `sc_session`s, of which the server reads one. Clearing the
    // other on every login and logout is what keeps a stale one from shadowing
    // the session that was just started, or outliving the one just ended. A
    // request that carried no session cookie has none in either scope, so its
    // response says nothing about the other.
    let carried = jar.get(SESSION_COOKIE).is_some();
    // "Remember me" unticked is a sign-in like any other but for its cookie.
    let remember = match &session {
        SessionAction::StartUntilBrowserCloses(_) => false,
        SessionAction::StartVerified { remember, .. } => *remember,
        _ => true,
    };
    let stale = || {
        if !carried {
            return None;
        }
        let other = match &domain {
            Some(_) => None,
            None => Some(base_domain_of(state, host)?),
        };
        let cookie = session_cookie_removal(other.as_deref());
        HeaderValue::from_str(&cookie.encoded().to_string())
            .ok()
            .map(|value| (header::SET_COOKIE, value))
    };
    let cookies = |jar: CookieJar| SessionCookies {
        jar,
        stale: AppendHeaders(stale()),
    };
    // An account the application does not let in (TODO F9) is refused here,
    // before a session exists — whichever way it signed in: a password, a
    // rendered form, an identity provider.
    if let (Some(user), Some(app)) = (session.starts(), &client.app)
        && let Some(refusal) = refuse_sign_in(state, &app.app, user).await
    {
        return Err(Box::new(refusal));
    }
    // A sign-in by an account with two-factor authentication on, or whose role
    // requires it, gets a challenge here instead of a session (design §7.2).
    // A session starts from a `FullyAuthenticated` alone, and the half of a
    // sign-in a `Start` carries becomes one only here, by way of the
    // second-factor decision (security review 2026-11, §2): no way of signing
    // in can skip it. `StartVerified` is a sign-in that has answered it, or a
    // named waiver.
    let (session, starting) = match session {
        SessionAction::Start(signing_in) | SessionAction::StartUntilBrowserCloses(signing_in) => {
            let who = crate::second_factor::challenge_for(state, &client, signing_in, remember)
                .await
                .map_err(Box::new)?;
            (SessionAction::Keep, Some(who))
        }
        SessionAction::StartVerified { who, .. } => (SessionAction::Keep, Some(who)),
        other => (other, None),
    };
    // Read from the store for a sign-in rather than believed from this process,
    // so a lifetime saved on another node applies here too.
    let policy = match &starting {
        Some(_) => state.apps.current_session_policy().await,
        None => crate::apps::SessionPolicy {
            ttl: state.apps.session_ttl(),
            persistent: state.apps.persistent_session_cookie(),
        },
    };
    let ttl = policy.ttl;
    if let Some(who) = starting {
        let user = who.user().clone();
        let identity = who.identity().cloned();
        // Bound to the host that issued it (security review #15): an
        // application's session is never admin authority on the admin host,
        // and names the one application it was issued by (2026-11, §2).
        return match state.sessions.start(who, ttl, client.scope()).await {
            Ok(token) => {
                // The session the request arrived with is replaced, not joined:
                // the cookie is about to name the new one, so leaving the old one
                // live would leave a credential nobody can present and nobody can
                // withdraw. That is what makes `becomeUser` a swap — the admin
                // session that authorised it does not survive behind the session
                // it turned into.
                //
                // A failed logout is logged rather than failing the sign-in: the
                // new session already exists and the cookie stops naming the old
                // one, so the old token is one no browser presents any more, and
                // it expires with its lifetime. Refusing here would instead leave
                // the caller holding the old session *and* a new one nobody
                // withdrew.
                if let Some(previous) = &session_token
                    && let Err(e) = state.sessions.logout(previous).await
                {
                    log_failure(
                        "could not end the session a sign-in replaced; it stays valid \
                             until it expires",
                        &e,
                    );
                }
                // A guest who signs in or signs up in the same browser stops
                // being a guest (TODO-payments P1.6): the guest session ends, its
                // cookie goes, and the `login` event says which one it was, so
                // the application's trigger can move the guest's rows to the
                // account. Holding the cookie is what proves it is the same
                // buyer; an email address would not.
                let (jar, guest) = end_guest_session_at_sign_in(state, jar, &client).await;
                // After the session exists, not before: an event that says
                // someone logged in must not fire for a login that then failed.
                fire_login(state, &user, guest.as_deref(), identity).await;
                let mut cookie = session_cookie(state, token, domain.as_deref());
                if remember && (policy.persistent || client.native) {
                    persist(&mut cookie, ttl);
                }
                Ok(cookies(jar.add(cookie)))
            }
            // The account's credentials changed while it signed in.
            Err(e) if e.auth_message().is_some() => Err(Box::new(json_error(
                StatusCode::UNAUTHORIZED,
                e.auth_message().unwrap_or("sign in again").to_owned(),
            ))),
            Err(e) => {
                log_failure("could not start session", &e);
                Err(Box::new(json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not start session",
                )))
            }
        };
    }
    Ok(match session {
        SessionAction::Keep
        | SessionAction::Start(_)
        | SessionAction::StartUntilBrowserCloses(_)
        | SessionAction::StartVerified { .. } => SessionCookies {
            jar,
            stale: AppendHeaders(None),
        },
        SessionAction::End => {
            if let Some(token) = &session_token
                && let Err(e) = state.sessions.logout(token).await
            {
                log_failure(
                    "could not end the session at logout; it stays valid until it expires",
                    &e,
                );
            }
            cookies(jar.remove(session_cookie_removal(domain.as_deref())))
        }
        // Somebody else's sessions (or, if the admin named themselves, their own
        // — in which case the cookie they still hold simply stops resolving).
        // The jar is untouched either way: this response is about an account, not
        // about this request's session.
        SessionAction::EndUser(user_id) => {
            if let Err(e) = state.sessions.end_user_sessions(user_id).await {
                log_failure("could not end the user's sessions", &e);
            }
            SessionCookies {
                jar,
                stale: AppendHeaders(None),
            }
        }
        SessionAction::EndAll => {
            if let Err(e) = state.sessions.end_all_sessions().await {
                log_failure("could not end every session", &e);
            }
            cookies(jar.remove(session_cookie_removal(domain.as_deref())))
        }
        // Accounts whose credentials changed (security review 2026-11, H2.3):
        // their epochs are raised already, so every node refuses their older
        // sessions; this ends them here — the rows, this node's cached copies
        // and its live sockets. The caller's own cookie stops resolving when
        // it was one of them.
        SessionAction::CredentialsChanged(changes) => {
            for changed in changes {
                if let Err(e) = state.sessions.bump_epoch(changed, None).await {
                    log_failure(
                        "could not end the sessions a credential change outdated",
                        &e,
                    );
                }
            }
            SessionCookies {
                jar,
                stale: AppendHeaders(None),
            }
        }
        // A guest session's cookie (TODO-payments P1.5): the application's own,
        // so set on the host the request reached and never on the shared
        // cookie domain, and **persistent** — `Max-Age` is the guest session's
        // lifetime — so the basket survives closing the browser. `SameSite=
        // Strict` and `HttpOnly`, as a signed-in session's is.
        SessionAction::StartGuest {
            token,
            max_age_secs,
        } => {
            let mut cookie = build_cookie(GUEST_COOKIE, token, true, state.secure_cookies);
            cookie.set_max_age(time::Duration::seconds(max_age_secs));
            SessionCookies {
                jar: jar.add(cookie),
                stale: AppendHeaders(None),
            }
        }
    })
}

/// End the guest session a signing-in request carries, if it carries one for
/// the application it is signing in to (TODO-payments P1.6): the jar without
/// its cookie, and the public id it had — what the `login` event's payload
/// names as `guest_session`.
async fn end_guest_session_at_sign_in(
    state: &AppState,
    jar: CookieJar,
    client: &SessionClient,
) -> (CookieJar, Option<String>) {
    let (Some(app), Some(catalog), Some(cookie)) = (
        client.app.as_ref(),
        state.apps.catalog(),
        jar.get(GUEST_COOKIE).cloned(),
    ) else {
        return (jar, None);
    };
    let removal = || {
        let mut gone = Cookie::build((GUEST_COOKIE, "")).path("/").build();
        gone.make_removal();
        gone
    };
    match sc_auth::guest_session(catalog, app.app.id.0, cookie.value()).await {
        Ok(Some(guest)) => {
            if let Err(e) = sc_auth::end_guest_session(catalog, cookie.value()).await {
                log_failure("could not end the guest session at sign-in", &e);
            }
            (jar.remove(removal()), Some(guest.public_id))
        }
        // Lapsed, or another application's: nothing to hand over, and a cookie
        // that names nothing is cleared rather than carried on.
        Ok(None) => (jar.remove(removal()), None),
        Err(e) => {
            log_failure("guest session lookup failed at sign-in", &e);
            (jar, None)
        }
    }
}

/// What [`apply_session`] leaves for the response: the jar, and the session
/// cookie of the other scope to expire, which the jar cannot hold because it
/// keeps one cookie per name.
pub(crate) struct SessionCookies {
    pub(crate) jar: CookieJar,
    pub(crate) stale: AppendHeaders<Option<(header::HeaderName, HeaderValue)>>,
}

/// What [`apply_session`] needs to know about the request a session cookie is
/// set or cleared for.
#[derive(Default)]
pub(crate) struct SessionClient {
    /// [`is_native_client`] of the request.
    native: bool,
    /// The request's `Host`, for scoping a shared session cookie.
    host: Option<String>,
    /// The application the session would be started on, whose access settings
    /// a sign-in must pass (TODO F9); `None` on the admin host.
    app: Option<Arc<MountedApp>>,
    /// Where a browser is sent on once it is signed in, for a sign-in made by
    /// a page rather than by a client's code — a rendered form, an identity
    /// provider. A second factor is then asked for on a page of its own
    /// ([`crate::second_factor`]), which comes back here; `None`, it is asked
    /// for in the JSON the client reads.
    pub(crate) page_return: Option<String>,
}

impl SessionClient {
    /// The client a request's headers describe.
    pub(crate) fn of(headers: &axum::http::HeaderMap) -> SessionClient {
        SessionClient {
            native: is_native_client(headers),
            host: headers
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .map(str::to_owned),
            app: None,
            page_return: None,
        }
    }

    /// The same client, signed in by a page that goes on to `path` once it is.
    pub(crate) fn returning_to(mut self, path: impl Into<String>) -> SessionClient {
        self.page_return = Some(path.into());
        self
    }

    /// The same client, signing in to `app`.
    pub(crate) fn for_app(mut self, app: &Arc<MountedApp>) -> SessionClient {
        self.app = Some(Arc::clone(app));
        self
    }

    /// The host scope a session this client starts is issued for: an
    /// application's when it signs in to one, the admin host's otherwise.
    pub(crate) fn scope(&self) -> sc_auth::SessionScope {
        match &self.app {
            Some(app) => sc_auth::SessionScope::App(app.app.id.0),
            None => sc_auth::SessionScope::Admin,
        }
    }
}

/// The base domain — or local network domain — that `host` is, or is under:
/// where a shared session cookie for a request to `host` is scoped. `None` for
/// a host under none of them (an IP address, a server with no base domain).
pub(crate) fn base_domain_of(state: &AppState, host: Option<&str>) -> Option<String> {
    let name = crate::admin_host::hostname(host?);
    let base = state.base_domain.as_deref()?;
    std::iter::once(base.as_str())
        .chain(local_network_domain(&name, Some(base.as_str())))
        .find(|base| {
            name.eq_ignore_ascii_case(base)
                || name.len().checked_sub(base.len() + 1).is_some_and(|dot| {
                    name.as_bytes()[dot] == b'.' && name[dot + 1..].eq_ignore_ascii_case(base)
                })
        })
        .map(|base| base.to_ascii_lowercase())
}

/// The `Domain` of the session cookie a request to `host` is given: its base
/// domain when Settings → Authentication shares the session cookie between
/// applications, so one sign-in reaches the admin UI and every application;
/// otherwise `None`, a host-only cookie, which no other application is sent.
fn session_cookie_domain(state: &AppState, host: Option<&str>) -> Option<String> {
    if !state.apps.shared_session_cookie() {
        return None;
    }
    base_domain_of(state, host)
}

/// The session cookie naming `token`, scoped to `domain` (host-only for `None`).
pub(crate) fn session_cookie(
    state: &AppState,
    token: String,
    domain: Option<&str>,
) -> Cookie<'static> {
    let mut cookie = build_cookie(SESSION_COOKIE, token, true, state.secure_cookies);
    if let Some(domain) = domain {
        cookie.set_domain(domain.to_owned());
    }
    cookie
}

/// Make a session cookie outlive the browser: a `Max-Age` of the session's
/// lifetime `ttl`, so the browser keeps it exactly as long as the server
/// honours the session. `Expires` goes with it for a client that reads only
/// that.
fn persist(cookie: &mut Cookie<'static>, ttl: chrono::Duration) {
    let secs = ttl.num_seconds();
    cookie.set_max_age(time::Duration::seconds(secs));
    cookie.set_expires(time::OffsetDateTime::now_utc() + time::Duration::seconds(secs));
}

/// The cookie that expires the session cookie scoped to `domain`.
pub(crate) fn session_cookie_removal(domain: Option<&str>) -> Cookie<'static> {
    let mut cookie = Cookie::build((SESSION_COOKIE, "")).path("/").build();
    if let Some(domain) = domain {
        cookie.set_domain(domain.to_owned());
    }
    cookie.make_removal();
    cookie
}

/// Whether a path belongs to the file-store IDE (design §12.1).
///
/// `/ide` and `/ide/` are both the IDE itself; everything else under the prefix
/// is one of its assets. A path that merely *starts* with the letters —
/// `/ideas` — is not the IDE's, hence the boundary check.
fn is_ide_path(path: &str) -> bool {
    path.strip_prefix(IDE_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Serve the file-store IDE: its bundle, admin-only, under its own CSP.
///
/// Three things distinguish this from [`serve_static`], and each is a §12.1
/// decision rather than an implementation detail:
///
/// 1. **It requires an admin session.** The SPA bundle is public because the login
///    screen is *in* it; the IDE is reached only from an admin UI the caller must
///    already have logged into, so there is no reason to serve twelve megabytes of
///    editor to an anonymous request. A navigation without a session is redirected
///    to the admin UI (where logging in is possible); anything else — an asset
///    fetch whose session expired — gets the ordinary auth rejection.
/// 2. **It has its own CSP.** [`IDE_CONTENT_SECURITY_POLICY`] is set on the
///    response, which the `if_not_present` layer then leaves alone, so relaxing the
///    policy for the workbench does not relax it for the admin UI.
/// 3. **It falls back to its own bootstrap document**, not the SPA's.
async fn serve_ide(
    state: &AppState,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> Response {
    if let Err(refused) = AdminSession::of_request(state, headers, jar).await {
        // A browser navigation gets sent somewhere it can act on the problem; a
        // fetch gets the JSON rejection it can report.
        if accepts_html(headers) {
            return Redirect::to("/").into_response();
        }
        return refused.into_response();
    }

    // `/ide/assets/main-a1b2c3.js` is `assets/main-a1b2c3.js` within the bundle,
    // and `/ide` or `/ide/` is its document.
    let rest = uri
        .path()
        .strip_prefix(IDE_PREFIX)
        .filter(|rest| !rest.is_empty())
        .unwrap_or("/");
    let mut response = None;
    if let Some(dir) = &state.ide_dir {
        response = serve_file(dir.as_ref().as_path(), rest).await;
    }
    // Nothing there: a 404, for the document as much as for an asset. There is no
    // fallback document, and that is the point — the SPA has one so a client-routed
    // deep link still loads the bundle, while the IDE has no client-side routes to
    // deep-link into (a store is a query parameter, §12.1). A document served in
    // answer to a request for one of the bundle's modules is HTML where the browser
    // expected a module: it refuses it on its MIME type and renders a blank page, so
    // the fallback would hide the very thing it was meant to explain.
    let mut response = response.unwrap_or_else(|| {
        json_error(
            StatusCode::NOT_FOUND,
            "the file-store IDE bundle is not built (run `npm ci && npm run build` in ui/ide)",
        )
    });
    set_cache_control(&mut response, rest);
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(IDE_CONTENT_SECURITY_POLICY),
    );
    response
}

/// Whether a path belongs to the Analytics UI — `/analytics`, `/analytics/`
/// or anything under it, and not `/analyticsfoo`.
fn is_analytics_path(path: &str) -> bool {
    path.strip_prefix(ANALYTICS_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Serve the Analytics UI (analytics TODO A1.14): its bundle, admin-only, under
/// its own CSP — [`serve_ide`]'s three decisions, for its reasons.
///
/// The bundle routes on the URL's hash (`/analytics/#/w/…`), so the document is
/// only ever `/analytics/`; anything else under the prefix is an asset or a
/// 404. The session is the admin UI's own cookie, so a signed-in admin is
/// signed in here; a navigation without a session goes to the admin UI to sign
/// in, and a signed-in user who is not an admin gets the refusal.
async fn serve_analytics(
    state: &AppState,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
) -> Response {
    if let Err(refused) = AdminSession::of_request(state, headers, jar).await {
        if refused.is_anonymous() && accepts_html(headers) {
            return Redirect::to("/").into_response();
        }
        return refused.into_response();
    }
    let rest = uri
        .path()
        .strip_prefix(ANALYTICS_PREFIX)
        .filter(|rest| !rest.is_empty())
        .unwrap_or("/");
    let mut response = None;
    if let Some(dir) = &state.analytics_dir {
        response = serve_file(dir.as_ref().as_path(), rest).await;
    }
    let mut response = response.unwrap_or_else(|| {
        json_error(
            StatusCode::NOT_FOUND,
            "the Analytics UI bundle is not built (run `npm ci && npm run build` in ui/analytics)",
        )
    });
    set_cache_control(&mut response, rest);
    if !is_hashed_asset(rest) {
        // The document is `no-store`, not just `no-cache`: a page kept for
        // Back/Forward is the build it was loaded with, and the Analytics UI is
        // a page people leave (its **Admin** link) and come back to.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(crate::analytics_app::DOCUMENT_CACHE_CONTROL),
        );
    }
    let policy = crate::security::analytics_content_security_policy(&map_hosts(state).await);
    let policy = HeaderValue::from_str(&policy)
        .unwrap_or_else(|_| HeaderValue::from_static(ANALYTICS_CONTENT_SECURITY_POLICY));
    response
        .headers_mut()
        .insert(header::CONTENT_SECURITY_POLICY, policy);
    response
}

/// The origins the Analytics UI's maps may load a base map from (analytics
/// TODO A5.6): Analytics → Settings → Base maps, read per response as the MCP switches are, so a
/// changed base map is served on the next page load rather than after a
/// restart. A server without a catalog, or one whose settings do not read,
/// uses the default base map's.
async fn map_hosts(state: &AppState) -> Vec<String> {
    let settings = match state.apps.catalog() {
        Some(catalog) => sc_config::map_settings(catalog).await.unwrap_or_else(|e| {
            sc_log::log_warn!("the map settings do not read, so the default base map is used: {e}");
            sc_config::MapSettings::default()
        }),
        None => sc_config::MapSettings::default(),
    };
    settings.hosts()
}

/// Serve the builder (TODO "The builder" §2): its documents and assets under
/// [`BUILDER_PREFIX`](crate::builder::BUILDER_PREFIX), and `/files/serve/*` for
/// its canvas. Admin-only, for the IDE's reasons: a navigation without a session
/// goes to the admin UI, anything else gets the auth rejection.
async fn serve_builder(
    state: &AppState,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
    csrf: Option<String>,
) -> Response {
    let admin = match AdminSession::of_request(state, headers, jar).await {
        Ok(admin) => admin,
        Err(refused) => {
            if accepts_html(headers) {
                return Redirect::to("/").into_response();
            }
            return refused.into_response();
        }
    };
    let user = admin.user().clone().into_user();
    let admin = crate::admin_session::Admin::from(admin);
    let env = crate::builder::BuilderEnv {
        bundle: state.builder_dir.as_deref().map(PathBuf::as_path),
        apps: &state.apps,
        base_domain: state.base_domain.as_deref().map(String::as_str),
        secure: state.secure_cookies,
        admin: &admin,
    };
    if crate::builder::is_files_serve_path(uri.path()) {
        return crate::builder::redirect_file(&env, uri, headers).await;
    }
    crate::builder::serve_builder(&env, uri, headers, &user, csrf.as_deref().unwrap_or("")).await
}

/// Whether a request is a browser navigation rather than a programmatic fetch.
fn accepts_html(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"))
}

/// Serve a file from the static bundle, falling back to the bundle's own
/// `index.html` (history fallback) when there is no matching file.
///
/// The document is the bundle's, not a constant here, because it is the only
/// thing that knows the hashed names of the assets it links. A client-routed
/// deep link therefore boots the *same* build a hit on `/` does, and the two
/// cannot drift apart across a rebuild.
async fn serve_static(state: &AppState, uri: &Uri) -> Response {
    if let Some(dir) = &state.static_dir {
        let dir = dir.as_ref().as_path();
        if let Some(mut response) = serve_file(dir, uri.path()).await {
            set_cache_control(&mut response, uri.path());
            return response;
        }
        if let Some(mut response) = serve_file(dir, "/index.html").await {
            set_cache_control(&mut response, "/index.html");
            return response;
        }
    }
    let mut response = (
        StatusCode::OK,
        crate::html_page::html(sc_expr::html::SafeHtml::trusted(BOOTSTRAP_HTML)),
    )
        .into_response();
    set_cache_control(&mut response, "/index.html");
    response
}

/// One file out of a built bundle, or `None` if the bundle has no such file.
pub(crate) async fn serve_file(dir: &std::path::Path, path: &str) -> Option<Response> {
    let request = Request::builder().uri(path).body(Body::empty()).ok()?;
    // `ServeDir`'s error type is `Infallible`, so a match (not `if let`) keeps
    // the compiler from flagging an irrefutable pattern.
    match ServeDir::new(dir).oneshot(request).await {
        Ok(response) if response.status() != StatusCode::NOT_FOUND => Some(response.map(Body::new)),
        _ => None,
    }
}

/// Tell the browser how long it may keep what it was just given.
///
/// This is the half of content-hashed filenames that does the work: without it
/// a rebuilt bundle is a rebuilt bundle the browser never asks for, and an
/// admin reloads a page that is still running last week's build.
fn set_cache_control(response: &mut Response, path: &str) {
    let value = if is_hashed_asset(path) {
        IMMUTABLE_CACHE_CONTROL
    } else {
        REVALIDATE_CACHE_CONTROL
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
}

/// Map an HTTP method token to the endpoint model's [`ApiMethod`].
fn map_method(method: &str) -> Option<ApiMethod> {
    match method {
        "GET" => Some(ApiMethod::Get),
        "POST" => Some(ApiMethod::Post),
        "PUT" => Some(ApiMethod::Put),
        "PATCH" => Some(ApiMethod::Patch),
        "DELETE" => Some(ApiMethod::Delete),
        _ => None,
    }
}

/// Whether `path` is an Analytics application's API.
fn is_analytics_api(app: &MountedApp, path: &str) -> bool {
    app.app.framework.name == sc_analytics::app::ANALYTICS_FRAMEWORK
        && (path == "/api" || path.starts_with("/api/"))
}

/// Map a domain error to an HTTP status.
///
/// The specific request-level variants get their conventional codes; everything
/// else is decided by the §16 [`ErrorKind`] split, so an **Application** error
/// (bad configuration or app code the admin must fix — e.g. a failed build,
/// carrying the bundler's diagnostics) is a client-fixable `422`, while a
/// **System** error (a bug or infrastructure failure to report) is a `500`.
pub(crate) fn error_status(err: &Error) -> StatusCode {
    match err.repr() {
        Repr::NotFound(_) => StatusCode::NOT_FOUND,
        Repr::Invalid(_) => StatusCode::BAD_REQUEST,
        Repr::Auth(_) => StatusCode::UNAUTHORIZED,
        _ => match err.kind() {
            ErrorKind::Application => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorKind::System => StatusCode::INTERNAL_SERVER_ERROR,
        },
    }
}

/// Parse a query string into key/value pairs, **in order and with duplicates
/// kept**.
///
/// Both properties are load-bearing rather than incidental: the REST read syntax
/// spells a range as two values under one key
/// (`?published=gte.2020&published=lt.2024`), so a map here would silently drop
/// one of a caller's filters — and a dropped filter is rows they did not ask
/// for. Values are percent-decoded (and `+` read as a space, as
/// `application/x-www-form-urlencoded` and `URLSearchParams` write it), so what
/// a handler reads is what the caller wrote.
pub(crate) fn parse_query(uri: &Uri) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(query) = uri.query() {
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let mut kv = pair.splitn(2, '=');
            let key = form_decode(kv.next().unwrap_or(""));
            let value = form_decode(kv.next().unwrap_or(""));
            out.push((key, value));
        }
    }
    out
}

/// Decode one form-urlencoded component: `+` is a space, `%XX` is a byte.
///
/// A malformed escape (`%zz`, or a `%` at the end) is left as written rather
/// than rejected: it is one character of one query parameter, and the endpoint
/// that reads it is in a better position to say what is wrong with it than a
/// parser that knows only that a `%` was not followed by two hex digits.
/// The pairs of a form-encoded body, decoded as a query string's are: order and
/// repeats kept.
pub(crate) fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let mut kv = pair.splitn(2, '=');
            (
                form_decode(kv.next().unwrap_or("")),
                form_decode(kv.next().unwrap_or("")),
            )
        })
        .collect()
}

pub(crate) fn form_decode(s: &str) -> String {
    percent_decode(s, true)
}

/// One path segment, percent-decoded. `matchit` hands a parameter over exactly
/// as it was in the URL, so a name with a space in it — v1's `List Books` or an
/// agent called `Admin copilot` — arrives as `List%20Books`. A `+` in a path is
/// a plus. Applied to every API path parameter before the handler sees it.
pub(crate) fn path_decode(s: &str) -> String {
    percent_decode(s, false)
}

fn percent_decode(s: &str, plus_is_space: bool) -> String {
    if !s.contains('%') && !(plus_is_space && s.contains('+')) {
        return s.to_owned();
    }
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                match (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2])) {
                    (Some(hi), Some(lo)) => {
                        out.push(hi << 4 | lo);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    // A percent escape can carry any byte, including an invalid UTF-8 sequence;
    // the lossy conversion keeps the rest of the value rather than losing it.
    String::from_utf8_lossy(&out).into_owned()
}

/// The value of one hex digit, or `None` if it is not one.
fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// A JSON error body with the given status.
pub(crate) fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": message.into() }))).into_response()
}

/// Log a domain [`Error`] at the HTTP boundary, then map it to a JSON response.
///
/// Principle 5 — no silent failures: an operator watching the process must see
/// *why* a request failed, not just the terse body the client receives. Every
/// error is printed with its full source chain ([`Error::chain`]) so a wrapped
/// driver error (e.g. the real SQL error behind `tokio_postgres`'s `"db error"`)
/// is visible on the console. System errors (`500`) are the ones that most need
/// eyes, so they are flagged accordingly.
fn error_response(err: &Error, audience: Audience) -> Response {
    let status = error_status(err);
    let label = if status == StatusCode::INTERNAL_SERVER_ERROR {
        "internal error"
    } else {
        "request error"
    };
    let request_id = sc_events::request_id().unwrap_or_else(sc_events::new_request_id);
    // The log always gets everything, including the failing line, under the id
    // the response quotes. Except the values PostgreSQL quotes in its messages
    // (SM0.3): a rejected value is a card number or a password as often as a
    // typo, and "Log SQL values" is the setting that says the log may hold them.
    let chain = err.chain();
    let chain = if err.is_database() && !sc_log::log_sql_values_enabled() {
        sc_error::database::redact_values(&chain)
    } else {
        chain
    };
    sc_log::write_unconditional(format!("feldspar: {label} [request {request_id}]: {chain}"));
    let message = match audience {
        // An admin needs the cause. `Display` on a context error renders only the
        // outermost layer — "connecting file store `docs`" with no hint that the
        // directory is missing — which is a message that says something failed
        // and nothing about what to do, on the one screen whose job is to say
        // what to do.
        Audience::Admin => err.causes(),
        // An application's callers are its ordinary users, not operators. A
        // database error's text is the server's — values, the SQLSTATE, a
        // statement — and goes to the log; they are told what they can act on
        // and the id to quote (SM2, decision D5).
        Audience::App if err.is_database() => {
            crate::db_errors::app_message(&err.to_string(), &request_id)
        }
        // Otherwise the outermost message is the part deliberately written to
        // be shown; the causes below it are internals — SQL, paths, driver text
        // — and belong in the log, which already has them.
        Audience::App | Audience::AppDetailed => sc_error::without_sql(&err.to_string()).to_owned(),
        Audience::AppAdmin => err.to_string(),
    };
    let mut response = json_error(status, message);
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response
            .headers_mut()
            .insert(crate::logging::REQUEST_ID_HEADER, value);
    }
    response
}

/// Raise the **`error` event** (§16) for an error that is about to become a
/// response, then map it to that response.
///
/// Every `Error` that reaches a client goes through here, and only those: a 404
/// for an unrouted path or a 401 from the auth gate is a *rejection*, not a
/// failure, and firing an alerting trigger for every probe of a wrong URL would
/// make the event useless for the thing it is for.
///
/// The event never changes the response and never fails the request — the caller
/// is already being told something went wrong, and a misconfigured trigger must
/// not turn that into something worse. Re-entrancy is guarded inside the
/// dispatcher, so an error raised while handling this one does not fire another.
async fn error_out(
    state: &AppState,
    err: &Error,
    audience: Audience,
    method: &str,
    path: &str,
    user: Option<&User>,
) -> Response {
    if let (Some(triggers), Some(catalog)) = (state.apps.triggers(), state.apps.catalog()) {
        let caller = sc_access::principal_of(user);
        let event =
            sc_action::Event::error(err.kind(), err.to_string(), method, path).caused_by(&caller);
        triggers.fire(catalog, &event).await;
    }
    let audience = match audience {
        Audience::App | Audience::AppDetailed if user.is_some_and(|u| u.role().is_admin()) => {
            Audience::AppAdmin
        }
        other => other,
    };
    error_response(err, audience)
}

/// Raise the **`login` event** for a session that has just started.
///
/// The user object is built exactly as every other caller's is
/// ([`sc_access::principal_of`]), so `user.email` means the same thing in a login
/// trigger's action as it does in an insert trigger's.
///
/// `guest_session` is the public id of the guest session the sign-in ended
/// (TODO-payments P1.6): the event's payload is `{ guest_session }`, which a
/// trigger moving a guest's basket to the account matches on —
/// `session_id === payload.guest_session`. A sign-in from a browser that was
/// nobody's guest has no payload, as before, so `payload.guest_session` reads
/// null.
///
/// `identity` is what an identity provider said about the person
/// (TODO F8.6): `{ provider, claims }`, its name and its whole userinfo
/// answer, merged into the payload beside `guest_session`. A password
/// sign-in has none.
async fn fire_login(
    state: &AppState,
    user: &User,
    guest_session: Option<&str>,
    identity: Option<Value>,
) {
    let (Some(triggers), Some(catalog)) = (state.apps.triggers(), state.apps.catalog()) else {
        return;
    };
    let caller = sc_access::principal_of(Some(user));
    let mut event =
        sc_action::Event::login(caller.role(), caller.user().cloned().unwrap_or(Value::Null));
    if let Some(payload) = login_payload(guest_session, identity) {
        event = event.payload(payload);
    }
    triggers.fire(catalog, &event).await;
}

/// The `login` event's payload ([`fire_login`]): `None` when there is nothing
/// to say, which keeps a password sign-in's payload null as it always was.
fn login_payload(guest_session: Option<&str>, identity: Option<Value>) -> Option<Value> {
    let mut payload = match identity {
        Some(Value::Object(identity)) => identity,
        _ => serde_json::Map::new(),
    };
    if let Some(guest_session) = guest_session {
        payload.insert("guest_session".to_owned(), Value::from(guest_session));
    }
    (!payload.is_empty()).then_some(Value::Object(payload))
}

/// Who will read an error message, which decides how much of it to send.
///
/// This is a trust boundary, not a formatting preference: the same
/// [`error_response`] serves the admin API and every application's API, and the
/// two have different readers. Making it an explicit argument rather than a
/// default means adding a route forces the question to be answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Audience {
    /// The admin API — an operator, who needs the whole causal chain.
    Admin,
    /// An application's own API — its end users, who get the top-level message,
    /// without the SQL a database error quotes.
    App,
    /// The same, called by an administrator, who gets that SQL too.
    AppAdmin,
    /// An application's API whose `detailed_database_errors` attribute is on:
    /// its users see a database error's text, without the SQL, as they did
    /// before SM2. A transition setting, going away (decision D5).
    AppDetailed,
}

impl Audience {
    /// The audience of `app`'s own API.
    fn for_app(app: &sc_app::Application) -> Audience {
        match app
            .attributes
            .get(crate::db_errors::DETAILED_DATABASE_ERRORS)
        {
            Some(Value::Bool(true)) => Audience::AppDetailed,
            _ => Audience::App,
        }
    }
}

/// Log a discarded lower-level failure at a call site that only knows "it broke"
/// (no [`Error`] value to forward). Keeps those paths from failing silently.
pub(crate) fn log_failure(context: &str, err: &(dyn std::error::Error + 'static)) {
    eprintln!("feldspar: {context}: {}", sc_error::format_chain(err));
}

/// The header the SPA must echo the CSRF cookie in (re-exported for callers/tests).
pub const CSRF_REQUEST_HEADER: &str = CSRF_HEADER;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    /// A password sign-in's payload is null as it always was; a provider's
    /// carries `{ provider, claims }`, beside a guest session's id.
    #[test]
    fn the_login_payload_merges_the_identity_and_the_guest_session() {
        assert_eq!(login_payload(None, None), None);
        assert_eq!(
            login_payload(Some("g1"), None),
            Some(serde_json::json!({ "guest_session": "g1" }))
        );
        let identity = serde_json::json!({ "provider": "corp", "claims": { "name": "Ana" } });
        assert_eq!(login_payload(None, Some(identity.clone())), Some(identity));
        assert_eq!(
            login_payload(
                Some("g1"),
                Some(serde_json::json!({ "provider": "corp", "claims": {} }))
            ),
            Some(serde_json::json!({ "provider": "corp", "claims": {}, "guest_session": "g1" }))
        );
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("read body");
        serde_json::from_slice(&bytes).expect("body is JSON")
    }

    /// TODO-type-hardening H7.6: the `X-Sc-Request-<key>` headers are the
    /// presented values, by lower-cased name; requests presenting one are
    /// limited per address, and a request presenting none is not counted.
    #[test]
    fn presented_values_come_from_headers_and_are_rate_limited() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-sc-request-token", HeaderValue::from_static("abc"));
        headers.insert("x-other", HeaderValue::from_static("ignored"));
        let ip: std::net::IpAddr = "203.0.113.71".parse().unwrap();
        let values = presented_values(&headers, Some(ip)).expect("presented");
        assert_eq!(values.get("token"), Some("abc"));
        assert_eq!(values.keys().count(), 1);

        let quiet = axum::http::HeaderMap::new();
        for _ in 0..PRESENTED_VALUES_RATE.max * 2 {
            assert!(presented_values(&quiet, Some(ip)).is_ok());
        }
        for _ in 1..PRESENTED_VALUES_RATE.max {
            assert!(presented_values(&headers, Some(ip)).is_ok());
        }
        let refused = presented_values(&headers, Some(ip)).expect_err("one too many");
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(refused.headers().contains_key(header::RETRY_AFTER));
        // Another address is counted on its own.
        let other: std::net::IpAddr = "203.0.113.72".parse().unwrap();
        assert!(presented_values(&headers, Some(other)).is_ok());

        let mut bad = axum::http::HeaderMap::new();
        bad.insert("x-sc-request-no-dash", HeaderValue::from_static("v"));
        let refused = presented_values(&bad, None).expect_err("bad name");
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn system_error_maps_to_500_and_reports_the_message() {
        // A database failure is a System error (§16): the client gets a 500.
        // An application's user gets a general sentence and the request id the
        // response header carries, not the driver's text (SM2); the full cause
        // chain goes to the console under that id.
        let err = Error::database(
            "query failed: db error\n  caused by: relation \"apps\" does not exist",
        );
        let resp = error_response(&err, Audience::App);
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let id = resp.headers()[crate::logging::REQUEST_ID_HEADER]
            .to_str()
            .unwrap()
            .to_owned();
        let body = body_json(resp).await;
        let text = body["error"].as_str().unwrap();
        assert!(!text.contains("apps"), "{text}");
        assert!(
            text.contains(&id),
            "the message quotes the request id: {text}"
        );
        // The admin API still gets the cause.
        let admin = body_json(error_response(&err, Audience::Admin)).await;
        assert!(admin["error"].as_str().unwrap().contains("apps"));
    }

    /// A database error quotes the statement: an application's visitors are not
    /// shown it, an administrator is, and `detailed_database_errors` gives the
    /// visitors the text without it, as before SM2.
    #[tokio::test]
    async fn an_app_user_is_not_shown_the_sql() {
        let err = Error::database(
            "query failed: operator does not exist [42883]\n  sql: SELECT 1\n  (0 bind parameter(s))",
        );
        let app = body_json(error_response(&err, Audience::App)).await;
        let text = app["error"].as_str().unwrap();
        assert!(!text.contains("operator does not exist"), "{text}");
        assert!(
            !text.contains("42883") && !text.contains("SELECT"),
            "{text}"
        );
        let detailed = body_json(error_response(&err, Audience::AppDetailed)).await;
        let text = detailed["error"].as_str().unwrap();
        assert!(text.ends_with("operator does not exist [42883]"), "{text}");
        let admin = body_json(error_response(&err, Audience::AppAdmin)).await;
        assert!(admin["error"].as_str().unwrap().contains("SELECT 1"));
    }

    /// The audience split. An admin gets the cause; an application's users get
    /// only the top-level message.
    #[tokio::test]
    async fn an_admin_sees_the_cause_and_an_app_user_does_not() {
        use sc_error::Context;

        // The shape that motivated this: a context layer whose own message says
        // nothing useful, wrapping the one that does.
        let inner: std::result::Result<(), std::io::Error> = Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No such file or directory",
        ));
        let err = inner.context("connecting file store `docs`").unwrap_err();

        let admin = body_json(error_response(&err, Audience::Admin)).await;
        let admin_text = admin["error"].as_str().unwrap();
        assert!(admin_text.contains("connecting file store"), "{admin_text}");
        assert!(
            admin_text.contains("No such file or directory"),
            "an admin must be told what actually went wrong: {admin_text}"
        );

        let app = body_json(error_response(&err, Audience::App)).await;
        let app_text = app["error"].as_str().unwrap();
        assert!(app_text.contains("connecting file store"), "{app_text}");
        assert!(
            !app_text.contains("No such file or directory"),
            "an app's users must not be shown internals: {app_text}"
        );
    }

    #[tokio::test]
    async fn application_error_maps_to_422() {
        // A bad app config is the admin's to fix — a client-fixable 422, not 500.
        let resp = error_response(&Error::config("bad framework config"), Audience::Admin);
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn request_level_errors_keep_their_conventional_codes() {
        assert_eq!(
            error_response(&Error::not_found("app"), Audience::Admin).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            error_response(&Error::auth("nope"), Audience::Admin).status(),
            StatusCode::UNAUTHORIZED
        );
    }

    /// A repeated key is how the REST read syntax spells a range, so both values
    /// must arrive — and in the order the caller wrote them. A map here would
    /// keep one and drop the other, which is a filter the caller asked for and
    /// did not get.
    #[test]
    fn parse_query_keeps_order_and_duplicates() {
        let uri: Uri = "/api/books?published=gte.2020&select=title&published=lt.2024"
            .parse()
            .unwrap();
        assert_eq!(
            parse_query(&uri),
            vec![
                ("published".to_owned(), "gte.2020".to_owned()),
                ("select".to_owned(), "title".to_owned()),
                ("published".to_owned(), "lt.2024".to_owned()),
            ]
        );
    }

    /// What `URLSearchParams` (and so the generated client) writes must come
    /// back as what the caller passed in: `&`, `=`, `+`, spaces and non-ASCII
    /// text all survive the round trip.
    #[test]
    fn parse_query_decodes_what_the_generated_client_encodes() {
        // `new URLSearchParams([["title","eq.rock & roll = 1+1 ☕"]]).toString()`
        let uri: Uri = "/api/books?title=eq.rock+%26+roll+%3D+1%2B1+%E2%98%95"
            .parse()
            .unwrap();
        assert_eq!(
            parse_query(&uri),
            vec![("title".to_owned(), "eq.rock & roll = 1+1 ☕".to_owned())]
        );
    }

    /// A `=` inside a value is part of the value (only the first splits), an
    /// empty value is empty rather than absent, and a malformed escape is left
    /// as written for the endpoint to complain about.
    #[test]
    fn parse_query_handles_the_awkward_edges() {
        let uri: Uri = "/api/books?filter=a%3Db=c&empty=&odd=100%25&trailing=%"
            .parse()
            .unwrap();
        assert_eq!(
            parse_query(&uri),
            vec![
                ("filter".to_owned(), "a=b=c".to_owned()),
                ("empty".to_owned(), String::new()),
                ("odd".to_owned(), "100%".to_owned()),
                ("trailing".to_owned(), "%".to_owned()),
            ]
        );
    }
}
