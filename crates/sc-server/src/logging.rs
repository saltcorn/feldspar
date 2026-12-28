//! Request logging: what the server says about the requests it serves.
//!
//! One middleware, wrapped **outermost** around the router, so what it reports
//! is what the client got — the status a security-header layer or the CSRF
//! guard produced counts, not the one `dispatch` would have returned on its own.
//! It is a layer rather than a line in `dispatch` for the same reason: the
//! upload route, the backup routes, the language-server upgrade and the app
//! subdomains do not go through `dispatch`, and "all server requests" has to
//! mean all of them.
//!
//! The ladder, from [`sc_log::Verbosity`]:
//!
//! - **Info** — one line per finished request: method, path (never the query
//!   string, which carries tokens), status, duration.
//!   This is the rung the Development setting's help text promises requests at.
//! - **Verbose and above** — plus a line when the request *arrives*, carrying
//!   its `Host`. A request that never finishes has no completion line, so
//!   without this a hanging request is invisible; and the `Host` is what chose
//!   the application (§13.2), which is the first thing to check when the wrong
//!   one answered.
//!
//! **`trace` adds nothing here**, deliberately. It did, briefly: every request's
//! headers, credentials redacted. Two lines of signal per request arrived
//! wrapped in eight of `accept-encoding` and `sec-fetch-mode`, which made the
//! one level that carries the model transcripts — the reason to turn `trace` on
//! at all — unreadable. A header dump is a debugging need better served by the
//! browser's own network panel, which already has it.
//!
//! Below Info the middleware does nothing at all — it checks the level before
//! it clones so much as the URI, so a server at the default verbosity pays a
//! relaxed atomic load per request.

use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use sc_log::Verbosity;

/// The response header that carries the request's id, the one an error
/// response quotes and security events carry (TODO-security-monitoring SM2).
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// What the request logging needs from the server's configuration.
#[derive(Debug, Clone, Default)]
pub struct RequestLogging {
    /// Whose `X-Forwarded-For` names the client, for the address events carry.
    pub trusted_proxies: std::sync::Arc<sc_ratelimit::TrustedProxies>,
    /// Whether every finished request is a `request` security event
    /// (`access_log`, SM1.4), whatever the verbosity.
    pub access_log: bool,
}

/// Log every request, at whatever level the server is set to, under a request
/// id of its own ([`sc_events::with_request`]), with no access log and no
/// trusted proxy.
pub async fn log_requests(req: Request, next: Next) -> Response {
    log_requests_with(RequestLogging::default(), req, next).await
}

/// [`log_requests`] with the server's settings.
pub async fn log_requests_with(settings: RequestLogging, mut req: Request, next: Next) -> Response {
    // A PROXY protocol header named this connection's client
    // ([`crate::proxy_protocol`]): that address is the peer from here in, for
    // every reader of `ConnectInfo` — this layer is the outermost, so none
    // reads it before.
    if let Some(crate::proxy_protocol::ProxiedPeer(source)) = req
        .extensions()
        .get::<crate::proxy_protocol::ProxiedPeer>()
        .copied()
    {
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(source));
    }
    let id = sc_events::new_request_id();
    let path = req.uri().path().to_owned();
    let method = req.method().clone();
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let forwarded: Vec<&str> = req
        .headers()
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let client = sc_ratelimit::client_ip(peer, &forwarded, &settings.trusted_proxies)
        .map(|ip| ip.to_string());
    let started = Instant::now();
    let mut response =
        sc_events::with_request(id.clone(), &path, client.clone(), log_one(req, next)).await;
    if settings.access_log {
        access_event(&method, &path, client, &response, started.elapsed(), &id);
    }
    if let Ok(value) = axum::http::HeaderValue::from_str(&id) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
    response
}

/// The `request` event for one finished request (SM1.4): no query, no header,
/// no body; the bytes only when the response said how many.
fn access_event(
    method: &Method,
    path: &str,
    client: Option<String>,
    response: &Response,
    elapsed: Duration,
    request_id: &str,
) {
    let bytes = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut fields = sc_events::fields! {
        "client" => client,
        "method" => method.as_str(),
        "route" => sc_events::route_for_log(path),
        "status" => response.status().as_u16(),
        "duration_ms" => u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        "bytes" => bytes,
        "request_id" => request_id,
    };
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        fields.insert("upgraded".into(), serde_json::Value::Bool(true));
    }
    sc_events::emit_unlimited("request", fields);
}

/// The logging itself, inside the request id's scope.
async fn log_one(req: Request, next: Next) -> Response {
    // The lines are skipped below Info, which is what makes leaving the
    // middleware in the stack nearly free.
    if !sc_log::enabled(Verbosity::Info) {
        return next.run(req).await;
    }

    let method = req.method().clone();
    let target = request_target(&req);
    if sc_log::enabled(Verbosity::Verbose) {
        sc_log::log_verbose!("{}", arrival_line(&method, &target, host_of(req.headers())));
    }

    let started = Instant::now();
    let response = next.run(req).await;
    sc_log::log_info!(
        "{}",
        request_line(&method, &target, response.status(), started.elapsed())
    );
    response
}

/// The path the client asked for, **without** its query string
/// (TODO-security-monitoring SM0.4).
///
/// A query string is where a link's `?token=…`, a password reset's code or a
/// search for someone's name travels, and the log is copied to places the
/// database is not. A `?` stays at the end when there was one, so two requests
/// that differed only in it can still be told apart from one with none.
fn request_target(req: &Request) -> String {
    let path = req.uri().path();
    match req.uri().query() {
        Some(_) => format!("{path}?…"),
        None => path.to_owned(),
    }
}

/// The `Host` header, if the client sent a readable one.
fn host_of(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST).and_then(|v| v.to_str().ok())
}

/// The Info line for a finished request.
///
/// A pure function so the format is pinned by a test rather than by reading
/// stdout: the arrow and the units are what somebody will `grep` and eyeball a
/// thousand times.
pub fn request_line(
    method: &Method,
    target: &str,
    status: StatusCode,
    elapsed: Duration,
) -> String {
    format!(
        "{method} {target} → {} in {:.1}ms",
        status.as_u16(),
        elapsed.as_secs_f64() * 1000.0
    )
}

/// The Verbose line for a request that has just arrived.
pub fn arrival_line(method: &Method, target: &str, host: Option<&str>) -> String {
    match host {
        Some(host) => format!("→ {method} {target} (host {host})"),
        None => format!("→ {method} {target}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_request_is_one_greppable_line() {
        let line = request_line(
            &Method::POST,
            "/api/updateSettings",
            StatusCode::OK,
            Duration::from_micros(12_340),
        );
        assert_eq!(line, "POST /api/updateSettings → 200 in 12.3ms");
    }

    /// The query string is left out: it is where tokens and codes travel
    /// (SM0.4). That one was there is still shown.
    #[test]
    fn an_arriving_request_carries_its_host_but_not_its_query() {
        let req = Request::builder()
            .method(Method::GET)
            .uri("http://blog.example.com/auth/reset?token=s3cr3t-reset-code")
            .header(header::HOST, "blog.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        let line = arrival_line(req.method(), &request_target(&req), host_of(req.headers()));
        assert_eq!(line, "→ GET /auth/reset?… (host blog.example.com)");
        assert!(!line.contains("s3cr3t"));
        let plain = Request::builder()
            .uri("/health")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(request_target(&plain), "/health");
    }
}
