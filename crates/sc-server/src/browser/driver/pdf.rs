//! `pdf.render` over the server's browser (TODO-pdf §7): the
//! [`sc_pdf::Renderer`] the catalog holds.
//!
//! Each render has a browser context of its own, thrown away afterwards, and
//! waits for one of `--pdf-renders` turns, apart from the runs' contexts.
//!
//! - **HTML** (§7.1) is printed with JavaScript off, and every request the page
//!   makes is intercepted (CDP `Fetch`) and answered here: the document itself,
//!   a file named in `assets`, and — where `app` is given — a relative URL,
//!   which goes on to the application through the loopback listener as the
//!   viewer. Nothing else is fetched, frames never, and each request refused
//!   is named in the error: a PDF with a missing logo is not a success.
//! - **An application's page** (§7.2) is opened as `view_app` opens one: a
//!   session for the viewer, ended afterwards, on the loopback listener, with
//!   JavaScript on. It is printed once it has loaded, its fonts are ready and
//!   no request has been open for half a second. A login page or an error
//!   status is an error.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use chromiumoxide::cdp::browser_protocol::emulation::SetScriptExecutionDisabledParams;
use chromiumoxide::cdp::browser_protocol::fetch::{
    ContinueRequestParams, EnableParams, EventRequestPaused, FailRequestParams,
    FulfillRequestParams, HeaderEntry, RequestPattern, RequestStage,
};
use chromiumoxide::cdp::browser_protocol::network::{
    CookieParam, CookieSameSite, ErrorReason, ResourceType,
};
use chromiumoxide::cdp::browser_protocol::page::PrintToPdfParams;
use chromiumoxide::cdp::browser_protocol::target::CreateBrowserContextParams;
use chromiumoxide::{Browser, Page};
use futures::StreamExt;
use sc_agent::BrowserTarget;
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_pdf::{Asset, PageSetup, PdfRenderer, RenderJob, RenderSource, Renderer, Viewer};

use super::{ChromiumDriver, Seen, blank_page, cdp, listen, signed_out_answer, user_label};
use crate::security::SESSION_COOKIE;

/// The origin an HTML part without an application is served at. Never
/// resolved: every request to it is answered by interception, and `.invalid`
/// is reserved so that no real site is ever named by mistake.
const DOCUMENT_ORIGIN: &str = "https://pdf.invalid";

/// How long an application's page must have had no request open before it is
/// printed (§7.2).
const QUIET_FOR: Duration = Duration::from_millis(500);

/// Put `driver` on the catalog as its PDF renderer. The catalog's teardown
/// takes it off with the other extensions.
pub fn install_pdf_renderer(catalog: &Catalog, driver: &Arc<ChromiumDriver>) {
    let renderer: Arc<dyn Renderer> = driver.clone();
    catalog.set_extension(Some(Arc::new(PdfRenderer(renderer))));
}

/// What a render leaves behind, put away when it ends — by its own end or by
/// the caller giving up on it, which drops the render's future.
struct Leftovers {
    browser: Arc<Browser>,
    context: chromiumoxide::cdp::browser_protocol::browser::BrowserContextId,
    sessions: Arc<sc_auth::SessionStore>,
    session: Arc<Mutex<Option<String>>>,
    tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl Drop for Leftovers {
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: putting away what a dropped render left, at nobody's behalf, after the caller is gone"
    )]
    fn drop(&mut self) {
        for task in self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            task.abort();
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let session = self
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let (browser, context, sessions) = (
            self.browser.clone(),
            self.context.clone(),
            self.sessions.clone(),
        );
        runtime.spawn(async move {
            if let Some(token) = session
                && let Err(e) = sessions.logout(&token).await
            {
                sc_log::log_warn!("a PDF render's session could not be deleted: {e}");
            }
            let _ = browser.dispose_browser_context(context).await;
        });
    }
}

/// How much sooner than the render's deadline an application page's own waits
/// (its loading, `waitFor`) give up, so their error is the one reported.
const OWN_WAITS_MARGIN: Duration = Duration::from_millis(250);

/// The time left before `deadline`, or the error of a render that has none.
fn left(deadline: Instant, doing: &str) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(timed_out(doing));
    }
    Ok(left)
}

fn timed_out(doing: &str) -> Error {
    Error::invalid(format!(
        "pdf.render ran out of time {doing}: the body's `timeout_ms` is the render's time too, \
         so set it higher for a long document"
    ))
}

#[async_trait::async_trait]
impl Renderer for ChromiumDriver {
    async fn render(&self, job: RenderJob) -> Result<Vec<u8>> {
        let RenderJob {
            source,
            page,
            title,
            lang,
            deadline,
        } = job;
        if let RenderSource::App { .. } = &source {
            self.needs_base_domain("an application's page (`pdf.render({ app, path })`)")?;
        }
        let waiting = "waiting for a turn (`--pdf-renders` renders at once)";
        let _permit = tokio::time::timeout(
            left(deadline, waiting)?,
            self.pdf_permits.clone().acquire_owned(),
        )
        .await
        .map_err(|_| {
            Error::invalid(format!(
                "pdf.render ran out of time {waiting}: {} other PDFs were being rendered the \
                 whole time",
                self.config.pdf_renders
            ))
        })?
        .map_err(|_| Error::msg("the browser is shutting down"))?;

        let starting = "starting the browser";
        let browser = tokio::time::timeout(left(deadline, starting)?, self.launched())
            .await
            .map_err(|_| timed_out(starting))??;
        let context = browser
            .create_browser_context(CreateBrowserContextParams::default())
            .await
            .map_err(cdp)?;
        let leftovers = Leftovers {
            browser: browser.clone(),
            context: context.clone(),
            sessions: self.sessions.clone(),
            session: Arc::new(Mutex::new(None)),
            tasks: Arc::new(Mutex::new(Vec::new())),
        };
        let tab = blank_page(&browser, &context).await?;
        let rendering = "rendering";
        let made = tokio::time::timeout(left(deadline, rendering)?, async {
            match source {
                RenderSource::Html {
                    html,
                    css,
                    assets,
                    app,
                    viewer,
                } => {
                    let document = Document {
                        html,
                        css,
                        title,
                        lang,
                    };
                    self.print_html(&tab, document, assets, app, viewer, &leftovers)
                        .await?
                }
                RenderSource::App {
                    app,
                    path,
                    viewer,
                    wait_for,
                } => {
                    self.open_app_page(&tab, &app, &path, viewer, wait_for, deadline, &leftovers)
                        .await?;
                }
            }
            print(&tab, &page).await
        })
        .await
        .map_err(|_| timed_out(rendering))?;
        drop(leftovers);
        made
    }
}

/// An HTML part's markup and what goes around it.
struct Document {
    html: String,
    css: Option<String>,
    title: Option<String>,
    lang: Option<String>,
}

impl Document {
    /// The page the browser is given. A fragment is put in a document with the
    /// title, language and stylesheet; a whole document is kept as it is, with
    /// the stylesheet added after its own.
    fn page(&self) -> String {
        let style = self
            .css
            .as_deref()
            .map(|css| format!("<style>{}</style>", css.replace("</", "<\\/")))
            .unwrap_or_default();
        let start = self.html.trim_start();
        let head: String = start
            .chars()
            .take(9)
            .collect::<String>()
            .to_ascii_lowercase();
        if head.starts_with("<!doctype") || head.starts_with("<html") {
            return format!("{}{style}", self.html);
        }
        let lang = self
            .lang
            .as_deref()
            .map(|lang| format!(" lang=\"{}\"", escape(lang)))
            .unwrap_or_default();
        let title = self
            .title
            .as_deref()
            .map(|title| format!("<title>{}</title>", escape(title)))
            .unwrap_or_default();
        format!(
            "<!DOCTYPE html><html{lang}><head><meta charset=\"utf-8\">{title}{style}</head>\
             <body>{}</body></html>",
            self.html
        )
    }
}

/// Text for an attribute or an element.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The `Content-Type` of an asset, by its URL's extension; the browser sniffs
/// what it is not told.
fn content_type(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "css" => "text/css",
        _ => return None,
    })
}

/// The absolute URL an `assets` key names, against the document at `base`
/// (an origin and `/`).
fn asset_url(base: &str, key: &str) -> String {
    if key.contains("://") {
        return key.to_owned();
    }
    let origin = base.trim_end_matches('/');
    match key.strip_prefix('/') {
        Some(path) => format!("{origin}/{path}"),
        None => format!("{origin}/{}", key.trim_start_matches("./")),
    }
}

/// A URL without its fragment, which no request carries but CDP may report.
fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// What the interception answers, and what it refused.
struct Answers {
    /// The document's URL and markup, until it has been served.
    document: Option<(String, String)>,
    assets: HashMap<String, Asset>,
    /// The origin relative URLs go on to, where `app` is given.
    app_origin: Option<String>,
    refused: Vec<String>,
}

impl Answers {
    fn refuse(&mut self, line: String) {
        if self.refused.len() < 20 && !self.refused.contains(&line) {
            self.refused.push(line);
        }
    }
}

/// How the interception answers one paused request.
enum Answer {
    Fulfill {
        status: i64,
        content_type: Option<String>,
        body: Vec<u8>,
    },
    /// Fetched from this server, its answer looked at before the page has it.
    Continue,
    Fail,
}

/// The answer to one paused request, at either stage.
fn answer(answers: &mut Answers, event: &EventRequestPaused) -> Answer {
    let url = without_fragment(&event.request.url).to_owned();
    // The response of a request that went on to the application.
    if event.response_status_code.is_some() || event.response_error_reason.is_some() {
        let status = event.response_status_code.unwrap_or(0);
        if let Some(reason) = &event.response_error_reason {
            answers.refuse(format!("{url} could not be fetched ({reason:?})"));
            return Answer::Fail;
        }
        if status >= 400 {
            answers.refuse(format!("{url} was answered with status {status}"));
            return Answer::Fail;
        }
        let html = event.response_headers.iter().flatten().any(|h| {
            h.name.eq_ignore_ascii_case("content-type") && h.value.starts_with("text/html")
        });
        if html && (200..300).contains(&status) {
            answers.refuse(format!(
                "{url} was answered with a page, not the file it names (is the viewer signed \
                 out of the application, or may they not see it?)"
            ));
            return Answer::Fail;
        }
        return Answer::Continue;
    }
    if event.resource_type == ResourceType::Document {
        if let Some((document, _)) = &answers.document
            && *document == url
            && let Some((_, html)) = answers.document.take()
        {
            return Answer::Fulfill {
                status: 200,
                content_type: Some("text/html; charset=utf-8".to_owned()),
                body: html.into_bytes(),
            };
        }
        answers.refuse(format!(
            "{url} is a frame or another page; a PDF's HTML loads only images, fonts and \
             stylesheets"
        ));
        return Answer::Fail;
    }
    // The browser asks for the document's icon on its own, sometimes and not
    // others: nothing the HTML did, and nothing printed, so it is answered
    // "not found" without failing the render.
    if url == format!("{DOCUMENT_ORIGIN}/favicon.ico") && !answers.assets.contains_key(&url) {
        return Answer::Fulfill {
            status: 404,
            content_type: None,
            body: Vec::new(),
        };
    }
    if !matches!(
        event.resource_type,
        ResourceType::Image | ResourceType::Font | ResourceType::Stylesheet
    ) {
        answers.refuse(format!(
            "{url} ({:?}) was refused; a PDF's HTML loads only images, fonts and stylesheets",
            event.resource_type
        ));
        return Answer::Fail;
    }
    if let Some(asset) = answers.assets.get(&url) {
        return Answer::Fulfill {
            status: 200,
            content_type: content_type(&asset.url).map(str::to_owned),
            body: asset.bytes.clone(),
        };
    }
    if let Some(origin) = &answers.app_origin
        && url.starts_with(&format!("{origin}/"))
    {
        return Answer::Continue;
    }
    let why = if answers.app_origin.is_some() {
        "it is neither one of the `assets` nor on the application"
    } else {
        "it is not one of the `assets` (and a relative URL needs `app`)"
    };
    answers.refuse(format!("{url} was not loaded: {why}"));
    Answer::Fail
}

/// Answer `event` as decided.
async fn reply(page: &Page, event: &EventRequestPaused, answer: Answer) -> Result<()> {
    let id = event.request_id.clone();
    match answer {
        Answer::Fulfill {
            status,
            content_type,
            body,
        } => {
            let headers = content_type
                .map(|value| {
                    vec![HeaderEntry {
                        name: "Content-Type".to_owned(),
                        value,
                    }]
                })
                .unwrap_or_default();
            let mut params = FulfillRequestParams::new(id, status);
            params.response_headers = Some(headers);
            params.body = Some(
                base64::engine::general_purpose::STANDARD
                    .encode(body)
                    .into(),
            );
            page.execute(params).await.map_err(cdp)?;
        }
        Answer::Continue => {
            let mut params = ContinueRequestParams::new(id);
            // At the request stage, so the answer is looked at too.
            if event.response_status_code.is_none() {
                params.intercept_response = Some(true);
            }
            page.execute(params).await.map_err(cdp)?;
        }
        Answer::Fail => {
            page.execute(FailRequestParams::new(id, ErrorReason::BlockedByClient))
                .await
                .map_err(cdp)?;
        }
    }
    Ok(())
}

impl ChromiumDriver {
    /// Start a session for `viewer` on `app`'s live mount and give the page its
    /// cookie; nothing for a visitor. The session lasts the render's time, and
    /// is deleted when the render ends.
    async fn sign_in(
        &self,
        page: &Page,
        target: &BrowserTarget,
        viewer: &Viewer,
        leftovers: &Leftovers,
    ) -> Result<()> {
        let Some(user) = sc_auth::User::from_json(viewer.role, viewer.user.as_ref())? else {
            return Ok(());
        };
        let who = sc_auth::FullyAuthenticated::waived(
            user.clone(),
            sc_auth::SecondFactorWaiver::BrowserDriver,
        );
        let scope = sc_auth::SessionScope::App(self.app_id(target)?);
        let token = self
            .sessions
            .start(who, self.sessions.ttl(), scope)
            .await
            .map_err(|e| {
                Error::msg(format!(
                    "could not start a session for {}: {}",
                    user_label(&user),
                    sc_error::format_chain(&e)
                ))
            })?;
        *leftovers.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(token.clone());
        let cookie = CookieParam::builder()
            .name(SESSION_COOKIE)
            .value(token)
            .url(self.origin(&self.host(target)))
            .http_only(true)
            .secure(true)
            .same_site(CookieSameSite::Strict)
            .build()
            .map_err(Error::msg)?;
        page.set_cookie(cookie).await.map_err(cdp)?;
        Ok(())
    }

    /// Load an HTML part with JavaScript off, every request answered by
    /// [`answer`]. An error names every request that was refused.
    async fn print_html(
        &self,
        page: &Page,
        document: Document,
        assets: Vec<Asset>,
        app: Option<String>,
        viewer: Viewer,
        leftovers: &Leftovers,
    ) -> Result<()> {
        page.execute(SetScriptExecutionDisabledParams::new(true))
            .await
            .map_err(cdp)?;
        let app_origin = match &app {
            Some(app) => {
                self.needs_base_domain("`app` on a PDF's HTML")?;
                let target = BrowserTarget::live(app.clone());
                self.sign_in(page, &target, &viewer, leftovers).await?;
                Some(self.origin(&self.host(&target)))
            }
            None => None,
        };
        let base = format!("{}/", app_origin.as_deref().unwrap_or(DOCUMENT_ORIGIN));
        let answers = Arc::new(Mutex::new(Answers {
            document: Some((base.clone(), document.page())),
            assets: assets
                .into_iter()
                .map(|asset| (asset_url(&base, &asset.url), asset))
                .collect(),
            app_origin,
            refused: Vec::new(),
        }));

        let mut paused = page
            .event_listener::<EventRequestPaused>()
            .await
            .map_err(cdp)?;
        let (answering, decided) = (page.clone(), answers.clone());
        #[allow(
            clippy::disallowed_methods,
            reason = "tokio::spawn: the page's request listener, aborted when the render ends"
        )]
        let listener = tokio::spawn(async move {
            while let Some(event) = paused.next().await {
                let answer = answer(
                    &mut decided.lock().unwrap_or_else(|e| e.into_inner()),
                    &event,
                );
                if let Err(e) = reply(&answering, &event, answer).await {
                    sc_log::log_verbose!("answering a PDF page's request failed: {e}");
                }
            }
        });
        leftovers
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(listener);
        let every = RequestPattern::builder()
            .url_pattern("*")
            .request_stage(RequestStage::Request)
            .build();
        page.execute(EnableParams::builder().pattern(every).build())
            .await
            .map_err(cdp)?;

        page.goto(base.as_str())
            .await
            .map_err(|e| Error::msg(format!("the browser could not load the PDF's HTML: {e}")))?;
        let refused =
            std::mem::take(&mut answers.lock().unwrap_or_else(|e| e.into_inner()).refused);
        if !refused.is_empty() {
            return Err(Error::invalid(format!(
                "pdf.render did not make the PDF, since its HTML asked for what it may not \
                 have: {}",
                refused.join("; ")
            )));
        }
        Ok(())
    }

    /// Open an application's page as `viewer`, JavaScript on, and wait until
    /// it is ready to print.
    #[allow(clippy::too_many_arguments)]
    async fn open_app_page(
        &self,
        page: &Page,
        app: &str,
        path: &str,
        viewer: Viewer,
        wait_for: Option<String>,
        deadline: Instant,
        leftovers: &Leftovers,
    ) -> Result<()> {
        let path = path.trim();
        if path.contains("://") || path.starts_with("//") || !path.starts_with('/') {
            return Err(Error::invalid(format!(
                "pdf.render's `path` is a path on the application, starting with `/`, not \
                 `{path}`"
            )));
        }
        let target = BrowserTarget::live(app.to_owned());
        let origin = self.origin(&self.host(&target));
        self.sign_in(page, &target, &viewer, leftovers).await?;
        let seen = Arc::new(Mutex::new(Seen::default()));
        let listeners = listen(page, &seen, self.base_domain()).await?;
        leftovers
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(listeners);

        page.goto(format!("{origin}{path}"))
            .await
            .map_err(|e| Error::msg(format!("the browser could not open {app}'s {path}: {e}")))?;
        let document = seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .document
            .clone();
        if let Some((url, status)) = &document
            && *status >= 400
            && !signed_out_answer(*status, url)
        {
            return Err(Error::invalid(format!(
                "{app}'s {path} answered with status {status}; a PDF of an error is not made"
            )));
        }
        // The page's own waits end a little before the render's, so the error
        // that says what was being waited for (a selector, the page's loading)
        // is the one given, not the outer clock's.
        let deadline = deadline.checked_sub(OWN_WAITS_MARGIN).unwrap_or(deadline);
        // The page's own requests: its route's code, then its rows.
        let mut quiet_since = Instant::now();
        loop {
            if Instant::now() >= deadline {
                return Err(timed_out(&format!(
                    "waiting for {app}'s {path} to stop loading"
                )));
            }
            let busy = !seen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .in_flight
                .is_empty();
            if busy {
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() >= QUIET_FOR {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if let Some(selector) = &wait_for {
            let probe = format!(
                "!!document.querySelector({})",
                serde_json::Value::String(selector.clone())
            );
            loop {
                let found = page
                    .evaluate(probe.as_str())
                    .await
                    .map_err(cdp)?
                    .into_value::<bool>()
                    .unwrap_or(false);
                if found {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(timed_out(&format!(
                        "waiting for `{selector}` (`waitFor`) on {app}'s {path}"
                    )));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        page.evaluate("document.fonts.ready.then(() => true)")
            .await
            .map_err(cdp)?;
        let now = page.url().await.map_err(cdp)?.unwrap_or_default();
        let landed = super::strip_origin(&now);
        let landed = landed.split(['?', '#']).next().unwrap_or_default();
        let asked = path.split(['?', '#']).next().unwrap_or_default();
        if landed != asked && is_login_path(landed) {
            let whom = match &viewer.user {
                Some(_) => "the user it was opened as may not see it",
                None => "it was opened as a visitor, who is not signed in",
            };
            return Err(Error::invalid(format!(
                "{app}'s {path} showed its login page ({landed}): {whom}"
            )));
        }
        Ok(())
    }
}

/// Whether a path is a login page: a generated application's `/login`, or the
/// server's own sign-in screen.
fn is_login_path(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    path == "/login" || path.ends_with("/auth/login") || path == "/auth/login"
}

/// Print the page.
async fn print(page: &Page, setup: &PageSetup) -> Result<Vec<u8>> {
    let params = PrintToPdfParams::builder()
        .paper_width(setup.width)
        .paper_height(setup.height)
        .landscape(setup.landscape)
        .margin_top(setup.margins.top)
        .margin_right(setup.margins.right)
        .margin_bottom(setup.margins.bottom)
        .margin_left(setup.margins.left)
        .print_background(true)
        .prefer_css_page_size(true)
        .generate_tagged_pdf(true)
        .generate_document_outline(true)
        .build();
    page.pdf(params)
        .await
        .map_err(|e| Error::msg(format!("the browser could not print the PDF: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fragment_is_put_in_a_document_and_a_document_is_kept() {
        let doc = Document {
            html: "<p>Hi</p>".to_owned(),
            css: Some("p { color: red } </style>".to_owned()),
            title: Some("A & B".to_owned()),
            lang: Some("en-GB".to_owned()),
        };
        let page = doc.page();
        assert!(
            page.starts_with("<!DOCTYPE html><html lang=\"en-GB\">"),
            "{page}"
        );
        assert!(page.contains("<title>A &amp; B</title>"), "{page}");
        assert!(page.contains("<\\/style></style>"), "{page}");
        assert!(page.contains("<body><p>Hi</p></body>"), "{page}");

        let whole = Document {
            html: "  <!doctype html><html><body>x</body></html>".to_owned(),
            css: Some("b{}".to_owned()),
            title: None,
            lang: None,
        };
        assert_eq!(
            whole.page(),
            "  <!doctype html><html><body>x</body></html><style>b{}</style>"
        );
    }

    #[test]
    fn asset_keys_are_resolved_against_the_document() {
        let base = "https://pdf.invalid/";
        assert_eq!(asset_url(base, "logo.png"), "https://pdf.invalid/logo.png");
        assert_eq!(asset_url(base, "./a/b.png"), "https://pdf.invalid/a/b.png");
        assert_eq!(asset_url(base, "/c.css"), "https://pdf.invalid/c.css");
        assert_eq!(
            asset_url(base, "https://cdn.example/f.woff2"),
            "https://cdn.example/f.woff2"
        );
        assert_eq!(content_type("x/LOGO.PNG?v=1"), Some("image/png"));
        assert_eq!(content_type("x/data"), None);
        assert!(is_login_path("/login"));
        assert!(is_login_path("/auth/login/"));
        assert!(!is_login_path("/report"));
    }
}
