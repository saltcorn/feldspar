//! Primary-database connection configuration for the `feldspar` binary.
//!
//! [`DbConfig`] gathers where the primary database lives from three places, in
//! this order of authority:
//!
//! 1. **CLI flags** — either a single connection URL (`--database-url`) or the
//!    individual `host`/`port`/`user`/`password`/`db` parts (`--db-host` etc.).
//! 2. **The environment** — `DATABASE_URL`, or the conventional `PG*` variables.
//! 3. **The configuration file** — the environment selected out of
//!    `feldspar.toml` ([`sc_config_file`]), which is where a deployment keeps
//!    production's, staging's and test's parameters side by side.
//!
//! A URL, wherever it comes from, wins wholesale over the parts; otherwise the
//! parts build a [`tokio_postgres::Config`]. Either way [`DbConfig::connect`]
//! yields the pooled driver the CLI hands to the catalog.
//!
//! **Or a file.** `--sqlite PATH` (or a `sqlite = "…"` in the selected
//! environment) says the primary database is a SQLite file rather than a
//! Postgres server — no host, no role, nothing to start, and the file is created
//! if it is not there. It is checked first and it is exclusive: an environment
//! that names both is refused by the configuration reader, and a `--database-url`
//! typed on the command line beside a `sqlite` in the file wins, because a flag
//! always outranks the file.
//!
//! **Naming an environment inverts 2 and 3.** With no `--environment`, the
//! ambient variables outrank the file, which is the stated rule: the file
//! supplies what the environment does not. But `--environment staging` is an
//! instruction, and an operator who gives it on a box where `DATABASE_URL`
//! happens to point at production must not be quietly connected to production.
//! So a *named* environment whose section says anything is authoritative: the
//! `PG*`/`DATABASE_URL` variables are ignored entirely for that run, and only
//! explicit flags still override it. (Ignored *entirely*, not per field — a
//! section giving host and database, with `DATABASE_URL` still filling in the
//! URL, would be the same accident wearing a smaller hat.)
//!
//! Parsing is separated from resolution on purpose: [`DbConfig::extract`] records
//! what was passed on the command line and loads the selected environment (and
//! returns the arguments it did not consume, so the server flags parse cleanly
//! afterwards), while the environment fallbacks and defaults are applied later in
//! [`connect`](DbConfig::connect) / [`target`](DbConfig::target). No silent
//! failures: an unreadable value (e.g. a non-numeric port) is an error, and
//! connection failures are surfaced by the caller with the redacted
//! [`target`](DbConfig::target) for context.

use std::sync::Arc;

use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::{Error, Result};

use sc_config_file::{Environment, SelectedEnvironment};

/// The serving settings of a selected environment: where this deployment's
/// applications are reachable in a browser.
///
/// A **view** over the configuration file's section rather than a resolved
/// value, because who resolves it differs: `serve` merges it with its own flags
/// and its own defaults (it has a bind address whether or not anyone configured
/// one), while a command-line build has only this and gives up gracefully when
/// it says nothing.
#[derive(Debug, Clone, Copy)]
pub struct Serving<'a> {
    section: Option<&'a Environment>,
}

impl Serving<'_> {
    /// The configured base domain, if the file gave one.
    pub fn base_domain(&self) -> Option<&str> {
        self.section.and_then(|s| s.base_domain.as_deref())
    }

    /// The configured bind address, if the file gave one.
    pub fn bind(&self) -> Option<&str> {
        self.section.and_then(|s| s.bind.as_deref())
    }

    /// Whether the file says the deployment is behind TLS.
    pub fn secure_cookies(&self) -> Option<bool> {
        self.section.and_then(|s| s.secure_cookies)
    }

    /// The configured HTTPS port, if the file gave one.
    pub fn https_port(&self) -> Option<u16> {
        self.section.and_then(|s| s.https_port)
    }

    /// The hosts outbound HTTPS reaches without verifying their certificate.
    pub fn insecure_tls_hosts(&self) -> &[String] {
        self.section
            .map(|s| s.insecure_tls_hosts.as_slice())
            .unwrap_or_default()
    }

    /// The port browsers reach HTTPS on, if the file gave one apart from the
    /// port it is served on.
    pub fn public_https_port(&self) -> Option<u16> {
        self.section.and_then(|s| s.public_https_port)
    }

    /// The TLS settings the file pins over `_fd_config`, keyed and typed as the
    /// settings they override — what [`sc_config::set_host_config`] takes.
    /// `ssl_extra_domains` is a list in the file and one name per line in the
    /// setting.
    pub fn host_config(&self) -> sc_types::Attrs {
        use serde_json::Value as Json;
        let mut out = sc_types::Attrs::new();
        let Some(s) = self.section else {
            return out;
        };
        let texts = [
            (sc_config::SSL_MODE, &s.ssl_mode),
            (sc_config::ACME_CONTACT_EMAIL, &s.acme_contact_email),
            (sc_config::ACME_DIRECTORY_URL, &s.acme_directory_url),
        ];
        for (key, value) in texts {
            if let Some(value) = value {
                out.insert(key.to_owned(), Json::from(value.clone()));
            }
        }
        if let Some(redirect) = s.redirect_http_to_https {
            out.insert(
                sc_config::REDIRECT_HTTP_TO_HTTPS.to_owned(),
                Json::Bool(redirect),
            );
        }
        if let Some(domains) = &s.ssl_extra_domains {
            out.insert(
                sc_config::SSL_EXTRA_DOMAINS.to_owned(),
                Json::from(domains.join("\n")),
            );
        }
        out
    }

    /// The LLM provider the file supplies, checked and ready for
    /// [`sc_llm::set_host_llm_provider`] — `None` where it supplies none.
    ///
    /// An error is a section `sc-llm` does not accept: an unknown backend, a
    /// missing key, a model setting the backend does not declare, no way to tell
    /// the default model. The server refuses to start on it, as on any other
    /// misconfiguration in this file.
    pub fn llm_provider(&self) -> Result<Option<sc_llm::HostLlmProvider>> {
        let Some(section) = self.section.and_then(|s| s.llm_provider.as_ref()) else {
            return Ok(None);
        };
        let mut def = sc_llm::LlmProviderDef::new(&section.name, &section.backend)
            .description(section.description.clone().unwrap_or_default());
        if let Some(key) = &section.api_key {
            def = def.with(sc_llm::CFG_API_KEY, key.expose().clone());
        }
        if let Some(url) = &section.base_url {
            def = def.with(sc_llm::CFG_BASE_URL, url.clone());
        }
        let models = section
            .models
            .iter()
            .map(|model| {
                let mut def = sc_llm::LlmModelDef::new(def.id, &model.name);
                for (key, value) in &model.settings {
                    // `kind` is the row's, not a setting (TODO-agent-skills AS3.1).
                    if key == "kind" {
                        def.kind = sc_llm::ModelKind::parse(value.as_str().unwrap_or("?"))?;
                        continue;
                    }
                    def.config.insert(key.clone(), toml_to_json(value));
                }
                Ok(def)
            })
            .collect::<Result<_>>()?;
        sc_llm::HostLlmProvider::new(def, models, section.default_model_name()?).map(Some)
    }

    /// The configured headless browser, if the file named one.
    pub fn browser(&self) -> Option<&str> {
        self.section.and_then(|s| s.browser.as_deref())
    }

    /// Whether the file asks for the access log (`access_log`).
    pub fn access_log(&self) -> Option<bool> {
        self.section.and_then(|s| s.access_log)
    }

    /// The file's trusted proxies, as `--trusted-proxies`' value.
    pub fn trusted_proxies(&self) -> Option<String> {
        self.section
            .and_then(|s| s.trusted_proxies.as_ref())
            .map(|list| list.join(","))
    }

    /// The file's PROXY protocol mode, as `--proxy-protocol`'s value.
    pub fn proxy_protocol(&self) -> Option<&str> {
        self.section.and_then(|s| s.proxy_protocol.as_deref())
    }

    /// Where the file says administrators' sessions run, as `--runner`'s value.
    pub fn runner(&self) -> Option<&str> {
        self.section.and_then(|s| s.runner.as_deref())
    }

    /// The file's `bus` setting (TODO-bus B0.4); unset is `auto`.
    pub fn bus(&self) -> Result<sc_bus::BusSetting> {
        sc_bus::BusSetting::parse(
            self.section.and_then(|s| s.bus.as_deref()),
            self.section
                .and_then(|s| s.redis_url.as_ref())
                .map(sc_error::Secret::expose_str),
        )
        .map_err(|e| Error::config(format!("reading `bus` in the configuration file: {e}")))
    }

    /// Whether the file says the browser runs with its sandbox.
    pub fn browser_sandbox(&self) -> Option<bool> {
        self.section.and_then(|s| s.browser_sandbox)
    }

    /// How many PDFs the file says may be rendered at once.
    pub fn pdf_renders(&self) -> Option<u32> {
        self.section.and_then(|s| s.pdf_renders)
    }

    /// The file's upload ceiling, as `--max-upload-bytes`' value.
    pub fn max_upload_bytes(&self) -> Option<String> {
        self.section
            .and_then(|s| s.max_upload_bytes.as_ref())
            .map(sc_config_file::ByteSize::as_flag_value)
    }

    /// The file's CmdStan and Stan ceilings, as the `serve` flags they mirror
    /// (Stan TODO §20).
    pub fn stan_flags(&self) -> Vec<(&'static str, String)> {
        self.section
            .map(Environment::stan_flags)
            .unwrap_or_default()
    }

    /// The port applications are reached on: the bind address's, if one was
    /// configured and parses as a socket address.
    ///
    /// A bind address that does not parse is **not** an error here. The one
    /// place that must refuse it is `serve`, which is about to bind it and does
    /// so through the same parser as `--bind`; a build that only wanted to write
    /// a URL into a comment has no business failing over a setting it is merely
    /// quoting.
    pub fn port(&self) -> Option<u16> {
        self.bind()?
            .parse::<std::net::SocketAddr>()
            .ok()
            .map(|addr| addr.port())
    }

    /// Where applications are served, when the file said enough to know: a base
    /// domain, and a port to reach it on.
    ///
    /// `base_domain` overrides the file's, for a command with a flag of its own.
    /// With neither, a server that listens on this machine only serves under
    /// `localhost`, as `serve` does ([`sc_server::implied_base_domain`]), so a
    /// build writes the URL that server answers at.
    pub fn public_origin(&self, base_domain: Option<&str>) -> Option<sc_catalog::PublicOrigin> {
        let domain = base_domain
            .or_else(|| self.base_domain())
            .or_else(|| self.implied_base_domain())?;
        // A public HTTPS port is where browsers reach it, over HTTPS, as
        // `serve` takes it.
        if let Some(port) = self.public_https_port() {
            return Some(sc_catalog::PublicOrigin::new(domain, port).secure(true));
        }
        Some(
            sc_catalog::PublicOrigin::new(domain, self.port().unwrap_or(DEFAULT_HTTP_PORT))
                .secure(self.secure_cookies().unwrap_or(false)),
        )
    }
}

impl Serving<'_> {
    /// The base domain `serve` would use without one configured: `localhost`
    /// for a loopback-only bind (the configured one, else the default) and no
    /// TLS. A bind that does not parse implies nothing.
    fn implied_base_domain(&self) -> Option<&'static str> {
        let addr: std::net::SocketAddr = self
            .bind()
            .unwrap_or(sc_server::DEFAULT_BIND)
            .parse()
            .ok()?;
        sc_server::implied_base_domain(&addr, self.secure_cookies().unwrap_or(false))
    }
}

/// A TOML value as the JSON a model setting is stored as. A date has no JSON
/// form and no model setting is one, so it becomes its text and the setting's
/// type check refuses it.
fn toml_to_json(value: &toml::Value) -> serde_json::Value {
    use serde_json::Value as Json;
    match value {
        toml::Value::String(s) => Json::from(s.clone()),
        toml::Value::Integer(i) => Json::from(*i),
        toml::Value::Float(f) => Json::from(*f),
        toml::Value::Boolean(b) => Json::Bool(*b),
        toml::Value::Datetime(d) => Json::from(d.to_string()),
        toml::Value::Array(items) => Json::Array(items.iter().map(toml_to_json).collect()),
        toml::Value::Table(table) => Json::Object(
            table
                .iter()
                .map(|(k, v)| (k.clone(), toml_to_json(v)))
                .collect(),
        ),
    }
}

/// The port an application's URL carries when nothing said which — the port
/// [`sc_server::DEFAULT_BIND`](sc_server) binds, and the one every local
/// deployment in the documentation uses. Named here rather than borrowed from
/// the server so this crate's *build* commands, which never construct a
/// `ServerConfig`, do not depend on one.
const DEFAULT_HTTP_PORT: u16 = 3032;

/// Default host when neither `--db-host` nor `PGHOST` is set.
const DEFAULT_HOST: &str = "localhost";
/// Default port when neither `--db-port` nor `PGPORT` is set.
const DEFAULT_PORT: u16 = 5432;
/// Environment variable naming a SQLite file to use as the primary database —
/// the counterpart of `DATABASE_URL` for the other kind of database.
const SQLITE_VAR: &str = "FELDSPAR_SQLITE";

/// How to reach the primary database. The flag fields hold only what was passed
/// on the command line; the environment variables and the defaults are applied
/// at [`connect`](Self::connect). `selected` is the configuration file's
/// contribution, resolved at [`extract`](Self::extract) time because reading it
/// is I/O and every later accessor is infallible.
#[derive(Debug, Default, Clone)]
pub struct DbConfig {
    url: Option<String>,
    host: Option<String>,
    port: Option<String>,
    user: Option<String>,
    password: Option<sc_error::Secret<String>>,
    dbname: Option<String>,
    /// A SQLite file to use instead of a Postgres server.
    sqlite: Option<String>,
    /// The environment selected out of `feldspar.toml`, if there is one.
    selected: Option<SelectedEnvironment>,
}

impl DbConfig {
    /// A config that connects with the given URL (used by tests and callers that
    /// already hold a connection string).
    pub fn from_url(url: impl Into<String>) -> DbConfig {
        DbConfig {
            url: Some(url.into()),
            ..DbConfig::default()
        }
    }

    /// A config whose primary database is the SQLite file at `path`.
    pub fn from_sqlite(path: impl Into<String>) -> DbConfig {
        DbConfig {
            sqlite: Some(path.into()),
            ..DbConfig::default()
        }
    }

    /// Pull the database flags out of `args`, returning the parsed config and the
    /// arguments that were **not** consumed (for the server config to parse).
    ///
    /// Recognised flags: `--database-url`, `--db-host`, `--db-port`, `--db-user`,
    /// `--db-password`, `--db-name`, `--sqlite`, plus `--environment` (which environment of
    /// the configuration file to use) and `--config` (which configuration file).
    /// Anything else is passed through untouched, so an unknown flag still fails
    /// loudly — in the server parser, not here.
    ///
    /// This also **loads the configuration file**, so that every command that
    /// takes database flags gets the file for free and none can forget to ask for
    /// it. A file that does not parse, or a named environment that does not
    /// exist, fails here — before anything connects.
    pub fn extract<I, S>(args: I) -> Result<(DbConfig, Vec<String>)>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut cfg = DbConfig::default();
        let mut environment: Option<String> = None;
        let mut config_path: Option<String> = None;
        let mut rest = Vec::new();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            if arg.as_ref() == "--db-password" {
                cfg.password = Some(next_value(&mut it, "--db-password")?.into());
                continue;
            }
            let slot = match arg.as_ref() {
                "--database-url" => &mut cfg.url,
                "--db-host" => &mut cfg.host,
                "--db-port" => &mut cfg.port,
                "--db-user" => &mut cfg.user,
                "--db-name" => &mut cfg.dbname,
                "--sqlite" => &mut cfg.sqlite,
                "--environment" | "--env" => &mut environment,
                "--config" => &mut config_path,
                other => {
                    rest.push(other.to_owned());
                    continue;
                }
            };
            let flag = arg.as_ref().to_owned();
            *slot = Some(next_value(&mut it, &flag)?);
        }
        cfg.selected = sc_config_file::select(config_path.as_deref(), environment.as_deref())?;
        Ok((cfg, rest))
    }

    /// Where the configuration file put us, for the startup log: `None` when no
    /// configuration file took part in this connection.
    pub fn source(&self) -> Option<String> {
        self.selected.as_ref().map(SelectedEnvironment::describe)
    }

    /// Where this connection's settings came from, for an error message: the
    /// flags, the variables and the file section that said anything — or, when
    /// nothing did, that the defaults are in use and where a file was looked
    /// for, which is the usual reason a command run from a fresh shell (an
    /// agent's) reaches no database.
    pub fn configured_by(&self) -> String {
        let mut from = Vec::new();
        let flagged = self.url.is_some()
            || self.host.is_some()
            || self.port.is_some()
            || self.user.is_some()
            || self.password.is_some()
            || self.dbname.is_some()
            || self.sqlite.is_some();
        if flagged {
            from.push("command-line flags".to_owned());
        }
        let vars: Vec<&str> = [
            "DATABASE_URL",
            SQLITE_VAR,
            "PGHOST",
            "PGPORT",
            "PGUSER",
            "PGPASSWORD",
            "PGDATABASE",
        ]
        .into_iter()
        .filter(|v| env_var(v).is_some())
        .collect();
        if !vars.is_empty() && !self.file_wins() {
            from.push(format!("the environment ({})", vars.join(", ")));
        }
        if let Some(selected) = &self.selected {
            let section = &selected.section;
            let says_database = section.url.is_some()
                || section.sqlite.is_some()
                || section.host.is_some()
                || section.database.is_some()
                || section.port.is_some()
                || section.user.is_some();
            if !says_database {
                from.push(format!(
                    "{}, which says nothing about the database",
                    selected.describe()
                ));
            } else {
                from.push(selected.describe());
            }
        }
        if from.is_empty() {
            let looked: Vec<String> = sc_config_file::search_paths()
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            return format!(
                "nothing: no --database-url, --sqlite or --db-* flag, no DATABASE_URL, {SQLITE_VAR} \
                 or PG* variable, and no {} (looked for {}; {} names another), so the defaults \
                 were tried",
                sc_config_file::FILE_NAME,
                if looked.is_empty() {
                    "none".to_owned()
                } else {
                    looked.join(" and ")
                },
                sc_config_file::CONFIG_PATH_VAR,
            );
        }
        from.join(", then ")
    }

    /// The name of the selected environment, if a configuration file was used.
    pub fn environment(&self) -> Option<&str> {
        self.selected.as_ref().map(|s| s.name.as_str())
    }

    /// Whether the selected environment is marked `production`
    /// (TODO-checklists C1.6). No configuration file is not production: there
    /// is nothing that says so.
    pub fn is_production(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(SelectedEnvironment::is_production)
    }

    /// The **serving** half of the selected environment: where this deployment's
    /// applications are reachable.
    ///
    /// It rides on the database configuration because it arrives with it — one
    /// `[environments.NAME]` section says both, and every command already
    /// resolves that section to find its database. A command that wants the
    /// serving settings therefore needs no second flag, no second file and no
    /// second lookup; see [`Environment`]'s documentation for why an environment
    /// carries them at all.
    pub fn serving(&self) -> Serving<'_> {
        Serving {
            section: self.section(),
        }
    }

    /// The TLS settings this host pins over `_fd_config`: the selected
    /// environment's ([`Serving::host_config`]), with `ssl_mode` taken from
    /// [`FELDSPAR_SSL_MODE`](sc_config_file::SSL_MODE_VAR) when that is set. The
    /// variable outranks the file for the reason `DATABASE_URL` does: it is what
    /// a container image sets, and the image cannot see the file a user mounts.
    pub fn host_config(&self) -> sc_types::Attrs {
        with_ssl_mode(
            self.serving().host_config(),
            env_var(sc_config_file::SSL_MODE_VAR),
        )
    }

    /// Connect to the database, returning a pooled driver. A URL (from the flag,
    /// `DATABASE_URL` or the selected environment) is used wholesale; otherwise
    /// the individual parts — falling back to the `PG*` environment variables,
    /// the selected environment and then the host/port defaults — build the
    /// connection.
    ///
    /// This only builds the pool; the first real connection (and thus the first
    /// chance to observe an unreachable/misconfigured database) happens when the
    /// catalog introspects, so the caller wraps that with [`target`](Self::target).
    pub async fn connect(&self) -> Result<Arc<dyn DatabaseDriver>> {
        // The file first: it is a whole different kind of database, so there is
        // nothing to merge it with — a deployment either has a SQLite file or a
        // Postgres server.
        if let Some(path) = self.resolved_sqlite() {
            return Ok(Arc::new(SqliteDriver::open(&path)?));
        }
        if let Some(url) = self.resolved_url() {
            return Ok(Arc::new(PgDriver::connect(&url).await?));
        }
        let mut config = tokio_postgres::Config::new();
        config.host(self.resolved_host());
        config.port(self.resolved_port()?);
        if let Some(user) = self.resolved(&self.user, "PGUSER", |e| e.user.clone()) {
            config.user(user);
        }
        let flag = self.password.as_ref().map(|p| p.expose().clone());
        if let Some(password) = self.resolved(&flag, "PGPASSWORD", |e| {
            e.password.as_ref().map(|p| p.expose().clone())
        }) {
            config.password(password);
        }
        if let Some(dbname) = self.resolved(&self.dbname, "PGDATABASE", |e| e.database.clone()) {
            config.dbname(dbname);
        }
        Ok(Arc::new(PgDriver::from_config(&config)?))
    }

    /// A human-readable, **password-free** description of the target, for error
    /// messages. Never includes credentials.
    pub fn target(&self) -> String {
        if let Some(path) = self.resolved_sqlite() {
            return format!("the SQLite file {path}");
        }
        match self.resolved_url() {
            Some(url) => redact(&url),
            None => self.target_from_parts(),
        }
    }

    /// Whether anything at all says which database to use: a flag, a variable or
    /// the configuration file. Nothing is still a connection — to the default
    /// host and port — because a local server may accept it.
    pub fn is_configured(&self) -> bool {
        let flags = [
            &self.url,
            &self.host,
            &self.port,
            &self.user,
            &self.dbname,
            &self.sqlite,
        ];
        flags.iter().any(|flag| flag.is_some())
            || self.password.is_some()
            || self.section().is_some_and(|section| !section.is_empty())
            || [
                "DATABASE_URL",
                SQLITE_VAR,
                "PGHOST",
                "PGPORT",
                "PGUSER",
                "PGPASSWORD",
                "PGDATABASE",
            ]
            .iter()
            .any(|name| env_var(name).is_some())
    }

    /// What to say when the first use of the database fails: which one it was,
    /// or, when nobody named one, how to.
    pub fn open_failure(&self) -> String {
        if self.is_configured() {
            return format!(
                "opening database {} (configured by {})",
                self.target(),
                self.configured_by()
            );
        }
        format!(
            "no database is configured, and the default ({}) cannot be used. Name the database \
             with the DATABASE_URL environment variable, with --database-url URL (or --db-host, \
             --db-name …, or --sqlite PATH), or with --environment NAME, a section of a \
             feldspar.toml (configured by {})",
            self.target(),
            self.configured_by()
        )
    }

    /// The SQLite file this connection is for, if it is for one: the flag, then
    /// — in whichever order [`file_wins`](Self::file_wins) dictates —
    /// [`SQLITE_VAR`] and the selected environment's `sqlite`.
    ///
    /// A `--database-url` **typed on the command line** takes it back: the flag
    /// outranks the file, and an operator who names a Postgres database on the
    /// command line means to use it, whatever the file says. A `DATABASE_URL` in
    /// the environment does not, because a file that says `sqlite` is as
    /// ambient as the variable and rather more deliberate.
    fn resolved_sqlite(&self) -> Option<String> {
        if let Some(path) = &self.sqlite {
            return Some(path.clone());
        }
        if self.url.is_some() {
            return None;
        }
        self.resolved(&self.sqlite, SQLITE_VAR, |e| e.sqlite.clone())
    }

    /// The `host:port/db` description used when no connection URL is in play.
    fn target_from_parts(&self) -> String {
        format!(
            "{}:{}/{}",
            self.resolved_host(),
            self.port_string(),
            self.resolved(&self.dbname, "PGDATABASE", |e| e.database.clone())
                .unwrap_or_else(|| "<default>".to_owned()),
        )
    }

    /// The effective connection URL: the flag, then — in whichever order
    /// [`file_wins`](Self::file_wins) dictates — `DATABASE_URL` and the selected
    /// environment's `url`.
    fn resolved_url(&self) -> Option<String> {
        if let Some(url) = &self.url {
            return Some(url.clone());
        }
        let from_file = self.section().and_then(|e| e.url.clone());
        if self.file_wins() {
            return from_file;
        }
        env_var("DATABASE_URL").or(from_file)
    }

    /// The effective host: flag, else `PGHOST`/the file, else the default.
    fn resolved_host(&self) -> String {
        self.resolved(&self.host, "PGHOST", |e| e.host.clone())
            .unwrap_or_else(|| DEFAULT_HOST.to_owned())
    }

    /// The effective port as a `u16`, erroring if it is not a valid number.
    fn resolved_port(&self) -> Result<u16> {
        match self.resolved(&self.port, "PGPORT", |e| e.port.map(|p| p.to_string())) {
            Some(raw) => raw
                .parse()
                .map_err(|e| Error::config(format!("invalid database port `{raw}`: {e}"))),
            None => Ok(DEFAULT_PORT),
        }
    }

    /// The effective port rendered for [`target`](Self::target) (defaulted, never
    /// erroring — display only).
    fn port_string(&self) -> String {
        self.resolved(&self.port, "PGPORT", |e| e.port.map(|p| p.to_string()))
            .unwrap_or_else(|| DEFAULT_PORT.to_string())
    }

    /// One setting, resolved: the flag first, then the environment variable and
    /// the configuration file in whichever order [`file_wins`](Self::file_wins)
    /// dictates. `pick` reads the setting out of the file's section.
    fn resolved(
        &self,
        flag: &Option<String>,
        env: &str,
        pick: impl Fn(&Environment) -> Option<String>,
    ) -> Option<String> {
        if let Some(value) = flag {
            return Some(value.clone());
        }
        let from_file = self.section().and_then(pick);
        if self.file_wins() {
            return from_file;
        }
        env_var(env).or(from_file)
    }

    /// The selected environment's connection parameters, if any.
    fn section(&self) -> Option<&Environment> {
        self.selected.as_ref().map(|s| &s.section)
    }

    /// Whether the configuration file outranks the ambient `PG*`/`DATABASE_URL`
    /// variables: true exactly when the operator **named** an environment that
    /// says something. See the module docs for why naming one inverts the order.
    fn file_wins(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| s.explicit && !s.section.is_empty())
    }
}

/// `pinned` with `ssl_mode` replaced by `mode`, when there is one.
fn with_ssl_mode(mut pinned: sc_types::Attrs, mode: Option<String>) -> sc_types::Attrs {
    if let Some(mode) = mode {
        pinned.insert(sc_config::SSL_MODE.to_owned(), mode.into());
    }
    pinned
}

/// Read an environment variable, treating empty as absent.
fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Take the value following a flag, erroring if it is missing.
fn next_value<I, S>(it: &mut I, flag: &str) -> Result<String>
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    it.next()
        .map(|s| s.as_ref().to_owned())
        .ok_or_else(|| Error::config(format!("{flag} requires a value")))
}

/// Remove any password from a `scheme://user:password@host/...` URL so it is safe
/// to print. Returns the input unchanged when there is no `user:password@` part.
fn redact(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_owned();
    };
    let after_scheme = scheme_end + 3;
    let rest = &url[after_scheme..];
    // The authority ends at the first '/', '?' or '#'.
    let authority_len = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_len);
    let Some(at) = authority.rfind('@') else {
        return url.to_owned();
    };
    let userinfo = &authority[..at];
    let host = &authority[at..]; // includes the '@'
    let user = userinfo.split(':').next().unwrap_or(userinfo);
    format!("{}{}:***{}{}", &url[..after_scheme], user, host, tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_s_tls_keys_become_the_settings_they_pin() {
        let section = Environment {
            ssl_mode: Some("letsencrypt".to_owned()),
            acme_contact_email: Some("ops@example.com".to_owned()),
            redirect_http_to_https: Some(false),
            ssl_extra_domains: Some(vec!["a.example.com".to_owned(), "b.example.com".to_owned()]),
            ..Environment::default()
        };
        let pinned = Serving {
            section: Some(&section),
        }
        .host_config();
        assert_eq!(
            serde_json::Value::Object(pinned.clone()),
            serde_json::json!({
                "ssl_mode": "letsencrypt",
                "acme_contact_email": "ops@example.com",
                "redirect_http_to_https": false,
                "ssl_extra_domains": "a.example.com\nb.example.com",
            })
        );
        // Every one of them is a key the host may pin, typed as declared.
        assert!(
            pinned
                .keys()
                .all(|key| sc_config::HOST_KEYS.contains(&key.as_str()))
        );
        assert!(Serving { section: None }.host_config().is_empty());
    }

    /// `trusted_proxies` in the file is enough for `X-Forwarded-For` from those
    /// proxies to name the client (SM3.1), and a flag on the command line
    /// replaces the list rather than adding to it.
    #[test]
    fn the_file_s_trusted_proxies_make_forwarded_for_count() {
        let section = Environment {
            trusted_proxies: Some(vec!["127.0.0.1".to_owned(), "10.0.0.0/8".to_owned()]),
            ..Environment::default()
        };
        let serving = Serving {
            section: Some(&section),
        };
        let flags = [
            "--trusted-proxies".to_owned(),
            serving.trusted_proxies().unwrap(),
        ];
        let cfg = sc_server::ServerConfig::from_args(flags.iter()).expect("parse");
        let behind = sc_ratelimit::client_ip(
            Some("10.1.2.3".parse().unwrap()),
            &["203.0.113.7"],
            &cfg.trusted_proxies,
        );
        assert_eq!(behind, Some("203.0.113.7".parse().unwrap()));
        // Without the key the proxy's own address is the client.
        let untrusted = sc_server::ServerConfig::from_args(std::iter::empty::<String>()).unwrap();
        assert_eq!(
            sc_ratelimit::client_ip(
                Some("10.1.2.3".parse().unwrap()),
                &["203.0.113.7"],
                &untrusted.trusted_proxies
            ),
            Some("10.1.2.3".parse().unwrap())
        );
        let overridden = sc_server::ServerConfig::from_args(
            flags
                .iter()
                .chain(&["--trusted-proxies".to_owned(), "192.0.2.1".to_owned()]),
        )
        .unwrap();
        assert!(
            !overridden
                .trusted_proxies
                .contains("10.1.2.3".parse().unwrap())
        );
    }

    /// The file's `max_upload_bytes` reaches the server as `--max-upload-bytes`,
    /// suffix and all, and a flag on the command line still wins.
    #[test]
    fn the_file_s_upload_ceiling_becomes_the_flag() {
        let section = Environment {
            max_upload_bytes: Some(sc_config_file::ByteSize::Text("50G".to_owned())),
            ..Environment::default()
        };
        let serving = Serving {
            section: Some(&section),
        };
        assert_eq!(serving.max_upload_bytes().as_deref(), Some("50G"));
        let flags = [
            "--max-upload-bytes".to_owned(),
            serving.max_upload_bytes().unwrap(),
        ];
        let cfg = sc_server::ServerConfig::from_args(flags.iter()).expect("parse");
        assert_eq!(cfg.max_upload_bytes, 50 * 1024 * 1024 * 1024);
        let cfg = sc_server::ServerConfig::from_args(
            flags
                .iter()
                .chain(&["--max-upload-bytes".to_owned(), "1G".to_owned()]),
        )
        .expect("parse");
        assert_eq!(cfg.max_upload_bytes, 1024 * 1024 * 1024);
        assert!(Serving { section: None }.max_upload_bytes().is_none());
    }

    /// The file's `pdf_renders` is read for `serve`, which passes it on as
    /// `--pdf-renders` (`commands::serve::serving_defaults`).
    #[test]
    fn the_file_s_pdf_renders_becomes_the_flag() {
        let section = Environment {
            pdf_renders: Some(4),
            ..Environment::default()
        };
        let serving = Serving {
            section: Some(&section),
        };
        assert_eq!(serving.pdf_renders(), Some(4));
        let flags = ["--pdf-renders".to_owned(), "4".to_owned()];
        let cfg = sc_server::ServerConfig::from_args(flags.iter()).expect("parse");
        assert_eq!(cfg.pdf_renders, 4);
        assert!(Serving { section: None }.pdf_renders().is_none());
    }

    /// A public HTTPS port is the port and scheme a build writes, as `serve`
    /// takes it; without one the bind's port stands.
    #[test]
    fn the_public_https_port_is_the_public_origin_s() {
        let section = Environment {
            bind: Some("0.0.0.0:8080".to_owned()),
            https_port: Some(8443),
            public_https_port: Some(443),
            ..Environment::default()
        };
        let serving = Serving {
            section: Some(&section),
        };
        let origin = serving.public_origin(Some("example.com")).unwrap();
        assert_eq!(
            origin.base_url_for("shop").unwrap().to_string(),
            "https://shop.example.com"
        );
        assert_eq!(serving.public_https_port(), Some(443));
        let section = Environment {
            public_https_port: None,
            ..section
        };
        let origin = Serving {
            section: Some(&section),
        }
        .public_origin(Some("example.com"))
        .unwrap();
        assert_eq!(
            origin.base_url_for("shop").unwrap().to_string(),
            "http://shop.example.com:8080"
        );
    }

    /// `FELDSPAR_SSL_MODE` replaces the file's mode and keeps the rest of its
    /// pins; unset, the file's pins stand as they are.
    #[test]
    fn the_ssl_mode_variable_outranks_the_file_s_mode() {
        let section = Environment {
            ssl_mode: Some("letsencrypt".to_owned()),
            acme_contact_email: Some("ops@example.com".to_owned()),
            ..Environment::default()
        };
        let file = Serving {
            section: Some(&section),
        }
        .host_config();
        assert_eq!(with_ssl_mode(file.clone(), None), file);
        assert_eq!(
            serde_json::Value::Object(with_ssl_mode(file, Some("proxy".to_owned()))),
            serde_json::json!({
                "ssl_mode": "proxy",
                "acme_contact_email": "ops@example.com",
            })
        );
        assert_eq!(
            serde_json::Value::Object(with_ssl_mode(
                sc_types::Attrs::new(),
                Some("proxy".to_owned())
            )),
            serde_json::json!({ "ssl_mode": "proxy" })
        );
    }

    /// The file's `llm_provider` becomes a checked host provider: its key and
    /// endpoint as the backend's settings, a model's TOML settings as the JSON
    /// a stored model holds, and a typo refused rather than dropped.
    #[test]
    fn the_file_s_llm_provider_becomes_a_checked_host_provider() {
        let file = sc_config_file::ConfigFile::parse(
            r#"
[environments.production.llm_provider]
name = "hosted"
backend = "openai_chat"
base_url = "http://localhost:8080/v1"
default_model = "qwen"

[[environments.production.llm_provider.models]]
name = "qwen"
price_input = 0.5
context_window = 32768
vision = "no"
"#,
            std::path::Path::new("feldspar.toml"),
        )
        .expect("parses");
        let section = &file.environments["production"];
        let host = Serving {
            section: Some(section),
        }
        .llm_provider()
        .expect("accepted")
        .expect("supplied");
        assert_eq!(host.def().name, "hosted");
        assert_eq!(host.def().id, sc_llm::host_provider_id("hosted"));
        assert_eq!(
            host.def().setting(sc_llm::CFG_BASE_URL),
            Some("http://localhost:8080/v1")
        );
        let [model] = host.models() else {
            panic!("one model: {:?}", host.models());
        };
        assert!(model.is_default);
        assert_eq!(
            serde_json::Value::Object(model.config.clone()),
            serde_json::json!({ "price_input": 0.5, "context_window": 32768, "vision": "no" })
        );
        assert!(
            Serving { section: None }
                .llm_provider()
                .expect("none")
                .is_none()
        );

        // A model setting the backend does not declare stops the server.
        let mut typo = section.clone();
        if let Some(provider) = &mut typo.llm_provider {
            provider.models[0]
                .settings
                .insert("price_inptu".to_owned(), toml::Value::Float(1.0));
        }
        let err = Serving {
            section: Some(&typo),
        }
        .llm_provider()
        .expect_err("a typo");
        assert!(err.to_string().contains("price_inptu"), "{err}");
    }

    #[test]
    fn extract_pulls_db_flags_and_leaves_the_rest() {
        let (cfg, rest) = DbConfig::extract([
            "--bind",
            "0.0.0.0:80",
            "--db-host",
            "db.internal",
            "--db-port",
            "6543",
            "--db-user",
            "sc",
            "--db-password",
            "secret",
            "--db-name",
            "app",
            "--secure-cookies",
        ])
        .expect("extract");

        assert_eq!(cfg.host.as_deref(), Some("db.internal"));
        assert_eq!(cfg.port.as_deref(), Some("6543"));
        assert_eq!(cfg.user.as_deref(), Some("sc"));
        assert_eq!(
            cfg.password.as_ref().map(sc_error::Secret::expose_str),
            Some("secret")
        );
        assert_eq!(cfg.dbname.as_deref(), Some("app"));
        // Non-database flags are handed back for the server parser, in order.
        assert_eq!(rest, ["--bind", "0.0.0.0:80", "--secure-cookies"]);
    }

    #[test]
    fn extract_takes_a_full_url() {
        let (cfg, rest) =
            DbConfig::extract(["--database-url", "postgres://u:p@h:5/db"]).expect("extract");
        assert_eq!(cfg.url.as_deref(), Some("postgres://u:p@h:5/db"));
        assert!(rest.is_empty());
    }

    #[test]
    fn extract_errors_on_a_flag_without_a_value() {
        assert!(DbConfig::extract(["--db-host"]).is_err());
    }

    #[test]
    fn a_bad_port_is_an_error_not_a_default() {
        let cfg = DbConfig {
            port: Some("not-a-port".to_owned()),
            ..DbConfig::default()
        };
        assert!(cfg.resolved_port().is_err());
    }

    #[test]
    fn a_failure_to_open_names_the_database_somebody_named() {
        let cfg = DbConfig::from_url("postgres://u:secret@db.example.com/shop");
        assert!(cfg.is_configured());
        let said = cfg.open_failure();
        assert!(said.contains("db.example.com/shop"), "{said}");
        assert!(!said.contains("secret"), "{said}");
    }

    #[test]
    fn target_hides_the_password() {
        let cfg = DbConfig::from_url("postgres://user:hunter2@host:5432/appdb");
        let target = cfg.target();
        assert!(!target.contains("hunter2"), "leaked password: {target}");
        assert!(target.contains("user"));
        assert!(target.contains("host:5432/appdb"));
    }

    #[test]
    fn target_from_parts_is_host_port_db_without_credentials() {
        let cfg = DbConfig {
            host: Some("h".to_owned()),
            port: Some("6000".to_owned()),
            dbname: Some("mydb".to_owned()),
            password: Some("secret".into()),
            ..DbConfig::default()
        };
        // Call the parts formatter directly: whether `target()` takes the parts
        // branch depends on an ambient `DATABASE_URL`, which is set when running
        // the integration suite. The formatting and password omission are what
        // this test is about.
        let target = cfg.target_from_parts();
        assert_eq!(target, "h:6000/mydb");
        assert!(!target.contains("secret"));
    }

    #[test]
    fn redact_leaves_a_url_without_userinfo_unchanged() {
        assert_eq!(redact("postgres://host:5432/db"), "postgres://host:5432/db");
    }

    // --- The configuration file -------------------------------------------
    //
    // These drive `extract` with an explicit `--config`, never the search path,
    // so they cannot pick up (or be broken by) a real `feldspar.toml` on the
    // machine running them. Nothing here sets an environment variable: doing so
    // is racy across the test threads, so the assertions are written to hold
    // whatever `DATABASE_URL`/`PG*` the suite happens to be run with — which is
    // itself the property most of them are about.

    const FIXTURE: &str = r#"
default_environment = "production"

[environments.production]
host = "prod.internal"
port = 5432
user = "sc"
password = "prod-pw"
database = "saltcorn"

[environments.staging]
url = "postgres://sc:staging-pw@staging.internal:5432/saltcorn"

[environments.test]
host = "localhost"
database = "saltcorn_test"

[environments.blank]
"#;

    /// A configuration file on disk for the duration of one test, removed when
    /// the handle drops.
    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new(name: &str, contents: &str) -> Fixture {
            let path =
                std::env::temp_dir().join(format!("sc-cli-{}-{name}.toml", std::process::id()));
            std::fs::write(&path, contents).expect("write fixture");
            // 0600 both because the file holds passwords and so the loader's
            // world-readable warning does not fire on every test run.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                    .expect("chmod fixture");
            }
            Fixture(path)
        }

        fn path(&self) -> &str {
            self.0.to_str().expect("utf-8 fixture path")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_named_environment_supplies_the_connection_parts() {
        let file = Fixture::new("parts", FIXTURE);
        let (cfg, rest) = DbConfig::extract([
            "--environment",
            "test",
            "--config",
            file.path(),
            "--bind",
            "x",
        ])
        .expect("extract");

        assert_eq!(rest, ["--bind", "x"]);
        assert_eq!(cfg.environment(), Some("test"));
        // Named → the file is authoritative, so this holds even when the suite
        // is run with DATABASE_URL and PG* pointing elsewhere.
        assert_eq!(cfg.resolved_url(), None);
        assert_eq!(cfg.resolved_host(), "localhost");
        assert_eq!(cfg.resolved_port().expect("port"), 5432);
        assert_eq!(cfg.target(), "localhost:5432/saltcorn_test");
    }

    #[test]
    fn a_named_environment_may_carry_a_url_and_outranks_the_environment() {
        let file = Fixture::new("url", FIXTURE);
        let (cfg, _) = DbConfig::extract(["--environment", "staging", "--config", file.path()])
            .expect("extract");

        assert_eq!(
            cfg.resolved_url().as_deref(),
            Some("postgres://sc:staging-pw@staging.internal:5432/saltcorn"),
            "naming an environment must beat an ambient DATABASE_URL"
        );
        // ...and the startup line says which one, without the password.
        let source = cfg.source().expect("a source");
        assert!(source.contains("staging"), "{source}");
        assert!(!cfg.target().contains("staging-pw"), "{}", cfg.target());
    }

    #[test]
    fn the_redis_bus_reads_redis_url_and_never_repeats_it() {
        let file = Fixture::new(
            "redis",
            r#"
[environments.one]
host = "localhost"
bus = "redis"
redis_url = "redis://:cache-pw@cache.internal:6380"

[environments.two]
host = "localhost"
bus = "redis"

[environments.three]
host = "localhost"
bus = "redis"
redis_url = "rediss://:cache-pw@cache.internal"
"#,
        );
        let setting = |name: &str| {
            let (cfg, _) = DbConfig::extract(["--environment", name, "--config", file.path()])
                .expect("extract");
            cfg.serving().bus()
        };
        assert_eq!(setting("one").expect("redis").as_str(), "redis");
        assert!(!format!("{:?}", setting("one")).contains("cache-pw"));
        let missing = setting("two").unwrap_err().to_string();
        assert!(missing.contains("redis_url"), "{missing}");
        let tls = setting("three").unwrap_err().to_string();
        assert!(tls.contains("not supported") && !tls.contains("cache-pw"), "{tls}");
    }

    #[test]
    fn a_flag_still_beats_a_named_environment() {
        let file = Fixture::new("flag", FIXTURE);
        let (cfg, _) = DbConfig::extract([
            "--environment",
            "staging",
            "--config",
            file.path(),
            "--database-url",
            "postgres://flag/db",
        ])
        .expect("extract");
        assert_eq!(cfg.resolved_url().as_deref(), Some("postgres://flag/db"));
    }

    #[test]
    fn without_a_flag_the_files_default_environment_is_used_and_yields_to_the_environment() {
        let file = Fixture::new("default", FIXTURE);
        let (cfg, _) = DbConfig::extract(["--config", file.path()]).expect("extract");

        assert_eq!(cfg.environment(), Some("production"));
        // Not *named*, so the ambient variables still come first: the file is
        // the fallback, which is the whole point of it.
        assert!(!cfg.file_wins());
        if std::env::var_os("PGHOST").is_none() {
            assert_eq!(cfg.resolved_host(), "prod.internal");
        }
        if std::env::var_os("DATABASE_URL").is_none() {
            assert_eq!(cfg.resolved_url(), None);
        }
    }

    #[test]
    fn an_empty_named_section_does_not_take_over_from_the_environment() {
        let file = Fixture::new("blank", FIXTURE);
        let (cfg, _) = DbConfig::extract(["--environment", "blank", "--config", file.path()])
            .expect("extract");
        assert_eq!(cfg.environment(), Some("blank"));
        assert!(
            !cfg.file_wins(),
            "a section that says nothing must not silence DATABASE_URL"
        );
    }

    #[test]
    fn an_undefined_environment_is_an_error() {
        let file = Fixture::new("undefined", FIXTURE);
        let err = DbConfig::extract(["--environment", "prod", "--config", file.path()])
            .expect_err("unknown environment must fail");
        assert!(err.to_string().contains("production, staging"), "{err}");
    }

    #[test]
    fn a_config_path_that_does_not_exist_is_an_error() {
        let missing = std::env::temp_dir().join("sc-cli-absent-config-4c1e.toml");
        let err = DbConfig::extract(["--config", missing.to_str().expect("path")])
            .expect_err("a named file that is absent must fail");
        assert!(err.to_string().contains("does not exist"), "{err}");
    }

    #[test]
    fn a_malformed_config_file_fails_at_parse_time_not_at_connect_time() {
        let file = Fixture::new("broken", "[environments.production\nhost = 'x'\n");
        assert!(DbConfig::extract(["--config", file.path()]).is_err());
    }
}
