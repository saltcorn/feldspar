//! **The visitor of a page being rendered**, as the modules see them
//! (TODO-web-analytics WA9.1, WA9.4).
//!
//! A page that runs an A/B test asks whether its visitor may be counted and
//! identified, and announces the goals they reach
//! ([`sc_catalog::visitor_host`]). Both go to the modules that have a say: those
//! with one of their **page scripts switched on** for the application. An
//! application that switched none on, and one whose modules say nothing, gets
//! no host, and its pages do as they always did.
//!
//! **When in doubt, no.** A check that fails or takes longer than
//! [`CHECK_TIMEOUT`], and a module that is installed but did not load, answer
//! no. Where several modules have a say, all must agree.
//!
//! Nothing is asked until a page asks: an ordinary page costs nothing.

use std::sync::Arc;
use std::time::Duration;

use axum_extra::extract::CookieJar;
use sc_catalog::visitor_host::{ConversionTest, VisitorEvent, VisitorHost, VisitorStanding};
use sc_module::{LoadedModule, WebhookApp, WebhookRequest};

use crate::modules::ModuleServices;
use crate::router::AppState;

/// How long a page waits to be told whether its visitor may be counted.
const CHECK_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a page waits for an announced event to be recorded. It is recorded
/// all the same when that takes longer.
const EVENT_WAIT: Duration = Duration::from_secs(2);

/// One request's visitor, and the modules of the application that have a say.
pub(crate) struct PageVisitor {
    modules: Arc<ModuleServices>,
    /// The request, as a webhook would be told it. The path is the page's.
    request: WebhookRequest,
}

/// Whether `loaded` has a page script among `enabled` (`<module>:<name>`).
fn has_script(loaded: &LoadedModule, enabled: &[String]) -> bool {
    enabled.iter().any(|key| {
        key.rsplit_once(':')
            .is_some_and(|(module, _)| module == loaded.module.name)
    })
}

/// Whether `loaded` may have something to say: it exports `visitors`, or it
/// did not load and so nobody knows.
fn may_say(loaded: &LoadedModule) -> bool {
    loaded.manifest.is_none() || loaded.visitors().is_some()
}

/// The host for one request to `app`, or `None` when no module has a say.
pub(crate) fn host_for(
    state: &AppState,
    app: WebhookApp,
    headers: &axum::http::HeaderMap,
    jar: &CookieJar,
    client_ip: Option<std::net::IpAddr>,
    location: &crate::location::Location,
    visitor: &crate::visitor::Visitor,
) -> Option<Arc<dyn VisitorHost>> {
    let modules = state.apps.modules()?;
    if !modules
        .modules()
        .modules()
        .iter()
        .any(|m| has_script(m, &app.page_scripts) && may_say(m))
    {
        return None;
    }
    let request = WebhookRequest {
        method: "GET".to_owned(),
        app: Some(app),
        ip: client_ip.map(|ip| ip.to_string()),
        country: location.country.clone(),
        region: location.region.clone(),
        visitor: visitor.id().map(str::to_owned),
        ..crate::webhooks::request_facts(state, headers, jar)
    };
    Some(Arc::new(PageVisitor {
        modules: Arc::clone(modules),
        request,
    }))
}

impl PageVisitor {
    fn request(&self, path: &str) -> WebhookRequest {
        WebhookRequest {
            rest: path.trim_start_matches('/').to_owned(),
            ..self.request.clone()
        }
    }

    fn enabled(&self) -> &[String] {
        self.request
            .app
            .as_ref()
            .map(|app| app.page_scripts.as_slice())
            .unwrap_or_default()
    }
}

#[async_trait::async_trait]
impl VisitorHost for PageVisitor {
    async fn check(&self, path: &str) -> Option<VisitorStanding> {
        let set = self.modules.modules();
        let mut standing: Option<VisitorStanding> = None;
        for loaded in set.modules() {
            if !has_script(loaded, self.enabled()) || !may_say(loaded) {
                continue;
            }
            let asked = tokio::time::timeout(
                CHECK_TIMEOUT,
                self.modules.visitors_check(loaded, self.request(path)),
            );
            let name = &loaded.module.name;
            let said = if loaded.manifest.is_none() {
                Some(VisitorStanding::NO)
            } else {
                match asked.await {
                    Ok(Ok(said)) => said,
                    Ok(Err(e)) => {
                        sc_log::log_error!(
                            "feldspar: `{name}` could not say whether a visitor may be counted: {}",
                            e.chain()
                        );
                        Some(VisitorStanding::NO)
                    }
                    Err(_) => {
                        sc_log::log_error!(
                            "feldspar: `{name}` took too long to say whether a visitor may be counted"
                        );
                        Some(VisitorStanding::NO)
                    }
                }
            };
            if let Some(said) = said {
                let before = standing.unwrap_or(VisitorStanding {
                    count: true,
                    identify: true,
                });
                standing = Some(VisitorStanding {
                    count: before.count && said.count,
                    identify: before.identify && said.identify,
                });
            }
        }
        standing
    }

    async fn conversions(&self, test: ConversionTest) -> Option<serde_json::Value> {
        // Another module's say over visitors is not the visits module's tables.
        if !self
            .enabled()
            .iter()
            .any(|key| key == sc_analytics::visits::PAGE_SCRIPT)
        {
            return None;
        }
        let goal = sc_analytics::experiments::ConversionGoal {
            site: self.request.app.as_ref()?.name.clone(),
            experiment: test.experiment,
            name: test.goal,
            explicit: test.explicit,
            window_ms: test.window_ms,
            settle_ms: test.settle_ms,
        };
        let counts = self.modules.experiment_counts(goal).await?;
        Some(
            counts
                .into_iter()
                .map(|(variant, n)| {
                    let n = serde_json::json!({
                        "exposures": n.exposures,
                        "conversions": n.conversions,
                    });
                    (variant, n)
                })
                .collect(),
        )
    }

    async fn event(&self, event: VisitorEvent) {
        let set = self.modules.modules();
        for (at, loaded) in set.modules().iter().enumerate() {
            if !has_script(loaded, self.enabled()) || loaded.visitors().is_none_or(|v| !v.event) {
                continue;
            }
            let (modules, set) = (Arc::clone(&self.modules), Arc::clone(&set));
            let (request, event) = (self.request(&event.path), event.clone());
            // A task of its own, so a visitor who leaves does not undo it.
            let recording = sc_catalog::spawn_scoped(async move {
                let Some(loaded) = set.modules().get(at) else {
                    return;
                };
                if let Err(e) = modules.visitors_event(loaded, request, &event).await {
                    sc_log::log_error!(
                        "feldspar: `{}` did not record the event `{}`: {}",
                        loaded.module.name,
                        event.name,
                        e.chain()
                    );
                }
            });
            let _ = tokio::time::timeout(EVENT_WAIT, recording).await;
        }
    }
}
