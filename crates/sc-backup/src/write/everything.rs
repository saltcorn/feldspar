//! The entries only a backup of the whole instance has: the rest of the system
//! tables and the data directory's files ([`crate::everything`]).

use std::collections::HashSet;
use std::path::Path;

use sc_catalog::access_records::ACCESS_RECORDS_TABLE;
use sc_error::Context as _;

use super::*;
use crate::everything::{
    DATA_DIRS, DataDir, EXCLUDED_CONFIG, KEYS_DIR, MANIFEST_KEY_FILES, MANIFEST_MIGRATIONS,
    MANIFEST_SYSTEM_TABLES, held_tables, rows_path,
};

/// Write them, answering the manifest's `everything` object and how many access
/// records there were.
pub(super) async fn write<W: Write + Seek>(
    catalog: &Catalog,
    data_dir: &Path,
    source: &mut RowSource<'_>,
    zip: &mut ZipBuilder<W>,
    gaps: &mut Gaps,
) -> Result<(Json, i64)> {
    let mut counts = Map::new();
    let mut access_records = 0;
    for table in held_tables(catalog)? {
        let filter = (table.name == sc_config::CONFIG_TABLE).then(kept_settings);
        // Row by row, whatever the table: `_fd_changes` can be larger than
        // everything else here together.
        let rows = write_table_rows(source, &table, filter, zip, &rows_path(&table.name), true)
            .await
            .with_context(|| format!("the rows of `{}`", table.name))?;
        if table.name == ACCESS_RECORDS_TABLE {
            access_records = rows;
        }
        counts.insert(table.name.clone(), json!(rows));
    }

    for dir in &DATA_DIRS {
        write_data_dir(dir, data_dir, zip, gaps).await?;
    }
    let key_files = write_key_files(catalog, data_dir, zip, gaps).await?;

    let status = sc_migrate::status(catalog.primary(crate::BACKUP_TASKS).as_ref()).await?;
    let migrations: std::collections::BTreeSet<String> = status
        .applied
        .into_iter()
        .map(|applied| applied.id)
        .collect();
    let manifest = json!({
        MANIFEST_MIGRATIONS: migrations,
        MANIFEST_SYSTEM_TABLES: counts,
        MANIFEST_KEY_FILES: key_files,
    });
    Ok((manifest, access_records))
}

/// The `_fd_config` rows that go in: every setting not on
/// [`EXCLUDED_CONFIG`].
fn kept_settings() -> Expr {
    EXCLUDED_CONFIG
        .iter()
        .map(|(key, _)| {
            Expr::binary(
                BinOp::Ne,
                Expr::col(sc_config::store::COL_KEY),
                Expr::lit(Value::Text((*key).to_owned())),
            )
        })
        .reduce(|all, one| Expr::binary(BinOp::And, all, one))
        .unwrap_or_else(|| Expr::lit(Value::Bool(true)))
}

/// One directory of the data directory, whole. One that is not there has
/// nothing in it.
async fn write_data_dir<W: Write + Seek>(
    dir: &DataDir,
    data_dir: &Path,
    zip: &mut ZipBuilder<W>,
    gaps: &mut Gaps,
) -> Result<()> {
    let path = dir.path(data_dir);
    if !path.exists() {
        return Ok(());
    }
    let what = |file: &str| format!("the {} `{}`", dir.what, path.join(file).display());
    let listed = match sc_files::LocalFileStore::new(dir.name.to_owned(), &path) {
        Ok(store) => walk(&store, |_| false, true, &mut |file, e| {
            gaps.skipped.push(format!("{}: {}", what(file), e.causes()));
        })
        .await
        .map(|listed| (store, listed)),
        Err(e) => Err(e),
    };
    let (store, listed) = match listed {
        Ok(found) => found,
        Err(e) => return gaps.unreadable(&format!("{}s", what("")), e),
    };
    for (file, size) in listed {
        let entry = format!("{}{file}", dir.prefix());
        let copied = match store.open_read(&file, None).await {
            Ok(reader) => {
                let copied = copy_file(reader, &file, size, zip, &entry).await?;
                if copied.is_err() {
                    gaps.cut_off.push(entry);
                }
                copied
            }
            Err(e) => Err(e),
        };
        if let Err(e) = copied {
            gaps.unreadable(&what(file.as_str()), e)?;
        }
    }
    Ok(())
}

/// The private keys the git file stores and the sync link are reached with,
/// answering which file of the zip's `data/keys/` each path in the rows means.
///
/// The rows hold absolute paths, and mean nothing on the server a restore
/// writes to. A key generated here is in the data directory's `keys` and is in
/// the zip already; one an administrator put somewhere else is added.
async fn write_key_files<W: Write + Seek>(
    catalog: &Catalog,
    data_dir: &Path,
    zip: &mut ZipBuilder<W>,
    gaps: &mut Gaps,
) -> Result<Map<String, Json>> {
    let keys_dir = KEYS_DIR.path(data_dir);
    let mut named = Map::new();
    let mut seen = HashSet::new();
    for path in key_paths(catalog).await? {
        if !seen.insert(path.clone()) {
            continue;
        }
        if let Ok(inside) = Path::new(&path).strip_prefix(&keys_dir) {
            named.insert(path.clone(), json!(inside.to_string_lossy()));
            continue;
        }
        // A key is a few hundred bytes, so it is read whole.
        match tokio::fs::read(&path).await {
            Ok(bytes) => {
                let file = Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let file = format!("from-elsewhere/{}/{file}", named.len());
                let entry = format!("{}{file}", KEYS_DIR.prefix());
                zip.start_file(&entry, &file, Some(bytes.len() as u64))?;
                zip.write_chunk(&entry, &bytes)?;
                named.insert(path, json!(file));
            }
            Err(e) => gaps.unreadable(
                &format!("the {} `{path}`", KEYS_DIR.what),
                Error::file(e.to_string()),
            )?,
        }
    }
    Ok(named)
}

/// The path of every private key a git file store or the sync link names.
async fn key_paths(catalog: &Catalog) -> Result<Vec<String>> {
    let mut paths: Vec<String> = list_file_stores(catalog)
        .await?
        .iter()
        .filter_map(|def| def.config.get(sc_files::CFG_KEY_PATH)?.as_str())
        .map(str::to_owned)
        .collect();
    // `sc-sync` is above this crate, so its one row is read by name.
    if let Some(link) = catalog.get(crate::everything::SYNC_TABLE)? {
        let select =
            Select::from(Source::table(link.name.clone())).columns(vec![Projection::all()]);
        for row in catalog
            .primary(crate::BACKUP_TASKS)
            .query(&Statement::from(select))
            .await?
            .try_collect()
            .await?
        {
            if let Some(Value::Text(path)) = row.get(crate::everything::SYNC_CREDENTIAL) {
                paths.push(path.clone());
            }
        }
    }
    // The link keeps a user name in the same column for a remote reached with a
    // token.
    paths.retain(|path| Path::new(path).is_absolute());
    Ok(paths)
}
