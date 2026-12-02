//! **Module webhooks** over HTTP (TODO-payments P1.1, design C1):
//! `POST /_feldspar/hooks/<module>/<name>[/<rest>]`.
//!
//! What a provider is told to call is the URL on the **admin UI's host** — one
//! stable URL however many applications there are, as the OAuth callback is —
//! and that is what the module card shows. The route answers on **every** host,
//! as the OAuth routes do (`/_feldspar/` is the server's on every host): a test
//! provider's checkout page (TODO-payments P2.2) is a webhook a buyer's browser
//! opens, and it is opened on the shop's own host. A webhook answers `POST`
//! unless it declares `methods`; `GET` is the only other.
//!
//! A webhook is told what the server knows about the request beside what was
//! sent (TODO-web-analytics WA1.5): `req.app`, the application whose host it
//! came to (`null` on the admin host); `req.ip`, the client's address through
//! the trusted proxies; `req.hosts`, every host the instance serves; and
//! `req.country`/`req.region` when Settings → Visitors says where a visitor's
//! location comes from (WA1.9). A webhook that declared them is also given the
//! visitor id and its module's own cookies, and may answer with them (WA1.7,
//! WA1.7a; [`sc_module::webhooks`] says how); the cookies are set here.
//!
//! The request carries no session and is checked against no CSRF token: it
//! comes from a provider's server, not a browser, and a webhook authenticates by
//! verifying the provider's signature over the raw body itself. What the server
//! does for it is bound what an unauthenticated caller can cost:
//!
//! - **a body cap** of [`WEBHOOK_MAX_BODY`] (1 MiB) — a `413` past it;
//! - **a per-IP rate limit** ([`WEBHOOK_RATE`]) — a `429` past it.
//!
//! The module runs it ([`sc_module::run_webhook`]): as the module, over its own
//! tables. Whatever status it answers is what the caller gets. A handler that
//! throws is a `500` — so the provider retries — and is reported as the `error`
//! event every other failure that reaches a client is.

use axum::Extension;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::CookieJar;
use sc_module::{VisitorAnswer, WEBHOOK_MAX_BODY, WebhookRequest};
use sc_ratelimit::Rate;

use crate::router::{AppState, json_error, parse_query, request_client_ip};

/// The route with no `<rest>`.
pub const HOOK_ROUTE: &str = "/_feldspar/hooks/{module}/{name}";
/// The route with a `<rest>`: `/_feldspar/hooks/payments/events/acct_1`.
pub const HOOK_REST_ROUTE: &str = "/_feldspar/hooks/{module}/{name}/{*rest}";

/// How often one address may call webhooks: generous, because a provider
/// delivers in bursts (a backlog after an outage), and a limit, because the
/// route answers anybody.
pub const WEBHOOK_RATE: Rate = Rate {
    max: 600,
    window: std::time::Duration::from_secs(60),
};

/// The headers a module is not handed: a webhook has no session, and a module
/// has no business reading a browser's credentials.
const WITHHELD: &[&str] = &["cookie", "authorization", "x-csrf-token", "csrf-token"];

/// What a module is told of any request of a browser: its headers without its
/// credentials, whether it is a crawler's, the instance's hosts, and the
/// cookies other than the server's own — of which the module is handed only
/// those it declared.
pub(crate) fn request_facts(
    state: &AppState,
    headers: &HeaderMap,
    jar: &CookieJar,
) -> WebhookRequest {
    WebhookRequest {
        headers: headers
            .iter()
            .filter(|(k, _)| !WITHHELD.contains(&k.as_str()))
            .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect(),
        crawler: headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(sc_app::crawlers::is_crawler),
        hosts: crate::router::instance_hosts(state, headers),
        cookies: jar
            .iter()
            .filter(|c| !crate::router::sets_server_cookie(c.name()))
            .map(|c| (c.name().to_owned(), c.value().to_owned()))
            .collect(),
        ..WebhookRequest::default()
    }
}

/// `POST` (or `GET`) `/_feldspar/hooks/{module}/{name}`.
// Axum extractors, one per thing the request carries.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn hook(
    State(state): State<AppState>,
    AxumPath((module, name)): AxumPath<(String, String)>,
    peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    serve(
        &state,
        &module,
        &name,
        String::new(),
        peer,
        method,
        &uri,
        headers,
        &jar,
        body,
    )
    .await
}

/// `POST` (or `GET`) `/_feldspar/hooks/{module}/{name}/{*rest}`.
// Axum extractors, one per thing the request carries.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn hook_rest(
    State(state): State<AppState>,
    AxumPath((module, name, rest)): AxumPath<(String, String, String)>,
    peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    serve(
        &state, &module, &name, rest, peer, method, &uri, headers, &jar, body,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn serve(
    state: &AppState,
    module: &str,
    name: &str,
    rest: String,
    peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    method: Method,
    uri: &Uri,
    headers: HeaderMap,
    jar: &CookieJar,
    body: Bytes,
) -> Response {
    let peer_addr = peer.map(|p| p.0.0);
    let client_ip = request_client_ip(state, peer_addr, &headers);
    if let Some(ip) = client_ip
        && let Err(limited) = sc_ratelimit::global().hit(&format!("webhook:{ip}"), WEBHOOK_RATE)
    {
        let secs = limited.retry_after_secs();
        let mut response = json_error(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many webhook requests from this address; retry in {secs} s"),
        );
        if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }
    // The route's own body limit has already refused a larger body with a
    // `413`; this is the belt for a transport that streamed past it.
    if body.len() > WEBHOOK_MAX_BODY {
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("a webhook's body is at most {WEBHOOK_MAX_BODY} bytes"),
        );
    }
    let Some(modules) = state.apps.modules() else {
        return json_error(StatusCode::NOT_FOUND, "this server runs no modules");
    };
    // The visitor (WA1.7) and the request's cookies other than the server's
    // own (WA1.7a): the module is handed only what its webhook declared.
    let visitor = crate::visitor::Visitor::of(state, &headers, jar);
    let location = crate::router::visitor_location(state, &headers, peer_addr, client_ip);
    // The id a "keep" answer sets, decided before the call so that a request
    // with none is told it (`req.newVisitor`, WA2.5) and the cookie holds it.
    let next_visitor = visitor.id_or_new();
    let request = WebhookRequest {
        method: method.as_str().to_owned(),
        query: parse_query(uri),
        rest,
        body: body.to_vec(),
        // What the server knows about the request (TODO-web-analytics WA1.5):
        // the application whose host it came to (the cookie is read for a
        // preview's sake and still withheld from the module), the client's
        // address through the trusted proxies, the instance's hosts, and where
        // the visitor is (WA1.9).
        app: crate::router::webhook_app(state, &headers, jar),
        ip: client_ip.map(|ip| ip.to_string()),
        country: location.country,
        region: location.region,
        visitor: visitor.id().map(str::to_owned),
        new_visitor: visitor.id().is_none().then(|| next_visitor.clone()),
        ..request_facts(state, &headers, jar)
    };
    match modules.webhook(module, name, request).await {
        Ok(Some(answer)) => {
            let mut response = Response::new(Body::from(answer.body));
            *response.status_mut() =
                StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            for (k, v) in answer.headers {
                // A module sets cookies through `cookies` and `visitor`, which
                // the server scopes; a `Set-Cookie` of the server's own is
                // dropped (WA1.8).
                if k.eq_ignore_ascii_case("set-cookie") && crate::router::sets_server_cookie(&v) {
                    continue;
                }
                if let (Ok(k), Ok(v)) = (HeaderName::try_from(k), HeaderValue::from_str(&v)) {
                    response.headers_mut().insert(k, v);
                }
            }
            let secure = state.secure_cookies;
            let mut cookies: Vec<axum_extra::extract::cookie::Cookie<'static>> =
                match answer.visitor {
                    Some(VisitorAnswer::Keep) => visitor.keep(&next_visitor, secure),
                    Some(VisitorAnswer::Forget) => visitor.forget(),
                    None => Vec::new(),
                };
            for cookie in answer.cookies {
                cookies.push(crate::visitor::module_cookie(
                    &cookie.name,
                    cookie.set,
                    visitor.shared_domain(),
                    secure,
                ));
            }
            for cookie in cookies {
                if let Ok(value) = HeaderValue::from_str(&cookie.encoded().to_string()) {
                    response.headers_mut().append(header::SET_COOKIE, value);
                }
            }
            response
        }
        Ok(None) => json_error(
            StatusCode::NOT_FOUND,
            format!("no module here receives webhooks at `{module}/{name}`"),
        ),
        Err(err) => {
            // A failure, not an answer: logged, raised as the `error` event,
            // and a `500` so the provider tries again later.
            sc_log::log_error!(
                "feldspar: the webhook `{module}/{name}` failed: {}",
                err.chain()
            );
            if let (Some(triggers), Some(catalog)) = (state.apps.triggers(), state.apps.catalog()) {
                let event =
                    sc_action::Event::error(err.kind(), err.to_string(), "POST", uri.path());
                triggers.fire(catalog, &event).await;
            }
            json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
        }
    }
    .into_response()
}
