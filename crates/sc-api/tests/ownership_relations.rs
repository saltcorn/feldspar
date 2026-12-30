//! An ownership formula over a table's child rows, on the read path.
//!
//! Where the formula translates, the database reads the children. Where it does
//! not, each row is decided by the evaluator, which is handed the child rows: a
//! read that leaves them out hides every row the formula grants.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use sc_access::ownership::{read_rows_as, row_updatable_as};
use sc_access::rows::RowQuery;
use sc_auth::User;
use sc_catalog::{Catalog, TableMeta, bootstrap_table_meta, enable_rls, save_table_meta};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_expr::{DenoEvaluator, JsEvaluator};
use sc_query::OrderBy;
use sc_test_harness::TestDb;
use sc_types::Role;
use serde_json::{Value as Json, json};

const ALICE: &str = "00000000-0000-4000-8000-00000000000a";

/// Alice may read committee 1 (`read,write`) and only comment on committee 2;
/// committee 3 has no members at all, and committee 4 somebody else's.
const SCHEMA: &str = "\
    CREATE TABLE users (id uuid primary key, email text, role integer); \
    CREATE TABLE committees (id bigint primary key, name text); \
    CREATE TABLE members (id bigint primary key, committee bigint references committees(id), \
        person uuid, perms text); \
    INSERT INTO committees VALUES (1, 'board'), (2, 'audit'), (3, 'empty'), (4, 'other'); \
    INSERT INTO members VALUES \
        (1, 1, '00000000-0000-4000-8000-00000000000a', 'read,write'), \
        (2, 2, '00000000-0000-4000-8000-00000000000a', 'comment'), \
        (3, 4, '00000000-0000-4000-8000-00000000000b', 'read');";

async fn setup(db: &TestDb, formula: &str) -> Result<Arc<Catalog>> {
    db.client()
        .await?
        .batch_execute(SCHEMA)
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(catalog.teardown_hook());
    bootstrap_table_meta(&catalog).await?;
    let mut committees = TableMeta::new("committees");
    committees.set_ownership_formula(Some(formula));
    save_table_meta(&catalog, &committees).await?;
    Ok(catalog)
}

fn alice() -> User {
    User::new(ALICE.parse().unwrap(), Role::of(80))
}

async fn names(catalog: &Catalog, query: &RowQuery, user: Option<&User>) -> Result<Vec<String>> {
    let evaluator: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let rows = read_rows_as(
        catalog,
        &catalog.require("committees")?,
        query,
        user.map_or(Role::PUBLIC, |_| Role::of(80)),
        user,
        Some(&evaluator),
    )
    .await?;
    for row in rows.as_array().unwrap() {
        let columns: Vec<&String> = row.as_object().unwrap().keys().collect();
        assert_eq!(columns, ["id", "name"], "the child rows are not returned");
    }
    let name = |row: &Json| row["name"].as_str().unwrap().to_owned();
    Ok(rows.as_array().unwrap().iter().map(name).collect())
}

fn by_id() -> RowQuery {
    RowQuery {
        order: vec![OrderBy::asc(sc_query::Expr::col("id"))],
        ..RowQuery::new()
    }
}

/// `indexOf` on text is JavaScript's to decide, row by row.
#[tokio::test]
async fn a_read_the_evaluator_decides_sees_the_child_rows() -> Result<()> {
    let db = TestDb::new().await?;
    let catalog = setup(
        &db,
        "membersↃcommittee.some(m => m.person === user.id && m.perms.indexOf('read') >= 0)",
    )
    .await?;
    let alice = alice();
    assert_eq!(names(&catalog, &by_id(), Some(&alice)).await?, ["board"]);
    assert!(names(&catalog, &by_id(), None).await?.is_empty());

    // A write was already decided on the child rows; the two agree.
    let evaluator: Arc<dyn JsEvaluator> = Arc::new(DenoEvaluator::new());
    let table = catalog.require("committees")?;
    for (id, granted) in [("1", true), ("2", false), ("3", false)] {
        assert_eq!(
            row_updatable_as(
                &catalog,
                &table,
                id,
                Role::of(80),
                Some(&alice),
                Some(&evaluator)
            )
            .await?,
            granted,
            "committee {id}"
        );
    }
    Ok(())
}

/// More rows than are decided at once, with a bound: the bound counts the rows
/// the caller may read, wherever they are.
#[tokio::test]
async fn a_bounded_read_pages_through_the_rows_it_decides() -> Result<()> {
    let db = TestDb::new().await?;
    let catalog = setup(
        &db,
        "membersↃcommittee.some(m => m.person === user.id && m.perms.indexOf('read') >= 0)",
    )
    .await?;
    db.client()
        .await?
        .batch_execute(&format!(
            "INSERT INTO committees SELECT n, 'c' || n FROM generate_series(10, 1100) n; \
             INSERT INTO members VALUES (20, 700, '{ALICE}', 'read'), \
                 (21, 1090, '{ALICE}', 'read'), (22, 1095, '{ALICE}', 'read');"
        ))
        .await
        .unwrap();
    let query = RowQuery {
        limit: Some(2),
        offset: Some(1),
        ..by_id()
    };
    assert_eq!(
        names(&catalog, &query, Some(&alice())).await?,
        ["c700", "c1090"]
    );
    Ok(())
}

/// `includes` on text is a position in SQL: the same rows with no evaluator, and
/// as a row-level security policy.
#[tokio::test]
async fn includes_on_a_childs_text_is_decided_by_the_database() -> Result<()> {
    let db = TestDb::new().await?;
    let catalog = setup(
        &db,
        "membersↃcommittee.some(m => m.person === user.id && m.perms.includes('read'))",
    )
    .await?;
    let alice = alice();
    let read = async |catalog: &Catalog| {
        read_rows_as(
            catalog,
            &catalog.require("committees")?,
            &by_id(),
            Role::of(80),
            Some(&alice),
            None,
        )
        .await
    };
    assert_eq!(read(&catalog).await?, json!([{ "id": 1, "name": "board" }]));
    enable_rls(&catalog, &catalog.require("committees")?).await?;
    Ok(())
}

/// Rows a failing formula leaves out look like rows that are not there, so the
/// failure is logged: once, however often the list is read.
#[tokio::test]
async fn a_read_that_a_failing_formula_empties_is_logged_once() -> Result<()> {
    let db = TestDb::new().await?;
    let catalog = setup(&db, "name.nothing.indexOf(user.id) >= 0").await?;
    let alice = alice();
    let log = sc_log::capture::guard(sc_log::Verbosity::Error);
    // An anonymous caller's failures are ordinary (`user.id` of nobody).
    assert!(names(&catalog, &by_id(), None).await?.is_empty());
    assert!(sc_log::capture::take().is_empty());
    for _ in 0..2 {
        assert!(names(&catalog, &by_id(), Some(&alice)).await?.is_empty());
    }
    let lines = sc_log::capture::take();
    drop(log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("committees") && lines[0].contains("name.nothing.indexOf"),
        "{lines:?}"
    );
    Ok(())
}
