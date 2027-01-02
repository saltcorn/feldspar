//! The Redis driver (TODO-bus B6.1), against a real Redis.
//!
//! The server is `$SC_TEST_REDIS` (`host:port`), else `127.0.0.1:6379`. With
//! none there each test says so and passes: Redis is optional, and most
//! machines that run the suite have none. To run them:
//!
//!     docker run -d --name fd-bus-redis -p 127.0.0.1:6379:6379 redis:7-alpine

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use sc_bus::{
    Bus, BusSetting, Delivery, Message, REDIS_CHANNEL_PREFIX, RedisDriver, RedisDualDriver,
    RedisUrl, Subscription, choose, database_channel, ensure_table,
};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_test_harness::TestDb;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The tests that end every subscription on the server run one at a time.
static KILLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn address() -> String {
    std::env::var("SC_TEST_REDIS").unwrap_or_else(|_| "127.0.0.1:6379".to_owned())
}

/// The URL of the test Redis, or `None` (said on stderr) when there is none.
async fn redis() -> Option<RedisUrl> {
    let address = address();
    match tokio::time::timeout(Duration::from_secs(1), TcpStream::connect(&address)).await {
        Ok(Ok(_)) => Some(RedisUrl::parse(&format!("redis://{address}")).unwrap()),
        _ => {
            eprintln!(
                "skipped: no Redis at {address} (set SC_TEST_REDIS, or run \
                 `docker run -d -p 127.0.0.1:6379:6379 redis:7-alpine`)"
            );
            None
        }
    }
}

/// Send one command on a connection of its own; the raw reply.
async fn command(args: &[&str]) -> String {
    let mut stream = TcpStream::connect(address()).await.unwrap();
    let mut out = format!("*{}\r\n", args.len());
    for arg in args {
        out.push_str(&format!("${}\r\n{arg}\r\n", arg.len()));
    }
    stream.write_all(out.as_bytes()).await.unwrap();
    let mut buf = vec![0; 256];
    let n = stream.read(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

async fn next(sub: &mut Subscription, within: Duration, what: &str) -> Delivery {
    match tokio::time::timeout(within, sub.next()).await {
        Ok(Some(delivery)) => delivery,
        Ok(None) => panic!("the bus closed waiting for {what}"),
        Err(_) => panic!("nothing within {within:?} waiting for {what}"),
    }
}

async fn next_message(sub: &mut Subscription, within: Duration, what: &str) -> Message {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if let Delivery::Message(m) = next(sub, left, what).await {
            return m;
        }
    }
}

async fn connected(bus: &Bus) {
    sc_test_harness::wait_until("the subscription", Duration::from_secs(5), || {
        bus.status().connected
    })
    .await;
}

#[tokio::test]
async fn redis_delivers_within_100ms_and_resyncs_after_its_connection_is_killed() {
    let Some(url) = redis().await else { return };
    let _one_at_a_time = KILLING.lock().await;
    let channel = format!(
        "{REDIS_CHANNEL_PREFIX}test-{}",
        uuid::Uuid::new_v4().simple()
    );
    let bus = Bus::new(Arc::new(RedisDriver::new(url, channel)));
    let mut sub = bus.subscribe(&["t"]);
    connected(&bus).await;

    let started = Instant::now();
    bus.publish("t", json!({ "n": 1 })).await.unwrap();
    let got = next_message(&mut sub, Duration::from_secs(1), "the message").await;
    assert_eq!(got.payload, json!({ "n": 1 }));
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "took {:?}",
        started.elapsed()
    );

    let killed = command(&["CLIENT", "KILL", "TYPE", "pubsub"]).await;
    assert!(
        killed.starts_with(':') && !killed.starts_with(":0"),
        "{killed}"
    );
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
    // The publishing connection was not killed, and the new subscription hears it.
    bus.publish("t", json!({ "n": 2 })).await.unwrap();
    let got = next_message(&mut sub, Duration::from_secs(1), "delivery again").await;
    assert_eq!(got.payload, json!({ "n": 2 }));
    assert!(bus.status().resyncs >= 1);

    // A publishing connection that was closed is replaced, and the publish made.
    command(&["CLIENT", "KILL", "TYPE", "normal"]).await;
    bus.publish("t", json!({ "n": 3 })).await.unwrap();
    let got = next_message(
        &mut sub,
        Duration::from_secs(2),
        "after the publisher's loss",
    )
    .await;
    assert_eq!(got.payload, json!({ "n": 3 }));
}

/// Two servers on one database, both on `bus = "redis"`: each hears the other
/// through Redis at once, a message arrives once although the table carries it
/// too, and a killed subscription costs no resync, the table being there.
#[tokio::test]
async fn two_servers_on_redis_hear_each_other_once_and_need_no_resync() {
    let Some(url) = redis().await else { return };
    let db = TestDb::new().await.unwrap();
    let a: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let b: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
    ensure_table(a.as_ref()).await.unwrap();
    let bus_a = choose(a.clone(), BusSetting::Redis(url.clone())).unwrap();
    assert_eq!(bus_a.driver_name(), "redis+poll");
    let bus_b = Bus::new(Arc::new(RedisDualDriver::new(b.clone(), url)));
    let mut sub_a = bus_a.subscribe(&["t"]);
    let mut sub_b = bus_b.subscribe(&["t"]);
    connected(&bus_a).await;
    connected(&bus_b).await;
    // Let each table reader find its place.
    tokio::time::sleep(Duration::from_millis(300)).await;

    let started = Instant::now();
    bus_a.publish("t", json!({ "from": "a" })).await.unwrap();
    let got = next_message(&mut sub_b, Duration::from_secs(1), "a's message at b").await;
    assert_eq!(got.payload, json!({ "from": "a" }));
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "took {:?}",
        started.elapsed()
    );
    next_message(&mut sub_a, Duration::from_secs(1), "a's own message").await;
    bus_b.publish("t", json!({ "from": "b" })).await.unwrap();
    let got = next_message(&mut sub_a, Duration::from_secs(1), "b's message at a").await;
    assert_eq!(got.payload, json!({ "from": "b" }));
    next_message(&mut sub_b, Duration::from_secs(1), "b's own message").await;
    // The table's copies come within its second, and are dropped.
    assert!(
        tokio::time::timeout(Duration::from_millis(2500), sub_b.next())
            .await
            .is_err(),
        "a second copy arrived"
    );

    let _one_at_a_time = KILLING.lock().await;
    command(&["CLIENT", "KILL", "TYPE", "pubsub"]).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    bus_a.publish("t", json!({ "n": 2 })).await.unwrap();
    let got = next_message(&mut sub_b, Duration::from_secs(3), "after the kill").await;
    assert_eq!(got.payload, json!({ "n": 2 }));
    assert_eq!(bus_b.status().resyncs, 0, "the table covered the reconnect");
    drop(_one_at_a_time);

    // Both servers of the database share its channel; another database has its own.
    let channel = database_channel(a.as_ref()).await.unwrap();
    assert!(channel.starts_with(REDIS_CHANNEL_PREFIX), "{channel}");
    assert_eq!(database_channel(b.as_ref()).await.unwrap(), channel);
    let other = TestDb::new().await.unwrap();
    let other: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(other.pool().clone()));
    assert_ne!(database_channel(other.as_ref()).await.unwrap(), channel);
}

/// With Redis gone, `redis` still delivers, through the table.
#[tokio::test]
async fn with_redis_unreachable_hints_go_through_the_table() {
    let db = TestDb::new().await.unwrap();
    let a: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    ensure_table(a.as_ref()).await.unwrap();
    // Nothing listens on port 1.
    let nowhere = RedisUrl::parse("redis://:pw@127.0.0.1:1").unwrap();
    let bus_a = Bus::new(Arc::new(RedisDualDriver::new(a.clone(), nowhere.clone())));
    let bus_b = Bus::new(Arc::new(RedisDualDriver::new(a, nowhere)));
    let mut sub_b = bus_b.subscribe(&["t"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    bus_a.publish("t", json!({ "n": 1 })).await.unwrap();
    let got = next_message(&mut sub_b, Duration::from_secs(3), "through the table").await;
    assert_eq!(got.payload, json!({ "n": 1 }));
}
