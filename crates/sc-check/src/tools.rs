//! The checklist tools an agent is offered: `describe_step_types`,
//! `describe_checklists`, `save_checklist`, `append_steps`,
//! `propose_step_change`, `run_checklists` and `describe_run`.
//!
//! **A run outlives the call that started it** where the host can spawn it
//! ([`Background`], the MCP server): `run_checklists` waits a bounded time
//! and, if the runs have not ended, answers with their ids; the runs record
//! each step as it starts, so `describe_run` shows one in progress, and one
//! whose server stopped is read as abandoned with what it finished. A caller
//! whose own timeout is shorter than a browser checklist therefore never
//! loses the run.
//!
//! **One implementation, two callers**, as for the schema tools: the internal
//! `admin_copilot` agent and the administration MCP server both list
//! [`tool_specs`] and dispatch to [`call_tool`], each translating its own caller
//! into a [`ToolCall`] — an agent's run and checkbox, or a token's id and
//! grants. The rules of §4 are not here but in [`crate::edit`], which the
//! admin API goes through too; a refusal names the grant that is missing.

use sc_app::load_application_by_subdomain;
use sc_error::{Error, Result};
use sc_llm::ToolSpec;
use sc_types::ArgsExt;
use sc_types::Role;
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::edit::{self, Change, ChecklistInput, Editor};
use crate::model::{ChecklistRun, Outcome, ProposalChange, RunStatus, StepDraft};
use crate::registry::StepRegistry;
use crate::runner::{self, CheckEnv, PlannedRun};
use crate::store::{self, ChecklistScope};

/// List the step types.
pub const TOOL_DESCRIBE_STEP_TYPES: &str = "describe_step_types";
/// List the checklists, or show one.
pub const TOOL_DESCRIBE_CHECKLISTS: &str = "describe_checklists";
/// Create a checklist.
pub const TOOL_SAVE_CHECKLIST: &str = "save_checklist";
/// Add steps at the end of a checklist.
pub const TOOL_APPEND_STEPS: &str = "append_steps";
/// Change an existing step, or ask for the change.
pub const TOOL_PROPOSE_STEP_CHANGE: &str = "propose_step_change";
/// Run checklists.
pub const TOOL_RUN_CHECKLISTS: &str = "run_checklists";
/// Show one run, finished or in progress.
pub const TOOL_DESCRIBE_RUN: &str = "describe_run";

/// Every tool's name.
pub const TOOL_NAMES: [&str; 7] = [
    TOOL_DESCRIBE_STEP_TYPES,
    TOOL_DESCRIBE_CHECKLISTS,
    TOOL_SAVE_CHECKLIST,
    TOOL_APPEND_STEPS,
    TOOL_PROPOSE_STEP_CHANGE,
    TOOL_RUN_CHECKLISTS,
    TOOL_DESCRIBE_RUN,
];

/// How long `run_checklists` waits for its runs before answering with their
/// ids, when the call does not say.
pub const DEFAULT_RUN_WAIT_SECS: u64 = 25;

/// The longest `run_checklists` waits: under the minute an MCP client
/// commonly gives a call.
pub const MAX_RUN_WAIT_SECS: u64 = 50;

/// The runs a [`Background`] carries on with: a future that yields them, while
/// the work goes on whether or not it is awaited.
pub type BackgroundRuns =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<ChecklistRun>>> + Send>>;

/// A host that can run checklists on a task of its own — so that
/// `run_checklists` can answer before they end, and the runs go on.
pub trait Background: Send + Sync {
    /// Start `planned` ([`run_planned`](crate::runner::run_planned)) on its
    /// own task. Dropping the returned future must not stop the runs.
    fn spawn(&self, planned: Vec<PlannedRun>, trigger: String) -> BackgroundRuns;
}

/// Whether `name` is one of these tools.
pub fn is_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

/// What one call runs with, and as whom.
pub struct ToolCall<'a> {
    /// The catalog, the step types and the host's capabilities.
    pub env: CheckEnv<'a>,
    /// The agent's run, under its grant.
    pub editor: Editor,
    /// The role the call is authorized at. Every tool here wants an admin.
    pub role: Role,
    /// Where `run_checklists` starts its runs so it can answer before they
    /// end; `None` runs them inside the call.
    pub background: Option<&'a dyn Background>,
}

const STEP_SCHEMA_NOTE: &str = "A step is {type, params, label, as}: `type` from \
describe_step_types, `params` its parameters, `label` what a person reads in the list, `as` an \
optional name its value is captured under. Every string parameter is a template over earlier \
captures and `run` — `{{ order.id }}`, `Test customer {{ run.id }}` — and one that is a single \
`{{ x }}` keeps the value's type.";

fn step_item_schema() -> Json {
    json!({
        "type": "object",
        "properties": {
            "type": { "type": "string" },
            "params": { "type": "object" },
            "label": { "type": "string" },
            "as": { "type": "string" },
        },
        "required": ["type"],
    })
}

/// The tools' specs, in order.
pub fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            TOOL_DESCRIBE_STEP_TYPES,
            "List the step types a checklist can use: each one's name, what it does, its \
             parameters, what it needs from the host and whether it writes data. Give \
             `application` (a subdomain) for the ones an application's checklist may use.",
            json!({
                "type": "object",
                "properties": {
                    "application": { "type": "string", "description": "A subdomain." },
                },
            }),
        ),
        ToolSpec::new(
            TOOL_DESCRIBE_CHECKLISTS,
            "List the checklists — what \"working\" means for each application — with their \
             last result; or, with `checklist`, show one: its steps (ids, authors, whether a \
             person accepted each), its pending proposals and its last run's step results.",
            json!({
                "type": "object",
                "properties": {
                    "application": {
                        "type": "string",
                        "description": "Only this application's checklists (a subdomain).",
                    },
                    "checklist": { "type": "string", "description": "One checklist, by name." },
                },
            }),
        ),
        ToolSpec::new(
            TOOL_SAVE_CHECKLIST,
            format!(
                "Create a checklist: an ordered list of steps run as one user, each doing \
                 something and asserting something. Write one for what the user asked to work, \
                 so later changes can be checked against it. `run_as` is the email or id of a \
                 check user (leave it out to run as an anonymous visitor). Saving under a name \
                 that is taken replaces that checklist while it is a draft: no person has \
                 accepted a step of it, whoever wrote it. \
                 {STEP_SCHEMA_NOTE}"
            ),
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "application": { "type": "string", "description": "A subdomain; leave out for a data-only checklist." },
                    "run_as": { "type": "string", "description": "A check user's email or id." },
                    "steps": { "type": "array", "items": step_item_schema() },
                },
                "required": ["name"],
            }),
        ),
        ToolSpec::new(
            TOOL_APPEND_STEPS,
            format!(
                "Add steps at the end of a checklist. Always allowed: a step at the end cannot \
                 change what an earlier one does. {STEP_SCHEMA_NOTE}"
            ),
            json!({
                "type": "object",
                "properties": {
                    "checklist": { "type": "string" },
                    "steps": { "type": "array", "items": step_item_schema() },
                },
                "required": ["checklist", "steps"],
            }),
        ),
        ToolSpec::new(
            TOOL_PROPOSE_STEP_CHANGE,
            "Change an existing step: `edit` it (give `step` and `new_step`), `insert_before` \
             it, `remove` it, `reorder` the steps (`order`: every step id), or change the \
             checklist's `run_as`. A draft step — `accepted: false`, whoever wrote it — changes \
             at once, so fix, add and remove steps freely until a new checklist is right; so \
             does the order of drafts that come after every accepted step, and the `run_as` of \
             a checklist with no accepted step. A change to what a person has accepted becomes \
             a proposal they accept or reject, and until then the old step keeps running — so \
             never weaken an accepted check to make it pass: fix the application, or propose \
             the change with an honest `reason` (a button renamed on purpose). An edit or an \
             insertion that applied answers with `step`, the id of the step it wrote: an edited \
             step gets a new id, and the old one no longer works.",
            json!({
                "type": "object",
                "properties": {
                    "checklist": { "type": "string" },
                    "change": {
                        "type": "string",
                        "enum": ["edit", "insert_before", "remove", "reorder", "run_as"],
                    },
                    "step": { "type": "string", "description": "The step's id." },
                    "new_step": step_item_schema(),
                    "order": { "type": "array", "items": { "type": "string" } },
                    "run_as": { "type": ["string", "null"], "description": "A check user's email or id, or null." },
                    "reason": { "type": "string" },
                },
                "required": ["checklist", "change", "reason"],
            }),
        ),
        ToolSpec::new(
            TOOL_RUN_CHECKLISTS,
            format!(
                "Run checklists against the live application and report each one's result and \
                 the steps that failed: one `checklist` by name, every checklist of an \
                 `application` (a subdomain), or every checklist. Run them after a change, and \
                 fix what fails. Waits up to `wait_seconds` (default {DEFAULT_RUN_WAIT_SECS}, at \
                 most {MAX_RUN_WAIT_SECS}); runs not finished by then go on, and the answer has \
                 `status: \"running\"` with each run's id and how far it got — follow it with \
                 describe_run. A browser checklist takes a minute or more."
            ),
            json!({
                "type": "object",
                "properties": {
                    "application": { "type": "string" },
                    "checklist": { "type": "string" },
                    "wait_seconds": {
                        "type": "integer",
                        "description": "How long to wait for the result before answering with the runs' ids.",
                    },
                },
            }),
        ),
        ToolSpec::new(
            TOOL_DESCRIBE_RUN,
            "Show one checklist run by its id (run_checklists and describe_checklists give \
             them): its status — `running` while it goes, with the step it is on, how long that \
             step has taken and what it is waiting for — and every step's result so far, with \
             the messages, failed requests and console errors of those that did not pass. A run \
             whose server stopped reads `incomplete`, saying so, with the steps it finished.",
            json!({
                "type": "object",
                "properties": {
                    "run": { "type": "string", "description": "The run's id." },
                },
                "required": ["run"],
            }),
        ),
    ]
}

/// Run one tool.
pub async fn call_tool(name: &str, args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    sc_api::mcp::require_admin(cx.role, name)?;
    match name {
        TOOL_DESCRIBE_STEP_TYPES => describe_step_types(args, cx).await,
        TOOL_DESCRIBE_CHECKLISTS => describe_checklists(args, cx).await,
        TOOL_SAVE_CHECKLIST => save_checklist(args, cx).await,
        TOOL_APPEND_STEPS => append_steps(args, cx).await,
        TOOL_PROPOSE_STEP_CHANGE => propose_step_change(args, cx).await,
        TOOL_RUN_CHECKLISTS => run(args, cx).await,
        TOOL_DESCRIBE_RUN => describe_run(args, cx).await,
        other => Err(Error::invalid(format!(
            "`{other}` is not a checklist tool; they are {}",
            TOOL_NAMES.join(", ")
        ))),
    }
}

fn args_of(args: &Json, allowed: &[&str]) -> Result<Map<String, Json>> {
    sc_api::mcp::arguments(args, allowed)
}

async fn application_id(cx: &ToolCall<'_>, subdomain: Option<String>) -> Result<Option<Uuid>> {
    let Some(subdomain) = subdomain.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let app = load_application_by_subdomain(cx.env.catalog, subdomain.trim())
        .await?
        .ok_or_else(|| {
            Error::not_found(format!(
                "no application with subdomain `{subdomain}` (describe_applications lists them)"
            ))
        })?;
    Ok(Some(app.id.0))
}

/// The user `named` names, by email or by the id `describe_checklists` shows.
async fn user_id(cx: &ToolCall<'_>, named: Option<&str>) -> Result<Option<Uuid>> {
    let Some(email) = named.map(str::trim).filter(|e| !e.is_empty()) else {
        return Ok(None);
    };
    if let Ok(id) = email.parse::<Uuid>()
        && let Some(user) = sc_auth::load_user(cx.env.catalog, id).await?
    {
        return Ok(Some(user.id()));
    }
    let user = sc_auth::load_user_by_email(cx.env.catalog, email)
        .await?
        .ok_or_else(|| Error::not_found(format!("no user with email or id `{email}`")))?;
    Ok(Some(user.id()))
}

fn drafts(value: Option<&Json>) -> Result<Vec<StepDraft>> {
    match value {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                StepDraft::from_json(item)
                    .map_err(|e| Error::invalid(format!("step {}: {e}", i + 1)))
            })
            .collect(),
        Some(other) => Err(Error::invalid(format!(
            "`steps` should be a list of steps, got {other}"
        ))),
    }
}

async fn describe_step_types(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(args, &["application"])?;
    let application = match application_id(cx, obj.optional_string("application")?).await? {
        None => None,
        Some(id) => sc_app::load_application(cx.env.catalog, sc_app::AppId(id)).await?,
    };
    let types: Vec<Json> = if application.is_some() {
        cx.env
            .registry
            .offered(application.as_ref())
            .into_iter()
            .map(|t| StepRegistry::describe(t.as_ref()))
            .collect()
    } else {
        cx.env
            .registry
            .all()
            .map(|t| {
                let mut described = StepRegistry::describe(t.as_ref());
                described["needs_application"] = json!(t.needs().application());
                described
            })
            .collect()
    };
    Ok(json!({ "step_types": types }))
}

async fn describe_checklists(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(args, &["application", "checklist"])?;
    let catalog = cx.env.catalog;
    if let Some(name) = obj.optional_string("checklist")? {
        let checklist = store::find_checklist(catalog, &name).await?;
        let steps = store::current_steps(catalog, checklist.id).await?;
        let proposals = store::proposals_of(catalog, checklist.id).await?;
        let last = store::last_run(catalog, checklist.id).await?;
        let mut out = checklist.to_json();
        out["steps"] = json!(steps.iter().map(|s| s.to_json()).collect::<Vec<_>>());
        out["proposals"] = json!(proposals.iter().map(|p| p.to_json()).collect::<Vec<_>>());
        out["last_run"] = last.as_ref().map_or(Json::Null, |run| {
            let mut shown = run.to_json();
            shown["finished_at"] = run.finished_at();
            shown["progress"] = run.progress.clone().unwrap_or(Json::Null);
            shown
        });
        return Ok(out);
    }
    let scope = match application_id(cx, obj.optional_string("application")?).await? {
        Some(app) => ChecklistScope::Application(app),
        None => ChecklistScope::All,
    };
    let mut listed = Vec::new();
    for checklist in store::list_checklists(catalog, scope).await? {
        let steps = store::current_steps(catalog, checklist.id).await?.len();
        let last = store::last_run(catalog, checklist.id).await?;
        let mut item = checklist.to_json();
        item["steps"] = json!(steps);
        item["last_status"] = last
            .as_ref()
            .map_or(Json::Null, |r| json!(r.status.as_str()));
        item["last_run"] = last.as_ref().map_or(Json::Null, |r| {
            json!({
                "run": r.id.to_string(),
                "status": r.status.as_str(),
                "started_at": r.started_at.to_rfc3339(),
                "finished_at": r.finished_at(),
                "progress": r.progress,
            })
        });
        listed.push(item);
    }
    Ok(json!({ "checklists": listed }))
}

async fn save_checklist(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(
        args,
        &["name", "description", "application", "run_as", "steps"],
    )?;
    let mut input = ChecklistInput::new(obj.required_string("name")?);
    input.description = obj.optional_string("description")?.unwrap_or_default();
    input.application = application_id(cx, obj.optional_string("application")?).await?;
    input.run_as = user_id(cx, obj.optional_string("run_as")?.as_deref()).await?;
    let steps = drafts(obj.get("steps"))?;
    let existing = store::load_checklist_by_name(cx.env.catalog, input.name.trim()).await?;
    let replaced = existing.is_some() && !cx.editor.is_human();
    let checklist = match existing {
        Some(existing) if replaced => {
            edit::replace_draft_checklist(
                cx.env.catalog,
                cx.env.registry,
                &cx.editor,
                &existing,
                input,
                steps,
            )
            .await?
        }
        _ => {
            edit::create_checklist(cx.env.catalog, cx.env.registry, &cx.editor, input, steps)
                .await?
        }
    };
    let steps = store::current_steps(cx.env.catalog, checklist.id).await?;
    let mut out = checklist.to_json();
    out["steps"] = json!(steps.iter().map(|s| s.to_json()).collect::<Vec<_>>());
    if replaced {
        out["replaced"] = json!(true);
    }
    Ok(out)
}

async fn append_steps(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(args, &["checklist", "steps"])?;
    let checklist =
        store::find_checklist(cx.env.catalog, &obj.required_string("checklist")?).await?;
    let steps = drafts(obj.get("steps"))?;
    if steps.is_empty() {
        return Err(Error::invalid("`steps` is empty: give at least one step"));
    }
    let written = edit::append_steps(
        cx.env.catalog,
        cx.env.registry,
        &cx.editor,
        checklist.id,
        steps,
    )
    .await?;
    Ok(json!({
        "checklist": checklist.name,
        "appended": written.iter().map(|s| s.to_json()).collect::<Vec<_>>(),
    }))
}

/// The `change` argument of `propose_step_change`, trimmed. What it applies to
/// (`step`, `new_step`, `order`, `run_as`) is read from the other arguments.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum StepChange {
    Remove,
    Edit,
    InsertBefore,
    Reorder,
    RunAs,
    #[serde(other)]
    Unknown,
}

impl StepChange {
    fn named(kind: &str) -> StepChange {
        use serde::de::IntoDeserializer;
        let kind: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            kind.into_deserializer();
        StepChange::deserialize(kind).unwrap_or(StepChange::Unknown)
    }
}

async fn propose_step_change(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(
        args,
        &[
            "checklist",
            "change",
            "step",
            "new_step",
            "order",
            "run_as",
            "reason",
        ],
    )?;
    let catalog = cx.env.catalog;
    let checklist = store::find_checklist(catalog, &obj.required_string("checklist")?).await?;
    let reason = obj.optional_string("reason")?.unwrap_or_default();
    let step = || -> Result<Uuid> {
        let id = obj.required_string("step")?;
        id.parse()
            .map_err(|_| Error::invalid(format!("`step` should be a step id, got `{id}`")))
    };
    let new_step = || -> Result<StepDraft> {
        StepDraft::from_json(obj.get("new_step").unwrap_or(&Json::Null))
            .map_err(|e| Error::invalid(format!("`new_step`: {e}")))
    };
    let kind = obj.required_string("change")?;
    let change = match StepChange::named(&kind) {
        StepChange::Remove => ProposalChange::Remove { step: step()? },
        StepChange::Edit => ProposalChange::Edit {
            step: step()?,
            draft: new_step()?,
        },
        StepChange::InsertBefore => ProposalChange::InsertBefore {
            before: step()?,
            draft: new_step()?,
        },
        StepChange::Reorder => ProposalChange::Reorder {
            order: crate::model::parse_ids(obj.get("order").unwrap_or(&Json::Null), "order")?,
        },
        StepChange::RunAs => ProposalChange::RunAs {
            user: user_id(cx, obj.get("run_as").and_then(Json::as_str)).await?,
        },
        StepChange::Unknown => {
            return Err(Error::invalid(format!(
                "`change` should be edit, insert_before, remove, reorder or run_as, not `{kind}`"
            )));
        }
    };
    let removed = match &change {
        ProposalChange::Remove { step } => Some(*step),
        _ => None,
    };
    match edit::request_change(
        catalog,
        cx.env.registry,
        &cx.editor,
        checklist.id,
        change,
        &reason,
    )
    .await?
    {
        Change::Applied(written) => {
            let mut out = json!({
                "applied": true,
                "checklist": checklist.name,
            });
            if let Some(step) = removed {
                out["removed"] = json!(step.to_string());
            }
            // An edited step has a new id, which the next change to it needs.
            if let Some(step) = written {
                out["step"] = json!(step.to_string());
            }
            Ok(out)
        }
        Change::Proposed(proposal) => Ok(json!({
            "applied": false,
            "proposal": proposal.to_json(),
            "note": "Stored as a proposal for a person to accept or reject; until then the \
                     current step keeps running.",
        })),
    }
}

async fn run(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(args, &["application", "checklist", "wait_seconds"])?;
    let trigger = cx.editor.author().to_text();
    let planned = match obj.optional_string("checklist")? {
        Some(name) => vec![PlannedRun::new(
            store::find_checklist(cx.env.catalog, &name).await?,
        )],
        None => {
            let scope = match application_id(cx, obj.optional_string("application")?).await? {
                Some(app) => ChecklistScope::Application(app),
                None => ChecklistScope::All,
            };
            runner::plan(&cx.env, scope).await?
        }
    };
    let wait = match obj.get("wait_seconds") {
        None | Some(Json::Null) => DEFAULT_RUN_WAIT_SECS,
        Some(value) => value.as_u64().ok_or_else(|| {
            Error::invalid(format!(
                "`wait_seconds` should be a whole number of seconds, got {value}"
            ))
        })?,
    }
    .min(MAX_RUN_WAIT_SECS);
    let Some(background) = cx.background else {
        let runs = runner::run_planned(&cx.env, &planned, &trigger).await?;
        return Ok(json!({ "runs": runs.iter().map(summary).collect::<Vec<_>>() }));
    };
    // Recorded before the call can answer, so every id it hands out can be
    // looked up at once.
    runner::queue(&cx.env, &planned, &trigger).await?;
    let ids: Vec<Uuid> = planned.iter().map(|p| p.id).collect();
    let runs = background.spawn(planned, trigger);
    match tokio::time::timeout(std::time::Duration::from_secs(wait), runs).await {
        Ok(runs) => Ok(json!({ "runs": runs?.iter().map(summary).collect::<Vec<_>>() })),
        Err(_) => {
            let mut listed = Vec::new();
            for id in ids {
                listed.push(match store::load_run(cx.env.catalog, id).await? {
                    Some(run) => summary(&run),
                    None => json!({ "run": id.to_string(), "status": "running" }),
                });
            }
            Ok(json!({
                "status": "running",
                "runs": listed,
                "note": format!(
                    "Not finished after {wait} seconds; the runs go on. Call describe_run with a \
                     run's id to follow it: each step's result is recorded as the run goes."
                ),
            }))
        }
    }
}

async fn describe_run(args: &Json, cx: &ToolCall<'_>) -> Result<Json> {
    let obj = args_of(args, &["run"])?;
    let raw = obj.required_string("run")?;
    let id: Uuid = raw
        .trim()
        .parse()
        .map_err(|_| Error::invalid(format!("`run` should be a run's id, got `{raw}`")))?;
    let run = store::load_run(cx.env.catalog, id)
        .await?
        .ok_or_else(|| Error::not_found(format!("no checklist run with id {id}")))?;
    let mut out = summary(&run);
    out["trigger"] = json!(run.trigger);
    out["target"] = json!(run.target);
    out["started_at"] = json!(run.started_at.to_rfc3339());
    out["finished_at"] = run.finished_at();
    out["outbox"] = json!(run.outbox.len());
    if let Some(steps) = out["steps"].as_array_mut() {
        for (shown, result) in steps.iter_mut().zip(&run.steps) {
            shown["duration_ms"] = json!(result.duration_ms);
            if result.outcome != Outcome::Pass {
                shown["failed_requests"] = json!(result.failed_requests);
                shown["console_errors"] = json!(result.console_errors);
                shown["screenshot"] = json!(result.screenshot);
            }
        }
    }
    Ok(out)
}

/// A run as a model reads it: its id, the status, and what did not pass —
/// and, while it runs, where it is.
pub fn summary(run: &ChecklistRun) -> Json {
    let mut out = json!({
        "run": run.id.to_string(),
        "checklist": run.checklist_name,
        "status": run.status.as_str(),
        "message": run.message,
        "steps": run.steps.iter().map(|s| json!({
            "step": s.step.to_string(),
            "label": s.label,
            "type": s.type_,
            "outcome": s.outcome.as_str(),
            "message": if s.outcome == Outcome::Pass { Json::Null } else { json!(s.message) },
        })).collect::<Vec<_>>(),
        "cleanup_errors": run.cleanup_errors,
    });
    if run.status == RunStatus::Running {
        out["progress"] = run.progress.clone().unwrap_or(Json::Null);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The five changes by their names; anything else is refused by the
    /// caller with the list.
    #[test]
    fn a_step_change_is_read_by_its_name() {
        assert!(matches!(StepChange::named("remove"), StepChange::Remove));
        assert!(matches!(StepChange::named("edit"), StepChange::Edit));
        assert!(matches!(
            StepChange::named("insert_before"),
            StepChange::InsertBefore
        ));
        assert!(matches!(StepChange::named("reorder"), StepChange::Reorder));
        assert!(matches!(StepChange::named("run_as"), StepChange::RunAs));
        for other in ["Edit", "insertBefore", "delete", ""] {
            assert!(
                matches!(StepChange::named(other), StepChange::Unknown),
                "{other}"
            );
        }
    }
}
