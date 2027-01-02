//! The bus and its drivers (TODO-bus B0.1–B0.4).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sc_bus::{
    Bus, BusDriver, BusSetting, Delivery, DualDriver, InProcess, Message, NotifyDriver, PollDriver,
    Subscription, choose, ensure_table,
};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_db_sqlite::SqliteDriver;
use sc_test_harness::TestDb;
use serde_json::json;

/// The next delivery within `within`, or a panic naming `what`.
async fn next(sub: &mut Subscription, within: Duration, what: &str) -> Delivery {
    match tokio::time::timeout(within, sub.next()).await {
        Ok(Some(delivery)) => delivery,
        Ok(None) => panic!("the bus closed waiting for {what}"),
        Err(_) => panic!("nothing within {within:?} waiting for {what}"),
    }
}

/// The next *message* within `within`, skipping resyncs.
async fn next_message(sub: &mut Subscription, within: Duration, what: &str) -> Message {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if let Delivery::Message(m) = next(sub, left, what).await {
            return m;
        }
    }
}

#[tokio::test]
async fn in_process_delivers_to_every_subscriber_including_the_publisher() {
    let bus = Bus::in_process();
    let mut mine = bus.subscribe(&["sessions"]);
    let mut other = bus.subscribe(&[]);
    let mut config_only = bus.subscribe(&["config"]);
    bus.publish("sessions", json!({ "user": 42 }))
        .await
        .unwrap();
    bus.publish("config", json!({ "key": "k" })).await.unwrap();

    let got = next_message(&mut mine, Duration::from_secs(1), "own message").await;
    assert_eq!(got.topic, "sessions");
    assert_eq!(got.payload, json!({ "user": 42 }));
    assert_eq!(got.version, 1);
    assert_eq!(got.origin, bus.origin());
    // Every topic, in publish order.
    let a = next_message(&mut other, Duration::from_secs(1), "first").await;
    let b = next_message(&mut other, Duration::from_secs(1), "second").await;
    assert_eq!((a.topic.as_str(), b.topic.as_str()), ("sessions", "config"));
    // Filtered by topic.
    let c = next_message(&mut config_only, Duration::from_secs(1), "config").await;
    assert_eq!(c.topic, "config");
    assert!(
        tokio::time::timeout(Duration::from_millis(50), mine.next())
            .await
            .is_err(),
        "a sessions subscriber got a config message"
    );
}

#[tokio::test]
async fn a_payload_over_one_kib_is_refused() {
    let bus = Bus::in_process();
    let err = bus
        .publish("config", json!({ "key": "x".repeat(2000) }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("1024"), "{err}");
}

#[tokio::test]
async fn dropping_the_bus_ends_every_subscription() {
    let bus = Bus::in_process();
    let mut sub = bus.subscribe(&[]);
    drop(bus);
    assert!(sub.next().await.is_none());
}

fn sqlite_pair() -> (
    tempfile_dir::Dir,
    Arc<dyn DatabaseDriver>,
    Arc<dyn DatabaseDriver>,
) {
    let dir = tempfile_dir::Dir::new();
    let path = dir.path().join("bus.db");
    let a: Arc<dyn DatabaseDriver> =
        Arc::new(SqliteDriver::open(&path).expect("open the database"));
    let b: Arc<dyn DatabaseDriver> =
        Arc::new(SqliteDriver::open(&path).expect("open the database"));
    (dir, a, b)
}

/// A scratch directory without a dependency for it.
mod tempfile_dir {
    use std::path::{Path, PathBuf};

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new() -> Dir {
            let path = std::env::temp_dir().join(format!("sc-bus-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).expect("make the directory");
            Dir(path)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Two processes on one database each see the other's message, and their own.
async fn two_readers_see_each_other(a: Bus, b: Bus, within: Duration) {
    let mut sub_a = a.subscribe(&["t"]);
    let mut sub_b = b.subscribe(&["t"]);
    // Let each reader find its starting place before anything is published.
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.publish("t", json!({ "from": "a" }))
        .await
        .expect("publish");
    let got = next_message(&mut sub_b, within, "a's message at b").await;
    assert_eq!(got.payload, json!({ "from": "a" }));
    let own = next_message(&mut sub_a, within, "a's own message").await;
    assert_eq!(own.payload, json!({ "from": "a" }));
    b.publish("t", json!({ "from": "b" }))
        .await
        .expect("publish");
    let got = next_message(&mut sub_a, within, "b's message at a").await;
    assert_eq!(got.payload, json!({ "from": "b" }));
}

#[tokio::test]
async fn poll_on_sqlite_two_processes_see_each_other_within_two_seconds() {
    let (_dir, a, b) = sqlite_pair();
    ensure_table(a.as_ref()).await.unwrap();
    ensure_table(b.as_ref()).await.unwrap();
    two_readers_see_each_other(
        Bus::new(Arc::new(PollDriver::new(a))),
        Bus::new(Arc::new(PollDriver::new(b))),
        Duration::from_secs(2),
    )
    .await;
}

#[tokio::test]
async fn poll_on_postgres_two_processes_see_each_other_within_two_seconds() {
    let db = TestDb::new().await.unwrap();
    let a: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let b: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
    ensure_table(a.as_ref()).await.unwrap();
    two_readers_see_each_other(
        Bus::new(Arc::new(PollDriver::new(a))),
        Bus::new(Arc::new(PollDriver::new(b))),
        Duration::from_secs(2),
    )
    .await;
}

/// The bootstrap step every process runs at start does not wait for a publish
/// in flight: on a table that is there it takes no lock. (`CREATE INDEX IF NOT
/// EXISTS` locks the table before it looks, so it used to queue behind an open
/// publish, and a command-line process hung behind a server that was slow to
/// commit.)
#[tokio::test]
async fn ensure_table_does_not_wait_for_a_publish_in_flight() {
    let db = TestDb::new().await.unwrap();
    let a: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    ensure_table(a.as_ref()).await.unwrap();
    // A publish's transaction, open: the row written, the commit not yet.
    let mut tx = a.begin().await.unwrap();
    let row = Message::new("t", json!({})).unwrap();
    tx.query(&sc_query::Statement::raw(
        sc_query::TrustedSql::composed(
            "INSERT INTO \"_fd_bus\" (\"topic\", \"payload\", \"created_at\") \
             VALUES ('t', $1, 0)"
                .to_owned(),
        ),
        vec![sc_query::Value::Text(row.to_json())],
    ))
    .await
    .unwrap()
    .try_collect()
    .await
    .unwrap();
    let b: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
    let done = tokio::time::timeout(Duration::from_secs(5), ensure_table(b.as_ref())).await;
    sc_db::abandon(tx).await;
    done.expect("ensure_table waited for the open publish")
        .unwrap();
}

#[tokio::test]
async fn poll_a_sequence_gap_is_a_resync_not_a_lost_message() {
    let (_dir, a, b) = sqlite_pair();
    ensure_table(a.as_ref()).await.unwrap();
    let reader = Bus::new(Arc::new(
        PollDriver::new(b).with_interval(Duration::from_millis(100)),
    ));
    let mut sub = reader.subscribe(&[]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A row out of order: a number skipped, as a row that is not committed
    // yet (or never will be) leaves one.
    let skipped = Message::new("t", json!({ "n": 2 })).unwrap();
    let sql = "INSERT INTO \"_fd_bus\" (\"seq\", \"topic\", \"payload\", \"created_at\") \
               VALUES ((SELECT COALESCE(MAX(\"seq\"), 0) + 2 FROM \"_fd_bus\"), 't', ?1, 0)";
    a.query(&sc_query::Statement::raw(
        sc_query::TrustedSql::composed(sql.to_owned()),
        vec![sc_query::Value::Text(skipped.to_json())],
    ))
    .await
    .unwrap()
    .try_collect()
    .await
    .unwrap();
    // The row past the gap is delivered at once…
    let got = next_message(&mut sub, Duration::from_secs(2), "the row past the gap").await;
    assert_eq!(got.id, skipped.id);
    // …and the gap that never fills becomes a resync, not silence.
    match next(&mut sub, Duration::from_secs(4), "the resync").await {
        Delivery::Resync { reason } => assert!(reason.contains("gap"), "{reason}"),
        other => panic!("expected a resync, got {other:?}"),
    }
    // Then delivery goes on.
    reader.publish("t", json!({ "n": 3 })).await.unwrap();
    let got = next_message(&mut sub, Duration::from_secs(2), "the next message").await;
    assert_eq!(got.payload, json!({ "n": 3 }));
}

async fn terminate_listener(db: &TestDb) -> u64 {
    let client = db.client().await.expect("a client");
    let rows = client
        .query(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE datname = current_database() AND application_name = $1",
            &[&sc_db_postgres::LISTEN_APPLICATION_NAME],
        )
        .await
        .expect("end the listening connection");
    rows.len() as u64
}

#[tokio::test]
async fn notify_delivers_within_100ms_and_resyncs_after_its_connection_is_killed() {
    let db = TestDb::new().await.unwrap();
    let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
    let bus = Bus::new(Arc::new(NotifyDriver::new(driver).unwrap()));
    let mut sub = bus.subscribe(&["t"]);
    sc_test_harness::wait_until("the listener to connect", Duration::from_secs(5), || {
        bus.status().connected
    })
    .await;

    let started = Instant::now();
    bus.publish("t", json!({ "n": 1 })).await.unwrap();
    let got = next_message(&mut sub, Duration::from_secs(1), "the notification").await;
    assert_eq!(got.payload, json!({ "n": 1 }));
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "took {:?}",
        started.elapsed()
    );

    assert_eq!(terminate_listener(&db).await, 1, "one listening connection");
    match next(
        &mut sub,
        Duration::from_secs(5),
        "the resync after reconnecting",
    )
    .await
    {
        Delivery::Resync { reason } => assert!(reason.contains("reconnect"), "{reason}"),
        other => panic!("expected a resync, got {other:?}"),
    }
    bus.publish("t", json!({ "n": 2 })).await.unwrap();
    let got = next_message(&mut sub, Duration::from_secs(1), "delivery again").await;
    assert_eq!(got.payload, json!({ "n": 2 }));
    assert!(bus.status().resyncs >= 1);
}

#[tokio::test]
async fn dual_delivers_once_and_through_the_table_when_notify_is_down() {
    let db = TestDb::new().await.unwrap();
    let listening: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
    ensure_table(listening.as_ref()).await.unwrap();
    // Both routes: one copy.
    let bus = Bus::new(Arc::new(DualDriver::new(listening).unwrap()));
    let mut sub = bus.subscribe(&["t"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    bus.publish("t", json!({ "n": 1 })).await.unwrap();
    next_message(&mut sub, Duration::from_secs(1), "the message").await;
    assert!(
        tokio::time::timeout(Duration::from_millis(2500), sub.next())
            .await
            .is_err(),
        "a second copy arrived"
    );

    // A driver that cannot listen: NOTIFY down for good. The table delivers.
    let deaf: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let deaf_bus = Bus::new(Arc::new(DualDriver::new(deaf).unwrap()));
    let mut deaf_sub = deaf_bus.subscribe(&["t"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    bus.publish("t", json!({ "n": 2 })).await.unwrap();
    let got = next_message(&mut deaf_sub, Duration::from_secs(3), "through the table").await;
    assert_eq!(got.payload, json!({ "n": 2 }));
}

#[tokio::test]
async fn auto_picks_poll_on_sqlite_and_notify_on_postgres() {
    let sqlite: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory().unwrap());
    assert_eq!(
        choose(sqlite.clone(), BusSetting::Auto)
            .unwrap()
            .driver_name(),
        "poll"
    );
    assert!(choose(sqlite.clone(), BusSetting::Notify).is_err());
    assert_eq!(
        choose(sqlite, BusSetting::Off).unwrap().driver_name(),
        "in-process"
    );

    let db = TestDb::new().await.unwrap();
    let pg: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    assert_eq!(
        choose(pg.clone(), BusSetting::Auto).unwrap().driver_name(),
        "notify+poll"
    );
    assert_eq!(
        choose(pg.clone(), BusSetting::Notify)
            .unwrap()
            .driver_name(),
        "notify"
    );
    assert_eq!(choose(pg, BusSetting::Poll).unwrap().driver_name(), "poll");

    assert_eq!(BusSetting::parse(None, None).unwrap(), BusSetting::Auto);
    assert_eq!(
        BusSetting::parse(Some("poll"), None).unwrap(),
        BusSetting::Poll
    );
    assert!(BusSetting::parse(Some("redis"), None).is_err());
    assert!(BusSetting::parse(Some("kafka"), None).is_err());
    assert_eq!(
        BusSetting::parse(Some("redis"), Some("redis://cache"))
            .unwrap()
            .as_str(),
        "redis"
    );
}

#[tokio::test]
async fn flush_waits_for_a_detached_publish() {
    let bus = Bus::new(Arc::new(InProcess::new()));
    let mut sub = bus.subscribe(&[]);
    bus.publish_detached("t", json!({})).unwrap();
    assert!(sc_bus::flush(Duration::from_secs(2)).await);
    next_message(&mut sub, Duration::from_secs(1), "the detached message").await;
    let _ = bus.status();
    let _: &dyn BusDriver = &InProcess::new();
}
