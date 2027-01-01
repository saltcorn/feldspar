//! Serving applications from the Saltcorn process (design §13.2/§13.3).
//!
//! Each application is served on **its own subdomain** by its one primary
//! [`Framework`], with its API providers mounted on sub-paths beneath it. A
//! [`MountedApp`] is that triple — the [`Application`] record, the framework that
//! serves its UI, and the providers that serve its data — and [`AppMounts`] is
//! the registry the router resolves a request's `Host` against.
//!
//! **The app never touches the database.** Its framework serves static bundled
//! assets and nothing else; every byte of data it shows arrives through an
//! [`ApiProvider`], which enforces the app's declared table subset (§13.2) and
//! the §7 authorization layer. That is a structural guarantee, not a convention:
//! a [`Framework`] is handed a [`Catalog`] but [`CodeFramework`](sc_app::CodeFramework)
//! ignores it, and the app's own code is JavaScript in a browser with no route
//! to the database at all.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use sc_agent::{AppPreviewer, PreviewInfo, RunId};
use sc_api::ApiProvider;
use sc_app::{
    Application, Framework, app_source_from_config, build_application, list_applications,
    load_app_bundle,
};
use sc_catalog::{Catalog, ReprojectedApp, SchemaChanged, SchemaObserver};
use sc_error::{Error, Repr, Result};

/// One application served by this process: its record, its UI framework, and its
/// API providers.
pub struct MountedApp {
    /// The application record — subdomain, table subset, CSP.
    pub app: Application,
    /// The framework serving its UI (a [`CodeFramework`](sc_app::CodeFramework)
    /// over a built bundle, for the MVP).
    pub framework: Arc<dyn Framework>,
    /// The API providers it enables, each on its own sub-path.
    pub providers: Vec<Box<dyn ApiProvider>>,
    /// The app's catalogues, as they are served (§16.1, D7): locale tag → the
    /// bytes and the ETag of `{mount}/i18n/{tag}.json`.
    ///
    /// **A cache, not the truth.** The truth is the `CatalogStore` — a file in
    /// the admin's repository or an `_fd_translations` row — and this is what
    /// keeps a page load from reading it. It is emptied when a translation is
    /// saved ([`invalidate_catalogs`](MountedApp::invalidate_catalogs)) and it
    /// is born empty on every remount, which is what makes a `SIGHUP` and a
    /// rebuild re-read without either knowing this field exists.
    catalogs: RwLock<HashMap<String, ServedCatalog>>,
    /// Whether this is a coding run's preview rather than the live mount
    /// ([`mount_preview`](AppMounts::mount_preview) sets it). A preview
    /// checks a code query's answer against its declared `returns` (TODO F4.1).
    preview: bool,
}

/// One application catalogue, as bytes on the wire.
#[derive(Debug, Clone)]
pub struct ServedCatalog {
    /// The JSON body, ready to send.
    pub body: bytes::Bytes,
    /// Its entity tag, quoted, for `If-None-Match`.
    pub etag: String,
}

impl ServedCatalog {
    /// The bytes, tagged. The tag is a hash of the body, so an edit that
    /// happens to restore a previous catalogue is correctly not a change.
    pub fn new(body: bytes::Bytes) -> ServedCatalog {
        ServedCatalog {
            etag: etag_of(&body),
            body,
        }
    }
}

/// The quoted entity tag for a body: a hash of the bytes, so two responses with
/// the same content have the same tag and a change to either is a new one.
///
/// Shared by everything this server serves out of a store rather than off disk —
/// an application's catalogue and its static directories — so `If-None-Match`
/// means one thing across them.
pub fn etag_of(body: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut hasher);
    format!("\"{:016x}\"", hasher.finish())
}

impl MountedApp {
    /// Mount `app`, served by `framework`, with the API providers it declares.
    ///
    /// The providers come from [`sc_app::app_providers`], so a mounted app's API
    /// is exactly the one its record declares and its generated client is typed
    /// against — there is no way to mount an API the app did not ask for.
    pub fn new(
        app: Application,
        framework: Arc<dyn Framework>,
        cat: &Catalog,
    ) -> Result<MountedApp> {
        MountedApp::new_with(app, framework, cat, None, None)
    }

    /// [`new`](MountedApp::new) with the server's JavaScript evaluator and
    /// trigger dispatcher injected into the providers, so ownership formulas'
    /// reified path (§7.3) has an engine and the app's exposed triggers (§10.2)
    /// resolve and run. The boot and refresh paths pass the [`AppMounts`]' own;
    /// a mount without an evaluator fails closed on formulas that need it, and
    /// one without a dispatcher is refused outright if the app exposes a trigger.
    pub fn new_with(
        app: Application,
        framework: Arc<dyn Framework>,
        cat: &Catalog,
        evaluator: Option<Arc<dyn sc_expr::JsEvaluator>>,
        dispatcher: Option<&Arc<sc_action::TriggerDispatcher>>,
    ) -> Result<MountedApp> {
        let providers = sc_app::app_providers_with(&app, cat, evaluator, dispatcher)?;
        Ok(MountedApp {
            app,
            framework,
            providers,
            catalogs: RwLock::new(HashMap::new()),
            preview: false,
        })
    }

    /// Whether this mount is a run's preview.
    pub fn is_preview(&self) -> bool {
        self.preview
    }

    /// The served catalogue for `tag`, if this mount has already read it.
    pub fn cached_catalog(&self, tag: &str) -> Option<ServedCatalog> {
        self.catalogs.read().ok()?.get(tag).cloned()
    }

    /// Remember `catalog` as the answer for `tag`.
    pub fn cache_catalog(&self, tag: &str, catalog: ServedCatalog) {
        if let Ok(mut cache) = self.catalogs.write() {
            cache.insert(tag.to_owned(), catalog);
        }
    }

    /// Forget every cached catalogue — what saving a translation calls, so the
    /// next request re-reads the store (D7: a translation is live without a
    /// bundler).
    pub fn invalidate_catalogs(&self) {
        if let Ok(mut cache) = self.catalogs.write() {
            cache.clear();
        }
        // And whatever the framework holds: a server-side framework looks the
        // phrases up as it renders, so its copy is the one a visitor would
        // otherwise keep seeing.
        self.framework.forget_catalogues();
    }

    /// The provider whose mount claims `path`, if any.
    ///
    /// The longest mount wins, so a provider at `/api/v2` takes precedence over
    /// one at `/api` for `/api/v2/posts` regardless of registration order.
    pub fn provider_for(&self, path: &str) -> Option<&dyn ApiProvider> {
        self.providers
            .iter()
            .filter(|p| path_under_mount(&p.mount(), path))
            .max_by_key(|p| p.mount().len())
            .map(AsRef::as_ref)
    }
}

/// The session lifetime in hours, defaulting to the declared default rather
/// than to zero: [`AppMounts`] is `Default`, and a zero lifetime would end every
/// session as it started.
struct SessionTtlHours(std::sync::atomic::AtomicI64);

impl Default for SessionTtlHours {
    fn default() -> Self {
        SessionTtlHours(std::sync::atomic::AtomicI64::new(
            sc_config::DEFAULT_SESSION_TTL_HOURS,
        ))
    }
}

/// Whether a browser's session cookie outlives the browser (Settings →
/// Authentication): on unless turned off, so a registry made by `Default`
/// starts with the declared default too.
struct PersistentSessionCookie(AtomicBool);

impl Default for PersistentSessionCookie {
    fn default() -> Self {
        PersistentSessionCookie(AtomicBool::new(true))
    }
}

/// What a sign-in started now is given (Settings → Authentication).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionPolicy {
    /// How long the session lasts.
    pub ttl: chrono::Duration,
    /// Whether a browser's cookie for it lasts as long (a `Max-Age`), rather
    /// than until the browser closes.
    pub persistent: bool,
}

/// The applications this server serves, resolved by subdomain — **live shared
/// state**, not a value frozen at router-build time (design §13.2 "the mount
/// registry is live; a full restart should never be required").
///
/// The registry is mutated in place through a shared handle: the boot path
/// [`mount_all`]s every stored app, and a later create/edit/delete
/// [`build_and_mount`]s or [`unmount`](AppMounts::unmount)s one app while the
/// server keeps serving the rest. The mounts live behind an `RwLock` so requests
/// read them concurrently and a mount/unmount briefly takes the write lock; each
/// [`MountedApp`] is an [`Arc`] so a reader clones its handle and drops the lock
/// rather than holding it across the request.
///
/// Empty by default: a server with no apps mounted serves only the admin API and
/// its SPA, which is exactly the MVP's default deployment.
#[derive(Default)]
pub struct AppMounts {
    /// The catalog the providers run against — and what the apps build against.
    /// `None` only for [`none`](AppMounts::none), the admin-only server that can
    /// never mount an app.
    catalog: Option<Arc<Catalog>>,
    /// The JavaScript engine ownership formulas' reified path runs on (§7.3),
    /// shared by every provider of every mount. `None` (tests, admin-only
    /// servers) fails closed where a formula would need it.
    evaluator: Option<Arc<dyn sc_expr::JsEvaluator>>,
    /// The trigger dispatcher, for the events a *request* raises rather than a
    /// row write: a successful login, and an error becoming a response (§10.2).
    ///
    /// It rides here for the same reason the catalog and the evaluator do — this
    /// is the handle the router and the admin handlers both already hold, so a
    /// server-wide service put here reaches both without a new parameter on
    /// either. `None` is a process with no triggers installed, where nothing
    /// fires: a test, or the admin-only server.
    triggers: Option<Arc<sc_action::TriggerDispatcher>>,
    /// The agent trait registry and the provider connector (§11.4), for the
    /// admin API's agent handlers and the chat socket. Here for exactly the
    /// reason the dispatcher above is: both of those already hold this handle,
    /// and both must validate an agent against the *same* trait set. `None` is a
    /// process with no agents installed — a test, or a server booted without
    /// them — and every agent surface says so rather than pretending.
    agents: Option<crate::agents::AgentServices>,
    /// The module machinery (TODO "Modules"): the npm project, the Node host,
    /// and the loaded set. Here for the reason the three above are — the admin
    /// handlers already hold this handle, and a module change has to reach the
    /// *same* dispatcher a firing trigger runs from. `None` is a process with no
    /// modules installed, where the Modules tab says so rather than pretending.
    modules: Option<Arc<crate::modules::ModuleServices>>,
    /// The model machinery (TODO "Predictive models"): the provider registry,
    /// the dataset seam and the row cap. Here for the reason the four above are
    /// — the admin handlers already hold this handle, and the `fit_model`
    /// action in the trigger registry has to fit with the *same* registry the
    /// admin's Fit button does. `None` is a process with no models installed, where the
    /// Models tab says so rather than pretending.
    models: Option<crate::models::ModelServices>,
    /// The stream machinery (TODO "Streams"): the provider registry and the
    /// supervisor holding one subscription per enabled stream. Here for the
    /// reason the five above are — the admin handlers already hold this handle,
    /// the observe sockets subscribe to a running stream through it, and a save
    /// has to reload the *same* supervisor the trigger bridge is delivering
    /// from. `None` is a process with no streams installed, where the Streams
    /// tab says so rather than pretending.
    streams: Option<crate::streams::StreamServices>,
    /// The live hub (TODO.md "Live updates"): every application's live
    /// connections and the fan-outs feeding them. Always present — a server
    /// with no streams still answers `{mount}/live`, with `unavailable` for
    /// every subscription — and here for the reason the stream services are:
    /// the router serves the socket from this handle, and the admin's Streams
    /// list reads the subscriber counts through it.
    live: crate::live::LiveServices,
    /// The Python runtime this process built from its own flags (§15), for the
    /// **one** thing that needs the runtime rather than the adapter: the
    /// diagnostics on Settings → Development, which report which of §7's states
    /// this process is in, where its environment is and how many runs are
    /// resident. It rides here for the reason the four above do — the admin
    /// handlers already hold this handle. `None` is a process that booted no
    /// adapters, where the screen says the same thing it says for a binary built
    /// without Python: nothing about Python is available here.
    python: Option<Arc<sc_python::PythonRuntime>>,
    /// Where Saltcorn UI's built bundle is (`ServerConfig::saltcorn_ui_dir`).
    /// `None` is a binary built without it, where an application whose framework
    /// is `saltcorn-ui` fails to mount — once, naming the bundle.
    saltcorn_ui_dir: Option<PathBuf>,
    /// Where the Analytics UI's built bundle is, which an application whose
    /// framework is `analytics` serves (A9.3). `None` serves its API and a page
    /// saying the bundle is not built.
    analytics_dir: Option<PathBuf>,
    /// The TLS certificate to keep in step with what is mounted (§13.5).
    ///
    /// An application is served on a subdomain, and a subdomain a certificate
    /// does not cover is a name a browser refuses before a single byte of the app
    /// is read — so mounting one is not finished until the certificate has been
    /// told. `None` is every server whose certificate is not this process's to
    /// order: TLS off, or a pasted certificate.
    ///
    /// A [`OnceLock`](std::sync::OnceLock) because it is installed by
    /// [`serve`](crate::serve), after the registry the boot path already filled.
    certificate: std::sync::OnceLock<Arc<dyn crate::tls::Certificate>>,
    /// Subdomain → the app served there. Behind an `RwLock` for live mutation.
    by_subdomain: RwLock<HashMap<String, Arc<MountedApp>>>,
    /// The second registry: a coding run's **previews** of the applications it
    /// built, by label (TODO §7b). See [`mount_preview`](AppMounts::mount_preview).
    previews: RwLock<Previews>,
    /// The domain applications are served under, for a preview's host name.
    base_domain: Option<String>,
    /// How long a preview may go unused before [`sweep_previews`] removes it.
    ///
    /// [`sweep_previews`]: AppMounts::sweep_previews
    preview_idle: Duration,
    /// The build targets running and last run, by application and target
    /// (`crate::target_builds`): a native build is minutes long, so it runs as a
    /// job the admin UI polls rather than inside one request.
    target_builds: crate::target_builds::TargetBuilds,
    /// Where the admin UI is served (Settings → Development): live, because
    /// moving it is a save rather than a restart.
    admin: crate::admin_host::AdminHost,
    /// Whether the session cookie is scoped to the base domain rather than to
    /// the host that set it (Settings → Authentication): live for the same reason.
    shared_session_cookie: AtomicBool,
    /// Whether the visitor id is kept in a cookie scoped to the base domain
    /// (Settings → Authentication; TODO-web-analytics WA1.8): live.
    shared_visitor_cookie: AtomicBool,
    /// The applications and routes switched off (SM7.5): read at boot, and
    /// again whenever the configuration says they changed (`crate::bus`).
    switches: std::sync::RwLock<Arc<sc_config::AppSwitches>>,
    /// Where a visitor's country and region come from (Settings → Visitors;
    /// TODO-web-analytics WA1.9): live.
    visitor_location: crate::location::VisitorLocator,
    /// How long a session started from the next response on lasts, in hours
    /// (Settings → Authentication → Session lifetime).
    session_ttl_hours: SessionTtlHours,
    /// Whether a browser's session cookie, from the next sign-in on, outlives
    /// the browser (Settings → Authentication).
    persistent_session_cookie: PersistentSessionCookie,
    /// The identity-provider sign-ins under way (`crate::oauth`).
    oauth: crate::oauth::OAuthFlows,
    /// The Claude Code the IDE's terminal runs (`ServerConfig::claude_cli`),
    /// set when the router is built. Held here so the terminal route and the
    /// applications list ("Build with Claude") read the same one.
    claude_cli: RwLock<Option<Arc<PathBuf>>>,
}

/// One run's preview of one application.
struct Preview {
    run: RunId,
    mounted: Arc<MountedApp>,
    last_used: Instant,
}

/// Register the constructed frameworks compiled into this binary.
fn install_compiled_frameworks() {
    // A server that can mount applications can mount every framework
    // compiled into it. Saltcorn UI is constructed rather than built, so it
    // is a factory in `sc-app`'s registry (TODO "Saltcorn UI" 5.2), and
    // installing it twice is harmless.
    if let Err(e) = sc_viewpattern::install_saltcorn_ui() {
        eprintln!("feldspar: the Saltcorn UI framework could not be registered: {e}");
    }
    // The Analytics UI as a framework (analytics TODO A9.2), constructed for
    // the same reason: it serves a bundle this binary already has. Not
    // offered while `ANALYTICS_FRAMEWORK_ENABLED` is off (the first release).
    if crate::analytics_app::ANALYTICS_FRAMEWORK_ENABLED {
        if let Err(e) = crate::analytics_app::install_analytics_framework() {
            eprintln!("feldspar: the Analytics framework could not be registered: {e}");
        }
    }
}

/// The previews, and the tokens that may reach each run's.
#[derive(Default)]
struct Previews {
    by_label: HashMap<String, Preview>,
    tokens: HashMap<RunId, HashSet<String>>,
}

impl AppMounts {
    /// No applications — the admin-only server.
    pub fn none() -> AppMounts {
        AppMounts::default()
    }

    /// A registry whose apps build and run against `catalog`.
    pub fn new(catalog: Arc<Catalog>) -> AppMounts {
        install_compiled_frameworks();
        // Where each application serves its files, for an action a trigger runs
        // from one of them (`make_pdf`'s `then`). It holds no catalog.
        catalog.set_extension(Some(Arc::new(sc_action::AppFileRoutes(Arc::new(
            sc_app::StoredAppFiles,
        )))));
        AppMounts {
            catalog: Some(catalog),
            evaluator: None,
            triggers: None,
            agents: None,
            modules: None,
            models: None,
            streams: None,
            live: crate::live::LiveServices::default(),
            python: None,
            saltcorn_ui_dir: None,
            analytics_dir: None,
            certificate: std::sync::OnceLock::new(),
            by_subdomain: RwLock::new(HashMap::new()),
            previews: RwLock::new(Previews::default()),
            base_domain: None,
            preview_idle: Duration::from_secs(crate::config::DEFAULT_PREVIEW_IDLE_MINUTES * 60),
            target_builds: crate::target_builds::TargetBuilds::default(),
            admin: crate::admin_host::AdminHost::default(),
            shared_session_cookie: AtomicBool::new(false),
            shared_visitor_cookie: AtomicBool::new(false),
            switches: std::sync::RwLock::new(Arc::new(sc_config::AppSwitches::default())),
            visitor_location: crate::location::VisitorLocator::default(),
            session_ttl_hours: SessionTtlHours::default(),
            persistent_session_cookie: PersistentSessionCookie::default(),
            oauth: crate::oauth::OAuthFlows::default(),
            claude_cli: RwLock::new(None),
        }
    }

    /// The build-target jobs of every application this registry serves.
    pub fn target_builds(&self) -> &crate::target_builds::TargetBuilds {
        &self.target_builds
    }

    /// Where the admin UI is served, and the handoffs that follow it there.
    pub fn admin(&self) -> &crate::admin_host::AdminHost {
        &self.admin
    }

    /// Serve the admin UI on `subdomain` of the base domain (`None`: the base
    /// domain itself) from the next request on, and tell the certificate — the
    /// new host is a name it has to cover before a browser will follow.
    pub fn set_admin_subdomain(&self, subdomain: Option<String>) {
        self.admin.set_subdomain(subdomain);
        self.certificate_changed();
    }

    /// Whether a session cookie set from the next response on is scoped to the
    /// base domain, so one sign-in reaches the admin UI and every application.
    pub fn shared_session_cookie(&self) -> bool {
        self.shared_session_cookie.load(Ordering::Relaxed)
    }

    /// Scope session cookies to the base domain (`true`) or to the host that
    /// sets them (`false`). Cookies already handed out keep their scope: the
    /// caller ends every session when this changes.
    pub fn set_shared_session_cookie(&self, shared: bool) {
        self.shared_session_cookie.store(shared, Ordering::Relaxed);
    }

    /// The applications and routes switched off now (SM7.5).
    pub fn switches(&self) -> Arc<sc_config::AppSwitches> {
        match self.switches.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Replace the switches this process enforces, from the next request on.
    pub fn set_switches(&self, switches: sc_config::AppSwitches) {
        let switches = Arc::new(switches);
        match self.switches.write() {
            Ok(mut guard) => *guard = switches,
            Err(poisoned) => *poisoned.into_inner() = switches,
        }
    }

    /// Whether a visitor cookie set from the next response on is the shared
    /// one, scoped to the base domain (TODO-web-analytics WA1.8).
    pub fn shared_visitor_cookie(&self) -> bool {
        self.shared_visitor_cookie.load(Ordering::Relaxed)
    }

    /// Keep visitor ids in the base domain's cookie (`true`) or in each
    /// host's own (`false`). Nobody is signed out: a request still carrying
    /// the other scope's id adopts it or ignores it ([`crate::visitor`]).
    pub fn set_shared_visitor_cookie(&self, shared: bool) {
        self.shared_visitor_cookie.store(shared, Ordering::Relaxed);
    }

    /// Where a visitor's country and region come from (Settings → Visitors).
    pub fn visitor_location(&self) -> &crate::location::VisitorLocator {
        &self.visitor_location
    }

    /// How long a session started now lasts: a password sign-in's and an
    /// identity provider's alike.
    pub fn session_ttl(&self) -> chrono::Duration {
        chrono::Duration::hours(self.session_ttl_hours.0.load(Ordering::Relaxed))
    }

    /// Whether a browser's session cookie set now outlives the browser, as this
    /// process last heard.
    pub fn persistent_session_cookie(&self) -> bool {
        self.persistent_session_cookie.0.load(Ordering::Relaxed)
    }

    /// Give browser sign-ins from the next one on a cookie that outlives the
    /// browser (`true`) or one that ends with it. Cookies already handed out
    /// keep what they were given.
    pub fn set_persistent_session_cookie(&self, persistent: bool) {
        self.persistent_session_cookie
            .0
            .store(persistent, Ordering::Relaxed);
    }

    /// What a session started now is given — its lifetime, and whether a
    /// browser's cookie lasts as long — read from `_fd_config` rather than
    /// believed from this process's copy: the save that changed it may have
    /// been another node's, `feldspar config set` or a restore, none of which
    /// reach this process. A sign-in is rare enough to afford the read. The
    /// copy is refreshed with what was read, and is the answer when there is no
    /// catalog or the read fails.
    pub async fn current_session_policy(&self) -> SessionPolicy {
        if let Some(catalog) = &self.catalog {
            match sc_config::session_policy(catalog).await {
                Ok((hours, persistent)) => {
                    self.set_session_ttl_hours(hours);
                    self.set_persistent_session_cookie(persistent);
                }
                Err(e) => sc_log::log_warn!(
                    "the stored session settings are ignored, keeping {}h: {e}",
                    self.session_ttl().num_hours()
                ),
            }
        }
        SessionPolicy {
            ttl: self.session_ttl(),
            persistent: self.persistent_session_cookie(),
        }
    }

    /// Give sessions started from the next response on `hours`. A session
    /// already started keeps the expiry it was given.
    pub fn set_session_ttl_hours(&self, hours: i64) {
        self.session_ttl_hours.0.store(hours, Ordering::Relaxed);
    }

    /// The identity-provider sign-ins this process has under way.
    pub(crate) fn oauth(&self) -> &crate::oauth::OAuthFlows {
        &self.oauth
    }

    /// The Claude Code the server's `--claude-cli` names, if it was given.
    /// Without it the executable is looked for (`crate::terminal::find_claude`).
    pub(crate) fn claude_cli(&self) -> Option<Arc<PathBuf>> {
        self.claude_cli
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Run `program` as the IDE terminal's Claude Code.
    pub(crate) fn set_claude_cli(&self, program: PathBuf) {
        *self
            .claude_cli
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(program));
    }

    /// The host the admin UI is served on, if this deployment has a base domain.
    pub fn admin_host(&self) -> Option<String> {
        self.admin.host(self.base_domain())
    }

    /// Whether a handshake for `host` is answered with a certificate naming it:
    /// what the admin UI's move waits on. A server whose certificate is not its
    /// own business — TLS off — has nothing to wait for.
    pub fn certificate_status(&self, host: &str) -> crate::tls::CertificateStatus {
        match self.certificate.get() {
            Some(certificate) => certificate.status_for(host),
            None => crate::tls::CertificateStatus::plain_http(),
        }
    }

    /// The `Content-Security-Policy` an application's responses carry, with the
    /// admin UI's framing following it to its own subdomain
    /// ([`follow_admin_host`](sc_app::follow_admin_host)).
    ///
    /// With the content-security sources its admin has switched on from the
    /// installed modules' suggestions (TODO-payments P1.4): a suggestion whose
    /// module is no longer installed adds nothing.
    pub fn app_csp(&self, app: &Application) -> String {
        let mut csp = match (self.base_domain(), self.admin.subdomain()) {
            (Some(base), Some(subdomain)) => {
                sc_app::follow_admin_host(&app.csp, base, &format!("{subdomain}.{base}"))
            }
            _ => app.csp.clone(),
        };
        let enabled = app.csp_sources();
        if !enabled.is_empty()
            && let Some(modules) = self.modules()
        {
            for suggestion in modules.modules().csp_suggestions() {
                if enabled.contains(&suggestion.key()) {
                    csp = csp.with_sources(&suggestion.sources);
                }
            }
        }
        csp.header_value()
    }

    /// Say which domain applications are served under, so a preview has a host
    /// name (`<label>--<subdomain>.<base-domain>`).
    pub fn with_base_domain(mut self, base_domain: Option<String>) -> AppMounts {
        self.base_domain = base_domain;
        self
    }

    /// The domain applications are served under, if this deployment has one.
    pub fn base_domain(&self) -> Option<&str> {
        self.base_domain.as_deref()
    }

    /// How long a preview may go unused before the sweep removes it.
    pub fn with_preview_idle(mut self, idle: Duration) -> AppMounts {
        self.preview_idle = idle;
        self
    }

    /// Mount `app` as `run`'s **preview** of its application, beside the live
    /// mount and replacing nothing (TODO §7b).
    ///
    /// A run keeps one label per application: a later green build re-mounts
    /// under the same label, so the page the agent has open keeps working. The
    /// label is random, and it is one DNS label with the subdomain
    /// (`k3j9x2m4pq--todo`), so the wildcard DNS and certificate that cover the
    /// application cover its previews.
    pub fn mount_preview(&self, run: RunId, mut app: MountedApp) -> PreviewInfo {
        app.preview = true;
        let subdomain = app.app.subdomain.clone();
        let mut previews = self.previews_mut();
        let label = previews
            .by_label
            .iter()
            .find(|(_, p)| p.run == run && p.mounted.app.subdomain == subdomain)
            .map(|(label, _)| label.clone())
            .unwrap_or_else(new_label);
        previews.by_label.insert(
            label.clone(),
            Preview {
                run,
                mounted: Arc::new(app),
                last_used: Instant::now(),
            },
        );
        self.preview_info(&label, &subdomain)
    }

    /// Unmount the preview under `label`. Returns whether there was one.
    pub fn unmount_preview(&self, label: &str) -> bool {
        let mut previews = self.previews_mut();
        let Some(removed) = previews.by_label.remove(label) else {
            return false;
        };
        if !previews.by_label.values().any(|p| p.run == removed.run) {
            previews.tokens.remove(&removed.run);
        }
        true
    }

    /// Unmount every preview `run` owns, and forget its tokens. Returns how
    /// many went.
    pub fn unmount_run_previews(&self, run: RunId) -> usize {
        let mut previews = self.previews_mut();
        let before = previews.by_label.len();
        previews.by_label.retain(|_, p| p.run != run);
        previews.tokens.remove(&run);
        before - previews.by_label.len()
    }

    /// Let `token` reach `run`'s previews, as the value of a request's session
    /// cookie or its [`PREVIEW_COOKIE`](crate::security::PREVIEW_COOKIE). The
    /// run's browser context carries a preview cookie of its own, so it reaches
    /// the preview signed in or signed out; nothing else does.
    pub fn allow_preview_token(&self, run: RunId, token: &str) {
        self.previews_mut()
            .tokens
            .entry(run)
            .or_default()
            .insert(token.to_owned());
    }

    /// Stop `token` reaching `run`'s previews.
    pub fn revoke_preview_token(&self, run: RunId, token: &str) {
        if let Some(tokens) = self.previews_mut().tokens.get_mut(&run) {
            tokens.remove(token);
        }
    }

    /// Remove every preview unused for longer than the idle time, as of `now`,
    /// returning their labels. What a crashed run leaves behind goes this way.
    pub fn sweep_previews(&self, now: Instant) -> Vec<String> {
        let idle = self.preview_idle;
        let stale: Vec<String> = self
            .previews()
            .by_label
            .iter()
            .filter(|(_, p)| now.saturating_duration_since(p.last_used) > idle)
            .map(|(label, _)| label.clone())
            .collect();
        for label in &stale {
            self.unmount_preview(label);
        }
        stale
    }

    /// The preview a request to `<label>--<subdomain>` reaches, if `label` is a
    /// preview of `subdomain` and one of `tokens` (the request's session and
    /// preview cookies) is one its run allowed.
    ///
    /// `Err(())` is a label that **is** a preview, reached without its token:
    /// the router answers 404. `Ok(None)` is no such preview, and the host is
    /// resolved as an application subdomain as usual.
    #[allow(clippy::result_unit_err)]
    pub fn resolve_preview(
        &self,
        label: &str,
        subdomain: &str,
        tokens: &[&str],
    ) -> std::result::Result<Option<Arc<MountedApp>>, ()> {
        let mut previews = self.previews_mut();
        let Previews {
            by_label,
            tokens: allowed_tokens,
        } = &mut *previews;
        let Some(preview) = by_label.get_mut(label) else {
            return Ok(None);
        };
        let allowed = allowed_tokens
            .get(&preview.run)
            .is_some_and(|allowed| tokens.iter().any(|token| allowed.contains(*token)));
        if preview.mounted.app.subdomain != subdomain || !allowed {
            return Err(());
        }
        preview.last_used = Instant::now();
        Ok(Some(preview.mounted.clone()))
    }

    /// The id of the application served at `subdomain` — its live mount, or
    /// the preview of it under `label` — which an application session for it
    /// names (security review 2026-11, §2).
    pub fn app_id(&self, subdomain: &str, label: Option<&str>) -> Option<uuid::Uuid> {
        if let Some(label) = label
            && let Some(preview) = self.previews().by_label.get(label)
            && preview.mounted.app.subdomain == subdomain
        {
            return Some(preview.mounted.app.id.0);
        }
        self.get(subdomain).map(|mounted| mounted.app.id.0)
    }

    /// How many previews are mounted.
    pub fn preview_count(&self) -> usize {
        self.previews().by_label.len()
    }

    fn preview_info(&self, label: &str, subdomain: &str) -> PreviewInfo {
        let base = self.base_domain.as_deref().unwrap_or("localhost");
        // The application on the base domain has no subdomain to put after the
        // `--`, so its preview is the label alone (`k3j9x2m4pq.example.com`).
        let host = if subdomain == sc_config::ROOT_SUBDOMAIN {
            format!("{label}.{base}")
        } else {
            format!("{label}--{subdomain}.{base}")
        };
        PreviewInfo {
            subdomain: subdomain.to_owned(),
            label: label.to_owned(),
            host,
        }
    }

    fn previews(&self) -> std::sync::RwLockReadGuard<'_, Previews> {
        self.previews.read().unwrap_or_else(|e| e.into_inner())
    }

    fn previews_mut(&self) -> std::sync::RwLockWriteGuard<'_, Previews> {
        self.previews.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Attach the server's JavaScript evaluator; every later mount and
    /// re-projection builds its providers with it.
    pub fn with_evaluator(mut self, evaluator: Arc<dyn sc_expr::JsEvaluator>) -> AppMounts {
        self.evaluator = Some(evaluator);
        self
    }

    /// The evaluator mounts are built with, for callers assembling a
    /// [`MountedApp`] by hand (tests, custom boot paths).
    pub fn evaluator(&self) -> Option<Arc<dyn sc_expr::JsEvaluator>> {
        self.evaluator.clone()
    }

    /// Attach the trigger dispatcher, so the events a request raises — a login,
    /// an error — reach the triggers listening for them.
    pub fn with_triggers(mut self, triggers: Arc<sc_action::TriggerDispatcher>) -> AppMounts {
        self.triggers = Some(triggers);
        self
    }

    /// The trigger dispatcher, if this server has one.
    pub fn triggers(&self) -> Option<&Arc<sc_action::TriggerDispatcher>> {
        self.triggers.as_ref()
    }

    /// Attach the agent services (§11.4): the trait registry every agent is
    /// validated against, and how its provider is connected.
    pub fn with_agents(mut self, agents: crate::agents::AgentServices) -> AppMounts {
        self.agents = Some(agents);
        self
    }

    /// The agent services, if this server has them.
    pub fn agents(&self) -> Option<&crate::agents::AgentServices> {
        self.agents.as_ref()
    }

    /// Attach the module services, so the Modules tab can install, configure and
    /// remove modules on the running server.
    pub fn with_modules(mut self, modules: Arc<crate::modules::ModuleServices>) -> AppMounts {
        self.modules = Some(modules);
        self
    }

    /// The module services, if this server has them.
    pub fn modules(&self) -> Option<&Arc<crate::modules::ModuleServices>> {
        self.modules.as_ref()
    }

    /// Attach the model services, so the Models tab can define, fit and predict
    /// with models on the running server.
    pub fn with_models(mut self, models: crate::models::ModelServices) -> AppMounts {
        self.models = Some(models);
        self
    }

    /// The model services, if this server has them.
    pub fn models(&self) -> Option<&crate::models::ModelServices> {
        self.models.as_ref()
    }

    /// Attach the stream services, so the Streams tab can define, observe and
    /// reload streams on the running server.
    pub fn with_streams(mut self, streams: crate::streams::StreamServices) -> AppMounts {
        self.streams = Some(streams);
        self
    }

    /// The stream services, if this server has them.
    pub fn streams(&self) -> Option<&crate::streams::StreamServices> {
        self.streams.as_ref()
    }

    /// Enforce `limits` on every live connection, replacing the defaults — a
    /// test turns the clocks down to milliseconds with this.
    pub fn with_live_limits(mut self, limits: sc_live::LiveLimits) -> AppMounts {
        self.live = crate::live::LiveServices::new(limits);
        self
    }

    /// The live hub.
    pub fn live(&self) -> &crate::live::LiveServices {
        &self.live
    }

    /// Attach the Python runtime, so the diagnostics screen can say which of
    /// §7's states this process is in.
    pub fn with_python(mut self, python: Arc<sc_python::PythonRuntime>) -> AppMounts {
        self.python = Some(python);
        self
    }

    /// Say where Saltcorn UI's bundle is, so a `saltcorn-ui` application can
    /// mount; `None` is a build without it.
    pub fn with_saltcorn_ui_dir(mut self, dir: Option<PathBuf>) -> AppMounts {
        self.saltcorn_ui_dir = dir;
        self
    }

    /// Where Saltcorn UI's bundle is, if this server was built with one.
    pub fn saltcorn_ui_dir(&self) -> Option<&Path> {
        self.saltcorn_ui_dir.as_deref()
    }

    /// The bundle this binary was built with for the framework `name`, which is
    /// what a factory mounting it is handed.
    pub fn framework_bundle(&self, name: &str) -> Option<&Path> {
        match name {
            sc_viewpattern::SALTCORN_UI_FRAMEWORK => self.saltcorn_ui_dir(),
            sc_analytics::app::ANALYTICS_FRAMEWORK => self.analytics_dir.as_deref(),
            _ => None,
        }
    }

    /// Say where the Analytics UI's built bundle is (`ServerConfig::analytics_dir`),
    /// which an Analytics application serves (analytics TODO A9.3).
    pub fn with_analytics_dir(mut self, dir: Option<PathBuf>) -> AppMounts {
        self.analytics_dir = dir;
        self
    }

    /// The Python runtime, if this server built one.
    pub fn python(&self) -> Option<&Arc<sc_python::PythonRuntime>> {
        self.python.as_ref()
    }

    /// Say which certificate covers the applications, so mounting one on a new
    /// subdomain orders a certificate that covers it — with no restart (§13.5).
    ///
    /// Installed by [`serve`](crate::serve) rather than built in, because only
    /// the serving path knows whether this process is the one terminating TLS.
    /// A second call is ignored: there is one listener, so there is one
    /// certificate.
    ///
    /// Installing one orders nothing. The boot path mounts every stored
    /// application *before* it builds the serving plan, so the first order — the
    /// one the serving path starts — already covers them; what this registers for
    /// is the application mounted after that, which is the one a restart used to
    /// be needed for.
    pub fn set_certificate(&self, certificate: Arc<dyn crate::tls::Certificate>) {
        let _ = self.certificate.set(certificate);
    }

    /// Tell the certificate what is served now. Cheap and idempotent — the
    /// implementation compares before it orders anything — so every mutation of
    /// the registry may call it.
    fn certificate_changed(&self) {
        if let Some(certificate) = self.certificate.get() {
            certificate.subdomains_changed(&self.certificate_subdomains());
        }
    }

    /// The subdomains the certificate has to cover: every mounted
    /// application's, and the admin UI's when it has one of its own.
    pub fn certificate_subdomains(&self) -> Vec<String> {
        let mut names = self.subdomains();
        if let Some(admin) = self.admin.subdomain()
            && !names.contains(&admin)
        {
            names.push(admin);
            names.sort_unstable();
        }
        names
    }

    /// Mount an app on its declared subdomain, refusing a collision.
    ///
    /// Two apps may not claim the same subdomain — it is how a request is routed
    /// to one of them, so a collision is a configuration error rather than a
    /// last-one-wins surprise. Use [`remount`](AppMounts::remount) to replace the
    /// app already on a subdomain (an edit or a rebuild).
    pub fn mount(&self, app: MountedApp) -> Result<()> {
        let subdomain = app.app.subdomain.clone();
        let mut mounts = self.write();
        if mounts.contains_key(&subdomain) {
            return Err(Error::config(format!(
                "two applications claim the subdomain `{subdomain}`"
            )));
        }
        mounts.insert(subdomain, Arc::new(app));
        // The lock is dropped first: ordering a certificate must not be done
        // while every reader of the registry is blocked behind it.
        drop(mounts);
        self.certificate_changed();
        Ok(())
    }

    /// Mount an app, **replacing** whatever was on its subdomain — the runtime
    /// re-mount an edit or a rebuild does.
    ///
    /// A request in flight against the previous mount keeps serving from the
    /// [`Arc`] it already cloned; the next request resolves the new one.
    pub fn remount(&self, app: MountedApp) {
        let subdomain = app.app.subdomain.clone();
        // A security event (SM6.2): a deployment, a build or a re-projection
        // changes what this application serves, and new fingerprints and routes
        // from it are expected from here on rather than suspicious.
        sc_events::config_changed("deployment", Some(&subdomain), &[]);
        self.write().insert(subdomain, Arc::new(app));
        // A re-mount is usually the same subdomain again, where this is a no-op —
        // but an application whose subdomain was *edited* arrives here too, and
        // that is a name nothing has a certificate for.
        self.certificate_changed();
    }

    /// Unmount the app on `subdomain`, so it stops resolving. Returns whether one
    /// was there to remove.
    pub fn unmount(&self, subdomain: &str) -> bool {
        let removed = self.write().remove(subdomain).is_some();
        // Reported, and deliberately not an order: the certificate does not
        // shrink while the process runs (see [`AcmeCertificate`](crate::tls::AcmeCertificate)).
        // This is here so a rename — unmount then mount — cannot leave the
        // certificate behind whichever half runs last.
        if removed {
            self.certificate_changed();
        }
        removed
    }

    /// Re-project the API providers of every mounted app that exposes `table`,
    /// so a change to that table's access rules takes effect **with no restart
    /// and no rebuild** — the table-side counterpart to the live app remount an
    /// edit already does (§13.2, "the mount registry is live").
    ///
    /// This closes a seam that is otherwise invisible until it bites. A
    /// provider encodes a table's access rules — [`RestProvider::project`] reads
    /// `table.access` when it builds the endpoint set (§7) — and it is built
    /// from the catalog **at mount time**. So a mounted app goes on enforcing
    /// the rules the table had when it was mounted, and an admin who tightens a
    /// role watches it save and change nothing until the next restart. That is
    /// exactly the silent no-op this method exists to prevent, and it is why the
    /// table-settings handlers call it.
    ///
    /// The framework — the built bundle — is left untouched, and deliberately:
    /// an access change alters *who may reach* an app's data, not a single byte
    /// the app serves, so re-running the bundler would be wasted work. This
    /// re-projects the providers against the current catalog and keeps the
    /// existing framework, which is why it is cheap enough to run on every
    /// settings save.
    ///
    /// A provider that fails to re-project (a table the app declares has since
    /// been dropped, say) leaves that app on its previous mount and returns the
    /// error, rather than tearing a working app down over a change to an
    /// unrelated one — the same "one bad app must not take the others with it"
    /// rule [`mount_all`] follows.
    pub fn refresh_table(&self, table: &str) -> Result<Vec<ReprojectedApp>> {
        self.reproject(|app| app.tables.iter().any(|t| t == table))
    }

    /// Re-project the API providers of every mounted app that exposes a trigger,
    /// so a change to the trigger set takes effect with no restart — the
    /// trigger-side counterpart of [`refresh_table`](AppMounts::refresh_table),
    /// and for the same reason.
    ///
    /// A provider encodes an exposed trigger's `min_role` as its endpoint's auth
    /// requirement, resolved from the live set **at mount time**. So without this,
    /// an admin who tightens a trigger's role watches it save and change nothing
    /// until the next restart — and, worse, an admin who *deletes* an exposed
    /// trigger leaves its endpoint mounted, answering with the dispatcher's
    /// "no trigger named" instead of not being there.
    ///
    /// Every app with a non-empty exposed subset is re-projected rather than only
    /// the ones naming the trigger that changed: the caller (a create, an update,
    /// a delete) knows which row it touched, but a *rename* changes two names at
    /// once, and re-projecting an app whose endpoints turn out identical costs a
    /// walk of its tables.
    pub fn refresh_triggers(&self) -> Result<Vec<ReprojectedApp>> {
        self.reproject(|app| !app.triggers.is_empty())
    }

    /// Re-project the providers of every mounted app matching `select`, keeping
    /// each app's built framework as it is — and rewrite those apps' generated
    /// files, so the projection in memory and the client on disk describe the
    /// same API.
    ///
    /// Returns what it did, because the caller may be a model rather than a
    /// screen: an `edit_schema` batch reports the applications it moved, and
    /// which of them are served from a bundle this **kept** rather than rebuilt
    /// (see [`ReprojectedApp`] and §13.6).
    fn reproject(&self, select: impl Fn(&Application) -> bool) -> Result<Vec<ReprojectedApp>> {
        let Some(catalog) = self.catalog() else {
            return Ok(Vec::new());
        };
        // Snapshot the affected mounts under the read lock, then rebuild outside
        // it: `MountedApp::new` touches the catalog, and holding the registry
        // lock across that is neither needed nor wise.
        let affected: Vec<Arc<MountedApp>> = self
            .read()
            .values()
            .filter(|m| select(&m.app))
            .cloned()
            .collect();
        let apps: Vec<Application> = affected.iter().map(|m| m.app.clone()).collect();
        // Read off the mount rather than the record: whether an application is
        // served from a built bundle is its *framework's* answer, and only the
        // mounted instance has one.
        let report: Vec<ReprojectedApp> = affected
            .iter()
            .map(|m| ReprojectedApp {
                id: m.app.id.0.to_string(),
                subdomain: m.app.subdomain.clone(),
                wants_build: m.framework.build().is_some(),
            })
            .collect();
        for mounted in affected {
            let refreshed = MountedApp::new_with(
                mounted.app.clone(),
                mounted.framework.clone(),
                catalog,
                self.evaluator(),
                self.triggers(),
            )?;
            self.remount(refreshed);
        }
        self.reemit_clients(apps);
        Ok(report)
    }

    /// Rewrite the generated files (`src/feldspar/**`) of each of `apps`, in the
    /// background — the automatic half of "if the API definition changes, the
    /// client code must be updated automatically" (GOALS, decision 10).
    ///
    /// A re-projection means the app's endpoint set just changed: a column
    /// added, a table's access tightened, a trigger's role. The projection in
    /// memory changes at once; without this, the `client.ts` and `schema.sql` in
    /// the app's source tree would go on describing the API as it was until
    /// somebody built, which is precisely the drift §13.1 exists to prevent.
    ///
    /// **Background and non-fatal.** The caller is a synchronous schema
    /// observer running inside somebody's admin request, and writing files
    /// through a store is neither its job nor fast; more importantly, a re-emit
    /// that fails (an unreachable store, a `code` app with no client path)
    /// must never take a mounted application down or fail the schema change
    /// that triggered it. So it is spawned, and its failures are logged in the
    /// operator's console beside every other thing that went wrong at boot.
    ///
    /// With no Tokio runtime — a unit test constructing an `AppMounts` by hand —
    /// there is nothing to spawn onto and nothing to do.
    fn reemit_clients(&self, apps: Vec<Application>) {
        if apps.is_empty() {
            return;
        }
        let (Some(catalog), Ok(handle)) = (
            self.catalog().cloned(),
            tokio::runtime::Handle::try_current(),
        ) else {
            return;
        };
        let triggers = self.triggers().cloned();
        handle.spawn(async move {
            for app in apps {
                // A framework constructed from a factory (Saltcorn UI) has no
                // source tree and so no client to rewrite; asking would log a
                // "no build step" on every change to one.
                if sc_app::framework_factory(&app.framework.name).is_some() {
                    continue;
                }
                match sc_app::emit_app_client(&catalog, &app, triggers.as_ref()).await {
                    // An app with no generated client is a configuration, not a
                    // failure, and it says nothing.
                    Ok(_) => {}
                    Err(e) => eprintln!(
                        "feldspar: application `{}` changed, but its generated client \
                         could not be rewritten: {e}",
                        app.subdomain
                    ),
                }
            }
        });
    }

    /// The app served on `subdomain`, as an [`Arc`] the caller holds after the
    /// read lock is released.
    pub fn get(&self, subdomain: &str) -> Option<Arc<MountedApp>> {
        self.read().get(subdomain).cloned()
    }

    /// Put a changed application **record** in front of the running mount,
    /// without rebuilding anything (§16.1, task 4.4).
    ///
    /// The case this exists for is the locale set: which languages an
    /// application serves is a property of its record, the router negotiates
    /// against it, and a server-rendered framework reads it as it renders — so
    /// a mount still holding yesterday's record would go on serving English
    /// after the admin turned French on.
    ///
    /// **Not a build.** An application served from a bundle keeps its bundle
    /// and its framework; only the record and the providers are rebuilt. One
    /// that is *constructed* rather than built — Saltcorn UI — is re-mounted
    /// through its factory, because its framework holds the record itself, and
    /// for such a framework that costs no bundler.
    ///
    /// An application that is not mounted is not an error: saving a locale set
    /// on an application nobody has built yet is an ordinary thing to do.
    ///
    /// A record whose **subdomain** changed moves the mount with it: the
    /// application answers on the new name from the next request on, and the
    /// old one goes back to resolving nothing.
    pub async fn refresh_mount(&self, app: Application) -> Result<()> {
        let Some(catalog) = self.catalog() else {
            return Ok(());
        };
        // Found by id, not by subdomain: the subdomain is part of the record,
        // so an edit that changes it would look for the mount under a name it
        // is not on yet, find nothing, and leave the application serving at its
        // old address until a restart.
        let Some(mounted) = self.mounted_by_id(app.id) else {
            return Ok(());
        };
        let previous = mounted.app.subdomain.clone();
        let moved = previous != app.subdomain;
        if mounted.framework.build().is_some() {
            let refreshed = MountedApp::new_with(
                app,
                mounted.framework.clone(),
                catalog,
                self.evaluator(),
                self.triggers(),
            )?;
            self.remount(refreshed);
        } else {
            build_and_mount(self, app).await?;
        }
        // After the new mount, so a failure above leaves the old address up.
        if moved {
            self.unmount(&previous);
        }
        Ok(())
    }

    /// The mount of the application `id`, whatever subdomain it is on.
    fn mounted_by_id(&self, id: sc_app::AppId) -> Option<Arc<MountedApp>> {
        self.read().values().find(|m| m.app.id == id).cloned()
    }

    /// Drop every mounted app's cached catalogues, so the next request for one
    /// re-reads its store (§16.1, D7).
    ///
    /// Called when a translation is saved. It is a sweep over the mounts rather
    /// than a lookup by id because the admin API holds the application, not the
    /// mount, and a handful of applications is what a server has; the
    /// alternative is a second index that exists for one caller.
    pub fn invalidate_catalogs(&self, id: sc_app::AppId) {
        for mounted in self.read().values() {
            if mounted.app.id == id {
                mounted.invalidate_catalogs();
            }
        }
    }

    /// Drop **every** mounted app's cached catalogues — what saving the
    /// instance catalogue calls, since each app serves it under its own
    /// (TODO F6).
    pub fn invalidate_all_catalogs(&self) {
        for mounted in self.read().values() {
            mounted.invalidate_catalogs();
        }
    }

    /// The catalog the apps' providers run against.
    pub fn catalog(&self) -> Option<&Arc<Catalog>> {
        self.catalog.as_ref()
    }

    /// Whether any app is mounted.
    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// The mounted subdomains, sorted.
    pub fn subdomains(&self) -> Vec<String> {
        let mut names: Vec<String> = self.read().keys().cloned().collect();
        names.sort_unstable();
        names
    }

    /// Read the mounts, recovering from a poisoned lock: a panic while mounting
    /// must not take the whole registry down — the worst a torn write leaves is a
    /// stale entry, which the next mount overwrites.
    fn read(&self) -> std::sync::RwLockReadGuard<'_, HashMap<String, Arc<MountedApp>>> {
        self.by_subdomain.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Write the mounts, recovering from a poisoned lock (see [`read`](Self::read)).
    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<String, Arc<MountedApp>>> {
        self.by_subdomain.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// A random preview label: twelve lowercase letters and digits.
fn new_label() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_owned()
}

/// The previews a coding run's `check` mounts and `view_app` looks at (TODO
/// §7b), through the seam `sc-agent` declares.
#[async_trait::async_trait]
impl AppPreviewer for AppMounts {
    /// Build a [`MountedApp`] from the stored application and the bundle a green
    /// build just wrote — the same framework and API providers a real mount
    /// builds — and mount it as the run's preview.
    async fn mount_preview(
        &self,
        run: RunId,
        subdomain: &str,
        output_dir: &Path,
    ) -> Result<PreviewInfo> {
        let catalog = self.catalog().ok_or_else(|| {
            Error::config("this server was built with no catalog, so it cannot mount a preview")
        })?;
        let app = sc_app::load_application_by_subdomain(catalog, subdomain)
            .await?
            .ok_or_else(|| Error::invalid(format!("no application is served at `{subdomain}`")))?;
        // Nothing was built, so there is no bundle: the preview is constructed
        // exactly as the live mount is, and serves what it serves.
        if let Some(factory) = sc_app::framework_factory(&app.framework.name) {
            let framework = construct(self, &*factory, &app).await?;
            let mounted =
                MountedApp::new_with(app, framework, catalog, self.evaluator(), self.triggers())?;
            return Ok(AppMounts::mount_preview(self, run, mounted));
        }
        let source = app_source_from_config(&app.framework)?;
        let dir = output_dir.to_owned();
        let bundle = tokio::task::spawn_blocking(move || sc_app::AssetBundle::from_dir(&dir))
            .await
            .map_err(|e| Error::msg(format!("loading the preview bundle: {e}")))??;
        let framework = sc_app::mount_code_framework(
            &app,
            bundle,
            source.build.clone(),
            self.triggers().cloned(),
        )?;
        let mounted =
            MountedApp::new_with(app, framework, catalog, self.evaluator(), self.triggers())?;
        Ok(AppMounts::mount_preview(self, run, mounted))
    }

    fn preview(&self, run: RunId, subdomain: &str) -> Option<PreviewInfo> {
        let mut previews = self.previews_mut();
        let (label, preview) = previews
            .by_label
            .iter_mut()
            .find(|(_, p)| p.run == run && p.mounted.app.subdomain == subdomain)?;
        preview.last_used = Instant::now();
        let label = label.clone();
        drop(previews);
        Some(self.preview_info(&label, subdomain))
    }

    fn unmount_previews(&self, run: RunId) {
        self.unmount_run_previews(run);
    }
}

/// A mounted app re-projects when the schema underneath it moves (Phase 7).
///
/// This used to be a `refresh_table` call in each of the three admin handlers
/// that changed a schema, which worked only while an HTTP request was the only
/// way to change one. Now that an **agent** can (§11.3), the notification has to
/// come from where the change is made — `sc_api::schema_edit` — and that crate
/// cannot name this one. So the catalog carries the seam and this is the
/// implementation the server installs into it at boot; the handlers' own
/// `refresh_table` calls are gone rather than double-firing beside it.
///
/// A **dropped** table is re-projected like any other change: an app that
/// declared it must stop serving endpoints for a table that is not there, and
/// [`reproject`](AppMounts::reproject) leaving a failing app on its previous
/// mount is the right outcome — the admin sees the error and fixes the app's
/// table subset.
impl SchemaObserver for AppMounts {
    fn schema_changed(
        &self,
        _catalog: &Catalog,
        change: &SchemaChanged,
    ) -> Result<Vec<ReprojectedApp>> {
        self.refresh_table(change.table())
    }
}

/// Serve an application again after its stored record changed below the admin
/// API — a module's `schema` ask connected the tables it created to the
/// application whose request ran it (TODO ST1.3). The mount is rebuilt from
/// what is stored, as a rename's is (`table_rename`), so the live socket, the
/// analytics scope and the next re-projection see the new tables.
#[async_trait::async_trait]
impl sc_catalog::ApplicationHook for AppMounts {
    async fn application_changed(&self, catalog: &Catalog, app: uuid::Uuid) -> Result<Vec<String>> {
        let Some(app) = sc_app::load_application(catalog, sc_app::AppId(app)).await? else {
            return Ok(Vec::new());
        };
        if self.get(&app.subdomain).is_none() {
            return Ok(vec![format!(
                "application `{}` is not being served, so its new tables are served when it is",
                app.name
            )]);
        }
        let name = app.name.clone();
        Ok(match mount_from_disk(self, app).await {
            Ok(_) => Vec::new(),
            Err(e) => vec![format!(
                "application `{name}` could not be mounted again with its new tables: {e}"
            )],
        })
    }
}

/// The same arrangement for the **trigger** set, and for the same reason one
/// sentence further on: an agent carrying `admin_copilot` (§11.3) can now save
/// and delete triggers, so the re-projection cannot live in the admin handler
/// that used to be the only writer. `sc-action` — where every writer's reload
/// lands — cannot name this crate, so it carries the seam and this is what the
/// server installs into it at boot.
impl sc_action::TriggerObserver for AppMounts {
    fn triggers_changed(&self, _catalog: &Catalog) -> Result<()> {
        // The report is dropped here and only here: a trigger's `min_role` moving
        // changes an endpoint's auth requirement, not a line of the generated
        // client, so there is no stale bundle for anybody to be told about.
        self.refresh_triggers().map(|_| ())
    }
}

/// Build an application from its stored configuration and mount it live on its
/// subdomain, with **no process restart** (design §13.2).
///
/// An application whose framework is constructed rather than built — one with
/// a factory in `sc-app`'s registry, like Saltcorn UI — is mounted by its
/// factory and reports an empty build.
///
/// This is the runtime create/edit path: resolve the app's build step from its
/// framework config, run the bundler, and [`remount`](AppMounts::remount) the
/// resulting framework — replacing any earlier version on the same subdomain.
///
/// A **failed build leaves the previously mounted version serving**: the build
/// runs to completion before anything is mounted, so an `Err` here — carrying the
/// bundler's own diagnostics (§16) — never disturbs what is already up.
pub async fn build_and_mount(apps: &AppMounts, app: Application) -> Result<sc_app::BuildReport> {
    build_and_mount_with(apps, app, false).await
}

/// [`build_and_mount`], or with `quick` the dev loop's build
/// ([`sc_app::build_application_quick`]): no regenerated client, no
/// prerendering, and an install only when the manifests changed, without the
/// packages' install scripts unless the Development setting says to run them
/// — what the IDE runs on save.
pub async fn build_and_mount_with(
    apps: &AppMounts,
    app: Application,
    quick: bool,
) -> Result<sc_app::BuildReport> {
    let catalog = apps.catalog().ok_or_else(|| {
        Error::config("this server was built with no catalog, so it cannot mount applications")
    })?;
    refuse_unknown_framework(&app)?;
    if let Some(factory) = sc_app::framework_factory(&app.framework.name) {
        mount_constructed(apps, &*factory, app).await?;
        // Nothing was built, and the report says so: no bundle, no output, no
        // log.
        return Ok(sc_app::BuildReport {
            bundle: sc_app::AssetBundle::new(),
            output_dir: PathBuf::new(),
            git_repo: false,
            stdout: String::new(),
            stderr: String::new(),
            client_path: None,
            installed: false,
            install_log: None,
            reused: false,
        });
    }
    let source = app_source_from_config(&app.framework)?;
    let report = if quick {
        let scripts = match sc_config::install_scripts_on_save(catalog).await? {
            true => sc_app::InstallScripts::Run,
            false => sc_app::InstallScripts::Skip,
        };
        sc_app::build_application_quick(catalog, &app, &source, apps.triggers(), scripts).await?
    } else {
        build_application(catalog, &app, &source, apps.triggers()).await?
    };
    // The build step travels onto the mounted framework, as
    // [`sc_app::build_code_framework`] already does it: `Framework::build()` is
    // how the rest of the process asks "is this application served from a bundle
    // somebody has to rebuild?", and a mount that dropped the answer would make
    // every re-projection report say no (§13.6).
    let framework = sc_app::mount_code_framework(
        &app,
        report.bundle.clone(),
        source.build.clone(),
        apps.triggers().cloned(),
    )?;
    // A website's A/B tests are reported in the Analytics UI (TODO-astro
    // W3.6): its workspace is there from the first full build, made once and
    // the admin's after that. Nothing to report must not fail a build.
    let site = (app.framework.name == ASTRO_FRAMEWORK && !quick).then(|| app.name.clone());
    let mounted = MountedApp::new_with(app, framework, catalog, apps.evaluator(), apps.triggers())?;
    apps.remount(mounted);
    if let Some(site) = site
        && let Err(e) = sc_analytics::ab::ensure_ab_workspace(catalog, &site).await
    {
        eprintln!(
            "feldspar: making the A/B tests workspace of {site}: {}",
            e.chain()
        );
    }
    Ok(report)
}

/// The Astro module's framework, whose sites may run A/B tests.
const ASTRO_FRAMEWORK: &str = "astro";

/// Mount `app` from what its last build left on disk, **running no bundler** —
/// what boot ([`mount_all`]) and a `SIGHUP` reload both do. Returns how many
/// assets were read.
///
/// The mount is indistinguishable from the one [`build_and_mount`] produces —
/// same framework from [`sc_app::mount_code_framework`] with the same build step
/// on it, same providers —
/// because the only difference between the two paths is who ran the bundler.
/// An application that has never been built has no output to load, and the
/// error says to build it first.
///
/// A framework with nothing on disk (Saltcorn UI, `none`) is constructed by its
/// factory, which re-reads its views and pages under a new generation.
pub(crate) async fn mount_from_disk(apps: &AppMounts, app: Application) -> Result<usize> {
    let catalog = apps.catalog().ok_or_else(|| {
        Error::config("this server was built with no catalog, so it cannot mount applications")
    })?;
    refuse_unknown_framework(&app)?;
    if let Some(factory) = sc_app::framework_factory(&app.framework.name) {
        mount_constructed(apps, &*factory, app).await?;
        return Ok(0);
    }
    let source = app_source_from_config(&app.framework)?;
    let bundle = load_app_bundle(catalog, &source)?;
    let assets = bundle.len();
    let framework =
        sc_app::mount_code_framework(&app, bundle, source.build.clone(), apps.triggers().cloned())?;
    let mounted = MountedApp::new_with(app, framework, catalog, apps.evaluator(), apps.triggers())?;
    apps.remount(mounted);
    Ok(assets)
}

/// Refuse to serve or build `app` when this server does not know its framework
/// ([`sc_app::framework_known`]) — one switched off in this release, or a
/// module's that was uninstalled. Without this a name with no factory would be
/// taken for a built framework and fail somewhere less clear. The application
/// stays stored and listed; the admin UI marks it "Unknown framework".
pub(crate) fn refuse_unknown_framework(app: &Application) -> Result<()> {
    if sc_app::framework_known(&app.framework.name) {
        return Ok(());
    }
    Err(Error::config(format!(
        "application `{}` is on the framework `{}`, which this server does not have, so it \
         is not served",
        app.subdomain, app.framework.name
    )))
}

/// Construct `app`'s framework through `factory` and mount it.
async fn mount_constructed(
    apps: &AppMounts,
    factory: &dyn sc_app::FrameworkFactory,
    app: Application,
) -> Result<()> {
    let catalog = apps.catalog().ok_or_else(|| {
        Error::config("this server was built with no catalog, so it cannot mount applications")
    })?;
    let framework = construct(apps, factory, &app).await?;
    let mounted = MountedApp::new_with(app, framework, catalog, apps.evaluator(), apps.triggers())?;
    apps.remount(mounted);
    Ok(())
}

/// Construct `app`'s framework through `factory` — a framework with nothing to
/// build (Saltcorn UI, `none`).
///
/// What it needs to serve anything — a bundle, a runtime — is checked by the
/// factory here, on the mount, so a missing one is one line at boot (or one
/// error on save) rather than a failure on every request.
async fn construct(
    apps: &AppMounts,
    factory: &dyn sc_app::FrameworkFactory,
    app: &Application,
) -> Result<Arc<dyn Framework>> {
    let catalog = apps.catalog().ok_or_else(|| {
        Error::config("this server was built with no catalog, so it cannot mount applications")
    })?;
    factory
        .mount(
            app,
            sc_app::MountContext {
                catalog,
                evaluator: apps.evaluator(),
                triggers: apps.triggers().cloned(),
                bundle_dir: apps.framework_bundle(&app.framework.name),
            },
        )
        .await
        .map_err(|e| {
            let reason = match e.repr() {
                Repr::Config(m) | Repr::Invalid(m) => m.clone(),
                _ => e.to_string(),
            };
            Error::config(format!("application `{}`: {reason}", app.subdomain))
        })
}

/// Load every stored application and mount each from what its last build left
/// on disk — what the server does at boot (design §13.2).
///
/// **Boot builds nothing**, exactly as a `SIGHUP` reload does not
/// ([`mount_from_disk`]): running every application's bundler (or even keying
/// its source tree to decide whether to) was most of the start-up time. An
/// application that has never been built is skipped with a line saying so, and
/// the Build button mounts it without a restart.
///
/// **A single app that fails to mount must not stop the server or the other
/// apps**, so a per-app failure is logged and skipped rather than propagated: the
/// operator gets a running server with the apps that mounted and a clear line
/// about the one that did not.
pub async fn mount_all(apps: &AppMounts) {
    let catalog = match apps.catalog() {
        Some(catalog) => catalog,
        // An admin-only server has nothing to mount.
        None => return,
    };
    let stored = match list_applications(catalog).await {
        Ok(apps) => apps,
        Err(e) => {
            eprintln!("feldspar: could not load applications to mount: {e}");
            return;
        }
    };
    for app in stored {
        let subdomain = app.subdomain.clone();
        match mount_from_disk(apps, app).await {
            Ok(_) => eprintln!("feldspar: mounted application `{subdomain}`"),
            Err(e) => eprintln!("feldspar: application `{subdomain}` not mounted, skipping: {e}"),
        }
    }
}

/// The application subdomain a `Host` names, given the server's base domain.
///
/// `blog.example.com` under base domain `example.com` is the app `blog`; the
/// base domain itself, a host under a different domain, or a deeper label
/// (`a.b.example.com`) is not an app — those fall through to the admin. The port
/// is ignored, so `blog.example.com:3032` resolves in local development.
///
/// Returns `None` when no base domain is configured: app routing is opt-in, and
/// guessing an app from an arbitrary `Host` header would let a request pick its
/// own app.
pub fn subdomain_of<'h>(host: &'h str, base_domain: Option<&str>) -> Option<&'h str> {
    let base = base_domain?;
    // Strip the port. An IPv6 literal host has no subdomain to find anyway, and
    // its colons would confuse this — but `[::1]` never matches a base domain.
    let host = host.split(':').next()?;
    let host = host.strip_suffix('.').unwrap_or(host); // tolerate a fully-qualified trailing dot
    let label = host.strip_suffix(base)?.strip_suffix('.')?;
    // Exactly one label: `blog` yes, `a.b` no.
    (!label.is_empty() && !label.contains('.')).then_some(label)
}

/// The application subdomain a `Host` names under the base domain, or, on a
/// `localhost` server, under a [`local_network_domain`].
pub fn subdomain_in<'h>(host: &'h str, base_domain: Option<&str>) -> Option<&'h str> {
    subdomain_of(host, base_domain).or_else(|| {
        let domain = local_network_domain(host, base_domain)?;
        subdomain_of(host, Some(domain))
    })
}

/// The `<IPv4>.nip.io` domain in `host`, when the server's base domain is
/// `localhost`; `None` on any other server.
///
/// An emulator or a phone cannot use `localhost` to reach this computer, so it
/// uses a nip.io name instead: nip.io resolves `todo.10.0.2.2.nip.io` to
/// `10.0.2.2` (this computer, seen from the Android emulator) and
/// `todo.192.168.1.20.nip.io` to `192.168.1.20` (this computer on the Wi-Fi).
/// Accepting these names gives no extra access, because anyone who can send
/// them could also send `todo.localhost` to the same server.
pub fn local_network_domain<'h>(host: &'h str, base_domain: Option<&str>) -> Option<&'h str> {
    if !base_domain?.eq_ignore_ascii_case(crate::LOOPBACK_BASE_DOMAIN) {
        return None;
    }
    let name = host.split(':').next()?;
    let name = name.strip_suffix('.').unwrap_or(name);
    let suffix_at = name.len().checked_sub(".nip.io".len())?;
    if !name.is_char_boundary(suffix_at) || !name[suffix_at..].eq_ignore_ascii_case(".nip.io") {
        return None;
    }
    // The four labels before `.nip.io` are the address.
    let labels: Vec<&str> = name[..suffix_at].rsplitn(5, '.').collect();
    let address = labels.get(..4)?;
    if !address
        .iter()
        .all(|l| l.parse::<u8>().is_ok() && !l.starts_with('+'))
    {
        return None;
    }
    // Four labels and the three dots between them.
    let address_len = address.iter().map(|l| l.len()).sum::<usize>() + 3;
    Some(&name[suffix_at - address_len..])
}

/// Whether `path` falls under a provider's `mount`.
///
/// `/api` claims `/api` and `/api/posts` but not `/apiary`; a mount of `/`
/// claims everything.
fn path_under_mount(mount: &str, path: &str) -> bool {
    if mount == "/" {
        return true;
    }
    path == mount || path.starts_with(&format!("{mount}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server offers the Analytics framework exactly when
    /// `ANALYTICS_FRAMEWORK_ENABLED` is on (it was held back from the first
    /// release, and is on again since 0.1.3), and Saltcorn UI always.
    #[test]
    fn the_analytics_framework_is_offered_while_switched_on() {
        install_compiled_frameworks();
        assert!(sc_app::framework_factory("saltcorn-ui").is_some());
        assert_eq!(
            sc_app::framework_factory(sc_analytics::app::ANALYTICS_FRAMEWORK).is_some(),
            crate::analytics_app::ANALYTICS_FRAMEWORK_ENABLED,
        );
    }

    #[test]
    fn subdomain_resolution() {
        let base = Some("example.com");
        assert_eq!(subdomain_of("blog.example.com", base), Some("blog"));
        // The port is ignored, so local development resolves.
        assert_eq!(subdomain_of("blog.example.com:3032", base), Some("blog"));
        // A fully-qualified name with a trailing dot is the same host.
        assert_eq!(subdomain_of("blog.example.com.", base), Some("blog"));

        // The base domain itself is not an app.
        assert_eq!(subdomain_of("example.com", base), None);
        // A deeper name is not a single app subdomain.
        assert_eq!(subdomain_of("a.b.example.com", base), None);
        // A different domain is not ours — notably one that merely *ends* with
        // the base domain's text.
        assert_eq!(subdomain_of("blog.notexample.com", base), None);
        assert_eq!(subdomain_of("evil.com", base), None);

        // Without a configured base domain, no host names an app: a request must
        // not be able to choose its own app via the Host header.
        assert_eq!(subdomain_of("blog.example.com", None), None);
    }

    #[test]
    fn a_localhost_server_answers_on_nip_io_names_of_ip_addresses() {
        let base = Some("localhost");
        assert_eq!(subdomain_in("todo.localhost:3032", base), Some("todo"));
        // The Android emulator's way to this computer, and a phone's.
        assert_eq!(
            subdomain_in("todo.10.0.2.2.nip.io:3032", base),
            Some("todo")
        );
        assert_eq!(subdomain_in("todo.192.168.1.50.NIP.IO", base), Some("todo"));
        assert_eq!(
            local_network_domain("todo.192.168.1.50.nip.io:3032", base),
            Some("192.168.1.50.nip.io")
        );
        // The domain itself is the admin's, as `localhost` is.
        assert_eq!(subdomain_in("10.0.2.2.nip.io:3032", base), None);
        assert_eq!(
            local_network_domain("10.0.2.2.nip.io", base),
            Some("10.0.2.2.nip.io")
        );
        // Not an IPv4 address, or not nip.io: nobody's.
        for host in [
            "todo.10.0.2.nip.io",
            "todo.10.0.2.256.nip.io",
            "todo.a.0.2.2.nip.io",
            "todo.10.0.2.2.sslip.io",
            "todo.evil.com",
        ] {
            assert_eq!(subdomain_in(host, base), None, "{host}");
        }
        // A server with a real domain answers on that alone.
        assert_eq!(
            subdomain_in("todo.10.0.2.2.nip.io", Some("example.com")),
            None
        );
        assert_eq!(subdomain_in("todo.10.0.2.2.nip.io", None), None);
    }

    #[test]
    fn refreshing_a_table_on_an_admin_only_server_is_a_no_op() {
        // No catalog means no apps can be mounted, so there is nothing to
        // re-project — and the table-settings handlers call this unconditionally,
        // so it must be a quiet success rather than an error on that server.
        let apps = AppMounts::none();
        assert!(apps.refresh_table("posts").is_ok());
    }

    #[test]
    fn mount_prefix_matching() {
        assert!(path_under_mount("/api", "/api"));
        assert!(path_under_mount("/api", "/api/posts"));
        // A prefix that is not a path boundary does not match.
        assert!(!path_under_mount("/api", "/apiary"));
        assert!(!path_under_mount("/api", "/other"));
        // A root mount claims everything.
        assert!(path_under_mount("/", "/anything/at/all"));
    }
}
