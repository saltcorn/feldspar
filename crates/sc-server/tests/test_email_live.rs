//! Send test email over its live socket (`/api/settings/email/test/live`):
//! each step of the SMTP conversation arrives as a frame while it happens,
//! then the result — so an admin whose send stalls sees where.
//!
//! What each step says is sc-email's `smtp_trace.rs`; here it is the socket:
//! steps then `finished` against a real conversation with `TestSmtp`, a
//! `failed` that is also the last step when nothing is configured, and a plain
//! fetch or another origin sending nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "test code: it serves its own router on a port; the replacements are for production paths"
)]

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode, header};
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_auth::SessionStore;
use sc_config::{EMAIL_FROM, SECURITY_NONE, SMTP_HOST, SMTP_PORT, SMTP_SECURITY};
use sc_server::{
    AppMounts, ServerConfig, TEST_EMAIL_LIVE_ROUTE, admin_handlers, build_router_with_apps,
};
use sc_test_harness::{TestDb, TestServer, TestSmtp};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower::ServiceExt;

use crate::support::{Socket, next_frame};

struct Client {
    router: Router,
    cookies: HashMap<String, String>,
}

impl Client {
    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            builder = builder.header(header::COOKIE, self.cookie_header());
        }
        if method != "GET"
            && let Some(csrf) = self.cookies.get(CSRF_COOKIE)
        {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        let request = match body {
            Some(b) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&b).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        for raw in response.headers().get_all(header::SET_COOKIE) {
            if let Ok(text) = raw.to_str()
                && let Some((name, value)) = text.split(';').next().unwrap_or("").split_once('=')
            {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn cookie_header(&self) -> String {
        self.cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn open(
        &self,
        addr: std::net::SocketAddr,
        path: &str,
        origin: &str,
    ) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
        let mut request = format!("ws://{addr}{path}").into_client_request().unwrap();
        let headers = request.headers_mut();
        headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&self.cookie_header()).unwrap(),
        );
        tokio_tungstenite::connect_async(request)
            .await
            .map(|(socket, _)| socket)
    }
}

async fn setup() -> sc_error::Result<(Client, std::net::SocketAddr, TestDb)> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    db.on_teardown(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;

    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &sc_api::admin_endpoints(),
        admin_handlers(catalog, apps.clone()),
        Arc::new(SessionStore::default()),
        &ServerConfig::default(),
        apps,
    )?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = router.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, served).await;
    });
    let mut client = Client {
        router,
        cookies: HashMap::new(),
    };
    client.send("GET", "/api/auth/status", None).await;
    let (status, _) = client
        .send(
            "POST",
            "/api/first-user",
            Some(json!({ "email": "admin@example.com", "password": "hunter2pass" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    Ok((client, addr, db))
}

/// Every frame up to and including `finished` or `failed`.
async fn read_all(socket: &mut Socket) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        let frame = next_frame(socket).await;
        let last = frame["type"] != json!("step");
        out.push(frame);
        if last {
            return out;
        }
    }
}

fn told(frames: &[Value]) -> String {
    frames
        .iter()
        .filter(|f| f["type"] == json!("step"))
        .map(|f| {
            format!(
                "{}: {}",
                f["kind"].as_str().unwrap(),
                f["text"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_test_message_over_its_socket_pushes_each_step_then_the_result() -> sc_error::Result<()> {
    let (mut client, addr, _db) = setup().await?;
    let origin = format!("http://{addr}");

    // Nothing stored yet: `failed`, and the reason is also the last step.
    let mut socket = client
        .open(addr, TEST_EMAIL_LIVE_ROUTE, &origin)
        .await
        .unwrap();
    let frames = read_all(&mut socket).await;
    let last = frames.last().unwrap();
    assert_eq!(last["type"], json!("failed"), "{frames:#?}");
    assert!(
        last["error"].as_str().unwrap().contains("Settings"),
        "{last}"
    );

    let smtp = TestSmtp::start().await?;
    let (status, saved) = client
        .send(
            "POST",
            "/api/settings",
            Some(json!({ "values": {
                SMTP_HOST: "127.0.0.1",
                SMTP_PORT: smtp.port(),
                SMTP_SECURITY: SECURITY_NONE,
                EMAIL_FROM: "Saltcorn <saltcorn@example.com>",
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let path = format!("{TEST_EMAIL_LIVE_ROUTE}?to=ada%40example.com");
    let mut socket = client.open(addr, &path, &origin).await.unwrap();
    let frames = read_all(&mut socket).await;
    let last = frames.last().unwrap();
    assert_eq!(last["type"], json!("finished"), "{frames:#?}");
    assert_eq!(last["sent_to"], json!("ada@example.com"));
    let told = told(&frames);
    for expected in [
        "ok: Connected to 127.0.0.1:",
        "server: 220 test.localhost ESMTP",
        "client: RCPT TO:<ada@example.com>",
        "ok: The server accepted the message",
    ] {
        assert!(told.contains(expected), "`{expected}` in:\n{told}");
    }
    let received = smtp.message().await?;
    assert!(received.transcript().contains("RCPT TO:<ada@example.com>"));
    Ok(())
}

/// A plain fetch sends nothing, and another origin is refused before the
/// upgrade.
#[tokio::test]
async fn a_plain_fetch_or_another_origin_sends_nothing() -> sc_error::Result<()> {
    let (mut client, addr, _db) = setup().await?;
    // (A fetch has no handshake `Origin`, so the origin check refuses it.)
    let (status, _) = client.send("GET", TEST_EMAIL_LIVE_ROUTE, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        client
            .open(addr, TEST_EMAIL_LIVE_ROUTE, "http://evil.example")
            .await
            .is_err()
    );
    Ok(())
}
