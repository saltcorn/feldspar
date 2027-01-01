//! `make_pdf` — print a template or an application's page to a file, with no
//! code (TODO-pdf PD5.1): Saltcorn 1's PDF action, rebuilt on `pdf.render`.

use sc_action::{
    Action, ActionContext, ConfigCheck, config_flag, optional_template, render_event_template,
    required_template, template_scope,
};
use sc_error::{Error, Result};
use sc_expr::{RenderMode, Template};
use sc_types::{Attrs, BasicType, FormField};
use serde_json::{Value as Json, json};

use crate::code_body::{self, Hosts};

/// What is printed: `html` (the template below) or `app` (a page of an application).
const CFG_SOURCE: &str = "source";
/// The HTML template, `{{ }}` escaped as `send_email`'s `html` is.
const CFG_HTML: &str = "html";
/// The application whose page is printed: its subdomain.
const CFG_APP: &str = "app";
/// The page's path in it, from `/`. A template.
const CFG_PAGE: &str = "page";
/// Whom the page is opened as: a user's id. A template; empty is the event's user.
const CFG_AS: &str = "as_user";
/// A selector the page must show before it is printed.
const CFG_WAIT_FOR: &str = "wait_for";
/// The file store the PDF is written to.
const CFG_STORE: &str = "store";
/// The file's path in the store. A template.
const CFG_FILE: &str = "file";
/// The file's owner: a user's id. A template.
const CFG_OWNER: &str = "owner";
/// The lowest role that may read the file.
const CFG_MIN_ROLE: &str = "min_role";
/// The document's title. A template; empty is the file's name.
const CFG_TITLE: &str = "title";
/// The document's language, as `en-GB`.
const CFG_LANG: &str = "lang";
/// The paper: one of [`PAPER_SIZES`].
const CFG_PAPER: &str = "paper";
/// Turned sideways.
const CFG_LANDSCAPE: &str = "landscape";
/// One length for every side, as CSS writes it: `2cm`, `15mm`.
const CFG_MARGIN: &str = "margin";
/// HTML laid over every page. A template, escaped as `html` is.
const CFG_STAMP: &str = "stamp";
/// PDF/A-2a and PDF/UA-1.
const CFG_ARCHIVAL: &str = "archival";
/// Sealed with the server's key.
const CFG_SEAL: &str = "seal";

/// What the browser that pressed the button does with the file: `nothing`,
/// `open` (a new tab) or `download`.
const CFG_THEN: &str = "then";
/// The values of [`CFG_THEN`].
const THEN_CHOICES: [&str; 3] = ["nothing", "open", "download"];

/// The paper sizes the form offers: `sc-pdf`'s named sizes.
const PAPER_SIZES: [&str; 6] = ["A4", "A3", "A5", "Letter", "Legal", "Tabloid"];

/// How long a render may take when the trigger says nothing: longer than a
/// code body's 5 s, because a page with images, or an application's page that
/// loads its data, routinely takes a few seconds and a form has no `timeout_ms`
/// an author would think to raise.
const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// What `describe_action` tells an agent about `make_pdf`, and when code is the
/// better tool.
pub const MAKE_PDF_GUIDE: &str = "\
Prints one PDF and writes it to a file store. `source` is `html`, a template, or `app`, a page \
of an application opened as a user.

**Templates** are `send_email`'s: literal text with `{{ }}` tokens, each a formula over the \
event (`row`, `old`, `user`, `payload`, and `context` in a workflow step). In `html` and \
`stamp`, `{{ x }}` is HTML-escaped and `{{! x }}` is not; use `{{! }}` only for markup that is \
already safe. `file`, `title`, `owner`, `page` and `as_user` are plain text, so \
`minutes/{{ id }}.pdf` is a path.

**The HTML** is printed with JavaScript off and no network: inline its CSS in a `<style>`, \
and its images as `data:` URLs. `{{ }}` has no loops, so a list of rows is not a template's to \
print. A `stamp` may hold `<span data-page></span>` and `<span data-pages></span>`, filled with \
the page number and the count.

**The result** is `{ file: { store, path }, pages, sha256 }`, and `content_sha256` when \
`seal` is on: the hash before sealing. A workflow step after this one reads \
`context.<step>.file.path`. With `then` set to `open` or `download`, it also answers `goto`, \
the file's URL in the application that ran it, so that a button in a Saltcorn UI view or page \
opens or saves the file; a store the application serves no route to is refused before \
anything is printed. The file is written over if it exists. A render that fails is an \
error, never an empty or half-written file.

`archival` (PDF/A-2a and PDF/UA-1) needs `lang`, and every image an `alt`. `seal` signs the \
file with the server's key (Settings → System → PDF seal). The render must finish within \
`timeout_ms`, 30 s by default.

**Use `pdf` in a `run_js_code` body instead** (see `describe_code_api`) for: a list or a \
table of rows, built with a loop; one file of many letters (`pdf.build`, or one `html` with \
a page break per letter); a pack of several parts, uploads or a contents page; images or fonts \
from a file store (`assets`); a page size or margins other than these; or a PDF to attach to \
`mail.send`.";

/// Print one PDF from the event, with no code: a template, or an application's
/// page, written to a file store.
///
/// Saltcorn 1's `pdf` module printed "this page" or "this view" with a button.
/// Feldspar's applications are pages in several frameworks, so this action takes
/// either an **HTML template** — `send_email`'s template language, `{{ }}`
/// escaped — or an **application and a path**, opened as a user the way
/// `view_app` opens one.
///
/// It is **one `pdf.render` request**, sent to the same code host a
/// `run_js_code` body sends it to. So it has no rules of its own to drift
/// from code's: the file is written at the trigger's authority (the admin's,
/// or the event's user's in a custom query), `as_user` is decided by
/// `db.asUser`'s rule, the browser is the server's one with its limit on
/// renders at once, and `seal` signs with the same key. Its templates are
/// formulas, evaluated as `send_email`'s are; nothing else runs code.
pub struct MakePdf {
    /// The client a code host's `fetch` would send through. Nothing here
    /// fetches, but the hosts are built whole, as a code body's are, so that
    /// the `db` host this action talks to is exactly that one.
    client: sc_net::Outbound,
}

impl MakePdf {
    /// Build the action. Fallible as [`RunJsCode::new`](crate::RunJsCode::new)
    /// is: the hosts carry an HTTP client, and building it starts TLS.
    pub fn new() -> Result<MakePdf> {
        Ok(MakePdf {
            client: crate::fetch::http_client()?,
        })
    }
}

#[async_trait::async_trait]
impl Action for MakePdf {
    fn name(&self) -> &str {
        "make_pdf"
    }

    fn description(&self) -> &str {
        "Print a template or an application's page to a PDF in a file store"
    }

    fn guide(&self) -> Option<&str> {
        Some(MAKE_PDF_GUIDE)
    }

    fn config_spec(&self) -> Vec<FormField> {
        let html_only = || vec![json!("html")];
        let app_only = || vec![json!("app")];
        vec![
            FormField::new(CFG_SOURCE, BasicType::Text)
                .label("Print")
                .options(["html", "app"])
                .default_value("html")
                .required(),
            FormField::new(CFG_HTML, BasicType::Text)
                .label("HTML template")
                .sublabel("{{ field }} is escaped; {{! field }} is not")
                .multiline()
                .show_if(CFG_SOURCE, html_only()),
            FormField::new(CFG_APP, BasicType::Text)
                .label("Application (its subdomain)")
                .show_if(CFG_SOURCE, app_only()),
            FormField::new(CFG_PAGE, BasicType::Text)
                .label("Page path, as /report/{{ id }}")
                .show_if(CFG_SOURCE, app_only()),
            FormField::new(CFG_AS, BasicType::Text)
                .label("Open the page as (a user's id; empty: the event's user)")
                .show_if(CFG_SOURCE, app_only()),
            FormField::new(CFG_WAIT_FOR, BasicType::Text)
                .label("Wait for this selector before printing")
                .show_if(CFG_SOURCE, app_only()),
            FormField::new(CFG_STORE, BasicType::Text)
                .label("File store")
                .section("The file")
                .required(),
            FormField::new(CFG_FILE, BasicType::Text)
                .label("File path, as minutes/{{ id }}.pdf")
                .required(),
            FormField::new(CFG_OWNER, BasicType::Text).label("Owner (a user's id)"),
            FormField::new(CFG_MIN_ROLE, BasicType::Int).label("Minimum role to read it"),
            FormField::new(CFG_TITLE, BasicType::Text)
                .label("Title (empty: the file's name)")
                .section("The document"),
            FormField::new(CFG_LANG, BasicType::Text).label("Language, as en-GB"),
            FormField::new(CFG_PAPER, BasicType::Text)
                .label("Paper")
                .options(PAPER_SIZES)
                .default_value("A4"),
            FormField::new(CFG_LANDSCAPE, BasicType::Bool).label("Landscape"),
            FormField::new(CFG_MARGIN, BasicType::Text).label("Margins, as 2cm (empty: 2cm)"),
            FormField::new(CFG_STAMP, BasicType::Text)
                .label("Stamp on every page (HTML template)")
                .sublabel("<span data-page></span> is the page number, <span data-pages></span> the count")
                .multiline(),
            FormField::new(CFG_ARCHIVAL, BasicType::Bool)
                .label("Archival (PDF/A and PDF/UA; needs a language)"),
            FormField::new(CFG_SEAL, BasicType::Bool).label("Seal with the server's key"),
            FormField::new(CFG_THEN, BasicType::Text)
                .label("Then, in the browser that pressed the button")
                .sublabel("open: a new tab; download: save it. The file's own roles decide who may")
                .options(THEN_CHOICES)
                .default_value("nothing")
                .section("Afterwards"),
            FormField::new(code_body::CFG_TIMEOUT, BasicType::Int)
                .label("Timeout (ms)")
                .default_value(DEFAULT_TIMEOUT_MS),
        ]
    }

    async fn validate_config(&self, check: &ConfigCheck<'_>) -> Result<()> {
        let settings = Settings::parse(check.config)?;
        let scope = template_scope(check.channel);
        for (what, template) in settings.templates() {
            check
                .template(scope, template, &format!("`{what}`"))
                .await?;
        }
        if let Source::App { page, .. } = &settings.source
            && page.is_literal()
            && !page.source().starts_with('/')
        {
            return Err(Error::invalid(format!(
                "`{CFG_PAGE}` is a path in the application, starting with /, as in /report"
            )));
        }
        if settings.archival && settings.lang.is_none() {
            return Err(Error::invalid(format!(
                "`{CFG_ARCHIVAL}` needs `{CFG_LANG}`: an archival file says which language it \
                 is in, as en-GB"
            )));
        }
        // The paper, said while the form is open: a margin of `2` (no unit) is a
        // message here, not a trigger that fails at its first firing.
        sc_pdf::PageSetup::from_option(Some(&settings.page()))
            .map_err(|e| Error::invalid(e.to_string()))?;
        Ok(())
    }

    async fn run(&self, ctx: &mut ActionContext<'_>) -> Result<Json> {
        let settings = Settings::parse(ctx.config)?;
        let path = text(ctx, CFG_FILE, &settings.file).await?;
        if path.trim().is_empty() {
            return Err(named(
                ctx,
                CFG_FILE,
                "rendered empty: there is no file to write",
            ));
        }
        // The URL is settled before anything is printed, so a button that
        // could never open its file writes none.
        let goto = match settings.then {
            Then::Nothing => None,
            then => {
                let urls = ctx.app_file_urls().await?;
                let url = urls
                    .as_ref()
                    .and_then(|urls| urls.file_url(&settings.store, &path))
                    .ok_or_else(|| {
                        named(
                            ctx,
                            CFG_THEN,
                            &format!(
                                "the browser cannot be sent to the file: {} serves no route to \
                                 store `{}` (a Saltcorn UI application serves every store at \
                                 /files/serve; another needs a static directory over it)",
                                if urls.is_some() {
                                    "the application"
                                } else {
                                    "nothing ran this from an application, so nothing"
                                },
                                settings.store
                            ),
                        )
                    })?;
                Some(match then {
                    Then::Download => json!({ "goto": with_query(&url, "download=1") }),
                    _ => json!({ "goto": url, "target": "_blank" }),
                })
            }
        };
        let to = json!({ "store": settings.store, "path": path, "authority": "default" });
        let mut plan = json!({
            "op": "pdf",
            "what": "render",
            "to": to,
            "page": settings.page(),
            "archival": settings.archival,
            "seal": settings.seal,
            "timeout_ms": settings.timeout_ms,
            "run_timeout_ms": settings.timeout_ms,
        });
        match &settings.source {
            Source::Html(template) => {
                plan["html"] = render_event_template(
                    ctx,
                    template,
                    &format!("`{CFG_HTML}`"),
                    RenderMode::Html,
                )
                .await?
                .into();
            }
            Source::App {
                app,
                page,
                as_user,
                wait_for,
            } => {
                let page = text(ctx, CFG_PAGE, page).await?;
                if !page.starts_with('/') {
                    return Err(named(
                        ctx,
                        CFG_PAGE,
                        &format!("{page:?} is not a path: it starts with /, as in /report"),
                    ));
                }
                let as_user = match as_user {
                    Some(template) => non_empty(text(ctx, CFG_AS, template).await?),
                    None => None,
                };
                plan["target"] = json!({ "app": app, "path": page, "as": as_user });
                if let Some(selector) = wait_for {
                    plan["wait_for"] = selector.clone().into();
                }
            }
        }
        if let Some(template) = &settings.title
            && let Some(title) = non_empty(text(ctx, CFG_TITLE, template).await?)
        {
            plan["title"] = title.into();
        }
        if let Some(lang) = &settings.lang {
            plan["lang"] = lang.clone().into();
        }
        if let Some(template) = &settings.owner
            && let Some(owner) = non_empty(text(ctx, CFG_OWNER, template).await?)
        {
            plan["owner"] = owner.into();
        }
        if let Some(role) = settings.min_role {
            plan["min_role"] = role.into();
        }
        if let Some(template) = &settings.stamp {
            let stamp =
                render_event_template(ctx, template, &format!("`{CFG_STAMP}`"), RenderMode::Html)
                    .await?;
            if let Some(stamp) = non_empty(stamp) {
                plan["stamp"] = stamp.into();
            }
        }

        // The code host a `run_js_code` body would have, on this event's terms:
        // its authority, its transaction and its budget.
        let hosts = Hosts::new(ctx, ctx.evaluator().ok(), self.client.clone());
        let host = hosts.surfaces().host.ok_or_else(|| {
            named(
                ctx,
                CFG_SOURCE,
                "this server has no code host to print with",
            )
        })?;
        let made = host
            .call(plan)
            .await
            .map_err(|e| code_body::failure(ctx, CFG_SOURCE, e))?;
        let mut answer = json!({
            "file": { "store": settings.store, "path": path },
            "pages": made.get("pages").cloned().unwrap_or(Json::Null),
            "sha256": made.get("sha256").cloned().unwrap_or(Json::Null),
        });
        if let Some(content) = made.get("content_sha256") {
            answer["content_sha256"] = content.clone();
        }
        if let (Some(Json::Object(goto)), Some(answer)) = (goto, answer.as_object_mut()) {
            answer.extend(goto);
        }
        Ok(answer)
    }
}

/// What is printed.
#[derive(Debug)]
enum Source {
    Html(Template),
    App {
        app: String,
        page: Template,
        as_user: Option<Template>,
        wait_for: Option<String>,
    },
}

/// What the browser does with the file afterwards ([`CFG_THEN`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Nothing,
    Open,
    Download,
}

/// `url` with `query` added to whatever query it has.
fn with_query(url: &str, query: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{query}")
}

/// Every setting, read once, so that `validate_config` and `run` read them the
/// same way (as `send_email`'s `Templates` does).
///
/// Only the chosen source's settings are read: the form keeps the other's
/// values when `source` is switched, so that switching back restores them, and
/// they mean nothing until then.
#[derive(Debug)]
struct Settings {
    source: Source,
    store: String,
    file: Template,
    owner: Option<Template>,
    min_role: Option<i64>,
    title: Option<Template>,
    lang: Option<String>,
    paper: String,
    landscape: bool,
    margin: Option<String>,
    stamp: Option<Template>,
    archival: bool,
    seal: bool,
    then: Then,
    timeout_ms: u64,
}

impl Settings {
    fn parse(config: &Attrs) -> Result<Settings> {
        let source = match plain(config, CFG_SOURCE)?.as_deref() {
            None | Some("html") => {
                Source::Html(optional_template(config, CFG_HTML)?.ok_or_else(|| {
                    Error::invalid(format!(
                        "`{CFG_HTML}` is required: the HTML template to print (or set \
                         `{CFG_SOURCE}` to `app` to print an application's page)"
                    ))
                })?)
            }
            Some("app") => Source::App {
                app: plain(config, CFG_APP)?.ok_or_else(|| {
                    Error::invalid(format!(
                        "`{CFG_APP}` is required: the subdomain of the application whose page \
                         is printed"
                    ))
                })?,
                page: optional_template(config, CFG_PAGE)?.ok_or_else(|| {
                    Error::invalid(format!(
                        "`{CFG_PAGE}` is required: the page's path, as /report"
                    ))
                })?,
                as_user: optional_template(config, CFG_AS)?,
                wait_for: plain(config, CFG_WAIT_FOR)?,
            },
            Some(other) => {
                return Err(Error::invalid(format!(
                    "`{CFG_SOURCE}` is `html` or `app`, not `{other}`"
                )));
            }
        };
        let paper = plain(config, CFG_PAPER)?.unwrap_or_else(|| "A4".to_owned());
        if !PAPER_SIZES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&paper))
        {
            return Err(Error::invalid(format!(
                "`{CFG_PAPER}` is one of {}, not `{paper}`; another size is set in code, with \
                 `page: {{ size: {{ width, height }} }}`",
                PAPER_SIZES.join(", ")
            )));
        }
        let then = match plain(config, CFG_THEN)?.as_deref() {
            None | Some("nothing") => Then::Nothing,
            Some("open") => Then::Open,
            Some("download") => Then::Download,
            Some(other) => {
                return Err(Error::invalid(format!(
                    "`{CFG_THEN}` is one of {}, not `{other}`",
                    THEN_CHOICES.join(", ")
                )));
            }
        };
        let timeout_ms = match code_body::timeout(config)? {
            Some(timeout) => u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            None => DEFAULT_TIMEOUT_MS,
        };
        Ok(Settings {
            source,
            store: plain(config, CFG_STORE)?.ok_or_else(|| {
                Error::invalid(format!(
                    "`{CFG_STORE}` is required: the file store the PDF is written to"
                ))
            })?,
            file: required_template(config, CFG_FILE)?,
            owner: optional_template(config, CFG_OWNER)?,
            min_role: integer(config, CFG_MIN_ROLE)?,
            title: optional_template(config, CFG_TITLE)?,
            lang: plain(config, CFG_LANG)?,
            paper,
            landscape: config_flag(config, CFG_LANDSCAPE)?,
            margin: plain(config, CFG_MARGIN)?,
            stamp: optional_template(config, CFG_STAMP)?,
            archival: config_flag(config, CFG_ARCHIVAL)?,
            seal: config_flag(config, CFG_SEAL)?,
            then,
            timeout_ms,
        })
    }

    /// Every template, with the setting it is, for the check on save.
    fn templates(&self) -> Vec<(&'static str, &Template)> {
        let mut all = vec![(CFG_FILE, &self.file)];
        match &self.source {
            Source::Html(html) => all.push((CFG_HTML, html)),
            Source::App { page, as_user, .. } => {
                all.push((CFG_PAGE, page));
                all.extend(as_user.iter().map(|t| (CFG_AS, t)));
            }
        }
        all.extend(self.owner.iter().map(|t| (CFG_OWNER, t)));
        all.extend(self.title.iter().map(|t| (CFG_TITLE, t)));
        all.extend(self.stamp.iter().map(|t| (CFG_STAMP, t)));
        all
    }

    /// The `page` option `pdf.render` takes.
    fn page(&self) -> Json {
        let mut page = json!({ "size": self.paper, "landscape": self.landscape });
        if let Some(margin) = &self.margin {
            page["margin"] = margin.clone().into();
        }
        page
    }
}

/// One template of `key`, rendered as plain text.
async fn text(ctx: &ActionContext<'_>, key: &str, template: &Template) -> Result<String> {
    render_event_template(ctx, template, &format!("`{key}`"), RenderMode::Text).await
}

/// A plain-text setting, trimmed, or `None` when it is empty or unset.
fn plain(config: &Attrs, key: &str) -> Result<Option<String>> {
    match config.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(non_empty(s.trim().to_owned())),
        Some(other) => Err(Error::invalid(format!("`{key}` is text, not {other}"))),
    }
}

/// A whole-number setting, or `None` when it is unset.
fn integer(config: &Attrs, key: &str) -> Result<Option<i64>> {
    match config.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Json::Number(n)) if n.is_i64() => Ok(n.as_i64()),
        Some(other) => Err(Error::invalid(format!(
            "`{key}` is a whole number, not {other}"
        ))),
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

/// An error about one setting of this run's trigger.
fn named(ctx: &ActionContext<'_>, key: &str, message: &str) -> Error {
    Error::invalid(format!("{}: `{key}` {message}", code_body::subject(ctx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(entries: &[(&str, Json)]) -> Attrs {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    #[test]
    fn only_the_chosen_sources_settings_are_read() {
        // An `html` left behind after switching to `app` is kept, not refused.
        let settings = Settings::parse(&config(&[
            ("source", json!("app")),
            ("html", json!("<p>old</p>")),
            ("app", json!("board")),
            ("page", json!("/report/{{ id }}")),
            ("store", json!("records")),
            ("file", json!("r/{{ id }}.pdf")),
        ]))
        .unwrap();
        assert!(matches!(settings.source, Source::App { .. }));
        let names: Vec<&str> = settings.templates().iter().map(|(k, _)| *k).collect();
        assert_eq!(names, vec!["file", "page"]);
        assert_eq!(settings.timeout_ms, DEFAULT_TIMEOUT_MS);
        assert_eq!(settings.page(), json!({ "size": "A4", "landscape": false }));
    }

    #[test]
    fn a_missing_source_or_an_unknown_paper_is_named() {
        let err = Settings::parse(&config(&[
            ("store", json!("records")),
            ("file", json!("a.pdf")),
        ]))
        .unwrap_err()
        .to_string();
        assert!(err.contains("`html` is required"), "{err}");
        let err = Settings::parse(&config(&[
            ("html", json!("<p>x</p>")),
            ("store", json!("records")),
            ("file", json!("a.pdf")),
            ("paper", json!("B5")),
        ]))
        .unwrap_err()
        .to_string();
        assert!(err.contains("`paper`") && err.contains("A4"), "{err}");
    }

    #[test]
    fn then_is_one_of_three_and_a_download_adds_to_the_query() {
        let with_then = |then: &str| {
            Settings::parse(&config(&[
                ("html", json!("<p>x</p>")),
                ("store", json!("records")),
                ("file", json!("a.pdf")),
                ("then", json!(then)),
            ]))
        };
        assert_eq!(with_then("open").unwrap().then, Then::Open);
        assert_eq!(with_then("").unwrap().then, Then::Nothing);
        let err = with_then("email").unwrap_err().to_string();
        assert!(err.contains("nothing, open, download"), "{err}");
        assert_eq!(with_query("/f/a.pdf", "download=1"), "/f/a.pdf?download=1");
        assert_eq!(
            with_query("/f/a.pdf?v=2", "download=1"),
            "/f/a.pdf?v=2&download=1"
        );
    }
}
