//! Access records (§14.13, SM10.1): reads merge into one record per account,
//! row, way and hour, on Postgres and on SQLite; a later batch of the same hour
//! adds to the record instead of making another; lost reads mark their hour
//! incomplete; retention and deletion remove what they should.

use std::sync::Arc;

use chrono::{TimeDelta, Utc};
use sc_catalog::access_records::{self as ar, Filter, Way};
use sc_catalog::{Catalog, DataField};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_db_sqlite::SqliteDriver;
use sc_query::{Expr, Insert, Statement, Value};
use sc_test_harness::{Teardown, TestDb};
use sc_types::{BasicType, TypeRef};
use uuid::Uuid;

async fn patients(cat: &Catalog) -> sc_error::Result<sc_catalog::Table> {
    let mut table = cat
        .bootstrap_table(
            "patients",
            &[DataField::plain("id", TypeRef::Basic(BasicType::Int))
                .required()
                .primary_key()],
        )
        .await?;
    ar::set_access_records_enabled(&mut table.attributes, true);
    Ok(table)
}

async fn exercise(cat: Arc<Catalog>) -> sc_error::Result<()> {
    ar::install_access_records(&cat, true).await?;
    // Installing twice is a no-op for the tables.
    ar::bootstrap_access_records(&cat).await?;
    let table = patients(&cat).await?;
    let (alice, bob) = (Uuid::new_v4(), Uuid::new_v4());

    for _ in 0..10 {
        ar::record(&cat, &table, Some(alice), Way::List, ["1", "2", "3"]);
    }
    ar::record(&cat, &table, Some(bob), Way::Graphql, ["2"]);
    // No account: not recorded.
    ar::record(&cat, &table, None, Way::List, ["1"]);
    ar::flush_access_records(&cat).await;
    // A second batch in the same hour adds to the record.
    ar::record(&cat, &table, Some(alice), Way::List, ["1"]);
    ar::flush_access_records(&cat).await;

    let of_row1 = ar::list(
        &cat,
        &Filter {
            table: Some("patients".into()),
            row_key: Some("1".into()),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(of_row1.len(), 1, "{of_row1:?}");
    assert_eq!(of_row1[0].user_id, alice);
    assert_eq!(of_row1[0].reads, 11);
    assert_eq!(of_row1[0].way, Way::List);

    let by_alice = ar::list(
        &cat,
        &Filter {
            user_id: Some(alice),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(by_alice.len(), 3);
    let of_row2 = ar::list(
        &cat,
        &Filter {
            table: Some("patients".into()),
            row_key: Some("2".into()),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(of_row2.len(), 2);

    // A table with the switch off, and the instance switch off: nothing.
    let mut off = table.clone();
    ar::set_access_records_enabled(&mut off.attributes, false);
    ar::record(&cat, &off, Some(bob), Way::List, ["9"]);
    ar::set_instance_enabled(&cat, false);
    ar::record(&cat, &table, Some(bob), Way::List, ["8"]);
    ar::set_instance_enabled(&cat, true);
    ar::flush_access_records(&cat).await;
    assert_eq!(
        ar::list(
            &cat,
            &Filter {
                user_id: Some(bob),
                ..Filter::default()
            }
        )
        .await?
        .len(),
        1
    );

    // An old record goes with the default retention; today's stays.
    let old = ar::hour_of(Utc::now() - TimeDelta::days(100));
    cat.primary(sc_catalog::Unchecked::system("test"))
        .query(&Statement::from(Insert::row(
            ar::ACCESS_RECORDS_TABLE,
            [
                "id",
                "hour",
                "user_id",
                "table_name",
                "row_key",
                "way",
                "reads",
                "first_at",
                "last_at",
            ]
            .map(String::from)
            .to_vec(),
            vec![
                Expr::Lit(Value::Uuid(Uuid::new_v4())),
                Expr::Lit(Value::Timestamp(old)),
                Expr::Lit(Value::Uuid(bob)),
                Expr::lit("patients"),
                Expr::lit("7"),
                Expr::lit("list"),
                Expr::Lit(Value::Int(1)),
                Expr::Lit(Value::Timestamp(old)),
                Expr::Lit(Value::Timestamp(old)),
            ],
        )))
        .await?
        .try_collect()
        .await?;
    assert_eq!(ar::prune(&cat, Utc::now(), Some(90)).await?, 1);
    assert_eq!(ar::prune(&cat, Utc::now(), Some(90)).await?, 0);

    // Deleting an account's records leaves the others'.
    assert_eq!(ar::delete(&cat, None, Some(alice)).await?, 3);
    assert_eq!(ar::list(&cat, &Filter::default()).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn reads_merge_by_hour_on_postgres() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let cat = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(cat.teardown_hook());
    exercise(cat).await
}

#[tokio::test]
async fn reads_merge_by_hour_on_sqlite() -> sc_error::Result<()> {
    let dir = std::env::temp_dir().join(format!("sc-access-records-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let teardown = Teardown::new();
    let driver = Arc::new(SqliteDriver::open(dir.join("db.sqlite"))?);
    let cat = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    teardown.add(cat.teardown_hook());
    let result = exercise(cat).await;
    drop(teardown);
    std::fs::remove_dir_all(&dir).ok();
    result
}

#[tokio::test]
async fn a_full_buffer_marks_the_hour_incomplete() -> sc_error::Result<()> {
    let db = TestDb::new().await?;
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let cat = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(cat.teardown_hook());
    ar::install_with_capacity(&cat, true, 2).await?;
    let table = patients(&cat).await?;
    ar::record(
        &cat,
        &table,
        Some(Uuid::new_v4()),
        Way::List,
        ["1", "2", "3", "4"],
    );
    ar::flush_access_records(&cat).await;
    let gaps = ar::gaps(&cat, Some(Utc::now() - TimeDelta::hours(1)), None).await?;
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].lost, 2);
    assert_eq!(gaps[0].hour, ar::hour_of(Utc::now()));
    Ok(())
}
