//! `view_app` for the IDE terminal: Claude Code looking at the application it
//! is working on (design §12.1, "Seeing the application").
//!
//! The built-in coding agent has had this since TODO §7b
//! (`sc_agent_builtins`' `view_app`). This is the same tool over the same
//! browser ([`BrowserDriver`]), offered over MCP to an open terminal. It is
//! what lets Claude Code look at a page behind the sign-in: the terminal's
//! environment has no database credentials, on purpose, so `feldspar auth
//! token` cannot work there, and the project has no browser of its own.
//!
//! - **It shows the live mount**, or with `preview: true` the terminal's own
//!   preview ([`crate::terminal_tools`]), signed in as the admin who opened the
//!   terminal, as a check user (`user`), or signed out when the call asks.
//!   `buildApplication` is what puts a change on the live mount.
//! - **Only a check user**, never any account: the ones an administrator set
//!   aside for signing in without a password (`sc_auth::check_users`), so that
//!   what a page does is not recorded as a real person's doing. Claude Code is
//!   told which there are, and cannot make one here.
//! - **Terminals only.** The administration MCP surface has deliberately no
//!   tool that reads rows, and a page shows rows; a click can write them. A
//!   terminal already runs commands as the server's own user, so this gives it
//!   nothing it did not have. An API token would gain something, so it is not
//!   offered the tool.
//! - **One page per terminal**, in a browser context of its own, unless a call
//!   names a `session`: each name has a page and a sign-in of its own, so two
//!   people with one page open can be tried out. A context is closed when the
//!   terminal ends, when its session turns to another application, and after
//!   [`IDLE`] without a call: the server allows only a
//!   few contexts at once (`--browser-contexts`), a terminal stays open for
//!   hours, and agents and checklists need them too.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use sc_agent::{BrowserDriver, BrowserRequest, BrowserTarget};
use sc_agent_builtins::{
    view_app_action, view_app_parameters, view_app_report_text, view_app_title, view_app_within,
};
use sc_auth::{ApiCaller, User};
use sc_catalog::Catalog;
use sc_error::{Error, ErrorKind, Result};
use sc_llm::ToolSpec;
use serde_json::{Value as Json, json};
use uuid::Uuid;

use crate::router::AppState;
use crate::terminal::SessionGrant;
use crate::terminal_tools::{self, ARG_PREVIEW};

/// The tool's name.
pub(crate) const TOOL_VIEW_APP: &str = "view_app";

/// How long one call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a page is kept open without a call.
const IDLE: Duration = Duration::from_secs(5 * 60);

/// How many pages one terminal may have open at once, which leaves a context
/// of the default [six](crate::config::DEFAULT_BROWSER_CONTEXTS) to everybody
/// else.
const MAX_SESSIONS: usize = 5;

/// The session of a call that names none.
const DEFAULT_SESSION: &str = "";

/// What a terminal's Claude Code is told about building and looking at an
/// application, in its system prompt and at the MCP handshake.
pub(crate) const SEEING_THE_APP: &str = "You are running in the terminal of this Feldspar \
server's own IDE, connected to it by the `feldspar` MCP tools. The server serves an application \
as it was last built through it, and saving a file builds nothing: until you call \
`buildApplication`, the user sees none of your changes to the source. So whenever you have \
changed an application's source files, however small the change, finish with a \
`buildApplication` that succeeds before you say the work is done; if you cannot get it to build, \
say so. `npm run build` in the shell does not replace it: that writes `dist/`, but the server \
goes on serving the previous build. To see and test an application after changing its source: \
(1) `preview_application` builds it and serves the result to this terminal \
only, or returns the compiler's diagnostics; (2) `view_app` with `preview: true` opens it in the \
server's headless browser, signed in as the admin you work for, and returns the page as text, \
console errors, failed requests, and screenshots, and `call_api` sends one request and shows the \
answer; (3) `run_checklists` with `preview: true` runs the application's checklists on it; (4) \
`buildApplication` (its id is in `describe_applications`) publishes it. A preview holds back only \
the built pages: rows, schema, triggers and queries are the live ones. Where a project's `AGENTS.md` or \
`src/feldspar/README.md` says to use `pkill -HUP feldspar`, `feldspar auth token` or Playwright \
for this, use these tools instead. `feldspar` commands that open the database do not work \
here: this session is deliberately given no database credentials, so do not look for them. \
Instructions that mention a `check` tool mean `preview_application`. The schema and the API are \
yours to change with the MCP tools.";

/// The pages a terminal has open, by session.
///
/// Locked for the length of a call, so calls sent at once take turns.
#[derive(Default)]
pub(crate) struct TerminalBrowser(tokio::sync::Mutex<HashMap<String, OpenPage>>);

impl std::fmt::Debug for TerminalBrowser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TerminalBrowser")
    }
}

/// One browser context, closed when this value goes.
struct OpenPage {
    driver: Arc<dyn BrowserDriver>,
    context: Uuid,
    /// The application it shows: a context shows only one.
    subdomain: String,
    /// The label of the preview it shows, `None` for the live application.
    preview: Option<String>,
    last_used: Instant,
}

impl Drop for OpenPage {
    fn drop(&mut self) {
        self.driver.close(self.context);
    }
}

impl TerminalBrowser {
    /// Close the page with this `context` once it has gone unused for `idle`.
    /// Started once, when the page is opened, so a call that fails or is
    /// abandoned halfway cannot leave a page nothing will close.
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: a timer that closes a browser context; it writes no rows for the caller, so there is no task scope to carry"
    )]
    fn close_when_idle(self: &Arc<Self>, context: Uuid, idle: Duration) {
        // Weak: the timer must not keep the page of a closed terminal open.
        let browser = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut wait = idle;
            loop {
                tokio::time::sleep(wait).await;
                let Some(browser) = browser.upgrade() else {
                    return;
                };
                let mut open = browser.0.lock().await;
                let Some((session, page)) = open.iter().find(|(_, page)| page.context == context)
                else {
                    return;
                };
                let unused = page.last_used.elapsed();
                if unused >= idle {
                    let session = session.clone();
                    open.remove(&session);
                    return;
                }
                wait = idle - unused;
            }
        });
    }
}

/// The tool, as `tools/list` shows it.
pub(crate) fn spec() -> ToolSpec {
    let mut parameters = view_app_parameters(true, true);
    parameters["properties"]["application"] = json!({
        "type": "string",
        "description": "The application's subdomain (describe_applications lists them)",
    });
    parameters["properties"]["session"] = json!({
        "type": "string",
        "description": "A name, e.g. a or b: a page and sign-in of its own, beside the others",
    });
    parameters["properties"]["user"] = json!({
        "type": "string",
        "description": "Look as this check user, for this call: an email, or a role's name",
    });
    parameters["properties"][ARG_PREVIEW] = terminal_tools::preview_parameter();
    parameters["required"] = json!(["application", "action"]);
    ToolSpec::new(
        TOOL_VIEW_APP,
        "Look at an application in the server's headless browser, one action per call, signed in \
         as the admin you are working for. It shows what is being served now; \
         to see a change to the source, run `preview_application` first and pass `preview: true` \
         on every call. Start with `goto` and a path. \
         Each result has the URL, the HTTP status, an accessibility snapshot of the page whose \
         interactive elements carry refs (`@e12`) for the next action, and any console errors \
         and failed requests since the last call; `screenshot` returns an image. An action can \
         also name its element by what it says (`element: button \"Save\"`), which needs no \
         snapshot first. Pass within: main to get only that part of a long page. Pass \
         signed_out: true, on every call that needs it, to look as a visitor who is not signed \
         in. The data is live: click and fill on a form write real rows. `fill` replaces a \
         field's value; `type` presses the keys of a text one by one where the caret is, `press` \
         takes chords (Control+z), `paste` pastes a text and `drag` drags one element `to` \
         another. To see what a second person with the same page open sees, give the calls a \
         `session` name: each of up to 3 names is an independent page. To see what a role other \
         than yours sees, pass `user`, on every call that needs it: a check user's email, or a \
         role's name for that role's check user (accounts an administrator set aside for \
         testing; a wrong name answers with the ones there are). A call without `user` is you, the \
         admin, again, in the same `session` too. A page is closed after five minutes without a call, and the next call \
         opens a new one.",
        parameters,
    )
}

/// The browser, or why there is none, for the person to act on.
fn driver(state: &AppState) -> Result<Arc<dyn BrowserDriver>> {
    let agents = state.apps.agents();
    if let Some(driver) = agents.and_then(|a| a.view_services().browser()) {
        return Ok(Arc::clone(driver));
    }
    let reason = agents
        .and_then(|a| a.registry().host().browser.clone().err())
        .unwrap_or_else(|| {
            "this server has no base domain, or was started without its browser".to_owned()
        });
    Err(Error::config(format!(
        "view_app needs a headless Chromium on the server, and there is none: {reason}. Tell the \
         user: they can install Chromium on the server (or name one with `browser` in \
         feldspar.toml) and restart it. Until then, `buildApplication` still says whether the \
         application compiles."
    )))
}

/// The argument `key`, a name, or `None` when it is left out or blank.
pub(crate) fn name<'a>(arguments: &'a Json, key: &str) -> Result<Option<&'a str>> {
    match arguments.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(name)) => Ok(Some(name.trim()).filter(|n| !n.is_empty())),
        Some(other) => Err(Error::invalid(format!(
            "`{key}` should be a name, got {other}"
        ))),
    }
}

fn email(user: &User) -> &str {
    user.get(sc_auth::COL_EMAIL)
        .and_then(sc_query::Value::as_text)
        .unwrap_or_default()
}

/// The check user `asked` names: by email, or the first by email of the role
/// it names.
pub(crate) async fn check_user(catalog: &Catalog, asked: &str) -> Result<User> {
    let users = sc_auth::check_users(catalog).await?;
    let roles = sc_auth::list_roles(catalog).await?;
    let role = |user: &User| {
        let known = roles.iter().find(|r| r.role == user.role());
        known.map_or_else(|| user.role().to_string(), |r| r.name.clone())
    };
    let same = |name: &str| name.eq_ignore_ascii_case(asked);
    let found = users
        .iter()
        .find(|user| same(email(user)))
        .or_else(|| users.iter().find(|user| same(&role(user))));
    if let Some(user) = found {
        return Ok(user.clone());
    }
    let there: Vec<String> = users
        .iter()
        .map(|user| format!("{} (role {})", email(user), role(user)))
        .collect();
    Err(Error::invalid(format!(
        "there is no check user `{asked}`, by email or by role. {}. An administrator makes one on \
         the Users screen: a user of the role, then \"Make check user\" in the \"⋯\" menu of its \
         row. Ask them to; do not change the users table yourself.",
        match there.is_empty() {
            true => "This server has none".to_owned(),
            false => format!("There are: {}", there.join(", ")),
        }
    )))
}

/// Perform one action and answer it as an MCP tool result: the report as text,
/// and a screenshot as an image beside it.
pub(crate) async fn call(
    state: &AppState,
    catalog: &Arc<Catalog>,
    caller: &ApiCaller,
    grant: &SessionGrant,
    arguments: &Json,
) -> Result<Json> {
    let action = view_app_action(arguments, CALL_TIMEOUT)?;
    let within = view_app_within(arguments)?;
    let app = terminal_tools::application(catalog, TOOL_VIEW_APP, arguments).await?;
    let subdomain = app.subdomain.as_str();
    let driver = driver(state)?;
    let target = match terminal_tools::preview_of(state, grant, arguments, subdomain)? {
        Some(preview) => BrowserTarget::preview(subdomain, preview),
        None => BrowserTarget::live(subdomain),
    };
    let preview = target.preview.as_ref().map(|p| p.label.clone());
    let signed_out = arguments
        .get("signed_out")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let session = name(arguments, "session")?.unwrap_or(DEFAULT_SESSION);
    let check_user = match name(arguments, "user")? {
        Some(_) if signed_out => {
            return Err(Error::invalid(
                "`user` and `signed_out` cannot both be given: one signs in and the other does not",
            ));
        }
        Some(asked) => Some(check_user(catalog, asked).await?),
        None => None,
    };
    let mut title = view_app_title(&action, signed_out);
    if let Some(user) = &check_user {
        title.push_str(&format!(" (as {})", email(user)));
    }
    if preview.is_some() {
        title.push_str(" (preview)");
    }
    if session != DEFAULT_SESSION {
        title.push_str(&format!(" [session {session}]"));
    }
    // The title and never the arguments: `fill`'s text may be a password.
    sc_log::log_info!("MCP [{}] {title} on {subdomain}", caller.token.label);

    let mut open = grant.browser.0.lock().await;
    if open
        .get(session)
        .is_some_and(|page| page.subdomain != subdomain || page.preview != preview)
    {
        open.remove(session);
    }
    if !open.contains_key(session) && open.len() >= MAX_SESSIONS {
        let mut names: Vec<String> = open.keys().map(|name| format!("{name:?}")).collect();
        names.sort();
        return Err(Error::invalid(format!(
            "this terminal has {MAX_SESSIONS} pages open already (sessions {}); use one of \
             them, or wait until one closes, five minutes after its last call",
            names.join(", ")
        )));
    }
    let page = open.entry(session.to_owned()).or_insert_with(|| {
        let context = Uuid::new_v4();
        grant.browser.close_when_idle(context, IDLE);
        OpenPage {
            driver,
            context,
            subdomain: subdomain.to_owned(),
            preview,
            last_used: Instant::now(),
        }
    });
    page.last_used = Instant::now();
    let outcome = page
        .driver
        .act(BrowserRequest {
            context: page.context,
            target: &target,
            user: match &check_user {
                Some(user) => Some(user),
                None => (!signed_out).then_some(&caller.user),
            },
            action,
            within: within.as_ref(),
            timeout: CALL_TIMEOUT,
        })
        .await;
    page.last_used = Instant::now();
    let report = match outcome {
        Ok(report) => report,
        Err(e) => {
            // The browser itself failed, rather than the action: a page of a
            // browser that died would fail every later call too.
            if e.kind() == ErrorKind::System {
                open.remove(session);
            }
            return Err(e);
        }
    };

    let mut content = vec![json!({
        "type": "text",
        "text": view_app_report_text(&title, None, &report),
    })];
    if let Some(shot) = &report.screenshot {
        content.push(json!({
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(shot),
            "mimeType": "image/jpeg",
        }));
    }
    Ok(json!({ "content": content, "isError": false }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Mutex;

    use sc_agent::BrowserReport;

    use super::*;

    #[derive(Default)]
    struct Closed(Mutex<Vec<Uuid>>);

    #[async_trait::async_trait]
    impl BrowserDriver for Closed {
        async fn act(&self, _: BrowserRequest<'_>) -> Result<BrowserReport> {
            Ok(BrowserReport::default())
        }

        fn close(&self, context: Uuid) {
            self.0.lock().unwrap().push(context);
        }
    }

    /// An unused page gives its context back while the terminal stays open, and
    /// one in use keeps it.
    #[tokio::test]
    async fn an_idle_page_is_closed_and_a_used_one_is_not() {
        let idle = Duration::from_millis(400);
        let driver = Arc::new(Closed::default());
        let browser = Arc::new(TerminalBrowser::default());
        let context = Uuid::new_v4();
        let page = OpenPage {
            driver: driver.clone(),
            context,
            subdomain: "site".to_owned(),
            preview: None,
            last_used: Instant::now(),
        };
        browser.0.lock().await.insert("a".to_owned(), page);
        browser.close_when_idle(context, idle);
        tokio::time::sleep(idle / 2).await;
        let used = Instant::now();
        browser.0.lock().await.get_mut("a").unwrap().last_used = used;
        tokio::time::sleep(idle * 3 / 4).await;
        assert!(driver.0.lock().unwrap().is_empty(), "closed while in use");
        tokio::time::sleep(idle * 2).await;
        assert_eq!(*driver.0.lock().unwrap(), [context]);
        assert!(browser.0.lock().await.is_empty());
    }

    #[test]
    fn the_tool_names_its_application_and_every_action() {
        let spec = spec();
        assert_eq!(
            spec.parameters["required"],
            json!(["application", "action"])
        );
        let actions = spec.parameters["properties"]["action"]["enum"].to_string();
        for action in [
            "goto",
            "click",
            "fill",
            "select",
            "type",
            "paste",
            "drag",
            "screenshot",
        ] {
            assert!(actions.contains(action), "{actions}");
        }
    }
}
