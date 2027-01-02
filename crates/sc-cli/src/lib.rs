//! Library half of the `feldspar` binary (layer 10).
//!
//! The binary ([`main`](../main/index.html)) stays thin; the reusable pieces —
//! parsing the database connection ([`DbConfig`]), reading the per-environment
//! configuration file (the `sc-config-file` crate),
//! the coding agent's evaluation harness ([`eval`]), the `i18n` commands and the
//! domains they read ([`i18n`]), the `cmdstan` commands' arguments and status
//! report ([`cmdstan`]), parsing the `api` commands' flags
//! ([`api`]), the `get-cfg`/`set-cfg` commands' arguments ([`config`]), the
//! `mcp-token` commands ([`mcp_token`]), the `module` commands ([`module`]), `python check` ([`python`]), the `add-user`/`modify-user`
//! commands' arguments and password prompt ([`users`]), the `backup`/`restore`
//! password ([`backup_password`]), `feldspar setup` ([`setup`]), resolving an application's project
//! directory for `app list` ([`app`]) and
//! standing up a connected [`Catalog`] ([`connect_catalog`]) —
//! live here so integration tests can drive the same boot path the CLI uses.

pub mod api;
pub mod api_token;
pub mod app;
pub mod auth;
pub mod backup_password;
pub mod build_agent;
pub mod check;
pub mod cmdstan;
pub mod config;
pub mod db;
pub mod demo;
pub mod email;
pub mod eval;
pub mod i18n;
pub mod mcp_token;
pub mod module;
pub mod python;
pub mod release;
pub mod report;
pub mod respond;
pub mod runner;
pub mod setup;
pub mod users;

use std::sync::Arc;

use sc_catalog::{
    Catalog, DbConnections, FileStoreConnections, connect_all_db_connections,
    connect_all_file_stores,
};
use sc_db::DatabaseDriver;
use sc_error::{Context, Error, Result};
use sc_files::{FileStoreDef, connect_from_def};

pub use db::{DbConfig, Serving};

/// The seccomp profile the Docker image runs under — `feldspar seccomp-profile`
/// prints it. Docker's default profile with one entry added: the `clone`,
/// `unshare` and `chroot` that Chromium's sandbox makes inside the user
/// namespace it creates, which the default allows only to a privileged
/// container. Without it `view_app` cannot start its browser sandboxed, and is
/// never started without the sandbox instead (docs/OPERATIONS.md §12).
pub const SECCOMP_PROFILE: &str = include_str!("../../../deploy/docker/seccomp.json");

/// Apply the pending migrations to `driver`'s database, saying on stderr what
/// runs and how long it took. A database new to Feldspar is recorded as having
/// them all, silently: there is nothing to tell.
pub async fn migrate_database(driver: &dyn DatabaseDriver) -> Result<sc_migrate::Report> {
    sc_migrate::run(driver, &mut |event| match event {
        sc_migrate::Event::Stamped { .. } => {}
        sc_migrate::Event::Applying(migration) => eprintln!(
            "feldspar: applying migration `{}` ({})",
            migration.id, migration.description
        ),
        sc_migrate::Event::Applied {
            migration,
            duration,
        } => eprintln!(
            "feldspar: migration `{}` applied in {} ms",
            migration.id,
            duration.as_millis()
        ),
    })
    .await
}

/// Look for the database extensions geometry and vector fields need, and say
/// on stderr whether each is there.
async fn report_extensions(catalog: &Catalog) -> Result<()> {
    // Geometry (analytics TODO A5.1): PostGIS where the role may install it,
    // and a sentence where it may not, so the admin knows why a geometry field
    // is refused before trying one.
    match sc_catalog::bootstrap_spatial(catalog)
        .await
        .context("looking for PostGIS")?
    {
        sc_db::SpatialSupport::Available { version } => {
            eprintln!("feldspar: PostGIS {version}; geometry fields are available");
        }
        sc_db::SpatialSupport::Unavailable { reason } => {
            eprintln!("feldspar: geometry fields are unavailable: {reason}");
        }
    }
    // Vectors (TODO-agent-skills AS2.2): pgvector on the same terms.
    match sc_catalog::bootstrap_vector(catalog)
        .await
        .context("looking for pgvector")?
    {
        sc_db::VectorSupport::Available { version } if version != "builtin" => {
            eprintln!("feldspar: pgvector {version}; vector fields are available");
        }
        sc_db::VectorSupport::Available { .. } => {}
        sc_db::VectorSupport::Unavailable { reason } => {
            eprintln!("feldspar: vector fields are unavailable: {reason}");
        }
    }
    Ok(())
}

/// The message bus (TODO-bus B0.5): the table the polled driver reads, and the
/// bus every command publishes its hints on. A command only publishes, so its
/// bus opens nothing until something subscribes — `serve` does.
async fn install_bus(catalog: &Catalog, db: &DbConfig) -> Result<()> {
    catalog
        .install_bus(db.serving().bus()?)
        .await
        .context("ensuring the bus table exists")?;
    // The leases that make a job run once across nodes (TODO-bus B3): a
    // single server wins every one of them.
    catalog
        .install_leases()
        .await
        .context("ensuring the leases table exists")?;
    // The tables the servers relay live pushes through (TODO-bus B5.1); only
    // `serve` starts an outbox on them.
    catalog
        .ensure_live_outbox_tables()
        .await
        .context("ensuring the live outbox tables exist")?;
    Ok(())
}

/// Connect to the primary database described by `db`, initialise the
/// [`Catalog`] from its live schema, and ensure the platform tables (`users`,
/// `_fd_applications`, `_fd_file_stores`, `_fd_tables`) exist.
///
/// This is the whole "bring the data layer up" step of `feldspar serve`. The
/// first real connection happens in [`migrate_database`], so a database that is
/// unreachable or misconfigured fails here — with
/// [`DbConfig::open_failure`] as the message rather than a silent, half-booted server.
///
/// **Migrations run first** (technical design §5.3), before the catalog reads
/// the schema: each sees the schema of the release before it, and the catalog
/// and the bootstraps see what they leave.
///
/// Every bootstrap is idempotent (each no-ops when its table already exists), so
/// this runs on every boot: a legacy database gains the tables on first serve,
/// and the admin UI can list/create applications without a migration step.
///
/// `_fd_tables` is bootstrapped here rather than lazily on first use because it
/// is an **overlay**: [`Catalog::reload`] consults it on every reload, and a
/// table that only appears once someone saves an overlay would mean the merge
/// silently does nothing on exactly the databases nobody has configured yet —
/// which is all of them, until they are.
pub async fn connect_catalog(db: &DbConfig) -> Result<Arc<Catalog>> {
    let driver = db.connect().await.with_context(|| {
        format!(
            "connecting to database {} (configured by {})",
            db.target(),
            db.configured_by()
        )
    })?;
    migrate_database(driver.as_ref())
        .await
        .with_context(|| db.open_failure())?;
    let catalog = Catalog::init(driver)
        .await
        .with_context(|| format!("reading the schema of database {}", db.target()))?;
    let catalog = Arc::new(catalog);
    sc_auth::bootstrap(&catalog)
        .await
        .context("ensuring the users table exists")?;
    sc_app::bootstrap(&catalog)
        .await
        .context("ensuring the applications table exists")?;
    sc_viewpattern::bootstrap(&catalog)
        .await
        .context("ensuring the views and pages tables exist")?;
    sc_catalog::bootstrap_file_stores(&catalog)
        .await
        .context("ensuring the file stores table exists")?;
    sc_catalog::bootstrap_code_libraries(&catalog)
        .await
        .context("ensuring the code libraries table exists")?;
    sc_catalog::bootstrap_db_connections(&catalog)
        .await
        .context("ensuring the database connections table exists")?;
    sc_catalog::bootstrap_table_meta(&catalog)
        .await
        .context("ensuring the table overlay table exists")?;
    sc_catalog::bootstrap_field_meta(&catalog)
        .await
        .context("ensuring the field overlay table exists")?;
    // The change log and trigger function offline sync and row history share
    // (§14.11, §14.12). Nothing is recorded until a table's sync or history is
    // switched on.
    sc_catalog::bootstrap_change_log(&catalog)
        .await
        .context("ensuring the change log exists")?;
    sc_llm::bootstrap_llm_providers(&catalog)
        .await
        .context("ensuring the LLM providers table exists")?;
    sc_mcp::bootstrap_mcp_servers(&catalog)
        .await
        .context("ensuring the MCP servers table exists")?;
    sc_agent::bootstrap_agents(&catalog)
        .await
        .context("ensuring the agents table exists")?;
    sc_agent::bootstrap_runs(&catalog)
        .await
        .context("ensuring the runs table exists")?;
    // Long-term agent memory (TODO-agent-skills AS8.3): a system table with a
    // full-text constraint, read by the `memory` trait and the admin screen.
    sc_agent_builtins::bootstrap_agent_memory(&catalog)
        .await
        .context("ensuring the agent memory table exists")?;
    // Checklists (TODO-checklists C1.1): what "working" means for an
    // application, its steps' versions, its runs and its pending proposals.
    sc_check::bootstrap_checklists(&catalog)
        .await
        .context("ensuring the checklist tables exist")?;
    // The Analytics UI's datasets and workspaces (analytics TODO A1). Models
    // bootstrap the datasets table too, because a model's dataset is a row of
    // it; this is for a server whose models are never installed.
    sc_dataset::bootstrap_datasets(&catalog)
        .await
        .context("ensuring the datasets table exists")?;
    sc_analytics::bootstrap_workspaces(&catalog)
        .await
        .context("ensuring the workspaces table exists")?;
    sc_config::bootstrap(&catalog)
        .await
        .context("ensuring the configuration tables exist")?;
    // Source control (TODO-app-sync S4.1): the sync link and the base, the
    // deployment ledger and the sync lock.
    sc_sync::bootstrap(&catalog)
        .await
        .context("ensuring the source control tables exist")?;
    install_bus(&catalog, db).await?;
    report_extensions(&catalog).await?;
    // The TLS settings the selected environment pins (§13.5), before anything
    // reads a setting: from here every read of them — the boot's, the settings
    // screen's, `get-cfg`'s — sees the file's value, and a write is refused.
    // `FELDSPAR_SSL_MODE` pins the mode on the same terms.
    let pinned = db.host_config();
    if !pinned.is_empty() {
        eprintln!(
            "feldspar: {} set by the host configuration",
            pinned.keys().cloned().collect::<Vec<_>>().join(", ")
        );
    }
    sc_config::set_host_config(&catalog, pinned)
        .context("reading the TLS settings the host configuration pins")?;
    // A production environment refuses checklists that write data unless they
    // are allowed there (TODO-checklists C1.6).
    if db.is_production() {
        eprintln!("feldspar: this is a production environment");
    }
    catalog.set_production(db.is_production());
    // The LLM provider the selected environment supplies, on the same footing:
    // usable by every agent, listed read-only, never stored.
    let provider = db
        .serving()
        .llm_provider()
        .context("reading the LLM provider in the configuration file")?;
    if let Some(provider) = &provider {
        eprintln!(
            "feldspar: LLM provider `{}` set by the configuration file",
            provider.def().name
        );
    }
    sc_llm::set_host_llm_provider(&catalog, provider)
        .await
        .context("reading the LLM provider in the configuration file")?;
    // The stored Localisation settings, on the same footing and here for the
    // same reason: what a `feldspar` command prints to an admin — and what a
    // server negotiates a request into — is a stored setting, so it has to be
    // read as soon as there is a database to read it from (§16.1).
    //
    // **Before** the Development settings, and that order is load-bearing: the
    // switch below turns SQL echoing on for this process, and a read performed
    // after it would print its own `SELECT` to stdout — which is exactly what
    // `get-cfg KEY` promises not to do.
    let localisation = sc_config::apply_localisation_settings(&catalog)
        .await
        .context("reading the localisation settings")?;
    if localisation.is_multilingual() {
        eprintln!(
            "feldspar: serving {} (default {}) \u{2014} Settings \u{2192} Localisation",
            localisation
                .enabled()
                .iter()
                .map(sc_i18n::Locale::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            localisation.default_locale().as_str(),
        );
    }
    // Both before the development settings switch the SQL echo on, so a
    // command whose stdout is a value (`get-cfg`) prints only the value.
    //
    // The key security events name people under (SM1.2): made on first use,
    // so the first start after an upgrade makes it. A database that cannot
    // be written to yet leaves events without an `account`, not the start
    // failed.
    if let Err(e) = sc_config::security_events::apply_pseudonym_key(&catalog).await {
        eprintln!(
            "feldspar: security events will not name accounts: {}",
            e.causes()
        );
    }
    let superuser = catalog
        .primary(sc_catalog::Unchecked::system(
            "the superuser check at start",
        ))
        .connects_as_superuser()
        .await
        .unwrap_or(None);
    if let Some(warning) = superuser_warning(superuser) {
        eprintln!("{warning}");
    }
    // The stored Development settings become this process's logging switches as
    // soon as there is a database to read them from — here rather than in
    // `serve_command`, so a `feldspar` *command* run against an installation
    // with the SQL echo on prints its SQL too. Everything before this line runs
    // at the default verbosity, which is the price of the settings living in the
    // database the connection is being made to.
    let development = sc_config::apply_development_settings(&catalog)
        .await
        .context("reading the development settings")?;
    // Said out loud when it is not the default, because both switches are ones
    // somebody turns on to debug an afternoon and then forgets: a log full of
    // every statement, six weeks later, should name the checkbox that is doing
    // it.
    let sql_on = development.log_sql_active_at(sc_config::unix_now());
    if sql_on || development.verbosity != sc_log::DEFAULT_VERBOSITY {
        eprintln!(
            "feldspar: log verbosity {}{} (Settings → Development)",
            development.verbosity.as_str(),
            match (sql_on, development.log_sql_values) {
                (true, true) => ", logging every SQL statement WITH ITS VALUES to stdout",
                (true, false) => ", logging every SQL statement (without values) to stdout",
                _ => "",
            }
        );
    }
    Ok(catalog)
}

/// What `serve` and every command say at start when the database role is a
/// superuser (TODO-security-monitoring SM0.1): nothing otherwise, and nothing
/// when the backend cannot tell.
pub fn superuser_warning(superuser: Option<bool>) -> Option<&'static str> {
    (superuser == Some(true)).then_some(
        "feldspar: WARNING: the database role is a superuser. A SQL injection in a custom \
         query could then run commands on the database host. Connect as a role that owns the \
         database and nothing else (OPERATIONS.md, \"Least privilege for the database role\"); `feldspar \
         security-check` counts this.",
    )
}

/// Connect to a database a server already keeps, **changing nothing about it**:
/// no migration, no table created, no setting applied to this process.
///
/// For a command that only uses what is there, such as `feldspar auth token`.
/// A command that asks for a session is not where anybody expects a schema to
/// change, least of all under a running server of another release. So a
/// database this binary's release would have to change first is refused, saying
/// which way they differ.
pub async fn open_catalog(db: &DbConfig) -> Result<Arc<Catalog>> {
    let driver = db
        .connect()
        .await
        .with_context(|| format!("connecting to database {}", db.target()))?;
    let status = sc_migrate::status(driver.as_ref())
        .await
        .with_context(|| db.open_failure())?;
    let target = db.target();
    if status.new_database {
        return Err(sc_error::Error::config(format!(
            "database {target} is not a Feldspar installation: no server has been started on it"
        )));
    }
    if !status.unknown.is_empty() {
        return Err(sc_error::Error::config(format!(
            "database {target} was migrated by a newer release than this one ({}): use the \
             `feldspar` the server runs",
            status.unknown.join(", ")
        )));
    }
    if !status.pending.is_empty() {
        return Err(sc_error::Error::config(format!(
            "database {target} is from an older release than this one, and this command does not \
             migrate it ({} pending): use the `feldspar` the server runs, or start the new \
             server, or run `feldspar migrate`",
            status.pending.len()
        )));
    }
    let catalog = Catalog::init(driver)
        .await
        .with_context(|| format!("reading the schema of database {target}"))?;
    Ok(Arc::new(catalog))
}

/// Connect every **stored** file store, logging the outcome, and return the
/// report.
///
/// One store that fails to connect — a disk unmounted since it was defined — is
/// logged and skipped, never fatal. That is the same rule `mount_all` applies to
/// an application whose build fails (§13.2), and for the same reason: a server
/// that otherwise works should not refuse to boot over one broken store the
/// admin can repoint in the UI. The reason is recorded on the catalog, so the
/// admin API can still answer "why is this store not connected?" long after the
/// boot log has scrolled away.
pub async fn connect_stored_file_stores(catalog: &Catalog) -> Result<FileStoreConnections> {
    let report = connect_all_file_stores(catalog).await?;
    for name in &report.connected {
        eprintln!("feldspar: connected file store `{name}`");
    }
    for (name, error) in &report.failed {
        eprintln!("feldspar: file store `{name}` is defined but could not be connected: {error}");
    }
    Ok(report)
}

/// Connect every **stored** database connection, logging the outcome, and return
/// the report.
///
/// The same rule as `connect_stored_file_stores`, and it matters more here: a
/// secondary database that is unreachable must not stop a server whose *primary*
/// database is fine. Its tables simply are not in the catalog, the reason is
/// recorded for the admin API, and the Connections screen is where it gets
/// fixed.
///
/// The catalog is reloaded inside [`connect_all_db_connections`] when anything
/// connected, so the foreign tables are in the tables list by the time the
/// server starts serving.
pub async fn connect_stored_databases(catalog: &Catalog) -> Result<DbConnections> {
    let report = connect_all_db_connections(catalog).await?;
    for name in &report.connected {
        eprintln!("feldspar: connected database `{name}`");
    }
    for (name, error) in &report.failed {
        eprintln!("feldspar: database `{name}` is defined but could not be connected: {error}");
    }
    Ok(report)
}

/// Pull `--file-store NAME=PATH` flags (repeatable) out of `args`, returning the
/// parsed `NAME=PATH` specs and the arguments that were **not** consumed (for the
/// server config to parse). Like [`DbConfig::extract`], unknown flags pass through
/// so they still fail loudly in the server parser rather than here.
pub fn extract_file_stores<I, S>(args: I) -> Result<(Vec<String>, Vec<String>)>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut specs = Vec::new();
    let mut rest = Vec::new();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg.as_ref() == "--file-store" {
            let value = it
                .next()
                .map(|s| s.as_ref().to_owned())
                .ok_or_else(|| Error::config("--file-store requires a NAME=PATH value"))?;
            specs.push(value);
        } else {
            rest.push(arg.as_ref().to_owned());
        }
    }
    Ok((specs, rest))
}

/// Connect each `NAME=PATH` spec as a local file store on `catalog`.
///
/// The store's name is the part before the first `=`; the rest is a local
/// directory path, which must already exist. A malformed spec or an unreadable
/// directory is an [`Error::Config`], so a typo fails at boot rather than
/// surfacing as a puzzling 404 later.
///
/// Each spec is turned into a [`FileStoreDef`] and connected through
/// [`connect_from_def`], rather than building a `LocalFileStore` here: that
/// function is meant to be *the* place a definition becomes an instance, and a
/// second construction path would be a second place for the two to drift — a
/// flag-connected store would quietly not behave like a stored one.
///
/// **How the flag coexists with stored stores (TODO §1.3, resolved).** These
/// definitions are *not* persisted: the flag stays an ephemeral,
/// process-lifetime convenience, which is how the tests use it and how a
/// developer points at a scratch directory without touching the database. It is
/// applied **after** the stored stores, and a name already connected is a
/// **startup error** rather than a silent override.
///
/// Refusing is the important part. `Catalog::connect_file_store` replaces on a
/// repeated name, so a clash would otherwise mean the flag silently shadowed a
/// store the admin had configured in the UI — the admin would edit a store, see
/// their change saved, and watch the server keep serving a different directory,
/// with nothing anywhere saying why. An error at boot costs one restart; that
/// costs an afternoon.
pub fn connect_file_stores(catalog: &Catalog, specs: &[String]) -> Result<()> {
    for spec in specs {
        let (name, path) = spec.split_once('=').ok_or_else(|| {
            Error::config(format!("invalid --file-store `{spec}`: expected NAME=PATH"))
        })?;
        if name.is_empty() {
            return Err(Error::config(format!(
                "invalid --file-store `{spec}`: the name must not be empty"
            )));
        }
        if catalog.has_file_store(name)? {
            return Err(Error::config(format!(
                "--file-store `{name}` clashes with a configured file store of the same name; \
                 rename one, or drop the flag and edit the store in the admin UI"
            )));
        }
        let store = connect_from_def(&FileStoreDef::local(name, path))
            .with_context(|| format!("connecting file store `{name}` at `{path}`"))?;
        catalog.connect_file_store(store)?;
    }
    Ok(())
}

#[cfg(test)]
mod superuser_tests {
    use super::superuser_warning;

    /// SM0.1: a superuser role is warned about at start; a role that is not, or
    /// a backend that cannot say, is not.
    #[test]
    fn only_a_superuser_role_is_warned_about() {
        let warning = superuser_warning(Some(true)).unwrap_or_default();
        assert!(warning.contains("superuser"), "{warning}");
        assert!(warning.contains("least privilege") || warning.contains("Least privilege"));
        assert_eq!(superuser_warning(Some(false)), None);
        assert_eq!(superuser_warning(None), None);
    }
}
