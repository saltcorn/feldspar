//! The switches an operator turns an application off, or partly off, with
//! (TODO-security-monitoring SM7.5, TODO-bus B1.4): during an attack, the
//! application or the one route being abused stops answering, without a
//! deploy and without touching anything else.
//!
//! Three per application:
//!
//! - **disabled** — every request to the application is answered 503;
//! - **read-only** — every request that could write (anything but `GET`,
//!   `HEAD` and `OPTIONS`) is answered 503;
//! - **a route disabled** — requests to one path of the application, and
//!   everything below it, are answered 503: an API mount, one custom query's
//!   path, a page.
//!
//! Each carries the reason the operator gave, when and by whom, so the admin
//! interface can show why the application is off and offer the undo.
//!
//! They are stored in the configuration under [`APP_SWITCHES`], keyed by the
//! application's **id** (a renamed subdomain keeps its switches), so they
//! survive a restart, are copied by a backup and reach every node through the
//! bus's `config` topic. They apply to applications only: the admin interface
//! is not an application, so nothing here can lock an administrator out.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// The configuration key the switches are stored under: an object of
/// application id to [`AppSwitch`].
pub const APP_SWITCHES: &str = "app_switches";

/// The longest reason kept, in characters: a note for the next operator, not
/// an incident report.
pub const MAX_REASON_CHARS: usize = 500;

/// One switch that is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    /// Why, as the operator put it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When it was turned on.
    pub at: DateTime<Utc>,
    /// Who turned it on: a pseudonym, `cli` for the command line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// The switches of one application.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSwitch {
    /// The whole application answers 503.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<Switch>,
    /// Writes are refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<Switch>,
    /// Paths that answer 503, each with everything below it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub routes: BTreeMap<String, Switch>,
}

impl AppSwitch {
    /// Whether no switch is on.
    pub fn is_empty(&self) -> bool {
        self.disabled.is_none() && self.read_only.is_none() && self.routes.is_empty()
    }
}

/// Which switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchKind {
    /// The whole application.
    Disabled,
    /// Its writes.
    ReadOnly,
    /// One path and what is below it ([`normalise_route`]).
    Route(String),
}

impl SwitchKind {
    /// The name events and `--json` use.
    pub fn name(&self) -> &'static str {
        match self {
            SwitchKind::Disabled => "disabled",
            SwitchKind::ReadOnly => "read_only",
            SwitchKind::Route(_) => "route",
        }
    }
}

/// Why a request was refused, for its 503.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// What is switched off, in words.
    pub what: String,
    /// The operator's reason, if they gave one.
    pub reason: Option<String>,
}

impl Refusal {
    /// The message the 503 carries.
    pub fn message(&self) -> String {
        match &self.reason {
            Some(reason) => format!("{} ({reason})", self.what),
            None => self.what.clone(),
        }
    }
}

/// Every application's switches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AppSwitches(pub BTreeMap<String, AppSwitch>);

impl AppSwitches {
    /// The switches in the stored value of [`APP_SWITCHES`] (an internal
    /// key, so not in [`all_config`](crate::all_config)'s answer). A value
    /// that does not read is logged and treated as no switches: refusing
    /// every request over a bad row would be worse.
    pub fn from_stored(stored: Option<&Json>) -> AppSwitches {
        match stored {
            None | Some(Json::Null) => AppSwitches::default(),
            Some(value) => serde_json::from_value(value.clone()).unwrap_or_else(|e| {
                sc_log::log_warn!("`{APP_SWITCHES}` does not read and is ignored: {e}");
                AppSwitches::default()
            }),
        }
    }

    /// The switches of application `app`, if any is on.
    pub fn get(&self, app: &str) -> Option<&AppSwitch> {
        self.0.get(app)
    }

    /// Whether a request to application `app` for `path` is refused, and why.
    /// `writes` is whether its method could write.
    pub fn refusal(&self, app: &str, writes: bool, path: &str) -> Option<Refusal> {
        let switch = self.get(app)?;
        if let Some(off) = &switch.disabled {
            return Some(Refusal {
                what: "this application is switched off by its administrator".to_owned(),
                reason: off.reason.clone(),
            });
        }
        if writes && let Some(off) = &switch.read_only {
            return Some(Refusal {
                what: "this application is read-only for now".to_owned(),
                reason: off.reason.clone(),
            });
        }
        switch
            .routes
            .iter()
            .find(|(route, _)| route_covers(route, path))
            .map(|(route, off)| Refusal {
                what: format!("`{route}` is switched off by the administrator"),
                reason: off.reason.clone(),
            })
    }

    /// Turn `kind` of application `app` on or off. Returns whether anything
    /// changed: turning on a switch that is on keeps its first reason and time.
    pub fn set(&mut self, app: &str, kind: &SwitchKind, on: Option<Switch>) -> bool {
        let entry = self.0.entry(app.to_owned()).or_default();
        let slot = match kind {
            SwitchKind::Disabled => &mut entry.disabled,
            SwitchKind::ReadOnly => &mut entry.read_only,
            SwitchKind::Route(route) => {
                let changed = match on {
                    Some(switch) if !entry.routes.contains_key(route) => {
                        entry.routes.insert(route.clone(), switch);
                        true
                    }
                    Some(_) => false,
                    None => entry.routes.remove(route).is_some(),
                };
                self.0.retain(|_, s| !s.is_empty());
                return changed;
            }
        };
        let changed = match (slot.is_some(), on) {
            (false, Some(switch)) => {
                *slot = Some(switch);
                true
            }
            (true, None) => {
                *slot = None;
                true
            }
            _ => false,
        };
        self.0.retain(|_, s| !s.is_empty());
        changed
    }
}

/// Whether the switch on `route` covers `path`: the path itself and everything
/// below it, never a sibling that only shares a prefix (`/api/order` does not
/// cover `/api/orders`).
pub fn route_covers(route: &str, path: &str) -> bool {
    if route == "/" {
        return true;
    }
    let path = path.trim_end_matches('/');
    path == route
        || path
            .strip_prefix(route)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `route` as it is stored: with a leading `/`, without a trailing one, and
/// with no query. An error for an empty route or one with a query or a
/// fragment, which the operator meant as something else.
pub fn normalise_route(route: &str) -> Result<String> {
    let route = route.trim();
    if route.is_empty() {
        return Err(Error::invalid("a route is a path, such as `/api/orders`"));
    }
    if route.contains('?') || route.contains('#') {
        return Err(Error::invalid(format!(
            "`{route}` has a query or a fragment; a route is a path, such as `/api/orders`"
        )));
    }
    let trimmed = route.trim_matches('/');
    Ok(format!("/{trimmed}"))
}

/// The stored switches.
pub async fn app_switches(catalog: &Catalog) -> Result<AppSwitches> {
    Ok(AppSwitches::from_stored(
        crate::stored_config(catalog, APP_SWITCHES).await?.as_ref(),
    ))
}

/// Turn `kind` of application `app` (its id) on — with `reason`, by `by`, a
/// label shown with it (`cli`, an administrator's email) — or off, store the result and emit `app_switch_changed`. Returns whether
/// anything changed; a switch already as asked is left alone, with no event.
///
/// Read, changed and written back: two operators switching at the same moment
/// can lose one of the two, which the second sees in `--json`.
pub async fn set_app_switch(
    catalog: &Catalog,
    app: &str,
    kind: &SwitchKind,
    on: bool,
    reason: Option<&str>,
    by: Option<&str>,
) -> Result<bool> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    if let Some(reason) = reason
        && reason.chars().count() > MAX_REASON_CHARS
    {
        return Err(Error::invalid(format!(
            "a reason is at most {MAX_REASON_CHARS} characters"
        )));
    }
    let mut switches = app_switches(catalog).await?;
    let switch = on.then(|| Switch {
        reason: reason.map(str::to_owned),
        at: Utc::now(),
        by: by.map(str::to_owned),
    });
    if !switches.set(app, kind, switch) {
        return Ok(false);
    }
    let value = if switches.0.is_empty() {
        Json::Null
    } else {
        serde_json::to_value(&switches).map_err(|e| Error::serde(e.to_string()))?
    };
    crate::set_config(catalog, APP_SWITCHES, value).await?;
    sc_events::emit_by(
        "app_switch_changed",
        sc_events::fields! {
            "app" => app,
            "switch" => kind.name(),
            "route" => match kind { SwitchKind::Route(route) => Some(route.as_str()), _ => None },
            "on" => on,
            "reason" => reason,
            // Inside a request, `emit_by`'s pseudonym of the administrator: the
            // stored `by` is a label for people (an email) and stays out of
            // the event. Outside one (`cli`), the label.
            "by" => by.filter(|_| sc_events::request_actor().is_none()),
        },
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(reason: &str) -> Option<Switch> {
        Some(Switch {
            reason: Some(reason.to_owned()),
            at: Utc::now(),
            by: None,
        })
    }

    const APP: &str = "6f1c1d8e-0000-4000-8000-000000000001";

    #[test]
    fn a_route_covers_itself_and_below_never_a_sibling() {
        assert!(route_covers("/api/orders", "/api/orders"));
        assert!(route_covers("/api/orders", "/api/orders/"));
        assert!(route_covers("/api/orders", "/api/orders/12"));
        assert!(!route_covers("/api/order", "/api/orders"));
        assert!(!route_covers("/api/orders", "/api"));
        assert!(route_covers("/", "/anything"));
        assert_eq!(normalise_route("api/orders/").unwrap(), "/api/orders");
        assert!(normalise_route("  ").is_err());
        assert!(normalise_route("/a?b=1").is_err());
    }

    #[test]
    fn switches_refuse_what_they_say_and_are_idempotent() {
        let mut s = AppSwitches::default();
        let id = APP;
        assert!(s.refusal(id, true, "/").is_none());

        assert!(s.set(APP, &SwitchKind::ReadOnly, on("incident 7")));
        assert!(
            !s.set(APP, &SwitchKind::ReadOnly, on("again")),
            "already on"
        );
        assert!(s.refusal(id, false, "/api/x").is_none(), "reads go on");
        let refused = s.refusal(id, true, "/api/x").unwrap();
        assert_eq!(
            refused.reason.as_deref(),
            Some("incident 7"),
            "the first reason stays"
        );

        assert!(s.set(
            APP,
            &SwitchKind::Route("/api/export".into()),
            on("scraping")
        ));
        assert!(s.refusal(id, false, "/api/export/all").is_some());
        assert!(s.refusal(id, false, "/api/exports").is_none());

        assert!(s.set(APP, &SwitchKind::Disabled, on("down")));
        assert!(s.refusal(id, false, "/").is_some());
        assert!(s.refusal("other", true, "/").is_none(), "one app only");

        assert!(s.set(APP, &SwitchKind::Disabled, None));
        assert!(!s.set(APP, &SwitchKind::Disabled, None), "already off");
        assert!(s.set(APP, &SwitchKind::ReadOnly, None));
        assert!(s.set(APP, &SwitchKind::Route("/api/export".into()), None));
        assert!(s.0.is_empty(), "an application with nothing on is not kept");
    }

    #[test]
    fn stored_switches_read_back_and_a_bad_value_is_none() {
        let mut s = AppSwitches::default();
        s.set(APP, &SwitchKind::Disabled, on("why"));
        let stored = serde_json::to_value(&s).unwrap();
        assert_eq!(AppSwitches::from_stored(Some(&stored)), s);
        let bad = serde_json::json!([1, 2]);
        assert_eq!(AppSwitches::from_stored(Some(&bad)), AppSwitches::default());
        assert_eq!(AppSwitches::from_stored(None), AppSwitches::default());
    }
}
