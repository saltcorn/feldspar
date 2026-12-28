//! `/health/ready` (TODO-security-monitoring SM8.2): `200` while the database
//! answers and `503` once it does not, with the details only for a caller on
//! this host.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use sc_api::admin_endpoints;
use sc_auth::SessionStore;
use sc_server::{AppMounts, ServerConfig, admin_handlers, build_router_with_apps};
use sc_test_harness::TestServer;
use serde_json::Value;
use tower::ServiceExt;

async fn ready(router: &axum::Router, from: Option<&str>) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri("/health/ready")
        .body(Body::empty())
        .unwrap();
    if let Some(from) = from {
        let addr: SocketAddr = from.parse().unwrap();
        // As the listener attaches it.
        request.extensions_mut().insert(ConnectInfo(addr));
    }
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn ready_checks_the_database_and_tells_details_only_to_this_host() -> sc_error::Result<()> {
    let TestServer { db, catalog, .. } = TestServer::builder().build().await?;
    sc_auth::bootstrap(&catalog).await?;
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let router = build_router_with_apps(
        &admin_endpoints(),
        admin_handlers(catalog.clone(), apps.clone()),
        Arc::new(SessionStore::default()),
        &ServerConfig::default(),
        apps,
    )?;

    // From elsewhere: ready, and nothing more.
    let (status, body) = ready(&router, Some("203.0.113.9:4000")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, serde_json::json!({ "status": "ok" }));

    // From this host: the versions too.
    let (status, body) = ready(&router, Some("127.0.0.1:4000")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["database"]["status"], "ok", "{body}");
    assert!(
        body["database"]["version"]
            .as_str()
            .unwrap()
            .starts_with("PostgreSQL"),
        "{body}"
    );
    assert!(body["version"].is_string(), "{body}");

    // The database gone: unavailable, and still no details for a stranger.
    db.pool().close();
    let (status, body) = ready(&router, Some("203.0.113.9:4000")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, serde_json::json!({ "status": "unavailable" }));
    let (status, body) = ready(&router, Some("127.0.0.1:4000")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["database"]["status"], "unreachable", "{body}");
    Ok(())
}
