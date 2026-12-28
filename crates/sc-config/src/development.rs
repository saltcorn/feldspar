//! The Development settings: how much this server says, whether it prints the
//! SQL it runs, and whether an external coding agent may administer it.
//!
//! Switches an admin ticks while they are working on something, and unticks
//! afterwards. They are settings rather than command-line flags for the reason
//! the certificate is (§13.5): the moment you want the SQL is the moment the
//! server is already running and doing the thing you cannot explain, and
//! restarting it with a flag is how you lose the state that was interesting.
//!
//! All of them take effect **immediately** on save. Nothing here is read once at
//! startup and cached: the two logging switches live in [`sc_log`] as
//! process-wide atomics, [`DevelopmentSettings::apply`] stores them, and the next
//! statement or the next request reads them. That is the whole reason those two
//! are globals rather than values threaded through the call graph — the Postgres
//! driver is four layers below the settings store and must not know it exists.
//! The two MCP switches are *not* globals and deliberately so ([`McpSettings`]):
//! one route reads them, and it can read them where it is.
//!
//! What each verbosity means is [`sc_log::Verbosity`]'s to say; this module
//! declares the keys, reads them back, and hands them over.

use sc_catalog::Catalog;
use sc_error::Result;
use sc_log::Verbosity;
use sc_types::{Attrs, BasicType, FormField};
use serde_json::Value as Json;

use crate::defs::{ConfigDef, ConfigSection};

/// Whether every statement sent to the database is echoed to stdout.
pub const LOG_SQL: &str = "log_sql";
/// Whether that echo prints the values bound to each statement, rather than
/// only how many there are (TODO-security-monitoring SM0.2).
pub const LOG_SQL_VALUES: &str = "log_sql_values";
/// When SQL logging was last turned on, in Unix seconds: internal, written by
/// the store whenever `log_sql` is set to true (see [`log_sql_stamp`]).
pub const LOG_SQL_SINCE: &str = "log_sql_since";
/// How long SQL logging stays on after it is turned on: an hour.
pub const LOG_SQL_LIFETIME_SECS: i64 = 3600;
/// How much this server says: one of [`Verbosity`]'s spellings.
pub const LOG_VERBOSITY: &str = "log_verbosity";
/// Whether `POST /mcp` — the administration MCP server of §13.6 — is served at
/// all.
pub const MCP_ENABLED: &str = "mcp_enabled";
/// Whether that route refuses a peer that is not on this machine.
pub const MCP_LOOPBACK_ONLY: &str = "mcp_loopback_only";
/// Whether the file-store IDE may open a terminal running Claude Code on this
/// server (§12.1, "Claude Code in a terminal tab").
pub const IDE_TERMINAL_ENABLED: &str = "ide_terminal_enabled";
/// Where the Claude Code executable that terminal runs is: an absolute path, or
/// nothing to look for it (`PATH`, then the usual install locations).
pub const CLAUDE_CODE_PATH: &str = "claude_code_path";
/// Whether an IDE save that installs dependencies runs the packages' install
/// scripts (TODO-type-hardening H4.4). Off: a save installs with
/// `--ignore-scripts`, and the next Build runs them.
pub const INSTALL_SCRIPTS_ON_SAVE: &str = "install_scripts_on_save";
/// The subdomain of the base domain the admin UI is served on. Empty serves it
/// on the base domain itself.
pub const ADMIN_SUBDOMAIN: &str = "admin_subdomain";
/// How many days of the LLM usage log (`_fd_llm_usage`, TODO LU1.5) are
/// kept; 0 keeps every row.
pub const LLM_USAGE_RETENTION_DAYS: &str = "llm_usage_retention_days";
/// [`LLM_USAGE_RETENTION_DAYS`] when it is not set: a year.
pub const DEFAULT_LLM_USAGE_RETENTION_DAYS: i64 = 365;
/// The instance switch for access records (§14.13): off, nothing is recorded
/// whatever the tables say. On by default, so a table an admin switches on
/// records; no table records until one is.
pub const ACCESS_RECORDS_ENABLED: &str = "access_records_enabled";
/// How many days access records are kept when a table does not say; 0 keeps
/// them forever.
pub const ACCESS_RECORDS_RETENTION_DAYS: &str = "access_records_retention_days";
/// [`ACCESS_RECORDS_RETENTION_DAYS`] when it is not set.
pub const DEFAULT_ACCESS_RECORDS_RETENTION_DAYS: i64 = 90;
/// The subdomain an application gives to be served on the base domain itself,
/// which it may do only once the admin UI has moved to [`ADMIN_SUBDOMAIN`].
pub const ROOT_SUBDOMAIN: &str = "@";

/// The development settings, as one section of the settings screen.
pub fn development_section() -> ConfigSection {
    ConfigSection {
        name: "development",
        label: "Development",
        description: "Settings for logging, MCP server availability, the IDE's Claude Code \
                      terminal, where the admin UI is served and how long LLM usage is kept",
        // This instance's own: never in the installation's structure (§3.4).
        portable: false,
        fields: vec![
            // First: it decides where this very screen is served.
            // Live, like the rest of this section: saving it moves the admin UI
            // (and orders the new name's certificate) without a restart.
            ConfigDef::help(
                FormField::new(ADMIN_SUBDOMAIN, BasicType::Text).label("Admin subdomain"),
                "Serve the admin UI on this subdomain (admin → admin.example.com). An \
                 application can then use the base domain with subdomain @. Empty: admin UI on \
                 the base domain.",
            )
            // Applied, not saved as typed: a save moves the admin UI, and
            // `a`, `ad`, `adm` are three moves nobody asked for.
            .applied(),
            ConfigDef::help(
                FormField::new(LOG_SQL, BasicType::Bool)
                    .label("Log SQL")
                    .default_value(false),
                "Print executed SQL to stdout, without the values bound to it. Switches \
                 itself off an hour after it is turned on.",
            ),
            ConfigDef::help(
                FormField::new(LOG_SQL_VALUES, BasicType::Bool)
                    .label("Log SQL values")
                    .default_value(false)
                    .show_if(LOG_SQL, vec![Json::Bool(true)]),
                "Warning: also print the values sent with each statement. They include \
                 password hashes, session tokens and your users' personal data, and the log \
                 keeps them.",
            ),
            ConfigDef::help(
                FormField::new(LOG_VERBOSITY, BasicType::Text)
                    .label("Log verbosity")
                    .labelled_options(
                        Verbosity::ALL.map(|level| (level.as_str(), verbosity_label(level))),
                    )
                    .default_value(sc_log::DEFAULT_VERBOSITY.as_str()),
                "How much is printed to stderr.",
            ),
            // §13.6. Off by default, and off means *absent*: the route answers
            // 404 and never reads the token table, so a disabled feature is not
            // distinguishable from one this build does not have.
            ConfigDef::help(
                FormField::new(MCP_ENABLED, BasicType::Bool)
                    .label("Administration MCP server")
                    .default_value(false),
                "Serve POST /mcp, so external coding agents with an API token can read and \
                 change schema, triggers and applications. Tokens below.",
            ),
            // Only a question while the server is on.
            ConfigDef::help(
                FormField::new(MCP_LOOPBACK_ONLY, BasicType::Bool)
                    .label("MCP from this machine only")
                    .default_value(true)
                    .show_if(MCP_ENABLED, vec![Json::Bool(true)]),
                "Refuse an MCP request whose peer is not on this machine.",
            ),
            // §12.1. Off by default for the reason `mcp_enabled` is: a terminal
            // runs any command as the server's operating-system user, which is
            // an operator's decision rather than a side effect of opening the IDE.
            ConfigDef::help(
                FormField::new(IDE_TERMINAL_ENABLED, BasicType::Bool)
                    .label("Claude Code in the IDE")
                    .default_value(false),
                "Let admins open Claude Code in the file-store IDE. It runs on this server as \
                 the server's OS user and can run any command that user can. Local-disk stores \
                 only.",
            ),
            // Only a question while the terminal is on, and only for an install
            // the lookup does not find: a server started by a service manager
            // gets a short `PATH` that a `claude` in a home directory is not on.
            ConfigDef::help(
                FormField::new(CLAUDE_CODE_PATH, BasicType::Text)
                    .label("Claude Code executable")
                    .show_if(IDE_TERMINAL_ENABLED, vec![Json::Bool(true)]),
                "Path to the claude program. Empty: search PATH and the usual install locations. \
                 --claude-cli overrides this.",
            ),
            // Off by default (security review 2026-11, C3): every dependency's
            // `postinstall` is code from the registry, and saving a file is not
            // a decision to run it as the server's user.
            ConfigDef::help(
                FormField::new(INSTALL_SCRIPTS_ON_SAVE, BasicType::Bool)
                    .label("Run install scripts on save")
                    .default_value(false),
                "When a save in the IDE installs dependencies (the first save, or one that \
                 changed package.json), run the packages' install scripts too. Off, the save \
                 installs with --ignore-scripts and the next Build installs with them.",
            ),
            // Read by the hourly cleanup, so a change applies within the hour.
            ConfigDef::help(
                FormField::new(LLM_USAGE_RETENTION_DAYS, BasicType::Int)
                    .label("Keep LLM usage for (days)")
                    .default_value(DEFAULT_LLM_USAGE_RETENTION_DAYS),
                "How long the record of every LLM call (its tokens, cost and who made it) is \
                 kept. 0 keeps it forever.",
            ),
            // Pushed to the recorder on save; tables switch themselves on.
            ConfigDef::help(
                FormField::new(ACCESS_RECORDS_ENABLED, BasicType::Bool)
                    .label("Access records")
                    .default_value(true),
                "Record which account read which row, for the tables whose settings ask for it \
                 (none do until an admin turns it on for one). Off stops all recording.",
            ),
            // Read by the hourly cleanup, so a change applies within the hour.
            ConfigDef::help(
                FormField::new(ACCESS_RECORDS_RETENTION_DAYS, BasicType::Int)
                    .label("Keep access records for (days)")
                    .default_value(DEFAULT_ACCESS_RECORDS_RETENTION_DAYS)
                    .show_if(ACCESS_RECORDS_ENABLED, vec![Json::Bool(true)]),
                "How long a record of who read a row is kept, unless the table's settings say \
                 otherwise. 0 keeps them forever.",
            ),
        ],
    }
}

/// What a verbosity is shown as in the Log verbosity select: the value, and
/// what it prints.
fn verbosity_label(level: Verbosity) -> &'static str {
    match level {
        Verbosity::Error => "error: failures only",
        Verbosity::Warning => "warning: also what is about to fail",
        Verbosity::Info => "info: also every server request",
        Verbosity::Verbose => "verbose: also a request and a model call as they start",
        Verbosity::Trace => "trace: also full LLM requests and responses",
    }
}

/// The development settings as the process acts on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevelopmentSettings {
    /// Whether SQL is echoed to stdout.
    pub log_sql: bool,
    /// Whether the echo prints bound values.
    pub log_sql_values: bool,
    /// When SQL logging was turned on (Unix seconds), if the store recorded it.
    pub log_sql_since: Option<i64>,
    /// How much is printed to stderr.
    pub verbosity: Verbosity,
}

impl Default for DevelopmentSettings {
    fn default() -> Self {
        DevelopmentSettings {
            log_sql: false,
            log_sql_values: false,
            log_sql_since: None,
            verbosity: sc_log::DEFAULT_VERBOSITY,
        }
    }
}

impl DevelopmentSettings {
    /// Make these settings the ones this process runs under.
    ///
    /// Idempotent, and the only way the switches move: everything that changes
    /// them — the boot path, a save in the admin UI — comes through here, so
    /// there is one place where "the stored setting" becomes "what the process
    /// does".
    pub fn apply(self) {
        self.apply_at(unix_now());
    }

    /// [`apply`](Self::apply), at a given time.
    pub fn apply_at(self, now: i64) {
        sc_log::set_log_sql_window(
            self.log_sql,
            self.log_sql_values,
            Some(log_sql_until(self.log_sql_since, now)),
        );
        sc_log::set_verbosity(self.verbosity);
    }

    /// Whether SQL logging is in effect at `now`: on, and within its hour.
    pub fn log_sql_active_at(&self, now: i64) -> bool {
        self.log_sql && now < log_sql_until(self.log_sql_since, now)
    }
}

/// When SQL logging turned on at `since` switches itself off.
///
/// With no recorded time — a setting stored before the time was, or written by
/// hand — the hour counts from `now`, which at boot is the start: an upgrade
/// does not leave SQL logging on for ever, nor switch it off without warning.
pub fn log_sql_until(since: Option<i64>, now: i64) -> i64 {
    since.unwrap_or(now).saturating_add(LOG_SQL_LIFETIME_SECS)
}

/// The value to store as [`LOG_SQL_SINCE`] when a write sets `log_sql` to
/// `turning_on`, given what is stored: `Some` for a new start time.
///
/// A write that turns logging on starts the hour, unless logging is already on
/// and within its hour, which a save of the same section with the box still
/// ticked must not extend. A write that turns it off clears nothing: the time
/// is only read while it is on.
pub fn log_sql_stamp(
    turning_on: bool,
    stored_on: bool,
    stored_since: Option<i64>,
    now: i64,
) -> Option<i64> {
    if !turning_on {
        return None;
    }
    let running =
        stored_on && stored_since.is_some_and(|since| now < log_sql_until(Some(since), now));
    (!running).then_some(now)
}

/// The current time in Unix seconds.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Read the development settings out of a settings bag (stored values over
/// declared defaults).
pub fn development_settings_from(config: &Attrs) -> Result<DevelopmentSettings> {
    let defaults = DevelopmentSettings::default();
    Ok(DevelopmentSettings {
        log_sql: match config.get(LOG_SQL) {
            Some(Json::Bool(b)) => *b,
            _ => defaults.log_sql,
        },
        log_sql_values: matches!(config.get(LOG_SQL_VALUES), Some(Json::Bool(true))),
        log_sql_since: config.get(LOG_SQL_SINCE).and_then(Json::as_i64),
        verbosity: match config.get(LOG_VERBOSITY) {
            // An unrecognised level is an error rather than a silent fallback,
            // for the reason an unrecognised `ssl_mode` is: a server that says
            // less than the admin asked it to, without saying so, is a server
            // whose logs cannot be trusted to be complete.
            Some(Json::String(s)) => Verbosity::parse(s)?,
            _ => defaults.verbosity,
        },
    })
}

/// Read the development settings out of `_fd_config`.
pub async fn development_settings(catalog: &Catalog) -> Result<DevelopmentSettings> {
    let mut config = crate::store::all_config(catalog).await?;
    // The start time is an internal key, which `all_config` (the form's keys)
    // leaves out; without it the hour would start again at every boot.
    if let Some(since) = crate::store::stored_config(catalog, LOG_SQL_SINCE).await? {
        config.insert(LOG_SQL_SINCE.to_owned(), since);
    }
    development_settings_from(&config)
}

/// Whether the administration MCP server is served, and to whom (§13.6).
///
/// Deliberately **not** part of [`DevelopmentSettings`], which is the pair of
/// switches a process *applies* to itself: these two are read where they are
/// enforced, by the one route that enforces them, on the request that asks.
/// There is nothing to cache in a global and nothing to apply at boot — a route
/// that read a copy taken at startup would be a switch that needs a restart,
/// which is the thing this section exists not to need.
///
/// The cost is two values read out of `_fd_config` per MCP request. A request
/// here is an agent's tool call rather than a page load, and the alternative — a
/// cached copy invalidated on save — is a second thing to keep in step for a
/// query that is already smaller than the work the call is about to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpSettings {
    /// Whether `POST /mcp` exists at all. Off means `404`.
    pub enabled: bool,
    /// Whether a peer that is not on this machine is refused.
    pub loopback_only: bool,
}

impl Default for McpSettings {
    /// Off, and local-only when it is turned on — the two defaults of §13.6, in
    /// the one place either of them is written down for the reader rather than
    /// for the form.
    fn default() -> Self {
        McpSettings {
            enabled: false,
            loopback_only: true,
        }
    }
}

/// Read the MCP settings out of a settings bag (stored values over declared
/// defaults).
///
/// A value that is not a boolean reads as the default rather than as an error,
/// which is the opposite of [`development_settings_from`]'s treatment of an
/// unrecognised verbosity — and for the same underlying rule: fall back to the
/// *safer* answer. A junk verbosity would mean saying less than was asked, so it
/// is refused; a junk `mcp_enabled` means an administrative surface nobody
/// deliberately opened, so it stays shut.
pub fn mcp_settings_from(config: &Attrs) -> McpSettings {
    let defaults = McpSettings::default();
    let flag = |key: &str, default: bool| match config.get(key) {
        Some(Json::Bool(b)) => *b,
        _ => default,
    };
    McpSettings {
        enabled: flag(MCP_ENABLED, defaults.enabled),
        loopback_only: flag(MCP_LOOPBACK_ONLY, defaults.loopback_only),
    }
}

/// Read the MCP settings out of `_fd_config`.
pub async fn mcp_settings(catalog: &Catalog) -> Result<McpSettings> {
    Ok(mcp_settings_from(&crate::store::all_config(catalog).await?))
}

/// Whether the IDE may open a Claude Code terminal, out of a settings bag.
///
/// Read per request by the one route that enforces it, as [`McpSettings`] is,
/// so turning it on or off is a save rather than a restart. A value that is not
/// a boolean reads as off, for `mcp_settings_from`'s reason: a malformed row
/// must not be a way to open a shell.
pub fn ide_terminal_enabled_from(config: &Attrs) -> bool {
    matches!(config.get(IDE_TERMINAL_ENABLED), Some(Json::Bool(true)))
}

/// Whether the IDE may open a Claude Code terminal, out of `_fd_config`.
pub async fn ide_terminal_enabled(catalog: &Catalog) -> Result<bool> {
    Ok(ide_terminal_enabled_from(
        &crate::store::all_config(catalog).await?,
    ))
}

/// The Claude Code executable the settings name, out of a settings bag: `None`
/// when they name none and it is looked for instead.
pub fn claude_code_path_from(config: &Attrs) -> Option<std::path::PathBuf> {
    match config.get(CLAUDE_CODE_PATH) {
        Some(Json::String(raw)) if !raw.trim().is_empty() => {
            Some(std::path::PathBuf::from(raw.trim()))
        }
        _ => None,
    }
}

/// The Claude Code executable the settings name, out of `_fd_config`.
pub async fn claude_code_path(catalog: &Catalog) -> Result<Option<std::path::PathBuf>> {
    Ok(claude_code_path_from(
        &crate::store::all_config(catalog).await?,
    ))
}

/// Whether an IDE save's install runs the packages' install scripts, out of a
/// settings bag. Anything but `true` reads as off.
pub fn install_scripts_on_save_from(config: &Attrs) -> bool {
    matches!(config.get(INSTALL_SCRIPTS_ON_SAVE), Some(Json::Bool(true)))
}

/// [`install_scripts_on_save_from`], out of `_fd_config`.
pub async fn install_scripts_on_save(catalog: &Catalog) -> Result<bool> {
    Ok(install_scripts_on_save_from(
        &crate::store::all_config(catalog).await?,
    ))
}

/// Check a typed Claude Code executable: empty is `None`; anything else must be
/// an absolute path to an executable file on this server.
///
/// Absolute, because a bare name would be a `PATH` lookup, which is what an
/// empty box already does; existing and executable, because this is checked
/// where the admin can see which box they typed it into, rather than as a
/// greyed-out link later.
pub fn check_claude_code_path(raw: &str) -> Result<Option<String>> {
    let path = raw.trim();
    if path.is_empty() {
        return Ok(None);
    }
    let invalid = |why: &str| {
        Err(sc_error::Error::invalid(format!(
            "`{CLAUDE_CODE_PATH}` `{path}` {why}"
        )))
    };
    if !std::path::Path::new(path).is_absolute() {
        return invalid("is not a full path; give one that starts with /");
    }
    match std::fs::metadata(path) {
        Err(_) => invalid("does not exist on this server"),
        Ok(meta) if !meta.is_file() => invalid("is not a file"),
        Ok(meta) if !executable(&meta) => invalid("is not executable"),
        Ok(_) => Ok(Some(path.to_owned())),
    }
}

/// Whether a file may be run: any execute bit, on Unix.
fn executable(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// Read the admin subdomain out of a settings bag: `None` when the admin UI is
/// served on the base domain itself.
///
/// A value that is not one DNS label is refused rather than ignored, because
/// this is a host name the server is about to answer on and order a
/// certificate for. Lower-cased, since a host name is.
pub fn admin_subdomain_from(config: &Attrs) -> Result<Option<String>> {
    match config.get(ADMIN_SUBDOMAIN) {
        Some(Json::String(raw)) => check_admin_subdomain(raw),
        _ => Ok(None),
    }
}

/// Read the admin subdomain out of `_fd_config`.
pub async fn admin_subdomain(catalog: &Catalog) -> Result<Option<String>> {
    admin_subdomain_from(&crate::store::all_config(catalog).await?)
}

/// Check a typed admin subdomain: empty is `None`, anything else must be one
/// DNS label — letters, digits and inner hyphens.
///
/// Two spellings that *are* labels are refused as well, for what the router
/// reads into them: `@` is the base domain itself, which is where the admin UI
/// is when this is empty, and a label holding `--` is a coding run's preview
/// (`<label>--<subdomain>`).
pub fn check_admin_subdomain(raw: &str) -> Result<Option<String>> {
    let name = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if name.is_empty() {
        return Ok(None);
    }
    let invalid = |why: &str| {
        Err(sc_error::Error::invalid(format!(
            "`{ADMIN_SUBDOMAIN}` `{name}` {why}"
        )))
    };
    if name == ROOT_SUBDOMAIN {
        return invalid(
            "is the base domain itself; leave the box empty to serve the admin UI there",
        );
    }
    if name.contains('.') {
        return invalid("must be a single label such as `admin`, not a domain name");
    }
    if name.len() > 63
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return invalid(
            "is not a subdomain: use letters, digits and hyphens, not starting or ending with \
             a hyphen",
        );
    }
    if name.contains("--") {
        return invalid("contains `--`, which is how a coding run's preview is addressed");
    }
    Ok(Some(name))
}

/// Read the stored development settings and make them this process's own — the
/// one call the boot path makes.
/// Whether the instance records access at all ([`ACCESS_RECORDS_ENABLED`]):
/// on when unset, or when there is no settings table yet.
pub async fn access_records_on(catalog: &Catalog) -> Result<bool> {
    if catalog.get(crate::CONFIG_TABLE)?.is_none() {
        return Ok(true);
    }
    Ok(crate::config_value(catalog, ACCESS_RECORDS_ENABLED)
        .await?
        .as_bool()
        .unwrap_or(true))
}

/// How many days access records are kept when a table does not say: the
/// [`ACCESS_RECORDS_RETENTION_DAYS`] setting, its default when unset, `None`
/// for 0 (forever).
pub async fn access_records_retention_days(catalog: &Catalog) -> Result<Option<u64>> {
    let days = if catalog.get(crate::CONFIG_TABLE)?.is_some() {
        crate::config_value(catalog, ACCESS_RECORDS_RETENTION_DAYS)
            .await?
            .as_i64()
            .unwrap_or(DEFAULT_ACCESS_RECORDS_RETENTION_DAYS)
    } else {
        DEFAULT_ACCESS_RECORDS_RETENTION_DAYS
    };
    Ok(u64::try_from(days).ok().filter(|d| *d > 0))
}

pub async fn apply_development_settings(catalog: &Catalog) -> Result<DevelopmentSettings> {
    let settings = development_settings(catalog).await?;
    settings.apply();
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attrs(pairs: &[(&str, Json)]) -> Attrs {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    /// An installation nobody has been debugging prints failures and no SQL.
    #[test]
    fn an_empty_configuration_is_quiet() {
        let settings = development_settings_from(&Attrs::new()).unwrap();
        assert!(!settings.log_sql);
        assert_eq!(settings.verbosity, Verbosity::Warning);
    }

    #[test]
    fn the_stored_values_are_what_the_process_acts_on() {
        let settings = development_settings_from(&attrs(&[
            (LOG_SQL, json!(true)),
            (LOG_VERBOSITY, json!("info")),
        ]))
        .unwrap();
        assert!(settings.log_sql);
        assert_eq!(settings.verbosity, Verbosity::Info);
    }

    #[test]
    fn a_level_that_is_not_a_level_is_refused() {
        let err = development_settings_from(&attrs(&[(LOG_VERBOSITY, json!("loud"))]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("loud"), "{err}");
    }

    /// The dropdown offers exactly the levels the parser accepts, and the
    /// checkbox is a checkbox — what the settings screen renders comes from
    /// here and nowhere else.
    #[test]
    fn the_section_declares_a_checkbox_and_the_five_levels() {
        let section = development_section();
        assert_eq!(section.name, "development");
        assert_eq!(section.label, "Development");

        let log_sql = section
            .fields
            .iter()
            .find(|def| def.key() == LOG_SQL)
            .unwrap();
        assert_eq!(
            log_sql.field.base.type_,
            sc_types::TypeRef::Basic(BasicType::Bool)
        );
        assert_eq!(log_sql.field.base.label, "Log SQL");

        let verbosity = section
            .fields
            .iter()
            .find(|def| def.key() == LOG_VERBOSITY)
            .unwrap();
        let options: Vec<String> = verbosity
            .field
            .static_options()
            .iter()
            .map(|o| o.as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(options, ["error", "warning", "info", "verbose", "trace"]);
        for option in &options {
            Verbosity::parse(option).unwrap();
        }
        // Each level is offered with what it prints, the value leading.
        assert_eq!(verbosity.field.option_labels.len(), options.len());
        for (label, option) in verbosity.field.option_labels.iter().zip(&options) {
            assert!(label.starts_with(&format!("{option}: ")), "{label}");
        }
    }

    /// The two switches of §13.6, as the settings screen renders them: off, and
    /// local-only when it is on. Four fields rather than the three the plan
    /// counted — §13.6 argues for the enable switch and then for the loopback
    /// one, and both are declared here.
    #[test]
    fn the_section_declares_the_two_mcp_switches() {
        let section = development_section();
        let keys: Vec<&str> = section.fields.iter().map(|def| def.key()).collect();
        assert_eq!(
            keys,
            [
                ADMIN_SUBDOMAIN,
                LOG_SQL,
                LOG_SQL_VALUES,
                LOG_VERBOSITY,
                MCP_ENABLED,
                MCP_LOOPBACK_ONLY,
                IDE_TERMINAL_ENABLED,
                CLAUDE_CODE_PATH,
                INSTALL_SCRIPTS_ON_SAVE,
                LLM_USAGE_RETENTION_DAYS,
                ACCESS_RECORDS_ENABLED,
                ACCESS_RECORDS_RETENTION_DAYS,
            ]
        );
        let retention = section
            .fields
            .iter()
            .find(|def| def.key() == LLM_USAGE_RETENTION_DAYS)
            .unwrap();
        assert_eq!(
            retention.field.default,
            Some(Json::from(DEFAULT_LLM_USAGE_RETENTION_DAYS))
        );

        for (key, default) in [
            (MCP_ENABLED, false),
            (MCP_LOOPBACK_ONLY, true),
            (IDE_TERMINAL_ENABLED, false),
            (INSTALL_SCRIPTS_ON_SAVE, false),
        ] {
            let def = section.fields.iter().find(|def| def.key() == key).unwrap();
            assert_eq!(
                def.field.base.type_,
                sc_types::TypeRef::Basic(BasicType::Bool),
                "{key}"
            );
            assert_eq!(def.field.default, Some(json!(default)), "{key}");
            // The help is what an admin makes the decision from, and this one is
            // a decision about who may administer the installation.
            assert!(!def.help.is_empty(), "{key}");
        }

        // Who may reach the server is only asked while it is served.
        let loopback = section
            .fields
            .iter()
            .find(|def| def.key() == MCP_LOOPBACK_ONLY)
            .unwrap();
        let spec: Vec<FormField> = section.fields.iter().map(|def| def.field.clone()).collect();
        assert!(!loopback.field.applies(&spec, &Attrs::new()));
        assert!(
            loopback
                .field
                .applies(&spec, &attrs(&[(MCP_ENABLED, json!(true))]))
        );
    }

    /// An installation nobody has turned it on for serves no MCP — and would
    /// refuse a remote peer if it did.
    #[test]
    fn an_untouched_installation_serves_no_mcp() {
        let settings = mcp_settings_from(&Attrs::new());
        assert!(!settings.enabled);
        assert!(settings.loopback_only);
        assert_eq!(settings, McpSettings::default());
    }

    #[test]
    fn the_stored_mcp_switches_are_what_the_route_acts_on() {
        let settings = mcp_settings_from(&attrs(&[
            (MCP_ENABLED, json!(true)),
            (MCP_LOOPBACK_ONLY, json!(false)),
        ]));
        assert!(settings.enabled);
        assert!(!settings.loopback_only);
    }

    /// A value that is not a boolean falls back to the *shut* answer rather than
    /// to an error: a malformed row must not be a way to open an administrative
    /// surface, and must not be a way to stop the server booting either.
    #[test]
    fn a_flag_that_is_not_a_flag_leaves_the_server_shut() {
        let settings = mcp_settings_from(&attrs(&[
            (MCP_ENABLED, json!("yes")),
            (MCP_LOOPBACK_ONLY, json!(0)),
        ]));
        assert!(!settings.enabled);
        assert!(settings.loopback_only);
    }

    /// The IDE terminal is off until someone turns it on, and anything but
    /// `true` leaves it off.
    #[test]
    fn the_claude_code_path_is_read_trimmed_and_empty_is_none() {
        assert_eq!(claude_code_path_from(&Attrs::new()), None);
        assert_eq!(
            claude_code_path_from(&attrs(&[(CLAUDE_CODE_PATH, json!("   "))])),
            None
        );
        assert_eq!(
            claude_code_path_from(&attrs(&[(CLAUDE_CODE_PATH, json!(" /opt/claude "))])),
            Some(std::path::PathBuf::from("/opt/claude"))
        );
        // Not a string: nothing named, so it is looked for.
        assert_eq!(
            claude_code_path_from(&attrs(&[(CLAUDE_CODE_PATH, json!(true))])),
            None
        );
    }

    /// A path the server could not run is refused on save, where the admin
    /// sees the box they typed it into, rather than as a greyed-out link later.
    #[test]
    fn a_claude_code_path_must_be_an_absolute_executable_file() {
        let dir = std::env::temp_dir().join(format!(
            "sc-claude-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("notes.txt");
        std::fs::write(&plain, "not a program").unwrap();
        let program = dir.join("claude");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let text = |p: &std::path::Path| p.to_string_lossy().into_owned();

        assert_eq!(check_claude_code_path("  ").unwrap(), None);
        assert_eq!(
            check_claude_code_path(&format!(" {} ", text(&program))).unwrap(),
            Some(text(&program))
        );
        let refused = |raw: &str| check_claude_code_path(raw).unwrap_err().to_string();
        assert!(refused("claude").contains("not a full path"));
        assert!(refused(&text(&dir.join("missing"))).contains("does not exist"));
        assert!(refused(&text(&dir)).contains("is not a file"));
        #[cfg(unix)]
        assert!(refused(&text(&plain)).contains("is not executable"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_claude_code_path_is_asked_only_while_the_terminal_is_on() {
        let section = development_section();
        let field = section
            .fields
            .iter()
            .find(|def| def.field.name() == CLAUDE_CODE_PATH)
            .expect("the field is declared");
        let conditions = &field.field.show_if;
        assert_eq!(conditions.len(), 1);
        assert_eq!(conditions[0].setting, IDE_TERMINAL_ENABLED);
        assert_eq!(conditions[0].allowed, vec![json!(true)]);
    }

    #[test]
    fn the_ide_terminal_is_off_unless_it_is_exactly_on() {
        assert!(!ide_terminal_enabled_from(&Attrs::new()));
        assert!(!install_scripts_on_save_from(&Attrs::new()));
        assert!(install_scripts_on_save_from(&attrs(&[(
            INSTALL_SCRIPTS_ON_SAVE,
            Json::Bool(true)
        )])));
        assert!(ide_terminal_enabled_from(&attrs(&[(
            IDE_TERMINAL_ENABLED,
            json!(true)
        )])));
        assert!(!ide_terminal_enabled_from(&attrs(&[(
            IDE_TERMINAL_ENABLED,
            json!("true")
        )])));
    }

    /// Empty is the base domain; a label is lower-cased and kept.
    #[test]
    fn the_admin_subdomain_is_one_label_or_nothing() {
        assert_eq!(admin_subdomain_from(&Attrs::new()).unwrap(), None);
        assert_eq!(
            admin_subdomain_from(&attrs(&[(ADMIN_SUBDOMAIN, json!("  "))])).unwrap(),
            None
        );
        assert_eq!(
            admin_subdomain_from(&attrs(&[(ADMIN_SUBDOMAIN, json!(" Admin "))])).unwrap(),
            Some("admin".to_owned())
        );
        assert_eq!(
            check_admin_subdomain("ops-1").unwrap(),
            Some("ops-1".to_owned())
        );
    }

    /// What the router would read as something else — the base domain, a
    /// preview, a deeper name — is refused with a sentence saying which.
    #[test]
    fn an_admin_subdomain_the_router_would_misread_is_refused() {
        for (raw, says) in [
            ("@", "base domain"),
            ("admin.example.com", "single label"),
            ("ad min", "letters, digits"),
            ("-admin", "hyphen"),
            ("a--b", "preview"),
        ] {
            let err = check_admin_subdomain(raw).unwrap_err().to_string();
            assert!(err.contains(says), "{raw}: {err}");
        }
    }

    /// Applying is what a save does, and the process is what changes.
    #[test]
    fn applying_moves_the_process_switches() {
        DevelopmentSettings {
            log_sql: true,
            verbosity: Verbosity::Trace,
            ..DevelopmentSettings::default()
        }
        .apply();
        assert!(sc_log::log_sql_enabled());
        assert_eq!(sc_log::verbosity(), Verbosity::Trace);
        assert!(sc_log::enabled(Verbosity::Info));

        DevelopmentSettings::default().apply();
        assert!(!sc_log::log_sql_enabled());
        assert_eq!(sc_log::verbosity(), sc_log::DEFAULT_VERBOSITY);
        assert!(!sc_log::enabled(Verbosity::Info));
    }

    /// SM0.2: SQL logging switches itself off an hour after it was turned on,
    /// as a pure function of the stored time and now.
    #[test]
    fn sql_logging_lasts_an_hour_from_when_it_was_turned_on() {
        let on = DevelopmentSettings {
            log_sql: true,
            log_sql_since: Some(1_000),
            ..DevelopmentSettings::default()
        };
        assert!(on.log_sql_active_at(1_000));
        assert!(on.log_sql_active_at(1_000 + LOG_SQL_LIFETIME_SECS - 1));
        assert!(!on.log_sql_active_at(1_000 + LOG_SQL_LIFETIME_SECS));
        // No recorded time (an older setting): the hour starts now.
        let unstamped = DevelopmentSettings {
            log_sql_since: None,
            ..on
        };
        assert!(unstamped.log_sql_active_at(5_000_000));
        assert!(!DevelopmentSettings::default().log_sql_active_at(0));
    }

    /// The stored start time: a write that turns logging on starts the hour,
    /// except while an hour is running.
    #[test]
    fn turning_sql_logging_on_records_when_unless_it_is_already_running() {
        assert_eq!(log_sql_stamp(true, false, None, 10), Some(10));
        assert_eq!(
            log_sql_stamp(true, true, Some(5), 10),
            None,
            "running: kept"
        );
        let later = 5 + LOG_SQL_LIFETIME_SECS + 1;
        assert_eq!(
            log_sql_stamp(true, true, Some(5), later),
            Some(later),
            "expired: restarted"
        );
        assert_eq!(log_sql_stamp(true, true, None, 10), Some(10));
        assert_eq!(log_sql_stamp(false, true, Some(5), 10), None);
    }

    #[test]
    fn values_are_a_second_switch_and_read_back() {
        let settings = development_settings_from(&attrs(&[
            (LOG_SQL, json!(true)),
            (LOG_SQL_VALUES, json!(true)),
            (LOG_SQL_SINCE, json!(42)),
        ]))
        .unwrap();
        assert!(settings.log_sql_values);
        assert_eq!(settings.log_sql_since, Some(42));
        assert!(
            !development_settings_from(&Attrs::new())
                .unwrap()
                .log_sql_values
        );
    }
}
