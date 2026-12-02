//! **Module webhooks**: requests from another service that the server routes to
//! a module (TODO-payments P1.1, design C1).
//!
//! A payment provider tells the module that a payment succeeded by posting to a
//! URL the admin registered with it. The module declares what it receives:
//!
//! ```js
//! webhooks: {
//!   events: {
//!     description: "Payment events from the provider",
//!     handle: async (req, ctx) => ({ status: 200, body: { ok: true } }),
//!   },
//! }
//! ```
//!
//! and the server serves it at `POST /_feldspar/hooks/<module>/<name>[/<rest>]`
//! on the admin host — one stable URL to register, as the OAuth callback is.
//! `<module>` is the package name without its npm scope ([`hook_segment`]):
//! `@feldspar/payments` receives at `/_feldspar/hooks/payments/…`.
//!
//! ## What a request is
//!
//! `req.rawBody` is the **bytes as sent**, because a provider signs those bytes
//! and a body parsed and re-serialised on the way would no longer verify.
//! `req.headers` are lower-cased; `req.rest` is the path after the webhook's
//! name. There is no session and no CSRF check: the caller is a provider's
//! server, and a webhook authenticates by verifying the signature itself.
//!
//! ## The visitor, and the module's own cookies
//!
//! A webhook a browser calls — a page script's beacon (TODO-web-analytics
//! WA2.5) — may need to know who the browser is. It declares what it needs:
//!
//! ```js
//! webhooks: {
//!   e: { visitor: true, cookies: ["vc_consent"], handle: async (req) => ({
//!     status: 204, visitor: "keep", cookies: { vc_consent: { value: "a1", max_age: 15552000 } },
//!   }) },
//! }
//! ```
//!
//! - **`visitor: true`** (WA1.7): `req.visitor` is the browser's visitor id
//!   (the router's cookie, shared between applications when Settings →
//!   Authentication says so), or `null`. The answer may say `visitor: "keep"` —
//!   mint one if there is none, and set it — or `"forget"`, which expires it.
//!   The server sets the cookie, `HttpOnly`: Safari deletes what a script
//!   stores after a week without a visit. A request that carried no id is
//!   told the one a `"keep"` answer will set, `req.newVisitor` (WA2.5), so a
//!   beacon can store the visitor on the very request that makes them.
//! - **`req.app.scripts`**: the names of the module's own page scripts the
//!   application has switched on (WA2.5): a beacon from an application whose
//!   script is off can be ignored.
//! - **`cookies: [names]`** (WA1.7a): the module's own cookies, each named with
//!   the module's prefix ([`check_webhook_cookies`]). `req.cookies` has only
//!   those, and the answer may set them, `{ name: { value, max_age } }`, or
//!   expire one, `{ name: null }`. The server sets them `HttpOnly`,
//!   `SameSite=Lax`, `Secure` on HTTPS, on the host or — with the shared visitor
//!   cookie on — the base domain. A name the webhook did not declare is dropped.
//!
//! Every other cookie, the server's own above all, stays withheld.
//!
//! ## The module's authority, over the module's tables
//!
//! Nobody signed in, so a webhook runs as **the module** — the admin role, with
//! `{ "module": <name>, "webhook": <name> }` as its writes' user — over **only
//! the tables its module declared**, and reads of the ones its settings name
//! ([`crate::reads`]): the same [`ScopedTables`] a service's `ctx.db` is. A webhook is a service's moment rather than a service's life,
//! so its call is bounded like an action's: the wall clock and the budget of
//! asks.

use base64::Engine;
use sc_action::TriggerDispatcher;
use sc_api::code_host::{TableHost, TriggerRunHost, schema_snapshot};
use sc_catalog::visitor_host::{VisitorEvent, VisitorStanding};
use sc_catalog::{AdminPrincipal, Catalog};
use sc_error::{Error, Result};
use sc_expr::{CodeHosts, TriggerHost};
use serde_json::{Map, Value as Json, json};

use crate::files::{ModuleFiles, file_areas};
use crate::host::{AskSurface, Asks, CallHosts, ModuleHost};
use crate::module::ModuleLanguage;
use crate::modules::{LoadedModule, ModuleSet};
use crate::services::ScopedTables;

/// Where every module webhook is served, before `<module>/<name>`.
pub const HOOKS_PREFIX: &str = "/_feldspar/hooks";

/// The largest body a webhook is handed (1 MiB). A provider's event is a few
/// kilobytes; this is the cap on what an unauthenticated caller can make the
/// server hold before the module has verified anything.
pub const WEBHOOK_MAX_BODY: usize = 1024 * 1024;

/// One request to a module's webhook, as it arrived.
#[derive(Debug, Clone, Default)]
pub struct WebhookRequest {
    /// The HTTP method — `POST`.
    pub method: String,
    /// The headers, lower-cased, without `cookie` (a webhook has no session,
    /// and a module has no business reading a browser's).
    pub headers: Vec<(String, String)>,
    /// The query string's parameters, in order.
    pub query: Vec<(String, String)>,
    /// The path after the webhook's name, without its leading slash: `""` for
    /// `/_feldspar/hooks/payments/events`, `"acct_1"` for `…/events/acct_1`.
    pub rest: String,
    /// The body, byte for byte.
    pub body: Vec<u8>,
    /// The application whose host the request came to (TODO-web-analytics
    /// WA1.5), or `None` on the admin host.
    pub app: Option<WebhookApp>,
    /// The client's address, resolved through the trusted proxies.
    pub ip: Option<String>,
    /// Whether the user agent is a crawler's (WA9.3): the server's one list.
    pub crawler: bool,
    /// Every host this instance serves: the admin's, the base domains, and
    /// each application's. A referrer on one of them is the instance's own.
    pub hosts: Vec<String>,
    /// The visitor's country (ISO 3166-1), when the server knows it.
    pub country: Option<String>,
    /// The visitor's region (ISO 3166-2), when the server knows it.
    pub region: Option<String>,
    /// The browser's visitor id, for a webhook that declared `visitor: true`
    /// and a request that carried one (WA1.7).
    pub visitor: Option<String>,
    /// For a webhook that declared `visitor: true` and a request that carried
    /// no visitor id: the id the visitor cookie will hold if the answer is
    /// `visitor: "keep"` (WA2.5), so what the webhook stores on the beacon that
    /// makes the visitor already names them.
    pub new_visitor: Option<String>,
    /// The module's own cookies the request carried, of those the webhook
    /// declared (WA1.7a).
    pub cookies: std::collections::BTreeMap<String, String>,
}

/// What a webhook answered about the visitor cookie (WA1.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisitorAnswer {
    /// Keep the visitor id: mint one if the request carried none, and set it.
    Keep,
    /// Expire it, in both scopes.
    Forget,
}

/// One of the module's own cookies a webhook answered with (WA1.7a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieAnswer {
    /// Its name: one the webhook declared.
    pub name: String,
    /// Its new value and how long it lasts in seconds (`None`: until the
    /// browser closes), or `None` to expire it.
    pub set: Option<(String, Option<i64>)>,
}

/// The application a webhook request came to, as `req.app`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookApp {
    /// Its name.
    pub name: String,
    /// Its id.
    pub id: String,
    /// Its origin, as the request reached it: `https://shop.example.com`.
    pub url: String,
    /// The page scripts the application has switched on, by key
    /// (`<module>:<name>`, WA1.3). The module is told the names of its own
    /// (`req.app.scripts`), so a beacon from an application that has not
    /// switched its script on can be refused (WA2.5).
    pub page_scripts: Vec<String>,
}

/// What a webhook answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookResponse {
    /// The status the provider sees: a 2xx stops its retries.
    pub status: u16,
    /// The headers the handler set, lower-cased, with a `content-type` for a
    /// body it did not type itself.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
    /// What to do with the visitor cookie, when the webhook declared
    /// `visitor: true` and said (WA1.7).
    pub visitor: Option<VisitorAnswer>,
    /// The module's own cookies to set or expire: only names the webhook
    /// declared (WA1.7a).
    pub cookies: Vec<CookieAnswer>,
}

/// The URL segment `module` is addressed by: the package name without its npm
/// scope — `@feldspar/payments` is `payments`.
pub fn hook_segment(module: &str) -> &str {
    match module.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').map_or(module, |(_, name)| name),
        None => module,
    }
}

/// The path a module's webhook is served at, for the module card.
pub fn hook_path(module: &str, webhook: &str) -> String {
    format!("{HOOKS_PREFIX}/{}/{webhook}", hook_segment(module))
}

/// Check the cookies each of `module`'s webhooks, and its `visitors`
/// (WA9.1), declared (WA1.7a), keeping
/// the valid ones and answering a sentence for each that is not.
///
/// A module's cookie is named with **the module's prefix**: its URL segment and
/// `_` (`visits_…` for `@feldspar/visits`), or the prefix up to the first `_`
/// of a table it declares (`vc_…` for a module whose tables are `vc_*`). So a
/// module cannot read or set another module's cookies, an application's own,
/// or — never starting `sc_` — the server's.
pub fn check_webhook_cookies(
    module: &str,
    tables: &[String],
    webhooks: &mut [crate::host::WebhookManifest],
    visitors: Option<&mut crate::host::VisitorsManifest>,
) -> Vec<String> {
    let segment = hook_segment(module).replace('-', "_");
    let mut prefixes = vec![format!("{segment}_")];
    for table in tables {
        if let Some((head, _)) = table.split_once('_')
            && !head.is_empty()
        {
            prefixes.push(format!("{head}_"));
        }
    }
    let mut issues = Vec::new();
    let declared = webhooks
        .iter_mut()
        .map(|w| (format!("the webhook `{}`", w.name), &mut w.cookies))
        .chain(
            visitors
                .into_iter()
                .map(|v| ("its `visitors`".to_owned(), &mut v.cookies)),
        );
    for (what, cookies) in declared {
        let mut kept: Vec<String> = Vec::new();
        for name in std::mem::take(cookies) {
            let identifier = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            let owned = prefixes
                .iter()
                .any(|p| name.len() > p.len() && name.starts_with(p.as_str()));
            if !identifier || name.starts_with("sc_") || !owned {
                issues.push(format!(
                    "{what} may not use the cookie `{name}`: a module's cookie is \
                     named with its prefix ({})",
                    prefixes
                        .iter()
                        .map(|p| format!("`{p}…`"))
                        .collect::<Vec<_>>()
                        .join(" or ")
                ));
            } else if !kept.contains(&name) {
                kept.push(name);
            }
        }
        *cookies = kept;
    }
    issues
}

/// The loaded JavaScript module `segment` addresses, by [`hook_segment`].
///
/// `Ok(None)` when no module is addressed by it. Two modules whose names differ
/// only by scope (`@a/pay` and `@b/pay`) would share a segment, and that is an
/// error naming both rather than a coin toss over which one a provider's events
/// reach.
pub fn webhook_module<'a>(set: &'a ModuleSet, segment: &str) -> Result<Option<&'a LoadedModule>> {
    let matching: Vec<&LoadedModule> = set
        .modules()
        .iter()
        .filter(|m| m.module.language == ModuleLanguage::JavaScript)
        .filter(|m| {
            m.manifest
                .as_ref()
                .is_some_and(|mf| !mf.webhooks.is_empty())
        })
        .filter(|m| hook_segment(&m.module.name) == segment)
        .collect();
    match matching.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        many => Err(Error::config(format!(
            "`{segment}` names the webhooks of {} modules ({}), so no request to it can be \
             routed: uninstall one of them",
            many.len(),
            many.iter()
                .map(|m| format!("`{}`", m.module.name))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// What stands behind a module webhook's admin authority: an installed
/// module's handler, which an administrator installed, run on an unsigned
/// request it must verify itself, its `db` confined to the module's own
/// tables. Listed in the system-authority inventory.
pub const MODULE_WEBHOOK: &str = "a module's webhook (sc-module webhooks.rs)";

/// The user a webhook's writes carry: the module and the webhook, by name.
fn webhook_user(module: &str, webhook: &str) -> Json {
    json!({ "module": module, "webhook": webhook })
}

/// Run `webhook` of `loaded` for `request`, over the module's own tables.
///
/// An error is a failure to run it — the module is not loaded, the handler
/// threw, a refused table — and the caller answers `500` for it, so the
/// provider retries. A handler that *answers* a 4xx or 5xx is not an error.
pub async fn run_webhook(
    catalog: &Catalog,
    host: &ModuleHost,
    dispatcher: Option<&TriggerDispatcher>,
    loaded: &LoadedModule,
    webhook: &str,
    request: WebhookRequest,
) -> Result<WebhookResponse> {
    let module = loaded.module.name.as_str();
    let declared = loaded
        .manifest
        .as_ref()
        .is_some_and(|m| m.webhooks.iter().any(|w| w.name == webhook));
    if !declared {
        return Err(Error::not_found(format!(
            "module `{module}` has no webhook `{webhook}`"
        )));
    }
    let manifest = loaded
        .manifest
        .as_ref()
        .and_then(|m| m.webhooks.iter().find(|w| w.name == webhook));
    let wants_visitor = manifest.is_some_and(|w| w.visitor);
    let declared_cookies: Vec<String> = manifest.map(|w| w.cookies.clone()).unwrap_or_default();
    // Only what it declared: the visitor id for a webhook that asked, and of
    // the cookies the request carried, its own.
    let mut request = request;
    if !wants_visitor {
        request.visitor = None;
        request.new_visitor = None;
    }
    let answer = run_in_module(
        catalog,
        host,
        dispatcher,
        loaded,
        ("webhook", webhook),
        request,
        &declared_cookies,
        None,
    )
    .await?;
    let mut response = response_from(&answer)?;
    if !wants_visitor {
        response.visitor = None;
    }
    response
        .cookies
        .retain(|c| declared_cookies.contains(&c.name));
    Ok(response)
}

/// Ask `loaded`'s `visitors.check` (WA9.1) what may be done with the visitor
/// of `request`, a page the application is rendering. `Ok(None)` is a module
/// with nothing to say: it exports none, or it answered `null`.
pub async fn run_visitors_check(
    catalog: &Catalog,
    host: &ModuleHost,
    loaded: &LoadedModule,
    request: WebhookRequest,
) -> Result<Option<VisitorStanding>> {
    let Some(visitors) = loaded.visitors().filter(|v| v.check) else {
        return Ok(None);
    };
    let answer = run_in_module(
        catalog,
        host,
        None,
        loaded,
        ("visitors", "check"),
        request,
        &visitors.cookies,
        None,
    )
    .await?;
    if answer.is_null() {
        return Ok(None);
    }
    let yes = |key: &str| answer.get(key) == Some(&Json::Bool(true));
    Ok(Some(VisitorStanding {
        count: yes("count"),
        identify: yes("identify"),
    }))
}

/// Tell `loaded`'s `visitors.event` (WA9.4) what the visitor of `request` did,
/// if it listens.
pub async fn run_visitors_event(
    catalog: &Catalog,
    host: &ModuleHost,
    dispatcher: Option<&TriggerDispatcher>,
    loaded: &LoadedModule,
    request: WebhookRequest,
    event: &VisitorEvent,
) -> Result<()> {
    let Some(visitors) = loaded.visitors().filter(|v| v.event) else {
        return Ok(());
    };
    let event = json!({
        "name": event.name,
        "props": event.props,
        "browser": event.browser,
    });
    run_in_module(
        catalog,
        host,
        dispatcher,
        loaded,
        ("visitors", "event"),
        request,
        &visitors.cookies,
        Some(event),
    )
    .await
    .map(drop)
}

/// Run one of `loaded`'s handlers of a request — `("webhook", <name>)`, or
/// `("visitors", "check" | "event")` — as the module, over its own tables.
#[allow(clippy::too_many_arguments)]
async fn run_in_module(
    catalog: &Catalog,
    host: &ModuleHost,
    dispatcher: Option<&TriggerDispatcher>,
    loaded: &LoadedModule,
    (kind, name): (&'static str, &str),
    mut request: WebhookRequest,
    declared_cookies: &[String],
    event: Option<Json>,
) -> Result<Json> {
    let module = loaded.module.name.as_str();
    let user = match kind {
        "webhook" => webhook_user(module, name),
        _ => json!({ "module": module, "visitors": name }),
    };
    let tables = crate::services::TableScope::of(loaded)
        .with_trigger_reads(catalog, loaded)
        .await;
    let areas = file_areas(&loaded.table_declarations());
    // The module's authority (§13.x "Webhooks"): the admin role, with
    // `{ module, webhook }` as the writes' user. A named proof listed in the
    // system-authority inventory (security review 2026-11 E5,
    // TODO-type-hardening H3.6), confined to the module's tables below.
    let admin = AdminPrincipal::vouched(Some(user), MODULE_WEBHOOK);
    let scoped = ScopedTables {
        inner: TableHost::new(catalog).for_admin(&admin),
        catalog,
        module,
        tables: &tables,
        kind,
    };
    let triggers = dispatcher.map(|d| TriggerRunHost::new(d, catalog).for_admin(&admin));
    let files = ModuleFiles::new(catalog, module, &areas);
    let roles = crate::roles::ModuleRoles::new(catalog, module, loaded.module.permissions.roles);
    let credits = crate::credits::ModuleCredits::new(catalog, module);
    let schema = schema_snapshot(catalog).ok();
    let call = CallHosts {
        hosts: CodeHosts {
            host: Some(&scoped),
            triggers: triggers.as_ref().map(|t| t as &dyn TriggerHost),
            ..CodeHosts::default()
        },
        schema: schema.as_deref(),
        views: None,
        module_files: Some(&files),
        asks: Asks::default()
            .with(AskSurface::Roles, &roles)
            .with(AskSurface::Credits, &credits),
    };
    if request.visitor.is_some() {
        request.new_visitor = None;
    }
    // Of the application's page scripts, this module's own.
    let own = format!("{module}:");
    if let Some(app) = request.app.as_mut() {
        app.page_scripts.retain(|key| key.starts_with(&own));
    }
    request
        .cookies
        .retain(|name, _| declared_cookies.contains(name));
    let mut request = request_json(&request);
    match kind {
        "webhook" => host.run_webhook(module, name, request, call).await,
        _ => {
            request["event"] = event.unwrap_or(Json::Null);
            host.run_visitors(module, name, request, call).await
        }
    }
}

/// The request as the host script takes it: the body base64, the headers an
/// object (a repeated header joined with `, `, as HTTP allows).
pub(crate) fn request_json(request: &WebhookRequest) -> Json {
    let mut headers = Map::new();
    for (name, value) in &request.headers {
        let name = name.to_ascii_lowercase();
        match headers.get_mut(&name) {
            Some(Json::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(value);
            }
            _ => {
                headers.insert(name, Json::String(value.clone()));
            }
        }
    }
    let mut query = Map::new();
    for (name, value) in &request.query {
        query
            .entry(name.clone())
            .or_insert_with(|| Json::String(value.clone()));
    }
    json!({
        "method": request.method,
        "headers": headers,
        "query": query,
        "rest": request.rest,
        "body": base64::engine::general_purpose::STANDARD.encode(&request.body),
        "app": request.app.as_ref().map(|app| json!({
            "name": app.name,
            "id": app.id,
            "url": app.url,
            // The names: the module is the receiving one.
            "scripts": app
                .page_scripts
                .iter()
                .map(|key| key.rsplit_once(':').map_or(key.as_str(), |(_, name)| name))
                .collect::<Vec<_>>(),
        })),
        "ip": request.ip,
        "crawler": request.crawler,
        "hosts": request.hosts,
        "country": request.country,
        "region": request.region,
        "visitor": request.visitor,
        "new_visitor": request.new_visitor,
        "cookies": request.cookies,
    })
}

/// The host script's `{ status, headers, body }` as a response.
pub(crate) fn response_from(answer: &Json) -> Result<WebhookResponse> {
    let status = answer
        .get("status")
        .and_then(Json::as_u64)
        .and_then(|s| u16::try_from(s).ok())
        .filter(|s| (100..=599).contains(s))
        .ok_or_else(|| Error::invalid(format!("a webhook answered no status: {answer}")))?;
    let headers = answer
        .get("headers")
        .and_then(Json::as_object)
        .map(|h| {
            h.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    let body = match answer.get("body").and_then(Json::as_str) {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| Error::invalid(format!("a webhook's answer is not base64: {e}")))?,
        None => Vec::new(),
    };
    let visitor = match answer.get("visitor").and_then(Json::as_str) {
        Some("keep") => Some(VisitorAnswer::Keep),
        Some("forget") => Some(VisitorAnswer::Forget),
        _ => None,
    };
    let cookies = answer
        .get("cookies")
        .and_then(Json::as_object)
        .map(|set| {
            set.iter()
                .filter_map(|(name, value)| {
                    let set = match value {
                        Json::Null => None,
                        Json::Object(cookie) => Some((
                            cookie.get("value")?.as_str()?.to_owned(),
                            cookie.get("max_age").and_then(Json::as_i64),
                        )),
                        _ => return None,
                    };
                    Some(CookieAnswer {
                        name: name.clone(),
                        set,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(WebhookResponse {
        status,
        headers,
        body,
        visitor,
        cookies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_is_addressed_by_its_name_without_its_scope() {
        assert_eq!(hook_segment("@feldspar/payments"), "payments");
        assert_eq!(hook_segment("payments"), "payments");
        assert_eq!(hook_segment("@odd"), "@odd");
        assert_eq!(
            hook_path("@feldspar/payments", "events"),
            "/_feldspar/hooks/payments/events"
        );
    }

    #[test]
    fn repeated_headers_are_joined_and_the_body_crosses_as_base64() {
        let request = WebhookRequest {
            method: "POST".into(),
            headers: vec![("X-Sig".into(), "a".into()), ("x-sig".into(), "b".into())],
            query: vec![("q".into(), "1".into())],
            rest: "acct".into(),
            body: vec![0, 255, 10],
            ..WebhookRequest::default()
        };
        let json = request_json(&request);
        assert_eq!(json["app"], Json::Null);
        assert_eq!(json["hosts"], json!([]));
        assert_eq!(json["headers"]["x-sig"], json!("a, b"));
        assert_eq!(json["body"], json!("AP8K"));
        assert_eq!(json["query"]["q"], json!("1"));

        // The application's page scripts reach the module by name (WA2.5).
        let request = WebhookRequest {
            app: Some(WebhookApp {
                name: "shop".into(),
                id: "1".into(),
                url: "https://shop.example.com".into(),
                page_scripts: vec!["@feldspar/visits:pv".into()],
            }),
            new_visitor: Some("0123".into()),
            ..WebhookRequest::default()
        };
        let json = request_json(&request);
        assert_eq!(json["app"]["scripts"], json!(["pv"]));
        assert_eq!(json["new_visitor"], json!("0123"));
    }

    #[test]
    fn an_answer_becomes_a_response() {
        let response = response_from(&json!({
            "status": 202,
            "headers": { "content-type": "text/plain" },
            "body": "cG9uZw==",
        }))
        .unwrap();
        assert_eq!(response.status, 202);
        assert_eq!(response.body, b"pong");
        assert_eq!(response.visitor, None);
        assert!(response.cookies.is_empty());
        assert!(response_from(&json!({ "status": 42 })).is_err());

        let response = response_from(&json!({
            "status": 204,
            "visitor": "keep",
            "cookies": {
                "vc_consent": { "value": "a1", "max_age": 60 },
                "vc_old": null,
                "vc_bad": { "max_age": 1 },
            },
        }))
        .unwrap();
        assert_eq!(response.visitor, Some(VisitorAnswer::Keep));
        assert_eq!(
            response.cookies,
            [
                CookieAnswer {
                    name: "vc_consent".into(),
                    set: Some(("a1".into(), Some(60))),
                },
                CookieAnswer {
                    name: "vc_old".into(),
                    set: None,
                },
            ]
        );
    }

    #[test]
    fn a_webhooks_cookies_carry_its_modules_prefix() {
        let mut hooks = vec![crate::host::WebhookManifest {
            name: "e".into(),
            description: String::new(),
            methods: vec!["POST".into()],
            visitor: true,
            cookies: vec![
                "vc_consent".into(),
                "visits_seen".into(),
                "vc_consent".into(),
                "sc_session".into(),
                "other_cookie".into(),
                "vc_".into(),
            ],
        }];
        let issues = check_webhook_cookies(
            "@feldspar/visits",
            &["vc_pageviews".into()],
            &mut hooks,
            None,
        );
        assert_eq!(hooks[0].cookies, ["vc_consent", "visits_seen"]);
        assert_eq!(issues.len(), 3, "{issues:?}");
        assert!(issues[0].contains("`sc_session`"), "{}", issues[0]);
        assert!(issues[0].contains("`visits_…` or `vc_…`"), "{}", issues[0]);
    }
}
