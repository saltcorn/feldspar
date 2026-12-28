//! The catalog's bus (TODO-bus B0.1, B0.5): a hint published after commit is
//! delivered, one published in a transaction that rolls back is not.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use sc_bus::{Bus, Delivery};
use sc_catalog::{Catalog, SharedTx};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use serde_json::json;

#[tokio::test]
async fn a_rolled_back_transaction_publishes_nothing() {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory().unwrap());
    let catalog = Arc::new(Catalog::init(driver).await.unwrap());
    let teardown = sc_test_harness::Teardown::new();
    teardown.add(catalog.teardown_hook());
    // Without a bus, publishing is a no-op.
    catalog.publish("t", json!({})).unwrap();

    catalog.set_bus(Some(Arc::new(Bus::in_process())));
    let mut sub = catalog.bus().unwrap().subscribe(&["t"]);

    let rolled_back = SharedTx::begin_primary(&catalog).unwrap();
    catalog
        .publish_after_commit(&rolled_back, "t", json!({ "n": 1 }))
        .unwrap();
    rolled_back.rollback().await.unwrap();

    let committed = SharedTx::begin_primary(&catalog).unwrap();
    catalog
        .publish_after_commit(&committed, "t", json!({ "n": 2 }))
        .unwrap();
    // Nothing before the commit.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), sub.next())
            .await
            .is_err()
    );
    committed.commit().await.unwrap();

    match tokio::time::timeout(Duration::from_secs(1), sub.next()).await {
        Ok(Some(Delivery::Message(m))) => assert_eq!(m.payload, json!({ "n": 2 })),
        other => panic!("expected the committed hint, got {other:?}"),
    }

    // Teardown drops the bus, which ends the subscription.
    catalog.teardown();
    assert!(catalog.bus().is_none());
    assert!(sub.next().await.is_none());
}
