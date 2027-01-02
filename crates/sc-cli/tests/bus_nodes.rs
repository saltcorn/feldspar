//! Two servers on one database (TODO-bus B1.1, B1.3, B1.5, B2.1, B2.4): what
//! one node changes, the other acts on, through the message bus, with each
//! driver, and with the bus off through the backstops.
//!
//! A "node" here is what `serve` assembles that the bus reaches: its own
//! connection pool and catalog, its own bus, the application mounts, a
//! database session store with its cache, and the [`BusListener`].
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sc_app::{Application, FrameworkRef};
use sc_auth::SessionStore;
use sc_bus::BusSetting;
use sc_catalog::{Catalog, DataField, SchemaChanged};
use sc_config::SwitchKind;
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_server::{AppMounts, BusListener};
use sc_test_harness::TestDb;
use sc_types::{BasicType, Role, TypeRef};

struct Node {
    catalog: Arc<Catalog>,
    apps: Arc<AppMounts>,
    sessions: Arc<SessionStore>,
}

/// A node on `db` with the bus `setting` gives. `session_cache` is how long
/// its session cache trusts an entry; `backstop` how often it re-reads the
/// live configuration with no message.
async fn node(
    db: &TestDb,
    setting: BusSetting,
    session_cache: chrono::Duration,
    backstop: Duration,
) -> Result<Node> {
    // Its own pool, with what a `LISTEN` connection is opened from.
    let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    db.on_teardown(catalog.teardown_hook());
    sc_auth::bootstrap(&catalog).await?;
    sc_app::bootstrap(&catalog).await?;
    sc_config::bootstrap(&catalog).await?;
    catalog.install_bus(setting).await?;
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let sessions = Arc::new(SessionStore::database_with(
        catalog.clone(),
        chrono::Duration::hours(1),
        session_cache,
        1000,
    ));
    BusListener::new(apps.clone(), sessions.clone())
        .with_backstop(backstop)
        .spawn();
    // The listener subscribes when it starts; a NOTIFY sent before its
    // `LISTEN` reaches nobody (the poll driver would replay it).
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(Node {
        catalog,
        apps,
        sessions,
    })
}

/// Two nodes, `a` and `b`, on one fresh database.
async fn pair(setting: BusSetting) -> Result<(TestDb, Node, Node)> {
    let db = TestDb::new().await?;
    // A long cache and a long backstop: what reaches `b` in the time the test
    // allows came over the bus.
    let a = node(
        &db,
        setting.clone(),
        chrono::Duration::minutes(10),
        Duration::from_secs(600),
    )
    .await?;
    let b = node(
        &db,
        setting,
        chrono::Duration::minutes(10),
        Duration::from_secs(600),
    )
    .await?;
    Ok((db, a, b))
}

/// Wait until `check` holds, for at most `within`; `false` if it never did.
async fn eventually<F, Fut>(within: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + within;
    loop {
        if check().await {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Signed in on `a`, and the session cached on `b`.
async fn signed_in(a: &Node, b: &Node, email: &str) -> Result<(sc_auth::User, String)> {
    let user = sc_auth::create_user(&a.catalog, email, "a-long-password-1", Role::ADMIN).await?;
    let token = a.sessions.login(user.clone()).await?;
    assert!(
        b.sessions.user_for(&token).await?.is_some(),
        "b sees the session"
    );
    Ok((user, token))
}

async fn refused_on(node: &Node, token: &str, within: Duration) -> bool {
    eventually(within, || async {
        node.sessions.user_for(token).await.unwrap().is_none()
    })
    .await
}

/// B1.1: a logout, and ending a user's sessions, on one node is refused on the
/// other at once, though the other holds the session in its cache.
async fn sessions_end_everywhere(setting: BusSetting, within: Duration) -> Result<()> {
    let (_db, a, b) = pair(setting.clone()).await?;
    let (_, token) = signed_in(&a, &b, "logout@example.com").await?;
    assert!(a.sessions.logout(&token).await?);
    assert!(
        refused_on(&b, &token, within).await,
        "{setting:?}: a logout on a is refused on b within {within:?}"
    );

    // What `feldspar user end-sessions` does (B1.2), and disabling a user.
    let (user, token) = signed_in(&a, &b, "ended@example.com").await?;
    let ended = sc_cli::respond::end_sessions(&a.catalog, user.id(), false).await?;
    assert_eq!(ended.sessions, 1);
    assert!(
        refused_on(&b, &token, within).await,
        "{setting:?}: end-sessions on a is refused on b within {within:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_logout_reaches_the_other_node_with_notify() -> Result<()> {
    sessions_end_everywhere(BusSetting::Notify, Duration::from_secs(1)).await
}

#[tokio::test]
async fn a_logout_reaches_the_other_node_with_poll() -> Result<()> {
    sessions_end_everywhere(BusSetting::Poll, Duration::from_secs(2)).await
}

/// `bus = "redis"` (TODO-bus B6.1), when there is a Redis to test against:
/// `$SC_TEST_REDIS` (`host:port`), else `127.0.0.1:6379`. Without one the test
/// says so and passes.
#[tokio::test]
async fn a_logout_reaches_the_other_node_with_redis() -> Result<()> {
    let address = std::env::var("SC_TEST_REDIS").unwrap_or_else(|_| "127.0.0.1:6379".into());
    if tokio::net::TcpStream::connect(&address).await.is_err() {
        eprintln!("skipped: no Redis at {address} (set SC_TEST_REDIS)");
        return Ok(());
    }
    let url = sc_bus::RedisUrl::parse(&format!("redis://{address}"))?;
    sessions_end_everywhere(BusSetting::Redis(url), Duration::from_secs(1)).await
}

/// With the bus off, the other node's cache is the bound: an entry is trusted
/// for its freshness, then read again.
#[tokio::test]
async fn with_the_bus_off_a_logout_reaches_the_other_node_within_the_cache_ttl() -> Result<()> {
    let db = TestDb::new().await?;
    let fresh = chrono::Duration::seconds(1);
    let a = node(&db, BusSetting::Off, fresh, Duration::from_secs(600)).await?;
    let b = node(&db, BusSetting::Off, fresh, Duration::from_secs(600)).await?;
    let (user, token) = signed_in(&a, &b, "off@example.com").await?;
    sc_cli::respond::end_sessions(&a.catalog, user.id(), false).await?;
    assert!(refused_on(&b, &token, Duration::from_secs(3)).await);
    Ok(())
}

/// B1.4/B1.5: a switch set on one node (the command line's
/// `sc_cli::respond::apply_switch`) is enforced on the other.
async fn switches_reach_the_other_node(setting: BusSetting, within: Duration) -> Result<()> {
    let (_db, a, b) = pair(setting.clone()).await?;
    let app = uuid::Uuid::new_v4();
    let command = sc_cli::respond::parse_route_switch(&[
        "disable".into(),
        "shop".into(),
        "/api/export".into(),
        "--reason".into(),
        "scraping".into(),
    ])?;
    let (changed, state) = sc_cli::respond::apply_switch(&a.catalog, app, &command).await?;
    assert!(changed);
    assert_eq!(state.routes.len(), 1);
    let id = app.to_string();
    assert!(
        eventually(within, || async {
            b.apps
                .switches()
                .refusal(&id, false, "/api/export/all")
                .is_some()
        })
        .await,
        "{setting:?}: the route is refused on b within {within:?}"
    );
    assert!(
        b.apps
            .switches()
            .refusal(&id, false, "/api/orders")
            .is_none()
    );

    // And undone.
    let undo = sc_cli::respond::SwitchCommand {
        on: false,
        ..command
    };
    sc_cli::respond::apply_switch(&a.catalog, app, &undo).await?;
    assert!(
        eventually(within, || async { b.apps.switches().get(&id).is_none() }).await,
        "{setting:?}: the undo reaches b"
    );
    Ok(())
}

#[tokio::test]
async fn a_switch_reaches_the_other_node_with_notify() -> Result<()> {
    switches_reach_the_other_node(BusSetting::Notify, Duration::from_secs(1)).await
}

#[tokio::test]
async fn a_switch_reaches_the_other_node_with_poll() -> Result<()> {
    switches_reach_the_other_node(BusSetting::Poll, Duration::from_secs(2)).await
}

/// With the bus off, the backstop re-reads the configuration: here every
/// 300 ms, in production every minute ([`sc_server::CONFIG_BACKSTOP`]).
#[tokio::test]
async fn with_the_bus_off_a_switch_reaches_the_other_node_at_the_backstop() -> Result<()> {
    let db = TestDb::new().await?;
    let cache = chrono::Duration::minutes(10);
    let a = node(&db, BusSetting::Off, cache, Duration::from_secs(600)).await?;
    let b = node(&db, BusSetting::Off, cache, Duration::from_millis(300)).await?;
    let app = uuid::Uuid::new_v4();
    let command = sc_cli::respond::parse_app_switch("read-only", &["shop".into(), "--on".into()])?;
    sc_cli::respond::apply_switch(&a.catalog, app, &command).await?;
    let id = app.to_string();
    assert!(
        eventually(Duration::from_secs(3), || async {
            b.apps.switches().refusal(&id, true, "/").is_some()
        })
        .await
    );
    // Read-only refuses a write, not a read.
    assert!(b.apps.switches().refusal(&id, false, "/").is_none());
    assert_eq!(
        b.apps.switches().get(&id).map(|s| s.read_only.is_some()),
        Some(true)
    );
    assert!(matches!(command.kind, SwitchKind::ReadOnly));
    Ok(())
}

/// B1.3: a live setting changed elsewhere (the command line's `set-cfg`) is in
/// effect on a running node.
#[tokio::test]
async fn a_setting_changed_elsewhere_is_in_effect() -> Result<()> {
    let (_db, a, b) = pair(BusSetting::Auto).await?;
    assert!(!b.apps.shared_session_cookie());
    sc_config::set_config(&a.catalog, "shared_session_cookie", serde_json::json!(true)).await?;
    assert!(
        eventually(Duration::from_secs(2), || async {
            b.apps.shared_session_cookie()
        })
        .await,
        "the setting is live on b"
    );
    Ok(())
}

fn id_field() -> DataField {
    DataField::plain("id", TypeRef::Basic(BasicType::Int))
        .required()
        .primary_key()
        .generated(sc_db::ColumnGenerator::Identity)
}

/// B2.1: a table and an application made on one node are served by the other.
async fn the_catalog_reaches_the_other_node(setting: BusSetting) -> Result<()> {
    let (_db, a, b) = pair(setting.clone()).await?;
    a.catalog.create_table("shipments", &[id_field()]).await?;
    a.catalog
        .notify_schema_changed(&SchemaChanged::TableCreated("shipments".into()))?;
    assert!(
        eventually(Duration::from_secs(2), || async {
            b.catalog.get("shipments").unwrap().is_some()
        })
        .await,
        "{setting:?}: b knows the new table"
    );

    let app = Application::new(
        "Depot",
        "depot",
        FrameworkRef::new("none").with("store", "apps"),
    );
    sc_app::save_application(&a.catalog, &app).await?;
    assert!(
        eventually(Duration::from_secs(2), || async {
            b.apps.app_id("depot", None).is_some()
        })
        .await,
        "{setting:?}: b mounts the new application"
    );
    Ok(())
}

#[tokio::test]
async fn the_catalog_reaches_the_other_node_with_notify() -> Result<()> {
    the_catalog_reaches_the_other_node(BusSetting::Notify).await
}

#[tokio::test]
async fn the_catalog_reaches_the_other_node_with_poll() -> Result<()> {
    the_catalog_reaches_the_other_node(BusSetting::Poll).await
}

/// B2.1: a message that never arrives is covered by a resync. Here `b` hears
/// nothing `a` publishes (its bus reaches its own process only); the resync a
/// reconnect or a sequence gap would raise makes it read everything again.
#[tokio::test]
async fn a_resync_covers_a_lost_message() -> Result<()> {
    let db = TestDb::new().await?;
    let cache = chrono::Duration::minutes(10);
    let a = node(&db, BusSetting::Auto, cache, Duration::from_secs(600)).await?;

    let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    db.on_teardown(catalog.teardown_hook());
    let deaf = Arc::new(sc_bus::InProcess::new());
    catalog.set_bus(Some(Arc::new(sc_bus::Bus::new(deaf.clone()))));
    let apps = Arc::new(AppMounts::new(catalog.clone()));
    let sessions = Arc::new(SessionStore::database_with(
        catalog.clone(),
        chrono::Duration::hours(1),
        cache,
        100,
    ));
    BusListener::new(apps.clone(), sessions.clone())
        .with_backstop(Duration::from_secs(600))
        .spawn();
    tokio::time::sleep(Duration::from_millis(100)).await;

    a.catalog.create_table("lost", &[id_field()]).await?;
    a.catalog
        .notify_schema_changed(&SchemaChanged::TableCreated("lost".into()))?;
    sc_config::set_config(&a.catalog, "shared_session_cookie", serde_json::json!(true)).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(catalog.get("lost")?.is_none(), "b heard nothing");

    use sc_bus::BusDriver as _;
    deaf.hub().resync("test", "a message was lost");
    assert!(
        eventually(Duration::from_secs(2), || async {
            catalog.get("lost").unwrap().is_some() && apps.shared_session_cookie()
        })
        .await,
        "the resync read the table and the setting"
    );
    Ok(())
}

/// B2.2: a workflow run started elsewhere (`feldspar` on the command line)
/// tells a running node's engine at once, rather than at the end of its
/// trust window: the other node's wakeup cache moves to the run's time.
#[tokio::test]
async fn a_run_started_elsewhere_is_noted_at_once() -> Result<()> {
    use sc_agent::{AgentLoop, Run, RunCaller, RunKind, RunState};
    let (_db, a, b) = pair(BusSetting::Auto).await?;
    sc_agent::bootstrap_runs(&a.catalog).await?;
    // b has asked the database, and nothing wants its engine.
    let wakeups = b.catalog.run_wakeups();
    let scan = wakeups.begin_scan();
    wakeups.scanned(scan, chrono::Utc::now(), None);
    assert_eq!(wakeups.earliest(), None);

    let mut run = Run::new("approve_order", &RunCaller::system(), &AgentLoop::new(20));
    run.kind = RunKind::Workflow;
    run.state = RunState::Waiting;
    let wake = chrono::Utc::now() + chrono::Duration::seconds(30);
    run.wake_at = Some(wake);
    sc_agent::save_run(&a.catalog, &run).await?;
    assert!(
        eventually(Duration::from_secs(1), || async {
            b.catalog
                .run_wakeups()
                .earliest()
                .is_some_and(|at| (at - wake).num_milliseconds().abs() < 1000)
        })
        .await,
        "b's engine knows of the run"
    );
    Ok(())
}
