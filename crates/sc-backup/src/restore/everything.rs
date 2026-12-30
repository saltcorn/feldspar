//! Restoring a whole instance from a `--everything` backup
//! ([`crate::everything`]).
//!
//! The opposite of an ordinary restore in what it assumes: the instance it
//! writes to is **empty**, so nothing has to be reconciled, and what comes back
//! is the instance the backup was made of: its ids, its instance key, its
//! sign-ins and its history.
//!
//! 1. The backup is checked, the instance is checked to be empty, and the
//!    backup's instance key becomes this one's ([`FullRestore::prepare`]).
//! 2. The accounts, modules, tables and files go in as an ordinary restore puts
//!    them, since those have to be *made* here: a column added, a package
//!    installed, a directory filled.
//! 3. Every other system table is emptied and filled with the backup's rows as
//!    they were stored. Nothing re-reads them as an admin's input, so nothing
//!    this release would now ask to be spelt differently is lost.
//! 4. The applications are built.
//!
//! A backup from an older release is brought forward on the way in: a row gets
//! what each migration its database lacked says it should
//! ([`sc_migrate::OnRestore`]), and a column it lacks gets its default. What this
//! release has no place for is named in [`RestoreReport::left_out`].

use std::path::PathBuf;

use sc_catalog::DbId;
use sc_migrate::{MIGRATIONS, Migration, OnRestore};
use sc_query::{BinOp, Delete, Value};

use super::*;
use crate::everything::{
    DATA_DIRS, DataDir, EXCLUDED_CONFIG, KEYS_DIR, MANIFEST_EVERYTHING, MANIFEST_KEY_FILES,
    MANIFEST_MIGRATIONS, MANIFEST_SYSTEM_TABLES, held_tables, holds, rows_path,
};

/// The system tables a new instance has rows in before anyone has done
/// anything: the roles it is born with, settings the first start writes, and
/// what is noted about the tables the server makes itself (an installation with
/// no other table and no users has nobody's own notes in those).
const SEEDED_TABLES: [&str; 5] = [
    sc_auth::ROLES_TABLE,
    sc_config::CONFIG_TABLE,
    sc_catalog::TABLE_META_TABLE,
    sc_catalog::FIELD_META_TABLE,
    sc_catalog::TABLE_EDITS_TABLE,
];

/// How a whole instance is to be restored.
#[derive(Debug, Clone)]
pub struct FullRestoreOptions {
    /// The data directory of the instance restored into: where the key, the
    /// deploy keys and the screenshots go.
    pub data_dir: PathBuf,
    /// Whether the settings of the host the backup was taken on come too: its
    /// TLS settings and certificates, and where its admin UI is served. For a
    /// host that takes the old one's place, names and all.
    pub with_host_settings: bool,
}

/// Whether the backup whose manifest this is holds a whole instance.
pub fn is_everything(manifest: &Json) -> bool {
    manifest
        .get(MANIFEST_EVERYTHING)
        .is_some_and(Json::is_object)
}

/// A whole-instance restore that may go ahead ([`FullRestore::prepare`]).
pub struct FullRestore {
    archive: Archive,
    manifest: Map<String, Json>,
    contents: Available,
    options: FullRestoreOptions,
    report: RestoreReport,
}

impl FullRestore {
    /// Check that the backup at `path` holds a whole instance this release can
    /// read and that `catalog`'s is empty, and give it the backup's instance
    /// key. Nothing is changed when this fails.
    ///
    /// Before the server's services are assembled over `catalog`, since they
    /// may use the key.
    pub async fn prepare(
        catalog: &Catalog,
        path: &Path,
        password: Option<&str>,
        options: FullRestoreOptions,
    ) -> Result<FullRestore> {
        let archive = read_backup(path, password)?;
        let manifest = manifest_of(&archive)?;
        if !is_everything(&Json::Object(manifest.clone())) {
            return Err(Error::invalid(
                "this backup was not made with `feldspar backup --everything`, so it does not \
                 hold a whole instance: restore it without --everything",
            ));
        }
        refuse_newer(&manifest)?;
        let contents = Available::from_json(manifest.get("contents").unwrap_or(&Json::Null))?;
        let BackupKey::Key(key) = backup_secrets_key(&archive, &manifest) else {
            return Err(Error::invalid(format!(
                "this backup's `{}` is missing or damaged, so nothing sealed in it could be \
                 opened",
                crate::SECRETS_KEY_FILE
            )));
        };
        refuse_unless_empty(catalog).await?;

        let mut report = RestoreReport::default();
        if let Some(kept) = sc_catalog::secrets::adopt_key(&options.data_dir, &key)? {
            report.left_out.push(format!(
                "this data directory's own instance key, which was replaced by the backup's: it \
                 is kept as `{}`",
                kept.display()
            ));
        }
        catalog.set_secret_key(key);
        Ok(FullRestore {
            archive,
            manifest,
            contents,
            options,
            report,
        })
    }

    /// Put the instance back. Anything in the report's `warnings` is something
    /// in the file that was not restored.
    pub async fn run(
        self,
        catalog: &Catalog,
        apps: &dyn RestoreHost,
        editor: sc_catalog::Editor,
    ) -> Result<RestoreReport> {
        let FullRestore {
            archive,
            manifest,
            contents,
            options,
            mut report,
        } = self;
        for line in strings(manifest.get("skipped")) {
            report
                .left_out
                .push(format!("{line} (missing from the backup itself)"));
        }
        apps.bootstrap_lazy_tables(catalog).await?;

        let key_files = unpack_data(&archive, &manifest, &options.data_dir, &mut report)?;
        let mut rows = RawRows {
            catalog,
            archive: &archive,
            counts: object_in(&manifest, MANIFEST_SYSTEM_TABLES),
            missing: missing_migrations(&manifest),
            options: &options,
            key_files,
            modules: BTreeMap::new(),
            stores: BTreeMap::new(),
        };

        // The roles before the accounts that have them.
        let roles = catalog.require(sc_auth::ROLES_TABLE)?;
        rows.empty(&roles).await?;
        rows.fill(&roles, &mut report).await;

        restore_foundations(
            catalog,
            apps,
            &archive,
            &manifest,
            &contents,
            &Selection::everything(&contents),
            Roles::Back,
            editor,
            &mut report,
        )
        .await;

        rows.modules = live_places(catalog, sc_module::MODULES_TABLE, "id").await?;
        rows.stores = live_places(catalog, sc_catalog::FILE_STORES_TABLE, "name").await?;
        rows.replace_all(&mut report).await?;

        catalog.reload().await?;
        // The rows are back: a part that does not load is one more thing to
        // name, not a reason to lose the report.
        if let Err(e) = sc_catalog::reload_code_libraries(catalog).await {
            report.skipped(format!(
                "the code libraries are restored but do not load: {}",
                e.causes()
            ));
        }
        let triggers = async { apps.trigger_dispatcher()?.reload(catalog).await };
        if let Err(e) = triggers.await {
            report.skipped(format!(
                "the triggers are restored but do not load: {}",
                e.causes()
            ));
        }
        for app in sc_app::list_applications(catalog).await? {
            build_restored(apps, app, &mut report).await;
        }
        Ok(report)
    }
}

/// Refuse a backup a newer release wrote: what it holds may mean something this
/// one does not know, and rows go in as they are.
fn refuse_newer(manifest: &Map<String, Json>) -> Result<()> {
    let wrote = manifest
        .get("feldspar_version")
        .and_then(Json::as_str)
        .unwrap_or_default();
    let newer = match (release(wrote), release(crate::PRODUCT_VERSION)) {
        (Some(theirs), Some(ours)) => theirs > ours,
        _ => false,
    };
    // Two builds of one version, during development, can differ by a migration.
    let unknown = migrations_of(manifest)
        .into_iter()
        .find(|id| !MIGRATIONS.iter().any(|known| known.id == id));
    if !newer && unknown.is_none() {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "this backup was written by Feldspar {wrote}, which is newer than this server ({}): \
         upgrade the server first",
        crate::PRODUCT_VERSION
    )))
}

/// `0.3.2-dev` as `(0, 3, 2)`.
fn release(version: &str) -> Option<(u64, u64, u64)> {
    let numbers = version.split(['-', '+']).next()?;
    let mut parts = numbers.split('.').map(|part| part.parse().ok());
    let release = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(release)
}

/// Refuse an instance that has anything in it: a full restore replaces the
/// system tables' rows, and must never replace somebody's.
async fn refuse_unless_empty(catalog: &Catalog) -> Result<()> {
    let refuse = |what: String| {
        Err(Error::invalid(format!(
            "this instance is not empty: it has {what}. A backup made with --everything is \
             restored with --everything only into a new, empty instance; without the flag, \
             restore adds what the backup has to what is here"
        )))
    };
    for table in catalog.tables()? {
        if table.database != DbId::primary() || table.provider().is_some() {
            continue;
        }
        let accounts = table.name == sc_auth::USERS_TABLE;
        if !table.is_system() && !accounts && !is_ledger(&table.name) {
            return refuse(format!("a table `{}`", table.name));
        }
        if SEEDED_TABLES.contains(&table.name.as_str()) || (table.is_system() && !holds(&table)) {
            continue;
        }
        if has_rows(catalog, &table).await? {
            return refuse(if accounts {
                "user accounts".to_owned()
            } else {
                format!("rows in `{}`", table.name)
            });
        }
    }
    Ok(())
}

/// The role grants and the credits: tables the server makes that are not
/// system tables.
fn is_ledger(name: &str) -> bool {
    name == sc_auth::ROLE_GRANTS_TABLE || CREDIT_ROWS_FILES.iter().any(|(table, _)| *table == name)
}

async fn has_rows(catalog: &Catalog, table: &Table) -> Result<bool> {
    let mut select = sc_query::Select::from(sc_query::Source::table(table.name.clone()))
        .columns(vec![sc_query::Projection::all()]);
    select.limit = Some(1);
    let rows: Vec<_> = catalog
        .primary(crate::BACKUP_TASKS)
        .query(&Statement::from(select))
        .await?
        .try_collect()
        .await?;
    Ok(!rows.is_empty())
}

fn object_in(manifest: &Map<String, Json>, key: &str) -> Map<String, Json> {
    manifest
        .get(MANIFEST_EVERYTHING)
        .and_then(|everything| everything.get(key))
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default()
}

fn strings(value: Option<&Json>) -> Vec<String> {
    value
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// The migrations the backed-up database had.
fn migrations_of(manifest: &Map<String, Json>) -> Vec<String> {
    strings(
        manifest
            .get(MANIFEST_EVERYTHING)
            .and_then(|everything| everything.get(MANIFEST_MIGRATIONS)),
    )
}

/// The migrations the backed-up database had not had, in order.
fn missing_migrations(manifest: &Map<String, Json>) -> Vec<&'static Migration> {
    let had = migrations_of(manifest);
    MIGRATIONS
        .iter()
        .filter(|migration| !had.iter().any(|id| id == migration.id))
        .collect()
}

/// The deploy keys and screenshots, into `data_dir`; answers where each private
/// key a row names by its path is now.
fn unpack_data(
    archive: &Archive,
    manifest: &Map<String, Json>,
    data_dir: &Path,
    report: &mut RestoreReport,
) -> Result<BTreeMap<String, String>> {
    let cut_off = cut_off_entries(archive);
    // The file of `data/keys/` to the file it was written to.
    let mut keys = BTreeMap::new();
    for dir in &DATA_DIRS {
        let prefix = dir.prefix();
        let mut written = 0;
        for entry in archive.names_under(&prefix) {
            let Some(file) = entry.strip_prefix(&prefix).filter(|file| !file.is_empty()) else {
                continue;
            };
            if cut_off.contains(&entry) {
                continue;
            }
            match unpack_file(archive, &entry, dir, file, data_dir) {
                Ok(path) => {
                    written += 1;
                    if dir.name == KEYS_DIR.name {
                        keys.insert(file.to_owned(), path.to_string_lossy().into_owned());
                    }
                }
                Err(e) => report.skipped(format!("the {} `{file}`: {}", dir.what, e.causes())),
            }
        }
        if written > 0 {
            report.did(counted(
                written,
                &format!("{} file", dir.what),
                &format!("{} files", dir.what),
            ));
        }
    }
    Ok(object_in(manifest, MANIFEST_KEY_FILES)
        .into_iter()
        .filter_map(|(path, file)| Some((path, keys.get(file.as_str()?)?.clone())))
        .collect())
}

/// One file into the data directory, readable by its owner alone; a different
/// file of that name is left as it is and this one is put beside it. Answers
/// where it went.
fn unpack_file(
    archive: &Archive,
    entry: &str,
    dir: &DataDir,
    file: &str,
    data_dir: &Path,
) -> Result<PathBuf> {
    // A zip is a file somebody can hand us: no `..` in a name reaches a path.
    let at = sc_files::StorePath::parse(file)?;
    // Each is a key or a screenshot of one page, so it is read whole.
    let bytes = archive.bytes(entry)?;
    let wanted = dir.path(data_dir).join(at.as_str());
    let fail = |e: std::io::Error| Error::file(format!("writing `{}`: {e}", wanted.display()));
    if let Some(parent) = wanted.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    let mut path = wanted.clone();
    for n in 1.. {
        match write_new(&path, &bytes) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::read(&path).is_ok_and(|there| there == bytes) {
                    break;
                }
                let mut name = wanted.clone().into_os_string();
                name.push(format!(".restored-{n}"));
                path = PathBuf::from(name);
            }
            Err(e) => return Err(fail(e)),
        }
    }
    Ok(path)
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

/// The rows of `table` as the first half of the restore left them, by `key`.
async fn live_places(
    catalog: &Catalog,
    table: &str,
    key: &str,
) -> Result<BTreeMap<String, Map<String, Json>>> {
    let Some(table) = catalog.get(table)? else {
        return Ok(BTreeMap::new());
    };
    Ok(rows_of(catalog, &table)
        .await?
        .into_iter()
        .filter_map(|row| match row {
            Json::Object(row) => Some((row.get(key)?.as_str()?.to_owned(), row)),
            _ => None,
        })
        .collect())
}

/// The system tables' rows, on their way back in as they were stored.
struct RawRows<'a> {
    catalog: &'a Catalog,
    archive: &'a Archive,
    /// How many rows the backup says each table has.
    counts: Map<String, Json>,
    /// The migrations the backed-up database had not had.
    missing: Vec<&'static Migration>,
    options: &'a FullRestoreOptions,
    /// The path of each private key when the backup was made, to its path here.
    key_files: BTreeMap<String, String>,
    /// The modules as they were installed here, by id.
    modules: BTreeMap<String, Map<String, Json>>,
    /// The file stores as they were set up here, by name.
    stores: BTreeMap<String, Map<String, Json>>,
}

impl RawRows<'_> {
    /// Every system table but the roles, which are in already.
    async fn replace_all(&self, report: &mut RestoreReport) -> Result<()> {
        // What the backup has rows of and this release has no table for.
        for (name, count) in &self.counts {
            let rows = count.as_i64().unwrap_or(0);
            if rows > 0 && self.catalog.get(name)?.is_none() {
                report.left_out.push(format!(
                    "the {rows} row(s) of `{name}`, a table this release no longer has"
                ));
            }
        }
        let names: Vec<String> = held_tables(self.catalog)?
            .into_iter()
            .map(|table| table.name)
            .filter(|name| name != sc_auth::ROLES_TABLE)
            .collect();
        let ordered = order_by_references(self.catalog, &names);
        // The first half left rows of its own in some of them.
        for name in ordered.iter().rev() {
            self.empty(&self.catalog.require(name)?).await?;
        }
        for name in &ordered {
            self.fill(&self.catalog.require(name)?, report).await;
        }
        Ok(())
    }

    /// Whether this row of the settings is this host's own: neither replaced
    /// by the backup's nor taken from it.
    fn is_hosts_setting(&self, key: &str) -> bool {
        !self.options.with_host_settings && sc_config::host_serving_keys().contains(&key)
    }

    async fn empty(&self, table: &Table) -> Result<()> {
        let mut delete = Delete::from(table.name.clone());
        if table.name == sc_config::CONFIG_TABLE {
            // The first user's token goes too: the accounts are back.
            let kept = EXCLUDED_CONFIG
                .iter()
                .map(|(key, _)| *key)
                .filter(|key| *key != sc_config::FIRST_USER_TOKEN)
                .chain(
                    sc_config::host_serving_keys()
                        .into_iter()
                        .filter(|key| self.is_hosts_setting(key)),
                )
                .map(|key| {
                    Expr::binary(
                        BinOp::Ne,
                        Expr::col(sc_config::store::COL_KEY),
                        Expr::lit(Value::Text(key.to_owned())),
                    )
                })
                .reduce(|all, one| Expr::binary(BinOp::And, all, one));
            if let Some(kept) = kept {
                delete = delete.filter(kept);
            }
        }
        self.catalog
            .primary(crate::BACKUP_TASKS)
            .query(&Statement::from(delete))
            .await?
            .try_collect()
            .await?;
        Ok(())
    }

    /// The backup's rows of `table`, a batch at a time.
    async fn fill(&self, table: &Table, report: &mut RestoreReport) {
        let name = &table.name;
        let path = rows_path(name);
        // A table newer than the backup: it starts empty.
        if !self.archive.contains(&path) {
            return;
        }
        if name == sc_config::ACME_CACHE_TABLE && !self.options.with_host_settings {
            if self.count(name).unwrap_or(0) > 0 {
                report
                    .left_out
                    .push("the certificates of the host the backup was taken on".to_owned());
            }
            return;
        }
        for migration in &self.missing {
            if let OnRestore::Unbridged { table, why } = migration.on_restore
                && table == name
            {
                report.skipped(format!(
                    "`{name}`: its rows are from before `{}`, and cannot be brought forward: \
                     {why}",
                    migration.id
                ));
                return;
            }
        }

        let mut seen = Differences::default();
        let mut hosts_settings = Vec::new();
        let mut inserted = 0;
        let mut lines = 0;
        let mut reader = self.archive.rows(&path);
        while let Some(batch) = reader.next_batch().await {
            let batch = match batch {
                Ok(batch) => batch,
                Err(e) => {
                    report.skipped(format!("rows of `{name}`: {}", e.causes()));
                    break;
                }
            };
            lines += batch.lines;
            for bad in &batch.bad {
                report.skipped(format!("a row of `{name}` in `{path}`, {bad}"));
            }
            let mut rows = batch.rows;
            rows.retain(|row| {
                let key = row.get(sc_config::store::COL_KEY).and_then(Json::as_str);
                match key.filter(|_| name == sc_config::CONFIG_TABLE) {
                    Some(key) if self.is_hosts_setting(key) => {
                        hosts_settings.push(format!("`{key}`"));
                        false
                    }
                    // Excluded by this release and not by the one that wrote it.
                    Some(key) => !EXCLUDED_CONFIG.iter().any(|(excluded, _)| *excluded == key),
                    None => true,
                }
            });
            for row in &mut rows {
                if let Json::Object(row) = row {
                    self.bring_forward(table, row, &mut seen);
                }
            }
            let (count, problems) = insert_rows(self.catalog, table, &rows).await;
            inserted += count;
            for (_, problem) in problems {
                report.skipped(format!("a row of `{name}`: {problem}"));
            }
        }
        if inserted > 0 {
            report.did(format!("{inserted} rows into `{name}`"));
        }
        if !hosts_settings.is_empty() {
            report.left_out.push(format!(
                "settings of the host the backup was taken on: {}",
                hosts_settings.join(", ")
            ));
        }
        for column in &seen.gone {
            report.left_out.push(format!(
                "the values of `{name}.{column}`, a column this release no longer has"
            ));
        }
        for column in &seen.new {
            report.did(format!(
                "`{name}.{column}`, which the backup does not have, with its default"
            ));
        }
        check_count(report, &path, &format!("`{name}`"), self.count(name), lines);
        rewind_identities(self.catalog, table, report).await;
    }

    fn count(&self, name: &str) -> Option<i64> {
        self.counts.get(name).and_then(Json::as_i64)
    }

    /// Make a backed-up row one this release would have stored here.
    fn bring_forward(&self, table: &Table, row: &mut Map<String, Json>, seen: &mut Differences) {
        for migration in &self.missing {
            if let OnRestore::Rows(change) = migration.on_restore {
                change(&table.name, row);
            }
        }
        for column in row.keys() {
            if table.field(column).is_none() && !seen.gone.contains(column) {
                seen.gone.insert(column.clone());
            }
        }
        for field in &table.fields {
            let column = &field.base.name;
            match row.get(column) {
                None if !field.is_calc() && !seen.new.contains(column) => {
                    seen.new.insert(column.clone());
                }
                // From when it could be empty: left to its default.
                Some(Json::Null) if field.required => {
                    row.remove(column);
                }
                _ => {}
            }
        }

        // Where things are on this host, which the first half has just decided.
        let here = match table.name.as_str() {
            sc_module::MODULES_TABLE => self.live(&self.modules, row, "id"),
            sc_catalog::FILE_STORES_TABLE => self.live(&self.stores, row, "name"),
            _ => None,
        };
        let places: &[&str] = match table.name.as_str() {
            sc_module::MODULES_TABLE => &["name", "location", "version"],
            _ => &["config", "attributes"],
        };
        if let Some(here) = here {
            for place in places {
                if let (Some(now), Some(slot)) = (here.get(*place), row.get_mut(*place)) {
                    *slot = now.clone();
                }
            }
        }
        if !self.key_files.is_empty()
            && matches!(
                table.name.as_str(),
                sc_catalog::FILE_STORES_TABLE | crate::everything::SYNC_TABLE
            )
        {
            for value in row.values_mut() {
                self.repoint_keys(value);
            }
        }
    }

    fn live<'r>(
        &self,
        rows: &'r BTreeMap<String, Map<String, Json>>,
        row: &Map<String, Json>,
        key: &str,
    ) -> Option<&'r Map<String, Json>> {
        rows.get(row.get(key)?.as_str()?)
    }

    /// Every path of a private key in `value`, to where the key is now.
    fn repoint_keys(&self, value: &mut Json) {
        match value {
            Json::String(text) => {
                if let Some(now) = self.key_files.get(text) {
                    text.clone_from(now);
                }
            }
            Json::Array(items) => items.iter_mut().for_each(|item| self.repoint_keys(item)),
            Json::Object(fields) => fields.values_mut().for_each(|item| self.repoint_keys(item)),
            _ => {}
        }
    }
}

/// The columns a backed-up table and the one here do not share.
#[derive(Default)]
struct Differences {
    /// In the backup alone.
    gone: BTreeSet<String>,
    /// Here alone.
    new: BTreeSet<String>,
}
