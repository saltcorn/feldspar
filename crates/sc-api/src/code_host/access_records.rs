//! `access_records` — who read which row, read from a code body (§14.13,
//! TODO-security-monitoring SM10.5).
//!
//! As `history` is: an `op` of the `db` host, the same seam in both languages,
//! with `db.<table>.seenBy(key)` and `db.<table>.seenByUser(user, { since })`
//! as prelude over it.
//!
//! ```json
//! { "op": "access_records", "what": "seen_by", "table": "todo", "key": 7 }
//! { "op": "access_records", "what": "seen_by_user", "table": "todo",
//!   "user": "…uuid…", "since": "2026-10-01", "until": null, "limit": 100 }
//! ```
//!
//! Every request goes through [`AccessReader`] at the plan's authority (the
//! admin's by default, the caller's or a named user's when it says so), so the
//! switch, `min_role`, the row check and the `access_records_read` event are
//! the admin API's.

use sc_types::Role;
use serde_json::Value as Json;

use sc_error::{Error, Result};

use super::plan::Authority;
use super::{Actor, TableHost};
use crate::access_records::{AccessReader, Surface, Window};

/// One `access_records` request.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessPlan {
    /// Always `access_records`; read before the plan is.
    #[allow(dead_code)]
    op: String,
    /// `seen_by` or `seen_by_user`.
    what: String,
    /// The table.
    table: String,
    /// `seen_by`: the row's key.
    #[serde(default)]
    key: Option<Json>,
    /// `seen_by_user`: the account's id.
    #[serde(default)]
    user: Option<String>,
    /// Only hours that end after this: a time or a date.
    #[serde(default)]
    since: Option<String>,
    /// Only hours that start before this.
    #[serde(default)]
    until: Option<String>,
    /// At most this many records.
    #[serde(default)]
    limit: Option<u64>,
    /// Whose authority it runs under.
    #[serde(default)]
    authority: Authority,
}

/// Answer one `access_records` request of `host`'s run.
pub(super) async fn answer(host: &TableHost<'_>, request: Json) -> Result<Json> {
    let plan: AccessPlan = serde_json::from_value(request).map_err(|e| {
        Error::invalid(format!(
            "this access records request is not one the server understands: {e}"
        ))
    })?;
    let actor = host.actor_on(&plan.authority, &plan.table).await?;
    let actor = host.as_cause_on(actor, &plan.table)?;
    let evaluator = host.evaluator.as_ref();
    let admin_user;
    let reader = match &actor {
        Actor::Admin(admin) => {
            admin_user = sc_auth::User::from_json(Role::ADMIN, admin.user())?;
            AccessReader::admin(host.catalog, admin, admin_user.as_ref(), evaluator)?
        }
        Actor::Caller { principal, user } => {
            AccessReader::of(host.catalog, principal, user.as_ref(), evaluator)?
        }
    };
    // In the run's transaction, so a row it wrote is one it may read.
    let reader = reader.in_transaction(host.executor.shared());
    let window = Window::parse(plan.since.as_deref(), plan.until.as_deref(), plan.limit)?;
    let table = plan.table.as_str();
    match plan.what.as_str() {
        "seen_by" => {
            let key = match &plan.key {
                Some(Json::String(text)) if !text.is_empty() => text.clone(),
                Some(Json::Number(n)) => n.to_string(),
                _ => {
                    return Err(Error::invalid(format!(
                        "`seenBy` of `{table}` needs the row's key"
                    )));
                }
            };
            reader.seen_by(table, &key, &window, Surface::Code).await
        }
        "seen_by_user" => {
            let user = plan
                .user
                .as_deref()
                .and_then(|u| u.parse().ok())
                .ok_or_else(|| {
                    Error::invalid(format!(
                        "`seenByUser` of `{table}` needs the account's id (a UUID)"
                    ))
                })?;
            reader
                .seen_by_user(user, Some(table), &window, Surface::Code)
                .await
        }
        other => Err(Error::invalid(format!(
            "access records have no `{other}`; they have seen_by, seen_by_user"
        ))),
    }
}
