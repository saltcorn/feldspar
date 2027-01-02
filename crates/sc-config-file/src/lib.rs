//! The `feldspar.toml` configuration file: named environments, each holding one
//! set of primary-database connection parameters.
//!
//! A deployment does not have *a* database; it has a production database, a
//! staging database and a test database, and the difference between them is a
//! handful of connection parameters. Carrying those in the environment works for
//! one of them (a container, a systemd unit) and works badly for the rest: an
//! operator on a machine with three of them either exports and re-exports
//! `DATABASE_URL`, or writes three wrapper scripts. This file is the other half
//! — the parameters live on disk, named, and the command line picks one:
//!
//! ```toml
//! default_environment = "production"
//!
//! [environments.production]
//! host = "db.internal"
//! port = 5432
//! user = "saltcorn"
//! password = "…"
//! database = "saltcorn"
//!
//! [environments.staging]
//! url = "postgres://saltcorn:…@staging.internal:5432/saltcorn"
//!
//! [environments.test]
//! database = "saltcorn_test"
//! test_template = "saltcorn_template"
//!
//! [environments.laptop]
//! sqlite = "/home/me/saltcorn/app.sqlite"
//! ```
//!
//! An environment names **one** database, and `sqlite` is the other kind it can
//! name: a file rather than a server, with no host, no role and nothing to start
//! (`sc-db-sqlite`). It is an alternative to the Postgres parameters, not a
//! setting beside them, so a section that gives both is an error rather than a
//! quiet preference for one of them.
//!
//! An environment is a **deployment**, not only a connection string, so a
//! section may also say where that deployment is served:
//!
//! ```toml
//! [environments.production]
//! url = "postgres://saltcorn:…@db.internal/saltcorn"
//! base_domain = "example.com"      # apps are at <subdomain>.example.com
//! bind = "0.0.0.0:80"
//! https_port = 8443                # only when TLS is not on 443
//! public_https_port = 443          # only when browsers reach HTTPS on another
//!                                  # port than https_port (a port forward)
//! insecure_tls_hosts = ["*.intra.example.com", "10.0.0.0/8"]
//!                                  # outbound HTTPS to these hosts skips the
//!                                  # certificate check (fetch, agents)
//! max_upload_bytes = "50G"         # --max-upload-bytes; default 256M
//! pdf_renders = 4                  # --pdf-renders; PDFs rendered at once, default 2
//! secure_cookies = true
//! ssl_mode = "letsencrypt"         # pins the TLS settings; the admin UI shows
//! acme_contact_email = "ops@example.com" # them read-only
//! ```
//!
//! A section may also supply an **LLM provider** — the key and the models an
//! operator pays for, given to the instance rather than typed into it:
//!
//! ```toml
//! [environments.production.llm_provider]
//! name = "hosted"                  # what an agent names it by
//! backend = "anthropic"            # anthropic, openai_responses or openai_chat
//! api_key = "sk-ant-…"
//! default_model = "claude-sonnet-5"
//!
//! [[environments.production.llm_provider.models]]
//! name = "claude-sonnet-5"
//! price_input = 3.0                # any of the model's settings
//! price_output = 15.0
//! ```
//!
//! The admin UI lists it beside the providers an admin added, read-only; it is
//! never written to the database, so its key is in no backup.
//!
//! Those mirror `serve`'s flags of the same names, so `feldspar serve
//! --environment production` needs none of them on the command line — and, less
//! obviously but more usefully, a `feldspar build-app` run against the same
//! environment writes the application's real URL into the documentation it
//! generates instead of a placeholder.
//!
//! `environments` is an ordinary TOML table, so there is nothing special about
//! the three names above — a deployment may define as many as it has databases,
//! and `--environment NAME` names any of them.
//!
//! **Where the file lives** is the operating system's business, not ours, so
//! [`search_paths`] asks the platform: the user configuration directory
//! (`$XDG_CONFIG_HOME`, `~/Library/Application Support`, `%APPDATA%`) and then
//! the system one (`/etc`, `%PROGRAMDATA%`). The system path matters as much as
//! the user one here: a server started by systemd runs as a service account that
//! may have no home directory at all.
//!
//! **No silent failures** (principle 5) is the whole design of the reader. A file
//! that does not parse is an error, not a shrug; an unknown key is an error,
//! because a misspelled `databse` that was quietly ignored would connect to the
//! wrong database rather than fail; and naming an environment that the file does
//! not define is an error listing the ones it does. The one deliberately quiet
//! path is *no file at all*, which is not a misconfiguration — it is the
//! environment-variable deployment this file exists alongside.
//!
//! **Two readers, not one.** The `feldspar` binary reads it to know where the
//! primary database is; the integration-test harness reads the `test`
//! environment to know which database it may create its per-test databases from,
//! and which template to clone them out of ([`Environment::test_template`]).
//! That is why the reader is a layer-0 crate of its own rather than a module of
//! `sc-cli`: a `cargo test` on a developer's machine should need no environment
//! variables that a `feldspar serve` on the same machine does not.
//!
//! Not to be confused with `sc-config`, which is the `_fd_config` **table** —
//! the settings an admin edits in the running server. This crate is the file on
//! disk that says which database those settings live in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sc_error::{Error, Result};
use serde::Deserialize;

/// The file's name, in whichever directory it is found.
pub const FILE_NAME: &str = "feldspar.toml";
/// The per-application directory the file sits in, under the platform's
/// configuration root.
pub const APP_DIR: &str = "feldspar";
/// Environment variable naming the configuration file outright (overrides the
/// search). The file it names must exist.
pub const CONFIG_PATH_VAR: &str = "FELDSPAR_CONFIG";
/// Environment variable selecting the environment, when `--environment` is not
/// passed. Selecting one this way is as explicit as the flag.
pub const ENVIRONMENT_VAR: &str = "FELDSPAR_ENV";
/// Environment variable pinning `ssl_mode` over the selected environment's
/// (and over `_fd_config`): how a container image, which cannot know what file
/// will be mounted into it, says that TLS is the proxy's business —
/// `FELDSPAR_SSL_MODE=proxy`. Empty is unset.
pub const SSL_MODE_VAR: &str = "FELDSPAR_SSL_MODE";
/// The environment used when the file names no `default_environment` and the
/// command line selects none.
pub const DEFAULT_ENVIRONMENT: &str = "production";

/// A parsed `feldspar.toml`.
///
/// `deny_unknown_fields`: a key we do not recognise is a typo in a file whose
/// whole job is to say which database to write to, and stepping over it would
/// mean connecting somewhere the operator did not intend.
///
/// `PartialEq` but not `Eq`: a model's settings in an
/// [`llm_provider`](Environment::llm_provider) section hold prices, which are
/// floats.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    /// Which environment to use when the command line selects none. Defaults to
    /// [`DEFAULT_ENVIRONMENT`].
    #[serde(default)]
    pub default_environment: Option<String>,
    /// The environments, by name. Any number, any names.
    #[serde(default)]
    pub environments: BTreeMap<String, Environment>,
}

/// One environment: the database it connects to, and where it is served.
///
/// `url` and the individual parts are alternatives, and `url` wins, exactly as
/// on the command line.
///
/// The last three are the **serving** half, and they are here because an
/// environment is a deployment rather than a connection string. Two things
/// follow from having them: `feldspar serve --environment production` needs no
/// other flag, and — the reason they were added — a build run from the command
/// line writes the *same* application URL into the generated documentation that
/// a build run by the server would. Without them, `feldspar build-app` would
/// quietly rewrite `AGENTS.md` with the URL taken out, which is worse than
/// never having written it. They mirror three `serve` flags exactly.
///
/// After them come the properties of **this host** that an operator would
/// otherwise repeat on every `serve` line: its browser, and its CmdStan with
/// the Stan ceilings. Each mirrors a `serve` flag too, and a flag given on
/// the command line wins.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// A full connection string. Takes precedence over the parts below.
    pub url: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<sc_error::Secret<String>>,
    /// The database name (`database`, not `dbname`: this is a file a person
    /// writes, and `--db-name`'s spelling is the CLI's own abbreviation).
    pub database: Option<String>,
    /// A **SQLite** file to use as the primary database, instead of a Postgres
    /// server.
    ///
    /// The whole connection: there is no host, port, user or password, because
    /// SQLite has none — the database is the file, and the process that opens it
    /// is the server. A relative path is resolved against the working directory
    /// of whatever opens it, so a deployment writes an absolute one.
    ///
    /// Mutually exclusive with the Postgres parameters above; see
    /// [`Environment::check`].
    pub sqlite: Option<String>,
    /// The domain applications are served under — `--base-domain`. An app is at
    /// `<subdomain>.<base_domain>` (design §13.2).
    pub base_domain: Option<String>,
    /// The address the server binds — `--bind`. Only its port takes part in an
    /// application's URL, but it is spelled as the flag is so there is one thing
    /// to write and one thing to read.
    pub bind: Option<String>,
    /// Whether the deployment is behind TLS — `--secure-cookies`, whose flag
    /// name says what it does to cookies and which equally decides whether an
    /// application's URL is `https`.
    pub secure_cookies: Option<bool>,
    /// The port TLS is served on, when the TLS settings turn it on —
    /// `--https-port`. Only needed when it is not 443.
    ///
    /// A property of this host, like `bind`, and not a stored setting: a port
    /// kept in the database travels with a backup into a deployment whose
    /// firewall knows nothing about it.
    pub https_port: Option<u16>,
    /// The port browsers reach HTTPS on, when a firewall or load balancer
    /// forwards it to a different [`https_port`](Self::https_port) here —
    /// `--public-https-port`. It is what the public URLs carry, and it says
    /// the deployment is reached over HTTPS.
    pub public_https_port: Option<u16>,
    /// Hosts an outbound request reaches **without verifying their TLS
    /// certificate** — `--insecure-tls-host`, once per entry: an internal
    /// system with a self-signed or expired certificate that a code body's
    /// `fetch()`, the `fetch` action or an agent's HTTP tool must still reach
    /// (issue #82). A host name, a `*.` wildcard, an address or a network;
    /// see `sc_net::TlsExceptions`. Kept here, with the operator, rather than
    /// in the database, so neither an application nor a backup restored into
    /// another deployment can turn verification off.
    #[serde(default)]
    pub insecure_tls_hosts: Vec<String>,
    /// The TLS settings, pinned on this host — `ssl_mode`, `acme_contact_email`,
    /// `acme_directory_url`, `redirect_http_to_https` and `ssl_extra_domains`,
    /// the `_fd_config` keys of the same names (design §13.5). This first one is
    /// `ssl_mode`: `off`, `letsencrypt` or `custom`.
    ///
    /// Each is optional, and one given here **wins over the database**: the
    /// settings screen shows it read-only, a save cannot change it, and neither a
    /// restore nor Clear all can take it away. That is the point of having them
    /// here as well as there. TLS decides whether this host answers on the port
    /// its proxy sends traffic to, and a setting that only the admin UI can
    /// repair is a setting that, once lost, locks the admin out of the UI that
    /// would repair it. With them in a file the instance can read but not write,
    /// the operator of the machine — who on managed hosting is not the admin of
    /// the instance — decides how it serves.
    ///
    /// Inline rather than a nested struct: `serde(flatten)` and
    /// `deny_unknown_fields` do not combine, and the unknown-key check is worth
    /// more than the grouping.
    pub ssl_mode: Option<String>,
    /// `acme_contact_email`: the ACME account's contact address.
    pub acme_contact_email: Option<String>,
    /// `acme_directory_url`: the ACME directory URL.
    pub acme_directory_url: Option<String>,
    /// `redirect_http_to_https`: whether plain HTTP redirects to HTTPS.
    pub redirect_http_to_https: Option<bool>,
    /// `ssl_extra_domains`: domains to certify beyond the ones the server
    /// derives — a TOML list here, where the settings screen has one per line.
    pub ssl_extra_domains: Option<Vec<String>>,
    /// The headless Chromium the coding agent's `view_app` drives — `--browser`
    /// (TODO §7b). Unset, the server looks on `PATH` for `chromium`,
    /// `chromium-browser` and `google-chrome`, skipping a snap shim.
    ///
    /// A property of this host rather than of the database, like `bind`, which is
    /// why it is here and not a stored setting.
    pub browser: Option<String>,
    /// Whether that browser runs with its own sandbox — `false` is
    /// `--no-browser-sandbox`. On by default; off only for a kernel that refuses
    /// the unprivileged user namespaces the sandbox needs, which
    /// `feldspar setup` detects and names.
    pub browser_sandbox: Option<bool>,
    /// How many PDFs this host's browser renders at once — `--pdf-renders`
    /// (TODO-pdf §5). Two without the key; a render beyond it waits.
    pub pdf_renders: Option<u32>,
    /// `access_log`: whether every finished request is written as a `request`
    /// security event on stderr, whatever the log verbosity — `--access-log`
    /// (TODO-security-monitoring SM1.4). Off without the key; `feldspar setup`
    /// writes `access_log = true`.
    pub access_log: Option<bool>,
    /// `trusted_proxies`: the proxies (addresses or CIDR blocks) whose
    /// `X-Forwarded-For` names the client, and from which a PROXY protocol
    /// header is accepted — `--trusted-proxies`, which overrides it
    /// (TODO-security-monitoring SM3.1). Checked by the server, which says
    /// which entry it could not read.
    pub trusted_proxies: Option<Vec<String>>,
    /// `proxy_protocol`: `"off"` (the default), `"required"` or `"optional"`,
    /// whether connections from a trusted proxy begin with a PROXY protocol
    /// header — `--proxy-protocol` (SM3.2).
    pub proxy_protocol: Option<String>,
    /// `runner`: `"in-process"` (the default) or the absolute path of the
    /// `feldspar runner` socket that starts administrators' sessions —
    /// `--runner` (TODO-security-monitoring SM5). `feldspar setup` writes
    /// `runner = "/run/feldspar/runner.sock"` with the service it installs.
    pub runner: Option<String>,
    /// `bus`: how this process hears of changes another one made on the same
    /// database (TODO-bus B0.4) — `"auto"` (the default: `NOTIFY` with the
    /// polled table behind it on PostgreSQL, the polled table on SQLite),
    /// `"notify"`, `"poll"` (PostgreSQL behind a pooler that cannot `LISTEN`)
    /// or `"off"` (a change made elsewhere arrives at the next re-read),
    /// or `"redis"` (TODO-bus B6.1: Redis with the table behind it, at
    /// `redis_url`).
    pub bus: Option<String>,
    /// `redis_url`: where `bus = "redis"` finds Redis,
    /// `redis://[[user]:password@]host[:port][/db]`. A secret: never logged,
    /// nor shown in `/health/ready`. Read only when `bus = "redis"`.
    pub redis_url: Option<sc_error::Secret<String>>,
    /// The CmdStan Stan models use — `--cmdstan` (Stan TODO §20). Unset, the
    /// server takes `$CMDSTAN`, else the newest `~/.cmdstan/cmdstan-*`.
    ///
    /// This and the six `stan_*` keys below are properties of this host, like
    /// `browser`: where its CmdStan is, which disk has room for compiled
    /// programs, how many cores a chain may take and how much memory draws
    /// may. Each mirrors the `serve` flag of the same name
    /// ([`Environment::stan_flags`]), and a flag on the command line wins.
    pub cmdstan: Option<String>,
    /// `--stan-cache-dir`: where compiled Stan programs are kept.
    pub stan_cache_dir: Option<String>,
    /// `--stan-max-processes`: chain processes at once, across every fit.
    pub stan_max_processes: Option<u64>,
    /// `--stan-max-data-values`: numbers one fit's bound data may hold.
    pub stan_max_data_values: Option<u64>,
    /// `--stan-max-draws-bytes`: bytes of draws one fit may store.
    pub stan_max_draws_bytes: Option<u64>,
    /// `--stan-max-draws-response`: numbers one draws response may carry.
    pub stan_max_draws_response: Option<u64>,
    /// `--stan-summary-max-elements`: the largest generated quantity
    /// summarised when a fit finishes.
    pub stan_summary_max_elements: Option<u64>,
    /// `--max-upload-bytes`: the largest file one upload may be — the cap on
    /// every application upload slot, the file manager's and the backup
    /// upload's. A number of bytes, or text with a `K`, `M` or `G` suffix as
    /// the flag takes (`"50G"`). A property of this host, like the Stan
    /// ceilings: how much disk and time it gives one upload.
    pub max_upload_bytes: Option<ByteSize>,
    /// The database the integration-test harness clones each of its per-test
    /// databases from. Only the test environment has any use for it.
    ///
    /// It is here rather than in the harness because it is a property of *this
    /// machine's* Postgres, exactly like the connection parameters beside it: a
    /// box whose `template1` carries a stale collation version cannot
    /// `CREATE DATABASE` at all, and names an empty database it owns instead.
    /// Unset means the server default (`template1`), which is what a clean CI
    /// Postgres wants.
    pub test_template: Option<String>,
    /// Whether this environment is **production** (TODO-checklists C1.6): a
    /// checklist that writes data is refused there unless the checklist itself
    /// is allowed on production. Unset, the environment *named* `production`
    /// is one and every other is not ([`Environment::is_production`]).
    pub production: Option<bool>,
    /// An LLM provider this host supplies — `[environments.NAME.llm_provider]`.
    ///
    /// Like the TLS keys, it **wins over the database** and the admin cannot
    /// change it: the admin UI lists it read-only, beside the providers the
    /// admin added, and the admin may still add others and make one of those
    /// the default. It is held in memory and never written to
    /// `_fd_llm_providers`, so its key is in no backup and Clear all does not
    /// remove it — the reason an operator puts a key here rather than handing
    /// it to the admin of the instance.
    pub llm_provider: Option<LlmProviderSection>,
}

/// A size in bytes as the file may write it: a number, or text the matching
/// `serve` flag parses (`"256M"`, `"50G"`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ByteSize {
    /// A whole number of bytes.
    Bytes(u64),
    /// Text with an optional `K`, `M` or `G` suffix.
    Text(String),
}

impl ByteSize {
    /// The size spelled as the `serve` flag's value, so the flag's parser
    /// checks it with the flag's own sentence.
    pub fn as_flag_value(&self) -> String {
        match self {
            ByteSize::Bytes(n) => n.to_string(),
            ByteSize::Text(text) => text.clone(),
        }
    }
}

/// The `llm_provider` table of an environment: one provider, and the models it
/// may be used with.
///
/// Only the shape is checked here. Whether `backend` is one this build has, and
/// whether a model's settings fit it, is `sc-llm`'s to say, and the server
/// refuses to start on a section it does not accept.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmProviderSection {
    /// The provider's name: what an agent names it by. No provider the admin
    /// adds may take it.
    pub name: String,
    /// `openai_responses`, `anthropic` or `openai_chat`.
    pub backend: String,
    /// A human description, shown under the name.
    pub description: Option<String>,
    /// The API key — optional only for an `openai_chat` local host.
    pub api_key: Option<sc_error::Secret<String>>,
    /// The endpoint, when it is not the backend's own default.
    pub base_url: Option<String>,
    /// The model an agent naming this provider and no model calls. May be left
    /// out when exactly one model is listed; must be one of them when any are.
    pub default_model: Option<String>,
    /// The models agents may name. When none are listed, `default_model` is the
    /// only one, with the built-in settings.
    #[serde(default)]
    pub models: Vec<LlmModelSection>,
}

/// One `[[…llm_provider.models]]` entry: a model name and its settings.
///
/// The settings are open-ended here — they are each backend's model settings
/// (prices, `context_window`, capability overrides) — and a key the backend
/// does not declare is refused when the server reads the section, so a typo is
/// still an error rather than a shrug.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LlmModelSection {
    /// The vendor's model id, as sent on the wire.
    pub name: String,
    /// The model's settings, by the names its backend declares.
    #[serde(flatten)]
    pub settings: BTreeMap<String, toml::Value>,
}

impl LlmProviderSection {
    /// The default model's name: `default_model`, or the only listed model.
    ///
    /// An error when it cannot be told — no `default_model` and not exactly one
    /// model — or when `default_model` names a model the list leaves out, which
    /// is more likely a typo than a wish for a model with no settings.
    pub fn default_model_name(&self) -> Result<&str> {
        let named = self
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty());
        match (named, self.models.as_slice()) {
            (Some(name), []) => Ok(name),
            (Some(name), models) if models.iter().any(|m| m.name.trim() == name) => Ok(name),
            (Some(name), models) => Err(Error::config(format!(
                "the `{}` LLM provider's default_model `{name}` is not one of its models ({})",
                self.name,
                models
                    .iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
            (None, [only]) => Ok(only.name.trim()),
            (None, _) => Err(Error::config(format!(
                "the `{}` LLM provider needs a default_model",
                self.name
            ))),
        }
    }
}

impl Environment {
    /// Refuse a section that names two different databases.
    ///
    /// `sqlite` is not one more connection parameter, it is a *different kind of
    /// database*: a section holding both it and a Postgres host describes two,
    /// and nothing can choose between them for the operator. Silently preferring
    /// one would be exactly the accident the whole file exists to prevent — an
    /// operator who thinks they are on the laptop's file and is in fact on the
    /// production server.
    pub fn check(&self, name: &str, path: &Path) -> Result<()> {
        if self.sqlite.is_none() {
            return Ok(());
        }
        let postgres: Vec<&str> = [
            ("url", self.url.is_some()),
            ("host", self.host.is_some()),
            ("port", self.port.is_some()),
            ("user", self.user.is_some()),
            ("password", self.password.is_some()),
            ("database", self.database.is_some()),
        ]
        .into_iter()
        .filter_map(|(key, given)| given.then_some(key))
        .collect();
        if postgres.is_empty() {
            return Ok(());
        }
        Err(Error::config(format!(
            "the `{name}` environment of `{}` names a SQLite file *and* a Postgres              connection ({}); an environment is one database, so remove whichever              it is not",
            path.display(),
            postgres.join(", ")
        )))
    }

    /// The Stan keys this section sets, spelled as the `serve` flags they
    /// mirror, in a fixed order.
    ///
    /// Flags rather than values so that `serve` checks a file's `0` with the
    /// same parser, and the same sentence, as a `0` typed on the command line.
    pub fn stan_flags(&self) -> Vec<(&'static str, String)> {
        let counts = [
            ("--stan-max-processes", self.stan_max_processes),
            ("--stan-max-data-values", self.stan_max_data_values),
            ("--stan-max-draws-bytes", self.stan_max_draws_bytes),
            ("--stan-max-draws-response", self.stan_max_draws_response),
            (
                "--stan-summary-max-elements",
                self.stan_summary_max_elements,
            ),
        ];
        [
            ("--cmdstan", self.cmdstan.clone()),
            ("--stan-cache-dir", self.stan_cache_dir.clone()),
        ]
        .into_iter()
        .chain(counts.map(|(flag, n)| (flag, n.map(|n| n.to_string()))))
        .filter_map(|(flag, value)| value.map(|v| (flag, v)))
        .collect()
    }

    /// Whether the environment called `name` with this section is production:
    /// its `production` key, or else whether it is called `production`.
    pub fn is_production(&self, name: &str) -> bool {
        self.production.unwrap_or(name == DEFAULT_ENVIRONMENT)
    }

    /// Whether this section says nothing at all. An empty section is treated as
    /// no configuration rather than as "connect to the defaults", so a
    /// placeholder `[environments.staging]` with the parameters still to be
    /// filled in does not quietly become localhost.
    pub fn is_empty(&self) -> bool {
        *self == Environment::default()
    }
}

impl ConfigFile {
    /// Parse a configuration file's text. `path` is used only in error messages.
    pub fn parse(text: &str, path: &Path) -> Result<ConfigFile> {
        toml::from_str(text).map_err(|e| {
            Error::config(format!(
                "could not read the configuration file `{}`: {e}",
                path.display()
            ))
        })
    }

    /// Read and parse the file at `path`, or `Ok(None)` if it does not exist.
    ///
    /// Only "not found" is `None`: a file that exists but cannot be read (a
    /// permission problem, say) is an error, because that is a file the operator
    /// meant us to use.
    pub fn load(path: &Path) -> Result<Option<ConfigFile>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(Error::config(format!(
                    "could not open the configuration file `{}`: {e}",
                    path.display()
                )));
            }
        };
        warn_if_world_readable(path);
        ConfigFile::parse(&text, path).map(Some)
    }

    /// The environment section `name`, erroring with the available names when it
    /// is not defined.
    pub fn environment(&self, name: &str, path: &Path) -> Result<&Environment> {
        let section = self.environments.get(name).ok_or_else(|| {
            let available = self
                .environments
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            Error::config(format!(
                "the configuration file `{}` defines no environment `{name}` \
                 (it defines: {available}); select one with --environment NAME",
                path.display(),
            ))
        })?;
        section.check(name, path)?;
        Ok(section)
    }
}

/// The environment that was selected, the section it resolved to, and where it
/// came from.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectedEnvironment {
    /// The file the section was read from.
    pub path: PathBuf,
    /// The environment's name.
    pub name: String,
    /// Whether the operator *named* this environment (`--environment` or
    /// [`ENVIRONMENT_VAR`]) rather than falling into it by default. This is what
    /// decides whether the file outranks the ambient `PG*`/`DATABASE_URL`
    /// variables — see `sc_cli::db::DbConfig`.
    pub explicit: bool,
    /// The connection parameters.
    pub section: Environment,
}

impl SelectedEnvironment {
    /// Whether the selected environment is production
    /// ([`Environment::is_production`]).
    pub fn is_production(&self) -> bool {
        self.section.is_production(&self.name)
    }

    /// A one-line description for the startup log: which environment, from where.
    pub fn describe(&self) -> String {
        format!("the `{}` environment of {}", self.name, self.path.display())
    }
}

/// Find the configuration file, load it, and select an environment.
///
/// `path_flag` is `--config`'s value and `env_flag` is `--environment`'s; both
/// fall back to their environment variables ([`CONFIG_PATH_VAR`],
/// [`ENVIRONMENT_VAR`]).
///
/// Returns `Ok(None)` when there is simply no configuration to apply — no file
/// on any searched path, or a file that defines no environments — provided the
/// operator did not name an environment. If they did, every one of those cases
/// is an error instead: they asked for staging, and being handed production's
/// defaults because a file was missing is the failure this is here to prevent.
pub fn select(
    path_flag: Option<&str>,
    env_flag: Option<&str>,
) -> Result<Option<SelectedEnvironment>> {
    let selected = env_flag
        .map(str::to_owned)
        .or_else(|| env_var(ENVIRONMENT_VAR));
    let explicit = selected.is_some();

    // An explicitly given path must exist; a searched one need not.
    let (path, required) = match path_flag
        .map(str::to_owned)
        .or_else(|| env_var(CONFIG_PATH_VAR))
    {
        Some(p) => (Some(PathBuf::from(p)), true),
        None => (locate(), false),
    };
    let Some(path) = path else {
        return match selected {
            Some(name) => Err(Error::config(format!(
                "--environment {name} was given, but no configuration file was found (searched: {})",
                describe_search_paths()
            ))),
            None => Ok(None),
        };
    };

    let Some(file) = ConfigFile::load(&path)? else {
        return match (required, selected) {
            (true, _) => Err(Error::config(format!(
                "the configuration file `{}` does not exist",
                path.display()
            ))),
            (false, Some(name)) => Err(Error::config(format!(
                "--environment {name} was given, but no configuration file was found (searched: {})",
                describe_search_paths()
            ))),
            (false, None) => Ok(None),
        };
    };

    if file.environments.is_empty() {
        return match selected {
            Some(name) => Err(Error::config(format!(
                "--environment {name} was given, but the configuration file `{}` \
                 defines no [environments.*] sections",
                path.display()
            ))),
            None => Ok(None),
        };
    }

    let name = selected
        .or_else(|| file.default_environment.clone())
        .unwrap_or_else(|| DEFAULT_ENVIRONMENT.to_owned());
    let section = file.environment(&name, &path)?.clone();
    Ok(Some(SelectedEnvironment {
        path,
        name,
        explicit,
        section,
    }))
}

/// The first existing file among [`search_paths`].
pub fn locate() -> Option<PathBuf> {
    search_paths().into_iter().find(|p| p.is_file())
}

/// Where the configuration file is looked for, most specific first: the user's
/// configuration directory, then the system-wide one.
///
/// The platform conventions, which is the whole point of asking rather than
/// hard-coding `~/.feldspar`:
///
/// | | user | system |
/// |---|---|---|
/// | Linux/BSD | `$XDG_CONFIG_HOME/feldspar/` (else `~/.config/feldspar/`) | `/etc/feldspar/` |
/// | macOS | `~/Library/Application Support/feldspar/` | `/etc/feldspar/` |
/// | Windows | `%APPDATA%\feldspar\` | `%PROGRAMDATA%\feldspar\` |
///
/// Written against `std::env` rather than a directories crate: these are four
/// variables and two fallbacks, and the platform seam is small enough that a
/// dependency in the tree would cost more to justify than the rules cost to
/// state. On macOS `$XDG_CONFIG_HOME` is still honoured when it is set, since a
/// developer who exports it means it.
pub fn search_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = user_config_dir() {
        paths.push(dir.join(APP_DIR).join(FILE_NAME));
    }
    if let Some(dir) = system_config_dir() {
        paths.push(dir.join(APP_DIR).join(FILE_NAME));
    }
    paths
}

/// The per-user configuration file — the first of [`search_paths`], and where
/// `feldspar setup --dev` writes one.
pub fn user_config_file() -> Option<PathBuf> {
    user_config_dir().map(|dir| dir.join(APP_DIR).join(FILE_NAME))
}

/// The system-wide configuration file — the last of [`search_paths`], and where
/// `feldspar setup --server` writes one for the service account.
pub fn system_config_file() -> Option<PathBuf> {
    system_config_dir().map(|dir| dir.join(APP_DIR).join(FILE_NAME))
}

/// [`search_paths`], rendered for an error message.
fn describe_search_paths() -> String {
    let paths = search_paths();
    if paths.is_empty() {
        return "no candidate paths — neither a home nor a system configuration \
                directory could be determined"
            .to_owned();
    }
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The platform's per-user configuration directory.
fn user_config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return env_var("APPDATA").map(PathBuf::from);
    }
    if let Some(xdg) = env_var("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(xdg));
    }
    let home = PathBuf::from(env_var("HOME")?);
    if cfg!(target_os = "macos") {
        Some(home.join("Library").join("Application Support"))
    } else {
        Some(home.join(".config"))
    }
}

/// The platform's system-wide configuration directory.
fn system_config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_var("PROGRAMDATA").map(PathBuf::from)
    } else {
        Some(PathBuf::from("/etc"))
    }
}

/// Read an environment variable, treating empty as absent.
fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The one `libc` call this crate makes, in a module of its own so that is
/// the only place `unsafe` is allowed (the workspace denies it).
#[cfg(unix)]
#[allow(unsafe_code)]
mod os {
    /// The process's effective group id.
    pub(crate) fn effective_gid() -> libc::gid_t {
        // SAFETY: `getegid` reads one field of the calling process and cannot fail.
        unsafe { libc::getegid() }
    }
}

/// Warn — once, on stderr — when the file other people can read holds a password.
///
/// Not an error: refusing to start over a file mode would be a bad trade for a
/// deployment that has decided its own access rules. But a database password in
/// a file other people can read is worth a sentence, and the operator is the
/// only one who can see it.
///
/// "Other people" is the part worth being careful about. `feldspar setup`
/// writes this file `root:feldspar 0640` on purpose: the server reads its
/// configuration and never writes it, so leaving it to root means a compromised
/// server cannot rewrite the file that decides what the next restart does. The
/// group bit is what makes that readable at all, and warning about it would be
/// telling the operator to undo the hardened layout. So group access counts only
/// when the group is *not* the one this process is running as — when it really
/// is somebody else.
#[cfg(unix)]
fn warn_if_world_readable(path: &Path) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let mode = meta.permissions().mode();
    let own_group = os::effective_gid();
    if reachable_by_others(mode, meta.gid(), own_group) {
        eprintln!(
            "feldspar: warning: the configuration file {} is readable by other users \
             (mode {:o}); it may contain database passwords — consider `chmod 640` \
             with a group only the server is in, or `chmod 600`",
            path.display(),
            mode & 0o777,
        );
    }
}

/// Whether anyone but the owner and the server's own group can reach the file.
///
/// Split out from [`warn_if_world_readable`] because the interesting half is the
/// decision, not the `eprintln!`, and the decision is three numbers.
#[cfg(unix)]
fn reachable_by_others(mode: u32, gid: u32, own_gid: u32) -> bool {
    let group_reaches = mode & 0o070 != 0 && gid != own_gid;
    let others_reach = mode & 0o007 != 0;
    group_reaches || others_reach
}

/// No file modes to check off Unix.
#[cfg(not(unix))]
fn warn_if_world_readable(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
default_environment = "staging"

[environments.production]
host = "db.internal"
port = 5432
user = "saltcorn"
password = "hunter2"
database = "saltcorn"

[environments.staging]
url = "postgres://sc:pw@staging:5432/sc"

[environments.test]
database = "saltcorn_test"
test_template = "saltcorn_template"
"#;

    fn parse(text: &str) -> Result<ConfigFile> {
        ConfigFile::parse(text, Path::new("feldspar.toml"))
    }

    #[test]
    fn parses_any_number_of_environments() {
        let file = parse(SAMPLE).expect("parse");
        assert_eq!(file.default_environment.as_deref(), Some("staging"));
        let names: Vec<&str> = file.environments.keys().map(String::as_str).collect();
        assert_eq!(names, ["production", "staging", "test"]);

        let prod = &file.environments["production"];
        assert_eq!(prod.host.as_deref(), Some("db.internal"));
        assert_eq!(prod.port, Some(5432));
        assert_eq!(prod.database.as_deref(), Some("saltcorn"));
        assert!(prod.url.is_none());

        assert_eq!(
            file.environments["staging"].url.as_deref(),
            Some("postgres://sc:pw@staging:5432/sc")
        );
        assert_eq!(
            file.environments["test"].database.as_deref(),
            Some("saltcorn_test")
        );
    }

    #[test]
    fn the_production_environment_is_marked_by_name_or_by_key() {
        let file = parse(
            "[environments.production]\nhost = \"db\"\n\
             [environments.live]\nhost = \"db\"\nproduction = true\n\
             [environments.staging]\nhost = \"db\"\n\
             [environments.demo]\nhost = \"db\"\n",
        )
        .expect("parses");
        let prod = |name: &str| file.environments[name].is_production(name);
        assert!(prod("production"));
        assert!(prod("live"));
        assert!(!prod("staging"));
        // And `production = false` unmarks the one named production.
        let file = parse("[environments.production]\nhost = \"db\"\nproduction = false\n")
            .expect("parses");
        assert!(!file.environments["production"].is_production("production"));
    }

    #[test]
    fn an_environment_may_name_a_sqlite_file() {
        let file = ConfigFile::parse(
            "[environments.laptop]\nsqlite = \"/home/me/app.sqlite\"\n",
            Path::new("test.toml"),
        )
        .expect("parses");
        let section = file
            .environment("laptop", Path::new("test.toml"))
            .expect("a section naming one database is fine");
        assert_eq!(section.sqlite.as_deref(), Some("/home/me/app.sqlite"));
        assert!(section.url.is_none() && section.host.is_none());
    }

    /// Two databases in one section is the accident this file exists to
    /// prevent, so it is an error and it names the keys that clash.
    #[test]
    fn an_environment_naming_a_file_and_a_server_is_refused() {
        let file = ConfigFile::parse(
            "[environments.production]\nsqlite = \"/a.sqlite\"\nhost = \"db\"\ndatabase = \"x\"\n",
            Path::new("test.toml"),
        )
        .expect("it parses; it is the reading that refuses it");
        let error = file
            .environment("production", Path::new("test.toml"))
            .expect_err("one environment is one database");
        let text = format!("{error}");
        assert!(text.contains("SQLite"), "{text}");
        assert!(text.contains("host") && text.contains("database"), "{text}");
    }

    /// The HTTPS port is a property of the host, so it lives here and not in
    /// the database; absent is the default (443), not an error.
    #[test]
    fn an_environment_may_pin_the_tls_settings() {
        let file = parse(
            "[environments.production]\nssl_mode = \"letsencrypt\"\n\
             acme_contact_email = \"ops@example.com\"\n\
             acme_directory_url = \"https://acme.example/dir\"\n\
             redirect_http_to_https = false\n\
             ssl_extra_domains = [\"www.example.com\"]\n",
        )
        .expect("parses");
        let env = &file.environments["production"];
        assert_eq!(env.ssl_mode.as_deref(), Some("letsencrypt"));
        assert_eq!(env.acme_contact_email.as_deref(), Some("ops@example.com"));
        assert_eq!(
            env.acme_directory_url.as_deref(),
            Some("https://acme.example/dir")
        );
        assert_eq!(env.redirect_http_to_https, Some(false));
        assert_eq!(
            env.ssl_extra_domains.as_deref(),
            Some(&["www.example.com".to_owned()][..])
        );
        // The certificate itself is not a host key: a pasted PEM belongs to the
        // settings screen, and a typo near these keys must still be refused.
        assert!(parse("[environments.production]\nssl_certificate = \"x\"\n").is_err());
    }

    #[test]
    fn an_environment_may_name_its_https_port() {
        let file = parse("[environments.production]\ndatabase = \"a\"\nhttps_port = 8443\n")
            .expect("parse");
        assert_eq!(file.environments["production"].https_port, Some(8443));
        let file = parse("[environments.production]\ndatabase = \"a\"\n").expect("parse");
        assert_eq!(file.environments["production"].https_port, None);
        assert!(parse("[environments.production]\nhttps_port = 70000\n").is_err());
    }

    #[test]
    fn an_environment_may_name_its_public_https_port() {
        let file = parse(
            "[environments.production]\ndatabase = \"a\"\nhttps_port = 8443\npublic_https_port = 443\n",
        )
        .expect("parse");
        let env = &file.environments["production"];
        assert_eq!(
            (env.https_port, env.public_https_port),
            (Some(8443), Some(443))
        );
        let file = parse("[environments.production]\ndatabase = \"a\"\n").expect("parse");
        assert_eq!(file.environments["production"].public_https_port, None);
        assert!(parse("[environments.production]\npublic_https_port = 70000\n").is_err());
    }

    #[test]
    fn an_environment_may_list_insecure_tls_hosts() {
        let file = parse(
            "[environments.production]\ndatabase = \"a\"\n\
             insecure_tls_hosts = [\"*.camdata.de\", \"10.0.0.0/8\"]\n",
        )
        .expect("parse");
        assert_eq!(
            file.environments["production"].insecure_tls_hosts,
            ["*.camdata.de", "10.0.0.0/8"]
        );
        let file = parse("[environments.production]\ndatabase = \"a\"\n").expect("parse");
        assert!(
            file.environments["production"]
                .insecure_tls_hosts
                .is_empty()
        );
    }

    #[test]
    fn an_environment_may_trust_proxies() {
        let file = parse(
            "[environments.production]\ndatabase = \"a\"\ntrusted_proxies = [\"127.0.0.1\", \"10.0.0.0/8\"]\nproxy_protocol = \"required\"\n",
        )
        .expect("parse");
        let prod = &file.environments["production"];
        assert_eq!(
            prod.trusted_proxies.as_deref(),
            Some(&["127.0.0.1".to_owned(), "10.0.0.0/8".to_owned()][..])
        );
        assert_eq!(prod.proxy_protocol.as_deref(), Some("required"));
    }

    #[test]
    fn an_environment_may_choose_its_bus() {
        let file =
            parse("[environments.production]\ndatabase = \"a\"\nbus = \"poll\"\n").expect("parse");
        assert_eq!(file.environments["production"].bus.as_deref(), Some("poll"));
    }

    #[test]
    fn an_environment_may_name_its_session_runner() {
        let file = parse(
            "[environments.production]\ndatabase = \"a\"\nrunner = \"/run/feldspar/runner.sock\"\n",
        )
        .expect("parse");
        assert_eq!(
            file.environments["production"].runner.as_deref(),
            Some("/run/feldspar/runner.sock")
        );
    }

    #[test]
    fn an_environment_may_name_its_browser() {
        let file = parse(
            "[environments.production]\ndatabase = \"a\"\nbrowser = \"/usr/bin/chromium\"\nbrowser_sandbox = false\n",
        )
        .expect("parse");
        let prod = &file.environments["production"];
        assert_eq!(prod.browser.as_deref(), Some("/usr/bin/chromium"));
        assert_eq!(prod.browser_sandbox, Some(false));
        assert!(file.environments["production"].url.is_none());
    }

    /// A host's CmdStan and its Stan ceilings may live in the file (Stan TODO
    /// §20), and come back as the `serve` flags they mirror.
    #[test]
    fn an_environment_may_carry_the_stan_settings() {
        let file = parse(
            r#"
[environments.production]
database = "a"
cmdstan = "/opt/cmdstan-2.40.0"
stan_cache_dir = "/var/cache/feldspar/stan"
stan_max_processes = 6
stan_max_draws_bytes = 5000000000
stan_summary_max_elements = 0
"#,
        )
        .expect("parse");
        let prod = &file.environments["production"];
        let flags = prod.stan_flags();
        let flags: Vec<(&str, &str)> = flags.iter().map(|(f, v)| (*f, v.as_str())).collect();
        assert_eq!(
            flags,
            [
                ("--cmdstan", "/opt/cmdstan-2.40.0"),
                ("--stan-cache-dir", "/var/cache/feldspar/stan"),
                ("--stan-max-processes", "6"),
                ("--stan-max-draws-bytes", "5000000000"),
                ("--stan-summary-max-elements", "0"),
            ]
        );
        assert!(Environment::default().stan_flags().is_empty());
        // A misspelling is refused like any other key.
        assert!(parse("[environments.production]\nstan_max_proceses = 2\n").is_err());
        // A count is a number, not a string.
        assert!(parse("[environments.production]\nstan_max_processes = \"2\"\n").is_err());
    }

    /// The upload ceiling may live in the file, as a number or with a suffix.
    #[test]
    fn an_environment_may_carry_the_upload_ceiling() {
        let file = parse(
            "[environments.a]\nmax_upload_bytes = \"50G\"\n\
             [environments.b]\nmax_upload_bytes = 1048576\n",
        )
        .expect("parse");
        let size = |name: &str| {
            file.environments[name]
                .max_upload_bytes
                .as_ref()
                .map(ByteSize::as_flag_value)
        };
        assert_eq!(size("a").as_deref(), Some("50G"));
        assert_eq!(size("b").as_deref(), Some("1048576"));
        assert!(Environment::default().max_upload_bytes.is_none());
        assert!(parse("[environments.a]\nmax_upload_byte = 1\n").is_err());
    }

    /// An operator-supplied LLM provider, with models whose settings are left
    /// open here and checked by `sc-llm` when the server reads them.
    #[test]
    fn an_environment_may_supply_an_llm_provider() {
        let file = parse(
            r#"
[environments.production]
database = "a"

[environments.production.llm_provider]
name = "hosted"
backend = "anthropic"
api_key = "sk-ant-x"
default_model = "claude-sonnet-5"

[[environments.production.llm_provider.models]]
name = "claude-sonnet-5"
price_input = 3.0
context_window = 200000

[[environments.production.llm_provider.models]]
name = "claude-haiku-4-5"
"#,
        )
        .expect("parse");
        let provider = file.environments["production"]
            .llm_provider
            .as_ref()
            .expect("the section is read");
        assert_eq!(provider.name, "hosted");
        assert_eq!(provider.backend, "anthropic");
        assert_eq!(
            provider.api_key.as_ref().map(|k| k.expose().as_str()),
            Some("sk-ant-x")
        );
        assert!(provider.base_url.is_none());
        assert_eq!(provider.models.len(), 2);
        assert_eq!(
            provider.models[0].settings.get("price_input"),
            Some(&toml::Value::Float(3.0))
        );
        assert_eq!(
            provider.models[0].settings.get("context_window"),
            Some(&toml::Value::Integer(200_000))
        );
        assert!(provider.models[1].settings.is_empty());
        assert_eq!(
            provider.default_model_name().expect("named"),
            "claude-sonnet-5"
        );
        // A provider-level typo is refused like any other key.
        assert!(
            parse("[environments.p.llm_provider]\nname = \"x\"\nbackend = \"anthropic\"\napi_kye = \"k\"\n")
                .is_err()
        );
    }

    /// Which model is the default, and when that cannot be told.
    #[test]
    fn an_llm_providers_default_model_must_be_clear() {
        let provider = |extra: &str| {
            let file = parse(&format!(
                "[environments.p.llm_provider]\nname = \"x\"\nbackend = \"openai_chat\"\n{extra}"
            ))
            .expect("parse");
            file.environments["p"]
                .llm_provider
                .clone()
                .expect("section")
        };
        // Named, with no list: the one model.
        let p = provider("default_model = \"m\"\n");
        assert_eq!(p.default_model_name().expect("named"), "m");
        // Not named, one listed: that one.
        let p = provider("[[environments.p.llm_provider.models]]\nname = \"only\"\n");
        assert_eq!(p.default_model_name().expect("the only one"), "only");
        // Not named, none listed or two listed: an error.
        assert!(provider("").default_model_name().is_err());
        let p = provider(
            "[[environments.p.llm_provider.models]]\nname = \"a\"\n\
             [[environments.p.llm_provider.models]]\nname = \"b\"\n",
        );
        assert!(p.default_model_name().is_err());
        // Named, but not among the listed: a typo, not a wish.
        let p = provider(
            "default_model = \"c\"\n[[environments.p.llm_provider.models]]\nname = \"a\"\n",
        );
        let err = p.default_model_name().expect_err("not listed");
        assert!(err.to_string().contains("`c`"), "{err}");
    }

    #[test]
    fn the_test_environment_may_name_a_template_database() {
        let file = parse(SAMPLE).expect("parse");
        assert_eq!(
            file.environments["test"].test_template.as_deref(),
            Some("saltcorn_template"),
            "the harness reads this key; it must survive the round trip"
        );
        assert!(
            file.environments["production"].test_template.is_none(),
            "an environment that does not name one leaves it unset"
        );
    }

    #[test]
    fn a_fourth_environment_needs_no_code_change() {
        let file = parse(
            r#"
[environments.production]
database = "a"

[environments.qa-eu]
database = "b"
"#,
        )
        .expect("parse");
        assert_eq!(file.environments["qa-eu"].database.as_deref(), Some("b"));
    }

    #[test]
    fn a_misspelled_key_is_an_error_not_a_shrug() {
        let err = parse(
            r#"
[environments.production]
databse = "typo"
"#,
        )
        .expect_err("unknown key must be rejected");
        assert!(
            err.to_string().contains("databse"),
            "the error should name the offending key: {err}"
        );
    }

    #[test]
    fn malformed_toml_is_an_error() {
        assert!(parse("[environments.production").is_err());
    }

    #[test]
    fn a_non_numeric_port_is_an_error() {
        assert!(
            parse(
                r#"
[environments.production]
port = "5432"
"#
            )
            .is_err()
        );
    }

    #[test]
    fn selecting_an_undefined_environment_lists_the_defined_ones() {
        let file = parse(SAMPLE).expect("parse");
        let err = file
            .environment("prod", Path::new("/etc/feldspar/feldspar.toml"))
            .expect_err("unknown environment");
        let msg = err.to_string();
        assert!(msg.contains("prod"), "{msg}");
        assert!(msg.contains("production, staging, test"), "{msg}");
    }

    #[test]
    fn an_empty_section_is_empty() {
        assert!(Environment::default().is_empty());
        assert!(
            !Environment {
                database: Some("x".to_owned()),
                ..Environment::default()
            }
            .is_empty()
        );
    }

    #[test]
    fn load_returns_none_for_a_missing_file() {
        let missing = std::env::temp_dir().join("sc-no-such-config-9f3a2b.toml");
        assert_eq!(ConfigFile::load(&missing).expect("load"), None);
    }

    #[test]
    fn search_paths_are_platform_appropriate() {
        // Whatever the platform, the file is looked for under an app directory
        // named `feldspar` and is called `feldspar.toml`.
        for path in search_paths() {
            assert!(
                path.ends_with(Path::new(APP_DIR).join(FILE_NAME)),
                "{path:?}"
            );
        }
    }

    /// Which modes are worth a word on stderr.
    ///
    /// `feldspar setup` writes the file `root:feldspar 0640` on purpose —
    /// the server reads its configuration and never writes it, so root keeps
    /// ownership and a compromised server cannot rewrite what the next restart
    /// connects to. Warning about that would be telling the operator to undo the
    /// hardened layout, so the group bit counts only when the group is somebody
    /// else's.
    #[cfg(unix)]
    #[test]
    fn a_group_readable_config_is_only_a_problem_when_the_group_is_someone_else() {
        // The `feldspar setup` layout: root:feldspar 0640, read as feldspar.
        assert!(!reachable_by_others(0o640, 42, 42));
        // The same mode, but the group is not the server's.
        assert!(reachable_by_others(0o640, 43, 42));
        // Tight enough either way.
        assert!(!reachable_by_others(0o600, 43, 42));
        // Anyone at all, however the groups fall.
        assert!(reachable_by_others(0o644, 42, 42));
        assert!(reachable_by_others(0o604, 42, 42));
        // Write, not just read: a group that can rewrite the file picks the
        // database the next restart connects to.
        assert!(reachable_by_others(0o620, 43, 42));
        assert!(!reachable_by_others(0o660, 42, 42));
    }
}
