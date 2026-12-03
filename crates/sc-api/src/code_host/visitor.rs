//! `op: "visitor"` — a page asking the server about whoever is looking at it,
//! and announcing what they did (TODO-web-analytics WA9.1, WA9.4). A server
//! rendered framework's runtime sends these over its `db` handle:
//!
//! ```json
//! { "op": "visitor", "what": "check", "path": "/offer" }
//! { "op": "visitor", "what": "event", "path": "/offer", "name": "signup",
//!   "props": { "value": 30 }, "browser": false }
//! { "op": "visitor", "what": "conversions", "experiment": "hero", "goal": "purchase",
//!   "explicit": false, "window_ms": 604800000, "settle_ms": 604800000 }
//! ```
//!
//! `check` answers `{ count, identify }`, or `null` when no module has a say;
//! `event` answers `true` when there was somebody to tell; `conversions`
//! answers a test's counts by variant (WA9.5), or `null` when its goal is not a
//! conversion. All are the
//! request's own [`VisitorHost`](sc_catalog::visitor_host::VisitorHost): a body
//! run outside one (a schedule, a build) gets `null` or `false`.

use sc_catalog::visitor_host::{self, ConversionTest, VisitorEvent};
use sc_error::{Error, Result};
use serde_json::{Value as Json, json};

/// The longest period a test may name: 90 days.
const MAX_PERIOD_MS: i64 = 90 * 24 * 3600 * 1000;

pub(super) async fn answer(request: &Json) -> Result<Json> {
    let text = |key: &str| request.get(key).and_then(Json::as_str).unwrap_or_default();
    let host = visitor_host::current();
    match text("what") {
        "check" => Ok(match host {
            Some(host) => host.check(text("path")).await.map_or(
                Json::Null,
                |s| json!({ "count": s.count, "identify": s.identify }),
            ),
            None => Json::Null,
        }),
        "event" => {
            let Some(host) = host else {
                return Ok(Json::Bool(false));
            };
            host.event(VisitorEvent {
                name: text("name").to_owned(),
                props: request.get("props").cloned().unwrap_or(Json::Null),
                path: text("path").to_owned(),
                browser: request.get("browser") == Some(&Json::Bool(true)),
            })
            .await;
            Ok(Json::Bool(true))
        }
        "conversions" => {
            let Some(host) = host else {
                return Ok(Json::Null);
            };
            let ms = |key: &str| {
                request
                    .get(key)
                    .and_then(Json::as_i64)
                    .filter(|ms| (0..=MAX_PERIOD_MS).contains(ms))
                    .ok_or_else(|| {
                        Error::invalid(format!("`{key}` is 0 to 90 days, in milliseconds"))
                    })
            };
            let test = ConversionTest {
                experiment: text("experiment").to_owned(),
                goal: text("goal").to_owned(),
                explicit: request.get("explicit") == Some(&Json::Bool(true)),
                window_ms: ms("window_ms")?,
                settle_ms: ms("settle_ms")?,
            };
            Ok(host.conversions(test).await.unwrap_or(Json::Null))
        }
        other => Err(Error::invalid(format!(
            "a visitor request is `check`, `event` or `conversions`, not `{other}`"
        ))),
    }
}
