//! The live outbox (TODO-bus B5.1): a single server writes nothing, a push
//! reaches the node listening to it, a lost hint is made good by the poll, and
//! rows pruned before a node read them make its subscribers reload.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use sc_bus::{
    Bus, InProcess, LiveOutbox, OutboxHandler, OutboxSettings, Relayed, ensure_outbox_tables,
};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_db_sqlite::SqliteDriver;
use sc_query::{Statement, TrustedSql, Value};
use sc_test_harness::TestDb;
use serde_json::{Value as Json, json};

/// What a handler was handed.
#[derive(Default)]
struct Seen {
    relayed: Mutex<Vec<Relayed>>,
    lost: Mutex<Vec<Option<String>>>,
}

impl OutboxHandler for Seen {
    fn relayed(&self, element: &Relayed) {
        self.relayed.lock().unwrap().push(element.clone());
    }

    fn lost(&self, topic: Option<&str>) {
        self.lost.lock().unwrap().push(topic.map(str::to_owned));
    }
}

impl Seen {
    fn payloads(&self) -> Vec<Json> {
        self.relayed
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.payload.clone())
            .collect()
    }

    fn losses(&self) -> usize {
        self.lost.lock().unwrap().len()
    }
}

fn fast() -> OutboxSettings {
    OutboxSettings {
        heartbeat: Duration::from_millis(200),
        node_ttl: Duration::from_secs(2),
        poll: Duration::from_millis(100),
        ..OutboxSettings::default()
    }
}

/// A node: its outbox, over `driver` (shared with the other nodes when they
/// are to hear each other's hints), and what its `t` handler was handed.
fn node(
    db: &Arc<dyn DatabaseDriver>,
    driver: &Arc<InProcess>,
    settings: OutboxSettings,
) -> (Arc<LiveOutbox>, Arc<Seen>) {
    let bus = Arc::new(Bus::new(driver.clone()));
    let outbox = LiveOutbox::with_settings(db.clone(), bus, settings);
    let seen = Arc::new(Seen::default());
    let handler: Arc<dyn OutboxHandler> = seen.clone();
    // Weak, as a handler is held; `seen` keeps it alive.
    outbox.register("t", Arc::downgrade(&handler) as Weak<dyn OutboxHandler>);
    (outbox, seen)
}

async fn rows(db: &dyn DatabaseDriver) -> i64 {
    let rows = db
        .query(&Statement::raw(
            TrustedSql::composed("SELECT COUNT(*) FROM \"_fd_live_outbox\"".to_owned()),
            Vec::new(),
        ))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    match rows[0].get_index(0) {
        Some(Value::Int(n)) => *n,
        other => panic!("a count: {other:?}"),
    }
}

async fn until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < timeout, "waited {timeout:?} for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn pg() -> (TestDb, Arc<dyn DatabaseDriver>) {
    let db = TestDb::new().await.unwrap();
    let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    ensure_outbox_tables(driver.as_ref()).await.unwrap();
    // Twice changes nothing.
    ensure_outbox_tables(driver.as_ref()).await.unwrap();
    (db, driver)
}

async fn a_single_server_writes_nothing(db: Arc<dyn DatabaseDriver>) {
    let hints = Arc::new(InProcess::new());
    let (a, _) = node(&db, &hints, fast());
    // Listening itself is no reason to write: nobody else does.
    let _listening = a.listen("t:1");
    a.refresh().await.unwrap();
    for n in 0..100 {
        assert!(!a.push("t:1", &json!({ "n": n })));
    }
    assert!(a.flush(Duration::from_secs(5)).await);
    assert_eq!(rows(db.as_ref()).await, 0);
    let stats = a.stats();
    assert_eq!((stats.written, stats.skipped, stats.peers), (0, 100, 0));
}

#[tokio::test]
async fn a_single_server_writes_no_outbox_rows_on_postgres() {
    let (_db, driver) = pg().await;
    a_single_server_writes_nothing(driver).await;
}

#[tokio::test]
async fn a_single_server_writes_no_outbox_rows_on_sqlite() {
    let dir = std::env::temp_dir().join(format!("sc-outbox-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open(dir.join("outbox.db")).unwrap());
    ensure_outbox_tables(db.as_ref()).await.unwrap();
    // A node table of the release before B6.2 gains `bus` (the heartbeat
    // below writes it).
    db.query(&Statement::raw(
        TrustedSql::composed("ALTER TABLE \"_fd_nodes\" DROP COLUMN \"bus\"".to_owned()),
        Vec::new(),
    ))
    .await
    .unwrap()
    .try_collect()
    .await
    .unwrap();
    ensure_outbox_tables(db.as_ref()).await.unwrap();
    ensure_outbox_tables(db.as_ref()).await.unwrap();
    a_single_server_writes_nothing(db).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_push_reaches_the_node_listening_to_its_topic_and_only_that_topic() {
    let (_db, db) = pg().await;
    let hints = Arc::new(InProcess::new());
    // Slow polls: the hint is what brings it.
    let slow = OutboxSettings {
        poll: Duration::from_secs(60),
        ..fast()
    };
    let (a, a_seen) = node(&db, &hints, slow.clone());
    let (b, b_seen) = node(&db, &hints, slow);
    let _listening = b.listen("t:1");
    b.refresh().await.unwrap();
    // A hears of it by the `nodes` hint, without a refresh of its own.
    until("a to see b listening", Duration::from_secs(5), || {
        a.wanted("t:1")
    })
    .await;
    assert!(!a.wanted("t:2"), "nobody listens to t:2");
    assert!(a.push("t:1", &json!({ "n": 1 })));
    assert!(!a.push("t:2", &json!({ "n": 2 })));
    assert!(a.push("t:1", &json!({ "n": 3 })));
    until("b to be handed both", Duration::from_secs(5), || {
        b_seen.payloads().len() == 2
    })
    .await;
    assert_eq!(b_seen.payloads(), [json!({ "n": 1 }), json!({ "n": 3 })]);
    let first = b_seen.relayed.lock().unwrap()[0].clone();
    assert_eq!((first.topic.as_str(), first.origin), ("t:1", a.node()));
    // A is not handed its own pushes, and listens to nothing anyway.
    assert!(a_seen.payloads().is_empty());
    assert_eq!(b_seen.losses(), 0);
    // Once B stops listening, A stops writing.
    drop(_listening);
    until("a to see b stop", Duration::from_secs(5), || {
        !a.wanted("t:1")
    })
    .await;
    assert!(!a.push("t:1", &json!({ "n": 4 })));
    // The node list, for the operator.
    let nodes = a.nodes().await.unwrap();
    assert!(nodes.iter().any(|n| n.id == b.node()));
}

#[tokio::test]
async fn a_lost_hint_is_made_good_by_the_poll() {
    let (_db, db) = pg().await;
    // Each node on a bus of its own: no hint reaches the other.
    let (a, _) = node(&db, &Arc::new(InProcess::new()), fast());
    let (b, b_seen) = node(&db, &Arc::new(InProcess::new()), fast());
    let _listening = b.listen("t:1");
    b.refresh().await.unwrap();
    a.refresh().await.unwrap();
    assert!(a.push("t:1", &json!("hello")));
    until("b to poll it", Duration::from_secs(3), || {
        b_seen.payloads() == [json!("hello")]
    })
    .await;
    // And a node that stops announcing itself stops being written for.
    drop(b);
    until("b to leave the list", Duration::from_secs(5), || {
        !a.wanted("t:1")
    })
    .await;
}

#[tokio::test]
async fn rows_pruned_before_a_node_read_them_make_its_subscribers_reload() {
    let (_db, db) = pg().await;
    let hints = Arc::new(InProcess::new());
    // B reads only when hinted: it must not read the rows before they go.
    let deaf = Arc::new(InProcess::new());
    let (a, _) = node(&db, &hints, fast());
    let (b, b_seen) = node(
        &db,
        &deaf,
        OutboxSettings {
            poll: Duration::from_secs(60),
            ..fast()
        },
    );
    let _listening = b.listen("t:1");
    b.refresh().await.unwrap();
    a.refresh().await.unwrap();
    for n in 0..3 {
        assert!(a.push("t:1", &json!(n)));
    }
    assert!(a.flush(Duration::from_secs(5)).await);
    // Pruned, as if B had been away past the retention.
    db.query(&Statement::raw(
        TrustedSql::composed("DELETE FROM \"_fd_live_outbox\"".to_owned()),
        Vec::new(),
    ))
    .await
    .unwrap()
    .try_collect()
    .await
    .unwrap();
    assert!(a.push("t:1", &json!("after")));
    assert!(a.flush(Duration::from_secs(5)).await);
    // Now B is hinted, by somebody other than itself.
    Bus::new(deaf.clone())
        .publish(sc_bus::topics::LIVE, json!({ "seq": 0 }))
        .await
        .unwrap();
    until("b to be told it lost some", Duration::from_secs(6), || {
        b_seen.losses() > 0
    })
    .await;
    assert_eq!(b_seen.payloads(), [json!("after")]);
    assert_eq!(b_seen.lost.lock().unwrap()[0], None);
}

#[tokio::test]
async fn an_element_too_big_to_relay_makes_the_other_node_reload_its_topic() {
    let (_db, db) = pg().await;
    let hints = Arc::new(InProcess::new());
    let small = OutboxSettings {
        max_payload: 64,
        ..fast()
    };
    let (a, _) = node(&db, &hints, small.clone());
    let (b, b_seen) = node(&db, &hints, small);
    let _listening = b.listen("t:big");
    b.refresh().await.unwrap();
    a.refresh().await.unwrap();
    assert!(a.push("t:big", &json!("x".repeat(100))));
    until("b to reload t:big", Duration::from_secs(3), || {
        b_seen.losses() == 1
    })
    .await;
    assert_eq!(b_seen.lost.lock().unwrap()[0].as_deref(), Some("t:big"));
    assert!(b_seen.payloads().is_empty());
}

/// B5.1's measurement: what a push costs the caller with nobody else
/// listening, and with a second node, and how soon the second node has it.
/// Run with `--nocapture` to see the numbers.
#[tokio::test]
async fn the_cost_of_a_push() {
    let (_db, db) = pg().await;
    let hints = Arc::new(InProcess::new());
    let (a, _) = node(&db, &hints, fast());
    let started = Instant::now();
    for n in 0..10_000 {
        a.push(
            "t:1",
            &json!({ "n": n, "row": { "id": n, "name": "a name" } }),
        );
    }
    let alone = started.elapsed();
    let (b, b_seen) = node(&db, &hints, fast());
    let _listening = b.listen("t:1");
    b.refresh().await.unwrap();
    a.refresh().await.unwrap();
    const N: usize = 2_000;
    let started = Instant::now();
    for n in 0..N {
        assert!(a.push(
            "t:1",
            &json!({ "n": n, "row": { "id": n, "name": "a name" } })
        ));
    }
    let queued = started.elapsed();
    assert!(a.flush(Duration::from_secs(30)).await);
    let written = started.elapsed();
    until("b to have them all", Duration::from_secs(30), || {
        b_seen.payloads().len() == N
    })
    .await;
    let relayed = started.elapsed();
    let order: Vec<i64> = b_seen
        .payloads()
        .iter()
        .map(|p| p["n"].as_i64().unwrap())
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "in push order");
    assert_eq!(b_seen.losses(), 0);
    eprintln!(
        "outbox cost: alone {:.2} µs a push; with a second node {:.2} µs a push to queue, \
         {N} written in {written:?} ({:.0} a second), all relayed after {relayed:?}",
        alone.as_secs_f64() * 1e6 / 10_000.0,
        queued.as_secs_f64() * 1e6 / N as f64,
        N as f64 / written.as_secs_f64(),
    );
}

/// Each node records its bus, and another on a different one is shown with
/// how the two hear each other (TODO-bus B6.2). The node table of an older
/// release gains the column, and its rows show no bus.
#[tokio::test]
async fn a_node_on_another_bus_is_shown_with_how_it_is_heard() {
    let (_db, db) = pg().await;
    // A node table of the release before B6.2: no `bus`, and a row of its own.
    for sql in [
        "ALTER TABLE \"_fd_nodes\" DROP COLUMN \"bus\"",
        "INSERT INTO \"_fd_nodes\" (\"id\", \"topics\", \"started_at\", \"last_seen\") \
         VALUES ('6b1f3c1e-0000-4000-8000-000000000001', '[]', 0, \
         (EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::BIGINT + 60000)",
    ] {
        db.query(&Statement::raw(
            TrustedSql::composed(sql.to_owned()),
            Vec::new(),
        ))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    }
    ensure_outbox_tables(db.as_ref()).await.unwrap();
    ensure_outbox_tables(db.as_ref()).await.unwrap();
    sc_bus::ensure_table(db.as_ref()).await.unwrap();

    let on_table = |bus: Bus| LiveOutbox::with_settings(db.clone(), Arc::new(bus), fast());
    let dual = on_table(sc_bus::choose(db.clone(), sc_bus::BusSetting::Auto).unwrap());
    let poll = on_table(sc_bus::choose(db.clone(), sc_bus::BusSetting::Poll).unwrap());
    let off = on_table(sc_bus::choose(db.clone(), sc_bus::BusSetting::Off).unwrap());
    for outbox in [&dual, &poll, &off] {
        outbox.refresh().await.unwrap();
    }
    dual.refresh().await.unwrap();
    let mut seen: Vec<(Option<String>, Option<sc_bus::Hearing>)> = dual
        .others()
        .into_iter()
        .map(|other| (other.bus, other.hearing))
        .collect();
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        vec![
            (None, None),
            (Some("in-process".into()), Some(sc_bus::Hearing::Not)),
            (Some("poll".into()), Some(sc_bus::Hearing::ThroughTheTable)),
        ]
    );
    let me = dual.node();
    let listed = dual.nodes().await.unwrap();
    let mine = listed.iter().find(|n| n.id == me).expect("this node");
    assert_eq!(mine.bus.as_deref(), Some("notify+poll"));
}
