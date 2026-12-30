//! `view_app` — look at the application the run built, in a headless browser
//! (TODO §7b, 6b.9).
//!
//! A green `check` mounts the build as the run's **preview** (see
//! [`super::check`]). This tool opens that preview in the server's headless
//! Chromium, in a browser context of the run's own, **as the run's caller**: the
//! person chatting, or for a run nobody is present for, the account the
//! [`CFG_VIEW_APP_USER`] setting names.
//!
//! **A run that has built nothing yet looks at the live build.** Its first call
//! mounts the preview from what the application's last build left on disk —
//! what the live mount is serving — so an agent can see the page it was asked
//! about *before* changing it, which is where most visual work starts. The
//! result says so, and a later green `check` re-mounts the same preview with
//! the run's own build.
//!
//! One action per call, over one page:
//!
//! - `goto(path)`, `click(ref)`, `fill(ref, text)`, `select(ref, option)`,
//!   `press(key, ref?)`, `type(text, ref?)`, `paste(text, ref?)`,
//!   `drag(ref, to)`, `wait_for(text | ref, timeout)` and `snapshot()` —
//!   where a `ref` goes, an `element` locator does too — each answered with a
//!   compact **accessibility snapshot** whose interactive elements carry refs
//!   (`@e12`) for the next call. It is text, a few hundred tokens a page, and
//!   works for any model.
//! - `screenshot(full_page?)`, a JPEG attached to the result, offered only when
//!   the model has `vision`.
//!
//! In a `plan` run only the looking actions are offered — `goto`, `wait_for`,
//! `snapshot` and `screenshot` — because a plan is written from what is there,
//! and the others change it.
//!
//! Any call may pass `signed_out`, and looks as a visitor who is not signed
//! in: the browser context drops its session for that call (and a later call
//! without it signs back in). It needs no user, so a triggered run with no
//! [`CFG_VIEW_APP_USER`] can still look at the public pages.
//!
//! Every result also carries the URL, the last document's HTTP status, and the
//! console errors and failed requests since the previous call.
//!
//! **Its data is the live data.** The preview talks to the application's real
//! tables as the caller, so `click` and `fill` on a form write real rows. The
//! description says so.

use std::time::Duration;

use sc_agent::{
    BrowserAction, BrowserReport, BrowserRequest, Element, Elidable, HostCapabilities, Locator,
    PreviewInfo, RunMode, TraitCheck, TraitContext,
};
use sc_auth::User;
use sc_error::{Error, Result};
use sc_llm::{ImagePart, ToolSpec};
use sc_types::{Attrs, BasicType, FormField};
use serde_json::{Value as Json, json};

use super::check::{checked_application, configured_application};
use super::{CFG_MAY_VIEW_APP, may};
use crate::files::{FileScope, config_count};
use crate::table::config_str;

/// The user a run with no caller (one a trigger started) looks at the
/// application as, by email.
pub const CFG_VIEW_APP_USER: &str = "view_app_user";

/// How long one `view_app` call may take, in seconds.
pub const CFG_VIEW_APP_TIMEOUT: &str = "view_app_timeout";

/// [`CFG_VIEW_APP_TIMEOUT`] when the admin sets none.
pub const DEFAULT_VIEW_APP_TIMEOUT: u64 = 30;

/// The tool one configured scope offers.
pub fn tool_name(scope: &FileScope) -> String {
    format!("view_app_{}", scope.slug())
}

/// The settings, after `check`'s.
pub fn config_fields() -> Vec<FormField> {
    vec![
        FormField::new(CFG_MAY_VIEW_APP, BasicType::Bool)
            .label(
                "May look at the application's preview in a headless browser, as the person \
                 chatting (offered only with the application setting and a browser on the server)",
            )
            .default_value(true),
        FormField::new(CFG_VIEW_APP_USER, BasicType::Text).label(
            "User a triggered run looks at the application as (email; a low-privilege account)",
        ),
        FormField::new(CFG_VIEW_APP_TIMEOUT, BasicType::Int)
            .label("view_app timeout per action (seconds)")
            .default_value(DEFAULT_VIEW_APP_TIMEOUT as i64),
    ]
}

/// Whether the tool is offered: the grant is on, there is an application to look
/// at, and the server has a browser. The last two are not refused on save,
/// because the grant is on by default and an agent without an application, or on
/// a server without a browser, has to save all the same; the tool appears once
/// both are there. `host` is `None` where the tools are listed for no host in
/// particular.
pub fn offered(config: &Attrs, host: Option<&HostCapabilities>) -> bool {
    may(config, CFG_MAY_VIEW_APP)
        && configured_application(config).is_some()
        && host.is_none_or(|host| host.browser.is_ok())
}

/// The user must exist.
pub async fn validate(check: &TraitCheck<'_>) -> Result<()> {
    config_count(check.config, CFG_VIEW_APP_TIMEOUT, DEFAULT_VIEW_APP_TIMEOUT)?;
    let email = config_str(check.config, CFG_VIEW_APP_USER);
    if !email.is_empty()
        && sc_auth::load_user_by_email(check.catalog, &email)
            .await?
            .is_none()
    {
        return Err(Error::invalid(format!(
            "`{CFG_VIEW_APP_USER}` names `{email}`, and no user has that email"
        )));
    }
    Ok(())
}

/// The actions that change nothing: all a `plan` run is offered.
const LOOKING: [&str; 3] = ["goto", "wait_for", "snapshot"];

/// The actions that change the page, offered to a run that acts.
const CHANGING: [&str; 7] = ["click", "fill", "select", "press", "type", "paste", "drag"];

/// The tool, with `screenshot` only for a model that takes images, and only
/// the looking actions outside `act`.
pub fn spec(scope: &FileScope, config: &Attrs, vision: bool, mode: RunMode) -> ToolSpec {
    let application = configured_application(config).unwrap_or_default();
    let acts = mode == RunMode::Act;
    ToolSpec::new(
        tool_name(scope),
        format!(
            "Open `{application}` in a headless browser, signed in as the user you are working \
             for, and do one action per call. It shows this run's last green check, or the \
             live build before there is one. Each result has the URL, the HTTP status, an \
             accessibility snapshot of the page whose interactive elements carry refs (`@e12`) \
             for the next action, and any console errors and failed requests since the last \
             call. signed_out: true looks as a visitor who is not signed in; a call without it \
             signs back in and reloads the page.{}{}",
            if acts {
                " The data is live: click and fill on a form write real rows. fill replaces a \
                 value; type presses keys."
            } else {
                " Only looking actions are available here."
            },
            if vision {
                " screenshot returns an image of the page."
            } else {
                ""
            }
        ),
        parameters(vision, acts),
    )
}

/// The tool's arguments, as a JSON schema: `screenshot` and `full_page` only
/// with `vision`, and the actions that change a page only when it `acts`.
///
/// Public because the IDE terminal's MCP `view_app` (design §12.1) takes the
/// same ones.
pub fn parameters(vision: bool, acts: bool) -> Json {
    let mut actions = LOOKING.to_vec();
    if acts {
        actions.splice(1..1, CHANGING);
    }
    if vision {
        actions.push("screenshot");
    }
    let mut properties = json!({
        "action": {"type": "string", "enum": actions},
        "path": {"type": "string", "description": "For goto: the path to open, e.g. /tasks"},
        "ref": {"type": "string", "description": "An @e ref from a snapshot"},
        "element": {"type": "string", "description": "Instead of ref: button \"Save\", label=Email, text=Saved or css=.x"},
        "within": {"type": "string", "description": "Snapshot only this element, e.g. main"},
        "text": {"type": "string", "description": "The text to fill, type, paste or wait for"},
        "timeout": {"type": "integer", "description": "For wait_for: seconds to wait"},
        "signed_out": {"type": "boolean", "description": "Look signed out, for this call"},
    });
    if let Some(map) = properties.as_object_mut() {
        if acts {
            map.insert(
                "key".to_owned(),
                json!({"type": "string", "description": "For press: a key, e.g. Enter or Control+z"}),
            );
            map.insert(
                "to".to_owned(),
                json!({"type": "string", "description": "For drag: the ref or element to drop it on"}),
            );
            map.insert(
                "option".to_owned(),
                json!({"type": "string", "description": "For select: the option's value or text"}),
            );
        }
        if vision {
            map.insert(
                "full_page".to_owned(),
                json!({"type": "boolean", "description": "For screenshot: the whole page"}),
            );
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": ["action"],
        "additionalProperties": false,
    })
}

/// The action the arguments ask for, a wait bounded by `limit`.
pub fn action(args: &Json, limit: Duration) -> Result<BrowserAction> {
    let text = |key: &str| -> Result<String> {
        args.get(key)
            .and_then(Json::as_str)
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::invalid(format!(
                    "`{}` needs `{key}`",
                    args.get("action").and_then(Json::as_str).unwrap_or("?")
                ))
            })
    };
    let optional = |key: &str| {
        args.get(key)
            .and_then(Json::as_str)
            .map(str::to_owned)
            .filter(|s| !s.trim().is_empty())
    };
    let named = || -> Result<Option<Element>> {
        match (optional("ref"), optional("element")) {
            (Some(_), Some(_)) => Err(Error::invalid("give `ref` or `element`, not both")),
            (Some(reference), None) => Ok(Some(Element::Ref(reference))),
            (None, Some(locator)) => Ok(Some(Element::Locator(locator.parse()?))),
            (None, None) => Ok(None),
        }
    };
    let element = || -> Result<Element> {
        named()?.ok_or_else(|| {
            Error::invalid(format!(
                "`{}` needs `ref` (an @e ref from a snapshot) or `element` (e.g. button \"Save\")",
                args.get("action").and_then(Json::as_str).unwrap_or("?")
            ))
        })
    };
    Ok(
        match args
            .get("action")
            .and_then(Json::as_str)
            .unwrap_or("snapshot")
        {
            "goto" => BrowserAction::Goto {
                path: text("path")?,
            },
            "click" => BrowserAction::Click {
                element: element()?,
            },
            "select" => BrowserAction::Select {
                element: element()?,
                // Present but empty is a choice: a placeholder's value is "".
                option: args
                    .get("option")
                    .and_then(Json::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| Error::invalid("`select` needs `option`"))?,
            },
            "fill" => BrowserAction::Fill {
                element: element()?,
                text: args
                    .get("text")
                    .and_then(Json::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            },
            "press" => BrowserAction::Press {
                key: text("key")?,
                element: named()?,
            },
            // Spaces are text too, so `text` is not trimmed here.
            "type" => BrowserAction::Type {
                text: text("text")?,
                element: named()?,
            },
            "paste" => BrowserAction::Paste {
                text: text("text")?,
                element: named()?,
            },
            "drag" => {
                let to = text("to")?;
                BrowserAction::Drag {
                    element: element()?,
                    to: match to.trim().starts_with("@e") {
                        true => Element::Ref(to),
                        false => Element::Locator(to.parse()?),
                    },
                }
            }
            "wait_for" => {
                let (text, element) = (optional("text"), named()?);
                if text.is_none() && element.is_none() {
                    return Err(Error::invalid(
                        "`wait_for` needs `text`, `ref` or `element`",
                    ));
                }
                let seconds = args.get("timeout").and_then(Json::as_u64).unwrap_or(10);
                BrowserAction::WaitFor {
                    text,
                    element,
                    timeout: Duration::from_secs(seconds).min(limit),
                }
            }
            "snapshot" => BrowserAction::Snapshot,
            "screenshot" => BrowserAction::Screenshot {
                full_page: args
                    .get("full_page")
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
            },
            other => {
                return Err(Error::invalid(format!(
                    "`{other}` is not a view_app action; use goto, click, fill, select, press, \
                     type, paste, drag, wait_for or snapshot"
                )));
            }
        },
    )
}

/// The part of the page the arguments ask to see, if they name one.
pub fn within(args: &Json) -> Result<Option<Locator>> {
    args.get("within")
        .and_then(Json::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::parse)
        .transpose()
}

/// The run's preview of `application`, and whether it was mounted just now
/// from the live build because the run had none (see the module notes).
async fn preview(application: &str, ctx: &TraitContext<'_>) -> Result<(PreviewInfo, bool)> {
    let previews = ctx.require_previews()?;
    if let Some(preview) = previews.preview(ctx.run, application) {
        return Ok((preview, false));
    }
    let never_built = |reason: &dyn std::fmt::Display| {
        Error::invalid(format!(
            "no preview of `{application}` is mounted for this run, and its live build cannot \
             be previewed ({reason}): run the check tool, and a green build is mounted as the \
             preview"
        ))
    };
    let (_, source) = checked_application(ctx.catalog, application).await?;
    // An application with nothing to build is previewed as it is served, and
    // the directory is not read.
    let output_dir = match source {
        None => std::path::PathBuf::new(),
        // What is on disk was not necessarily built by the server: below admin
        // it may only be looked at once an admin's build has mounted it as the
        // run's preview, since mounting a server-rendered bundle runs its
        // server entry with admin authority (security review #16).
        Some(_) if !super::is_admin(ctx.caller) => {
            return Err(Error::invalid(format!(
                "no preview of `{application}` is mounted for this run, and its build output \
                 on disk is only previewed for a run whose caller is an administrator: \
                 report that an administrator can build the application"
            )));
        }
        Some(source) => {
            let dir = sc_app::app_output_dir(ctx.catalog, &source).map_err(|e| never_built(&e))?;
            if !dir.is_dir() {
                return Err(never_built(&"it has never been built"));
            }
            dir
        }
    };
    let preview = previews
        .mount_preview(ctx.run, application, &output_dir)
        .await
        .map_err(|e| never_built(&e))?;
    Ok((preview, true))
}

/// Whom the run looks at the application as.
pub(super) async fn viewer(config: &Attrs, ctx: &TraitContext<'_>) -> Result<User> {
    if let Some(user) = ctx.caller.user_ref() {
        return Ok(user.clone());
    }
    // A visitor who is not signed in is somebody: the configured account is
    // for runs nobody is chatting in, and lending it to a visitor would hand
    // them its access (security review #20).
    if ctx.caller.is_anonymous() {
        return Err(Error::invalid(format!(
            "agent `{}` may not use view_app for a visitor who is not signed in: it signs in \
             to the application as a user, and this visitor is none",
            ctx.agent
        )));
    }
    let email = config_str(config, CFG_VIEW_APP_USER);
    if email.is_empty() {
        return Err(Error::invalid(format!(
            "agent `{}` may not use view_app in this run: nobody is chatting, so there is no \
             user to look at the application as, and its `coding` trait has no \
             `{CFG_VIEW_APP_USER}`. Report that an administrator can set it to a \
             low-privilege account.",
            ctx.agent
        )));
    }
    sc_auth::load_user_by_email(ctx.catalog, &email)
        .await?
        .ok_or_else(|| {
            Error::invalid(format!(
                "`{CFG_VIEW_APP_USER}` names `{email}`, and no user has that email"
            ))
        })
}

/// Perform one action and report the page.
pub async fn call(config: &Attrs, args: &Json, ctx: &mut TraitContext<'_>) -> Result<Json> {
    let application = configured_application(config).ok_or_else(|| {
        Error::invalid(format!(
            "view_app needs the `coding` trait's `{}` setting",
            crate::CFG_APPLICATION
        ))
    })?;
    let limit = Duration::from_secs(config_count(
        config,
        CFG_VIEW_APP_TIMEOUT,
        DEFAULT_VIEW_APP_TIMEOUT,
    )?);
    let action = action(args, limit)?;
    let within = within(args)?;
    let looks = matches!(
        action,
        BrowserAction::Goto { .. }
            | BrowserAction::WaitFor { .. }
            | BrowserAction::Snapshot
            | BrowserAction::Screenshot { .. }
    );
    if ctx.mode != RunMode::Act && !looks {
        return Err(Error::invalid(format!(
            "`{}` changes the page, and a `{}` run only looks: use goto, wait_for, snapshot or \
             screenshot",
            action.name(),
            ctx.mode
        )));
    }
    let signed_out = args
        .get("signed_out")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let (preview, live) = preview(&application, ctx).await?;
    let user = if signed_out {
        None
    } else {
        Some(viewer(config, ctx).await?)
    };
    let title = title(&action, signed_out);
    let report = ctx
        .require_browser()?
        .act(BrowserRequest {
            context: ctx.run.0,
            target: &preview.target(ctx.run),
            user: user.as_ref(),
            action,
            within: within.as_ref(),
            timeout: limit,
        })
        .await?;

    let live = live.then(|| {
        format!(
            "this run has no green check yet, so this is the live build of \
             `{application}`; after one, it is the run's own build."
        )
    });
    let out = report_text(&title, live.as_deref(), &report);
    if let Some(shot) = report.screenshot {
        ctx.attach_image(ImagePart::new("image/jpeg", shot));
    }
    Ok(Json::String(out))
}

/// The first line of a result: the action, and what it was done to.
pub fn title(action: &BrowserAction, signed_out: bool) -> String {
    let target = match action {
        BrowserAction::Goto { path } => format!(" {path}"),
        BrowserAction::Click { element } | BrowserAction::Fill { element, .. } => {
            format!(" {element}")
        }
        BrowserAction::Select { element, option } => format!(" {option:?} in {element}"),
        BrowserAction::Press { key, .. } => format!(" {key}"),
        BrowserAction::Drag { element, to } => format!(" {element} to {to}"),
        _ => String::new(),
    };
    format!(
        "view_app {}{target}{}",
        action.name(),
        if signed_out { " (signed out)" } else { "" }
    )
}

/// A page's report as the model reads it. A screenshot is announced here and
/// attached by the caller, whose results carry images in their own way.
pub fn report_text(title: &str, note: Option<&str>, report: &BrowserReport) -> String {
    let mut out = format!("{title}\nurl: {}", report.url);
    if let Some(status) = report.status {
        out.push_str(&format!(" (status {status})"));
    }
    if let Some(note) = note {
        out.push_str(&format!("\nnote: {note}"));
    }
    if let Some(note) = &report.note {
        out.push_str(&format!("\nnote: {note}"));
    }
    for (heading, lines) in [
        ("console errors", &report.console_errors),
        ("failed requests", &report.failed_requests),
    ] {
        if !lines.is_empty() {
            out.push_str(&format!("\n{heading}:"));
            for line in lines {
                out.push_str(&format!("\n- {line}"));
            }
        }
    }
    if let Some(shot) = &report.screenshot {
        out.push_str(&format!(
            "\nscreenshot: attached ({} KB JPEG)",
            shot.len().div_ceil(1024)
        ));
    }
    if let Some(snapshot) = &report.snapshot {
        out.push_str(&format!("\nsnapshot:\n{snapshot}"));
    }
    out
}

/// The action and its target: a repeated look at the same thing is a repeat.
pub fn fingerprint(args: &Json) -> Json {
    let mut out = serde_json::Map::new();
    for key in [
        "action",
        "path",
        "ref",
        "element",
        "within",
        "option",
        "to",
        "key",
        "text",
        "signed_out",
    ] {
        if let Some(value) = args.get(key) {
            out.insert(key.to_owned(), value.clone());
        }
    }
    Json::Object(out)
}

/// An old result, as one line: `[elided snapshot of /tasks: 41 lines]`, and a
/// screenshot as a stub.
pub fn elide(old: &Elidable<'_>) -> String {
    let path = old
        .content
        .lines()
        .find_map(|line| line.strip_prefix("url: "))
        .map(|url| {
            let url = url.split(" (status").next().unwrap_or(url);
            match url.split_once("://") {
                Some((_, rest)) => rest.find('/').map_or("/", |i| &rest[i..]).to_owned(),
                None => url.to_owned(),
            }
        })
        .unwrap_or_else(|| "the page".to_owned());
    if old.images > 0 {
        return format!("[elided screenshot of {path}]");
    }
    match old.content.split_once("\nsnapshot:\n") {
        Some((_, snapshot)) => format!(
            "[elided snapshot of {path}: {} lines]",
            snapshot.lines().count()
        ),
        None => old.default_stub(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_make_one_action() {
        let limit = Duration::from_secs(30);
        assert_eq!(
            action(&json!({"action": "goto", "path": "/tasks"}), limit).unwrap(),
            BrowserAction::Goto {
                path: "/tasks".to_owned()
            }
        );
        assert_eq!(
            action(
                &json!({"action": "wait_for", "text": "Saved", "timeout": 99}),
                limit
            )
            .unwrap(),
            BrowserAction::WaitFor {
                text: Some("Saved".to_owned()),
                element: None,
                timeout: limit,
            }
        );
        assert!(
            action(&json!({"action": "click"}), limit)
                .unwrap_err()
                .to_string()
                .contains("`click` needs `ref`")
        );
        assert!(action(&json!({"action": "wait_for"}), limit).is_err());
        assert_eq!(
            action(
                &json!({"action": "click", "element": "button \"Save\""}),
                limit
            )
            .unwrap(),
            BrowserAction::Click {
                element: Element::Locator("button \"Save\"".parse().unwrap()),
            }
        );
        assert_eq!(
            action(
                &json!({"action": "select", "ref": "@e2", "option": ""}),
                limit
            )
            .unwrap(),
            BrowserAction::Select {
                element: Element::Ref("@e2".to_owned()),
                option: String::new(),
            }
        );
        assert!(action(&json!({"action": "select", "ref": "@e2"}), limit).is_err());
        assert!(
            action(
                &json!({"action": "click", "ref": "@e2", "element": "button"}),
                limit
            )
            .is_err()
        );
        assert!(action(&json!({"action": "scroll"}), limit).is_err());
        assert_eq!(
            action(&json!({"action": "type", "text": " 50\n"}), limit).unwrap(),
            BrowserAction::Type {
                text: " 50\n".to_owned(),
                element: None,
            }
        );
        assert!(action(&json!({"action": "paste", "ref": "@e1"}), limit).is_err());
        assert_eq!(
            action(
                &json!({"action": "drag", "ref": "@e1", "to": "button \"Bin\""}),
                limit
            )
            .unwrap(),
            BrowserAction::Drag {
                element: Element::Ref("@e1".to_owned()),
                to: Element::Locator("button \"Bin\"".parse().unwrap()),
            }
        );
        assert!(action(&json!({"action": "drag", "ref": "@e1"}), limit).is_err());
    }

    #[test]
    fn the_fingerprint_is_the_action_and_its_target() {
        assert_eq!(
            fingerprint(&json!({"action": "click", "ref": "@e3", "timeout": 5})),
            json!({"action": "click", "ref": "@e3"})
        );
    }

    #[test]
    fn a_screenshot_is_offered_only_with_vision() {
        let scope = FileScope {
            store: "code".to_owned(),
            root: "web".to_owned(),
        };
        let config: Attrs = [("application".to_owned(), json!("todo"))]
            .into_iter()
            .collect();
        let without = spec(&scope, &config, false, RunMode::Act);
        let with = spec(&scope, &config, true, RunMode::Act);
        assert_eq!(without.name, "view_app_code_web");
        assert!(!without.parameters.to_string().contains("screenshot"));
        assert!(with.parameters.to_string().contains("screenshot"));
        assert!(without.description.contains("write real rows"));
    }

    #[test]
    fn an_old_result_is_one_line() {
        let call = sc_llm::ToolCall {
            id: "1".to_owned(),
            name: "view_app_code_web".to_owned(),
            arguments: json!({"action": "snapshot"}),
        };
        let content = "view_app snapshot\nurl: http://x--todo.example.com/tasks (status 200)\n\
                       snapshot:\npage \"Tasks\"\n  button \"Add\" @e1";
        let old = Elidable {
            index: 3,
            call: &call,
            content,
            images: 0,
            transcript: &[],
            state: None,
        };
        assert_eq!(elide(&old), "[elided snapshot of /tasks: 2 lines]");
        let shot = Elidable { images: 1, ..old };
        assert_eq!(elide(&shot), "[elided screenshot of /tasks]");
    }
}
