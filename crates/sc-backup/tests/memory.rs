//! How much memory writing a backup takes, and restoring model fits from one: a
//! few rows' worth, whatever the tables look like.
//!
//! An installation's nightly backup was killed at its unit's 2 GB limit while
//! writing a 210 MB file, so this is measured rather than argued: a counting
//! allocator, some 50 MB of rows, and a limit well under that. The tests take
//! turns ([`alone`]), since they share the allocator.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    unsafe_code,
    reason = "a global allocator is an unsafe trait; this one counts and delegates"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};

use sc_backup::Selection;
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_query::{Statement, TrustedSql};
use sc_test_harness::{Teardown, TestServer};
use serde_json::Value as Json;

/// Bytes allocated and not freed, and the most there have been since
/// [`peak_of`] last started.
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

struct Counting;

fn grew(by: usize) {
    let by = isize::try_from(by).unwrap_or(isize::MAX);
    let live = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

fn shrank(by: usize) {
    LIVE.fetch_sub(isize::try_from(by).unwrap_or(isize::MAX), Ordering::Relaxed);
}

// SAFETY: every call goes to `System` with the arguments it came with; the
// counters touch no memory but their own.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grew(layout.size());
        // SAFETY: the caller's contract is `System`'s.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        shrank(layout.size());
        // SAFETY: `ptr` came from `System` through `alloc`, with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The rows of each large table: this many, of this many bytes.
const ROWS: usize = 100;
const ROW_BYTES: usize = 500_000;

/// The most a backup of them may hold at once. A row is in memory a few times
/// over (as it came, as a value, as JSON, as a line), and the next ones are on
/// their way.
const LIMIT: isize = 15_000_000;

/// One test at a time: the counters are the whole process's.
async fn alone() -> tokio::sync::MutexGuard<'static, ()> {
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    TURN.lock().await
}

/// A directory of a test's own, removed when it is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        sc_test_harness::sweep_stale_scratch("sc-backup-memory");
        let dir = std::env::temp_dir().join(format!(
            "sc-backup-memory-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The system tables every installation has, which a backup reads.
async fn system_tables(catalog: &Catalog) -> Result<()> {
    sc_auth::bootstrap(catalog).await?;
    sc_app::bootstrap(catalog).await?;
    sc_config::bootstrap(catalog).await?;
    sc_viewpattern::bootstrap(catalog).await?;
    sc_catalog::bootstrap_file_stores(catalog).await?;
    sc_catalog::bootstrap_table_meta(catalog).await?;
    sc_catalog::bootstrap_field_meta(catalog).await?;
    sc_llm::bootstrap_llm_providers(catalog).await?;
    sc_mcp::bootstrap_mcp_servers(catalog).await?;
    sc_agent::bootstrap_agents(catalog).await?;
    Ok(())
}

/// Back everything up to `file`, the fits included, returning the most memory
/// it held at once: what the dialog and the CLI do, the counts first.
async fn peak_of(catalog: &Catalog, file: &Path) -> Result<isize> {
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let available = sc_backup::available(catalog).await?;
    sc_backup::write_backup_to(
        catalog,
        &Selection::everything(&available),
        None,
        std::fs::File::create(file)?,
    )
    .await?;
    Ok(PEAK.load(Ordering::Relaxed) - before)
}

/// A model provider that is only ever named.
struct Stub;

#[async_trait::async_trait]
impl sc_model::ModelProvider for Stub {
    fn name(&self) -> &'static str {
        "stub"
    }
    fn description(&self) -> &'static str {
        "Fits nothing"
    }
    fn config_declaration(&self) -> Vec<sc_types::FormField> {
        Vec::new()
    }
    fn outcome_spec(&self) -> sc_model::OutcomeSpec {
        sc_model::OutcomeSpec::Regression {
            label: "label".to_owned(),
        }
    }
    async fn fit(
        &self,
        _frame: &sc_model::Frame,
        _config: &sc_types::Attrs,
        _hyperparameters: &sc_types::Attrs,
    ) -> Result<sc_model::FitResult> {
        Ok(sc_model::FitResult::new(Json::Null))
    }
    async fn predict(
        &self,
        _state: &Json,
        _frame: &sc_model::Frame,
    ) -> Result<Vec<sc_model::Prediction>> {
        Ok(Vec::new())
    }
}

/// An installation that restores models and nothing else it would be asked for.
struct Host {
    models: Arc<sc_model::ModelRegistry>,
}

impl Host {
    fn new() -> Result<Host> {
        let mut models = sc_model::ModelRegistry::new();
        models.register(Arc::new(Stub))?;
        Ok(Host {
            models: Arc::new(models),
        })
    }
}

fn not_here<T>() -> Result<T> {
    Err(sc_error::Error::invalid("this test restores only models"))
}

#[async_trait::async_trait]
impl sc_backup::RestoreHost for Host {
    fn agent_registry(&self) -> Result<Arc<sc_agent::AgentRegistry>> {
        not_here()
    }
    fn trigger_dispatcher(&self) -> Result<Arc<sc_action::TriggerDispatcher>> {
        not_here()
    }
    fn modules_installed(&self) -> Result<()> {
        not_here()
    }
    async fn install_module_package(
        &self,
        _language: sc_module::ModuleLanguage,
        _source: sc_module::ModuleSource,
        _location: &str,
    ) -> Result<sc_module::InstalledPackage> {
        not_here()
    }
    async fn reload_modules(&self) -> Result<()> {
        Ok(())
    }
    fn stream_registry(&self) -> Result<Arc<sc_stream::StreamRegistry>> {
        not_here()
    }
    async fn reload_streams(&self, _catalog: &Catalog) -> Result<bool> {
        Ok(false)
    }
    fn model_registry(&self) -> Result<Arc<sc_model::ModelRegistry>> {
        Ok(Arc::clone(&self.models))
    }
    async fn dataset_shape(&self, _dataset: &sc_model::Dataset) -> Option<sc_model::DatasetShape> {
        None
    }
    async fn build_and_mount(&self, _app: sc_app::Application) -> Result<sc_app::BuildReport> {
        not_here()
    }
}

/// The text of one entry of the zip at `file`.
fn entry(file: &Path, name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    let mut text = String::new();
    zip.by_name(name)
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// The rows of `table` in the zip at `file`.
fn rows_in(file: &Path, table: &str) -> Vec<Json> {
    entry(file, &format!("tables/{table}/rows.ndjson"))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[track_caller]
fn assert_small(peak: isize) {
    println!("{peak} bytes were held at most");
    assert!(
        peak < LIMIT,
        "{peak} bytes were held at once, over the {LIMIT} allowed"
    );
}

/// Every large row is in the backup, whole.
#[track_caller]
fn assert_large_rows(rows: &[Json]) {
    let whole = rows
        .iter()
        .filter(|row| row["body"].as_str().is_some_and(|b| b.len() == ROW_BYTES))
        .count();
    assert_eq!(whole, ROWS);
}

/// A table with no single-column key cannot be read in pages, and used to be
/// read whole.
#[tokio::test]
async fn a_table_without_a_key_is_not_held_in_memory() -> Result<()> {
    let _turn = alone().await;
    let server = TestServer::builder()
        .sql(format!(
            "CREATE TABLE logs (body text);
             INSERT INTO logs SELECT repeat('x', {ROW_BYTES}) FROM generate_series(1, {ROWS});
             CREATE TABLE parts (a int, b int, body text, PRIMARY KEY (a, b));
             INSERT INTO parts SELECT 1, n, repeat('x', {ROW_BYTES})
               FROM generate_series(1, {ROWS}) n"
        ))
        .build()
        .await?;
    system_tables(&server.catalog).await?;
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");
    assert_small(peak_of(&server.catalog, &file).await?);
    assert_large_rows(&rows_in(&file, "logs"));
    assert_large_rows(&rows_in(&file, "parts"));
    Ok(())
}

/// Pages used to be sized by the rows of the page before, so a small first row
/// meant a thousand large ones at once.
#[tokio::test]
async fn large_rows_after_a_small_one_are_not_held_in_memory() -> Result<()> {
    let _turn = alone().await;
    let server = TestServer::builder()
        .sql(format!(
            "CREATE TABLE docs (id int PRIMARY KEY, body text);
             INSERT INTO docs SELECT n, CASE WHEN n = 0 THEN '' ELSE repeat('x', {ROW_BYTES}) END
               FROM generate_series(0, {ROWS}) n"
        ))
        .build()
        .await?;
    system_tables(&server.catalog).await?;
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");
    assert_small(peak_of(&server.catalog, &file).await?);
    let rows = rows_in(&file, "docs");
    assert_eq!(rows.len(), ROWS + 1);
    assert_large_rows(&rows);
    Ok(())
}

/// Fits are one JSON document in the file, and are not one in memory: neither
/// written nor counted.
#[tokio::test]
async fn model_fits_are_not_held_in_memory() -> Result<()> {
    let _turn = alone().await;
    let server = TestServer::builder().build().await?;
    system_tables(&server.catalog).await?;
    let catalog = &server.catalog;
    sc_model::bootstrap_models(catalog).await?;
    sc_model::bootstrap_model_instances(catalog).await?;
    sc_model::bootstrap_model_draws(catalog).await?;
    // Half in the fits' rows, half in their output frames; and one still
    // fitting, which is not backed up.
    server
        .db
        .execute(&format!(
            "INSERT INTO _fd_models (id, name, table_name, provider, dataset, configuration,
                 hyperparameters, split, attributes)
             VALUES (gen_random_uuid(), 'm', 'users', 'linear_regression',
                 jsonb_build_object('dataset_id', gen_random_uuid()), '{{}}', '{{}}',
                 '{{\"train\": 1.0, \"validation\": 0.0, \"test\": 0.0, \"seed\": 1}}', '{{}}');
             INSERT INTO _fd_model_instances (id, model, name, status, created, active, state,
                 parameters, hyperparameters, attributes)
             SELECT gen_random_uuid(), m.id, 'fit ' || n,
                 CASE WHEN n = 0 THEN 'fitting' WHEN n = 1 THEN 'failed' ELSE 'fitted' END,
                 now() - n * interval '1 minute', false,
                 jsonb_build_object('weights', repeat('x', {ROW_BYTES})), '[]', '{{}}', '{{}}'
               FROM _fd_models m, generate_series(0, {half}) n;
             INSERT INTO _fd_model_outputs (id, instance, name, data)
             SELECT gen_random_uuid(), id, 'rows of ' || name,
                 jsonb_build_object('weights', repeat('x', {ROW_BYTES}))
               FROM _fd_model_instances",
            half = ROWS / 2,
        ))
        .await?;
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");
    assert_small(peak_of(catalog, &file).await?);

    let fits: Json = serde_json::from_str(&entry(&file, "analytics/fits.json")).unwrap();
    let names = |list: &str| -> Vec<String> {
        fits[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let newest_first =
        |prefix: &str| -> Vec<String> { (1..=ROWS / 2).map(|n| format!("{prefix}{n}")).collect() };
    assert_eq!(names("instances"), newest_first("fit "));
    assert_eq!(names("outputs"), newest_first("rows of fit "));
    assert_eq!(
        fits["instances"][0]["state"]["weights"]
            .as_str()
            .map(str::len),
        Some(ROW_BYTES)
    );
    let (contents, _) = sc_backup::inspect(&file, None)?;
    assert_eq!(contents.fits, i64::try_from(ROWS / 2).unwrap());
    Ok(())
}

/// A server with a `houses` table and what a model needs.
async fn model_server() -> Result<TestServer> {
    let server = TestServer::builder()
        .sql("CREATE TABLE houses (id int PRIMARY KEY, price float8, area float8)")
        .build()
        .await?;
    system_tables(&server.catalog).await?;
    sc_model::bootstrap_models(&server.catalog).await?;
    sc_model::bootstrap_model_instances(&server.catalog).await?;
    sc_model::bootstrap_model_draws(&server.catalog).await?;
    Ok(server)
}

/// Nor are they one when they are restored: each goes in as it is read, with
/// its output frame, wherever in the document that is.
#[tokio::test]
async fn restored_model_fits_are_not_held_in_memory() -> Result<()> {
    let _turn = alone().await;
    let source = model_server().await?;
    let host = Host::new()?;
    let model = sc_model::Model::new(
        "prices",
        "stub",
        sc_model::Dataset::new("houses")
            .column("price", "price")
            .column("area", "area"),
    );
    sc_model::save_model(&source.catalog, &host.models, &model, None).await?;
    let half = ROWS / 2;
    source
        .db
        .execute(&format!(
            "INSERT INTO _fd_model_instances (id, model, name, status, created, active, state,
                 parameters, hyperparameters, attributes)
             SELECT gen_random_uuid(), '{}', 'fit ' || n, 'fitted',
                 now() - n * interval '1 minute', false,
                 jsonb_build_object('weights', repeat('x', {ROW_BYTES})), '[]', '{{}}', '{{}}'
               FROM generate_series(1, {half}) n;
             INSERT INTO _fd_model_outputs (id, instance, name, data)
             SELECT gen_random_uuid(), id, 'rows of ' || name,
                 jsonb_build_object('weights', repeat('x', {ROW_BYTES}))
               FROM _fd_model_instances",
            model.id.0,
        ))
        .await?;
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");
    let selection = Selection {
        analytics: true,
        fits: true,
        ..Selection::default()
    };
    sc_backup::write_backup_to(
        &source.catalog,
        &selection,
        None,
        std::fs::File::create(&file)?,
    )
    .await?;

    let target = model_server().await?;
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let report = sc_backup::restore_backup(
        &target.catalog,
        &host,
        &file,
        None,
        &selection,
        sc_catalog::Editor::Delegated("a test"),
    )
    .await?;
    assert_small(PEAK.load(Ordering::Relaxed) - before);
    assert!(
        report
            .restored
            .iter()
            .any(|line| line == &format!("model fits: {half} fits")),
        "{report:?}"
    );
    let row = target
        .db
        .client()
        .await?
        .query_one(
            "SELECT count(*) FROM _fd_model_instances i
               JOIN _fd_model_outputs o ON o.instance = i.id AND o.name = 'rows of ' || i.name
              WHERE length(i.state->>'weights') = $1 AND length(o.data->>'weights') = $1",
            &[&i32::try_from(ROW_BYTES).unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, i64>(0), i64::try_from(half).unwrap());
    Ok(())
}

/// The document is valid with nothing in it: fits asked for, of a server that has
/// none.
#[tokio::test]
async fn a_backup_of_no_fits_has_an_empty_document() -> Result<()> {
    let _turn = alone().await;
    let server = TestServer::builder().build().await?;
    system_tables(&server.catalog).await?;
    sc_model::bootstrap_models(&server.catalog).await?;
    sc_model::bootstrap_model_instances(&server.catalog).await?;
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");
    let selection = Selection {
        analytics: true,
        fits: true,
        ..Selection::default()
    };
    sc_backup::write_backup_to(
        &server.catalog,
        &selection,
        None,
        std::fs::File::create(&file)?,
    )
    .await?;
    let fits: Json = serde_json::from_str(&entry(&file, "analytics/fits.json")).unwrap();
    assert_eq!(fits, serde_json::json!({ "instances": [], "outputs": [] }));
    Ok(())
}

/// The same tables on SQLite, which has no snapshot to read through.
#[tokio::test]
async fn sqlite_tables_are_not_held_in_memory() -> Result<()> {
    let _turn = alone().await;
    let scratch = Scratch::new();
    let driver = SqliteDriver::open(scratch.file("db.sqlite"))?;
    let half = ROW_BYTES / 2;
    for sql in [
        "CREATE TABLE logs (body text)".to_owned(),
        "CREATE TABLE docs (id integer PRIMARY KEY, body text)".to_owned(),
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {ROWS})
             INSERT INTO logs SELECT hex(zeroblob({half})) FROM n"
        ),
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < {ROWS})
             INSERT INTO docs SELECT i, CASE WHEN i = 0 THEN '' ELSE hex(zeroblob({half})) END
               FROM n"
        ),
    ] {
        driver
            .query(&Statement::raw(TrustedSql::admin_authored(sql), vec![]))
            .await?;
    }
    let catalog = Arc::new(Catalog::init(Arc::new(driver) as Arc<dyn DatabaseDriver>).await?);
    let teardown = Teardown::new();
    teardown.add(catalog.teardown_hook());
    system_tables(&catalog).await?;
    let file = scratch.file("backup.zip");
    assert_small(peak_of(&catalog, &file).await?);
    assert_large_rows(&rows_in(&file, "logs"));
    assert_large_rows(&rows_in(&file, "docs"));
    Ok(())
}

/// Tables that end on a page's last row, and just past it, are backed up whole
/// and in the order of their key.
#[tokio::test]
async fn pages_meet_without_a_gap_or_a_repeat() -> Result<()> {
    let _turn = alone().await;
    let server = TestServer::builder()
        .sql(
            "CREATE TABLE exact (id int PRIMARY KEY);
             INSERT INTO exact SELECT n FROM generate_series(2000, 1, -1) n;
             CREATE TABLE longer (id int PRIMARY KEY);
             INSERT INTO longer SELECT n FROM generate_series(2001, 1, -1) n;
             CREATE TABLE nothing (id int PRIMARY KEY)",
        )
        .build()
        .await?;
    system_tables(&server.catalog).await?;
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");
    peak_of(&server.catalog, &file).await?;
    for (table, rows) in [("exact", 2000), ("longer", 2001), ("nothing", 0)] {
        let ids: Vec<i64> = rows_in(&file, table)
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, (1..=rows).collect::<Vec<i64>>(), "{table}");
    }
    Ok(())
}

/// The rows of a system table, which only a whole-instance backup has: neither
/// writing them nor putting them back holds the table.
#[tokio::test]
async fn system_tables_are_not_held_in_memory_either_way() -> Result<()> {
    // A restore reads batches of 4 MB of rows, and a few are under way at once,
    // in a few forms each: more than a backup holds, and no more for more rows.
    const MOST: isize = 60_000_000;
    let rows = ROWS * 2;
    let _turn = alone().await;
    let table = "CREATE TABLE _fd_large (id int PRIMARY KEY, body text);";
    let source = TestServer::builder()
        .sql(format!(
            "{table} INSERT INTO _fd_large SELECT n, repeat('x', {ROW_BYTES})
               FROM generate_series(1, {rows}) n"
        ))
        .build()
        .await?;
    system_tables(&source.catalog).await?;
    source
        .catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    let scratch = Scratch::new();
    let file = scratch.file("backup.zip");

    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    sc_backup::write_everything_to(
        &source.catalog,
        &scratch.file("old"),
        None,
        std::fs::File::create(&file)?,
    )
    .await?;
    assert_small(PEAK.load(Ordering::Relaxed) - before);

    let target = TestServer::builder().sql(table).build().await?;
    system_tables(&target.catalog).await?;
    sc_catalog::bootstrap_code_libraries(&target.catalog).await?;
    sc_catalog::bootstrap_db_connections(&target.catalog).await?;
    sc_dataset::bootstrap_datasets(&target.catalog).await?;
    sc_analytics::bootstrap_workspaces(&target.catalog).await?;
    let host = Host::new()?;
    let options = sc_backup::FullRestoreOptions {
        data_dir: scratch.file("new"),
        with_host_settings: false,
    };
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    sc_backup::FullRestore::prepare(&target.catalog, &file, None, options)
        .await?
        .run(
            &target.catalog,
            &host,
            sc_catalog::Editor::Delegated("a test"),
        )
        .await?;
    let peak = PEAK.load(Ordering::Relaxed) - before;
    println!("{peak} bytes were held at most by the restore");
    assert!(peak < MOST, "{peak} bytes were held at once");
    let whole = target
        .db
        .client()
        .await?
        .query(
            &format!("SELECT id FROM _fd_large WHERE length(body) = {ROW_BYTES}"),
            &[],
        )
        .await
        .unwrap();
    assert_eq!(whole.len(), rows);
    Ok(())
}
