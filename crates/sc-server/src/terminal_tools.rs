//! The MCP tools only an open IDE terminal is offered, beside `view_app`
//! ([`crate::terminal_view`]): `preview_application`, `call_api` and `list_assets` (design §12.1).
//!
//! The built-in coding agent has the last two already, and these are thin wrappers over the same
//! code (`sc_agent_builtins`), so the two answer alike.
//!
//! **Terminals only**, for `view_app`'s reason: `call_api` reads and writes rows as a user, and an
//! API token has deliberately no tool that does. A terminal already runs commands as the server's
//! own user.
//!
//! **Previews.** `preview_application` builds the source into a folder of its own
//! ([`sc_app::build_application_preview`]) and mounts the result beside the live application, for
//! this terminal alone ([`AppPreviewer`], the terminal's session standing for the run). `view_app`,
//! `call_api` and `run_checklists` reach it with `preview: true`; with none mounted they say so and
//! never answer from the live application instead. A preview goes when its terminal does, or after
//! the server's idle time for previews. Only the built pages are held back: the rows are the live
//! ones, and a change to the schema, a trigger or a query is live at once.

use std::sync::{Arc, OnceLock, Weak};

use sc_agent::{AppPreviewer, PreviewTarget, RunId, RunMode};
use sc_agent_builtins::{CALL_API_METHODS, CALL_API_PUBLIC, CallApiRequest, list_app_assets};
use sc_app::Application;
use sc_auth::ApiCaller;
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_llm::ToolSpec;
use sc_types::ArgsExt;
use serde_json::{Value as Json, json};

use crate::apps::AppMounts;
use crate::router::AppState;
use crate::terminal::SessionGrant;
use crate::terminal_view;

const TOOL_PREVIEW: &str = "preview_application";
const TOOL_CALL_API: &str = "call_api";
const TOOL_LIST_ASSETS: &str = "list_assets";

/// The argument that picks the terminal's preview over the live application.
pub(crate) const ARG_PREVIEW: &str = "preview";

/// The previews a terminal has mounted, which go when this value does: with the last copy of the
/// terminal's grant, so after any call that was still using them.
#[derive(Default)]
pub(crate) struct TerminalPreviews(OnceLock<(Weak<AppMounts>, RunId)>);

impl std::fmt::Debug for TerminalPreviews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TerminalPreviews")
    }
}

impl Drop for TerminalPreviews {
    fn drop(&mut self) {
        if let Some((apps, owner)) = self.0.get()
            && let Some(apps) = apps.upgrade()
        {
            apps.unmount_run_previews(*owner);
        }
    }
}

/// Whose previews this terminal's are.
fn owner(grant: &SessionGrant) -> RunId {
    RunId(grant.session)
}

/// The preview a call means: `None` for the live application, and an error when it asks for a
/// preview and this terminal has none of `subdomain`.
pub(crate) fn preview_of(
    state: &AppState,
    grant: &SessionGrant,
    arguments: &Json,
    subdomain: &str,
) -> Result<Option<PreviewTarget>> {
    if !wants_preview(arguments)? {
        return Ok(None);
    }
    let owner = owner(grant);
    AppPreviewer::preview(state.apps.as_ref(), owner, subdomain)
        .map(|preview| Some(preview.preview_target(owner)))
        .ok_or_else(|| {
            Error::invalid(format!(
                "this terminal has no preview of `{subdomain}`: call `{TOOL_PREVIEW}` first. (A \
                 preview also goes when it has not been used for a while.) Nothing was done; \
                 without `preview` this call is about the live application."
            ))
        })
}

/// Whether the call says `preview: true`.
pub(crate) fn wants_preview(arguments: &Json) -> Result<bool> {
    match arguments.get(ARG_PREVIEW) {
        None | Some(Json::Null) => Ok(false),
        Some(Json::Bool(preview)) => Ok(*preview),
        Some(other) => Err(Error::invalid(format!(
            "`{ARG_PREVIEW}` should be true or false, got {other}"
        ))),
    }
}

/// `preview`, as the tools that take it describe it.
pub(crate) fn preview_parameter() -> Json {
    json!({
        "type": "boolean",
        "description": "Use this terminal's preview (preview_application), not the live application",
    })
}

/// The application a call names by its subdomain.
pub(crate) async fn application(
    catalog: &Catalog,
    tool: &str,
    arguments: &Json,
) -> Result<Application> {
    let subdomain = arguments
        .get("application")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::invalid(format!(
                "`{tool}` needs `application`, the application's subdomain"
            ))
        })?;
    sc_app::load_application_by_subdomain(catalog, subdomain)
        .await?
        .ok_or_else(|| {
            Error::not_found(format!(
                "no application with subdomain `{subdomain}` (describe_applications lists them)"
            ))
        })
}

/// The tools, as `tools/list` shows them. `builds` is whether the caller may build applications.
pub(crate) fn specs(builds: bool) -> Vec<ToolSpec> {
    let application = json!({
        "type": "string",
        "description": "The application's subdomain (describe_applications lists them)",
    });
    let preview = builds.then(|| {
        ToolSpec::new(
            TOOL_PREVIEW,
            "Build an application from its source as it is now, and serve the result to this \
             terminal only: nobody else sees it, and what is live stays as it is. Answers the \
             build's log, or the compiler's diagnostics. Then pass `preview: true` to `view_app`, \
             `call_api` and `run_checklists` to use it, and call `buildApplication` to publish. \
             Call it again after each change to the source: a preview does not follow the files. \
             Only the built pages are held back. The rows are the live ones, and a change to the \
             schema, a trigger or an API query is live at once. A preview goes when the terminal \
             closes, or when it is not used for a while.",
            json!({
                "type": "object",
                "properties": { "application": application },
                "required": ["application"],
                "additionalProperties": false,
            }),
        )
    });
    let call_api = ToolSpec::new(
        TOOL_CALL_API,
        "Send one HTTP request to an application, exactly as its own page would, and return the \
         response's status, headers and body. Any path the application serves: its REST and \
         GraphQL endpoints, custom queries and triggers. Use it to see what an endpoint really \
         answers (the shape of its rows, its errors, what a role may read) before writing code \
         against it. It is sent as the admin you are working for, unless `user` names a check \
         user or is \"public\"; table permissions apply as they would to that user. The data is \
         live: POST, PUT, PATCH and DELETE change real rows, and nothing undoes them. To try \
         writes without keeping them, use `run_code` with `rollback: true`.",
        json!({
            "type": "object",
            "properties": {
                "application": application,
                "method": { "type": "string", "enum": CALL_API_METHODS },
                "path": { "type": "string", "description": "Path and query, e.g. /api/tasks?done=false" },
                "body": { "description": "Request body: JSON, or a string sent as it is" },
                "headers": { "type": "object", "description": "Extra request headers, e.g. {\"accept\": \"text/csv\"}" },
                "user": { "type": "string", "description": "Send as this check user (an email, or a role's name), or \"public\" for no session; default: the admin" },
                ARG_PREVIEW: preview_parameter(),
            },
            "required": ["application", "path"],
            "additionalProperties": false,
        }),
    );
    let list_assets = ToolSpec::new(
        TOOL_LIST_ASSETS,
        format!(
            "List the files an application serves from its static directories (images, fonts, \
             documents), most recently changed first, at most {}, each with its `url`, content \
             type and size. Put a `url` in the page exactly as given: a guessed URL will 404.",
            sc_files::DEFAULT_MAX_RESULTS
        ),
        json!({
            "type": "object",
            "properties": {
                "application": application,
                "pattern": { "type": "string", "description": "A glob, e.g. `*.png` or `icons/**`" },
                "dir": { "type": "string", "description": "Only under this directory" },
            },
            "required": ["application"],
            "additionalProperties": false,
        }),
    );
    preview.into_iter().chain([call_api, list_assets]).collect()
}

/// Whether `name` is one of these tools. `builds` as for [`specs`].
pub(crate) fn is_tool(name: &str, builds: bool) -> bool {
    matches!(name, TOOL_CALL_API | TOOL_LIST_ASSETS) || (name == TOOL_PREVIEW && builds)
}

/// Run the tool `name`, one [`is_tool`] knows.
pub(crate) async fn call(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    grant: &SessionGrant,
    name: &str,
    arguments: &Json,
) -> Result<Json> {
    match name {
        TOOL_PREVIEW => preview(state, catalog, caller, grant, arguments).await,
        TOOL_CALL_API => call_api(state, catalog, caller, grant, arguments).await,
        TOOL_LIST_ASSETS => list_assets(catalog, caller, arguments).await,
        other => Err(Error::invalid(format!("`{other}` is not a terminal tool"))),
    }
}

async fn preview(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    grant: &SessionGrant,
    arguments: &Json,
) -> Result<Json> {
    sc_api::mcp::arguments(arguments, &["application"])?;
    let app = application(catalog, TOOL_PREVIEW, arguments).await?;
    let subdomain = app.subdomain.clone();
    crate::apps::refuse_unknown_framework(&app)?;
    if sc_app::framework_factory(&app.framework.name).is_some() {
        return Err(Error::invalid(format!(
            "`{subdomain}` is not built from source, so there is nothing to preview: a change to \
             it is live when it is saved"
        )));
    }
    sc_log::log_info!("MCP [{}] {TOOL_PREVIEW} {subdomain}", caller.token.label);
    let triggers = state.apps.triggers();
    // As `buildApplication` does first, so an empty project is scaffolded rather than handed to a
    // bundler with nothing to build.
    let update = sc_app::update_app_client(catalog, &app, triggers).await?;
    let source = sc_app::app_source_from_config(&app.framework)?;
    let built = sc_app::build_application_preview(catalog, &app, &source, triggers).await?;
    let owner = owner(grant);
    // Before the mount, so that a preview is never left without what removes it.
    grant
        .previews
        .0
        .get_or_init(|| (Arc::downgrade(&state.apps), owner));
    // Read into memory here, so the build's folder may go when this returns.
    AppPreviewer::mount_preview(
        state.apps.as_ref(),
        owner,
        &subdomain,
        &built.report.output_dir,
    )
    .await?;
    let mut log = String::new();
    if let sc_app::ClientUpdate::Scaffolded(_) = &update {
        log.push_str(&update.summary());
        log.push('\n');
    }
    log.push_str(&crate::handlers::applications::build_log(&built.report));
    Ok(json!({
        "previewed": true,
        "application": subdomain,
        "note": "Only this terminal sees it: pass `preview: true` to view_app, call_api and \
                 run_checklists. The live application has not changed; `buildApplication` \
                 publishes. Rows, schema, triggers and queries are the live ones.",
        "log": log,
    }))
}

async fn call_api(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    grant: &SessionGrant,
    arguments: &Json,
) -> Result<Json> {
    sc_api::mcp::arguments(
        arguments,
        &[
            "application",
            "method",
            "path",
            "body",
            "headers",
            "user",
            ARG_PREVIEW,
        ],
    )?;
    let app = application(catalog, TOOL_CALL_API, arguments).await?;
    let request = CallApiRequest::parse(arguments, RunMode::Act)?;
    let preview = preview_of(state, grant, arguments, &app.subdomain)?;
    let check_user = match terminal_view::name(arguments, "user")? {
        Some(asked) if !asked.eq_ignore_ascii_case(CALL_API_PUBLIC) => {
            Some(terminal_view::check_user(catalog, asked).await?)
        }
        Some(_) => None,
        None => Some(caller.user.user().clone()),
    };
    let requests = state
        .apps
        .agents()
        .and_then(|a| a.view_services().requests())
        .ok_or_else(|| {
            Error::config(
                "call_api needs the server to have a base domain, and this one has none; tell the \
                 user",
            )
        })?;
    // Not the query or the body, which may hold anything.
    sc_log::log_info!(
        "MCP [{}] {TOOL_CALL_API} {} on {}",
        caller.token.label,
        request.title(),
        app.subdomain
    );
    request
        .send(
            requests.as_ref(),
            &app.subdomain,
            preview.as_ref(),
            check_user.as_ref(),
        )
        .await
        .map(Json::String)
}

async fn list_assets(catalog: &Arc<Catalog>, caller: &ApiCaller, arguments: &Json) -> Result<Json> {
    let args = sc_api::mcp::arguments(arguments, &["application", "pattern", "dir"])?;
    let app = application(catalog, TOOL_LIST_ASSETS, arguments).await?;
    list_app_assets(
        catalog,
        &app,
        &sc_access::ownership::principal_of(Some(&caller.user)).file_caller(),
        &args.string_or_empty("pattern")?,
        &args.string_or_empty("dir")?,
        sc_files::DEFAULT_MAX_RESULTS,
    )
    .await
}

/// `run_checklists`, as a terminal is shown it: with `preview`.
pub(crate) fn with_preview_argument(mut spec: ToolSpec) -> ToolSpec {
    if spec.name == sc_check::tools::TOOL_RUN_CHECKLISTS {
        spec.parameters["properties"][ARG_PREVIEW] = preview_parameter();
        spec.description
            .push_str(" With `preview: true` they run against this terminal's preview.");
    }
    spec
}

/// The preview a terminal's `run_checklists` runs against, taken out of `arguments`, which the
/// tool itself does not know. Every checklist run on a preview is that application's own: its
/// steps' requests all go to the one preview.
pub(crate) async fn checklists_preview(
    state: &AppState,
    catalog: &Catalog,
    grant: &SessionGrant,
    arguments: &mut Json,
) -> Result<Option<PreviewTarget>> {
    let asked = arguments.clone();
    if let Some(map) = arguments.as_object_mut() {
        map.remove(ARG_PREVIEW);
    }
    if !wants_preview(&asked)? {
        return Ok(None);
    }
    let subdomain = match terminal_view::name(&asked, "checklist")? {
        None => {
            application(catalog, sc_check::tools::TOOL_RUN_CHECKLISTS, &asked)
                .await?
                .subdomain
        }
        Some(checklist) => {
            let checklist = sc_check::store::find_checklist(catalog, checklist).await?;
            let app = match checklist.application {
                Some(id) => sc_app::load_application(catalog, sc_app::AppId(id)).await?,
                None => None,
            };
            app.ok_or_else(|| {
                Error::invalid(format!(
                    "the checklist `{}` belongs to no application, so there is no preview to run \
                     it against",
                    checklist.name
                ))
            })?
            .subdomain
        }
    };
    preview_of(state, grant, &asked, &subdomain)
}
