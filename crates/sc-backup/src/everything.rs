//! What `feldspar backup --everything` holds beyond an ordinary backup, and the
//! short list of what it leaves out.
//!
//! An ordinary backup names what it carries, so a table or a setting nobody
//! thought of is missing from it and nothing says so. This one is the other way
//! round: **every** system table and **every** stored setting goes in unless it
//! is on a list here, with the reason beside it. A system table added by a
//! later release is in the backup without anyone remembering to put it there.
//!
//! On top of the ordinary layout ([`crate`]), such a backup has:
//!
//! ```text
//! system/<table>.ndjson               every row of each system table, as stored
//! data/keys/<file>                    the deploy keys in the data directory
//! data/checklist-screenshots/…        the screenshots of failed checklist steps
//! keys/secrets.key                    always, sealed rows or not
//! ```
//!
//! and in its manifest an `everything` object: the migrations its database had
//! (`migrations`), how many rows each system table had (`system_tables`), and
//! which file each deploy key named by a path in the rows is (`key_files`). The
//! access records stay where an ordinary backup puts them. The rest is the
//! ordinary backup, so an ordinary restore reads the file too.

use std::path::{Path, PathBuf};

use sc_catalog::access_records::{ACCESS_RECORD_GAPS_TABLE, ACCESS_RECORDS_TABLE};
use sc_catalog::{Catalog, DbId, Table};
use sc_error::Result;

/// The system tables no backup holds, each with why. Everything else named
/// `_fd_*` in the primary database is in a `--everything` backup.
pub const EXCLUDED_TABLES: &[(&str, &str)] = &[
    (
        sc_auth::SESSIONS_TABLE,
        "signed-in browsers, which sign in again",
    ),
    (
        sc_auth::GUEST_SESSIONS_TABLE,
        "visitors' browsers, which are given a new session",
    ),
    (
        sc_auth::AUTH_EPOCHS_TABLE,
        "ends the sessions and codes issued before a password change, none of which are here",
    ),
    (
        sc_auth::OAUTH_CODES_TABLE,
        "sign-in codes that live for minutes",
    ),
    (
        sc_auth::PASSWORD_TOKENS_TABLE,
        "reset and invitation links, which expire",
    ),
    (
        sc_auth::IMPERSONATION_LINKS_TABLE,
        "one-use links that live for minutes",
    ),
    ("_fd_uploads", "uploads that had not finished"),
    ("_fd_bus", "messages between the processes running now"),
    (
        sc_catalog::sc_bus::LEASES_TABLE,
        "which server runs each job that must run once, now",
    ),
    (sc_catalog::sc_bus::NODES_TABLE, "the servers running now"),
    (
        sc_catalog::sc_bus::OUTBOX_TABLE,
        "pushes between the servers running now, kept for minutes",
    ),
    (
        sc_catalog::sc_bus::DATABASE_ID_TABLE,
        "names this database's Redis channel; a copy makes its own, so it does not share it",
    ),
    ("_fd_sync_lock", "which process is deploying now"),
    (
        sc_db::TX_SETTINGS_TABLE,
        "the settings of the transactions open now",
    ),
    (
        sc_migrate::MIGRATIONS_TABLE,
        "describes the database's schema, not its data; the manifest names them",
    ),
    (
        "_fd_object_comments",
        "SQLite's place for the descriptions of tables, which are restored with the tables",
    ),
];

/// The stored settings no backup holds, each with why.
pub const EXCLUDED_CONFIG: &[(&str, &str)] = &[
    (
        sc_config::FIRST_USER_TOKEN,
        "lets a person into an installation that has no users yet",
    ),
    (sc_config::STARTUP_HISTORY, "when this server started"),
    (
        sc_config::RLS_BOUNDARY_REPORTED,
        "whether this database's own row-level security was checked",
    ),
];

/// Whether a `--everything` backup holds the rows of `table`.
pub(crate) fn holds(table: &Table) -> bool {
    table.is_system()
        && table.database == DbId::primary()
        && !EXCLUDED_TABLES.iter().any(|(name, _)| *name == table.name)
}

/// The system tables here whose rows a `--everything` backup holds, by name.
pub(crate) fn held_tables(catalog: &Catalog) -> Result<Vec<Table>> {
    Ok(catalog.tables()?.into_iter().filter(holds).collect())
}

/// Where the rows of the system table `name` are in the zip.
pub(crate) fn rows_path(name: &str) -> String {
    match name {
        ACCESS_RECORDS_TABLE => super::ACCESS_RECORDS_FILE.to_owned(),
        ACCESS_RECORD_GAPS_TABLE => super::ACCESS_RECORD_GAPS_FILE.to_owned(),
        _ => format!("system/{name}.ndjson"),
    }
}

/// The manifest entry only a `--everything` backup has.
pub(crate) const MANIFEST_EVERYTHING: &str = "everything";
/// The manifest's list of entries that hold only part of their file, because
/// the rest could not be read. A restore passes them over.
pub(crate) const MANIFEST_CUT_OFF: &str = "cut_off";
/// In `everything`: the ids of the migrations the backed-up database had.
pub(crate) const MANIFEST_MIGRATIONS: &str = "migrations";
/// In it: each system table's row count.
pub(crate) const MANIFEST_SYSTEM_TABLES: &str = "system_tables";
/// In it: for each private key a row names by its path, that path and the file
/// it is under `data/keys/`.
pub(crate) const MANIFEST_KEY_FILES: &str = "key_files";

/// `sc_sync::SYNC_TABLE`, which that crate, being above this one, cannot lend:
/// it names a private key by its path.
pub(crate) const SYNC_TABLE: &str = "_fd_sync";
/// The column it is in.
pub(crate) const SYNC_CREDENTIAL: &str = "credential_ref";

/// A directory of the data directory that goes in whole.
pub(crate) struct DataDir {
    /// Its name in the data directory.
    pub(crate) name: &'static str,
    /// What the report calls its files.
    pub(crate) what: &'static str,
}

/// The deploy keys' directory, in the data directory.
pub(crate) const KEYS_DIR: DataDir = DataDir {
    name: "keys",
    what: "deploy key",
};

/// The directories of the data directory a `--everything` backup holds. What
/// else is there is a file store's (and goes in with the store), installed or
/// built from what is in the backup, or `secrets.key`.
pub(crate) const DATA_DIRS: [DataDir; 2] = [
    KEYS_DIR,
    DataDir {
        name: sc_check::screenshots::SCREENSHOTS_DIR,
        what: "checklist screenshot",
    },
];

impl DataDir {
    /// Where it is on this machine.
    pub(crate) fn path(&self, data_dir: &Path) -> PathBuf {
        data_dir.join(self.name)
    }

    /// Where its files are in the zip.
    pub(crate) fn prefix(&self) -> String {
        format!("data/{}/", self.name)
    }
}
