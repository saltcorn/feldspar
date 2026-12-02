//! **The visitor of the page being rendered** (TODO-web-analytics WA9.1,
//! WA9.4): what a running page may ask the server about whoever is looking at
//! it, and tell the server they did.
//!
//! A framework that renders pages in a code body (Astro's A/B tests) must know
//! whether the visitor may be counted and identified, and has goals to
//! announce. Who knows, and who listens, is a module (the visits module), which
//! this layer cannot name. So the server puts a [`VisitorHost`] around the
//! request ([`scope`]), and the code body's `db` handle reaches it
//! (`sc_api::code_host`, `op: "visitor"`). A task-local reaches a code body's
//! host calls, which are served on the task that runs the body.
//!
//! Outside such a request, and on an instance where no module has anything to
//! say, there is none, and everything is as it was without it.

use std::future::Future;
use std::sync::Arc;

use serde_json::Value as Json;

/// What may be done with a visitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisitorStanding {
    /// Whether they may be counted at all.
    pub count: bool,
    /// Whether they may be identified: the visitor cookie set and read.
    pub identify: bool,
}

impl VisitorStanding {
    /// The answer when there is none to be had: neither.
    pub const NO: VisitorStanding = VisitorStanding {
        count: false,
        identify: false,
    };
}

/// Something the visitor did, announced by the page.
#[derive(Debug, Clone, PartialEq)]
pub struct VisitorEvent {
    /// Its name: `signup`.
    pub name: String,
    /// What the page says about it: `{ value, currency, order }`.
    pub props: Json,
    /// The path of the page it happened on.
    pub path: String,
    /// Whether the visitor's browser brought it about alone (a followed
    /// `<Goal>` link), rather than the page's own code.
    pub browser: bool,
}

/// An A/B test whose goal may be a conversion, as the page describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionTest {
    /// The test's name.
    pub experiment: String,
    /// The goal's name: `purchase`.
    pub goal: String,
    /// Whether the goal was said to be a conversion (`conversion:purchase`).
    pub explicit: bool,
    /// How long after seeing the variant a conversion counts, in milliseconds.
    pub window_ms: i64,
    /// How long after seeing the variant a visitor counts, in milliseconds.
    pub settle_ms: i64,
}

/// The server's side of one request's visitor.
#[async_trait::async_trait]
pub trait VisitorHost: Send + Sync {
    /// What may be done with the visitor on the page at `path`, or `None` when
    /// nothing installed has a say.
    async fn check(&self, path: &str) -> Option<VisitorStanding>;

    /// The counts of an A/B test of this application whose goal is a conversion
    /// (TODO-web-analytics WA9.5): `{ variant: { exposures, conversions } }`.
    /// `None` when the goal is not one; the site's own goals are the page's.
    async fn conversions(&self, test: ConversionTest) -> Option<Json>;

    /// Tell whoever listens that the visitor did something. It never fails the
    /// page: what goes wrong is logged.
    async fn event(&self, event: VisitorEvent);
}

tokio::task_local! {
    static CURRENT: Arc<dyn VisitorHost>;
}

/// Run `future`, one request's answer, with `host` for its visitor.
pub async fn scope<F: Future>(host: Option<Arc<dyn VisitorHost>>, future: F) -> F::Output {
    match host {
        Some(host) => CURRENT.scope(host, future).await,
        None => future.await,
    }
}

/// The host of the request the task is answering, if any.
pub fn current() -> Option<Arc<dyn VisitorHost>> {
    CURRENT.try_with(Arc::clone).ok()
}
