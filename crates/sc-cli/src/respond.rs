//! Responding to an incident from the command line (TODO-bus B1.2, B1.4;
//! TODO-security-monitoring SM7.4, SM7.5): end an account's sessions, switch
//! an application, its writes or a route off.
//!
//! Each writes the database and announces the change on the message bus, so
//! every server against the database acts on it: at once with a bus, within
//! its backstop without one (`feldspar user end-sessions` within the session
//! cache's freshness, a switch within a minute). The commands' parsing is
//! here too, so the tests drive what the binary runs.

use std::sync::Arc;

use sc_catalog::Catalog;
use sc_config::{AppSwitch, SwitchKind};
use sc_error::{Error, Result};
use sc_events::{account, emit_by, fields};
use uuid::Uuid;

/// What [`end_sessions`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Ended {
    /// Sessions deleted.
    pub sessions: usize,
    /// API tokens revoked; `0` unless they were asked for.
    pub tokens: usize,
}

/// End every session of `user` on every node, and with `revoke_tokens` every
/// live API token of theirs too. Raises `sessions_revoked`.
pub async fn end_sessions(
    catalog: &Arc<Catalog>,
    user: Uuid,
    revoke_tokens: bool,
) -> Result<Ended> {
    let store = sc_auth::SessionStore::database(catalog.clone());
    let sessions = store.end_user_sessions(user).await?;
    let tokens = match revoke_tokens {
        true => sc_auth::revoke_user_api_tokens(catalog, user).await?,
        false => 0,
    };
    emit_by(
        "sessions_revoked",
        fields! {
            "account" => account(&user.to_string()),
            "sessions" => sessions,
            "tokens" => tokens,
            "surface" => "cli",
        },
    );
    Ok(Ended { sessions, tokens })
}

/// A parsed `feldspar app disable|enable|read-only …` or
/// `feldspar route disable|enable …`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchCommand {
    /// The application's subdomain, as the other `app` commands take it.
    pub app: String,
    pub kind: SwitchKind,
    /// `true` to switch it off (the switch on).
    pub on: bool,
    pub reason: Option<String>,
    pub json: bool,
}

/// Parse `feldspar app SUB …` for `disable`, `enable` and `read-only`
/// (`args` starts after `app`).
///
/// - `disable APP [--reason TEXT] [--json]`
/// - `enable APP [--json]`
/// - `read-only APP --on|--off [--reason TEXT] [--json]`
pub fn parse_app_switch(sub: &str, args: &[String]) -> Result<SwitchCommand> {
    let (flags, positional) = split_flags(args)?;
    let [app] = positional.as_slice() else {
        return Err(Error::invalid(format!(
            "usage: feldspar app {sub} APP{} [--reason TEXT] [--json]",
            if sub == "read-only" {
                " --on|--off"
            } else {
                ""
            }
        )));
    };
    let (kind, on) = match sub {
        "disable" => (SwitchKind::Disabled, true),
        "enable" => (SwitchKind::Disabled, false),
        "read-only" => match (flags.on, flags.off) {
            (true, false) => (SwitchKind::ReadOnly, true),
            (false, true) => (SwitchKind::ReadOnly, false),
            _ => {
                return Err(Error::invalid(
                    "feldspar app read-only needs exactly one of --on and --off",
                ));
            }
        },
        other => return Err(Error::invalid(format!("not a switch: `{other}`"))),
    };
    if sub != "read-only" && (flags.on || flags.off) {
        return Err(Error::invalid(format!(
            "--on and --off are for `app read-only`, not `app {sub}`"
        )));
    }
    Ok(SwitchCommand {
        app: app.clone(),
        kind,
        on,
        reason: flags.reason,
        json: flags.json,
    })
}

/// Parse `feldspar route disable|enable APP ROUTE [--reason TEXT] [--json]`
/// (`args` starts after `route`).
pub fn parse_route_switch(args: &[String]) -> Result<SwitchCommand> {
    let usage = || {
        Error::invalid("usage: feldspar route disable|enable APP ROUTE [--reason TEXT] [--json]")
    };
    let (sub, rest) = args.split_first().ok_or_else(usage)?;
    let on = match sub.as_str() {
        "disable" => true,
        "enable" => false,
        _ => return Err(usage()),
    };
    let (flags, positional) = split_flags(rest)?;
    let [app, route] = positional.as_slice() else {
        return Err(usage());
    };
    if flags.on || flags.off {
        return Err(usage());
    }
    Ok(SwitchCommand {
        app: app.clone(),
        kind: SwitchKind::Route(sc_config::normalise_route(route)?),
        on,
        reason: flags.reason,
        json: flags.json,
    })
}

#[derive(Default)]
struct Flags {
    reason: Option<String>,
    json: bool,
    on: bool,
    off: bool,
}

fn split_flags(args: &[String]) -> Result<(Flags, Vec<String>)> {
    let mut flags = Flags::default();
    let mut positional = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => flags.json = true,
            "--on" => flags.on = true,
            "--off" => flags.off = true,
            "--reason" => {
                let reason = it
                    .next()
                    .ok_or_else(|| Error::invalid("--reason needs a value"))?;
                flags.reason = Some(reason.clone());
            }
            other if other.starts_with("--reason=") => {
                flags.reason = Some(other["--reason=".len()..].to_owned());
            }
            other if other.starts_with("--") => {
                return Err(Error::invalid(format!("unknown option `{other}`")));
            }
            _ => positional.push(arg.clone()),
        }
    }
    Ok((flags, positional))
}

/// Apply a switch to the application with this id, and return whether it
/// changed and the application's switches after it.
pub async fn apply_switch(
    catalog: &Catalog,
    app_id: Uuid,
    command: &SwitchCommand,
) -> Result<(bool, AppSwitch)> {
    let id = app_id.to_string();
    let changed = sc_config::set_app_switch(
        catalog,
        &id,
        &command.kind,
        command.on,
        command.reason.as_deref(),
        Some("cli"),
    )
    .await?;
    let now = sc_config::app_switches(catalog).await?;
    Ok((changed, now.get(&id).cloned().unwrap_or_default()))
}

/// The line `feldspar app …`/`route …` prints without `--json`.
pub fn describe(app: &str, changed: bool, state: &AppSwitch) -> String {
    let mut parts = Vec::new();
    if let Some(s) = &state.disabled {
        parts.push(format!("disabled{}", reason(s)));
    }
    if let Some(s) = &state.read_only {
        parts.push(format!("read-only{}", reason(s)));
    }
    for (route, s) in &state.routes {
        parts.push(format!("route {route} disabled{}", reason(s)));
    }
    let now = match parts.is_empty() {
        true => "serving normally".to_owned(),
        false => parts.join("; "),
    };
    let what = match changed {
        true => "changed",
        false => "unchanged",
    };
    format!("{app}: {what}; now {now}")
}

fn reason(s: &sc_config::Switch) -> String {
    s.reason
        .as_deref()
        .map(|r| format!(" ({r})"))
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn parses_app_switches() {
        let c = parse_app_switch("disable", &args("shop --reason leak --json")).unwrap();
        assert_eq!(c.kind, SwitchKind::Disabled);
        assert!(c.on && c.json);
        assert_eq!(c.reason.as_deref(), Some("leak"));
        let c = parse_app_switch("enable", &args("shop")).unwrap();
        assert!(!c.on);
        let c = parse_app_switch("read-only", &args("shop --off")).unwrap();
        assert_eq!((c.kind, c.on), (SwitchKind::ReadOnly, false));
        assert!(parse_app_switch("read-only", &args("shop")).is_err());
        assert!(parse_app_switch("read-only", &args("shop --on --off")).is_err());
        assert!(parse_app_switch("disable", &args("shop --on")).is_err());
        assert!(parse_app_switch("disable", &args("")).is_err());
        assert!(parse_app_switch("disable", &args("shop --bogus")).is_err());
    }

    #[test]
    fn parses_route_switches() {
        let c = parse_route_switch(&args("disable shop /api/export --reason=scraping")).unwrap();
        assert!(c.on);
        assert!(matches!(&c.kind, SwitchKind::Route(r) if r.starts_with("/api/export")));
        assert_eq!(c.reason.as_deref(), Some("scraping"));
        assert!(
            !parse_route_switch(&args("enable shop /api/export"))
                .unwrap()
                .on
        );
        assert!(parse_route_switch(&args("toggle shop /x")).is_err());
        assert!(parse_route_switch(&args("disable shop")).is_err());
    }
}
