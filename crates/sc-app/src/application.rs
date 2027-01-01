//! The [`Application`] model (design §13.2).
//!
//! Multiple applications share one data layer; each sees only the subset of
//! tables and file stores it declares, is served on its own subdomain by one
//! primary [`Framework`](crate::Framework), exposes any number of API providers
//! (each on a sub-path), serves any number of [`StaticDir`]s, and carries a
//! [`CspPolicy`] that is **strict by default**. This module owns the pure-data
//! model; the behaviour of serving an app lives behind the
//! `Framework`/`ApiProvider` traits, and the row it is stored as lives in
//! [`store`](crate::store).
//!
//! An application has nothing to introspect — unlike a table, it exists only as
//! stored configuration — so its `_fd_applications` row is its only definition
//! (§13.2). That is why [`AppId`] is a UUID (the §9 rule for stored metadata)
//! while `TableId`/`FileStoreId` remain names: an app's *identity* is its row,
//! and the human-facing key that must be unique is its
//! [`subdomain`](Application::subdomain), which is what routing dispatches on.

use sc_catalog::FileStoreId;
use sc_types::Attrs;
use sc_types::Role;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::exposed_agents::AgentExposure;
use crate::uploads::UploadSlot;

/// Identifies an application within the server: the UUID primary key of its
/// `_fd_applications` row (design §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AppId(pub Uuid);

impl AppId {
    /// Mint an id for a new application.
    pub fn new() -> AppId {
        AppId(Uuid::new_v4())
    }
}

impl Default for AppId {
    fn default() -> Self {
        AppId::new()
    }
}

impl std::fmt::Display for AppId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A reference to an application's primary (or extra) UI framework, resolved to a
/// concrete [`Framework`](crate::Framework) at mount time.
///
/// The reference is pure data — a framework `name` (`"code"`, `"saltcorn-v1"`, …)
/// plus its `config` — so an [`Application`] stays serialisable and comparable
/// while the runtime owns the trait object. Mirrors how an
/// [`Endpoint`](sc_api::Endpoint) names its handler rather than holding it.
///
/// `config` is [`Attrs`] (a JSON object) rather than a string map because it must
/// hold whatever that framework's `config_spec()` describes (§13.3) — booleans,
/// numbers and lists as well as strings — and because the admin UI renders its
/// form from that spec and posts the result back as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameworkRef {
    /// The framework's registered name.
    pub name: String,
    /// Framework-specific configuration (e.g. the source/output sub-paths of a
    /// code framework's file store), validated against its `config_spec`.
    pub config: Attrs,
}

impl FrameworkRef {
    /// A reference to the framework registered under `name`, with no config.
    pub fn new(name: impl Into<String>) -> FrameworkRef {
        FrameworkRef {
            name: name.into(),
            config: Attrs::new(),
        }
    }

    /// Set a config key, returning `self` for chaining.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Json>) -> FrameworkRef {
        self.config.insert(key.into(), value.into());
        self
    }

    /// A config setting as a string, if present and textual.
    pub fn config_str(&self, key: &str) -> Option<&str> {
        self.config.get(key)?.as_str()
    }
}

/// A reference to a trigger the application exposes through its API (design
/// §10.2), by the trigger's unique **name**.
///
/// A name rather than the trigger's id, and deliberately: the name is what the
/// endpoint is built from (`POST {mount}/actions/{name}`) and what the generated
/// client's method is called (`runFoo`), so it is already the app's contract with
/// its own code. Referring by id would let a rename silently repoint a published
/// endpoint at a differently-named action; referring by name breaks the reference
/// visibly, which is what a rename *is*.
///
/// A newtype because an app's declaration is several lists of names, and a
/// trigger's name passed where a stream's belongs should not compile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TriggerRef(pub String);

impl TriggerRef {
    /// A reference to the trigger named `name`.
    pub fn new(name: impl Into<String>) -> TriggerRef {
        TriggerRef(name.into())
    }
}

impl std::fmt::Display for TriggerRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A reference to a stream the application exposes to its pages (TODO
/// "Streams" §10, TODO.md "Live updates"), by the stream's unique **name**.
///
/// [`TriggerRef`]'s shape, word for word, and for its reasons: the name is what
/// a page subscribes to on the live socket (`{"type":"subscribe","stream":…}`
/// on `GET {mount}/live`) and what the generated client's accessor is called
/// (`live.{name}`), so it is already the app's contract with its own code. A
/// rename breaks the reference visibly, which is what a rename *is*.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StreamRef(pub String);

impl StreamRef {
    /// A reference to the stream named `name`.
    pub fn new(name: impl Into<String>) -> StreamRef {
        StreamRef(name.into())
    }
}

impl std::fmt::Display for StreamRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One API provider enabled for an application, mounted on a sub-path (design
/// §13.4). The MVP ships a REST provider; the model carries the provider `name`
/// so GraphQL/gRPC/tRPC/MCP slot in later without a shape change.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiConfig {
    /// The provider name (`"rest"`, `"graphql"`, …).
    pub provider: String,
    /// The sub-path the provider is mounted at within the application, e.g.
    /// `/api`. Normalised to a leading slash and no trailing slash.
    pub mount: String,
    /// Provider-specific configuration, validated on save against the spec the
    /// provider declares
    /// ([`api_provider_config_spec`](crate::api_provider_config_spec)).
    ///
    /// [`Attrs`] rather than a string map, and for the same reasons
    /// [`FrameworkRef::config`] is: GraphQL's aggregation switch is a boolean
    /// and its four bounds are numbers, and the admin form renders the
    /// provider's declared spec and posts the result back as JSON — with no
    /// provider-specific code in the form.
    pub config: Attrs,
}

impl ApiConfig {
    /// A provider `provider` mounted at `mount` (the mount is normalised to a
    /// single leading slash with no trailing slash), with no settings.
    pub fn new(provider: impl Into<String>, mount: impl Into<String>) -> ApiConfig {
        ApiConfig {
            provider: provider.into(),
            mount: normalize_mount(&mount.into()),
            config: Attrs::new(),
        }
    }

    /// Set a config key, returning `self` for chaining.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Json>) -> ApiConfig {
        self.config.insert(key.into(), value.into());
        self
    }

    /// Replace the whole config bag, returning `self` for chaining — how a
    /// caller that already has one (a provider's limits rendered back to
    /// settings) states it in one move.
    pub fn with_config(mut self, config: Attrs) -> ApiConfig {
        self.config = config;
        self
    }
}

/// A subdirectory of one of the app's file stores, served as static assets under
/// a sub-path of the app (design §13.2).
///
/// Deliberately separate from the framework's own bundle: the framework serves
/// the app's UI, a `StaticDir` serves files that are simply *there* — docs,
/// media, a downloads folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticDir {
    /// The sub-path within the app the directory is served at, e.g. `/docs`.
    /// Normalised like an [`ApiConfig`] mount.
    pub mount: String,
    /// The file store the directory lives in — which should be one the app
    /// declares access to.
    pub store: FileStoreId,
    /// The subdirectory within that store (`""` = the store's root).
    pub path: String,
}

impl StaticDir {
    /// Serve `path` within `store` at the app sub-path `mount`.
    pub fn new(mount: impl Into<String>, store: FileStoreId, path: impl Into<String>) -> StaticDir {
        StaticDir {
            mount: normalize_mount(&mount.into()),
            store,
            path: path.into(),
        }
    }

    /// The path **within the store** that `rest` — the remainder of a request
    /// path after the mount — names, or `None` if it escapes the directory
    /// (design §13.2).
    ///
    /// The remainder is resolved rather than string-matched: each segment is
    /// percent-decoded first, `.` is dropped, and `..` pops the segment before
    /// it. That order is the point — an escape written `%2e%2e` is the same
    /// escape, and a check that ran before decoding would miss it. Popping past
    /// the directory's own root is `None`, which is the caller's 404: a mount
    /// is a window onto a subdirectory, not onto the store.
    pub fn resolve(&self, rest: &str) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        for segment in rest.split('/') {
            let segment = percent_decode(segment);
            match segment.as_str() {
                "" | "." => continue,
                ".." => {
                    // Nothing left to pop means the request has walked out of
                    // the directory it was served from.
                    parts.pop()?;
                }
                // A decoded separator or a NUL would turn one segment into two,
                // or into something the backend reads differently. Neither is a
                // filename.
                _ if segment.contains(['/', '\\', '\0']) => return None,
                _ => parts.push(segment),
            }
        }
        let base = self.path.trim_matches('/');
        let within = parts.join("/");
        Some(match (base.is_empty(), within.is_empty()) {
            (true, _) => within,
            (false, true) => base.to_owned(),
            (false, false) => format!("{base}/{within}"),
        })
    }

    /// The **app-root-relative** URL that serves the store path `store_path`
    /// through this directory, or `None` when that path is not inside it
    /// (design §13.2).
    ///
    /// [`resolve`](StaticDir::resolve)'s inverse, and its inverse on purpose:
    /// the router answers a request by resolving, so anything that *describes*
    /// a URL — `list_assets`, the agent's session header — has to build it the
    /// same way round or it will describe URLs the router does not answer.
    /// Segments are percent-encoded, because `resolve` decodes them.
    ///
    /// Relative rather than absolute for the reason `preview_pane_url` gives:
    /// an absolute URL baked into a page follows the application from
    /// `localhost` to production as a broken link.
    pub fn url_for(&self, store_path: &str) -> Option<String> {
        let base = self.path.trim_matches('/');
        let path = store_path.trim_matches('/');
        let within = match base.is_empty() {
            true => path,
            false if path == base => "",
            false => path.strip_prefix(&format!("{base}/"))?,
        };
        let rest = within
            .split('/')
            .filter(|s| !s.is_empty())
            .map(percent_encode)
            .collect::<Vec<_>>()
            .join("/");
        Some(match (self.mount.as_str(), rest.is_empty()) {
            ("/", _) => format!("/{rest}"),
            (mount, true) => mount.to_owned(),
            (mount, false) => format!("{mount}/{rest}"),
        })
    }
}

/// Decode a path segment's `%XX` escapes, as UTF-8. A malformed escape stays as
/// it is; `+` is a plus, because it is a space only in a query.
pub(crate) fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Encode a path segment for a URL, keeping the RFC 3986 unreserved characters
/// and `~`. The inverse of [`percent_decode`], so a name with a space or a `#`
/// in it survives the round trip through a request path.
pub(crate) fn percent_encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Whether `path` falls under `mount` — the mount itself, or anything below it.
pub(crate) fn path_under_mount(mount: &str, path: &str) -> bool {
    if mount == "/" {
        return true;
    }
    path == mount || path.starts_with(&format!("{mount}/"))
}

/// Normalise a mount/sub-path to a single leading slash and no trailing slash;
/// `""` and `"/"` both become `"/"`.
fn normalize_mount(raw: &str) -> String {
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        format!("/{trimmed}")
    }
}

/// A Content-Security-Policy for an application (design §12/§13.2). Strict by
/// default: because the admin/app UI is a bundled React SPA with no inline
/// scripts, CSP is satisfied structurally, so the default policy locks every
/// resource to the app's own origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CspPolicy {
    /// Directive name (`default-src`, `script-src`, …) → its source list. Order
    /// is stable so the rendered header is deterministic.
    pub directives: BTreeMap<String, Vec<String>>,
}

impl CspPolicy {
    /// The strict default: `default-src 'self'` — everything must come from the
    /// application's own origin.
    pub fn strict() -> CspPolicy {
        let mut directives = BTreeMap::new();
        directives.insert("default-src".to_owned(), vec!["'self'".to_owned()]);
        CspPolicy { directives }
    }

    /// Set (replacing) a directive's source list, returning `self` for chaining.
    pub fn directive(
        mut self,
        name: impl Into<String>,
        sources: impl IntoIterator<Item = impl Into<String>>,
    ) -> CspPolicy {
        self.directives
            .insert(name.into(), sources.into_iter().map(Into::into).collect());
        self
    }

    /// Render the `Content-Security-Policy` header value, e.g.
    /// `default-src 'self'; script-src 'self'`.
    pub fn header_value(&self) -> String {
        self.directives
            .iter()
            .map(|(name, sources)| {
                if sources.is_empty() {
                    name.clone()
                } else {
                    format!("{name} {}", sources.join(" "))
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

impl CspPolicy {
    /// The policy with `additions` — directive → sources — added (TODO-payments
    /// P1.4): what an application serves once its admin has switched on a
    /// module's suggestion.
    ///
    /// **Added to what the directive allows now**, which for a directive the
    /// policy does not state is what `default-src` allows: a policy of
    /// `default-src 'self'` given `script-src https://js.stripe.com` becomes
    /// `script-src 'self' https://js.stripe.com`, not a `script-src` that
    /// refuses the application's own scripts. `form-action` does not fall back
    /// to `default-src`, so it starts from `'self'`. A `'none'` is dropped once
    /// there is something to allow.
    pub fn with_sources(&self, additions: &BTreeMap<String, Vec<String>>) -> CspPolicy {
        let mut out = self.clone();
        for (directive, sources) in additions {
            if sources.is_empty() {
                continue;
            }
            let mut list = match out.directives.get(directive) {
                Some(existing) => existing.clone(),
                None if directive == "form-action" => vec!["'self'".to_owned()],
                None => out
                    .directives
                    .get("default-src")
                    .cloned()
                    .unwrap_or_else(|| vec!["'self'".to_owned()]),
            };
            list.retain(|s| s != "'none'");
            for source in sources {
                if !list.contains(source) {
                    list.push(source.clone());
                }
            }
            out.directives.insert(directive.clone(), list);
        }
        out
    }
}

impl Default for CspPolicy {
    fn default() -> Self {
        CspPolicy::strict()
    }
}

/// The attribute that switches **guest sessions** on for an application
/// (TODO-payments P1.5, design C9): `true` lets a visitor who is not signed in
/// start one, and own rows by it as a signed-in user owns them by `user`. Off
/// unless an admin turns it on.
pub const GUEST_SESSIONS_ATTRIBUTE: &str = "guest_sessions";

/// The attribute saying how many days a guest session lasts — its cookie's
/// `Max-Age` and its row's expiry. [`sc_auth::DEFAULT_GUEST_SESSION_DAYS`] when
/// absent.
pub const GUEST_SESSION_DAYS_ATTRIBUTE: &str = "guest_session_days";

/// The attribute that lets an application's users mint **API tokens** for
/// themselves (TODO AT1): `true` and a script may call the application's API as
/// the user who minted the token, with `Authorization: Bearer`. Off unless an
/// admin turns it on.
pub const API_TOKENS_ATTRIBUTE: &str = "api_tokens";

/// The attribute naming the least privileged role that may mint an API token
/// (its number); absent, any signed-in user may. Using a token is not held to
/// it: a token works while its user may use the application.
pub const API_TOKEN_MIN_ROLE_ATTRIBUTE: &str = "api_token_min_role";

/// The attribute listing the content-security suggestions an application's
/// admin has switched on, each `<module>:<name>` (TODO-payments P1.4).
pub const CSP_SOURCES_ATTRIBUTE: &str = "csp_sources";

/// The attribute listing the page scripts an application's admin has switched
/// on, each `<module>:<name>` (TODO-web-analytics WA1.3): the server adds a
/// `<script defer>` for each to every HTML page the application serves. A key
/// whose module is not installed adds nothing.
pub const PAGE_SCRIPTS_ATTRIBUTE: &str = "page_scripts";

/// The name of the directive that says who may frame an application.
pub const FRAME_ANCESTORS: &str = "frame-ancestors";

/// `csp`, widened so the admin served on `base_domain` may frame the application
/// (TODO "The preview pane" §2).
///
/// The admin frames an application in one place and for one reason: the preview
/// pane beside a builder agent's chat, where the person watches the thing the
/// agent is changing. That pane is an `<iframe>` on the admin's own origin — the
/// **base domain** — and an application's default policy refuses to be framed at
/// all, so without this the pane is a browser error message and nothing the
/// admin can see explains it.
///
/// What is widened is exactly one directive and exactly one origin: the base
/// domain, at its default port and at any port (`example.com example.com:*`),
/// which is the deployment's own admin and, in development, the same host on
/// `:3000`. Every other framer is still refused, and `'self'` is kept so a page
/// of the application may frame its own. A deployment with no base domain serves
/// no applications on subdomains at all, so there is nothing to widen and the
/// policy is returned untouched.
///
/// This is applied where the framework's **default** policy is (on create and
/// update, when the caller states no `csp` of its own): a policy the admin wrote
/// out is theirs, and an admin who writes `frame-ancestors 'none'` has said what
/// they mean.
pub fn allow_admin_framing(csp: CspPolicy, base_domain: Option<&str>) -> CspPolicy {
    let Some(base) = base_domain.map(str::trim).filter(|b| !b.is_empty()) else {
        return csp;
    };
    csp.directive(
        FRAME_ANCESTORS,
        ["'self'".to_owned(), base.to_owned(), format!("{base}:*")],
    )
}

/// Let the admin UI frame an application from wherever it is **now**, when the
/// application's policy was widened for the base domain by
/// [`allow_admin_framing`].
///
/// That widening is stored with the application, on create and update, and it
/// names the base domain because that is where the admin UI was. An admin UI
/// moved to `admin_host` (Settings → Development) would otherwise find every
/// existing application's preview pane refusing it. So this is applied as the
/// policy is served: where `frame-ancestors` lists the base domain, the admin
/// host is listed beside it. A policy the admin wrote without the base domain
/// in it is theirs and is returned untouched.
pub fn follow_admin_host(csp: &CspPolicy, base_domain: &str, admin_host: &str) -> CspPolicy {
    let Some(sources) = csp.directives.get(FRAME_ANCESTORS) else {
        return csp.clone();
    };
    if !sources.iter().any(|s| s == base_domain) || sources.iter().any(|s| s == admin_host) {
        return csp.clone();
    }
    let mut widened = sources.clone();
    widened.push(admin_host.to_owned());
    widened.push(format!("{admin_host}:*"));
    csp.clone().directive(FRAME_ANCESTORS, widened)
}

/// An application: a UI framework plus an access subset of the shared data layer,
/// served on its own subdomain (design §13.2).
#[derive(Debug, Clone, PartialEq)]
pub struct Application {
    /// Stable identity: the UUID of its `_fd_applications` row (§9).
    pub id: AppId,
    /// Human-readable name.
    pub name: String,
    /// Human-readable description (§9 requires one on every metadata row; the
    /// empty string means "none given").
    pub description: String,
    /// The subdomain the app is served on — the unique routing key.
    pub subdomain: String,
    /// The one primary UI framework.
    pub framework: FrameworkRef,
    /// Additional frameworks the app may bring in (default stance: one primary
    /// framework per app; design Open Questions §18).
    pub extra_frameworks: Vec<FrameworkRef>,
    /// The subset of tables the app is **connected** to: what its custom
    /// queries, views, streams and generated schema (`schema.sql`) may name.
    ///
    /// Connecting a table does *not* publish it. Its generic row API — list,
    /// read, create, update, delete over REST, and its GraphQL type — exists
    /// only for the tables in [`api_tables`](Application::api_tables).
    pub tables: Vec<String>,
    /// The connected tables whose **generic row API** the app serves: an
    /// opt-in subset of [`tables`](Application::tables), empty for a new app.
    ///
    /// Off by default because a generic row API is the widest door an app can
    /// open onto a table, and most apps need only the handful of reads and
    /// writes their pages make — which a custom query states one endpoint at a
    /// time, running as its caller (§13.4). A table named here that is not
    /// connected is refused on save.
    pub api_tables: Vec<String>,
    /// The subset of file stores the app can access.
    pub file_stores: Vec<FileStoreId>,
    /// The triggers the app exposes as API endpoints (§10.2).
    ///
    /// An **opt-in subset**, exactly like [`tables`](Application::tables): a
    /// trigger is server-side configuration, and a server-side action becomes
    /// callable from outside only because an app said so. A trigger the app does
    /// not name has no endpoint, and a request for it is a 404 rather than a
    /// 403 — there is nothing there.
    pub triggers: Vec<TriggerRef>,
    /// The streams the app exposes for observation over a WebSocket (TODO
    /// "Streams" §10).
    ///
    /// The same **opt-in subset** the triggers above are, on the same
    /// principle: a stream is server-side configuration, and it becomes
    /// reachable from outside only because an app said so. A stream the app does
    /// not name has no socket, and a request for it is a 404 rather than a 403 —
    /// there is nothing there. What a named one *is* reachable by is still the
    /// stream's own `min_role`, which the socket enforces.
    pub streams: Vec<StreamRef>,
    /// Enabled API providers, each on a sub-path.
    pub apis: Vec<ApiConfig>,
    /// Statically-served store subdirectories, each on a sub-path.
    pub static_dirs: Vec<StaticDir>,
    /// Named places a client may upload a large file to, resumably, at
    /// `{mount}/_upload/{name}` (TODO F2, §2.3).
    pub uploads: Vec<UploadSlot>,
    /// The agents the app exposes to its client, for chat and single prompts,
    /// at `{mount}/_agents/{name}` (§11.7).
    ///
    /// The same **opt-in subset** the triggers and streams are: an agent the
    /// app does not name has no route. Who may use a named one is the agent's
    /// own `min_role`, plus the exposure's `anonymous` switch for people who are
    /// not signed in.
    pub agents: Vec<AgentExposure>,
    /// The content-security policy (strict by default).
    pub csp: CspPolicy,
    /// The least privileged role that may use the application at all
    /// ([`crate::admit`]): a caller whose role number is higher is refused
    /// everything — sign-in included. `100` (public) lets everybody in.
    pub min_role: Role,
    /// The most privileged role a caller holds **while using this
    /// application**: an admin (role 1) on an application with `max_role` 20
    /// is served as role 20 — by its endpoints, its ownership formulas, RLS and
    /// its code queries alike. `1` caps nobody.
    pub max_role: Role,
    /// A formula over `user` (and anything else a formula may read, such as
    /// the time) that must hold for a caller to use the application at all —
    /// `user.department === "Finance"`. Empty means no condition. Evaluated
    /// against the caller's real role, before [`max_role`](Self::max_role)
    /// caps it, and failing closed.
    pub access_if: String,
    /// Whether the application is an OAuth 2.0 / OpenID Connect **identity
    /// provider** for other services (TODO IP1): off unless an admin turns it
    /// on. Its issuer is the application's own host, and its clients are
    /// registered on it (`sc_auth::register_oauth_client`).
    pub identity_provider: bool,
    /// Sparse per-app values that do not warrant a column of their own (the §9
    /// column-vs-attributes rule). A framework's settings do **not** live here —
    /// they belong to the framework, in [`FrameworkRef::config`].
    pub attributes: Attrs,
}

/// The framework name of a Saltcorn UI application, whose `/files/serve/*`
/// serves any store file the caller may read (kept in step with
/// `sc_viewpattern::SALTCORN_UI_FRAMEWORK`, which this crate does not depend on).
pub(crate) const SALTCORN_UI: &str = "saltcorn-ui";

/// Where an application serves its store files, for a code body's
/// `file.url()` (TODO F2.8) — the same answer the upload route's
/// `Feldspar-File-Url` gives.
#[derive(Debug, Clone)]
pub struct AppFileUrls {
    static_dirs: Vec<StaticDir>,
    saltcorn_ui: bool,
}

impl AppFileUrls {
    /// The routes `app` serves files on.
    pub fn of(app: &Application) -> AppFileUrls {
        AppFileUrls {
            static_dirs: app.static_dirs.clone(),
            saltcorn_ui: app.framework.name == SALTCORN_UI,
        }
    }
}

impl sc_action::FileUrls for AppFileUrls {
    fn file_url(&self, store: &str, path: &str) -> Option<String> {
        let covered = self
            .static_dirs
            .iter()
            .filter(|d| d.store.0 == store)
            .filter_map(|d| d.url_for(path))
            .min_by_key(String::len);
        covered.or_else(|| {
            self.saltcorn_ui
                .then(|| format!("/files/serve/{store}/{}", path.trim_matches('/')))
        })
    }
}

/// [`sc_action::AppFiles`] over the stored applications: what a trigger's
/// action asks for the file routes of the application its event came through
/// (`make_pdf`'s `then`, TODO-pdf PD5.2). Reads the application each time, so
/// it holds no catalog and an edit to its static directories is seen at once.
pub struct StoredAppFiles;

#[async_trait::async_trait]
impl sc_action::AppFiles for StoredAppFiles {
    async fn file_urls(
        &self,
        catalog: &sc_catalog::Catalog,
        app: Uuid,
    ) -> sc_error::Result<Option<std::sync::Arc<dyn sc_action::FileUrls>>> {
        Ok(crate::store::load_application(catalog, AppId(app))
            .await?
            .map(|app| std::sync::Arc::new(AppFileUrls::of(&app)) as _))
    }
}

impl Application {
    /// The URL a store file is served at on this application: through a static
    /// directory that covers it, or a Saltcorn UI application's `/files/serve`.
    /// `None` when no route serves it.
    pub fn file_url(&self, store: &str, path: &str) -> Option<String> {
        sc_action::FileUrls::file_url(&AppFileUrls::of(self), store, path)
    }

    /// Start a **new** application with the given name, subdomain and primary
    /// framework, minting a fresh [`AppId`].
    ///
    /// Everything else defaults to empty; the CSP defaults to
    /// [`CspPolicy::strict`]. Use the builder setters to fill in the rest. To
    /// reconstruct an *existing* application (which already has an id), use
    /// [`with_id`](Application::with_id).
    pub fn new(
        name: impl Into<String>,
        subdomain: impl Into<String>,
        framework: FrameworkRef,
    ) -> Application {
        Application {
            id: AppId::new(),
            name: name.into(),
            description: String::new(),
            subdomain: subdomain.into(),
            framework,
            extra_frameworks: Vec::new(),
            tables: Vec::new(),
            api_tables: Vec::new(),
            file_stores: Vec::new(),
            triggers: Vec::new(),
            streams: Vec::new(),
            apis: Vec::new(),
            static_dirs: Vec::new(),
            uploads: Vec::new(),
            agents: Vec::new(),
            csp: CspPolicy::strict(),
            min_role: Role::PUBLIC,
            max_role: Role::ADMIN,
            access_if: String::new(),
            identity_provider: false,
            attributes: Attrs::new(),
        }
    }

    /// Set the id — for an application being reconstructed from its stored row
    /// rather than created.
    pub fn with_id(mut self, id: AppId) -> Application {
        self.id = id;
        self
    }

    /// Set the description.
    pub fn description(mut self, description: impl Into<String>) -> Application {
        self.description = description.into();
        self
    }

    /// Connect a table **and serve its generic row API** — the REST routes and
    /// GraphQL type over it ([`api_tables`](Application::api_tables)).
    pub fn with_table(mut self, table: String) -> Application {
        self.api_tables.push(table.clone());
        self.tables.push(table);
        self
    }

    /// Connect a table without serving its row API: custom queries, views and
    /// streams may name it, and nothing else reaches it.
    pub fn with_connected_table(mut self, table: String) -> Application {
        self.tables.push(table);
        self
    }

    /// Grant the app access to a file store.
    pub fn with_file_store(mut self, store: FileStoreId) -> Application {
        self.file_stores.push(store);
        self
    }

    /// Expose a trigger through the app's API.
    pub fn with_trigger(mut self, trigger: TriggerRef) -> Application {
        self.triggers.push(trigger);
        self
    }

    /// Expose a stream for observation through the app.
    pub fn with_stream(mut self, stream: StreamRef) -> Application {
        self.streams.push(stream);
        self
    }

    /// Enable an API provider on a sub-path.
    pub fn with_api(mut self, api: ApiConfig) -> Application {
        self.apis.push(api);
        self
    }

    /// Serve a store subdirectory on a sub-path.
    pub fn with_static_dir(mut self, dir: StaticDir) -> Application {
        self.static_dirs.push(dir);
        self
    }

    /// Declare an upload slot.
    pub fn with_upload(mut self, slot: UploadSlot) -> Application {
        self.uploads.push(slot);
        self
    }

    /// Expose an agent to the app's client (§11.7).
    pub fn with_agent(mut self, exposure: AgentExposure) -> Application {
        self.agents.push(exposure);
        self
    }

    /// Set a sparse per-app attribute, returning `self` for chaining.
    pub fn attribute(mut self, key: impl Into<String>, value: impl Into<Json>) -> Application {
        self.attributes.insert(key.into(), value.into());
        self
    }

    /// Replace the CSP policy.
    pub fn csp(mut self, csp: CspPolicy) -> Application {
        self.csp = csp;
        self
    }

    /// Set the least privileged role that may use the application.
    pub fn min_role(mut self, role: Role) -> Application {
        self.min_role = role;
        self
    }

    /// Set the most privileged role a caller holds while using the application.
    pub fn max_role(mut self, role: Role) -> Application {
        self.max_role = role;
        self
    }

    /// Turn the identity provider on or off (TODO IP1).
    pub fn identity_provider(mut self, on: bool) -> Application {
        self.identity_provider = on;
        self
    }

    /// Set the formula a caller must satisfy to use the application.
    pub fn access_if(mut self, formula: impl Into<String>) -> Application {
        self.access_if = formula.into();
        self
    }

    /// The content-security suggestions switched on for this application, by
    /// key ([`CSP_SOURCES_ATTRIBUTE`]).
    pub fn csp_sources(&self) -> Vec<String> {
        self.attributes
            .get(CSP_SOURCES_ATTRIBUTE)
            .and_then(Json::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The page scripts switched on for this application, by key
    /// ([`PAGE_SCRIPTS_ATTRIBUTE`]), in the order the admin listed them.
    pub fn page_scripts(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for key in self
            .attributes
            .get(PAGE_SCRIPTS_ATTRIBUTE)
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            if !keys.iter().any(|k| k == key) {
                keys.push(key.to_owned());
            }
        }
        keys
    }

    /// Whether the application accepts API tokens ([`API_TOKENS_ATTRIBUTE`]).
    pub fn api_tokens_enabled(&self) -> bool {
        self.attributes
            .get(API_TOKENS_ATTRIBUTE)
            .and_then(Json::as_bool)
            .unwrap_or(false)
    }

    /// The least privileged role that may mint an API token
    /// ([`API_TOKEN_MIN_ROLE_ATTRIBUTE`]), or `None` when any signed-in user
    /// may. A value that is not a role reads as admins only: a malformed
    /// setting must not hand out credentials.
    pub fn api_token_min_role(&self) -> Option<Role> {
        match self.attributes.get(API_TOKEN_MIN_ROLE_ATTRIBUTE)? {
            Json::Null => None,
            value => Some(
                value
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .and_then(Role::new)
                    .unwrap_or(Role::ADMIN),
            ),
        }
    }

    /// How many days a guest session of this application lasts, or `None` when
    /// it keeps none ([`GUEST_SESSIONS_ATTRIBUTE`]).
    pub fn guest_session_days(&self) -> Option<i64> {
        if !self
            .attributes
            .get(GUEST_SESSIONS_ATTRIBUTE)
            .and_then(Json::as_bool)
            .unwrap_or(false)
        {
            return None;
        }
        Some(
            self.attributes
                .get(GUEST_SESSION_DAYS_ATTRIBUTE)
                .and_then(Json::as_i64)
                .filter(|d| (1..=3650).contains(d))
                .unwrap_or(sc_auth::DEFAULT_GUEST_SESSION_DAYS),
        )
    }

    /// Whether the app is permitted to access `table`.
    pub fn can_access_table(&self, table: &str) -> bool {
        self.tables.iter().any(|t| t == table)
    }

    /// Whether the app serves `table`'s generic row API.
    pub fn serves_table_api(&self, table: &str) -> bool {
        self.api_tables.iter().any(|t| t == table) && self.can_access_table(table)
    }

    /// Whether the app is permitted to access `store`.
    pub fn can_access_file_store(&self, store: &FileStoreId) -> bool {
        self.file_stores.contains(store)
    }

    /// Whether the app exposes the trigger named `name`.
    pub fn exposes_trigger(&self, name: &str) -> bool {
        self.triggers.iter().any(|t| t.0 == name)
    }

    /// Whether the app exposes the stream named `name` for observation.
    pub fn exposes_stream(&self, name: &str) -> bool {
        self.streams.iter().any(|s| s.0 == name)
    }

    /// The static directory whose mount claims `path`, with the remainder of
    /// the path after that mount (design §13.2).
    ///
    /// The longest mount wins — the rule `MountedApp::provider_for` applies to
    /// API providers, for the same reason: a directory at `/img/icons` must
    /// take precedence over one at `/img` whatever order they were saved in.
    /// The remainder still has to be [`StaticDir::resolve`]d before it names a
    /// file, and a remainder that escapes is this directory's 404 rather than
    /// somebody else's hit, which is why the two are separate steps.
    pub fn static_dir_for<'a>(&'a self, path: &'a str) -> Option<(&'a StaticDir, &'a str)> {
        let dir = self
            .static_dirs
            .iter()
            .filter(|d| path_under_mount(&d.mount, path))
            .max_by_key(|d| d.mount.len())?;
        let rest = if dir.mount == "/" {
            path
        } else {
            &path[dir.mount.len()..]
        };
        Some((dir, rest.trim_start_matches('/')))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TODO-payments P1.4: a suggestion is added to what the directive allows
    /// now — `default-src` for one the policy does not state — so switching on
    /// a provider's script does not switch off the application's own.
    #[test]
    fn suggested_sources_widen_a_directive_rather_than_replace_it() {
        let additions: BTreeMap<String, Vec<String>> = [
            (
                "script-src".to_owned(),
                vec!["https://js.stripe.com".to_owned()],
            ),
            (
                "connect-src".to_owned(),
                vec!["https://api.stripe.com".to_owned()],
            ),
            (
                "form-action".to_owned(),
                vec!["https://checkout.stripe.com".to_owned()],
            ),
            (
                "img-src".to_owned(),
                vec!["https://q.stripe.com".to_owned()],
            ),
        ]
        .into_iter()
        .collect();
        let policy = CspPolicy::strict()
            .directive("connect-src", ["'self'", "wss:"])
            .directive("img-src", ["'none'"])
            .with_sources(&additions);
        assert_eq!(
            policy.directives["script-src"],
            ["'self'", "https://js.stripe.com"]
        );
        assert_eq!(
            policy.directives["connect-src"],
            ["'self'", "wss:", "https://api.stripe.com"]
        );
        assert_eq!(
            policy.directives["form-action"],
            ["'self'", "https://checkout.stripe.com"]
        );
        assert_eq!(policy.directives["img-src"], ["https://q.stripe.com"]);
        assert_eq!(policy.directives["default-src"], ["'self'"]);
        // Twice is once.
        assert_eq!(policy.with_sources(&additions), policy);
    }

    #[test]
    fn an_application_lists_the_suggestions_switched_on_for_it() {
        let app = Application::new("Shop", "shop", FrameworkRef::new("none")).attribute(
            CSP_SOURCES_ATTRIBUTE,
            serde_json::json!(["@feldspar/payments:stripe"]),
        );
        assert_eq!(app.csp_sources(), ["@feldspar/payments:stripe"]);
        let none = Application::new("Shop", "shop", FrameworkRef::new("none"));
        assert!(none.csp_sources().is_empty());
    }

    #[test]
    fn an_application_lists_the_page_scripts_switched_on_for_it_once_each() {
        let app = Application::new("Shop", "shop", FrameworkRef::new("none")).attribute(
            PAGE_SCRIPTS_ATTRIBUTE,
            serde_json::json!([
                "@feldspar/visits:collect",
                7,
                "@feldspar/visits:collect",
                "a:b"
            ]),
        );
        assert_eq!(app.page_scripts(), ["@feldspar/visits:collect", "a:b"]);
        let none = Application::new("Shop", "shop", FrameworkRef::new("none"));
        assert!(none.page_scripts().is_empty());
    }

    /// An application created while the admin UI was on the base domain keeps
    /// letting it frame the preview pane after it moves to `admin.example.com`;
    /// a policy that never named the base domain is left as the admin wrote it.
    #[test]
    fn the_admin_framing_follows_the_admin_host() {
        let widened = allow_admin_framing(CspPolicy::strict(), Some("example.com"));
        let moved = follow_admin_host(&widened, "example.com", "admin.example.com");
        assert_eq!(
            moved.directives[FRAME_ANCESTORS],
            [
                "'self'",
                "example.com",
                "example.com:*",
                "admin.example.com",
                "admin.example.com:*"
            ]
        );
        // Idempotent: following twice lists the host once.
        assert_eq!(
            follow_admin_host(&moved, "example.com", "admin.example.com"),
            moved
        );
        let own = CspPolicy::strict().directive(FRAME_ANCESTORS, ["'none'"]);
        assert_eq!(
            follow_admin_host(&own, "example.com", "admin.example.com"),
            own
        );
    }

    #[test]
    fn builds_an_application_with_access_subset() {
        let app = Application::new(
            "My Blog",
            "blog",
            FrameworkRef::new("code")
                .with("source", "web")
                .with("output", "web/dist"),
        )
        .description("The company blog")
        .with_table("posts".to_owned())
        .with_file_store(FileStoreId("uploads".to_owned()))
        .with_trigger(TriggerRef::new("send_digest"))
        .with_stream(StreamRef::new("boiler"))
        .with_api(ApiConfig::new("rest", "api"))
        .with_static_dir(StaticDir::new(
            "docs",
            FileStoreId("uploads".to_owned()),
            "handbook",
        ));

        assert_eq!(app.subdomain, "blog");
        assert_eq!(app.description, "The company blog");
        assert_eq!(app.framework.name, "code");
        assert_eq!(app.framework.config_str("output"), Some("web/dist"));

        // Access is limited to the declared subset.
        assert!(app.can_access_table("posts"));
        assert!(!app.can_access_table("users"));
        assert!(app.can_access_file_store(&FileStoreId("uploads".to_owned())));
        assert!(!app.can_access_file_store(&FileStoreId("secrets".to_owned())));
        // Triggers are the same opt-in subset: one is exposed, everything else
        // the server has configured is not.
        assert!(app.exposes_trigger("send_digest"));
        assert!(!app.exposes_trigger("purge_users"));
        // …and so are streams: one flow is observable from outside, and the
        // others this server runs are not.
        assert!(app.exposes_stream("boiler"));
        assert!(!app.exposes_stream("meter"));

        // One REST provider, mount normalised with a leading slash.
        assert_eq!(app.apis.len(), 1);
        assert_eq!(app.apis[0].provider, "rest");
        assert_eq!(app.apis[0].mount, "/api");

        // One static dir, mount normalised the same way.
        assert_eq!(app.static_dirs.len(), 1);
        assert_eq!(app.static_dirs[0].mount, "/docs");
        assert_eq!(app.static_dirs[0].path, "handbook");
    }

    #[test]
    fn each_new_application_gets_its_own_id() {
        let a = Application::new("A", "a", FrameworkRef::new("code"));
        let b = Application::new("B", "b", FrameworkRef::new("code"));
        assert_ne!(a.id, b.id);

        // An app reconstructed from a row keeps the stored id.
        let restored = Application::new("A", "a", FrameworkRef::new("code")).with_id(a.id);
        assert_eq!(restored.id, a.id);
    }

    #[test]
    fn framework_config_holds_json_not_just_strings() {
        // The point of `Attrs` over a string map: a `config_spec` may describe a
        // bool or a number, and the admin UI posts it back as one (§13.3).
        let fw = FrameworkRef::new("code")
            .with("source", "web")
            .with("minify", true)
            .with("workers", 4);
        assert_eq!(fw.config_str("source"), Some("web"));
        assert_eq!(fw.config["minify"], Json::Bool(true));
        assert_eq!(fw.config["workers"], Json::from(4));
        // A non-string setting is not silently stringified.
        assert_eq!(fw.config_str("minify"), None);
    }

    #[test]
    fn mount_normalisation() {
        assert_eq!(ApiConfig::new("rest", "").mount, "/");
        assert_eq!(ApiConfig::new("rest", "/").mount, "/");
        assert_eq!(ApiConfig::new("rest", "api/").mount, "/api");
        assert_eq!(ApiConfig::new("rest", "/api/v1/").mount, "/api/v1");
        assert_eq!(
            StaticDir::new("docs/", FileStoreId("s".to_owned()), "d").mount,
            "/docs"
        );
    }

    #[test]
    fn the_longest_mount_claims_a_static_path() {
        let app = Application::new("A", "a", FrameworkRef::new("code"))
            .with_static_dir(StaticDir::new(
                "/img",
                FileStoreId("Assets".to_owned()),
                "media",
            ))
            .with_static_dir(StaticDir::new(
                "/img/icons",
                FileStoreId("Assets".to_owned()),
                "media/icons",
            ));

        // Registration order does not decide it: the longer mount wins.
        let (dir, rest) = app.static_dir_for("/img/icons/save.png").unwrap();
        assert_eq!(dir.mount, "/img/icons");
        assert_eq!(rest, "save.png");
        assert_eq!(dir.resolve(rest).as_deref(), Some("media/icons/save.png"));

        let (dir, rest) = app.static_dir_for("/img/hero.png").unwrap();
        assert_eq!(dir.mount, "/img");
        assert_eq!(dir.resolve(rest).as_deref(), Some("media/hero.png"));

        // A path no mount claims belongs to the framework.
        assert!(app.static_dir_for("/about").is_none());
        // A mount is not a prefix match on text: `/imgur` is not under `/img`.
        assert!(app.static_dir_for("/imgur/x.png").is_none());
    }

    /// The URL a tool tells an agent about is the URL the router answers: what
    /// `url_for` builds, `static_dir_for` and `resolve` take back to the same
    /// store path.
    #[test]
    fn a_static_dirs_url_is_the_inverse_of_resolving_one() {
        let app = Application::new("A", "a", FrameworkRef::new("code"))
            .with_static_dir(StaticDir::new(
                "/img",
                FileStoreId("Assets".to_owned()),
                "media",
            ))
            .with_static_dir(StaticDir::new("/", FileStoreId("Assets".to_owned()), ""));

        let dir = &app.static_dirs[0];
        for store_path in ["media/hero.png", "media/icons/save.png", "media/a b/#1.png"] {
            let url = dir.url_for(store_path).expect("inside the directory");
            let (found, rest) = app.static_dir_for(&url).expect("a mount claims it");
            assert_eq!(found.mount, "/img", "{url}");
            assert_eq!(found.resolve(rest).as_deref(), Some(store_path), "{url}");
        }
        assert_eq!(
            dir.url_for("media/hero.png").as_deref(),
            Some("/img/hero.png")
        );
        // A name a URL cannot carry as it stands is encoded, because `resolve`
        // decodes.
        assert_eq!(
            dir.url_for("media/a b/#1.png").as_deref(),
            Some("/img/a%20b/%231.png")
        );
        // The directory itself, and a path outside it.
        assert_eq!(dir.url_for("media").as_deref(), Some("/img"));
        assert_eq!(dir.url_for("elsewhere/hero.png"), None);
        // A store-root directory at the app root.
        assert_eq!(
            app.static_dirs[1].url_for("hero.png").as_deref(),
            Some("/hero.png")
        );
    }

    #[test]
    fn a_static_path_cannot_escape_its_directory() {
        let dir = StaticDir::new("/img", FileStoreId("Assets".to_owned()), "media");

        assert_eq!(dir.resolve("a/b.png").as_deref(), Some("media/a/b.png"));
        // `.` and empty segments are noise, and `..` pops what it can.
        assert_eq!(dir.resolve("a/./../b.png").as_deref(), Some("media/b.png"));
        // Out of the directory is `None` — decoded first, so an encoded escape
        // is the same escape.
        assert!(dir.resolve("../secrets.txt").is_none());
        assert!(dir.resolve("a/../../secrets.txt").is_none());
        assert!(dir.resolve("%2e%2e/secrets.txt").is_none());
        // A decoded separator would turn one segment into two.
        assert!(dir.resolve("a%2f..%2f..%2fsecrets.txt").is_none());
        // The mount itself resolves to the directory, which is not a file.
        assert_eq!(dir.resolve("").as_deref(), Some("media"));

        // A directory at the store's root has no prefix to add, and still
        // cannot be escaped.
        let root = StaticDir::new("/img", FileStoreId("Assets".to_owned()), "");
        assert_eq!(root.resolve("hero.png").as_deref(), Some("hero.png"));
        assert!(root.resolve("../hero.png").is_none());
    }

    #[test]
    fn csp_defaults_to_strict_and_renders() {
        let app = Application::new("A", "a", FrameworkRef::new("code"));
        assert_eq!(app.csp, CspPolicy::strict());
        assert_eq!(app.csp.header_value(), "default-src 'self'");

        let policy = CspPolicy::strict()
            .directive("script-src", ["'self'"])
            .directive("img-src", ["'self'", "data:"]);
        // Rendered deterministically in directive-name order.
        assert_eq!(
            policy.header_value(),
            "default-src 'self'; img-src 'self' data:; script-src 'self'"
        );
    }
}
