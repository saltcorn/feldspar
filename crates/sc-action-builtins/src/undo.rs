//! `undo` — step back through the caller's own session (§14.12 "The Undo
//! action", TODO-history H4).

use sc_auth::User;
use sc_catalog::history;
use sc_error::{Error, Result};
use sc_types::{BasicType, FormField};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use sc_action::{Action, ActionContext, ConfigCheck};
use sc_api::undo::{Reverser, UndoOutcome, named};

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
/// - **[`CFG_CALLER_TABLE`]**: the same, for the table the run's payload names,
///   or the several it lists: their entries of the one changeset, together.
///   A setting, because a payload may have a `table` that means something else
///   (a row's column), and a configured `table` is not to be widened.
///
///   Beside it the payload may say `touching`, the table (or tables) the change
///   must have written to: "the last change to an order, with the lines and
///   the stock it wrote", where `table` lists all three.
/// - **[`CFG_CALLER_CHANGESET`]**: the payload may name the `changeset` to
///   undo, when it is not the last: one of this session's, as the history of a
///   row it wrote gives the id.
///
/// Changesets of other sessions, the same user's other devices included, are
/// never picked. A refusal is an error with a sentence, because the button
/// that ran it has someone waiting for the answer.
pub struct Undo;

/// The setting that makes the undo's writes the server's.
const CFG_AS_ADMIN: &str = "as_admin";

/// The setting that lets a run name the table or tables, as `table` in its payload.
const CFG_CALLER_TABLE: &str = "caller_table";

/// The setting that lets a run name the change, as `changeset` in its payload.
const CFG_CALLER_CHANGESET: &str = "caller_changeset";

/// The payload's table or tables the change must have written to.
const TOUCHING: &str = "touching";

/// The payload's change to undo.
const CHANGESET: &str = "changeset";

/// Whether the switch `name` is on.
fn switched_on(config: &sc_types::Attrs, name: &str) -> bool {
    config.get(name).and_then(Json::as_bool).unwrap_or(false)
}

/// The tables this run undoes in (`None` for all): the configured one, or, where the trigger
/// lets the caller choose, the payload's.
fn tables_of(config: &sc_types::Attrs, payload: &Json) -> Result<Option<Vec<String>>> {
    let configured = configured_table(config);
    let asked = payload
        .get(CFG_TABLE)
        .filter(|asked| !asked.is_null() && switched_on(config, CFG_CALLER_TABLE));
    let Some(asked) = asked else {
        return Ok(configured.map(|only| vec![only.to_owned()]));
    };
    let tables = names_of(CFG_TABLE, "undo in", asked)?;
    if let Some(only) = configured
        && let Some(name) = tables.iter().find(|name| *name != only)
    {
        return Err(Error::invalid(format!(
            "this undoes changes to `{only}` only, not to `{name}`"
        )));
    }
    Ok(Some(tables))
}

/// The tables the undone change must have written to, where the trigger lets the
/// caller choose: some of those it undoes in.
fn touching_of(
    config: &sc_types::Attrs,
    payload: &Json,
    tables: Option<&[String]>,
) -> Result<Option<Vec<String>>> {
    let asked = payload
        .get(TOUCHING)
        .filter(|asked| !asked.is_null() && switched_on(config, CFG_CALLER_TABLE));
    let Some(asked) = asked else {
        return Ok(None);
    };
    let touching = names_of(TOUCHING, "look for a change in", asked)?;
    if let Some(tables) = tables
        && let Some(name) = touching.iter().find(|name| !tables.contains(name))
    {
        return Err(Error::invalid(format!(
            "this undoes changes to {}, and `{name}` in `{TOUCHING}` is not among them",
            named(tables)
        )));
    }
    Ok(Some(touching))
}

/// The change the run names, where the trigger lets it.
fn changeset_of(config: &sc_types::Attrs, payload: &Json) -> Result<Option<Uuid>> {
    let asked = payload
        .get(CHANGESET)
        .filter(|asked| !asked.is_null() && switched_on(config, CFG_CALLER_CHANGESET));
    let Some(asked) = asked else {
        return Ok(None);
    };
    match asked.as_str().map(|id| id.trim().parse()) {
        Some(Ok(id)) => Ok(Some(id)),
        _ => Err(Error::invalid(format!(
            "`{CHANGESET}` should be the id of the change to undo, got {asked}"
        ))),
    }
}

/// The table names `asked` gives as the payload's `key`: one, or an array.
fn names_of(key: &str, purpose: &str, asked: &Json) -> Result<Vec<String>> {
    let odd = || {
        Error::invalid(format!(
            "`{key}` should be the name of the table to {purpose}, or an array of names, \
             got {asked}"
        ))
    };
    let names = match asked {
        Json::Array(names) => names.as_slice(),
        one => std::slice::from_ref(one),
    };
    let mut tables: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let name = name.as_str().map(str::trim).filter(|n| !n.is_empty());
        let name = name.ok_or_else(odd)?;
        if !tables.iter().any(|t| t == name) {
            tables.push(name.to_owned());
        }
    }
    // Not "every table": a list that came out empty asked for none.
    if tables.is_empty() {
        return Err(odd());
    }
    Ok(tables)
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
                .label("The caller may name the table (or an array of them), as `table` in the payload")
                .default_value(false),
            FormField::new(CFG_CALLER_CHANGESET, BasicType::Bool)
                .label("The caller may name the change to undo, as `changeset` in the payload")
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
        let tables = tables_of(ctx.config, &event.payload)?;
        let tables = tables.as_deref();
        let touching = touching_of(ctx.config, &event.payload, tables)?;
        let changeset = changeset_of(ctx.config, &event.payload)?;
        // Where the change must have an entry still to undo.
        let within = touching.as_deref().or(tables);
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
            history::session_undo_target(ctx.catalog, &session, within, running, changeset).await?
        else {
            return Err(Error::invalid(match within {
                _ if changeset.is_some() => {
                    "that change is not one of yours in this session with anything here left to \
                     undo"
                        .to_owned()
                }
                Some(t) => format!("there is nothing in {} to undo", named(t)),
                None => "there is nothing to undo".to_owned(),
            }));
        };
        let mut reverser = Reverser::new(ctx.catalog, Some(&user), ctx.evaluator().ok());
        if switched_on(ctx.config, CFG_AS_ADMIN) {
            reverser = reverser.writing_as_server();
        }
        match reverser.undo_changeset(target, tables, false).await? {
            UndoOutcome::Undone {
                changeset, entries, ..
            } => Ok(json!({ "undid": target, "changeset": changeset, "entries": entries })),
            refused => Err(Error::invalid(refused.refusal().unwrap_or_default())),
        }
    }
}
