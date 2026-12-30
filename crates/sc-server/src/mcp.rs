//! The administration MCP server: `POST /mcp` (design §13.6).
//!
//! One route, streamable HTTP, no server-initiated stream. It projects the
//! administrative tool surface — the fifteen composite tools of `sc_api::mcp` and
//! `sc_app::mcp`, plus the tools generated from the endpoints tagged
//! [`Endpoint::mcp`](sc_api::Endpoint::mcp) — to an external coding agent
//! holding a bearer token an administrator minted.
//!
//! ## Why it is here and not behind the `EndpointSet`
//!
//! It sits beside `/upload`, the backup routes and the two WebSocket upgrades,
//! and **outside** the typed endpoint set, for the reason they do: JSON-RPC over
//! a raw body is not a shape `TypeSchema` describes. Every tool here is
//! request/response and there is nothing to push, so there is no SSE channel to
//! keep alive for no traffic.
//!
//! ## The four things that must be true before a token is even read
//!
//! In this order, and the order is the point:
//!
//! 1. **The feature is on.** `mcp_enabled` is off by default and a disabled
//!    server answers `404` *without consulting the token table* — a disabled
//!    feature should not be distinguishable from an absent one, and should not be
//!    a code path that reads credentials.
//! 2. **No `Origin` header.** Per the MCP specification's DNS-rebinding
//!    guidance, a request that arrives with one is refused outright rather than
//!    validated against a list: nothing that legitimately speaks this protocol is
//!    a browser page.
//! 3. **The peer is local**, when `mcp_loopback_only` is on — which it is by
//!    default. An installation that will never be reached remotely should be able
//!    to say so in a checkbox rather than in a reverse proxy.
//! 4. **A bearer credential**, and *only* a bearer credential.
//!
//! ## A terminal's session token
//!
//! One credential is checked before all of that: the session token of an open
//! IDE terminal (§12.1), which lives in memory beside the terminal rather than
//! in the token table. It is accepted **whatever `mcp_enabled` says**, because
//! that switch governs external clients and this one is the server's own child,
//! and **from loopback only, whatever `mcp_loopback_only` says**, for the same
//! reason. A token that is not one leaves the four gates exactly as they were:
//! with the switch off, the token table is still never read.
//!
//! A terminal is also offered tools no token is: `view_app`
//! ([`crate::terminal_view`]) and `call_api`, which show and write live rows,
//! `list_assets`, and `preview_application`, whose preview the terminal owns
//! ([`crate::terminal_tools`]).
//!
//! ## Bearer only, and that is the CSRF answer
//!
//! **A session cookie on this route is ignored, not accepted**, and that is the
//! whole of the confused-deputy story rather than belt-and-braces. A page an
//! administrator visits cannot set an `Authorization` header on a cross-origin
//! request without a preflight this server will not answer, so no site they
//! browse can reach the administrative surface through the session they happen
//! to be logged into. Were cookies honoured here, this would be a
//! JSON-RPC-shaped hole beside every CSRF-protected endpoint in the server.
//!
//! The consequence is the CSRF exemption in [`crate::security`], written as
//! *this request carries a bearer credential* rather than as *this path is
//! `/mcp`*: a path-shaped exemption is one refactor away from being wrong.
//!
//! ## One authorization model, not two
//!
//! A token resolves to a [`User`], and from there nothing is different. A
//! tier-2 tool call is rendered back into an `ApiRequest` and dispatched through
//! the **same** [`HandlerRegistry`] the SPA's requests go through, with that user
//! as the caller and the endpoint's own `AuthRequirement` enforced; a tier-1 tool
//! runs the same body the chat copilot runs, under the token's six flags instead
//! of an agent's six checkboxes.
//!
//! ## What a refusal reads like
//!
//! A **tool** failure is a result the model reads — `isError: true` with the
//! sentence in it — because an error is not a failure of the run, it is the
//! result. JSON-RPC errors are reserved for what is wrong with the *call*: an
//! unknown method, an unknown tool, an unsupported revision, a refused
//! credential.
//!
//! One kind of failure is not even that: a **build that did not compile** is
//! news about the application rather than about the call, so an endpoint tagged
//! as a build answers `built: false` with the tools' own output and the
//! diagnostics parsed out of it. The same decision `build_application` made for
//! the chat copilot, and for the same reason — a model told only "the build
//! failed" cannot fix anything.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use sc_api::mcp::{
    AdminTool, Area, Projection, ToolContext, ToolSet, areas_from_attrs, check_caller,
    grants_from_attrs,
};
use sc_api::schema_edit::Grants;
use sc_api::{Endpoint, EndpointSet, HandlerRef};
use sc_app::build_diagnostics;
use sc_auth::{ApiCaller, SessionStore, authenticate_api_token};
use sc_catalog::Catalog;
use sc_config::mcp_settings;
use sc_error::{Error, Result};
use sc_log::Verbosity;
use serde_json::{Value as Json, json};

use crate::admin_session::Revalidated;
use crate::handler::{Admin, Caller, HandlerCtx, HandlerRegistry};
use crate::handlers::{self, HandlerState};
use crate::router::AppState;
use crate::terminal::SessionGrant;
use crate::terminal_tools;
use crate::terminal_view;

/// The route the server listens for MCP on.
pub const MCP_ROUTE: &str = "/mcp";

/// The one MCP protocol revision this server speaks.
///
/// Pinned in a single constant and **answered with**, never echoed. The
/// specification's lifecycle is that a server which does not support the
/// revision the client asked for replies with one it does, and the client then
/// decides whether it can proceed — so the handshake states this constant
/// whatever arrived, and every later request is served under it. Echoing the
/// client's revision back is the thing that would be negotiating one by
/// accident: a client and a server that disagree about the shape of a tool
/// result fail on the call that matters rather than on the handshake.
///
/// Refusing the handshake outright was tried and was wrong, which a real client
/// found within a minute: Claude Code asks for a later revision than this, and a
/// server that answers `initialize` with an error is a server that cannot be
/// connected to at all — by any client newer than its constant, forever. The
/// check that matters is the one below, not an error.
pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// The name this server introduces itself by in `initialize`.
pub const MCP_SERVER_NAME: &str = "saltcorn-feldspar-admin";

// --- JSON-RPC error codes ---------------------------------------------------
// The standard four, plus the one MCP reserves for authorization. A tool that
// *fails* is not any of these: it is a result with `isError` set, which the
// model reads (see the module docs).

/// The request body was not JSON, or not a JSON-RPC object.
const PARSE_ERROR: i64 = -32700;
/// The request was JSON but not a request this protocol has.
const INVALID_REQUEST: i64 = -32600;
/// No such method, or no such tool.
const METHOD_NOT_FOUND: i64 = -32601;
/// The parameters were not what the method takes.
const INVALID_PARAMS: i64 = -32602;
/// The credential was refused.
const UNAUTHORIZED: i64 = -32001;

/// Ceiling on one JSON-RPC body.
///
/// Generous for the largest thing that legitimately arrives — an `edit_schema`
/// batch describing a dozen connected tables — and small enough that a request
/// cannot ask this process to allocate arbitrarily.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Serve one MCP request.
///
/// The four gates of the module docs, then the JSON-RPC method. Every early
/// refusal is deliberately terse: a caller that has not got past the credential
/// is not a caller to explain the tool surface to.
///
/// The whole [`Request`] rather than extractors, for one reason: the peer
/// address arrives as a request extension that is present only when the server
/// was bound with connect info, and reading it here lets an absent one mean
/// *unknown*, which the loopback check then treats as remote. An extractor would
/// have to choose between failing the request and inventing an address.
pub(crate) async fn mcp(State(state): State<AppState>, request: Request) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .copied();
    let headers = request.headers().clone();
    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return json_rpc_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                Json::Null,
                INVALID_REQUEST,
                format!("a request body here is at most {MAX_BODY_BYTES} bytes"),
            );
        }
    };
    // (1) A catalog is what the settings, the token table and every tool need.
    // A server assembled without one has no MCP surface to switch on, which is
    // the same answer as switching it off.
    let Some(catalog) = state.apps.catalog().cloned() else {
        return not_found();
    };
    // An open terminal's session token (module docs): only the in-memory map
    // is consulted here, never the token table.
    if let Some(grant) = crate::security::bearer_token(&headers)
        .and_then(|presented| state.terminal_tokens.grant(&presented))
    {
        if headers.contains_key(header::ORIGIN) {
            return refused(
                "this endpoint does not serve browser requests: it arrived with an \
                 `Origin` header, and nothing that legitimately speaks MCP is a page",
            );
        }
        if !is_loopback(peer) {
            return refused(
                "a terminal's session token is accepted only from the server's own machine",
            );
        }
        return match terminal_caller(&state.sessions, &grant).await {
            Ok(caller) => {
                dispatch_rpc(&state, &catalog, &caller, Some(&grant), &headers, &body).await
            }
            Err(e) => json_rpc_error(
                StatusCode::UNAUTHORIZED,
                Json::Null,
                UNAUTHORIZED,
                e.to_string(),
            ),
        };
    }
    let settings = match mcp_settings(&catalog).await {
        Ok(settings) => settings,
        Err(e) => {
            sc_log::log_error!("MCP: reading the settings failed: {e}");
            return json_rpc_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                Json::Null,
                INVALID_REQUEST,
                "the MCP settings could not be read",
            );
        }
    };
    if !settings.enabled {
        return not_found();
    }

    // (2) A browser `Origin` is a refusal, not a value to validate.
    if headers.contains_key(header::ORIGIN) {
        return refused(
            "this endpoint does not serve browser requests: it arrived with an \
             `Origin` header, and nothing that legitimately speaks MCP is a page",
        );
    }

    // (3) The loopback switch. An unknown peer counts as remote — the settings
    // read as the shut answer when they are junk, and so does this.
    if settings.loopback_only && !is_loopback(peer) {
        return refused(
            "this installation serves MCP to local clients only; an administrator \
             can turn off `mcp_loopback_only` under Settings \u{2192} Development, \
             or you can reach it through a tunnel that terminates here",
        );
    }

    // (4) The credential, and *only* the credential: any session cookie on this
    // request is ignored rather than accepted (module docs).
    let presented = match crate::security::bearer_token(&headers) {
        Some(token) => token,
        None => {
            return json_rpc_error(
                StatusCode::UNAUTHORIZED,
                Json::Null,
                UNAUTHORIZED,
                "this endpoint authenticates by `Authorization: Bearer <token>` and \
                 by nothing else — a session cookie is ignored here. An \
                 administrator mints a token under Settings \u{2192} Development.",
            );
        }
    };
    let caller = match authenticate_api_token(&catalog, &presented).await {
        Ok(caller) => caller,
        Err(e) => {
            // The message is the storage layer's, which already says *which* of
            // revoked, expired, unknown or demoted this was — the four are
            // different things to tell somebody.
            return json_rpc_error(
                StatusCode::UNAUTHORIZED,
                Json::Null,
                UNAUTHORIZED,
                e.to_string(),
            );
        }
    };

    dispatch_rpc(&state, &catalog, &caller, None, &headers, &body).await
}

/// The caller an open terminal's session token stands for: the admin who opened
/// it, with every flag, as a token minted with "allow all" would have.
///
/// The admin session the terminal was opened from is re-read per request, as a
/// table token's user is, so a sign-out, a disabled account or a demotion
/// while the terminal is open ends MCP at once.
pub(crate) async fn terminal_caller(
    sessions: &SessionStore,
    grant: &SessionGrant,
) -> Result<ApiCaller> {
    let user = match grant.admin.revalidate(sessions).await {
        Revalidated::Admin(admin) => admin.user().clone(),
        Revalidated::Lost(reason) => return Err(Error::auth(reason)),
        Revalidated::Unknown => {
            return Err(Error::auth(
                "the session this terminal was opened from could not be checked",
            ));
        }
    };
    let label = match user.get("email") {
        Some(sc_query::Value::Text(email)) => format!("Claude Code terminal ({email})"),
        _ => "Claude Code terminal".to_owned(),
    };
    let mut grants = sc_types::Attrs::new();
    grants.insert(sc_api::mcp::ALLOW_ALL.to_owned(), Json::Bool(true));
    grants.insert(TERMINAL_MARK.to_owned(), Json::Bool(true));
    Ok(ApiCaller {
        token: sc_auth::ApiToken {
            id: grant.session,
            user_id: user.id(),
            label,
            grants,
            created_at: grant.opened,
            expires_at: None,
            last_used_at: None,
            revoked_at: None,
            application_id: None,
        },
        user,
    })
}

/// Parse one JSON-RPC message and answer it. `terminal` is the IDE terminal it
/// came from, if it came from one, which is offered `view_app` besides.
async fn dispatch_rpc(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    terminal: Option<&SessionGrant>,
    headers: &axum::http::HeaderMap,
    body: &Bytes,
) -> Response {
    let Ok(message) = serde_json::from_slice::<Json>(body) else {
        return json_rpc_error(
            StatusCode::BAD_REQUEST,
            Json::Null,
            PARSE_ERROR,
            "the request body is not JSON",
        );
    };
    // JSON-RPC batching was removed in this protocol revision, so an array is a
    // client speaking an older one — worth saying rather than "not an object".
    if message.is_array() {
        return json_rpc_error(
            StatusCode::BAD_REQUEST,
            Json::Null,
            INVALID_REQUEST,
            format!(
                "batched requests are not part of MCP {MCP_PROTOCOL_VERSION}; \
                 send one request per body"
            ),
        );
    }
    let Some(object) = message.as_object() else {
        return json_rpc_error(
            StatusCode::BAD_REQUEST,
            Json::Null,
            INVALID_REQUEST,
            "a JSON-RPC message is an object",
        );
    };

    let id = object.get("id").cloned().unwrap_or(Json::Null);
    let method = object.get("method").and_then(Json::as_str).unwrap_or("");
    let params = object.get("params").cloned().unwrap_or(Json::Null);

    // A notification carries no `id` and takes no answer. `notifications/initialized`
    // is the one this server expects; anything else is accepted and dropped,
    // because a notification the receiver does not know is not an error the
    // sender can do anything about.
    if object.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    match method {
        "initialize" => initialize(&id, &params, terminal.is_some()),
        "tools/list" => {
            let tools = tool_set(state, caller);
            let builds = tools.offers(BUILD_TOOL);
            let listed: Vec<Json> = tools
                .specs(catalog)
                .into_iter()
                // The checklist tools (TODO-checklists C1.15): `sc-check`'s,
                // the same seven the copilot offers.
                .chain(
                    sc_check::tools::tool_specs()
                        .into_iter()
                        .map(|spec| match terminal {
                            Some(_) => terminal_tools::with_preview_argument(spec),
                            None => spec,
                        }),
                )
                .chain([session_tool_spec()])
                .chain(terminal.into_iter().flat_map(|_| {
                    std::iter::once(terminal_view::spec()).chain(terminal_tools::specs(builds))
                }))
                .map(|spec| {
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "inputSchema": spec.parameters,
                    })
                })
                .collect();
            json_rpc_result(&id, json!({ "tools": listed }))
        }
        // One changeset per tool call (§14.12), whatever the tool writes.
        "tools/call" => {
            let changeset = sc_catalog::Changeset::new(sc_catalog::ChangesetSource::Mcp)
                .session(Some(sc_auth::changeset_token_key(caller.token.id)));
            sc_catalog::changeset::scope(
                Arc::new(changeset),
                call_tool(state, catalog, caller, terminal, headers, &id, &params),
            )
            .await
        }
        // `ping` is the specification's one-line liveness check and costs
        // nothing to answer honestly.
        "ping" => json_rpc_result(&id, json!({})),
        other => json_rpc_error(
            StatusCode::OK,
            id,
            METHOD_NOT_FOUND,
            format!(
                "this server implements `initialize`, `tools/list`, `tools/call` \
                 and `ping`, not `{other}`"
            ),
        ),
    }
}

/// The handshake, and the revision check that is the whole of it.
fn initialize(id: &Json, params: &Json, terminal: bool) -> Response {
    // What the client asked for is logged and **not** answered with: the reply
    // is always this server's own revision, which is what tells a client that
    // asked for a later one what it is actually talking to. A client that cannot
    // work with the answer closes the connection, which is its decision to make
    // and not one this server can make for it.
    if let Some(asked) = params.get("protocolVersion").and_then(Json::as_str)
        && asked != MCP_PROTOCOL_VERSION
    {
        sc_log::log_verbose!(
            "MCP: client asked for protocol {asked}; answering with {MCP_PROTOCOL_VERSION}"
        );
    }
    // First rather than last for a terminal: a client may cut long
    // instructions short.
    let instructions = if terminal {
        format!("{}\n\n{INSTRUCTIONS}", terminal_view::SEEING_THE_APP)
    } else {
        INSTRUCTIONS.to_owned()
    };
    json_rpc_result(
        id,
        json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            // Tools and nothing else: there are no resources and no prompts
            // here, and `listChanged` is false because there is no stream to
            // send a change notification down.
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": {
                "name": MCP_SERVER_NAME,
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": instructions,
        }),
    )
}

/// The tool that publishes a build. Who has it may preview one too.
const BUILD_TOOL: &str = "buildApplication";

/// What the client is told this server is for, once, at the handshake.
///
/// The two halves of an application are the thing worth saying: a coding agent
/// arrives here already holding the repository, and the mistake it would
/// otherwise make is looking for the schema in a file.
const INSTRUCTIONS: &str = "This is the administrative surface of a Saltcorn Feldspar \
installation: the half of an application that lives in the database rather than in its source \
directory — the applications themselves, the tables and their fields, the access rules, the \
triggers, the workflows and the agents. Write an application's source code through the \
filesystem as usual; use these tools for everything that is configuration. There are \
deliberately no tools for reading or writing row data, for browsing or writing files, or for \
user management. Code you store here — a `run_js_code` trigger or workflow step, a \
`javascript` API query — runs against this server's own JavaScript API, which is not one you \
know from elsewhere: call `describe_code_api` before writing any. Code that two queries or \
triggers share goes in a code library (`describe_code_libraries`, `save_code_library`), \
imported with `lib(\"name\")`, rather than being copied into each \
This server's documentation — its tutorials, references and help pages — is searchable with \
`search_docs` and readable with `read_docs`: when you are unsure how one of its features \
works, search it before guessing.

Building a new application. When the user asks you to build an application, a site or a tool \
(\"build me a to-do list\"), build the whole first working draft without asking them anything \
you can decide: \
(1) `describe_applications` and `describe_schema`, to see what exists. \
(2) `create_application`. Unless the user named another technology, it is a React \
application in a new local file store — do not ask. Only if they asked for the code to be in a \
git repository, first `create_file_store` with `backend: \"git\"` and pass its name as \
`file_store`. The result's `project_dir` is the application's source directory on this \
machine, already scaffolded: a React + TypeScript + Vite project with a typed client for the \
application's API in `src/feldspar/` and sign-in wired up. Work in that directory from now \
on, and read its `AGENTS.md`. \
(3) Create every table the application needs in one `edit_schema` batch — tables before \
code, because the client is generated from them. \
(4) `update_application` with `tables: { add: [...] }` to connect those tables to the \
application; this regenerates \
`src/feldspar/` so the client has a typed method for each. \
(5) Write the pages in the project directory, using only the generated client to reach the \
data, and every user-visible string through `t(\"…\")` (or `<T text=\"…\" />` for a sentence \
with an element inside it) — the project's `AGENTS.md` has the call shapes. \
(6) `buildApplication` (its id is in `describe_applications`) to build it and serve it on its \
subdomain; fix whatever the diagnostics report and build again until it succeeds. \
(7) Tell the user the address and what the draft does.

To change an existing application, `describe_applications` gives its `project_dir`: work \
there, connect any new table with `update_application`, and rebuild.

Checklists record what \"working\" means for an application, so a later change can be checked \
against it. After building something the user asked for, write one with `save_checklist` (the \
step types are in `describe_step_types`), and after every change `run_checklists` and fix what \
fails. Add steps freely with `append_steps`. Never weaken a check to make it pass: changing an \
existing step is a proposal (`propose_step_change`) that a person accepts or rejects, and the \
old step keeps running until then.

Live updates (pages that update when rows change, collaborative editing, presence, toasts). \
`edit_streams` creates the stream: `table_changes` for row changes, `document` on a \
`collab_doc` field for a shared document (presence is built in), `internal` for messages that \
code publishes. Then `update_application` with `streams: { add: [...] }` exposes it, and the \
generated client gets a typed `live.<stream>` accessor.

Server-side actions (a module's `mail_send`, a button that runs something on the server). \
`save_trigger` with `when: \"none\"` and a `min_role` (80 for any signed-in user; unset is \
admin-only), then `update_application` with `triggers: { add: [...] }`; the generated client \
gets `api.run<Name>(payload)` at once.

Translating an application (\"translate this app to German\", \"the German for 'Save' should \
be …\"). You are the translator; the tools hold the strings and check your work. \
(1) `describe_translations` lists every string the source wraps in `t()`, the locales the app \
serves and what each has; its `unwrapped` list is user-visible text nothing wraps, which cannot \
be translated until you wrap it in the source (and rebuild). \
(2) `update_application` with `locales: { add: [\"de\"] }` if the locale is not served yet. \
(3) `describe_translations` with `locale` and `missing_only: true`, then `save_translations` \
with your translations, in batches of about a hundred. The key is the English source text \
exactly; keep every `{placeholder}` name unchanged. A correction is one `save_translations` \
call naming just that key — other translations are kept. No build is needed: the app serves \
the change on its next page load.";

async fn call_tool(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    terminal: Option<&SessionGrant>,
    headers: &axum::http::HeaderMap,
    id: &Json,
    params: &Json,
) -> Response {
    let Some(name) = params.get("name").and_then(Json::as_str) else {
        return json_rpc_error(
            StatusCode::OK,
            id.clone(),
            INVALID_PARAMS,
            "`tools/call` takes the tool's `name`",
        );
    };
    let arguments = params.get("arguments").cloned().unwrap_or(Json::Null);

    if sc_check::tools::is_tool(name) {
        return json_rpc_result(
            id,
            tool_result(checklist_tool(state, catalog, caller, terminal, name, arguments).await),
        );
    }
    if name == TOOL_SESSION_FOR_CHECK_USER {
        return json_rpc_result(
            id,
            tool_result(session_for_check_user(state, catalog, caller, headers, &arguments).await),
        );
    }

    if let Some(grant) = terminal
        && name == terminal_view::TOOL_VIEW_APP
    {
        let result = terminal_view::call(state, catalog, caller, grant, &arguments).await;
        return json_rpc_result(id, result.unwrap_or_else(|e| tool_result(Err(e))));
    }

    let tools = tool_set(state, caller);
    if let Some(grant) = terminal
        && terminal_tools::is_tool(name, tools.offers(BUILD_TOOL))
    {
        let result = terminal_tools::call(state, catalog, caller, grant, name, &arguments).await;
        return json_rpc_result(id, tool_result(result));
    }
    // An unknown tool is wrong with the *call*, so it is a JSON-RPC error rather
    // than a result the model reads — there is nothing for the model to correct
    // inside a tool that does not exist.
    if !tools.offers(name) {
        return json_rpc_error(
            StatusCode::OK,
            id.clone(),
            METHOD_NOT_FOUND,
            format!(
                "this server offers no tool called `{name}`; call `tools/list` for \
                 the ones this token was granted"
            ),
        );
    }

    // An administrator's token is the console's authority, minted by an
    // administrator for this client and checked on every request
    // (`check_token`); any other user's is not (TODO-type-hardening H3.3).
    let ctx = ToolContext {
        catalog,
        user: Some(&caller.user),
        admin: caller.user.is_admin().then(|| {
            sc_catalog::ConsoleAdmin::at_console(Some(caller.user.fields_json()), MCP_TOKEN)
        }),
        triggers: state.apps.triggers(),
        actor: &caller.token.label,
    };

    // The audit line of §13.6: the token's **label**, never the token and never
    // its hash. At Verbose the arguments too, which is the rung an agent's
    // tool-call arguments already sit on.
    if sc_log::enabled(Verbosity::Verbose) {
        sc_log::log_verbose!(
            "MCP [{}] {name} {}",
            caller.token.label,
            redact_for_log(&arguments)
        );
    }
    let started = Instant::now();
    let outcome = tools.call(name, &arguments, &ctx).await;
    let elapsed = sc_log::human_duration(started.elapsed());
    match &outcome {
        Ok(_) => sc_log::log_info!("MCP [{}] {name} ok in {elapsed}", caller.token.label),
        Err(e) => sc_log::log_info!(
            "MCP [{}] {name} refused in {elapsed}: {e}",
            caller.token.label
        ),
    }

    json_rpc_result(id, tool_result(outcome))
}

/// A tool call's arguments as the audit line shows them: every value under a key
/// that names a credential (`api_key`, `password`, `client_secret`, `token`, …)
/// replaced by the secret sentinel. `createLlmProvider` carries an API key in its
/// `config`, and the server log is not where a key should end up.
fn redact_for_log(arguments: &Json) -> Json {
    fn is_secret(key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        key.contains("secret")
            || key.contains("password")
            || key.contains("api_key")
            || key.contains("apikey")
            || key == "token"
            || key.ends_with("_token")
    }
    match arguments {
        Json::Object(map) => Json::Object(
            map.iter()
                .map(|(k, v)| {
                    let v = if is_secret(k) && !v.is_null() {
                        Json::String(sc_types::SECRET_SENTINEL.to_owned())
                    } else {
                        redact_for_log(v)
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        Json::Array(items) => Json::Array(items.iter().map(redact_for_log).collect()),
        other => other.clone(),
    }
}

/// What stands behind an administrator's MCP token as console authority: the
/// token was minted by an administrator, names its user, and is checked on
/// every request with that user's current role. Listed in the system-authority
/// inventory.
const MCP_TOKEN: &str = "an administrator's MCP token (sc-server mcp.rs)";

/// One tool's outcome as an MCP tool result.
///
/// A failure is `isError: true` with the sentence in the content, **not** a
/// JSON-RPC error: an error here is not a failure of the run, it is the result
/// the model reads, and a transport-level error is the one shape the model does
/// not see.
fn tool_result(outcome: Result<Json>) -> Json {
    match outcome {
        Ok(value) => {
            let text = match &value {
                Json::String(s) => s.clone(),
                other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
            };
            let mut result = json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false,
            });
            // The same value again, machine-readable, for a client that prefers
            // it — and **only when it is an object**, because that is what
            // `structuredContent` is defined as. The key is left out rather than
            // set to `null` for a list: a client that validates the field reads
            // `null` as a malformed result and fails the call, which is what a
            // real one did to every `list…` tool here (they all answer arrays).
            // Wrapping a list in a key nobody declared would be inventing a
            // shape; omitting the field says the truthful thing, that this
            // result's structure is the text.
            if let Json::Object(map) = value {
                result["structuredContent"] = Json::Object(map);
            }
            result
        }
        Err(e) => json!({
            "content": [{ "type": "text", "text": e.to_string() }],
            "isError": true,
        }),
    }
}

/// Mint a session as a check user, for an agent to look at signed-in pages.
const TOOL_SESSION_FOR_CHECK_USER: &str = "session_for_check_user";

/// How long a [`TOOL_SESSION_FOR_CHECK_USER`] session lasts when the call does
/// not say, and at most.
const CHECK_SESSION_MINUTES: (u64, u64) = (30, 120);

fn session_tool_spec() -> sc_llm::ToolSpec {
    sc_llm::ToolSpec::new(
        TOOL_SESSION_FOR_CHECK_USER,
        format!(
            "Start a short-lived session on an application as a check user — an account the \
             admin flagged as safe to automate (Users, the \"⋯\" menu, \"Make check user\") — \
             to open, click through and screenshot its signed-in pages with your own headless \
             browser. Answers the application's `url`, the cookies, and a Playwright \
             `storage_state` (save it as JSON and pass it as `storageState`). Only for check \
             users; every session is logged. `ttl_minutes` defaults to {} (at most {}).",
            CHECK_SESSION_MINUTES.0, CHECK_SESSION_MINUTES.1
        ),
        json!({
            "type": "object",
            "properties": {
                "application": { "type": "string", "description": "A subdomain." },
                "email": { "type": "string", "description": "The check user's email." },
                "ttl_minutes": { "type": "integer" },
            },
            "required": ["application", "email"],
        }),
    )
}

/// [`TOOL_SESSION_FOR_CHECK_USER`]: a session on one application (scoped to
/// it, as the checklist browser's are) for a user flagged as a check user, and
/// nobody else — an agent's credential stands for an admin, but what it may
/// sign in as is only what the admin set aside for automation.
async fn session_for_check_user(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    headers: &axum::http::HeaderMap,
    arguments: &Json,
) -> Result<Json> {
    use sc_types::ArgsExt;
    sc_api::mcp::require_admin(caller.user.role(), TOOL_SESSION_FOR_CHECK_USER)?;
    let flags = sc_api::mcp::token_flags(&caller.token.grants);
    if sc_check::ChecklistGrant::from_attrs(&flags) == sc_check::ChecklistGrant::None {
        return Err(Error::auth(
            "not permitted to start a check user's session: that needs the `checklists` grant \
             (`append` or `full`) on this token",
        ));
    }
    let args = sc_api::mcp::arguments(arguments, &["application", "email", "ttl_minutes"])?;
    let subdomain = args.required_string("application")?;
    let email = args.required_string("email")?;
    let ttl = match args.get("ttl_minutes") {
        None | Some(Json::Null) => CHECK_SESSION_MINUTES.0,
        Some(v) => v.as_u64().filter(|m| *m > 0).ok_or_else(|| {
            Error::invalid(format!(
                "`ttl_minutes` should be a whole number above 0, got {v}"
            ))
        })?,
    }
    .min(CHECK_SESSION_MINUTES.1);
    let app = sc_app::load_application_by_subdomain(catalog, subdomain.trim())
        .await?
        .ok_or_else(|| {
            Error::not_found(format!(
                "no application with subdomain `{subdomain}` (describe_applications lists them)"
            ))
        })?;
    let user = sc_auth::load_user_by_email(catalog, email.trim())
        .await?
        .ok_or_else(|| Error::not_found(format!("no user with email `{email}`")))?;
    if !user.is_check_user() {
        return Err(Error::auth(format!(
            "`{email}` is not a check user, and a session is started only for one. Ask the admin \
             to make it one (Users, the \"⋯\" menu on the user's row, \"Make check user\"), or \
             to create a check user for the role you need."
        )));
    }
    if user.is_disabled() {
        return Err(Error::auth(format!("`{email}` is disabled")));
    }
    let url = crate::router::app_origin(state, headers, &app.subdomain).ok_or_else(|| {
        Error::config(format!(
            "`{}` is not being served here (no base domain, or the application is not mounted)",
            app.subdomain
        ))
    })?;
    let secure = url.starts_with("https://");
    let host = url
        .split_once("://")
        .map_or(url.as_str(), |(_, rest)| rest)
        .split([':', '/'])
        .next()
        .unwrap_or_default()
        .to_owned();
    let who = sc_auth::FullyAuthenticated::waived(
        user.clone(),
        sc_auth::SecondFactorWaiver::CheckUserForAgent {
            admin: caller.user.id(),
        },
    );
    let ttl_minutes = i64::try_from(ttl).unwrap_or(i64::MAX);
    let token = state
        .sessions
        .start(
            who,
            chrono::Duration::minutes(ttl_minutes),
            sc_auth::SessionScope::App(app.id.0),
        )
        .await?;
    sc_log::log_info!(
        "MCP [{}] session_for_check_user: {email} on `{}` for {ttl} minutes",
        caller.token.label,
        app.subdomain
    );
    let cookie = |name: &str, value: String, http_only: bool| {
        json!({
            "name": name,
            "value": value,
            "domain": host,
            "path": "/",
            "expires": -1,
            "httpOnly": http_only,
            "secure": secure,
            "sameSite": "Strict",
        })
    };
    let cookies = vec![
        cookie(crate::security::SESSION_COOKIE, token, true),
        // The double-submit cookie a signed-in page's writes echo.
        cookie(
            sc_api::auth::csrf_cookie(secure),
            crate::security::new_csrf_token(),
            false,
        ),
    ];
    Ok(json!({
        "url": url,
        "user": email.trim(),
        "application": app.subdomain,
        "expires_at": (chrono::Utc::now() + chrono::Duration::minutes(ttl_minutes)).to_rfc3339(),
        "cookies": cookies,
        "storage_state": { "cookies": cookies, "origins": [] },
        "note": "Host-only cookies for the application's host. The session ends at expires_at; \
                 ask again for another.",
    }))
}

/// One of the checklist tools, as this caller: the caller is the "run" whose
/// unaccepted steps it may still edit ([`checklist_author`]), and its
/// `checklists` grant decides the rest (docs/CHECKLISTS.md §4). Runs are
/// started on a task of their own ([`McpBackground`]), so `run_checklists`
/// answers within an MCP client's timeout and the runs go on.
async fn checklist_tool(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    terminal: Option<&SessionGrant>,
    name: &str,
    mut arguments: Json,
) -> Result<Json> {
    let flags = sc_api::mcp::token_flags(&caller.token.grants);
    let preview = match terminal {
        Some(grant) if name == sc_check::tools::TOOL_RUN_CHECKLISTS => {
            terminal_tools::checklists_preview(state, catalog, grant, &mut arguments).await?
        }
        _ => None,
    };
    let registry = sc_check::StepRegistry::installed();
    let evaluator = state.apps.evaluator();
    let env =
        check_env(state, catalog, &registry, evaluator.as_ref()).with_preview(preview.as_ref());
    let background = McpBackground {
        state: state.clone(),
        catalog: Arc::clone(catalog),
        preview: preview.clone().zip(terminal.cloned()),
    };
    let call = sc_check::tools::ToolCall {
        env,
        editor: sc_check::Editor::Agent {
            run: checklist_author(caller),
            grant: sc_check::ChecklistGrant::from_attrs(&flags),
        },
        role: caller.user.role(),
        background: Some(&background),
    };
    sc_log::log_info!("MCP [{}] {name}", caller.token.label);
    sc_check::tools::call_tool(name, &arguments, &call).await
}

/// Who an MCP caller's checklist steps are recorded as written by, which a
/// person reviewing them reads. It outlives a reconnect: an API token is `mcp:<token id>`, the same
/// across all its sessions; an IDE terminal is the admin who opened it,
/// `mcp:admin:<user id>`, the same across terminals, since a terminal's own id
/// is new each time one opens.
fn checklist_author(caller: &ApiCaller) -> String {
    author_of(&caller.token.grants, caller.token.id, caller.user.id())
}

fn author_of(grants: &sc_types::Attrs, token: uuid::Uuid, user: uuid::Uuid) -> String {
    if grants.get(TERMINAL_MARK).and_then(Json::as_bool) == Some(true) {
        format!("mcp:admin:{user}")
    } else {
        format!("mcp:{token}")
    }
}

/// The grant [`terminal_caller`] marks its in-memory token with, so the tools
/// know the caller is a terminal. A stored token cannot carry it: a mint
/// writes only the known flags.
const TERMINAL_MARK: &str = "_terminal_session";

/// This server's checklist capabilities: its trigger dispatcher and
/// evaluator, and the application router and the headless browser where it
/// has them.
fn check_env<'a>(
    state: &'a AppState,
    catalog: &'a Catalog,
    registry: &'a sc_check::StepRegistry,
    evaluator: Option<&'a Arc<dyn sc_expr::JsEvaluator>>,
) -> sc_check::CheckEnv<'a> {
    let services = state.apps.agents().map(|a| a.view_services());
    let requests = services
        .and_then(|s| s.requests())
        .map(|r| r.as_ref() as &dyn sc_agent::AppRequester);
    let browser = services
        .and_then(|s| s.browser())
        .map(|b| b.as_ref() as &dyn sc_agent::BrowserDriver);
    sc_check::CheckEnv::new(catalog, registry)
        .with_triggers(state.apps.triggers())
        .with_evaluator(evaluator)
        .with_requests(requests)
        .with_browser(browser)
}

/// Runs an MCP call's checklists on a task of its own: the call answers when
/// they end or its wait is up, whichever is first, and they go on either way.
struct McpBackground {
    state: AppState,
    catalog: Arc<Catalog>,
    /// The preview the runs are against, with the terminal whose it is: a preview goes with the
    /// last copy of its terminal's grant, so the runs hold one until they end.
    preview: Option<(sc_agent::PreviewTarget, SessionGrant)>,
}

impl sc_check::tools::Background for McpBackground {
    fn spawn(
        &self,
        planned: Vec<sc_check::PlannedRun>,
        trigger: String,
    ) -> sc_check::tools::BackgroundRuns {
        let (state, catalog) = (self.state.clone(), Arc::clone(&self.catalog));
        let preview = self.preview.clone();
        let task = sc_catalog::spawn_scoped(async move {
            let registry = sc_check::StepRegistry::installed();
            let evaluator = state.apps.evaluator();
            let env = check_env(&state, &catalog, &registry, evaluator.as_ref())
                .with_preview(preview.as_ref().map(|(target, _)| target));
            let runs = sc_check::run_planned(&env, &planned, &trigger).await;
            if let Err(e) = &runs {
                sc_log::log_warn!("MCP checklist runs ({trigger}) could not be recorded: {e}");
            }
            runs
        });
        Box::pin(async move {
            task.await
                .map_err(|e| Error::msg(format!("the checklist runs' task ended: {e}")))?
        })
    }
}

/// The tools this token was granted: the fifteen composite ones and the tagged
/// endpoints, under the token's six flags.
///
/// Built per request rather than cached, because the flags are the token's and
/// the catalog behind the descriptions is live — a set built at boot would list
/// yesterday's tables in `describe_schema`'s prose.
fn tool_set(state: &AppState, caller: &ApiCaller) -> ToolSet {
    // `token_flags` first: a token stored with `allow_all` holds every flag,
    // including one added after it was minted.
    let flags = sc_api::mcp::token_flags(&caller.token.grants);
    let grants = grants_from_attrs(&flags);
    let areas = areas_from_attrs(&flags);
    sc_app::mcp::mcp_tool_set(grants, areas).with(state.mcp_endpoint_tools.iter().cloned())
}

/// Build the tier-2 tools of an endpoint set, once, at router assembly.
///
/// Here rather than in `sc-api` because dispatching one needs the
/// [`HandlerRegistry`], which only the server holds — which is exactly the seam
/// [`AdminTool`] being a trait object was for.
pub(crate) fn endpoint_tools(
    endpoints: &EndpointSet,
    handlers: &Arc<HandlerRegistry>,
) -> Vec<Arc<dyn AdminTool>> {
    Projection::all(endpoints)
        .map(|projection| {
            // `AdminTool::name` is `&'static str` because the hand-written tools
            // are constants; an endpoint's name is an owned `String`. Leaking it
            // once here — at router assembly, bounded by the number of tagged
            // endpoints — is what lets one trait serve both, and the alternative
            // (a `Cow` on every tool in the codebase) is a worse trade.
            let name: &'static str = Box::leak(projection.name().to_owned().into_boxed_str());
            Arc::new(EndpointTool {
                name,
                projection,
                handlers: Arc::clone(handlers),
            }) as Arc<dyn AdminTool>
        })
        .collect()
}

/// One tagged endpoint, as a tool.
struct EndpointTool {
    /// The endpoint's own name (see [`endpoint_tools`] for why it is leaked).
    name: &'static str,
    projection: Projection,
    handlers: Arc<HandlerRegistry>,
}

#[async_trait::async_trait]
impl AdminTool for EndpointTool {
    fn name(&self) -> &'static str {
        self.name
    }

    fn area(&self) -> Option<Area> {
        self.projection.area()
    }

    fn description(&self, _catalog: &Catalog, _grants: &Grants) -> String {
        self.projection.description().to_owned()
    }

    fn parameters(&self) -> Json {
        self.projection.parameters()
    }

    async fn call(&self, ctx: &ToolContext<'_>, grants: &Grants, args: &Json) -> Result<Json> {
        // The caller, the endpoint's own `AuthRequirement`, and the grant the
        // tag declared — all three, before anything is dispatched.
        check_caller(&self.projection, ctx, grants)?;
        let call = self.projection.split(args)?;
        let handler = resolve(&self.handlers, self.projection.endpoint())?;
        let outcome = handler(HandlerCtx {
            path_params: call.path_params,
            query: call.request.query,
            body: call.request.body,
            // `check_caller` has just required the admin role and the
            // endpoint's own requirement: this tool layer vouches for it.
            who: Caller::Admin(Admin::delegated(ctx.user.cloned(), "mcp endpoint tool")),
            // A projected tool never carries bytes: the endpoints that do are
            // tier 3, and a JSON arguments object has no shape for them.
            raw_body: None,
            raw_file: None,
            analytics_app: None,
            client_ip: None,
            // An MCP call is a coding agent's, not a browser's: there is no
            // `Accept-Language` and no cookie to negotiate from, so it is served
            // in the installation's default language (§16.1).
            locale: sc_i18n::active().default_locale().clone(),
        })
        .await;
        match (outcome, self.projection.is_a_build()) {
            (Ok(response), false) => Ok(response.body),
            (Ok(response), true) => Ok(with_diagnostics(response.body)),
            (Err(e), false) => Err(e),
            // A build that did not compile is the result, not the refusal
            // (§13.6): the endpoint reports it as an error because a screen
            // wants a red box, and a model wants the lines to fix.
            (Err(e), true) => Ok(build_failure(&e)),
        }
    }
}

/// A successful build, with the diagnostics its log names added.
///
/// Kept on success too, because that is where a bundler puts its **warnings** —
/// a model told only "built" would never see them — and because a shape that
/// changes between success and failure is one the model has to learn twice.
fn with_diagnostics(mut body: Json) -> Json {
    let log = body
        .get("log")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(object) = body.as_object_mut() {
        object.insert("diagnostics".to_owned(), json!(build_diagnostics(&log)));
    }
    body
}

/// A failed build as the result the model reads: the same three keys a
/// successful one has, so there is one shape rather than two.
fn build_failure(e: &Error) -> Json {
    // The bundler's own output *is* the error message here — `build_and_mount`
    // carries it through §16 — so it is both the log and what the diagnostics
    // are parsed out of.
    let log = e.to_string();
    json!({
        "built": false,
        "log": log,
        "diagnostics": build_diagnostics(&log),
    })
}

/// The code behind a tagged endpoint, or the configuration error that says this
/// process has none.
fn resolve(handlers: &HandlerRegistry, endpoint: &Endpoint) -> Result<crate::handler::HandlerFn> {
    let HandlerRef::Named(name) = &endpoint.handler else {
        return Err(Error::config(format!(
            "`{}` is not served by a built-in handler in this process",
            endpoint.name
        )));
    };
    handlers.get(name).cloned().ok_or_else(|| {
        Error::config(format!(
            "`{}` is offered as a tool but this process registers no handler for it",
            endpoint.name
        ))
    })
}

// --- the wire ---------------------------------------------------------------

/// The bearer credential this request presents, if it presents one.
///
/// A cookie is not consulted, here or anywhere on this route.
/// The admin operations, offered to the administrative tools through the
/// catalog (see [`sc_catalog::AdminHost`]): how `create_application` — whether
/// the chat copilot or an MCP client called it — runs the same handler the
/// admin's Create button does. Each method calls that handler's function, not
/// an endpoint looked up by name.
///
/// Holds the catalog and the mount registry **weakly**: the catalog outlives
/// every router, and a strong handle here would be a cycle through the
/// services' own clones of the catalog.
pub(crate) struct AdminHandlers {
    catalog: std::sync::Weak<Catalog>,
    apps: std::sync::Weak<crate::apps::AppMounts>,
}

impl AdminHandlers {
    /// Install the operations of the server around `apps` on `catalog`.
    pub(crate) fn install(
        catalog: &Arc<Catalog>,
        apps: &Arc<crate::apps::AppMounts>,
    ) -> Result<()> {
        catalog.set_admin_host(Arc::new(AdminHandlers {
            catalog: Arc::downgrade(catalog),
            apps: Arc::downgrade(apps),
        }))
    }

    /// The handlers' state and a request as `user`, with `params` bound — what
    /// the router would hand the handler after the admin check passed.
    async fn request(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        params: &[(&str, String)],
    ) -> Result<(HandlerState, HandlerCtx<Admin>)> {
        let catalog = self
            .catalog
            .upgrade()
            .ok_or_else(|| Error::config("the server's catalog has been dropped"))?;
        let apps = self.apps.upgrade().ok_or_else(|| {
            Error::config("the server that installed the admin handlers has stopped")
        })?;
        // The proof says an administrator at the console asked; the user it
        // names is checked again here, as the router's admin check would,
        // before a handler runs as them (security review 2026-11 A4): a demoted
        // or disabled account, or one that is gone, is refused.
        let user = match admin.user_id() {
            Some(id) => {
                let user = sc_auth::load_user(&catalog, id).await?.ok_or_else(|| {
                    Error::auth("the administrator this operation was asked for no longer exists")
                })?;
                if !user.is_admin() || user.is_disabled() {
                    return Err(Error::auth(
                        "the user this operation was asked for is not an enabled administrator",
                    ));
                }
                Some(user)
            }
            None => None,
        };
        let ctx = HandlerCtx {
            path_params: params
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
            query: Vec::new(),
            body: Json::Null,
            // The admin tools behind `AdminHost` (`sc_app::mcp`) hand the
            // console administrator's proof, re-checked above.
            who: Admin::delegated(user, admin.vouched_by()),
            raw_body: None,
            raw_file: None,
            analytics_app: None,
            client_ip: None,
            locale: sc_i18n::active().default_locale().clone(),
        };
        Ok((HandlerState { catalog, apps }, ctx))
    }
}

/// The body of a handler's answer.
fn answer(response: Result<crate::handler::HandlerResponse>) -> Result<Json> {
    Ok(response?.body)
}

#[async_trait::async_trait]
impl sc_catalog::AdminHost for AdminHandlers {
    async fn backend_operation(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        op: sc_catalog::BackendOperation,
    ) -> Result<Json> {
        let (state, ctx) = self
            .request(
                admin,
                &[("backend", op.backend), ("operation", op.operation)],
            )
            .await?;
        let body = json!({ "name": op.name, "config": op.config, "input": {} });
        answer(handlers::file_stores::backend_operation(state, ctx, body).await)
    }

    async fn create_file_store(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        store: sc_catalog::NewFileStore,
    ) -> Result<Json> {
        let (state, ctx) = self.request(admin, &[]).await?;
        let body = json!({
            "name": store.name,
            "backend": store.backend,
            "description": store.description,
            "config": store.config,
        });
        answer(handlers::file_stores::create_file_store(state, ctx, body).await)
    }

    async fn create_application(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        application: Json,
    ) -> Result<Json> {
        let (state, ctx) = self.request(admin, &[]).await?;
        answer(handlers::applications::create_application(state, ctx, application).await)
    }

    async fn list_applications(&self, admin: &sc_catalog::ConsoleAdmin) -> Result<Vec<Json>> {
        let (state, ctx) = self.request(admin, &[]).await?;
        match answer(handlers::applications::list_all_applications(state, ctx, Json::Null).await)? {
            Json::Array(apps) => Ok(apps),
            other => Err(Error::msg(format!(
                "listing the applications answered {other} rather than a list"
            ))),
        }
    }

    async fn update_application(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        id: uuid::Uuid,
        application: Json,
    ) -> Result<Json> {
        let (state, ctx) = self.request(admin, &[("id", id.to_string())]).await?;
        answer(handlers::applications::update_application(state, ctx, application).await)
    }

    async fn build_application(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        id: uuid::Uuid,
    ) -> Result<Json> {
        let (state, ctx) = self.request(admin, &[("id", id.to_string())]).await?;
        answer(handlers::applications::build_application(state, ctx, Json::Null).await)
    }

    async fn translations(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        of: sc_catalog::TranslationsOf,
    ) -> Result<Json> {
        match of {
            sc_catalog::TranslationsOf::Application(id) => {
                let (state, ctx) = self.request(admin, &[("id", id.to_string())]).await?;
                answer(handlers::translations::get_translations(state, ctx, Json::Null).await)
            }
            sc_catalog::TranslationsOf::Instance => {
                let (state, ctx) = self.request(admin, &[]).await?;
                answer(
                    handlers::translations::get_instance_translations(state, ctx, Json::Null).await,
                )
            }
        }
    }

    async fn save_translations(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        of: sc_catalog::TranslationsOf,
        locale: String,
        messages: serde_json::Map<String, Json>,
    ) -> Result<Json> {
        let body = json!({ "messages": messages });
        match of {
            sc_catalog::TranslationsOf::Application(id) => {
                let (state, ctx) = self
                    .request(admin, &[("id", id.to_string()), ("locale", locale)])
                    .await?;
                answer(handlers::translations::save_translations(state, ctx, body).await)
            }
            sc_catalog::TranslationsOf::Instance => {
                let (state, ctx) = self.request(admin, &[("locale", locale)]).await?;
                answer(handlers::translations::save_instance_translations(state, ctx, body).await)
            }
        }
    }

    async fn save_stream(&self, admin: &sc_catalog::ConsoleAdmin, stream: Json) -> Result<Json> {
        let (state, ctx) = self.request(admin, &[]).await?;
        answer(handlers::streams::save_stream(state, ctx, stream).await)
    }

    async fn delete_stream(
        &self,
        admin: &sc_catalog::ConsoleAdmin,
        id: uuid::Uuid,
    ) -> Result<Json> {
        let (state, ctx) = self.request(admin, &[("id", id.to_string())]).await?;
        answer(handlers::streams::delete_stream(state, ctx, Json::Null).await)
    }
}

/// Whether the peer is on this machine. An unknown peer is not.
pub(crate) fn is_loopback(peer: Option<ConnectInfo<SocketAddr>>) -> bool {
    peer.is_some_and(|ConnectInfo(addr)| addr.ip().is_loopback())
}

/// The answer a switched-off server gives, and the one a server without a
/// catalog gives: indistinguishable, on purpose.
fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        axum::Json(json!({ "error": "not found" })),
    )
        .into_response()
}

/// A transport-level refusal: the request never became a JSON-RPC call.
fn refused(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        axum::Json(json!({ "error": message })),
    )
        .into_response()
}

/// A JSON-RPC success.
fn json_rpc_result(id: &Json, result: Json) -> Response {
    axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

/// A JSON-RPC error — reserved for what is wrong with the *call* (module docs).
fn json_rpc_error(status: StatusCode, id: Json, code: i64, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message.into() },
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal's steps are the admin's, whichever terminal wrote them; a
    /// token's are the token's, across its sessions.
    #[test]
    fn a_checklist_author_outlives_the_session_that_wrote_it() {
        let admin = uuid::Uuid::new_v4();
        let mut terminal = sc_types::Attrs::new();
        terminal.insert(TERMINAL_MARK.to_owned(), Json::Bool(true));
        let first = author_of(&terminal, uuid::Uuid::new_v4(), admin);
        let second = author_of(&terminal, uuid::Uuid::new_v4(), admin);
        assert_eq!(first, second);
        assert_eq!(first, format!("mcp:admin:{admin}"));

        let token = uuid::Uuid::new_v4();
        assert_eq!(
            author_of(&sc_types::Attrs::new(), token, admin),
            format!("mcp:{token}")
        );
        // A stored token's grants are only the known flags: it cannot claim
        // to be a terminal.
        let minted = sc_api::mcp::token_flags_from_submitted(&terminal);
        assert!(!minted.contains_key(TERMINAL_MARK));
    }

    #[test]
    fn the_audit_line_masks_a_credential_in_a_tool_calls_arguments() {
        let shown = redact_for_log(&serde_json::json!({
            "name": "OpenAI",
            "backend": "openai_responses",
            "config": { "api_key": "sk-live-123", "base_url": "https://api.openai.com/v1" },
            "users": [{ "password": "hunter2", "email": "a@b.c" }],
        }));
        let text = shown.to_string();
        assert!(
            !text.contains("sk-live-123") && !text.contains("hunter2"),
            "{text}"
        );
        assert_eq!(shown["config"]["base_url"], "https://api.openai.com/v1");
        assert_eq!(shown["users"][0]["email"], "a@b.c");
        assert_eq!(shown["name"], "OpenAI");
    }

    #[test]
    fn an_unknown_peer_is_treated_as_remote() {
        // The safer answer: the loopback switch is on by default, and a peer
        // nobody can name must not pass a check about where it is.
        assert!(!is_loopback(None));
        assert!(is_loopback(Some(ConnectInfo(
            "127.0.0.1:9000".parse().unwrap()
        ))));
        assert!(is_loopback(Some(ConnectInfo(
            "[::1]:9000".parse().unwrap()
        ))));
        assert!(!is_loopback(Some(ConnectInfo(
            "203.0.113.7:9000".parse().unwrap()
        ))));
    }

    #[test]
    fn a_failed_tool_is_a_result_the_model_reads_not_a_transport_error() {
        let refusal = tool_result(Err(Error::invalid(
            "not permitted to drop a table; the whole batch was refused",
        )));
        assert_eq!(refusal["isError"], json!(true));
        let text = refusal["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("not permitted to drop a table"), "{text}");

        let ok = tool_result(Ok(json!({ "tables": ["tasks"] })));
        assert_eq!(ok["isError"], json!(false));
        assert_eq!(ok["structuredContent"], json!({ "tables": ["tasks"] }));
        assert!(ok["content"][0]["text"].as_str().unwrap().contains("tasks"));

        // A tool that answers a **list** — which every `list…` tool here does —
        // carries no `structuredContent` at all rather than a null one. A client
        // that validates the field against the object it is defined to be reads
        // a null as a malformed result and fails the call.
        let list = tool_result(Ok(json!([{ "name": "copilot" }])));
        assert_eq!(list["isError"], json!(false));
        assert!(list.get("structuredContent").is_none(), "{list}");
        assert!(
            list["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("copilot"),
            "{list}"
        );
    }

    #[test]
    fn a_client_asking_for_another_revision_is_answered_with_this_ones() {
        let response = initialize(
            &json!(1),
            &json!({ "protocolVersion": "2999-01-01" }),
            false,
        );
        assert_eq!(response.status(), StatusCode::OK);
        // The body is checked in the integration suite, which can read it; what
        // is asserted here is that the constant is the only revision named.
        assert_eq!(MCP_PROTOCOL_VERSION, "2025-06-18");
    }

    #[test]
    fn a_build_that_did_not_compile_is_a_result_with_the_lines_to_fix() {
        // The decision `build_application` already made, kept here: a model told
        // only "the build failed" cannot fix anything, so the tools' own output
        // travels whole and the diagnostics are indexed out of it.
        let failed = build_failure(&Error::config(
            "build command `npm run build` failed in /srv/web with exit status: 2\n\
             src/App.tsx(12,5): error TS2322: Type 'number' is not assignable to type 'string'.",
        ));
        assert_eq!(failed["built"], json!(false));
        assert!(
            failed["log"]
                .as_str()
                .unwrap_or_default()
                .contains("TS2322"),
            "{failed}"
        );
        assert_eq!(failed["diagnostics"][0]["file"], json!("src/App.tsx"));
        assert_eq!(failed["diagnostics"][0]["line"], json!(12));

        // And a build that succeeded keeps the endpoint's own body, with the
        // same `diagnostics` key — where a bundler's warnings live. One shape,
        // not two for the model to learn.
        let ok = with_diagnostics(json!({
            "built": true,
            "git_repo": false,
            "log": "src/App.tsx(3,1): warning TS6133: 'x' is declared but never read.",
        }));
        assert_eq!(ok["built"], json!(true));
        assert_eq!(ok["git_repo"], json!(false));
        assert_eq!(ok["diagnostics"][0]["line"], json!(3));
    }
}
