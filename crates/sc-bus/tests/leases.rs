//! Leases (TODO-bus B3.1): of two holders one wins, an unrenewed lease is
//! lost, a long job keeps it, and the database's clock decides.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use sc_bus::{Leases, ensure_leases_table};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_db_sqlite::SqliteDriver;
use sc_query::{Statement, TrustedSql, Value};
use sc_test_harness::TestDb;

/// Two drivers on one SQLite file, and the directory to remove.
fn sqlite_pair() -> (ScratchDir, Arc<dyn DatabaseDriver>, Arc<dyn DatabaseDriver>) {
    let dir = ScratchDir::new();
    let path = dir.0.join("leases.db");
    let a: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open(&path).unwrap());
    let b: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open(&path).unwrap());
    (dir, a, b)
}

struct ScratchDir(std::path::PathBuf);

impl ScratchDir {
    fn new() -> ScratchDir {
        let path = std::env::temp_dir().join(format!("sc-leases-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        ScratchDir(path)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn pg_pair(db: &TestDb) -> (Arc<dyn DatabaseDriver>, Arc<dyn DatabaseDriver>) {
    let a: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let b: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
    (a, b)
}

async fn one_of_two_wins(a: Arc<dyn DatabaseDriver>, b: Arc<dyn DatabaseDriver>) {
    ensure_leases_table(a.as_ref()).await.unwrap();
    ensure_leases_table(b.as_ref()).await.unwrap();
    let la = Leases::new(a, "node-a");
    let lb = Leases::new(b, "node-b");
    let ttl = Duration::from_secs(30);
    // At the same time: exactly one wins.
    let (wa, wb) = tokio::join!(la.claim("job", ttl), lb.claim("job", ttl));
    let (wa, wb) = (wa.unwrap(), wb.unwrap());
    assert!(wa ^ wb, "exactly one wins: a {wa}, b {wb}");
    let (winner, loser) = if wa { (&la, &lb) } else { (&lb, &la) };
    // The winner claiming again renews; the loser still loses.
    assert!(winner.claim("job", ttl).await.unwrap());
    assert!(!loser.claim("job", ttl).await.unwrap());
    assert!(!loser.renew("job", ttl).await.unwrap());
    // Another name is free.
    assert!(loser.claim("other", ttl).await.unwrap());
    // Released, it goes to the next one to ask.
    winner.release("job").await.unwrap();
    assert!(loser.claim("job", ttl).await.unwrap());
    let held = winner.holder_of("job").await.unwrap().unwrap();
    assert_eq!(held.holder, loser.holder());
    assert!(held.live);
}

#[tokio::test]
async fn of_two_holders_one_wins_on_sqlite() {
    let (_dir, a, b) = sqlite_pair();
    one_of_two_wins(a, b).await;
}

#[tokio::test]
async fn of_two_holders_one_wins_on_postgres() {
    let db = TestDb::new().await.unwrap();
    let (a, b) = pg_pair(&db).await;
    one_of_two_wins(a, b).await;
}

/// Many claimants, many rounds: never two winners.
#[tokio::test]
async fn never_two_winners_under_contention_on_postgres() {
    let db = TestDb::new().await.unwrap();
    let first: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    ensure_leases_table(first.as_ref()).await.unwrap();
    let mut holders = Vec::new();
    for n in 0..6 {
        let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::connect(&db.url()).await.unwrap());
        holders.push(Leases::new(driver, format!("node-{n}")));
    }
    for round in 0..10 {
        let name = format!("job-{round}");
        let claims = futures::future::join_all(
            holders
                .iter()
                .map(|l| l.claim(&name, Duration::from_secs(30))),
        )
        .await;
        let winners = claims.into_iter().filter(|c| *c.as_ref().unwrap()).count();
        assert_eq!(winners, 1, "round {round}");
    }
}

async fn an_unrenewed_lease_is_lost(a: Arc<dyn DatabaseDriver>, b: Arc<dyn DatabaseDriver>) {
    ensure_leases_table(a.as_ref()).await.unwrap();
    let la = Leases::new(a, "node-a");
    let lb = Leases::new(b, "node-b");
    assert!(la.claim("job", Duration::from_millis(200)).await.unwrap());
    assert!(!lb.claim("job", Duration::from_millis(200)).await.unwrap());
    // a stops renewing (it crashed): b gets it once it has expired.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!la.holder_of("job").await.unwrap().unwrap().live);
    assert!(lb.claim("job", Duration::from_secs(30)).await.unwrap());
    // a's late renewal does not take it back.
    assert!(!la.renew("job", Duration::from_secs(30)).await.unwrap());
    assert_eq!(la.holder_of("job").await.unwrap().unwrap().holder, "node-b");
}

#[tokio::test]
async fn a_holder_that_stops_renewing_loses_it_on_sqlite() {
    let (_dir, a, b) = sqlite_pair();
    an_unrenewed_lease_is_lost(a, b).await;
}

#[tokio::test]
async fn a_holder_that_stops_renewing_loses_it_on_postgres() {
    let db = TestDb::new().await.unwrap();
    let (a, b) = pg_pair(&db).await;
    an_unrenewed_lease_is_lost(a, b).await;
}

async fn a_long_job_keeps_it(a: Arc<dyn DatabaseDriver>, b: Arc<dyn DatabaseDriver>) {
    ensure_leases_table(a.as_ref()).await.unwrap();
    let la = Arc::new(Leases::new(a, "node-a"));
    let lb = Leases::new(b, "node-b");
    let ttl = Duration::from_millis(200);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let holder = la.clone();
    // A job that takes five leases.
    let job = tokio::runtime::Handle::current().spawn(async move {
        holder
            .hold("job", ttl, async move {
                let _ = started_tx.send(());
                tokio::time::sleep(Duration::from_millis(1000)).await;
                "done"
            })
            .await
    });
    started_rx.await.unwrap();
    for _ in 0..8 {
        assert!(
            !lb.claim("job", ttl).await.unwrap(),
            "the other node took a lease that was being renewed"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(job.await.unwrap().unwrap(), Some("done"));
    // Released at the end: free at once, not after it expires.
    assert!(lb.claim("job", Duration::from_secs(30)).await.unwrap());
    // And `hold` while another has it does not run the work.
    let ran = la.hold("job", ttl, async { "ran" }).await.unwrap();
    assert_eq!(ran, None);
}

#[tokio::test]
async fn a_long_job_keeps_its_lease_on_sqlite() {
    let (_dir, a, b) = sqlite_pair();
    a_long_job_keeps_it(a, b).await;
}

#[tokio::test]
async fn a_long_job_keeps_its_lease_on_postgres() {
    let db = TestDb::new().await.unwrap();
    let (a, b) = pg_pair(&db).await;
    a_long_job_keeps_it(a, b).await;
}

/// The expiry is written and compared by the database's clock. A node whose
/// own clock is an hour out makes no difference: nothing of the node's clock
/// goes into the row. Here the row is written as the database sees it, an
/// hour out either way, as a node that did use its own clock would have.
async fn the_database_clock_decides(db: Arc<dyn DatabaseDriver>, sqlite: bool) {
    ensure_leases_table(db.as_ref()).await.unwrap();
    let leases = Leases::new(db.clone(), "node-a");
    let other = Leases::new(db.clone(), "node-b");
    assert!(leases.claim("job", Duration::from_secs(60)).await.unwrap());
    // What the row holds is about 60 s past the database's now.
    let now_sql = if sqlite {
        "CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)"
    } else {
        "CAST(EXTRACT(EPOCH FROM clock_timestamp()) * 1000 AS BIGINT)"
    };
    let rows = db
        .query(&Statement::raw(
            TrustedSql::composed(format!(
                "SELECT \"lease_until\" - {now_sql} FROM \"_fd_leases\" WHERE \"name\" = 'job'"
            )),
            Vec::new(),
        ))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    let Some(Value::Int(left)) = rows[0].get_index(0).cloned() else {
        panic!("no lease_until: {rows:?}");
    };
    assert!((55_000..=60_000).contains(&left), "{left} ms left");
    // Pushed an hour into the past: expired for everybody, whatever their
    // clock says.
    let set = |delta: i64| {
        Statement::raw(
            TrustedSql::composed(format!(
                "UPDATE \"_fd_leases\" SET \"lease_until\" = {now_sql} + {delta}"
            )),
            Vec::new(),
        )
    };
    db.query(&set(-3_600_000))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    assert!(other.claim("job", Duration::from_secs(60)).await.unwrap());
    // An hour into the future: held, though no node's clock wrote it.
    db.query(&set(3_600_000))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    assert!(!leases.claim("job", Duration::from_secs(60)).await.unwrap());
}

#[tokio::test]
async fn the_database_clock_decides_on_sqlite() {
    let (_dir, a, _b) = sqlite_pair();
    the_database_clock_decides(a, true).await;
}

#[tokio::test]
async fn the_database_clock_decides_on_postgres() {
    let db = TestDb::new().await.unwrap();
    let (a, _b) = pg_pair(&db).await;
    the_database_clock_decides(a, false).await;
}
