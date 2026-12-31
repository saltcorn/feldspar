//! The admin UI's branding (Settings → System), through the assembled router:
//! an admin sets the name and icon, and somebody not signed in — the sign-in
//! page — sees both, in `authStatus` and at the icon's own route.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sc_api::admin_endpoints;
use sc_api::auth::{CSRF_COOKIE, CSRF_HEADER};
use sc_auth::SessionStore;
use sc_server::{AppMounts, ServerConfig, admin_handlers, build_router_with_apps};
use sc_test_harness::{TestDb, TestServer};
use serde_json::{Value, json};
use tower::ServiceExt;

const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"/>";

struct Client {
    router: Router,
    cookies: HashMap<String, String>,
}

impl Client {
    async fn raw(
        &mut self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Vec<u8>, HeaderMap) {
        let mut builder = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            let cookies = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(header::COOKIE, cookies);
        }
        if method != "GET"
            && let Some(csrf) = self.cookies.get(CSRF_COOKIE)
        {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        let request = match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        for raw in response.headers().get_all(header::SET_COOKIE) {
            let pair = raw.to_str().unwrap_or("").split(';').next().unwrap_or("");
            if let Some((name, value)) = pair.split_once('=') {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec();
        (status, bytes, headers)
    }

    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, bytes, _) = self.raw(method, path, body).await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

async fn setup() -> sc_error::Result<(Client, Client, TestDb)> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    sc_auth::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        Arc::new(SessionStore::default()),
        &ServerConfig::default(),
        apps,
    )?;
    let mut admin = Client {
        router: router.clone(),
        cookies: HashMap::new(),
    };
    admin.send("GET", "/api/auth/status", None).await;
    let (status, body) = admin
        .send(
            "POST",
            "/api/first-user",
            Some(json!({ "email": "admin@example.com", "password": "hunter2pass" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut anonymous = Client {
        router,
        cookies: HashMap::new(),
    };
    anonymous.send("GET", "/api/auth/status", None).await;
    Ok((admin, anonymous, db))
}

#[tokio::test]
async fn an_admin_brands_the_admin_ui_and_the_sign_in_page_shows_it() -> sc_error::Result<()> {
    let (mut admin, mut anonymous, _db) = setup().await?;

    // Nothing set: the default, and no icon to serve.
    let (_, status) = anonymous.send("GET", "/api/auth/status", None).await;
    assert_eq!(
        status["branding"],
        json!({ "name": null, "icon_url": null })
    );
    let (code, _, _) = anonymous.raw("GET", "/_feldspar/branding/icon", None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);

    // Somebody not signed in may not change it.
    let (code, _) = anonymous
        .send(
            "PUT",
            "/api/branding/name",
            Some(json!({ "name": "Mallory" })),
        )
        .await;
    assert!(
        code == StatusCode::UNAUTHORIZED || code == StatusCode::FORBIDDEN,
        "{code}"
    );

    let (code, body) = admin
        .send(
            "PUT",
            "/api/branding/name",
            Some(json!({ "name": "Acme Ops" })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Acme Ops");
    let (code, body) = admin
        .send(
            "PUT",
            "/api/branding/icon",
            Some(json!({ "base64": BASE64.encode(SVG) })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let icon_url = body["icon_url"].as_str().unwrap().to_owned();
    assert!(
        icon_url.starts_with("/_feldspar/branding/icon?v="),
        "{icon_url}"
    );

    // Not an image: refused, and the icon is unchanged.
    let (code, _) = admin
        .send(
            "PUT",
            "/api/branding/icon",
            Some(json!({ "base64": BASE64.encode(b"<html></html>") })),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // The sign-in page sees both.
    let (_, status) = anonymous.send("GET", "/api/auth/status", None).await;
    assert_eq!(
        status["branding"],
        json!({ "name": "Acme Ops", "icon_url": icon_url })
    );
    let (code, bytes, headers) = anonymous.raw("GET", &icon_url, None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(bytes, SVG);
    assert_eq!(headers[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(
        headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    assert!(
        headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("sandbox")
    );
    // Asked for without its version, it is not cached for good.
    let (_, _, headers) = anonymous.raw("GET", "/_feldspar/branding/icon", None).await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");

    // Back to the default.
    let (code, _) = admin.send("DELETE", "/api/branding/icon", None).await;
    assert_eq!(code, StatusCode::OK);
    let (code, body) = admin
        .send("PUT", "/api/branding/name", Some(json!({ "name": "" })))
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body, json!({ "name": null, "icon_url": null }));
    let (code, _, _) = anonymous.raw("GET", &icon_url, None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    Ok(())
}

/// Settings → System's PDF seal card (TODO-pdf PD4.3): nothing until a key
/// is made; a made one names the brand; an upload that does not open is
/// refused and changes nothing; somebody not signed in sees none of it.
#[tokio::test]
async fn an_admin_sees_and_replaces_the_pdf_sealing_key() -> sc_error::Result<()> {
    let (mut admin, mut anonymous, _db) = setup().await?;
    let (code, body) = admin.send("GET", "/api/pdf-seal-keys", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["keys"], json!([]));
    let (code, _) = anonymous.send("GET", "/api/pdf-seal-keys", None).await;
    assert!(
        code == StatusCode::UNAUTHORIZED || code == StatusCode::FORBIDDEN,
        "{code}"
    );

    admin
        .send(
            "PUT",
            "/api/branding/name",
            Some(json!({ "name": "Parish Council" })),
        )
        .await;
    let (code, made) = admin.send("POST", "/api/pdf-seal-keys/make", None).await;
    assert_eq!(code, StatusCode::OK, "{made}");
    assert_eq!(made["certificate"]["name"], "Parish Council document seal");
    assert_eq!(made["origin"], "made");
    assert!(made.get("private_key").is_none());

    let (code, body) = admin
        .send(
            "POST",
            "/api/pdf-seal-keys/upload",
            Some(json!({ "base64": BASE64.encode(b"not a key"), "password": "x" })),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    let (_, body) = admin.send("GET", "/api/pdf-seal-keys", None).await;
    let keys = body["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["id"], made["id"]);
    assert!(keys[0]["retired_at"].is_null());
    assert!(!body.to_string().contains("PRIVATE KEY"));
    Ok(())
}
