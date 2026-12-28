//! Security events through the assembled router (TODO-security-monitoring
//! SM1.5): a run of wrong sign-ins on the admin login writes one `login_failed`
//! line per attempt and a `login_throttled` once the email's budget is spent,
//! each a single JSON object carrying the request's id and a pseudonym — and no
//! line on stderr, event or log, holds the password or the email typed.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it drives its own servers, tasks and clients; the replacements are for production paths"
)]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_auth::SessionStore;
use sc_server::{AppMounts, ServerConfig, admin_handlers, build_router_with_apps};
use sc_test_harness::TestServer;
use serde_json::{Value, json};
use tower::ServiceExt;

#[tokio::test]
async fn wrong_sign_ins_are_events_that_name_no_secret() -> sc_error::Result<()> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    db.on_teardown(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    let key = sc_events::new_pseudonym_key();
    sc_events::set_pseudonym_key(key.clone());

    let sessions = Arc::new(SessionStore::default());
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog, apps.clone()),
        sessions,
        &ServerConfig::default(),
        apps,
    )?;

    // A CSRF cookie first, as the SPA gets one.
    let status = router
        .clone()
        .oneshot(
            Request::get("/api/auth/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let csrf = status
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| c.strip_prefix(&format!("{CSRF_COOKIE}=")))
        .and_then(|c| c.split(';').next())
        .expect("a CSRF cookie")
        .to_owned();

    // An address of its own, so no other test's guesses count against it.
    let email = format!("Guess-{}@Example.com", uuid::Uuid::new_v4().simple());
    let password = "the-secret-guess-9431";
    let attempts = sc_api::throttle::LOGIN_FAILURES_PER_EMAIL.max + 1;
    // A peer of its own: events are limited per (type, client), and the other
    // tests in this binary sign in wrongly too, from no address at all.
    let b = *uuid::Uuid::new_v4().as_bytes();
    let peer = std::net::SocketAddr::from(([10, b[0], b[1], b[2]], 40000));

    let _log = sc_log::capture::guard(sc_log::Verbosity::Trace);
    let mut statuses = Vec::new();
    for _ in 0..attempts {
        let mut request = Request::post("/api/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, format!("{CSRF_COOKIE}={csrf}"))
            .header(CSRF_HEADER, &csrf)
            .body(Body::from(
                serde_json::to_vec(&json!({ "email": email, "password": password })).unwrap(),
            ))
            .unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(peer));
        let response = router.clone().oneshot(request).await.unwrap();
        assert!(
            response.headers().contains_key("x-request-id"),
            "every answer carries its request id"
        );
        statuses.push(response.status());
    }
    let lines = sc_log::capture::take();

    assert_eq!(statuses.last(), Some(&StatusCode::TOO_MANY_REQUESTS));
    assert!(
        statuses[..statuses.len() - 1]
            .iter()
            .all(|s| *s == StatusCode::UNAUTHORIZED),
        "{statuses:?}"
    );

    let events: Vec<Value> = lines
        .iter()
        .filter(|l| l.starts_with("{\"feldspar_event\""))
        .map(|l| serde_json::from_str(l).expect("an event is one JSON object"))
        .collect();
    let of = |kind: &str| {
        events
            .iter()
            .filter(|e| e["type"] == kind)
            .collect::<Vec<_>>()
    };
    let failed = of("login_failed");
    let throttled = of("login_throttled");
    assert_eq!(failed.len(), attempts as usize - 1, "{events:#?}");
    assert_eq!(throttled.len(), 1, "{events:#?}");

    // The pseudonym of the email as typed — trimmed and lower-cased, so the
    // same guess in another case is the same account.
    let expected = sc_events::pseudonym_with(&key, &sc_events::Subject::Typed(&email));
    for event in failed.iter().chain(&throttled) {
        assert_eq!(event["account"], json!(expected), "{event}");
        assert!(
            event["request_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        );
        assert_eq!(event["route"], json!("/api/login"));
        assert_eq!(event["client"], json!(peer.ip().to_string()));
    }
    assert_eq!(failed[0]["status"], json!(401));

    // Nothing written while those requests ran holds what was typed.
    let lower = email.to_lowercase();
    for line in &lines {
        assert!(!line.contains(password), "a password on stderr: {line}");
        assert!(
            !line.to_lowercase().contains(&lower),
            "an email on stderr: {line}"
        );
    }
    Ok(())
}

/// A TLS-passthrough proxy in front of the real HTTPS listener (SM3.5): each
/// connection it forwards begins with a PROXY v1 header naming `client`, then
/// carries the client's TLS bytes untouched, as HAProxy in `mode tcp` does.
async fn passthrough_proxy(
    upstream: std::net::SocketAddr,
    client: std::net::IpAddr,
) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut port = 50000u16;
        loop {
            let Ok((mut inbound, _)) = listener.accept().await else {
                return;
            };
            port += 1;
            tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                let mut outbound = tokio::net::TcpStream::connect(upstream).await.unwrap();
                let family = if client.is_ipv4() { "TCP4" } else { "TCP6" };
                let header = format!("PROXY {family} {client} {} {port} 443\r\n", upstream.ip());
                outbound.write_all(header.as_bytes()).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            });
        }
    });
    addr
}

/// Two clients behind one passthrough proxy are told apart: each is throttled
/// on its own budget and named by its own address in the events, though both
/// reach the server from the proxy's one socket address. A client that
/// reaches the server directly, not from a trusted proxy, cannot claim
/// another address with a PROXY header or with `X-Forwarded-For`.
#[tokio::test]
async fn clients_behind_a_passthrough_proxy_keep_their_own_addresses() -> sc_error::Result<()> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    db.on_teardown(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;

    // The proxy is 127.0.0.1; a direct client binds 127.0.0.2, which is not
    // trusted. `optional`, so the direct client is served and its claims can
    // be seen to be ignored.
    let config = ServerConfig::from_args([
        "--trusted-proxies",
        "127.0.0.1",
        "--proxy-protocol",
        "optional",
    ])?;
    let sessions = Arc::new(SessionStore::default());
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog, apps.clone()),
        sessions,
        &config,
        apps,
    )?;

    let key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let certificate = key.cert.pem();
    let tls_settings = sc_config::SslSettings {
        mode: sc_config::SslMode::Custom,
        certificate: certificate.clone(),
        private_key: key.key_pair.serialize_pem().into(),
        ..sc_config::SslSettings::default()
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server_addr = listener.local_addr().unwrap();
    let tls = sc_server::TlsSettings::from_ssl(
        &tls_settings,
        server_addr.port(),
        sc_server::TlsNames::default(),
        None,
    )?;
    let proxy = sc_server::proxy_protocol::ProxyAcceptor::new(
        config.proxy_protocol,
        config.trusted_proxies.clone(),
    );
    let handle = axum_server::Handle::new();
    tokio::spawn({
        let handle = handle.clone();
        async move { sc_server::serve_https_proxied(listener, router, &tls, handle, proxy).await }
    });

    // Addresses of their own, so the throttle's other users in this binary
    // do not share their budget.
    let b = *uuid::Uuid::new_v4().as_bytes();
    let first: std::net::IpAddr = [198, 18, b[0], b[1]].into();
    let second: std::net::IpAddr = [198, 19, b[0], b[1]].into();
    // A client and the port it reaches the server through. (`resolve` takes
    // only the address's IP; the port is the URL's.)
    let client_for = |via: std::net::SocketAddr, local: Option<std::net::IpAddr>| {
        let mut builder = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(certificate.as_bytes()).unwrap())
            .resolve("localhost", via);
        if let Some(local) = local {
            builder = builder.local_address(local);
        }
        (builder.build().unwrap(), via.port())
    };
    let via_first = client_for(passthrough_proxy(server_addr, first).await, None);
    let via_second = client_for(passthrough_proxy(server_addr, second).await, None);
    let direct = client_for(server_addr, Some([127, 0, 0, 2].into()));

    let sign_in = |(client, port): &(reqwest::Client, u16), n: usize, forwarded: Option<&str>| {
        let mut request = client
            .post(format!("https://localhost:{port}/api/login"))
            .header("cookie", format!("{CSRF_COOKIE}=t"))
            .header(CSRF_HEADER, "t")
            .json(&json!({ "email": format!("nobody-{n}-{}@example.com", b[2]), "password": "x" }));
        if let Some(forwarded) = forwarded {
            request = request.header("x-forwarded-for", forwarded);
        }
        request.send()
    };

    let _log = sc_log::capture::guard(sc_log::Verbosity::Trace);
    let budget = sc_api::throttle::LOGIN_PER_IP.max as usize;
    let mut first_statuses = Vec::new();
    for n in 0..=budget {
        first_statuses.push(
            sign_in(&via_first, n, None)
                .await
                .unwrap()
                .status()
                .as_u16(),
        );
    }
    let second_status = sign_in(&via_second, 0, None)
        .await
        .unwrap()
        .status()
        .as_u16();
    let direct_status = sign_in(&direct, 0, Some(&first.to_string()))
        .await
        .unwrap()
        .status()
        .as_u16();
    // A direct client's PROXY header is not read as one: its bytes are the
    // start of a TLS handshake that fails, so it gets no answer at all.
    let claimed = {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.2:0".parse().unwrap()).unwrap();
        let mut stream = socket.connect(server_addr).await.unwrap();
        stream
            .write_all(format!("PROXY TCP4 {second} 127.0.0.1 1 443\r\n").as_bytes())
            .await
            .unwrap();
        let mut out = Vec::new();
        let _ = stream.read_to_end(&mut out).await;
        out
    };
    let lines = sc_log::capture::take();
    handle.graceful_shutdown(Some(std::time::Duration::from_millis(50)));

    assert_eq!(first_statuses.last(), Some(&429), "{first_statuses:?}");
    assert!(
        first_statuses[..budget].iter().all(|s| *s == 401),
        "{first_statuses:?}"
    );
    assert_eq!(
        second_status, 401,
        "the second client has a budget of its own"
    );
    assert_eq!(
        direct_status, 401,
        "X-Forwarded-For from an untrusted peer counts for nothing"
    );
    assert!(claimed.is_empty() || !String::from_utf8_lossy(&claimed).contains("HTTP/1.1 200"));

    let events: Vec<Value> = lines
        .iter()
        .filter(|l| l.starts_with("{\"feldspar_event\""))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let clients_of = |kind: &str| {
        events
            .iter()
            .filter(|e| e["type"] == kind)
            .map(|e| e["client"].as_str().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    let failed = clients_of("login_failed");
    // Every event names one of the three clients, never the proxy. (The
    // first client's are fewer than its attempts: events are limited to 10 a
    // second per type and client, the rest counted in a `suppressed` line.)
    let known = [
        first.to_string(),
        second.to_string(),
        "127.0.0.2".to_owned(),
    ];
    assert!(failed.iter().all(|c| known.contains(c)), "{failed:?}");
    assert!(failed.iter().filter(|c| **c == first.to_string()).count() >= 10);
    assert_eq!(
        failed.iter().filter(|c| **c == second.to_string()).count(),
        1
    );
    assert_eq!(
        failed.iter().filter(|c| *c == "127.0.0.2").count(),
        1,
        "{failed:?}"
    );
    assert_eq!(clients_of("login_throttled"), vec![first.to_string()]);
    Ok(())
}
