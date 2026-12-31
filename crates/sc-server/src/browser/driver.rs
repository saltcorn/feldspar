//! The headless browser `view_app` and the checklists' `browser.*` steps drive
//! (TODO 6b.6, 6b.7; TODO-checklists C2.2).
//!
//! **One Chromium for the whole server**, started on the first call and again
//! if it has died, with a **fresh browser context per run** — an agent run's or
//! a checklist run's: its own cookies and storage, closed when the run ends. At most `--browser-contexts` runs
//! hold one at a time; a call beyond that waits, within its timeout.
//!
//! **How the browser reaches a preview.** Chromium starts with
//! `--host-resolver-rules` mapping the base domain and every name under it to
//! the loopback address, and **every other name to "not found"**, so a page can
//! reach this server and nothing else: `view_app` is a view of this application,
//! not a way to browse the internet from the server. The port is a listener of
//! its own that `serve` binds on the loopback address only, serving the same
//! router over TLS (see [`crate::serve_browser`]). Its certificate is made at
//! startup and this browser is told to accept that one key, so nothing depends
//! on how the public listener is set up. Every navigation is checked as well:
//! `goto` takes only a path, and a page that leaves the preview host is taken
//! back, with the attempt reported.
//!
//! **The session is the caller's.** The first signed-in call of a run creates a
//! session for the user the request names ([`SessionStore::login`], the
//! `sc_auth::create_session` row plus this node's cache) and puts its cookie
//! straight into the run's context. Nothing is written to disk. Closing the
//! context logs the session out. A call for another user signs the context in
//! as them instead, the way it switches to signed out.
//!
//! **Elements by ref or by locator.** `view_app` names an element by a ref of
//! its last snapshot; a checklist step by a stable [`Locator`], resolved
//! against the accessibility tree (or, for `testid` and `css`, the DOM) when
//! the action runs, and waited for until the call's deadline. An action needs
//! exactly one element: a locator that finds several is refused, naming them,
//! so a step never clicks the wrong button by accident.
//!
//! **A context shows one application**: the live mount, or an agent run's
//! preview of it. A checklist run against a preview uses a context of its own,
//! carrying a pass the preview's run allows.
//!
//! **The preview is reached with a pass, not the session.** Each context also
//! carries a random [`PREVIEW_COOKIE`] that the run's previews accept
//! ([`AppMounts::allow_preview_token`]), so a call with no user — `view_app`'s
//! `signed_out` — sees the preview as an anonymous visitor would. Switching
//! between signed in and signed out removes the session cookie or puts it back,
//! clears the origin's storage (an app may cache who is signed in there), and
//! reloads the page.
//!
//! **What changed since the last call** — console errors, uncaught exceptions,
//! failed requests and 4xx/5xx responses — is collected by listeners on the
//! page and handed back with the next report, so a white screen caused by a
//! thrown error is a line of text.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chromiumoxide::cdp::browser_protocol::accessibility::GetFullAxTreeParams;
use chromiumoxide::cdp::browser_protocol::browser::BrowserContextId;
use chromiumoxide::cdp::browser_protocol::dom::{
    BackendNodeId, DescribeNodeParams, GetBoxModelParams, GetDocumentParams,
    QuerySelectorAllParams, ResolveNodeParams, ScrollIntoViewIfNeededParams,
    SetFileInputFilesParams,
};
use chromiumoxide::cdp::browser_protocol::emulation::SetFocusEmulationEnabledParams;
use chromiumoxide::cdp::browser_protocol::input::{
    DispatchDragEventParams, DispatchDragEventType, DispatchMouseEventParams,
    DispatchMouseEventType, EventDragIntercepted, InsertTextParams, MouseButton,
    SetInterceptDragsParams,
};
use chromiumoxide::cdp::browser_protocol::network::{
    CookieParam, CookieSameSite, DeleteCookiesParams, EventLoadingFailed, EventLoadingFinished,
    EventRequestWillBeSent, EventResponseReceived, ResourceType,
};
use chromiumoxide::cdp::browser_protocol::page::{
    CaptureScreenshotFormat, DialogType, EventJavascriptDialogOpening, HandleJavaScriptDialogParams,
};
use chromiumoxide::cdp::browser_protocol::storage::ClearDataForOriginParams;
use chromiumoxide::cdp::browser_protocol::target::{
    CreateBrowserContextParams, CreateTargetParams,
};
use chromiumoxide::cdp::js_protocol::runtime::{
    CallFunctionOnParams, ConsoleApiCalledType, EvaluateParams, EventConsoleApiCalled,
    EventExceptionThrown, RemoteObject,
};
use chromiumoxide::handler::viewport::Viewport;
use chromiumoxide::layout::Point;
use chromiumoxide::page::ScreenshotParams;
use chromiumoxide::{Browser, BrowserConfig, Page};
use futures::StreamExt;
use sc_agent::{
    BrowserAction, BrowserDriver, BrowserReport, BrowserRequest, BrowserTarget, Element,
    ElementInfo, Locator, RunId,
};
use sc_auth::SessionStore;
use sc_error::{Error, Result};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

mod pdf;
pub use pdf::install_pdf_renderer;

use super::keys::{Chord, typing};
use super::locate::Tree;
use super::snapshot::{AxNode, Refs, render};
use crate::apps::AppMounts;
use crate::security::{PREVIEW_COOKIE, SESSION_COOKIE, new_csrf_token};

/// The viewport every page gets.
const VIEWPORT: (u32, u32) = (1280, 800);

/// A screenshot larger than this is taken again at a lower quality.
pub(crate) const MAX_SCREENSHOT_BYTES: usize = 1_500_000;

/// The most console errors, and the most failed requests, one report carries.
const MAX_EVENTS: usize = 10;

/// How many requests are remembered by id once they are over.
const MAX_REQUESTS: usize = 1000;

/// How a [`ChromiumDriver`] starts its browser.
#[derive(Debug, Clone)]
pub struct DriverConfig {
    /// The Chromium binary.
    pub executable: PathBuf,
    /// Whether it keeps its sandbox.
    pub sandbox: bool,
    /// How many runs may hold a context at once.
    pub contexts: usize,
    /// How many PDFs may be rendered at once (`--pdf-renders`), apart from
    /// the runs' contexts so packs and agents do not starve each other.
    pub pdf_renders: usize,
    /// The domain applications are served under. Without one the browser
    /// still renders HTML to PDF (TODO-pdf §7.3), but reaches no application:
    /// `view_app` and an application's page are refused.
    pub base_domain: Option<String>,
    /// The loopback port the browser's listener is bound to (none without a
    /// base domain).
    pub port: u16,
    /// The base64 SHA-256 of that listener's public key, the one certificate
    /// the browser accepts without a CA.
    pub certificate_pin: String,
}

/// The browser process, the task pumping its protocol connection, and the
/// watchdog that cleans up after it.
struct Launched {
    /// Shared, so a call on it does not keep the driver's lock while it waits.
    browser: Arc<Browser>,
    handler: tokio::task::JoinHandle<()>,
    /// Kills the browser if this process dies without dropping it, and removes
    /// its profile once it has gone either way.
    watchdog: Option<std::process::Child>,
}

impl Drop for Launched {
    fn drop(&mut self) {
        self.handler.abort();
        // The browser is `kill_on_drop` and goes with this value; the watchdog
        // sees it go, removes the profile and exits. Reaped off this thread.
        if let Some(mut watchdog) = self.watchdog.take() {
            std::thread::spawn(move || watchdog.wait());
        }
    }
}

/// What the page's listeners saw since the last report.
///
/// Each kind of event arrives on a stream of its own, read by a task of its
/// own, so a request can be seen to end before it is seen to be sent: one
/// answered from the browser's cache does both in the same instant. The
/// request methods ([`Seen::sent`], [`Seen::ended`], [`Seen::failed`]) come to
/// the same result in either order.
#[derive(Default)]
struct Seen {
    console_errors: Vec<String>,
    failed_requests: Vec<String>,
    /// The last document response: its URL and status.
    document: Option<(String, u16)>,
    /// Request URLs by id, for a failure that names only the id.
    requests: HashMap<String, String>,
    /// The requests sent and not yet finished or failed, by id, each as
    /// `METHOD /path` — not those that stay open by design (an event source,
    /// a socket).
    in_flight: HashMap<String, String>,
    /// The ids of the latest requests to finish or fail, oldest first. An id is
    /// never used again, so one in here is not in flight whenever its sending
    /// is seen.
    ended: VecDeque<String>,
    /// The errors of requests seen to fail and not yet to be sent, by id: what
    /// they asked for, which the report names, is not known until then.
    early_failures: HashMap<String, String>,
    /// The dialogs the page opened, and how each was answered.
    dialogs: Vec<String>,
}

impl Seen {
    fn push(list: &mut Vec<String>, line: String) {
        if list.len() < MAX_EVENTS {
            list.push(line);
        } else if list.len() == MAX_EVENTS {
            list.push("[more not shown]".to_owned());
        }
    }

    /// A request was sent, or redirected to `url` under the same id. `waited_for`
    /// is false for one that stays open by design.
    fn sent(&mut self, id: &str, method: &str, url: &str, waited_for: bool, base_domain: &str) {
        if self.requests.len() > MAX_REQUESTS {
            let in_flight = &self.in_flight;
            self.requests.retain(|id, _| in_flight.contains_key(id));
        }
        self.requests.insert(id.to_owned(), url.to_owned());
        if let Some(error) = self.early_failures.remove(id) {
            self.report_failure(url, &error, base_domain);
        }
        if waited_for && !self.ended.iter().any(|ended| ended == id) {
            self.in_flight
                .insert(id.to_owned(), format!("{method} {}", strip_origin(url)));
        }
    }

    /// A request finished, failed or was cancelled.
    fn ended(&mut self, id: &str) {
        self.in_flight.remove(id);
        if self.ended.len() >= MAX_REQUESTS
            && let Some(oldest) = self.ended.pop_front()
        {
            self.early_failures.remove(&oldest);
        }
        self.ended.push_back(id.to_owned());
    }

    /// A request failed, and not because the page cancelled it.
    fn failed(&mut self, id: &str, error: &str, base_domain: &str) {
        self.ended(id);
        match self.requests.get(id).cloned() {
            Some(url) => self.report_failure(&url, error, base_domain),
            None => {
                self.early_failures.insert(id.to_owned(), error.to_owned());
            }
        }
    }

    fn report_failure(&mut self, url: &str, error: &str, base_domain: &str) {
        if let Some(host) = refused_by_this_browser(url, error, base_domain) {
            // Not the page's failure: this browser resolves no other host, so
            // a map's tiles or a CDN font can never load here.
            sc_log::log_verbose!(
                "the checking browser did not fetch {host}: it reaches only this server"
            );
            return;
        }
        Seen::push(
            &mut self.failed_requests,
            format!("failed {} ({error})", strip_origin(url)),
        );
    }
}

/// The requests in flight, in a stable order, at most a few.
fn in_flight(seen: &Seen) -> Vec<String> {
    const MAX: usize = 5;
    let mut requests: Vec<String> = seen.in_flight.values().cloned().collect();
    requests.sort();
    if requests.len() > MAX {
        let more = requests.len() - MAX;
        requests.truncate(MAX);
        requests.push(format!("and {more} more"));
    }
    requests
}

/// Where a browser call is, so that one that runs out of time can say.
#[derive(Default)]
struct Stage(Mutex<String>);

impl Stage {
    fn set(&self, what: impl Into<String>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = what.into();
    }

    fn get(&self) -> String {
        let at = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if at.is_empty() {
            "starting".to_owned()
        } else {
            at
        }
    }
}

/// A user as a message names them: their email, or their id.
fn user_label(user: &sc_auth::User) -> String {
    match user.get("email") {
        Some(sc_query::Value::Text(email)) => email.clone(),
        _ => user.id().to_string(),
    }
}

/// One run's context: its page, its session, and what its listeners saw.
struct RunPage {
    context: BrowserContextId,
    page: Page,
    /// The page's latest load, until chromiumoxide has seen it through. It
    /// starts no other on the page before then ([`ChromiumDriver::navigate`]).
    loading: Option<Loading>,
    /// The session and whose it is, made on the first call for that user.
    session: Option<(uuid::Uuid, String)>,
    /// The token the run's previews accept from this context.
    pass: String,
    /// Whom the last call was for (nobody, when signed out); `None` before the
    /// first.
    viewer: Option<Option<uuid::Uuid>>,
    /// The origins the cookies for the current mode have been set for.
    origins: Vec<String>,
    /// The refs its snapshots have handed out.
    refs: Refs,
    seen: Arc<Mutex<Seen>>,
    listeners: Vec<tokio::task::JoinHandle<()>>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for RunPage {
    fn drop(&mut self) {
        for listener in &self.listeners {
            listener.abort();
        }
    }
}

/// The server's headless Chromium.
pub struct ChromiumDriver {
    pub(super) config: DriverConfig,
    pub(super) sessions: Arc<SessionStore>,
    pub(super) apps: Arc<AppMounts>,
    browser: Arc<tokio::sync::Mutex<Option<Launched>>>,
    runs: Mutex<HashMap<uuid::Uuid, Arc<tokio::sync::Mutex<RunPage>>>>,
    permits: Arc<Semaphore>,
    /// The PDF renders' own turns (`--pdf-renders`).
    pub(super) pdf_permits: Arc<Semaphore>,
    /// Held from putting text on the clipboard to pasting it: the browser has
    /// one clipboard for every context.
    clipboard: tokio::sync::Mutex<()>,
}

impl ChromiumDriver {
    /// A driver that starts `config`'s browser on first use, creating sessions
    /// in `sessions` and letting them reach `apps`' previews.
    pub fn new(
        config: DriverConfig,
        sessions: Arc<SessionStore>,
        apps: Arc<AppMounts>,
    ) -> ChromiumDriver {
        let permits = Arc::new(Semaphore::new(config.contexts.max(1)));
        let pdf_permits = Arc::new(Semaphore::new(config.pdf_renders.max(1)));
        ChromiumDriver {
            config,
            sessions,
            apps,
            browser: Arc::new(tokio::sync::Mutex::new(None)),
            runs: Mutex::new(HashMap::new()),
            permits,
            pdf_permits,
            clipboard: tokio::sync::Mutex::new(()),
        }
    }

    /// The domain applications are served under, or `""` without one, which
    /// no host is under.
    pub(super) fn base_domain(&self) -> &str {
        self.config.base_domain.as_deref().unwrap_or_default()
    }

    /// The domain applications are served under, or the refusal of something
    /// that needs one.
    pub(super) fn needs_base_domain(&self, what: &str) -> Result<&str> {
        self.config.base_domain.as_deref().ok_or_else(|| {
            Error::config(format!(
                "{what} needs this server to serve applications on subdomains, and it has no \
                 base domain (`--base-domain`)"
            ))
        })
    }

    /// The origin a preview host is reached at through the loopback listener.
    pub fn origin(&self, host: &str) -> String {
        format!("https://{host}:{}", self.config.port)
    }

    /// The host a target's pages are on: the preview's, or the application's
    /// live one.
    pub fn host(&self, target: &BrowserTarget) -> String {
        match &target.preview {
            Some(preview) => preview.host.clone(),
            None if target.subdomain == sc_config::ROOT_SUBDOMAIN => self.base_domain().to_owned(),
            None => format!("{}.{}", target.subdomain, self.base_domain()),
        }
    }

    /// The id of the application `target` shows, which its session names.
    fn app_id(&self, target: &BrowserTarget) -> Result<uuid::Uuid> {
        self.apps
            .app_id(
                &target.subdomain,
                target
                    .preview
                    .as_ref()
                    .map(|preview| preview.label.as_str()),
            )
            .ok_or_else(|| {
                sc_error::Error::invalid(format!(
                    "no application is being served at `{}`",
                    target.subdomain
                ))
            })
    }

    /// Let this context's pass reach the target's preview, if it is one.
    fn allow(&self, target: &BrowserTarget, pass: &str) {
        if let Some(preview) = &target.preview {
            self.apps.allow_preview_token(RunId(preview.owner), pass);
        }
    }

    /// How many runs hold a context now.
    pub fn open_contexts(&self) -> usize {
        self.runs_lock().len()
    }

    /// Stop the browser, if it is running. For the server's shutdown.
    pub fn shutdown(&self) {
        if let Ok(mut browser) = self.browser.try_lock() {
            // `kill_on_drop` ends the process.
            browser.take();
        }
    }

    /// The arguments the browser is started with.
    fn launch_config(&self, profile: &std::path::Path) -> Result<BrowserConfig> {
        // Only this server resolves, and without a base domain nothing does:
        // a PDF's HTML is answered by interception (TODO-pdf §7.1).
        let rules = match &self.config.base_domain {
            Some(base) => format!("MAP *.{base} 127.0.0.1, MAP {base} 127.0.0.1, MAP * ~NOTFOUND"),
            None => "MAP * ~NOTFOUND".to_owned(),
        };
        let mut builder = BrowserConfig::builder()
            .chrome_executable(&self.config.executable)
            .respect_https_errors()
            .window_size(VIEWPORT.0, VIEWPORT.1)
            .viewport(Viewport {
                width: VIEWPORT.0,
                height: VIEWPORT.1,
                ..Viewport::default()
            })
            .request_timeout(Duration::from_secs(30))
            .launch_timeout(Duration::from_secs(30))
            .user_data_dir(profile)
            .arg(("host-resolver-rules", rules.as_str()))
            .arg((
                "ignore-certificate-errors-spki-list",
                self.config.certificate_pin.as_str(),
            ))
            .arg("no-proxy-server")
            .arg("disable-gpu");
        if !self.config.sandbox {
            builder = builder.no_sandbox();
        }
        builder
            .build()
            .map_err(|e| Error::config(format!("the browser could not be configured: {e}")))
    }

    /// The browser, started if it is not running.
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: an I/O pump for a child process or connection; it writes no rows, so there is no task scope to carry"
    )]
    pub(super) async fn launched(&self) -> Result<Arc<Browser>> {
        let mut guard = self.browser.lock().await;
        let dead = match guard.as_mut() {
            Some(launched) => launched.handler.is_finished(),
            None => true,
        };
        if dead {
            guard.take();
            // A profile of its own, gone with the process: nothing the browser
            // stores, cookies included, outlives it.
            let profile = std::env::temp_dir().join(format!(
                "feldspar-browser-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            ));
            let config = self.launch_config(&profile)?;
            // The one spawn not made with `sc_proc`: chromiumoxide starts the
            // browser itself, with this process's environment (security
            // review 2026-11, C3; listed in the system-authority inventory).
            #[allow(
                clippy::disallowed_methods,
                reason = "chromiumoxide starts the browser itself; this is the one place it does"
            )]
            let launched = Browser::launch(config).await;
            let (mut browser, mut handler) = launched.map_err(|e| {
                Error::config(format!(
                    "the browser at `{}` did not start: {e}",
                    self.config.executable.display()
                ))
            })?;
            let handler = tokio::spawn(async move {
                while let Some(event) = handler.next().await {
                    if event.is_err() {
                        break;
                    }
                }
            });
            sc_log::log_info!(
                "started the browser at {} for view_app and PDFs",
                self.config.executable.display()
            );
            let watchdog = browser
                .get_mut_child()
                .and_then(|child| child.inner.id())
                .and_then(|pid| watchdog(pid, &profile));
            *guard = Some(Launched {
                browser: Arc::new(browser),
                handler,
                watchdog,
            });
        }
        guard
            .as_ref()
            .map(|launched| launched.browser.clone())
            .ok_or_else(|| Error::msg("no browser"))
    }

    /// The requests the run's page has in flight, for a call that ran out of
    /// time; `None` when there are none, or the page is busy.
    fn still_in_flight(&self, context: uuid::Uuid) -> Option<String> {
        let page = self.runs_lock().get(&context)?.clone();
        let page = page.try_lock().ok()?;
        let seen = page.seen.lock().unwrap_or_else(|e| e.into_inner());
        let requests = in_flight(&seen);
        (!requests.is_empty()).then(|| requests.join(", "))
    }

    fn runs_lock(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<uuid::Uuid, Arc<tokio::sync::Mutex<RunPage>>>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The run's page, creating its context and session on first use.
    async fn run_page(
        &self,
        request: &BrowserRequest<'_>,
        deadline: Instant,
        stage: &Stage,
    ) -> Result<Arc<tokio::sync::Mutex<RunPage>>> {
        if let Some(page) = self.runs_lock().get(&request.context) {
            return Ok(page.clone());
        }
        // Up before the call's own time is, so this is what the caller reads.
        let left = deadline
            .saturating_duration_since(Instant::now())
            .saturating_sub(Duration::from_millis(500));
        let permit = tokio::time::timeout(left, self.permits.clone().acquire_owned())
            .await
            .map_err(|_| {
                Error::invalid(format!(
                    "the browser is busy: every browser context ({}) is in use by other runs \
                     (checklists, agents or terminals looking at an application); try again \
                     shortly",
                    self.config.contexts
                ))
            })?
            .map_err(|_| Error::msg("the browser is shutting down"))?;

        stage.set("starting the browser");
        let browser = self.launched().await?;
        stage.set("making a page in the browser, which other runs may be keeping busy");
        let context = browser
            .create_browser_context(CreateBrowserContextParams::default())
            .await
            .map_err(cdp)?;
        let page = blank_page(&browser, &context).await?;

        let pass = new_csrf_token();
        self.allow(request.target, &pass);
        let seen = Arc::new(Mutex::new(Seen::default()));
        let listeners = listen(&page, &seen, self.base_domain()).await?;
        let run_page = Arc::new(tokio::sync::Mutex::new(RunPage {
            context,
            page,
            loading: None,
            session: None,
            pass,
            viewer: None,
            origins: Vec::new(),
            refs: Refs::default(),
            seen,
            listeners,
            _permit: permit,
        }));
        self.runs_lock().insert(request.context, run_page.clone());
        Ok(run_page)
    }

    /// Open `url` in the run's page and wait for it to load. A note when it was
    /// opened and has not finished loading: what it still waits for.
    ///
    /// chromiumoxide runs one load of a page at a time and lets none be given
    /// up: a load whose caller stopped waiting keeps the next one from starting,
    /// for the 30 seconds it allows, and the next then fails as "Request timed
    /// out". So the load is a task of its own here, remembered until it is over,
    /// and a page that still has one is replaced before the next.
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: one protocol call to the browser; it writes no rows, so there is no task scope to carry"
    )]
    async fn navigate(
        &self,
        run: &mut RunPage,
        url: &str,
        deadline: Instant,
    ) -> Result<Option<String>> {
        if run.loading.take().is_some_and(|load| !load.is_finished()) {
            self.replace_page(run).await?;
        }
        let answered_before = {
            let mut seen = run.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.document.take()
        };
        let began = Instant::now();
        let limit = (began + LOAD_LIMIT).min(
            deadline
                .checked_sub(Duration::from_millis(1500))
                .unwrap_or(began),
        );
        let (page, to) = (run.page.clone(), url.to_owned());
        let load = run
            .loading
            .insert(tokio::spawn(async move { page.goto(to).await.map(|_| ()) }));

        let mut complete_since: Option<Instant> = None;
        let loaded = loop {
            match tokio::time::timeout(Duration::from_millis(500), &mut *load).await {
                Ok(done) => {
                    run.loading = None;
                    match done.map_err(|e| Error::msg(e.to_string()))? {
                        Ok(()) => break true,
                        Err(chromiumoxide::error::CdpError::Timeout) => break false,
                        Err(e) => {
                            return Err(Error::msg(format!(
                                "the browser could not open {url}: {e}"
                            )));
                        }
                    }
                }
                Err(_) if Instant::now() >= limit => break false,
                Err(_) => {}
            }
            let answered = run
                .seen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .document
                .is_some();
            if answered && ready_state(&run.page).await.as_deref() == Some("complete") {
                let since = *complete_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= COMPLETE_FOR {
                    break true;
                }
            } else {
                complete_since = None;
            }
        };
        let (answered, waiting) = {
            let mut seen = run.seen.lock().unwrap_or_else(|e| e.into_inner());
            let answered = seen.document.is_some();
            if loaded && !answered {
                // A move within the document, which no response answers.
                seen.document = answered_before;
            }
            let requests = in_flight(&seen);
            let waiting = if requests.is_empty() {
                "no request to this server is still in flight".to_owned()
            } else {
                format!("still in flight: {}", requests.join(", "))
            };
            (answered, waiting)
        };
        if loaded {
            settle(&run.page).await;
            return Ok(None);
        }
        let took = began.elapsed().as_secs();
        if !answered {
            return Err(Error::invalid(format!(
                "the browser could not open {url}: it had no answer after {took} seconds \
                 ({waiting})"
            )));
        }
        // The document is there, and may be all the caller came for; but a
        // script that blocks it leaves nothing to read.
        Ok(Some(format!(
            "the page had not finished loading after {took} seconds ({waiting})"
        )))
    }

    /// Give the run a new page in its own context: signed in as before, since
    /// cookies and local storage are the context's.
    async fn replace_page(&self, run: &mut RunPage) -> Result<()> {
        let browser = self.launched().await?;
        let page = blank_page(&browser, &run.context).await?;
        for listener in run.listeners.drain(..) {
            listener.abort();
        }
        {
            // The old page's requests end unheard, so none may be waited for.
            let mut seen = run.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.in_flight.clear();
        }
        run.listeners = listen(&page, &run.seen, self.base_domain()).await?;
        run.refs = Refs::default();
        let old = std::mem::replace(&mut run.page, page);
        old.close().await.map_err(cdp)?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    async fn act_in(
        &self,
        request: &BrowserRequest<'_>,
        deadline: Instant,
        stage: &Stage,
    ) -> Result<BrowserReport> {
        stage.set("waiting for a browser context, all of which other runs are using");
        let page = self.run_page(request, deadline, stage).await?;
        stage.set("waiting for the run's page, which another call is still using");
        let mut page = page.lock().await;
        let host = self.host(request.target);
        let origin = self.origin(&host);
        // Again on every call: a preview the idle sweep removed and a later
        // check mounted afresh has forgotten it.
        self.allow(request.target, &page.pass);

        let viewer = request.user.map(sc_auth::User::id);
        let switched = page.viewer.is_some_and(|was| was != viewer);
        page.viewer = Some(viewer);
        if switched {
            for visited in std::mem::take(&mut page.origins) {
                forget_session(&page.page, &visited).await?;
            }
        }
        if let Some(user) = request.user
            && page.session.as_ref().is_none_or(|(of, _)| *of != user.id())
        {
            if let Some((_, other)) = page.session.take() {
                self.sessions.logout(&other).await?;
            }
            // An application's page: that application's session (#15),
            // past the second factor by a named waiver — the run acts for
            // this user (security review 2026-11, §2).
            let who = sc_auth::FullyAuthenticated::waived(
                user.clone(),
                sc_auth::SecondFactorWaiver::BrowserDriver,
            );
            let scope = sc_auth::SessionScope::App(self.app_id(request.target)?);
            let whom = user_label(user);
            stage.set(format!("starting a session for {whom}"));
            let token = self
                .sessions
                .start(who, self.sessions.ttl(), scope)
                .await
                .map_err(|e| {
                    Error::msg(format!(
                        "could not start a session for {whom}: {}",
                        sc_error::format_chain(&e)
                    ))
                })?;
            page.session = Some((user.id(), token));
        }
        stage.set("setting the session's cookies");
        if !page.origins.contains(&origin) {
            let mut cookies = vec![(PREVIEW_COOKIE, page.pass.clone())];
            if let (Some(_), Some((_, session))) = (viewer, &page.session) {
                cookies.push((SESSION_COOKIE, session.clone()));
            }
            // A checklist run's context names its run, so what its pages send
            // is kept on the run's outbox (TODO-checklists C4.1). An agent's
            // context names no open run, and carries none.
            if sc_catalog::outbox::open_run(request.context).is_some() {
                cookies.push((
                    sc_catalog::outbox::CHECK_RUN_COOKIE,
                    request.context.to_string(),
                ));
            }
            for (name, value) in cookies {
                let cookie = CookieParam::builder()
                    .name(name)
                    .value(value)
                    .url(origin.clone())
                    .http_only(true)
                    .secure(true)
                    .same_site(CookieSameSite::Strict)
                    .build()
                    .map_err(Error::msg)?;
                page.page.set_cookie(cookie).await.map_err(cdp)?;
            }
            page.origins.push(origin.clone());
        }

        let mut note = None;
        stage.set(format!("`{}`", request.action.name()));
        let current = page.page.url().await.map_err(cdp)?.unwrap_or_default();
        let on_preview = host_of(&current) == Some(host.as_str());
        match &request.action {
            BrowserAction::Goto { path } => {
                let path = preview_path(path)?;
                stage.set(format!("loading {path}"));
                note = self
                    .navigate(&mut page, &format!("{origin}{path}"), deadline)
                    .await?;
                quiet(&page.seen, deadline).await;
            }
            action => {
                // Everything but `goto` acts on the page as it is; a page that
                // has not been opened on this preview yet is opened at `/`, and
                // one opened in the other mode is loaded again in this one.
                if !on_preview {
                    stage.set("loading / (no page of this application was open yet)");
                    note = self
                        .navigate(&mut page, &format!("{origin}/"), deadline)
                        .await?;
                    quiet(&page.seen, deadline).await;
                } else if switched {
                    stage.set("loading the page again for the other user");
                    note = self.navigate(&mut page, &current, deadline).await?;
                    quiet(&page.seen, deadline).await;
                }
                stage.set(format!("`{}` on the page", action.name()));
                match action {
                    BrowserAction::Click { element } => {
                        let node = element_node(&page, element, deadline).await?;
                        click(&page.page, node).await?;
                        settle(&page.page).await;
                        quiet(&page.seen, deadline).await;
                    }
                    BrowserAction::Fill { element, text } => {
                        let node = element_node(&page, element, deadline).await?;
                        // Typing into a `<select>` chooses nothing, silently.
                        if is_select(&page.page, node).await? {
                            select(&page.page, node, text).await?;
                            settle(&page.page).await;
                            quiet(&page.seen, deadline).await;
                        } else {
                            fill(&page.page, node, text).await?;
                        }
                    }
                    BrowserAction::Select { element, option } => {
                        let node = element_node(&page, element, deadline).await?;
                        select(&page.page, node, option).await?;
                        settle(&page.page).await;
                        quiet(&page.seen, deadline).await;
                    }
                    BrowserAction::Check { element, checked } => {
                        let node = element_node(&page, element, deadline).await?;
                        check(&page.page, node, *checked).await?;
                    }
                    BrowserAction::Press { key, element } => {
                        let chord: Chord = key.parse()?;
                        focus(&page, element.as_ref(), deadline).await?;
                        press(&page.page, &chord, None).await?;
                        settle(&page.page).await;
                        quiet(&page.seen, deadline).await;
                    }
                    BrowserAction::Type { text, element } => {
                        focus(&page, element.as_ref(), deadline).await?;
                        type_text(&page.page, text).await?;
                        settle(&page.page).await;
                        quiet(&page.seen, deadline).await;
                    }
                    BrowserAction::Paste { text, element } => {
                        focus(&page, element.as_ref(), deadline).await?;
                        {
                            let _clipboard = self.clipboard.lock().await;
                            paste(&page.page, text).await?;
                        }
                        settle(&page.page).await;
                        quiet(&page.seen, deadline).await;
                    }
                    BrowserAction::Drag { element, to } => {
                        let from = element_node(&page, element, deadline).await?;
                        let to = element_node(&page, to, deadline).await?;
                        drag(&page.page, from, to).await?;
                        settle(&page.page).await;
                        quiet(&page.seen, deadline).await;
                    }
                    BrowserAction::Upload { element, files } => {
                        let node = element_node(&page, element, deadline).await?;
                        upload(&page.page, node, files).await?;
                    }
                    BrowserAction::WaitFor {
                        text,
                        element,
                        timeout,
                    } => {
                        let until = (Instant::now() + *timeout).min(deadline);
                        let target = match element {
                            None => None,
                            Some(Element::Ref(r)) => Some(Awaited::Node(page.refs.node(r)?)),
                            Some(Element::Locator(l)) => Some(Awaited::Found(l)),
                        };
                        if !wait_for(&page.page, text.as_deref(), target, until).await? {
                            note = Some(format!(
                                "wait_for timed out after {:.0} seconds",
                                timeout.as_secs_f64()
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }

        // A page that left the preview is taken back.
        stage.set("reading the page");
        let now = page.page.url().await.map_err(cdp)?.unwrap_or_default();
        if host_of(&now) != Some(host.as_str()) {
            self.navigate(&mut page, &format!("{origin}/"), deadline)
                .await?;
            note = Some(format!(
                "the page tried to leave {host} for {now}; only this application is shown, \
                 so it was taken back to /"
            ));
        }

        let mut report = BrowserReport {
            url: page
                .page
                .url()
                .await
                .map_err(cdp)?
                .unwrap_or_default()
                .replacen(&format!(":{}", self.config.port), "", 1),
            note,
            ..BrowserReport::default()
        };
        match &request.action {
            BrowserAction::Screenshot { full_page } => {
                report.screenshot = Some(screenshot(&page.page, *full_page).await?);
            }
            BrowserAction::Inspect { locator } => {
                let nodes = ax_nodes(&page.page).await?;
                let tree = Tree::new(&nodes);
                if let Some(locator) = locator {
                    let found = find(&page.page, &tree, locator).await?;
                    if !found.iter().any(|(_, info)| info.visible) {
                        report.near = tree.near(locator);
                    }
                    report.elements = Some(found.into_iter().map(|(_, info)| info).collect());
                }
                report.text = Some(tree.visible_text());
            }
            _ => {
                let nodes = ax_nodes(&page.page).await?;
                let part = match request.within {
                    None => None,
                    Some(locator) => {
                        let found = find(&page.page, &Tree::new(&nodes), locator).await?;
                        let part = found.into_iter().find(|(_, info)| info.visible);
                        if part.is_none() {
                            let missing = format!(
                                "nothing on the page matches within: {locator}, so this is all \
                                 of it"
                            );
                            report.note = Some(match report.note.take() {
                                Some(note) => format!("{note}; {missing}"),
                                None => missing,
                            });
                        }
                        part.map(|(node, _)| node)
                    }
                };
                report.snapshot = Some(render(&nodes, &mut page.refs, part));
            }
        }
        let mut seen = page.seen.lock().unwrap_or_else(|e| e.into_inner());
        for line in std::mem::take(&mut seen.dialogs) {
            report.note = Some(match report.note.take() {
                Some(note) => format!("{note}; {line}"),
                None => line,
            });
        }
        report.console_errors = std::mem::take(&mut seen.console_errors);
        report.failed_requests = std::mem::take(&mut seen.failed_requests);
        report.status = seen.document.as_ref().map(|(_, status)| *status);
        report.pending_requests = Some(seen.in_flight.len());
        report.in_flight = in_flight(&seen);
        Ok(report)
    }
}

#[async_trait::async_trait]
impl BrowserDriver for ChromiumDriver {
    async fn act(&self, request: BrowserRequest<'_>) -> Result<BrowserReport> {
        self.needs_base_domain("view_app")?;
        let deadline = Instant::now() + request.timeout;
        let stage = Stage::default();
        match tokio::time::timeout(request.timeout, self.act_in(&request, deadline, &stage)).await {
            Ok(result) => result,
            // Where it was, and what the page was still loading: a slow
            // application and a stuck browser read differently.
            Err(_) => Err(Error::invalid(format!(
                "`{}` did not finish within {} seconds; it was {}{}",
                request.action.name(),
                request.timeout.as_secs(),
                stage.get(),
                self.still_in_flight(request.context)
                    .map(|requests| format!(". Requests still in flight: {requests}"))
                    .unwrap_or_default(),
            ))),
        }
    }

    fn close(&self, context: uuid::Uuid) {
        let Some(page) = self.runs_lock().remove(&context) else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let sessions = self.sessions.clone();
        let browser = self.browser.clone();
        runtime.spawn(async move {
            let page = page.lock().await;
            if let Some((_, session)) = &page.session
                && let Err(e) = sessions.logout(session).await
            {
                sc_log::log_warn!("{context}: its browser session could not be deleted: {e}");
            }
            let browser = browser.lock().await.as_ref().map(|l| l.browser.clone());
            if let Some(browser) = browser {
                let _ = browser.dispose_browser_context(page.context.clone()).await;
            }
        });
    }
}

/// A process that kills the browser once this process is gone — however it
/// went — and removes the browser's profile once the browser is gone. A browser
/// outliving a killed server would otherwise hold its memory, and its profile,
/// until the next reboot.
#[cfg(unix)]
fn watchdog(browser: u32, profile: &std::path::Path) -> Option<std::process::Child> {
    let script = format!(
        "while kill -0 {server} 2>/dev/null && kill -0 {browser} 2>/dev/null; do sleep 1; done; \
         kill -9 {browser} 2>/dev/null; sleep 1; rm -rf '{profile}'",
        server = std::process::id(),
        profile = profile.display().to_string().replace('\'', ""),
    );
    // Meant to outlive this process — it is what cleans up after a server
    // that was killed — so detached: not killed with the server, nor when the
    // handle is dropped. Its script holds only pids and a path from this
    // process.
    let mut watchdog = sc_proc::HostCommand::new(
        "sh",
        &BROWSER_WATCHDOG,
        sc_proc::Timeout::unbounded("ends when the server or the browser does"),
    );
    watchdog
        .flag_value("-c", &script)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    watchdog.spawn_detached().ok()
}

/// The browser's watchdog, the server's own.
#[cfg(unix)]
const BROWSER_WATCHDOG: sc_proc::SystemTask = sc_proc::SystemTask::new("browser watchdog");

#[cfg(not(unix))]
fn watchdog(_browser: u32, _profile: &std::path::Path) -> Option<std::process::Child> {
    None
}

/// A protocol failure, as an error the model can read.
/// Remove the session cookie from `origin`, and what the application may have
/// stored there about who is signed in. The preview pass stays.
async fn forget_session(page: &Page, origin: &str) -> Result<()> {
    page.execute(
        DeleteCookiesParams::builder()
            .name(SESSION_COOKIE)
            .url(origin)
            .build()
            .map_err(Error::msg)?,
    )
    .await
    .map_err(cdp)?;
    page.execute(
        ClearDataForOriginParams::builder()
            .origin(origin)
            .storage_types("local_storage,session_storage,indexeddb,cache_storage,service_workers")
            .build()
            .map_err(Error::msg)?,
    )
    .await
    .map_err(cdp)?;
    Ok(())
}

fn cdp(e: chromiumoxide::error::CdpError) -> Error {
    Error::msg(format!("the browser reported: {e}"))
}

/// The host of a URL, without its port.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    Some(authority.split(':').next().unwrap_or(authority))
}

/// Whether `url` is an HTTP request to this server — the base domain or a name
/// under it — so one the page is waiting on.
fn reaches_this_server(url: &str, base_domain: &str) -> bool {
    let http = url.starts_with("http://") || url.starts_with("https://");
    http && host_of(url).is_some_and(|host| {
        host == base_domain
            || host
                .strip_suffix(base_domain)
                .is_some_and(|sub| sub.ends_with('.'))
    })
}

/// The host of a request that failed only because this browser resolves no
/// name outside the base domain (`MAP * ~NOTFOUND`, [`ChromiumDriver::launch_config`]):
/// the page asked for another site — map tiles, a CDN — which in production
/// its visitors' browsers would reach. `None` for any other failure, which is
/// the page's.
fn refused_by_this_browser<'u>(url: &'u str, error: &str, base_domain: &str) -> Option<&'u str> {
    if error != "net::ERR_NAME_NOT_RESOLVED" {
        return None;
    }
    let host = host_of(url)?;
    (!host.is_empty() && !reaches_this_server(url, base_domain)).then_some(host)
}

/// Whether a response is a `whoami` saying nobody is signed in. A generated
/// application asks on every load (the scaffold's `src/auth.tsx`), and a 401 is
/// how a guest's page learns it is a guest — the ordinary case, not a failed
/// request. Whatever the REST mount, the endpoint's last segment is `whoami`.
fn signed_out_answer(status: u16, url: &str) -> bool {
    let path = strip_origin(url);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    status == 401 && path.ends_with("/whoami")
}

/// A `goto` target: a path on the preview, and nothing else.
fn preview_path(path: &str) -> Result<String> {
    let path = path.trim();
    if path.contains("://") || path.starts_with("//") || !path.starts_with('/') {
        return Err(Error::invalid(format!(
            "`goto` takes a path on this application, starting with `/`, not `{path}`; \
             only this application is shown"
        )));
    }
    Ok(path.to_owned())
}

/// A load under way, run by a task of its own.
type Loading = tokio::task::JoinHandle<Result<(), chromiumoxide::error::CdpError>>;

/// How long a page may take to load before the call goes on without the rest
/// of it: what chromiumoxide itself allows a load.
const LOAD_LIMIT: Duration = Duration::from_secs(29);

/// How long a document may have been complete without chromiumoxide having said
/// that its load is over. It waits for every frame of the page too, and does
/// not always hear of one that came or went while it did.
const COMPLETE_FOR: Duration = Duration::from_secs(2);

/// A new page in `context`.
async fn blank_page(browser: &Browser, context: &BrowserContextId) -> Result<Page> {
    let target = CreateTargetParams::builder()
        .url("about:blank")
        .browser_context_id(context.clone())
        .build()
        .map_err(Error::msg)?;
    let page = browser.new_page(target).await.map_err(cdp)?;
    // Only one page of a browser has the focus. Each of these acts as if it
    // had: a page without it is told nothing of `focus` and may not use the
    // clipboard.
    page.execute(SetFocusEmulationEnabledParams::new(true))
        .await
        .map_err(cdp)?;
    Ok(page)
}

/// How far the page's document is, when it answers.
async fn ready_state(page: &Page) -> Option<String> {
    let asked = tokio::time::timeout(Duration::from_secs(1), page.evaluate("document.readyState"));
    asked.await.ok()?.ok()?.into_value::<String>().ok()
}

/// Give an action's consequences a moment: a navigation it started, a render.
async fn settle(page: &Page) {
    tokio::time::sleep(Duration::from_millis(250)).await;
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        let ready = page
            .evaluate("document.readyState")
            .await
            .ok()
            .and_then(|r| r.into_value::<String>().ok());
        if ready.as_deref() == Some("complete") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Wait, for a few seconds at most, until the page has stopped asking this
/// server for things: a route's own chunk, then the rows it shows. `load` fires
/// before either, so a snapshot taken then shows an empty page.
async fn quiet(seen: &Mutex<Seen>, deadline: Instant) {
    let limit = Instant::now() + Duration::from_secs(4);
    let until = deadline
        .checked_sub(Duration::from_secs(1))
        .map_or(limit, |d| d.min(limit));
    let mut idle = 0;
    while idle < 3 && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let busy = !seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight
            .is_empty();
        idle = if busy { 0 } else { idle + 1 };
    }
}

/// Whether a node is a `<select>`.
async fn is_select(page: &Page, node: i64) -> Result<bool> {
    let is = call_on(
        page,
        node,
        "function() { return this instanceof HTMLSelectElement; }",
    )
    .await?;
    Ok(is == serde_json::Value::Bool(true))
}

/// Whether a node is still in the page: one a framework replaced is not, though
/// it may still be scripted.
async fn connected(page: &Page, node: i64) -> bool {
    call_on(page, node, "function() { return this.isConnected; }")
        .await
        .is_ok_and(|v| v == serde_json::Value::Bool(true))
}

/// Why a node could not be clicked: it is gone, or it has no box.
async fn unclickable(page: &Page, node: i64, e: chromiumoxide::error::CdpError) -> Error {
    if connected(page, node).await {
        return Error::invalid(
            "that element is on the page but takes up no room there, so there is nothing to \
             click: it is hidden, or it is an <option>, which `select` chooses by naming its \
             <select>",
        );
    }
    stale(e)
}

/// Bring a node into view.
async fn scroll_to(page: &Page, node: i64) -> Result<()> {
    let scroll = ScrollIntoViewIfNeededParams::builder()
        .backend_node_id(BackendNodeId::new(node))
        .build();
    match page.execute(scroll).await {
        Ok(_) => Ok(()),
        Err(e) => Err(unclickable(page, node, e).await),
    }
}

/// The middle of a node, where it is in the viewport now.
async fn middle(page: &Page, node: i64) -> Result<Point> {
    let id = BackendNodeId::new(node);
    let boxed = GetBoxModelParams::builder().backend_node_id(id).build();
    let model = match page.execute(boxed).await {
        Ok(answer) => answer.result.model,
        Err(e) => return Err(unclickable(page, node, e).await),
    };
    let quad = model.content.inner();
    let (x, y) = (
        (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0,
        (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0,
    );
    Ok(Point { x, y })
}

/// Click the middle of a node, scrolled into view.
async fn click(page: &Page, node: i64) -> Result<()> {
    scroll_to(page, node).await?;
    let at = middle(page, node).await?;
    page.click(at).await.map_err(cdp)?;
    Ok(())
}

/// How many moves a drag makes on its way. Libraries that drag by mouse or
/// pointer events start one only after the pointer has moved a little.
const DRAG_STEPS: u32 = 8;

/// Drag the middle of one node to the middle of another with the mouse.
///
/// A page that drags by mouse or pointer events is served by those alone. For
/// a `draggable` element the browser starts a drag of its own, which a headless
/// one has no desktop to carry out: it is intercepted and its drag events sent
/// to the target instead.
async fn drag(page: &Page, from: i64, to: i64) -> Result<()> {
    scroll_to(page, to).await?;
    scroll_to(page, from).await?;
    let (start, end) = (middle(page, from).await?, middle(page, to).await?);
    let view = page
        .evaluate("[innerWidth, innerHeight]")
        .await
        .map_err(cdp)?
        .into_value::<(f64, f64)>()
        .unwrap_or((f64::from(VIEWPORT.0), f64::from(VIEWPORT.1)));
    if !(0.0..view.0).contains(&end.x) || !(0.0..view.1).contains(&end.y) {
        return Err(Error::invalid(
            "the two elements are too far apart to be on the screen at once, so one cannot be \
             dragged to the other",
        ));
    }
    let mut started = page
        .event_listener::<EventDragIntercepted>()
        .await
        .map_err(cdp)?;
    page.execute(SetInterceptDragsParams::new(true))
        .await
        .map_err(cdp)?;
    let outcome = drag_between(page, start, end, &mut started).await;
    // Whatever happened, the next action finds the mouse as usual.
    let restored = page.execute(SetInterceptDragsParams::new(false)).await;
    outcome?;
    restored.map_err(cdp)?;
    Ok(())
}

async fn drag_between(
    page: &Page,
    start: Point,
    end: Point,
    started: &mut chromiumoxide::listeners::EventStream<EventDragIntercepted>,
) -> Result<()> {
    let mouse = |kind: DispatchMouseEventType, at: Point, held: i64| {
        DispatchMouseEventParams::builder()
            .r#type(kind)
            .x(at.x)
            .y(at.y)
            .button(MouseButton::Left)
            .buttons(held)
            .click_count(1)
            .build()
            .map_err(Error::msg)
    };
    page.move_mouse(start).await.map_err(cdp)?;
    page.execute(mouse(DispatchMouseEventType::MousePressed, start, 1)?)
        .await
        .map_err(cdp)?;
    let mut data = None;
    for step in 1..=DRAG_STEPS {
        let part = f64::from(step) / f64::from(DRAG_STEPS);
        let at = Point {
            x: start.x + (end.x - start.x) * part,
            y: start.y + (end.y - start.y) * part,
        };
        page.execute(mouse(DispatchMouseEventType::MouseMoved, at, 1)?)
            .await
            .map_err(cdp)?;
        // Said within moments of the move that started it, or not at all.
        if let Ok(Some(event)) =
            tokio::time::timeout(Duration::from_millis(40), started.next()).await
        {
            data = Some(event.data.clone());
            break;
        }
    }
    if let Some(data) = data {
        for kind in [
            DispatchDragEventType::DragEnter,
            DispatchDragEventType::DragOver,
            DispatchDragEventType::Drop,
        ] {
            page.execute(
                DispatchDragEventParams::builder()
                    .r#type(kind)
                    .x(end.x)
                    .y(end.y)
                    .data(data.clone())
                    .build()
                    .map_err(Error::msg)?,
            )
            .await
            .map_err(cdp)?;
        }
    }
    page.execute(mouse(DispatchMouseEventType::MouseReleased, end, 0)?)
        .await
        .map_err(cdp)?;
    Ok(())
}

/// Replace a field's value with `text`, as typing would.
async fn fill(page: &Page, node: i64, text: &str) -> Result<()> {
    let object = page
        .execute(
            ResolveNodeParams::builder()
                .backend_node_id(BackendNodeId::new(node))
                .build(),
        )
        .await
        .map_err(stale)?
        .result
        .object;
    let object_id = object
        .object_id
        .ok_or_else(|| Error::invalid("that element cannot be filled"))?;
    // Clear through the native setter, so a framework's controlled input sees
    // the change, then type.
    let clear = CallFunctionOnParams::builder()
        .object_id(object_id)
        .function_declaration(
            "function() { this.focus(); \
               const proto = Object.getPrototypeOf(this); \
               const desc = Object.getOwnPropertyDescriptor(proto, 'value'); \
               if (desc && desc.set) { desc.set.call(this, ''); } \
               else if (this.isContentEditable) { this.textContent = ''; } \
               this.dispatchEvent(new Event('input', { bubbles: true })); }",
        )
        .build()
        .map_err(Error::msg)?;
    page.execute(clear).await.map_err(cdp)?;
    page.execute(InsertTextParams::new(text))
        .await
        .map_err(cdp)?;
    Ok(())
}

/// Focus `element`, when the action names one; without, the keys go to
/// whatever has the focus.
async fn focus(page: &RunPage, element: Option<&Element>, deadline: Instant) -> Result<()> {
    if let Some(element) = element {
        let node = element_node(page, element, deadline).await?;
        call_on(&page.page, node, "function() { this.focus(); }").await?;
    }
    Ok(())
}

/// Press and release a chord in the focused element.
async fn press(page: &Page, chord: &Chord, command: Option<&str>) -> Result<()> {
    for event in chord.events(command)? {
        page.execute(event).await.map_err(cdp)?;
    }
    Ok(())
}

/// Type `text` at the caret, a key at a time. A character the keyboard has no
/// key for is inserted as an input method would.
async fn type_text(page: &Page, text: &str) -> Result<()> {
    for c in text.replace("\r\n", "\n").chars() {
        match typing(c) {
            Some(chord) => press(page, &chord, None).await?,
            None => {
                page.execute(InsertTextParams::new(c.to_string()))
                    .await
                    .map_err(cdp)?;
            }
        }
    }
    Ok(())
}

/// Put `text` on the clipboard and press the paste key, so the page is sent a
/// `paste` event the browser made and the default action follows.
async fn paste(page: &Page, text: &str) -> Result<()> {
    let text = serde_json::to_string(text).map_err(|e| Error::msg(e.to_string()))?;
    // A copy whose data is given in its event: it needs neither a selection nor
    // the clipboard permission, and leaves the page's focus alone. The page's
    // own `copy` handlers are not told.
    let copied = page
        .execute(
            EvaluateParams::builder()
                .expression(format!(
                    "(() => {{ let done = false; \
                       const put = (e) => {{ e.stopImmediatePropagation(); e.preventDefault(); \
                         e.clipboardData.setData('text/plain', {text}); done = true; }}; \
                       window.addEventListener('copy', put, true); \
                       try {{ document.execCommand('copy'); }} \
                       finally {{ window.removeEventListener('copy', put, true); }} \
                       return done; }})()"
                ))
                .user_gesture(true)
                .return_by_value(true)
                .build()
                .map_err(Error::msg)?,
        )
        .await
        .map_err(cdp)?
        .result
        .result
        .value;
    if copied != Some(serde_json::Value::Bool(true)) {
        return Err(Error::msg(
            "the browser did not let the text be put on its clipboard",
        ));
    }
    let (key, command) = match cfg!(target_os = "macos") {
        // A Mac's menu pastes, and a headless browser has none.
        true => ("Meta+v", Some("paste")),
        false => ("Control+v", None),
    };
    press(page, &key.parse()?, command).await
}

/// The element a `wait_for` waits for.
#[derive(Clone, Copy)]
enum Awaited<'a> {
    /// A ref's node.
    Node(i64),
    /// Whatever a locator finds.
    Found(&'a Locator),
}

/// Wait until `text` is in the page and `target` is shown. `false` on timeout.
/// The text matches as a locator's does: a label styled with `text-transform`
/// reads "TOTAL" in the page and "Total" in its source.
async fn wait_for(
    page: &Page,
    text: Option<&str>,
    target: Option<Awaited<'_>>,
    until: Instant,
) -> Result<bool> {
    let probe = text.map(|t| {
        format!(
            "!!(document.body && document.body.innerText.replace(/\\s+/g, ' ').toLowerCase()\
             .includes({}.toLowerCase()))",
            serde_json::to_string(&t.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default()
        )
    });
    loop {
        let text_ok = match &probe {
            Some(probe) => page
                .evaluate(probe.as_str())
                .await
                .ok()
                .and_then(|r| r.into_value::<bool>().ok())
                .unwrap_or(false),
            None => true,
        };
        let node_ok = match target {
            Some(Awaited::Found(locator)) => {
                let nodes = ax_nodes(page).await?;
                let found = find(page, &Tree::new(&nodes), locator).await?;
                found.iter().any(|(_, info)| info.visible)
            }
            Some(Awaited::Node(node)) => page
                .execute(
                    GetBoxModelParams::builder()
                        .backend_node_id(BackendNodeId::new(node))
                        .build(),
                )
                .await
                .is_ok(),
            None => true,
        };
        if text_ok && node_ok {
            return Ok(true);
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A ref whose element is gone.
fn stale(e: chromiumoxide::error::CdpError) -> Error {
    Error::invalid(format!(
        "that element is no longer on the page ({e}); take a snapshot for fresh refs"
    ))
}

/// The page's accessibility tree.
async fn ax_nodes(page: &Page) -> Result<Vec<AxNode>> {
    let tree = page
        .execute(GetFullAxTreeParams::default())
        .await
        .map_err(cdp)?
        .result
        .nodes;
    let json = serde_json::to_value(tree).map_err(|e| Error::msg(e.to_string()))?;
    serde_json::from_value(json).map_err(|e| Error::msg(format!("accessibility tree: {e}")))
}

/// The DOM node an action's element names: a snapshot's ref, or the
/// one element a locator finds, waited for until `deadline`.
async fn element_node(page: &RunPage, element: &Element, deadline: Instant) -> Result<i64> {
    match element {
        Element::Ref(reference) => {
            let node = page.refs.node(reference)?;
            if !connected(&page.page, node).await {
                return Err(Error::invalid(format!(
                    "`{reference}` is from an older snapshot: its element is no longer on the \
                     page (removed, or rendered again as a new one); take a snapshot for fresh \
                     refs"
                )));
            }
            Ok(node)
        }
        Element::Locator(locator) => resolve(&page.page, locator, deadline).await,
    }
}

/// The one element `locator` finds, waiting for it until `deadline`. Visible
/// elements are preferred: a hidden one is chosen only when nothing visible
/// matches (a styled file input is hidden behind its button). Several matches
/// are an error naming them.
async fn resolve(page: &Page, locator: &Locator, deadline: Instant) -> Result<i64> {
    // Leave a moment of the call's time for the action itself.
    let until = deadline
        .checked_sub(Duration::from_millis(500))
        .unwrap_or(deadline);
    loop {
        let nodes = ax_nodes(page).await?;
        let found = find(page, &Tree::new(&nodes), locator).await?;
        let visible: Vec<&(i64, ElementInfo)> = found.iter().filter(|(_, i)| i.visible).collect();
        let candidates: Vec<&(i64, ElementInfo)> = if visible.is_empty() {
            found.iter().collect()
        } else {
            visible
        };
        match candidates.as_slice() {
            [(node, _)] => return Ok(*node),
            [] => {}
            many => {
                let named: Vec<String> = many
                    .iter()
                    .take(5)
                    .map(|(_, i)| format!("{} {:?}", i.role, i.name))
                    .collect();
                return Err(Error::invalid(format!(
                    "`{locator}` matches {} elements ({}{}); make it name one, e.g. by quoting \
                     the whole name",
                    many.len(),
                    named.join(", "),
                    if many.len() > 5 { ", …" } else { "" }
                )));
            }
        }
        if Instant::now() >= until {
            let near = Tree::new(&nodes).near(locator);
            let meant = if near.is_empty() {
                String::new()
            } else {
                format!("; did you mean {}?", near.join(" or "))
            };
            return Err(Error::invalid(format!(
                "no element matches `{locator}`{meant}"
            )));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The elements `locator` finds now, described.
async fn find(page: &Page, tree: &Tree<'_>, locator: &Locator) -> Result<Vec<(i64, ElementInfo)>> {
    let nodes = match locator.selector() {
        Some(selector) => query_all(page, &selector).await?,
        None => tree.find(locator),
    };
    Ok(nodes.into_iter().map(|n| (n, tree.describe(n))).collect())
}

/// The DOM nodes a CSS selector matches, as backend node ids.
async fn query_all(page: &Page, selector: &str) -> Result<Vec<i64>> {
    let root = page
        .execute(GetDocumentParams::builder().depth(0).build())
        .await
        .map_err(cdp)?
        .result
        .root
        .node_id;
    let ids = page
        .execute(QuerySelectorAllParams::new(root, selector))
        .await
        .map_err(|e| {
            Error::invalid(format!(
                "`{selector}` is not a CSS selector the page takes ({e})"
            ))
        })?
        .result
        .node_ids;
    let mut out = Vec::new();
    for id in ids {
        let node = page
            .execute(DescribeNodeParams::builder().node_id(id).build())
            .await
            .map_err(cdp)?
            .result
            .node;
        out.push(*node.backend_node_id.inner());
    }
    Ok(out)
}

/// Call `function` on a DOM node, and return what it returns.
async fn call_on(page: &Page, node: i64, function: &str) -> Result<serde_json::Value> {
    let object_id = page
        .execute(
            ResolveNodeParams::builder()
                .backend_node_id(BackendNodeId::new(node))
                .build(),
        )
        .await
        .map_err(stale)?
        .result
        .object
        .object_id
        .ok_or_else(|| Error::invalid("that element cannot be scripted"))?;
    let call = CallFunctionOnParams::builder()
        .object_id(object_id)
        .function_declaration(function)
        .return_by_value(true)
        .build()
        .map_err(Error::msg)?;
    let result = page.execute(call).await.map_err(cdp)?.result;
    if let Some(details) = result.exception_details {
        return Err(Error::invalid(format!("the page threw: {}", details.text)));
    }
    Ok(result.result.value.unwrap_or(serde_json::Value::Null))
}

/// Choose an option of a `<select>`, by value or by text, as a person would:
/// with `input` and `change` events.
async fn select(page: &Page, node: i64, option: &str) -> Result<()> {
    let option = serde_json::to_string(option).map_err(|e| Error::msg(e.to_string()))?;
    let outcome = call_on(
        page,
        node,
        &format!(
            "function() {{ const want = {option}; \
               if (!(this instanceof HTMLSelectElement)) return 'that element is not a select'; \
               const options = Array.from(this.options); \
               const o = options.find(o => o.value === want) \
                 || options.find(o => o.text.trim().toLowerCase() === want.trim().toLowerCase()); \
               if (!o) return 'it has no option ' + JSON.stringify(want) + '; it has ' \
                 + options.map(o => JSON.stringify(o.text.trim())).join(', '); \
               const desc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value'); \
               desc.set.call(this, o.value); \
               this.dispatchEvent(new Event('input', {{ bubbles: true }})); \
               this.dispatchEvent(new Event('change', {{ bubbles: true }})); \
               return ''; }}"
        ),
    )
    .await?;
    match outcome.as_str() {
        Some("") => Ok(()),
        Some(why) => Err(Error::invalid(why.to_owned())),
        None => Ok(()),
    }
}

/// Whether a checkbox, radio or switch is checked; `None` for anything else.
async fn checked(page: &Page, node: i64) -> Result<Option<bool>> {
    Ok(call_on(
        page,
        node,
        "function() { if (typeof this.checked === 'boolean' \
           && (this.type === 'checkbox' || this.type === 'radio')) return this.checked; \
           const a = this.getAttribute('aria-checked'); \
           return a === null ? null : a === 'true'; }",
    )
    .await?
    .as_bool())
}

/// Make a checkbox checked or not, clicking it only when it is not so already.
async fn check(page: &Page, node: i64, want: bool) -> Result<()> {
    let Some(now) = checked(page, node).await? else {
        return Err(Error::invalid(
            "that element is not a checkbox, radio or switch",
        ));
    };
    if now == want {
        return Ok(());
    }
    click(page, node).await?;
    settle(page).await;
    if checked(page, node).await? != Some(want) {
        return Err(Error::invalid(format!(
            "clicking it did not make it {}",
            if want { "checked" } else { "unchecked" }
        )));
    }
    Ok(())
}

/// Set a file input's files.
async fn upload(page: &Page, node: i64, files: &[PathBuf]) -> Result<()> {
    let files: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    page.execute(
        SetFileInputFilesParams::builder()
            .files(files)
            .backend_node_id(BackendNodeId::new(node))
            .build()
            .map_err(Error::msg)?,
    )
    .await
    .map_err(|e| Error::invalid(format!("that element does not take files ({e})")))?;
    Ok(())
}

/// A JPEG of the page, capped in size.
async fn screenshot(page: &Page, full_page: bool) -> Result<Vec<u8>> {
    for (quality, full) in [(70, full_page), (40, full_page), (40, false)] {
        let shot = page
            .screenshot(
                ScreenshotParams::builder()
                    .format(CaptureScreenshotFormat::Jpeg)
                    .quality(quality)
                    .full_page(full)
                    .build(),
            )
            .await
            .map_err(cdp)?;
        if shot.len() <= MAX_SCREENSHOT_BYTES {
            return Ok(shot);
        }
    }
    Err(Error::invalid(
        "the page is too large to screenshot; take a snapshot instead",
    ))
}

/// Start collecting the page's console errors and failed requests.
#[allow(
    clippy::disallowed_methods,
    reason = "tokio::spawn: CDP event listeners for one page; they write no rows, so there is no task scope to carry"
)]
async fn listen(
    page: &Page,
    seen: &Arc<Mutex<Seen>>,
    base_domain: &str,
) -> Result<Vec<tokio::task::JoinHandle<()>>> {
    let lock = |seen: &Arc<Mutex<Seen>>| {
        let seen = seen.clone();
        move |f: &mut dyn FnMut(&mut Seen)| f(&mut seen.lock().unwrap_or_else(|e| e.into_inner()))
    };
    let mut tasks = Vec::new();

    let mut console = page
        .event_listener::<EventConsoleApiCalled>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    tasks.push(tokio::spawn(async move {
        while let Some(event) = console.next().await {
            if event.r#type != ConsoleApiCalledType::Error {
                continue;
            }
            let text = event
                .args
                .iter()
                .map(describe)
                .collect::<Vec<_>>()
                .join(" ");
            with(&mut |s| Seen::push(&mut s.console_errors, format!("console.error: {text}")));
        }
    }));

    // A page with a dialog open does nothing else, a navigation included, so
    // each is answered at once: leaving is allowed, a question is declined.
    let mut dialogs = page
        .event_listener::<EventJavascriptDialogOpening>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    let answering = page.clone();
    tasks.push(tokio::spawn(async move {
        while let Some(event) = dialogs.next().await {
            let (accept, line) = answer_dialog(&event.r#type, &event.message);
            with(&mut |s| Seen::push(&mut s.dialogs, line.clone()));
            if let Err(e) = answering
                .execute(HandleJavaScriptDialogParams::new(accept))
                .await
            {
                sc_log::log_verbose!("answering a page's dialog failed: {e}");
            }
        }
    }));

    let mut thrown = page
        .event_listener::<EventExceptionThrown>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    tasks.push(tokio::spawn(async move {
        while let Some(event) = thrown.next().await {
            let details = &event.exception_details;
            let what = details
                .exception
                .as_ref()
                .and_then(|e| e.description.clone())
                .unwrap_or_else(|| details.text.clone());
            let what = what.lines().next().unwrap_or_default().to_owned();
            let at = details
                .url
                .as_deref()
                .map(|u| format!(" at {}:{}", strip_origin(u), details.line_number + 1))
                .unwrap_or_default();
            with(&mut |s| Seen::push(&mut s.console_errors, format!("uncaught {what}{at}")));
        }
    }));

    let mut sent = page
        .event_listener::<EventRequestWillBeSent>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    let ours = base_domain.to_owned();
    tasks.push(tokio::spawn(async move {
        while let Some(event) = sent.next().await {
            let url = &event.request.url;
            // A stream that stays open by design never finishes, so counting
            // it would keep the network from ever being idle.
            let endless = matches!(
                event.r#type,
                Some(ResourceType::EventSource | ResourceType::WebSocket | ResourceType::Ping)
            );
            // Nor one that is not a request to this server: a `data:` image
            // is not network at all (Chromium may never say it finished), and
            // another site's never resolves here, and may never be reported
            // either way once the page gives up on it.
            let endless = endless || !reaches_this_server(url, &ours);
            with(&mut |s| {
                s.sent(
                    event.request_id.inner(),
                    &event.request.method,
                    url,
                    !endless,
                    &ours,
                );
            });
        }
    }));

    let mut finished = page
        .event_listener::<EventLoadingFinished>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    tasks.push(tokio::spawn(async move {
        while let Some(event) = finished.next().await {
            with(&mut |s| s.ended(event.request_id.inner()));
        }
    }));

    let mut responses = page
        .event_listener::<EventResponseReceived>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    tasks.push(tokio::spawn(async move {
        while let Some(event) = responses.next().await {
            let status = u16::try_from(event.response.status).unwrap_or(0);
            let url = event.response.url.clone();
            let document = event.r#type == ResourceType::Document;
            with(&mut |s| {
                if document {
                    s.document = Some((url.clone(), status));
                }
                if status >= 400 && !signed_out_answer(status, &url) {
                    Seen::push(
                        &mut s.failed_requests,
                        format!("{status} {}", strip_origin(&url)),
                    );
                }
            });
        }
    }));

    let mut failures = page
        .event_listener::<EventLoadingFailed>()
        .await
        .map_err(cdp)?;
    let with = lock(seen);
    let base_domain = base_domain.to_owned();
    tasks.push(tokio::spawn(async move {
        while let Some(event) = failures.next().await {
            let id = event.request_id.inner();
            with(&mut |s| {
                if event.canceled == Some(true) {
                    s.ended(id);
                } else {
                    s.failed(id, &event.error_text, &base_domain);
                }
            });
        }
    }));
    Ok(tasks)
}

/// Whether to accept a dialog, and what to tell whoever is looking at the page.
fn answer_dialog(kind: &DialogType, message: &str) -> (bool, String) {
    match kind {
        DialogType::Beforeunload => (
            true,
            "the page asked whether to leave it (`beforeunload`), and was left: what was not \
             saved is gone"
                .to_owned(),
        ),
        DialogType::Alert => (true, format!("the page showed alert({message:?})")),
        DialogType::Confirm => (
            false,
            format!("the page asked confirm({message:?}), answered Cancel"),
        ),
        DialogType::Prompt => (
            false,
            format!("the page asked prompt({message:?}), answered Cancel"),
        ),
    }
}

/// A console argument as text.
fn describe(object: &RemoteObject) -> String {
    match (&object.value, &object.description) {
        (Some(serde_json::Value::String(s)), _) => s.clone(),
        (Some(other), _) => other.to_string(),
        (None, Some(description)) => description.lines().next().unwrap_or_default().to_owned(),
        (None, None) => String::new(),
    }
}

/// A URL with its scheme and host taken off, when it has them.
fn strip_origin(url: &str) -> String {
    match url.split_once("://") {
        Some((_, rest)) => match rest.find('/') {
            Some(i) => rest[i..].to_owned(),
            None => "/".to_owned(),
        },
        None => url.to_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const BASE: &str = "example.com";
    const FONT: &str = "https://shop.example.com:4000/assets/plex.woff2";

    #[test]
    fn a_request_seen_to_finish_before_it_is_seen_sent_is_not_in_flight() {
        let mut seen = Seen::default();
        seen.sent("1", "GET", FONT, true, BASE);
        assert_eq!(in_flight(&seen), ["GET /assets/plex.woff2"]);
        seen.ended("1");
        assert!(seen.in_flight.is_empty());

        seen.ended("2");
        seen.sent("2", "GET", FONT, true, BASE);
        assert!(seen.in_flight.is_empty(), "{:?}", seen.in_flight);

        // A redirected request is sent again under its id, and ends once.
        seen.ended("3");
        seen.sent("3", "GET", "https://shop.example.com/old", true, BASE);
        seen.sent("3", "GET", FONT, true, BASE);
        assert!(seen.in_flight.is_empty(), "{:?}", seen.in_flight);
        assert!(seen.failed_requests.is_empty());
    }

    #[test]
    fn a_failure_seen_before_its_request_is_reported_by_url() {
        let mut seen = Seen::default();
        seen.failed("1", "net::ERR_FAILED", BASE);
        assert!(seen.failed_requests.is_empty());
        seen.sent("1", "GET", FONT, true, BASE);
        assert_eq!(
            seen.failed_requests,
            ["failed /assets/plex.woff2 (net::ERR_FAILED)"]
        );
        assert!(seen.in_flight.is_empty());

        // Another site, which this browser never reaches, is still excused.
        seen.failed("2", "net::ERR_NAME_NOT_RESOLVED", BASE);
        seen.sent("2", "GET", "https://tiles.example.org/1.png", false, BASE);
        assert_eq!(seen.failed_requests.len(), 1, "{:?}", seen.failed_requests);
    }

    #[test]
    fn what_is_remembered_of_requests_is_bounded() {
        let mut seen = Seen::default();
        seen.sent("open", "GET", FONT, true, BASE);
        for n in 0..3 * MAX_REQUESTS {
            seen.sent(&n.to_string(), "GET", FONT, true, BASE);
            seen.ended(&n.to_string());
            seen.failed(&format!("unsent-{n}"), "net::ERR_FAILED", BASE);
        }
        assert!(seen.requests.len() <= MAX_REQUESTS + 1);
        assert!(seen.ended.len() <= MAX_REQUESTS);
        assert!(seen.early_failures.len() <= MAX_REQUESTS);
        assert!(seen.requests.contains_key("open"));
        assert_eq!(seen.in_flight.len(), 1);
    }

    #[test]
    fn goto_takes_a_path_and_nothing_else() {
        assert_eq!(preview_path(" /tasks?x=1 ").unwrap(), "/tasks?x=1");
        for bad in [
            "https://evil.example/",
            "//evil.example/",
            "tasks",
            "javascript:alert(1)",
        ] {
            let err = preview_path(bad).unwrap_err().to_string();
            assert!(err.contains("starting with `/`"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_url_is_reduced_to_its_host_and_path() {
        assert_eq!(
            host_of("http://a--b.example.com:4000/x"),
            Some("a--b.example.com")
        );
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(
            strip_origin("http://a.example.com:4000/api/x?y"),
            "/api/x?y"
        );
        assert_eq!(strip_origin("http://a.example.com"), "/");
    }

    #[test]
    fn only_a_request_to_this_server_is_waited_for() {
        for ours in [
            "http://localhost:4000/api/x",
            "http://fanacity.localhost:4000/assets/a.js",
            "https://fanacity.localhost/",
        ] {
            assert!(reaches_this_server(ours, "localhost"), "{ours}");
        }
        for not_ours in [
            "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=",
            "blob:http://fanacity.localhost/123",
            "https://tile.openstreetmap.org/2/1/1.png",
            "https://notlocalhost/x",
            "about:blank",
        ] {
            assert!(!reaches_this_server(not_ours, "localhost"), "{not_ours}");
        }
    }

    #[test]
    fn a_guests_whoami_is_not_a_failed_request() {
        assert!(signed_out_answer(
            401,
            "http://fanacity.localhost:4000/api/whoami"
        ));
        assert!(signed_out_answer(
            401,
            "http://a.localhost/rest/v1/whoami?x=1"
        ));
        // Anything else the server refuses or breaks on is still the page's.
        assert!(!signed_out_answer(500, "http://a.localhost/api/whoami"));
        assert!(!signed_out_answer(403, "http://a.localhost/api/whoami"));
        assert!(!signed_out_answer(401, "http://a.localhost/api/venues"));
        assert!(!signed_out_answer(401, "http://a.localhost/api/whoami/me"));
    }

    #[test]
    fn only_another_sites_unresolved_request_is_this_browsers_doing() {
        let unresolved = "net::ERR_NAME_NOT_RESOLVED";
        assert_eq!(
            refused_by_this_browser(
                "https://tile.openstreetmap.org/2/1/1.png",
                unresolved,
                "localhost"
            ),
            Some("tile.openstreetmap.org")
        );
        // A name under the base domain that does not resolve is the page's.
        for ours in [
            "http://localhost:4000/x",
            "http://fanacity.localhost:4000/x",
        ] {
            assert_eq!(
                refused_by_this_browser(ours, unresolved, "localhost"),
                None,
                "{ours}"
            );
        }
        // A name that only ends like the base domain is another site.
        assert_eq!(
            refused_by_this_browser("https://notlocalhost/x", unresolved, "localhost"),
            Some("notlocalhost")
        );
        // Another site's other failures, and a request with no URL, are the page's.
        assert_eq!(
            refused_by_this_browser("https://cdn.example/x", "net::ERR_FAILED", "localhost"),
            None
        );
        assert_eq!(refused_by_this_browser("", unresolved, "localhost"), None);
    }
}
