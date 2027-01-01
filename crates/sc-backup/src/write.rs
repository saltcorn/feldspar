//! Writing a backup: the selection in, a zip out.
//!
//! Everything here is a read, so nothing in this file can damage an
//! installation — which is why it is worth keeping the writing separate from the
//! restoring even though they share a layout.
//!
//! Two things it does *not* do, deliberately:
//!
//! - **It does not redact.** A file store's backend settings, an LLM provider's
//!   API key and the SSL private key are written as they are stored. A backup with the private key replaced by
//!   the redaction sentinel would restore an installation that cannot serve HTTPS,
//!   and one with a store's credentials removed would restore a store that cannot
//!   connect. The zip is therefore as sensitive as the database, and the dialog
//!   says so where the admin chooses.
//!
//! And one thing it does, which shapes the rest: **it streams, into a file.**
//! Memory is bounded by about the largest row plus the I/O buffers, whatever
//! the size of the installation. That rules out the obvious arrangement — read a
//! table, serialise it, add it to a zip in memory — and is what a 43 MB `bytea`
//! table taking 3.4 GB to back up taught. So:
//!
//! - The zip is written to a [`std::fs::File`] ([`write_backup_to`]) or straight
//!   down a pipe ([`write_backup_stream`]), never to a buffer. The callers
//!   spool it to disk and serve, rename or send that file — or, for
//!   `feldspar backup -`, hand it to whatever reads stdout.
//! - A table's rows are taken off the database one at a time
//!   ([`sc_db::Transaction::query_streamed`]) and written one compact JSON line
//!   each as they arrive ([`write_table_rows`]), whatever their size and whether
//!   or not the table has a key. A model's fits are written the same way
//!   ([`write_fits`]).
//! - A file store's files are copied a chunk at a time, and a file that is
//!   already compressed (a video, an image, a zip) is stored rather than
//!   deflated again ([`already_compressed`]).
//! - On Postgres every row is read through **one snapshot**
//!   ([`sc_db::DatabaseDriver::begin_snapshot`]), so a table read last is
//!   consistent with the one read first and the foreign keys between them line
//!   up — `pg_dump`'s arrangement, and the answer to "what if a table changes
//!   underneath a half-written file".

mod everything;

use std::io::{Seek, Write};

use futures::TryStreamExt;
use sc_access::rows;
use sc_catalog::{Catalog, FIELD_META_TABLE, Table, list_field_meta_for_table, list_file_stores};
use sc_db::{RowStream, Transaction};
use sc_error::{Error, Result};
use sc_files::{FileStore, StorePath};
use sc_query::{BinOp, Expr, OrderBy, Projection, Select, Source, Statement, Value};
use serde_json::{Map, Value as Json, json};
use tokio::io::AsyncReadExt;
use zip::write::{FileOptions, SimpleFileOptions};

use super::everything::{MANIFEST_CUT_OFF, MANIFEST_EVERYTHING};
use super::values;
use super::{
    Available, Item, MANIFEST_FILE, MANIFEST_SECRETS_KEY, SECRETS_KEY_FILE, SSL_SECTION, Selection,
};
use crate::codec::{
    agent_json, application_json, backup_db_connection_json, backup_file_meta_json,
    backup_llm_provider_json, backup_model_json, backup_module_json, backup_store_def_json,
    backup_stream_json, constraint_json, field_json, library_item_json, page_json, role_json,
    table_json, trigger_json, trigger_table, view_json,
};

/// What can be included in a backup of this server, right now.
///
/// The `users` table is **not** among the tables: user accounts are the Users
/// choice, which carries the table's rows (password hashes included) along with
/// the roles they point at, the role grants they hold (`role_grants`) and their
/// LLM credits (`credit_*`), which are left out of the tables for the same
/// reason. Offering it twice would let an admin tick "users" and
/// untick the `users` table and get something incoherent.
///
/// Tables on another database connection are not among them either: the
/// connection is.
pub async fn available(catalog: &Catalog) -> Result<Available> {
    let mut tables = Vec::new();
    for table in catalog.tables()? {
        if table.is_system()
            || table.name == sc_auth::USERS_TABLE
            || table.name == sc_auth::ROLE_GRANTS_TABLE
            || super::CREDIT_ROWS_FILES
                .iter()
                .any(|(name, _)| table.name == *name)
        {
            continue;
        }
        // A table on another database is that database's to back up: the
        // connection travels (passwords and all) and brings its tables back
        // with it, and a restore that wrote this archive's rows into a live
        // external database would be writing somewhere the admin never chose.
        if table.database != sc_catalog::DbId::primary() {
            continue;
        }
        let count = rows::count_rows(
            catalog,
            &table,
            sc_catalog::Unchecked::system("backup: count rows"),
        )
        .await
        .unwrap_or(0);
        tables.push(
            Item::new(table.name.clone())
                .labelled(table.label.clone())
                .counting(count),
        );
    }

    let apps = sc_app::list_applications(catalog).await?;
    let applications = apps
        .iter()
        .map(|app| Item::new(app.subdomain.clone()).labelled(app.name.clone()))
        .collect();
    // Over every application: views and pages are one choice each, and travel
    // inside whichever applications are chosen.
    let (mut views, mut pages) = (0, 0);
    for app in &apps {
        views += views_of(catalog, app).await?.len();
        pages += pages_of(catalog, app).await?.len();
    }

    // Defined stores, not merely connected ones: a store whose directory is not
    // mounted right now is still a definition worth backing up, and its files
    // simply come out empty. The count is left unknown — answering it would mean
    // walking every store every time the dialog opens.
    let file_stores = list_file_stores(catalog)
        .await?
        .iter()
        .map(|def| Item::new(def.name.clone()).labelled(def.description.clone()))
        .collect();

    let users = match catalog.get(sc_auth::USERS_TABLE)? {
        Some(users) => rows::count_rows(
            catalog,
            &users,
            sc_catalog::Unchecked::system("backup: count rows"),
        )
        .await
        .unwrap_or(0),
        None => 0,
    };

    let modules = if has_table(catalog, sc_module::MODULES_TABLE)? {
        count(sc_module::list_modules(catalog).await?.len())
    } else {
        0
    };
    let db_connections = if has_table(catalog, sc_catalog::DB_CONNECTIONS_TABLE)? {
        count(sc_catalog::list_db_connections(catalog).await?.len())
    } else {
        0
    };
    let streams = if has_table(catalog, sc_stream::STREAMS_TABLE)? {
        count(sc_stream::list_streams(catalog).await?.len())
    } else {
        0
    };
    let datasets = if has_table(catalog, sc_dataset::DATASETS_TABLE)? {
        count(sc_dataset::list_datasets(catalog).await?.len())
    } else {
        0
    };
    let workspaces = if has_table(catalog, sc_analytics::WORKSPACES_TABLE)? {
        count(sc_analytics::list_workspaces(catalog).await?.len())
    } else {
        0
    };
    let (models, fits) = if has_table(catalog, sc_model::MODELS_TABLE)? {
        let models = sc_model::list_models(catalog).await?;
        let mut fits = 0;
        for model in &models {
            fits += kept_fits(&mut RowSource::Direct(catalog), model)
                .await?
                .len();
        }
        (count(models.len()), count(fits))
    } else {
        (0, 0)
    };

    Ok(Available {
        tables,
        applications,
        file_stores,
        users,
        modules,
        db_connections,
        streams,
        datasets,
        models,
        workspaces,
        fits,
        // MCP servers travel with the providers (TODO-agent-skills AS4.5):
        // their headers are secrets of the same kind as an API key.
        llm_providers: if has_table(catalog, sc_llm::LLM_PROVIDERS_TABLE)? {
            count(stored_llm_providers(catalog).await?.len())
        } else {
            0
        } + count(stored_mcp_servers(catalog).await?.len()),
        agents: i64::try_from(sc_agent::list_agents(catalog).await?.len()).unwrap_or(i64::MAX),
        code_libraries: if has_table(catalog, sc_catalog::CODE_LIBRARIES_TABLE)? {
            count(sc_catalog::list_code_libraries(catalog).await?.len())
        } else {
            0
        },
        // Bootstrapped by `serve` rather than at connect, so a database no server
        // has run on yet — one a `feldspar backup` can be pointed at — has none.
        triggers: if has_table(catalog, sc_action::TRIGGERS_TABLE)? {
            count(sc_action::list_triggers(catalog).await?.len())
        } else {
            0
        },
        views: i64::try_from(views).unwrap_or(i64::MAX),
        pages: i64::try_from(pages).unwrap_or(i64::MAX),
        // There is always an SSL section to include, even when every value in it
        // is the default — "serve plain HTTP" is a setting an admin may well want
        // restored onto a copy of a production server.
        ssl: true,
        // Likewise every other section: "no SMTP server" is a setting too.
        settings: true,
        access_records: i64::try_from(sc_catalog::access_records::count(catalog).await?)
            .unwrap_or(i64::MAX),
    })
}

/// A length as a count.
fn count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Whether a system table has been bootstrapped on this server. A server that
/// never ran the feature has no rows to back up, rather than an error.
fn has_table(catalog: &Catalog, name: &str) -> Result<bool> {
    Ok(catalog.get(name)?.is_some())
}

/// The fits of `model` a backup carries, newest first: every one that finished,
/// fitted or failed. One still fitting has no result yet, and the boot reap
/// would mark it failed on the server it was restored to anyway.
///
/// Only their ids: a fit's row holds its whole serialised state, which can be
/// large, and a model keeps every fit it ever had.
async fn kept_fits(source: &mut RowSource<'_>, model: &sc_model::Model) -> Result<Vec<uuid::Uuid>> {
    let mut select = Select::from(Source::table(sc_model::INSTANCES_TABLE))
        .columns(vec![Projection::expr(Expr::col("id"))])
        .filter(Expr::binary(
            BinOp::And,
            Expr::col("model").eq(Expr::lit(model.id.0)),
            Expr::binary(
                BinOp::Ne,
                Expr::col("status"),
                Expr::lit(sc_model::FitStatus::Fitting.as_str()),
            ),
        ));
    select.order = vec![OrderBy::desc(Expr::col("created"))];
    let mut rows = source.query(&Statement::from(select)).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.try_next().await? {
        match row.get("id") {
            Some(Value::Uuid(id)) => ids.push(*id),
            other => {
                return Err(Error::msg(format!(
                    "a fit of model `{}` has the id {other:?}, which is not a uuid",
                    model.name
                )));
            }
        }
    }
    Ok(ids)
}

/// Write the zip for `selection` into `file`, returning its length and what it
/// left out ([`Written`]).
///
/// The file is the whole answer: what went into it is *in* it, in the
/// manifest, which is the same thing a restore reads back with
/// [`inspect`](super::inspect). A second copy of that record travelling beside the
/// file would be a second copy to keep true.
///
/// The zip writes are synchronous calls into a buffered file — the page cache —
/// made from async code, as the in-memory writes they replaced were.
///
/// With a `password`, every entry is encrypted with WinZip AES-256 (see
/// [`entry_options`]); the entry *names* stay readable, as in every zip.
pub async fn write_backup_to(
    catalog: &Catalog,
    selection: &Selection,
    password: Option<&str>,
    file: std::fs::File,
) -> Result<Written> {
    write_file(catalog, selection, None, password, file).await
}

/// [`write_backup_to`], for a backup of the whole instance
/// ([`crate::everything`]). Nothing is selected: it is everything that is not
/// on the exclusion lists there.
///
/// What cannot be read is left out and named in [`Written::skipped`], where an
/// ordinary backup fails for some of it: the caller asked for everything, so
/// **anything in `skipped` means this backup is incomplete**, and should end in
/// a failure of its own with the file kept.
///
/// `data_dir` is the instance's data directory, whose deploy keys and
/// checklist screenshots go in.
pub async fn write_everything_to(
    catalog: &Catalog,
    data_dir: &std::path::Path,
    password: Option<&str>,
    file: std::fs::File,
) -> Result<Written> {
    let selection = whole_instance(catalog).await?;
    write_file(catalog, &selection, Some(data_dir), password, file).await
}

/// The ordinary part of a backup of everything: all of it. The access records
/// are written with the other system tables ([`everything::write`]).
async fn whole_instance(catalog: &Catalog) -> Result<Selection> {
    Ok(Selection {
        access_records: false,
        ssl: true,
        ..Selection::everything(&available(catalog).await?)
    })
}

/// `everything` is the data directory of an instance backed up whole, and
/// `None` for an ordinary backup.
async fn write_file(
    catalog: &Catalog,
    selection: &Selection,
    everything: Option<&std::path::Path>,
    password: Option<&str>,
    file: std::fs::File,
) -> Result<Written> {
    let zip =
        ZipBuilder::new(std::io::BufWriter::with_capacity(OUT_BUFFER, file)).encrypted(password)?;
    let (file, skipped) = write_archive(catalog, selection, everything, zip).await?;
    let file = file
        .into_inner()
        .map_err(|e| zip_error("the archive", &e.error().to_string()))?;
    // On disk before anyone is told it is there: the CLI and the scheduler
    // rename it into place next, and a rename can reach the disk first.
    file.sync_all()
        .map_err(|e| zip_error("the archive", &e.to_string()))?;
    let size = file
        .metadata()
        .map(|m| m.len())
        .map_err(|e| zip_error("the archive", &e.to_string()))?;
    Ok(Written { size, skipped })
}

/// Write the zip for `selection` into `out`, which need not seek — a pipe,
/// stdout — returning its length and what it left out. `feldspar backup -` is this, for a caller
/// that streams the backup on to S3 without a copy on disk.
///
/// The same entries and the same bounded memory as [`write_backup_to`]. What
/// a writer that cannot go back changes is only where each entry's CRC and
/// sizes go: into a data descriptor after its bytes rather than into its local
/// header, which every unzip reads through the central directory anyway.
pub async fn write_backup_stream<W: Write>(
    catalog: &Catalog,
    selection: &Selection,
    password: Option<&str>,
    out: W,
) -> Result<Written> {
    write_stream(catalog, selection, None, password, out).await
}

/// [`write_everything_to`], into a writer that need not seek, as
/// [`write_backup_stream`] is [`write_backup_to`].
pub async fn write_everything_stream<W: Write>(
    catalog: &Catalog,
    data_dir: &std::path::Path,
    password: Option<&str>,
    out: W,
) -> Result<Written> {
    let selection = whole_instance(catalog).await?;
    write_stream(catalog, &selection, Some(data_dir), password, out).await
}

async fn write_stream<W: Write>(
    catalog: &Catalog,
    selection: &Selection,
    everything: Option<&std::path::Path>,
    password: Option<&str>,
    out: W,
) -> Result<Written> {
    let zip = ZipBuilder::new_stream(std::io::BufWriter::with_capacity(OUT_BUFFER, out))
        .encrypted(password)?;
    let (mut out, skipped) = write_archive(catalog, selection, everything, zip).await?;
    let size = out
        .stream_position()
        .map_err(|e| zip_error("the archive", &e.to_string()))?;
    out.flush()
        .map_err(|e| zip_error("the archive", &e.to_string()))?;
    Ok(Written { size, skipped })
}

/// The buffer between the zip writer and the file or pipe it writes to.
const OUT_BUFFER: usize = 256 * 1024;

/// What writing a backup produced: its length, and what it left out.
#[derive(Debug, Clone, Default)]
pub struct Written {
    /// The archive's length in bytes.
    pub size: u64,
    /// One line per thing left out because it could not be read, saying what
    /// and why — the manifest's `skipped`. Empty when nothing was.
    pub skipped: Vec<String>,
}

/// What could not be read, and whether the backup goes on without it.
#[derive(Default)]
struct Gaps {
    /// Whether this is a backup of everything, which leaves out what it cannot
    /// read and says so, rather than failing.
    everything: bool,
    /// One line each: what was left out, and why.
    skipped: Vec<String>,
    /// The entries whose file could only be read in part. A zip cannot take an
    /// entry back, so the manifest names them and a restore passes them over.
    cut_off: Vec<String>,
}

impl Gaps {
    fn skip(&mut self, line: impl Into<String>) {
        self.skipped.push(line.into());
    }

    /// Something could not be read. A backup of everything names it and goes
    /// on; an ordinary one stops here.
    fn unreadable(&mut self, what: &str, error: Error) -> Result<()> {
        if !self.everything {
            return Err(error);
        }
        self.skip(format!("{what}: {}", error.causes()));
        Ok(())
    }
}

/// Every entry of `selection` into `zip`, returning the writer it finished
/// and what was left out.
async fn write_archive<W: Write + Seek>(
    catalog: &Catalog,
    selection: &Selection,
    everything: Option<&std::path::Path>,
    mut zip: ZipBuilder<W>,
) -> Result<(W, Vec<String>)> {
    // Before the snapshot, which would not see what is written after it.
    if selection.access_records || everything.is_some() {
        sc_catalog::access_records::flush_access_records(catalog).await;
    }
    let mut source = RowSource::open(catalog).await?;
    let skipped = write_entries(catalog, selection, everything, &mut source, &mut zip).await?;
    source.finish().await;
    Ok((zip.finish()?, skipped))
}

#[allow(clippy::too_many_lines)]
async fn write_entries<W: Write + Seek>(
    catalog: &Catalog,
    selection: &Selection,
    everything: Option<&std::path::Path>,
    source: &mut RowSource<'_>,
    zip: &mut ZipBuilder<W>,
) -> Result<Vec<String>> {
    let mut contents = Available::default();
    // What was left out because it could not be read, one line each.
    let mut gaps = Gaps {
        everything: everything.is_some(),
        ..Gaps::default()
    };
    // Whether a table's rows went in with Secret values in them, which is
    // what decides whether the key goes in too.
    let mut sealed_rows = false;

    // --- tables: the overlay, the columns, and the rows ---------------------
    let rls = catalog.primary_info().capabilities().row_level_security;
    let has_field_meta = catalog.get(FIELD_META_TABLE)?.is_some();
    for name in &selection.tables {
        let table = catalog.require(name)?;
        let metas = if has_field_meta {
            list_field_meta_for_table(catalog, &table.name).await?
        } else {
            Vec::new()
        };
        let fields: Vec<Json> = table
            .fields
            .iter()
            .map(|f| {
                let description = metas
                    .iter()
                    .find(|m| m.field_name == f.base.name)
                    .map(|m| m.description.clone())
                    .unwrap_or_default();
                field_json(f, &description)
            })
            .collect();
        // The constraints go in the backup for the reason the fields do: a
        // restore that recreated the columns and not the rules would hand back a
        // table that accepts what the original refused, and say nothing about it
        // (§5.1). They are *read* off the table, so what is written is what the
        // database has — including a constraint somebody added by hand.
        let constraints: Vec<Json> = table.constraints.iter().map(constraint_json).collect();
        zip.json(
            &format!("tables/{name}/table.json"),
            &json!({
                // A backup is an archive, not a screen: its `table.json` is
                // read back by a restore and by a person grepping it, so it is
                // written in the source language whatever the admin who pressed
                // the button reads (§16.1).
                "table": table_json(catalog, &table, rls, &sc_i18n::Locale::source()),
                "fields": fields,
                "constraints": constraints,
            }),
        )?;

        let mut count = None;
        if selection.includes_data(name) {
            sealed_rows |= sc_catalog::secrets::has_secrets(&table);
            count = Some(
                write_table_rows(
                    source,
                    &table,
                    None,
                    zip,
                    &format!("tables/{name}/rows.ndjson"),
                    true,
                )
                .await?,
            );
        }
        contents.tables.push({
            let item = Item::new(table.name.clone()).labelled(table.label.clone());
            match count {
                Some(count) => item.counting(count),
                None => item,
            }
        });
    }

    // --- applications -------------------------------------------------------
    // Whether one of them is an identity provider, whose keys then go too.
    let mut provider_chosen = false;
    for app in sc_app::list_applications(catalog).await? {
        if !selection.includes_application(&app.subdomain) {
            continue;
        }
        zip.json(
            &format!("applications/{}.json", app.subdomain),
            &application_json(&app),
        )?;
        contents
            .applications
            .push(Item::new(app.subdomain.clone()).labelled(app.name.clone()));
        // A Saltcorn UI application's content is rows rather than a source tree,
        // so without these a restored one would serve nothing.
        if selection.views {
            // The library travels with the views, the choice that places its
            // items, and only a Saltcorn UI application has one (TODO "The
            // builder" §8).
            if app.framework.name == sc_viewpattern::SALTCORN_UI_FRAMEWORK {
                let library: Vec<Json> = library_of(catalog, &app)
                    .await?
                    .iter()
                    .map(library_item_json)
                    .collect();
                zip.json(
                    &format!("applications/{}/library.json", app.subdomain),
                    &Json::Array(library),
                )?;
            }
            let views: Vec<Json> = views_of(catalog, &app)
                .await?
                .iter()
                .map(view_json)
                .collect();
            contents.views += i64::try_from(views.len()).unwrap_or(i64::MAX);
            zip.json(
                &format!("applications/{}/views.json", app.subdomain),
                &Json::Array(views),
            )?;
        }
        if selection.pages {
            let pages: Vec<Json> = pages_of(catalog, &app)
                .await?
                .iter()
                .map(page_json)
                .collect();
            contents.pages += i64::try_from(pages.len()).unwrap_or(i64::MAX);
            zip.json(
                &format!("applications/{}/pages.json", app.subdomain),
                &Json::Array(pages),
            )?;
        }
        // A Saltcorn UI application's translations are rows, so they travel
        // here; a code application's are files in its repository, and travel
        // with its file store.
        if let Some(catalogues) = row_translations(catalog, &app).await? {
            zip.json(
                &format!("applications/{}/translations.json", app.subdomain),
                &catalogues,
            )?;
        }
        // An identity provider's clients travel with it (TODO IP1), secret
        // hashes and all, so its relying parties go on signing in.
        if catalog.get(sc_auth::OAUTH_CLIENTS_TABLE)?.is_some() {
            let clients = sc_auth::export_oauth_clients(catalog, app.id.0).await?;
            if !clients.is_empty() {
                zip.json(
                    &format!("applications/{}/oauth-clients.json", app.subdomain),
                    &Json::Array(clients),
                )?;
            }
        }
        provider_chosen |= app.identity_provider;
    }
    // …and so do its signing keys, still sealed, which is why the key that
    // opens them goes in too: tokens a relying party holds go on verifying.
    if provider_chosen && catalog.get(sc_auth::OIDC_KEYS_TABLE)?.is_some() {
        let keys = sc_auth::export_signing_keys(catalog).await?;
        if !keys.is_empty() {
            zip.json(super::OIDC_KEYS_FILE, &Json::Array(keys))?;
            sealed_rows = true;
        }
    }

    // --- file stores: the definition, the metadata, and the bytes -----------
    for def in list_file_stores(catalog).await? {
        if !selection.includes_store(&def.name) {
            continue;
        }
        let dir = format!("file-stores/{}", def.name);
        let mut files = Vec::new();
        // A defined store that is not connected right now backs up as its
        // definition and no files, rather than failing the whole backup: the
        // definition is the part that is hard to recreate by hand. That its
        // files are not here is said, as each file's absence is.
        //
        // Likewise one file the store cannot name or open — a name on disk the
        // path rules refuse, one that is not UTF-8, one removed since it was
        // listed — is left out and named in the manifest's `skipped`, rather
        // than costing the tenant its whole backup (#47). Each caller says so
        // in its own way ([`Written::skipped`]).
        match catalog.require_file_store(&def.name, crate::BACKUP_TASKS) {
            Ok(store) => {
                files = write_store_files(store.as_ref(), &def.name, &dir, zip, &mut gaps).await?;
            }
            Err(e) => gaps.skip(format!(
                "the files of file store `{}`, which is not connected: {}",
                def.name,
                e.causes()
            )),
        }
        let count = i64::try_from(files.len()).unwrap_or(i64::MAX);
        zip.json(
            &format!("{dir}/store.json"),
            &json!({ "definition": backup_store_def_json(&def), "files": files }),
        )?;
        contents.file_stores.push(
            Item::new(def.name.clone())
                .labelled(def.description.clone())
                .counting(count),
        );
    }

    // --- users and the roles they point at ----------------------------------
    //
    // One directory, because a user without their role is a foreign key pointing
    // at nothing: `users.json` for the roles and the admin-added columns,
    // `rows.ndjson` beside it for the accounts. The rows are the table's own —
    // **including `password_hash`**, which is the difference between a restored
    // installation people can sign in to and one where every account needs a
    // new password. A hash is what the database holds and what a restore has to
    // put back.
    if selection.users {
        let users_table = catalog.require(sc_auth::USERS_TABLE)?;
        contents.users =
            write_table_rows(source, &users_table, None, zip, super::USER_ROWS_FILE, true).await?;
        // The grants the accounts hold: a subscription's, a trial's, an
        // admin's comp. Theirs, so with them.
        if let Some(grants) = catalog.get(sc_auth::ROLE_GRANTS_TABLE)? {
            write_table_rows(
                source,
                &grants,
                None,
                zip,
                super::ROLE_GRANT_ROWS_FILE,
                false,
            )
            .await?;
        }
        // Their LLM credits, likewise: a balance is theirs.
        for (name, path) in super::CREDIT_ROWS_FILES {
            if let Some(ledger) = catalog.get(name)? {
                write_table_rows(source, &ledger, None, zip, path, false).await?;
            }
        }
        let roles: Vec<Json> = sc_auth::list_roles(catalog)
            .await?
            .iter()
            .map(role_json)
            .collect();
        // The columns an admin added to the users table (§7.1 invites them to),
        // and only those: the five the system owns are created by the bootstrap on
        // any server worth restoring onto. Without this the rows would arrive
        // carrying a `nickname` no column accepts, and the restore would drop that
        // value silently — a row is inserted with the columns the table has.
        let metas = if has_field_meta {
            list_field_meta_for_table(catalog, &users_table.name).await?
        } else {
            Vec::new()
        };
        let fields: Vec<Json> = users_table
            .fields
            .iter()
            .filter(|f| !sc_auth::is_system_user_column(&f.base.name))
            .map(|f| {
                let description = metas
                    .iter()
                    .find(|m| m.field_name == f.base.name)
                    .map(|m| m.description.clone())
                    .unwrap_or_default();
                field_json(f, &description)
            })
            .collect();
        zip.json(
            super::USERS_FILE,
            &json!({ "roles": roles, "fields": fields }),
        )?;
    }

    // --- modules -----------------------------------------------------------
    //
    // The rows, not the installed packages: a restore reinstalls each from where
    // it came, which is what an install already does, and a `node_modules` tree
    // in a zip would be built for the machine that took the backup.
    //
    // **A local module's source directory goes in with it** — a module built on
    // the server (an agent writing an integration with a legacy system, say) has
    // no registry to come back from, and a path on this machine means nothing on
    // the one restoring. Its dependencies are not: the install puts them back.
    if selection.modules && has_table(catalog, sc_module::MODULES_TABLE)? {
        let mut modules = Vec::new();
        for module in sc_module::list_modules(catalog).await? {
            let mut value = backup_module_json(&module);
            if module.source == sc_module::ModuleSource::Local
                && let Some(package) = write_module_source(&module, zip, &mut gaps).await?
                && let Json::Object(obj) = &mut value
            {
                obj.insert("package".into(), package);
            }
            modules.push(value);
        }
        contents.modules = count(modules.len());
        zip.json("modules.json", &Json::Array(modules))?;
    }

    // --- connections to other databases ------------------------------------
    if selection.db_connections && has_table(catalog, sc_catalog::DB_CONNECTIONS_TABLE)? {
        let connections: Vec<Json> = sc_catalog::list_db_connections(catalog)
            .await?
            .iter()
            .map(backup_db_connection_json)
            .collect();
        contents.db_connections = count(connections.len());
        zip.json("db-connections.json", &Json::Array(connections))?;
    }

    // --- streams -----------------------------------------------------------
    if selection.streams && has_table(catalog, sc_stream::STREAMS_TABLE)? {
        let streams: Vec<Json> = sc_stream::list_streams(catalog)
            .await?
            .iter()
            .map(backup_stream_json)
            .collect();
        contents.streams = count(streams.len());
        zip.json("streams.json", &Json::Array(streams))?;
    }

    // --- analytics: datasets, models, workspaces, and the fits -------------
    if selection.analytics {
        write_analytics(catalog, selection, source, zip, &mut contents).await?;
    }

    // --- LLM providers, each with its models --------------------------------
    //
    // One entry rather than two, because a model is a row *of* its provider —
    // the same model name under two providers is two models — and a model
    // restored without its provider has nothing to belong to. The API keys are
    // in it (see the module comment): an agent is only restored if its provider
    // validates, and a provider without its key does not.
    if selection.llm_providers && has_table(catalog, sc_llm::LLM_PROVIDERS_TABLE)? {
        let mut providers = Vec::new();
        for def in stored_llm_providers(catalog).await? {
            let models = sc_llm::list_llm_models(catalog, &def).await?;
            providers.push(backup_llm_provider_json(&def, &models));
        }
        contents.llm_providers = i64::try_from(providers.len()).unwrap_or(i64::MAX);
        zip.json("llm-providers.json", &Json::Array(providers))?;
    }
    // The MCP servers, headers included, beside the providers and under the
    // same choice (TODO-agent-skills AS4.5).
    if selection.llm_providers {
        let servers: Vec<Json> = stored_mcp_servers(catalog)
            .await?
            .iter()
            .map(crate::codec::backup_server_json)
            .collect();
        contents.llm_providers += i64::try_from(servers.len()).unwrap_or(i64::MAX);
        zip.json("mcp-servers.json", &Json::Array(servers))?;
    }

    // --- agents -------------------------------------------------------------
    if selection.agents {
        let agents: Vec<Json> = sc_agent::list_agents(catalog)
            .await?
            .iter()
            .map(|agent| agent_json(agent, None))
            .collect();
        contents.agents = i64::try_from(agents.len()).unwrap_or(i64::MAX);
        zip.json("agents.json", &Json::Array(agents))?;
    }

    // --- code libraries (TODO F3) ---------------------------------------------
    // The admin list's own shape, without the "used by" that is recomputed
    // wherever it is restored.
    if selection.code_libraries {
        let libraries: Vec<Json> = sc_catalog::list_code_libraries(catalog)
            .await?
            .iter()
            .map(|library| sc_app::code_library_json(library, None, None))
            .collect();
        contents.code_libraries = i64::try_from(libraries.len()).unwrap_or(i64::MAX);
        zip.json("code-libraries.json", &Json::Array(libraries))?;
    }

    // --- triggers ----------------------------------------------------------
    if selection.triggers {
        let has_versions = has_table(catalog, sc_workflow::VERSIONS_TABLE)?;
        let mut triggers = Vec::new();
        for trigger in sc_action::list_triggers(catalog).await? {
            if !selection.includes_trigger(trigger_table(&trigger)) {
                continue;
            }
            let mut value = trigger_json(&trigger, None);
            // A workflow's steps are not on the trigger row: they are its
            // current version (§10.3), and a workflow restored without them is
            // one that refuses to run. Only the current one — the history is
            // there for runs to pin to, and runs are not backed up.
            if has_versions
                && let Some(workflow) = sc_workflow::current_workflow(catalog, trigger.id).await?
                && let Json::Object(map) = &mut value
            {
                map.insert(
                    "workflow".to_owned(),
                    serde_json::to_value(&workflow)
                        .map_err(|e| Error::msg(format!("workflow `{}`: {e}", trigger.name)))?,
                );
            }
            triggers.push(value);
        }
        contents.triggers = i64::try_from(triggers.len()).unwrap_or(i64::MAX);
        zip.json("triggers.json", &Json::Array(triggers))?;
    }

    // --- the SSL settings ---------------------------------------------------
    if selection.ssl {
        let stored = sc_config::all_config(catalog).await?;
        let mut values = Map::new();
        for field in sc_config::config_sections()
            .iter()
            .filter(|section| section.name == SSL_SECTION)
            .flat_map(|section| section.fields.iter())
        {
            if let Some(value) = stored.get(field.key()) {
                values.insert(field.key().to_owned(), value.clone());
            }
        }
        contents.ssl = true;
        zip.json("settings/ssl.json", &Json::Object(values))?;
    }

    // --- every other settings section, one file each ------------------------
    if selection.settings {
        let stored = sc_config::all_config(catalog).await?;
        for section in sc_config::config_sections()
            .iter()
            .filter(|section| section.name != SSL_SECTION)
        {
            let mut values = Map::new();
            // Where the admin UI is served is this host's, as its TLS settings
            // are: restored onto another host it would move that host's admin
            // UI to a name nobody pointed at it.
            for field in section
                .fields
                .iter()
                .filter(|field| field.key() != sc_config::ADMIN_SUBDOMAIN)
            {
                if let Some(value) = stored.get(field.key()) {
                    values.insert(field.key().to_owned(), value.clone());
                }
            }
            zip.json(
                &format!("settings/{}.json", section.name),
                &Json::Object(values),
            )?;
        }
        // The key PDFs are sealed with (TODO-pdf PD4.3) is a setting: still
        // sealed, so the key that opens it goes too.
        let seal_keys = sc_api::pdf_seal_keys::export_seal_keys(catalog).await?;
        if !seal_keys.is_empty() {
            zip.json(super::PDF_SEAL_KEYS_FILE, &Json::Array(seal_keys))?;
            sealed_rows = true;
        }
        contents.settings = true;
    }

    // --- access records (§14.13), only when ticked ---------------------------
    // Personal data about who read which row: the default leaves them out.
    if selection.access_records
        && let Some(records) = catalog.get(sc_catalog::access_records::ACCESS_RECORDS_TABLE)?
    {
        contents.access_records = write_table_rows(
            source,
            &records,
            None,
            zip,
            super::ACCESS_RECORDS_FILE,
            true,
        )
        .await?;
        if let Some(gaps) = catalog.get(sc_catalog::access_records::ACCESS_RECORD_GAPS_TABLE)? {
            write_table_rows(
                source,
                &gaps,
                None,
                zip,
                super::ACCESS_RECORD_GAPS_FILE,
                false,
            )
            .await?;
        }
    }

    // --- the rest of the instance, for a backup of everything ----------------
    let mut whole = None;
    if let Some(data_dir) = everything {
        let (manifest, access_records) =
            everything::write(catalog, data_dir, source, zip, &mut gaps).await?;
        whole = Some(manifest);
        contents.access_records = access_records;
        // The system tables hold sealed values, and values hashed with the key.
        sealed_rows = true;
    }

    // The key the Secret values were sealed with, so a restore — onto this
    // server after a disaster, or onto another — opens them without anyone
    // typing a password in again. Which means **this file can decrypt them**:
    // a backup holding Secret fields is as sensitive as the secrets are.
    if sealed_rows {
        let key = catalog.secret_key()?;
        zip.start_file(SECRETS_KEY_FILE, "secrets.key", Some(32))?;
        zip.write_chunk(SECRETS_KEY_FILE, &key.to_bytes())?;
    }

    // The manifest goes in last so it can describe what was actually written —
    // a store that turned out to be unreachable, a table whose rows were left
    // out — rather than what was asked for.
    zip.json(
        MANIFEST_FILE,
        &json!({
            MANIFEST_SECRETS_KEY: sealed_rows.then_some(SECRETS_KEY_FILE),
            "format": super::FORMAT,
            "version": super::FORMAT_VERSION,
            // What wrote it, as Saltcorn 1 records `saltcorn_version` in its own
            // `backup-info.json`: the layout version says how to read the file,
            // this says which build produced it, which is the question asked of an
            // archive that turns up later with something unexpected in it.
            "feldspar_version": super::PRODUCT_VERSION,
            "created_at": chrono::Utc::now().to_rfc3339(),
            // One line for a person — the restore dialog shows it, so an admin
            // about to press Restore can see what they picked up.
            "source": format!("Feldspar {}", super::PRODUCT_VERSION),
            "contents": contents.to_json(),
            // Only a backup of everything has it, which is how a full restore
            // knows one.
            MANIFEST_EVERYTHING: whole,
            // Each thing that was left out because it could not be read, and
            // why; absent when nothing was.
            "skipped": (!gaps.skipped.is_empty()).then_some(&gaps.skipped),
            MANIFEST_CUT_OFF: (!gaps.cut_off.is_empty()).then_some(&gaps.cut_off),
        }),
    )?;
    Ok(gaps.skipped)
}

/// Datasets, models and workspaces — and, when chosen, the models' fits.
///
/// Datasets are written in the order a restore can save them in, every base
/// before the datasets built on it, so the restore does not have to sort.
async fn write_analytics<W: Write + Seek>(
    catalog: &Catalog,
    selection: &Selection,
    source: &mut RowSource<'_>,
    zip: &mut ZipBuilder<W>,
    contents: &mut Available,
) -> Result<()> {
    if has_table(catalog, sc_dataset::DATASETS_TABLE)? {
        let datasets = bases_first(sc_dataset::list_datasets(catalog).await?);
        contents.datasets = count(datasets.len());
        let datasets: Vec<Json> = datasets
            .iter()
            .map(|def| serde_json::to_value(def).map_err(|e| Error::msg(e.to_string())))
            .collect::<Result<_>>()?;
        zip.json("analytics/datasets.json", &Json::Array(datasets))?;
    }
    if has_table(catalog, sc_model::MODELS_TABLE)? {
        let models = sc_model::list_models(catalog).await?;
        let mut out = Vec::with_capacity(models.len());
        for model in &models {
            out.push(backup_model_json(catalog, model).await?);
        }
        contents.models = count(out.len());
        zip.json("analytics/models.json", &Json::Array(out))?;

        if selection.fits {
            contents.fits = write_fits(catalog, &models, source, zip).await?;
        }
    }
    if has_table(catalog, sc_analytics::WORKSPACES_TABLE)? {
        let workspaces: Vec<Json> = sc_analytics::list_workspaces(catalog)
            .await?
            .iter()
            .map(crate::codec::workspace_json)
            .collect();
        contents.workspaces = count(workspaces.len());
        zip.json("analytics/workspaces.json", &Json::Array(workspaces))?;
    }
    Ok(())
}

/// Datasets ordered so that each comes after the dataset it is built on. A
/// dataset whose base is missing, or in a cycle, goes at the end, where the
/// restore will report it.
fn bases_first(mut pending: Vec<sc_dataset::DatasetDef>) -> Vec<sc_dataset::DatasetDef> {
    let mut ordered: Vec<sc_dataset::DatasetDef> = Vec::with_capacity(pending.len());
    loop {
        let before = pending.len();
        let mut rest = Vec::new();
        for def in pending {
            let ready = match &def.base {
                sc_dataset::Base::Table { .. } => true,
                sc_dataset::Base::Dataset { dataset } => ordered.iter().any(|d| d.id == *dataset),
            };
            if ready {
                ordered.push(def);
            } else {
                rest.push(def);
            }
        }
        pending = rest;
        if pending.is_empty() || pending.len() == before {
            break;
        }
    }
    ordered.extend(pending);
    ordered
}

/// The kept fits of `models`, returning how many there were: their rows and
/// their output frames as `analytics/fits.json`, and each one's draws as an
/// entry of rows of its own.
///
/// `fits.json` is one document, `{ "instances": [ … ], "outputs": [ … ] }`, but
/// is never held as one: a serialised fit can be many megabytes, so each row is
/// read, written and dropped before the next.
async fn write_fits<W: Write + Seek>(
    catalog: &Catalog,
    models: &[sc_model::Model],
    source: &mut RowSource<'_>,
    zip: &mut ZipBuilder<W>,
) -> Result<i64> {
    const PATH: &str = "analytics/fits.json";
    let mut fits = Vec::new();
    for model in models {
        fits.extend(kept_fits(source, model).await?);
    }

    zip.start_rows(PATH)?;
    zip.write_chunk(PATH, b"{\"instances\": [\n")?;
    let written =
        write_array_rows(source, zip, PATH, sc_model::INSTANCES_TABLE, "id", &fits).await?;
    zip.write_chunk(PATH, b"],\n\"outputs\": [\n")?;
    write_array_rows(
        source,
        zip,
        PATH,
        sc_model::OUTPUTS_TABLE,
        "instance",
        &fits,
    )
    .await?;
    zip.write_chunk(PATH, b"]}\n")?;

    for fit in &fits {
        write_table_rows(
            source,
            &catalog.require(sc_model::DRAWS_TABLE)?,
            Some(Expr::col("instance").eq(Expr::lit(*fit))),
            zip,
            &format!("analytics/draws/{fit}.ndjson"),
            false,
        )
        .await?;
    }
    Ok(written)
}

/// The rows of a system table whose `column` is one of `ids`, in the order of
/// `ids`, as the elements of the JSON array the entry at `path` is in the middle
/// of. Returns how many there were.
async fn write_array_rows<W: Write + Seek>(
    source: &mut RowSource<'_>,
    zip: &mut ZipBuilder<W>,
    path: &str,
    table: &str,
    column: &str,
    ids: &[uuid::Uuid],
) -> Result<i64> {
    let mut count = 0;
    for id in ids {
        let select = Select::from(Source::table(table.to_owned()))
            .columns(vec![Projection::all()])
            .filter(Expr::col(column).eq(Expr::lit(*id)));
        let mut rows = source.query(&Statement::from(select)).await?;
        while let Some(row) = rows.try_next().await? {
            if count > 0 {
                zip.write_chunk(path, b",")?;
            }
            zip.row(&values::row_to_json(&row))?;
            count += 1;
        }
    }
    Ok(count)
}

/// A Saltcorn UI application's translations, `{ locale: catalogue }` — `None`
/// for a code application, whose catalogues are files in its repository, and
/// for a server that has never stored a translation.
async fn row_translations(catalog: &Catalog, app: &sc_app::Application) -> Result<Option<Json>> {
    if sc_app::app_source_from_config(&app.framework).is_ok()
        || !has_table(catalog, sc_app::TRANSLATIONS_TABLE)?
    {
        return Ok(None);
    }
    use sc_app::CatalogStore;
    let store = sc_app::RowCatalogStore::new(app.id);
    let mut out = Map::new();
    for locale in store.locales(catalog).await? {
        if let Some(messages) = store.load(catalog, &locale).await? {
            out.insert(locale.as_str().to_owned(), messages.to_json());
        }
    }
    Ok(Some(Json::Object(out)))
}

/// An application's views — none on a database whose views table was never
/// bootstrapped, which is a server that has never served a Saltcorn UI app.
async fn views_of(
    catalog: &Catalog,
    app: &sc_app::Application,
) -> Result<Vec<sc_viewpattern::View>> {
    if catalog.get(sc_viewpattern::VIEWS_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    sc_viewpattern::list_views(catalog, app.id).await
}

/// An application's pages, with [`views_of`]'s rule.
async fn pages_of(
    catalog: &Catalog,
    app: &sc_app::Application,
) -> Result<Vec<sc_viewpattern::Page>> {
    if catalog.get(sc_viewpattern::PAGES_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    sc_viewpattern::list_pages(catalog, app.id).await
}

/// An application's library items, with [`views_of`]'s rule.
async fn library_of(
    catalog: &Catalog,
    app: &sc_app::Application,
) -> Result<Vec<sc_viewpattern::LibraryItem>> {
    if catalog.get(sc_viewpattern::LIBRARY_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    sc_viewpattern::list_library(catalog, app.id).await
}

/// A file store's files, into `<dir>/files/`, answering the `files` entry of
/// its `store.json`.
///
/// One file the store cannot name or open — a name on disk the path rules
/// refuse, one that is not UTF-8, one removed since it was listed (a nightly
/// import tidying up as the backup runs) — is left out and handed to `skip`,
/// rather than costing the tenant its whole backup (#47). So is a directory
/// removed between the listing of its parent and its own ([`walk`]). The
/// reader is opened before the zip entry is started, so a file left out leaves
/// nothing half-written behind.
async fn write_store_files<W: Write + Seek>(
    store: &dyn sc_files::FileStore,
    name: &str,
    dir: &str,
    zip: &mut ZipBuilder<W>,
    gaps: &mut Gaps,
) -> Result<Vec<Json>> {
    let mut files = Vec::new();
    let named = |path: &str| format!("`{path}` in file store `{name}`");
    let listed = walk(
        store,
        super::is_installed_dependency,
        gaps.everything,
        &mut |path, e| {
            gaps.skipped
                .push(format!("{}: {}", named(path), e.causes()))
        },
    )
    .await;
    let listed = match listed {
        Ok(listed) => listed,
        Err(e) => {
            gaps.unreadable(&format!("the files of file store `{name}`"), e)?;
            return Ok(files);
        }
    };
    for (path, size) in listed {
        let reader = match store.open_read(&path, None).await {
            Ok(reader) => reader,
            Err(e) => {
                gaps.skip(format!("{}: {}", named(path.as_str()), e.causes()));
                continue;
            }
        };
        let entry = format!("{dir}/files/{path}");
        let written = match copy_file(reader, &path, size, zip, &entry).await? {
            Ok(written) => written,
            Err(e) => {
                gaps.cut_off.push(entry);
                gaps.unreadable(&named(path.as_str()), e)?;
                continue;
            }
        };
        let meta = store.get_meta(&path).await.unwrap_or_default();
        let mode = file_mode(store, &path);
        files.push(backup_file_meta_json(
            path.as_str(),
            Some(written),
            &meta,
            mode,
        ));
    }
    Ok(files)
}

/// A file's permission bits, where the store keeps it on disk and the platform
/// has them.
///
/// Only the `rwx` bits: setuid, setgid and sticky are not something a restore
/// should hand back to whoever restores the file.
#[cfg(unix)]
fn file_mode(store: &dyn sc_files::FileStore, path: &StorePath) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let local = store.local_path(path).ok()??;
    let meta = std::fs::metadata(local).ok()?;
    Some(meta.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn file_mode(_store: &dyn sc_files::FileStore, _path: &StorePath) -> Option<u32> {
    None
}

/// A local module's source directory, into `modules/<id>/files/`, answering
/// the `package` entry its `modules.json` item carries: where the files are and
/// what each one is (`{ prefix, files: [ { path, size, mode } ] }`).
///
/// `None` when the directory is not there to read — the module was installed
/// from a checkout since removed — which backs up as the row alone, as every
/// module did before: the restore then tries the path, and says so if it fails.
/// What is installed rather than written is left out ([`is_module_build_output`]).
async fn write_module_source<W: Write + Seek>(
    module: &sc_module::Module,
    zip: &mut ZipBuilder<W>,
    gaps: &mut Gaps,
) -> Result<Option<Json>> {
    let dir = std::path::Path::new(module.location.trim());
    let what = format!("the source of module `{}`", module.name);
    if !dir.is_dir() {
        gaps.skip(format!("{what}: `{}` is not a directory", dir.display()));
        return Ok(None);
    }
    let store = match sc_files::LocalFileStore::new(format!("module {}", module.name), dir) {
        Ok(store) => store,
        Err(e) => {
            gaps.skip(format!("{what}: {}", e.causes()));
            return Ok(None);
        }
    };
    let prefix = format!("{}{}/files/", super::MODULE_SOURCES_DIR, module.id.0);
    let mut files = Vec::new();
    // A module's source is code: one file missing from it restores a module
    // that does not run, so here a name the walk passes over is an error.
    let mut refused = None;
    let listed = walk(&store, is_module_build_output, false, &mut |_, e| {
        refused.get_or_insert(e);
    })
    .await;
    let listed = match (listed, refused) {
        (Ok(listed), None) => listed,
        (Err(e), _) | (_, Some(e)) => {
            gaps.unreadable(&what, e)?;
            return Ok(None);
        }
    };
    for (path, size) in listed {
        let copied = match store.open_read(&path, None).await {
            Ok(reader) => copy_file(reader, &path, size, zip, &format!("{prefix}{path}")).await?,
            Err(e) => Err(e),
        };
        let written = match copied {
            Ok(written) => written,
            Err(e) => {
                gaps.unreadable(&format!("{what} (`{path}`)"), e)?;
                return Ok(None);
            }
        };
        files.push(json!({
            "path": path.as_str(),
            "size": written,
            "mode": file_mode(&store, &path),
        }));
    }
    Ok(Some(json!({ "prefix": prefix, "files": files })))
}

/// What a module's source directory holds that is not its source: the
/// dependencies an install puts back (`node_modules`, a virtual environment),
/// compiled bytecode, and the repository history.
fn is_module_build_output(path: &str) -> bool {
    path.split('/').any(|part| {
        matches!(
            part,
            "node_modules" | ".git" | "__pycache__" | ".venv" | "venv"
        )
    })
}

/// Every file in a store, depth-first, as store-relative paths with the size
/// the listing gave (where it gave one).
///
/// Directories are not recorded: an empty directory carries no information a
/// restore could not recreate, and every non-empty one is implied by the paths of
/// the files in it. A path `skip` says yes to is not descended into — for a
/// file store, a `node_modules` or npm's cache
/// ([`super::is_installed_dependency`]).
///
/// An entry whose name is not a store path goes to `refused` and is passed
/// over, so one odd name does not stop the walk; so does a directory removed
/// between the listing of its parent and its own, and with `tolerant` any
/// other directory below the root that cannot be listed.
async fn walk(
    store: &dyn sc_files::FileStore,
    skip: fn(&str) -> bool,
    tolerant: bool,
    refused: &mut (dyn FnMut(&str, Error) + Send),
) -> Result<Vec<(StorePath, Option<u64>)>> {
    let mut out = Vec::new();
    let mut pending = vec![StorePath::root()];
    while let Some(dir) = pending.pop() {
        let entries = match store.list(&dir).await {
            Ok(entries) => entries,
            // A directory removed since its parent was listed: nothing in it
            // is there to back up any more, which is not the whole walk's
            // failure. The root missing is the store's, and stays an error.
            Err(e)
                if !dir.is_root()
                    && (tolerant || matches!(e.repr(), sc_error::Repr::NotFound(_))) =>
            {
                refused(dir.as_str(), e);
                continue;
            }
            Err(e) => return Err(e),
        };
        for entry in entries {
            if skip(&entry.path) {
                continue;
            }
            let path = match StorePath::parse(&entry.path) {
                Ok(path) => path,
                Err(e) => {
                    refused(&entry.path, e);
                    continue;
                }
            };
            if entry.is_dir {
                pending.push(path);
            } else {
                out.push((path, entry.size));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Where a backup reads rows from: one snapshot on a backend that has one, the
/// database itself otherwise ([`sc_db::DatabaseDriver::begin_snapshot`]).
enum RowSource<'a> {
    Snapshot(Box<dyn Transaction>),
    Direct(&'a Catalog),
}

impl<'a> RowSource<'a> {
    async fn open(catalog: &'a Catalog) -> Result<RowSource<'a>> {
        Ok(
            match catalog
                .primary(crate::BACKUP_TASKS)
                .begin_snapshot()
                .await?
            {
                Some(mut tx) => {
                    // A table under row-level security is FORCE'd, so its
                    // policies judge the backup's own reads too: with no caller
                    // context they admit no one, and the backup would hold only
                    // the rows the formula grants to nobody. The backup reads as
                    // the system (admin), whose role clears every policy's floor.
                    if catalog.primary_info().capabilities().row_level_security {
                        sc_catalog::set_caller_context(
                            tx.as_mut(),
                            &sc_catalog::Authority::system(
                                "backup: read every row of a table under row-level security",
                            )
                            .as_principal(),
                        )
                        .await?;
                    }
                    RowSource::Snapshot(tx)
                }
                None => RowSource::Direct(catalog),
            },
        )
    }

    /// Run `statement`, its rows read as they are taken. Take them all before
    /// the next query: a snapshot's connection is busy until then.
    async fn query(&mut self, statement: &Statement) -> Result<RowStream> {
        match self {
            RowSource::Snapshot(tx) => tx.query_streamed(statement).await,
            RowSource::Direct(catalog) => {
                catalog
                    .primary(crate::BACKUP_TASKS)
                    .query_streamed(statement)
                    .await
            }
        }
    }

    /// End the snapshot. It wrote nothing, so there is nothing to commit, and a
    /// failure to end it is the connection's problem, not the backup's.
    async fn finish(self) {
        if let RowSource::Snapshot(tx) = self {
            sc_db::abandon(tx).await;
        }
    }
}

/// How many rows one statement reads of a table with a key. Memory does not
/// depend on it: the rows of a page are streamed too.
const PAGE_ROWS: u64 = 1000;

/// Write the rows of `table` matching `filter` as one NDJSON entry at `path`,
/// returning how many there were.
///
/// Each row is written and dropped before the next is taken off the database,
/// so what is in memory is a few rows, whatever the table.
///
/// With a single primary key the rows are read in pages of [`PAGE_ROWS`], by
/// **keyset**: ordered by the key, each page starting after the last key of the
/// one before. The order is what makes two backups of an unchanged table the
/// same file. The pages are what makes it cheap: each walks the key's index
/// where one statement over the whole table would sort it, and costs the same
/// however far into the table it is (an `OFFSET` would rescan everything it
/// skips).
///
/// A table with no single key has no order to page by and is read with one
/// statement.
///
/// `always` writes the entry even when there are no rows — a table's rows file,
/// which says "this table was empty" — rather than leaving it out, as a fit with
/// no draws does.
async fn write_table_rows<W: Write + Seek>(
    source: &mut RowSource<'_>,
    table: &Table,
    filter: Option<Expr>,
    zip: &mut ZipBuilder<W>,
    path: &str,
    always: bool,
) -> Result<i64> {
    let pk = rows::single_pk(table).ok();
    let mut after: Option<Value> = None;
    let mut count: i64 = 0;
    let mut started = false;
    if always {
        zip.start_rows(path)?;
        started = true;
    }
    loop {
        let mut select =
            Select::from(Source::table(table.name.clone())).columns(vec![Projection::all()]);
        let mut condition = filter.clone();
        if let Some(pk) = &pk {
            if let Some(last) = &after {
                let past = Expr::binary(BinOp::Gt, Expr::col(pk.clone()), Expr::lit(last.clone()));
                condition = Some(match condition {
                    Some(filter) => Expr::binary(BinOp::And, filter, past),
                    None => past,
                });
            }
            select.order = vec![OrderBy::asc(Expr::col(pk.clone()))];
            select.limit = Some(PAGE_ROWS);
        }
        select.filter = condition;
        let mut page = source.query(&Statement::from(select)).await?;
        let mut read: u64 = 0;
        let mut last_key = None;
        let mut packings = Vec::new();
        while let Some(row) = page.try_next().await? {
            if !started {
                zip.start_rows(path)?;
                started = true;
            }
            if read == 0 {
                packings = values::packings(table, row.columns());
            }
            zip.row(&values::packed_row_to_json(&packings, &row))?;
            read += 1;
            count += 1;
            // The last row's key is all the next page needs of this one.
            if read == PAGE_ROWS
                && let Some(pk) = &pk
            {
                last_key = row.get(pk).cloned();
            }
        }
        let Some(pk) = &pk else {
            break;
        };
        if read < PAGE_ROWS {
            break;
        }
        after = match last_key {
            Some(Value::Null) | None => {
                return Err(Error::msg(format!(
                    "`{}` has a row with no `{pk}`, so its rows cannot be read in order",
                    table.name
                )));
            }
            last => last,
        };
    }
    Ok(count)
}

/// The size one read of a file store's file copies.
const CHUNK: usize = 64 * 1024;

/// Copy one store file, opened as `reader`, into the zip a chunk at a time,
/// returning its length.
///
/// The outer error is the zip's, which ends the backup; the inner one is the
/// file's, which leaves a cut-off entry in the zip for the caller to disown.
async fn copy_file<W: Write + Seek>(
    mut reader: sc_files::BoxAsyncRead,
    path: &StorePath,
    size: Option<u64>,
    zip: &mut ZipBuilder<W>,
    entry: &str,
) -> Result<Result<u64>> {
    zip.start_file(entry, path.as_str(), size)?;
    let mut buffer = vec![0u8; CHUNK];
    let mut written = 0;
    loop {
        let read = match reader.read(&mut buffer).await {
            Ok(read) => read,
            Err(e) => {
                return Ok(Err(Error::file(format!(
                    "reading `{path}` from its store: {e}"
                ))));
            }
        };
        if read == 0 {
            break;
        }
        zip.write_chunk(entry, &buffer[..read])?;
        written += read as u64;
    }
    Ok(Ok(written))
}

/// Whether a file's name says its bytes are compressed already — an image, a
/// recording, an archive, a web font, an office document (which is a zip).
///
/// Such a file is stored in the backup as it is: deflating a video costs CPU
/// for a few bytes at best. Everything else is deflated.
pub(super) fn already_compressed(path: &str) -> bool {
    const EXTENSIONS: &[&str] = &[
        // images
        "jpg", "jpeg", "png", "gif", "webp", "avif", "heic", "heif", "jxl",
        // audio and video
        "mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "mp4", "m4v", "mov", "mkv", "webm",
        "avi", "wmv", "mpg", "mpeg", "3gp", // archives
        "zip", "gz", "tgz", "xz", "txz", "zst", "bz2", "7z", "rar", "br", "lz4",
        // fonts
        "woff", "woff2", // office formats, which are zips
        "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "jar", "apk",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known)),
        _ => false,
    }
}

/// Past this size an entry is written with Zip64 sizes: a 32-bit size field
/// overflows at 4 GiB, and a writer that finds out half-way through cannot go
/// back. A little under, for the deflate stream's own overhead.
const ZIP64_FROM: u64 = 0xFFFF_0000;

/// A zip being written to a file.
///
/// Thin on purpose: it exists so the entry options are stated once and so the
/// callers above read as a list of what goes into a backup rather than as zip
/// plumbing.
struct ZipBuilder<W: Write + Seek> {
    zip: zip::ZipWriter<W>,
    /// One row's line, reused from row to row.
    line: Vec<u8>,
    /// The password every entry is encrypted with, when there is one.
    password: Option<sc_error::Secret<String>>,
}

/// The options for one entry: `method`, and AES-256 under `password` when
/// there is one.
///
/// WinZip AES (AE-2), not the original "ZipCrypto": AES is what 7-Zip, WinZip
/// and Keka open, and ZipCrypto is broken by a known-plaintext attack that
/// every backup — whose `manifest.json` begins `{"format"` — would hand an
/// attacker. Each entry gets its own random salt, so its own key, and an HMAC
/// that a reader checks before trusting a byte of it.
fn entry_options(
    password: Option<&str>,
    method: zip::CompressionMethod,
) -> FileOptions<'_, 'static, ()> {
    let options = SimpleFileOptions::default().compression_method(method);
    match password {
        Some(password) => options.with_aes_encryption(zip::AesMode::Aes256, password),
        None => options,
    }
}

impl<W: Write> ZipBuilder<zip::write::StreamWriter<W>> {
    /// A zip written straight through to `out`, never seeking back.
    fn new_stream(out: W) -> ZipBuilder<zip::write::StreamWriter<W>> {
        ZipBuilder {
            zip: zip::ZipWriter::new_stream(out).set_auto_large_file(),
            line: Vec::new(),
            password: None,
        }
    }
}

impl<W: Write + Seek> ZipBuilder<W> {
    fn new(out: W) -> ZipBuilder<W> {
        ZipBuilder {
            zip: zip::ZipWriter::new(out).set_auto_large_file(),
            line: Vec::new(),
            password: None,
        }
    }

    /// Encrypt every entry with `password`. An empty one is refused rather
    /// than taken as none: a backup the admin believes is protected must be.
    fn encrypted(mut self, password: Option<&str>) -> Result<ZipBuilder<W>> {
        if let Some(password) = password {
            super::check_password(password)?;
            self.password = Some(password.into());
        }
        Ok(self)
    }

    /// Add a JSON entry, pretty-printed: a backup is a thing people open and
    /// read, and `git diff` on an unpacked one is a real way to answer "what
    /// changed".
    fn json(&mut self, path: &str, value: &Json) -> Result<()> {
        let options = entry_options(
            self.password.as_ref().map(sc_error::Secret::expose_str),
            zip::CompressionMethod::Deflated,
        );
        self.zip
            .start_file(path, options)
            .map_err(|e| zip_error(path, &e.to_string()))?;
        serde_json::to_writer_pretty(&mut self.zip, value)
            .map_err(|e| zip_error(path, &e.to_string()))
    }

    /// Start an NDJSON entry of rows. How long it will be is not known, so it
    /// is written with Zip64 sizes in case it passes 4 GiB.
    fn start_rows(&mut self, path: &str) -> Result<()> {
        let options = entry_options(
            self.password.as_ref().map(sc_error::Secret::expose_str),
            zip::CompressionMethod::Deflated,
        );
        self.zip
            .start_file(path, options.large_file(true))
            .map_err(|e| zip_error(path, &e.to_string()))
    }

    /// One row as one compact line of the entry started last. A UTF-8 string never contains a raw newline in JSON, so
    /// the newline is always the end of the row.
    fn row(&mut self, row: &Json) -> Result<()> {
        self.line.clear();
        serde_json::to_writer(&mut self.line, row)
            .map_err(|e| zip_error("a row", &e.to_string()))?;
        self.line.push(b'\n');
        self.zip
            .write_all(&self.line)
            .map_err(|e| zip_error("a row", &e.to_string()))?;
        // Large rows must not leave their largest line behind.
        if self.line.capacity() > 1024 * 1024 {
            self.line = Vec::new();
        }
        Ok(())
    }

    /// Start the entry for a store file named `name`, of `size` bytes where
    /// the store said.
    fn start_file(&mut self, path: &str, name: &str, size: Option<u64>) -> Result<()> {
        let method = if already_compressed(name) {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        let options = entry_options(
            self.password.as_ref().map(sc_error::Secret::expose_str),
            method,
        );
        let large = size.is_none_or(|size| size >= ZIP64_FROM);
        self.zip
            .start_file(path, options.large_file(large))
            .map_err(|e| zip_error(path, &e.to_string()))
    }

    fn write_chunk(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        self.zip
            .write_all(bytes)
            .map_err(|e| zip_error(path, &e.to_string()))
    }

    fn finish(self) -> Result<W> {
        self.zip
            .finish()
            .map_err(|e| zip_error("the archive", &e.to_string()))
    }
}

fn zip_error(path: &str, message: &str) -> Error {
    Error::msg(format!("could not write {path} into the backup: {message}"))
}

/// The LLM providers the admin added — not the one the configuration file
/// supplies, whose key is the operator's and stays in that file. An agent
/// naming it is restored onto an installation whose file supplies the same
/// name, and is reported unrestorable elsewhere, like any agent whose provider
/// is missing.
/// The MCP servers defined here; none when the table was never made.
async fn stored_mcp_servers(catalog: &Catalog) -> Result<Vec<sc_mcp::McpServerDef>> {
    if !has_table(catalog, sc_mcp::MCP_SERVERS_TABLE)? {
        return Ok(Vec::new());
    }
    sc_mcp::list_mcp_servers(catalog).await
}

async fn stored_llm_providers(catalog: &Catalog) -> Result<Vec<sc_llm::LlmProviderDef>> {
    Ok(sc_llm::list_llm_providers(catalog)
        .await?
        .into_iter()
        .filter(|def| !sc_llm::is_host_llm_provider(catalog, def.id))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Archive;
    use crate::spool::SpoolFile;

    #[test]
    fn a_file_is_stored_when_its_name_says_it_is_compressed_already() {
        for path in [
            "clips/intro.mp4",
            "photos/B.JPG",
            "dist/app.tar.gz",
            "fonts/inter.woff2",
            "report.docx",
            "archive.7z",
        ] {
            assert!(already_compressed(path), "{path} is stored");
        }
        for path in [
            "notes.txt",
            "data.csv",
            "index.html",
            "mp4",
            "dir/.gz",
            "dir.zip/readme",
            "app.js",
        ] {
            assert!(!already_compressed(path), "{path} is deflated");
        }
    }

    /// The central directory's general-purpose flags of the entry `name`.
    fn flags_of(zip: &[u8], name: &str) -> u16 {
        central_field(zip, name, 8)
    }

    /// The compression method `name`'s central directory entry records: 99
    /// for WinZip AES, whatever it wraps.
    fn method_of(zip: &[u8], name: &str) -> u16 {
        central_field(zip, name, 10)
    }

    /// The 16-bit field at `field` in `name`'s central directory entry.
    fn central_field(zip: &[u8], name: &str, field: usize) -> u16 {
        let mut at = 0;
        while let Some(offset) = zip[at..].windows(4).position(|w| w == b"PK\x01\x02") {
            let header = at + offset;
            let flags = u16::from_le_bytes([zip[header + field], zip[header + field + 1]]);
            let length = usize::from(u16::from_le_bytes([zip[header + 28], zip[header + 29]]));
            if &zip[header + 46..header + 46 + length] == name.as_bytes() {
                return flags;
            }
            at = header + 4;
        }
        panic!("no central directory entry for {name}");
    }

    /// A local store whose files are tidied away just after its root is
    /// listed: what a nightly import does to its temporary files while a
    /// backup of the instance is running.
    struct TidiedAfterListing {
        inner: sc_files::LocalFileStore,
        gone: Vec<std::path::PathBuf>,
    }

    #[async_trait::async_trait]
    impl sc_files::FileStore for TidiedAfterListing {
        fn name(&self) -> &str {
            self.inner.name()
        }
        async fn read(&self, path: &StorePath) -> Result<bytes::Bytes> {
            self.inner.read(path).await
        }
        async fn write(&self, path: &StorePath, data: bytes::Bytes) -> Result<()> {
            self.inner.write(path, data).await
        }
        async fn list(&self, dir: &StorePath) -> Result<Vec<sc_files::Entry>> {
            let entries = self.inner.list(dir).await?;
            if dir.is_root() {
                for gone in &self.gone {
                    if gone.is_dir() {
                        std::fs::remove_dir_all(gone).unwrap();
                    } else {
                        std::fs::remove_file(gone).unwrap();
                    }
                }
            }
            Ok(entries)
        }
        async fn mkdir(&self, path: &StorePath) -> Result<()> {
            self.inner.mkdir(path).await
        }
        async fn delete(&self, path: &StorePath) -> Result<bool> {
            self.inner.delete(path).await
        }
        async fn rename(&self, from: &StorePath, to: &StorePath) -> Result<()> {
            self.inner.rename(from, to).await
        }
        fn is_git_repo(&self) -> bool {
            false
        }
        async fn open_read(
            &self,
            path: &StorePath,
            range: Option<std::ops::Range<u64>>,
        ) -> Result<sc_files::BoxAsyncRead> {
            self.inner.open_read(path, range).await
        }
        async fn get_meta(&self, path: &StorePath) -> Result<sc_files::FileMeta> {
            self.inner.get_meta(path).await
        }
        async fn set_meta(&self, path: &StorePath, meta: &sc_files::FileMeta) -> Result<()> {
            self.inner.set_meta(path, meta).await
        }
    }

    /// A file deleted after the store was listed but before it was read, and a
    /// directory removed before the walk reached it, are left out and named,
    /// and the rest of the store is backed up: neither fails the backup.
    #[tokio::test]
    async fn a_file_or_directory_removed_during_the_backup_is_left_out() {
        let root = std::env::temp_dir().join(format!("sc-backup-tidied-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("tmp/batch")).unwrap();
        std::fs::create_dir_all(root.join("kept")).unwrap();
        std::fs::write(root.join("a.txt"), "first").unwrap();
        std::fs::write(root.join("z-late.txt"), "removed").unwrap();
        std::fs::write(root.join("tmp/batch/part.bin"), "removed").unwrap();
        std::fs::write(root.join("kept/b.txt"), "second").unwrap();
        let store = TidiedAfterListing {
            inner: sc_files::LocalFileStore::new("cases", &root).unwrap(),
            gone: vec![root.join("z-late.txt"), root.join("tmp")],
        };

        let spool = SpoolFile::new("backup");
        let mut zip = ZipBuilder::new(std::io::BufWriter::new(spool.create().unwrap()));
        let mut gaps = Gaps::default();
        let files = write_store_files(&store, "cases", "file-stores/cases", &mut zip, &mut gaps)
            .await
            .expect("the backup goes on past what was removed");
        let skipped = gaps.skipped;
        zip.finish().unwrap().into_inner().unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert_eq!(paths, ["a.txt", "kept/b.txt"]);
        assert_eq!(skipped.len(), 2, "{skipped:?}");
        assert!(
            skipped
                .iter()
                .any(|s| s.contains("`tmp`") && s.contains("file store `cases`")),
            "{skipped:?}"
        );
        assert!(
            skipped.iter().any(|s| s.contains("`z-late.txt`")),
            "{skipped:?}"
        );
        let archive = Archive::open_zip(spool.path(), None).unwrap();
        assert_eq!(
            archive.names_under("file-stores/cases/files/"),
            [
                "file-stores/cases/files/a.txt",
                "file-stores/cases/files/kept/b.txt"
            ]
        );
    }

    #[tokio::test]
    async fn what_the_builder_writes_the_archive_reads_back() {
        const NOTE: &str = "file-stores/s/files/Ærø/日本.txt";
        const VIDEO: &str = "file-stores/s/files/clip.mp4";
        let spool = SpoolFile::new("backup");
        let mut zip = ZipBuilder::new(std::io::BufWriter::new(spool.create().unwrap()));
        zip.json("manifest.json", &json!({ "a": 1 })).unwrap();
        zip.start_rows("tables/t/rows.ndjson").unwrap();
        for i in 0..3 {
            zip.row(&json!({ "id": i, "name": "Grüße" })).unwrap();
        }
        zip.start_file(NOTE, "Ærø/日本.txt", Some(5)).unwrap();
        zip.write_chunk(NOTE, b"hello").unwrap();
        zip.start_file(VIDEO, "clip.mp4", None).unwrap();
        zip.write_chunk(VIDEO, b"not really a video").unwrap();
        zip.finish().unwrap().into_inner().unwrap();

        // A non-ASCII name is flagged as UTF-8, so every unzip reads it as written.
        let bytes = std::fs::read(spool.path()).unwrap();
        assert_ne!(flags_of(&bytes, NOTE) & 0x0800, 0, "the UTF-8 flag");
        assert_eq!(flags_of(&bytes, VIDEO) & 0x0800, 0, "ASCII needs no flag");

        let archive = Archive::open_zip(spool.path(), None).unwrap();
        assert_eq!(archive.json("manifest.json").unwrap()["a"], 1);
        assert_eq!(
            archive.names_under("file-stores/s/files/"),
            vec![VIDEO.to_owned(), NOTE.to_owned()]
        );
        let mut reader = archive.rows("tables/t/rows.ndjson");
        let batch = reader.next_batch().await.unwrap().unwrap();
        assert_eq!(batch.rows.len(), 3);
        assert_eq!(batch.rows[2], json!({ "id": 2, "name": "Grüße" }));
        assert!(reader.next_batch().await.is_none());

        let mut zip = zip::ZipArchive::new(std::fs::File::open(spool.path()).unwrap()).unwrap();
        assert_eq!(
            zip.by_name(VIDEO).unwrap().compression(),
            zip::CompressionMethod::Stored
        );
        assert_eq!(
            zip.by_name(NOTE).unwrap().compression(),
            zip::CompressionMethod::Deflated
        );
    }

    /// A writer that cannot seek, as stdout piped to `aws s3 cp -` is.
    struct Pipe(Vec<u8>);

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_zip_streamed_down_a_pipe_reads_back_like_one_written_to_a_file() {
        const VIDEO: &str = "file-stores/s/files/clip.mp4";
        let mut zip = ZipBuilder::new_stream(Pipe(Vec::new()));
        zip.json("manifest.json", &json!({ "a": 1 })).unwrap();
        zip.start_rows("tables/t/rows.ndjson").unwrap();
        for i in 0..3 {
            zip.row(&json!({ "id": i })).unwrap();
        }
        // A size the store did not know, and one it did.
        zip.start_file(VIDEO, "clip.mp4", None).unwrap();
        zip.write_chunk(VIDEO, b"not really a video").unwrap();
        zip.start_file("file-stores/s/files/a.txt", "a.txt", Some(5))
            .unwrap();
        zip.write_chunk("file-stores/s/files/a.txt", b"hello")
            .unwrap();
        let mut out = zip.finish().unwrap();
        let length = out.stream_position().unwrap();
        let bytes = out.into_inner().0;
        assert_eq!(length, bytes.len() as u64, "the length is what was written");
        // Bit 3: the sizes follow each entry, as they must without a seek.
        assert_ne!(flags_of(&bytes, VIDEO) & 0x0008, 0, "a data descriptor");

        let spool = SpoolFile::new("backup");
        std::fs::write(spool.path(), &bytes).unwrap();
        let archive = Archive::open_zip(spool.path(), None).unwrap();
        assert_eq!(archive.json("manifest.json").unwrap()["a"], 1);
        let mut reader = archive.rows("tables/t/rows.ndjson");
        let batch = reader.next_batch().await.unwrap().unwrap();
        assert_eq!(
            batch.rows,
            vec![json!({ "id": 0 }), json!({ "id": 1 }), json!({ "id": 2 })]
        );
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(
            &mut zip.by_name("file-stores/s/files/a.txt").unwrap(),
            &mut text,
        )
        .unwrap();
        assert_eq!(text, "hello");
    }

    /// Write a small protected archive the way each kind of output does —
    /// a file, and a pipe — returning its bytes.
    fn protected_archive(streamed: bool, password: &str) -> Vec<u8> {
        fn fill<W: Write + Seek>(zip: &mut ZipBuilder<W>) {
            zip.json("manifest.json", &json!({ "format": "x" }))
                .unwrap();
            zip.start_rows("tables/t/rows.ndjson").unwrap();
            zip.row(&json!({ "id": 1 })).unwrap();
            zip.start_file("file-stores/s/files/clip.mp4", "clip.mp4", None)
                .unwrap();
            zip.write_chunk("file-stores/s/files/clip.mp4", b"frames")
                .unwrap();
        }
        if streamed {
            let mut zip = ZipBuilder::new_stream(Pipe(Vec::new()))
                .encrypted(Some(password))
                .unwrap();
            fill(&mut zip);
            zip.finish().unwrap().into_inner().0
        } else {
            let mut zip = ZipBuilder::new(std::io::Cursor::new(Vec::new()))
                .encrypted(Some(password))
                .unwrap();
            fill(&mut zip);
            zip.finish().unwrap().into_inner()
        }
    }

    /// A password encrypts every entry with AES-256 — stored and deflated,
    /// written to a file or down a pipe — and the archive reads back with the
    /// password and with nothing else.
    #[tokio::test]
    async fn a_password_encrypts_every_entry_with_aes() {
        for streamed in [false, true] {
            let bytes = protected_archive(streamed, "pässwörd");
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).unwrap();
            for i in 0..zip.len() {
                let name = zip.by_index_raw(i).unwrap().name().unwrap().into_owned();
                assert!(
                    zip.by_index_raw(i).unwrap().encrypted(),
                    "{name} is not encrypted"
                );
                // AES, not ZipCrypto: the method is AES's 99, wrapping the real one.
                assert_eq!(method_of(&bytes, &name), 99, "{name}");
            }
            assert!(zip.by_name("manifest.json").is_err());

            let spool = SpoolFile::new("backup");
            std::fs::write(spool.path(), &bytes).unwrap();
            assert!(super::super::is_encrypted(spool.path()).unwrap());
            let missing = Archive::open_zip(spool.path(), None).err().unwrap();
            assert!(missing.to_string().contains("password"), "{missing}");
            let wrong = Archive::open_zip(spool.path(), Some("password"))
                .err()
                .unwrap();
            assert!(wrong.to_string().contains("password"), "{wrong}");

            let archive = Archive::open_zip(spool.path(), Some("pässwörd")).unwrap();
            assert_eq!(archive.json("manifest.json").unwrap()["format"], "x");
            assert_eq!(
                archive.bytes("file-stores/s/files/clip.mp4").unwrap(),
                b"frames"
            );
            let mut reader = archive.rows("tables/t/rows.ndjson");
            let batch = reader.next_batch().await.unwrap().unwrap();
            assert_eq!(batch.rows, vec![json!({ "id": 1 })]);
        }
    }

    /// An unprotected archive opens whether or not a password is offered, and
    /// an empty password is refused when writing rather than taken as none.
    #[test]
    fn a_password_is_only_needed_where_there_is_one() {
        let spool = SpoolFile::new("backup");
        let mut zip = ZipBuilder::new(std::io::BufWriter::new(spool.create().unwrap()));
        zip.json("manifest.json", &json!({ "a": 1 })).unwrap();
        zip.finish().unwrap().into_inner().unwrap();
        assert!(!super::super::is_encrypted(spool.path()).unwrap());
        let archive = Archive::open_zip(spool.path(), Some("unneeded")).unwrap();
        assert_eq!(archive.json("manifest.json").unwrap()["a"], 1);

        assert!(
            ZipBuilder::new(std::io::Cursor::new(Vec::new()))
                .encrypted(Some(""))
                .is_err()
        );
    }
}
