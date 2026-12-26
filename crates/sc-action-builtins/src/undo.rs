//! `undo` — step back through the caller's own session (§14.12 "The Undo
//! action", TODO-history H4).

use sc_auth::User;
use sc_catalog::history;
use sc_error::{Error, Result};
use sc_types::{BasicType, FormField};
use serde_json::{Value as Json, json};

use sc_action::{Action, ActionContext, ConfigCheck};
use sc_api::undo::{Reverser, UndoOutcome};

use crate::rows_scope::CFG_TABLE;

/// Undo the most recent change the caller made in this session, as an
/// editor's undo does: running it again steps back one action further.
///
/// The undo is [`Reverser::undo_changeset`]'s, as the caller, so the write
/// rules apply and nothing is granted. Without `force`: a conflict refuses it.
/// With [`CFG_AS_ADMIN`] the administrator who saved the trigger grants the
/// write itself: for tables only the server's code writes, whose users could
/// not take back what an endpoint did for them. Whose change it is, and which
/// session's, is checked all the same.
///
/// - **No `table`**: the session's most recent changeset that still has
///   entries not undone, skipping undos and the request running the action.
/// - **`table`**: only that table's entries, of the session's most recent
///   changeset that has some not yet undone. A later unconfigured undo of the
///   same changeset takes back the rest.
/// - **[`CFG_CALLER_TABLE`]**: the same, for the table the run's payload names.
///   A setting, because a payload may have a `table` that means something else
///   (a row's column), and a configured `table` is not to be widened.
///
/// Changesets of other sessions, the same user's other devices included, are
/// never picked. A refusal is an error with a sentence, because the button
/// that ran it has someone waiting for the answer.
pub struct Undo;

/// The setting that makes the undo's writes the server's.
const CFG_AS_ADMIN: &str = "as_admin";

/// The setting that lets a run name the table, as `table` in its payload.
const CFG_CALLER_TABLE: &str = "caller_table";

/// Whether the switch `name` is on.
fn switched_on(config: &sc_types::Attrs, name: &str) -> bool {
    config.get(name).and_then(Json::as_bool).unwrap_or(false)
}

/// The table this run undoes in: the configured one, or, where the trigger
/// lets the caller choose, the payload's.
fn table_of<'a>(config: &'a sc_types::Attrs, payload: &'a Json) -> Result<Option<&'a str>> {
    let configured = configured_table(config);
    if !switched_on(config, CFG_CALLER_TABLE) {
        return Ok(configured);
    }
    let asked = match payload.get(CFG_TABLE) {
        None | Some(Json::Null) => return Ok(configured),
        Some(Json::String(name)) if !name.trim().is_empty() => name.trim(),
        Some(other) => {
            return Err(Error::invalid(format!(
                "`{CFG_TABLE}` should be the name of the table to undo in, got {other}"
            )));
        }
    };
    match configured {
        Some(only) if only != asked => Err(Error::invalid(format!(
            "this undoes changes to `{only}` only, not to `{asked}`"
        ))),
        _ => Ok(Some(asked)),
    }
}

/// The configured table, when one is.
fn configured_table(config: &sc_types::Attrs) -> Option<&str> {
    config
        .get(CFG_TABLE)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

#[async_trait::async_trait]
impl Action for Undo {
    fn name(&self) -> &str {
        "undo"
    }

    fn description(&self) -> &str {
        "Undo the caller's most recent change in this session"
    }

    fn config_spec(&self) -> Vec<FormField> {
        vec![
            FormField::new(CFG_TABLE, BasicType::Text).label("Only in table"),
            FormField::new(CFG_CALLER_TABLE, BasicType::Bool)
                .label("The caller may name the table, as `table` in the payload")
                .default_value(false),
            FormField::new(CFG_AS_ADMIN, BasicType::Bool)
                .label(
                    "Write as the server, past the tables' write rules (still only the caller's \
                     own changes)",
                )
                .default_value(false),
        ]
    }

    async fn validate_config(&self, check: &ConfigCheck<'_>) -> Result<()> {
        let Some(name) = configured_table(check.config) else {
            return Ok(());
        };
        if !check.catalog.require(name)?.history_enabled() {
            return Err(Error::invalid(format!(
                "table `{name}` does not keep row history, so there is nothing in it to \
                 undo; switch its history on first"
            )));
        }
        Ok(())
    }

    async fn run(&self, ctx: &mut ActionContext<'_>) -> Result<Json> {
        let event = ctx.event;
        let table = table_of(ctx.config, &event.payload)?;
        let caller = ctx.caller();
        let user = User::from_json(caller.role(), caller.user())?;
        let session = event.changeset.as_ref().and_then(|c| c.session.clone());
        let (Some(user), Some(session)) = (user, session) else {
            return Err(Error::invalid(
                "there is nothing to undo without signing in: changes are undone per session",
            ));
        };
        let running = event.changeset.as_ref().map(|c| c.id);
        let Some(target) =
            history::session_undo_target(ctx.catalog, &session, table, running).await?
        else {
            return Err(Error::invalid(match table {
                Some(t) => format!("there is nothing in `{t}` to undo"),
                None => "there is nothing to undo".to_owned(),
            }));
        };
        let mut reverser = Reverser::new(ctx.catalog, Some(&user), ctx.evaluator().ok());
        if switched_on(ctx.config, CFG_AS_ADMIN) {
            reverser = reverser.writing_as_server();
        }
        match reverser.undo_changeset(target, table, false).await? {
            UndoOutcome::Undone {
                changeset, entries, ..
            } => Ok(json!({ "undid": target, "changeset": changeset, "entries": entries })),
            refused => Err(Error::invalid(refused.refusal().unwrap_or_default())),
        }
    }
}
