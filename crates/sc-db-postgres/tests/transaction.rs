//! Integration test: `begin()` → commit/rollback against real Postgres, and
//! driving `PgDriver` through the `DatabaseDriver` trait object.

use std::sync::Arc;

use futures::TryStreamExt as _;
use sc_db::{ColumnDef, DatabaseDriver, SchemaChange};
use sc_db_postgres::PgDriver;
use sc_query::{Expr, Insert, Projection, Select, Source, Statement, Value};
use sc_test_harness::TestDb;

/// A `CREATE TABLE name (id int8 PRIMARY KEY)` change.
fn create_table(name: &str) -> SchemaChange {
    SchemaChange::CreateTable {
        name: name.into(),
        columns: vec![ColumnDef::new("id", "int8").not_null()],
        primary_key: vec!["id".into()],
        unlogged: false,
    }
}

/// An `INSERT INTO name (id) VALUES (v)` statement.
fn insert(name: &str, v: i64) -> Statement {
    Statement::from(Insert {
        table: name.into(),
        columns: vec!["id".into()],
        rows: vec![vec![Expr::lit(v)]],
        returning: vec![],
    })
}

/// A `SELECT id FROM name` statement.
fn select_all(name: &str) -> Statement {
    Statement::from(
        Select::from(Source::table(name)).columns(vec![Projection::expr(Expr::col("id"))]),
    )
}

async fn has_table(driver: &PgDriver, name: &str) -> sc_error::Result<bool> {
    Ok(driver.introspect().await?.iter().any(|t| t.name == name))
}

#[tokio::test]
async fn commit_persists_and_rollback_discards() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = PgDriver::from_pool(db.pool().clone());

    // --- commit path ---
    let mut tx = driver.begin().await?;
    tx.apply_schema(&create_table("sc_tx_a")).await?;
    tx.query(&insert("sc_tx_a", 1)).await?;

    // A separate pooled connection cannot see the uncommitted table (DDL is
    // transactional in Postgres).
    assert!(!has_table(&driver, "sc_tx_a").await?);

    tx.commit().await?;

    // After commit, both the table and its row are visible elsewhere.
    assert!(has_table(&driver, "sc_tx_a").await?);
    let rows = driver
        .query(&select_all("sc_tx_a"))
        .await?
        .try_collect()
        .await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get("id"), Some(&Value::Int(1)));

    // --- rollback path ---
    let mut tx = driver.begin().await?;
    tx.apply_schema(&create_table("sc_tx_b")).await?;
    tx.query(&insert("sc_tx_b", 2)).await?;
    // Within the transaction its own writes are visible.
    let seen = tx
        .query(&select_all("sc_tx_b"))
        .await?
        .try_collect()
        .await?;
    assert_eq!(seen.len(), 1);

    tx.rollback().await?;

    // After rollback the table never existed.
    assert!(!has_table(&driver, "sc_tx_b").await?);

    Ok(())
}

#[tokio::test]
async fn drops_without_finishing_roll_back() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = PgDriver::from_pool(db.pool().clone());

    // A committed table so the connection is definitely reusable afterwards.
    driver.apply_schema(&create_table("sc_tx_base")).await?;

    {
        let mut tx = driver.begin().await?;
        tx.apply_schema(&create_table("sc_tx_abandoned")).await?;
        // Drop `tx` here without commit/rollback → its Drop rolls back.
    }

    // Give the drop-spawned rollback a moment, then confirm the abandoned table
    // did not survive and the pool is still usable.
    for _ in 0..50 {
        if !has_table(&driver, "sc_tx_abandoned").await? {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!has_table(&driver, "sc_tx_abandoned").await?);
    assert!(has_table(&driver, "sc_tx_base").await?);

    Ok(())
}

#[tokio::test]
async fn usable_through_the_database_driver_trait() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));

    // Capabilities and dialect are reachable through the trait object.
    assert!(driver.capabilities().returning);
    let (sql, _) = driver
        .dialect()
        .render(&select_all("whatever"))
        .expect("render");
    assert_eq!(sql, "SELECT \"id\" FROM \"whatever\"");

    // Full round-trip via the trait: create, insert directly and in a committed
    // transaction, then read both rows back.
    driver.apply_schema(&create_table("sc_tx_obj")).await?;
    driver.query(&insert("sc_tx_obj", 1)).await?;

    let mut tx = driver.begin().await?;
    tx.query(&insert("sc_tx_obj", 2)).await?;
    tx.commit().await?;

    let rows = driver
        .query(&select_all("sc_tx_obj"))
        .await?
        .try_collect()
        .await?;
    assert_eq!(rows.len(), 2);

    Ok(())
}

/// What a backup reads through: every statement sees the moment the first one
/// ran — a row committed afterwards on another connection is not there — and
/// nothing can be written.
#[tokio::test]
async fn a_snapshot_reads_one_moment_and_writes_nothing() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = PgDriver::from_pool(db.pool().clone());
    driver.apply_schema(&create_table("sc_tx_snap")).await?;
    driver
        .query(&insert("sc_tx_snap", 1))
        .await?
        .try_collect()
        .await?;

    let mut tx = DatabaseDriver::begin_snapshot(&driver)
        .await?
        .expect("Postgres has snapshots");
    let before = tx
        .query(&select_all("sc_tx_snap"))
        .await?
        .try_collect()
        .await?;
    assert_eq!(before.len(), 1);

    // Committed elsewhere, after the snapshot was taken.
    driver
        .query(&insert("sc_tx_snap", 2))
        .await?
        .try_collect()
        .await?;
    let after = tx
        .query(&select_all("sc_tx_snap"))
        .await?
        .try_collect()
        .await?;
    assert_eq!(after.len(), 1, "the snapshot does not see the later row");

    let refused = tx.query(&insert("sc_tx_snap", 3)).await;
    assert!(refused.is_err(), "a snapshot is read-only");
    tx.rollback().await?;

    let rows = driver
        .query(&select_all("sc_tx_snap"))
        .await?
        .try_collect()
        .await?;
    assert_eq!(rows.len(), 2);
    Ok(())
}

/// A numbered row of 10 kB for each of `1..=rows`.
fn wide_rows(rows: u32) -> Statement {
    Statement::raw(
        sc_query::TrustedSql::admin_authored(format!(
            "select n, repeat('x', 10000) as body from generate_series(1, {rows}) n"
        )),
        vec![],
    )
}

/// `query_streamed` answers what `query` does, and leaves the connection usable
/// whether its rows were all taken or not.
#[tokio::test]
async fn a_streamed_query_answers_the_same_rows() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = PgDriver::from_pool(db.pool().clone());
    let mut tx = driver.begin().await?;
    let whole = tx.query(&wide_rows(500)).await?.try_collect().await?;
    let streamed = tx
        .query_streamed(&wide_rows(500))
        .await?
        .try_collect()
        .await?;
    assert_eq!(whole.len(), 500);
    assert_eq!(whole, streamed);
    let none = tx.query_streamed(&wide_rows(0)).await?;
    assert!(none.try_collect().await?.is_empty());

    // One row of many, and the next statement still answers.
    let mut rows = tx.query_streamed(&wide_rows(2000)).await?;
    assert!(rows.try_next().await?.is_some());
    drop(rows);
    let after = tx.query(&wide_rows(3)).await?.try_collect().await?;
    assert_eq!(after.len(), 3);
    tx.rollback().await
}

/// The server waits for the caller: with one row taken of far more than the
/// socket's buffers hold, its backend is blocked sending the rest.
#[tokio::test]
async fn a_streamed_query_is_read_as_its_rows_are_taken() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = PgDriver::from_pool(db.pool().clone());
    let mut tx = driver.begin().await?;
    // 200 MB, were it all read.
    let mut rows = tx.query_streamed(&wide_rows(20_000)).await?;
    assert!(rows.try_next().await?.is_some());

    let watcher = db.client().await?;
    let mut blocked = false;
    for _ in 0..500 {
        blocked = watcher
            .query_one(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event = 'ClientWrite'",
                &[],
            )
            .await
            .map_err(|e| sc_error::Error::database(e.to_string()))?
            .get::<_, i64>(0)
            == 1;
        if blocked {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(blocked, "the whole result was read before it was asked for");

    let mut left = 0;
    while rows.try_next().await?.is_some() {
        left += 1;
    }
    assert_eq!(left, 19_999);
    drop(rows);
    tx.rollback().await
}

/// A statement that fails says so, before its first row and after it.
#[tokio::test]
async fn a_streamed_query_reports_its_error() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = PgDriver::from_pool(db.pool().clone());
    for sql in [
        "select 1 from no_such_table",
        "select 1 / (3000 - n) as q, repeat('x', 1000) as body from generate_series(1, 5000) n",
    ] {
        let mut tx = driver.begin().await?;
        let stmt = Statement::raw(sc_query::TrustedSql::admin_authored(sql), vec![]);
        let outcome = match tx.query_streamed(&stmt).await {
            Ok(rows) => rows.try_collect().await.map(|rows| rows.len()),
            Err(e) => Err(e),
        };
        let message = outcome.expect_err(sql).to_string();
        assert!(message.contains("query failed"), "{message}");
        assert!(message.contains("sql: select 1"), "{message}");
        tx.rollback().await?;
    }
    Ok(())
}
