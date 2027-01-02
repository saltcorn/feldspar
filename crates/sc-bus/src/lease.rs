//! Leases (TODO-bus §4, B3.1): which node does a job that must run once.
//!
//! A message cannot decide who does a job, because a message can be lost. The
//! database decides, the way it already does for workflow runs: a row of
//! `_fd_leases` per job (`name`, `holder`, `lease_until`), claimed with a
//! conditional write that only one node can win, renewed while the job runs,
//! and free again once it expires. A crashed node needs no detection: its
//! lease runs out.
//!
//! - **The lease stops two nodes running a job at the same time. It does not
//!   say whether the job is due.** After claiming, the caller reads the job's
//!   stored state again (a trigger's `last_run_at`, a backup schedule's
//!   status) and stops if another node has just done it.
//! - **The database's clock decides** when a lease expires, never a node's
//!   own: `lease_until` is written and compared in SQL, as milliseconds since
//!   the epoch by the database's `now`. A node whose clock is wrong changes
//!   nothing.
//! - **A single server claims every lease at once**, so it behaves as it did
//!   before there were leases.
//!
//! [`Leases::hold`] is the usual way in: claim, run the work while a keeper
//! renews the lease every half lease, then release it.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use sc_db::DatabaseDriver;
use sc_error::Result;
use sc_query::{Statement, TrustedSql, Value};

/// The table of leases.
pub const LEASES_TABLE: &str = "_fd_leases";

/// The shortest wait between renewals, whatever the lease: a test's lease of a
/// few milliseconds must not become a busy loop.
const MIN_RENEW_EVERY: Duration = Duration::from_millis(10);

/// The database's now, in milliseconds since the epoch, as SQL.
pub(crate) fn db_now(sqlite: bool) -> &'static str {
    if sqlite {
        "CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)"
    } else {
        "CAST(EXTRACT(EPOCH FROM clock_timestamp()) * 1000 AS BIGINT)"
    }
}

fn placeholder(sqlite: bool, n: usize) -> String {
    if sqlite {
        format!("?{n}")
    } else {
        format!("${n}")
    }
}

async fn run(db: &dyn DatabaseDriver, sql: String, binds: Vec<Value>) -> Result<Vec<sc_db::Row>> {
    db.query(&Statement::raw(TrustedSql::composed(sql), binds))
        .await?
        .try_collect()
        .await
}

fn millis(ttl: Duration) -> i64 {
    i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX).max(1)
}

/// Make `_fd_leases` if it is not there: the bootstrap's step, on both
/// databases. Its own DDL, like `_fd_bus`, so the expiry is compared in SQL as
/// an integer on both.
pub async fn ensure_leases_table(db: &dyn DatabaseDriver) -> Result<()> {
    let sql = if db.dialect().is_sqlite() {
        "CREATE TABLE IF NOT EXISTS \"_fd_leases\" (\
         \"name\" TEXT PRIMARY KEY NOT NULL, \
         \"holder\" TEXT NOT NULL, \
         \"lease_until\" INTEGER NOT NULL)"
    } else {
        "CREATE TABLE IF NOT EXISTS \"_fd_leases\" (\
         \"name\" TEXT PRIMARY KEY, \
         \"holder\" TEXT NOT NULL, \
         \"lease_until\" BIGINT NOT NULL)"
    };
    run(db, sql.to_owned(), Vec::new()).await?;
    Ok(())
}

/// Who holds a lease, as the database says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseHolder {
    /// The holder's id ([`Leases::holder`]).
    pub holder: String,
    /// Whether the lease is still live by the database's clock.
    pub live: bool,
}

/// The leases of one holder: a node, or one catalog of a test that plays two.
pub struct Leases {
    db: Arc<dyn DatabaseDriver>,
    holder: String,
}

impl std::fmt::Debug for Leases {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Leases")
            .field("holder", &self.holder)
            .finish()
    }
}

/// A holder id for this process: the host's name, the process id and a
/// random part, so two processes on one host, or two catalogs in one process,
/// are never the same holder. Read by an operator looking at `_fd_leases`;
/// never authority.
pub fn holder_id() -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "node".to_owned());
    let random = uuid::Uuid::new_v4().simple().to_string();
    format!("{host}:{}:{}", std::process::id(), &random[..8])
}

impl Leases {
    /// The leases `holder` takes on `db`, whose `_fd_leases` the bootstrap
    /// made ([`ensure_leases_table`]).
    pub fn new(db: Arc<dyn DatabaseDriver>, holder: impl Into<String>) -> Leases {
        Leases {
            db,
            holder: holder.into(),
        }
    }

    /// Who this is.
    pub fn holder(&self) -> &str {
        &self.holder
    }

    /// Claim `name` for `ttl`: true when this holder now has it. It wins when
    /// nobody holds it, when the lease has expired by the database's clock, or
    /// when it holds it already (which renews it).
    ///
    /// One conditional write: of two nodes claiming at once, the database
    /// lets one change the row, and the other's condition no longer holds.
    pub async fn claim(&self, name: &str, ttl: Duration) -> Result<bool> {
        let sqlite = self.db.dialect().is_sqlite();
        let now = db_now(sqlite);
        let (p1, p2, p3) = (
            placeholder(sqlite, 1),
            placeholder(sqlite, 2),
            placeholder(sqlite, 3),
        );
        let sql = format!(
            "INSERT INTO \"_fd_leases\" (\"name\", \"holder\", \"lease_until\") \
             VALUES ({p1}, {p2}, {now} + {p3}) \
             ON CONFLICT (\"name\") DO UPDATE SET \
             \"holder\" = excluded.\"holder\", \"lease_until\" = excluded.\"lease_until\" \
             WHERE \"_fd_leases\".\"lease_until\" < {now} \
             OR \"_fd_leases\".\"holder\" = excluded.\"holder\""
        );
        run(
            self.db.as_ref(),
            sql,
            vec![
                Value::Text(name.to_owned()),
                Value::Text(self.holder.clone()),
                Value::Int(millis(ttl)),
            ],
        )
        .await?;
        Ok(self
            .holder_of(name)
            .await?
            .is_some_and(|h| h.live && h.holder == self.holder))
    }

    /// Extend this holder's lease on `name` by `ttl` from the database's now:
    /// true when it still held it. A lease another node has taken since is
    /// not taken back.
    pub async fn renew(&self, name: &str, ttl: Duration) -> Result<bool> {
        let sqlite = self.db.dialect().is_sqlite();
        let now = db_now(sqlite);
        let sql = format!(
            "UPDATE \"_fd_leases\" SET \"lease_until\" = {now} + {} \
             WHERE \"name\" = {} AND \"holder\" = {}",
            placeholder(sqlite, 1),
            placeholder(sqlite, 2),
            placeholder(sqlite, 3)
        );
        run(
            self.db.as_ref(),
            sql,
            vec![
                Value::Int(millis(ttl)),
                Value::Text(name.to_owned()),
                Value::Text(self.holder.clone()),
            ],
        )
        .await?;
        Ok(self
            .holder_of(name)
            .await?
            .is_some_and(|h| h.live && h.holder == self.holder))
    }

    /// Give `name` up, if this holder has it, so another node need not wait
    /// for it to expire.
    pub async fn release(&self, name: &str) -> Result<()> {
        let sqlite = self.db.dialect().is_sqlite();
        let sql = format!(
            "DELETE FROM \"_fd_leases\" WHERE \"name\" = {} AND \"holder\" = {}",
            placeholder(sqlite, 1),
            placeholder(sqlite, 2)
        );
        run(
            self.db.as_ref(),
            sql,
            vec![
                Value::Text(name.to_owned()),
                Value::Text(self.holder.clone()),
            ],
        )
        .await?;
        Ok(())
    }

    /// Who holds `name`, if anybody has a row for it.
    pub async fn holder_of(&self, name: &str) -> Result<Option<LeaseHolder>> {
        let sqlite = self.db.dialect().is_sqlite();
        let sql = format!(
            "SELECT \"holder\", CASE WHEN \"lease_until\" >= {} THEN 1 ELSE 0 END \
             FROM \"_fd_leases\" WHERE \"name\" = {}",
            db_now(sqlite),
            placeholder(sqlite, 1)
        );
        let rows = run(self.db.as_ref(), sql, vec![Value::Text(name.to_owned())]).await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let holder = match row.get_index(0) {
            Some(Value::Text(h)) => h.clone(),
            _ => return Ok(None),
        };
        let live = matches!(row.get_index(1), Some(Value::Int(1)));
        Ok(Some(LeaseHolder { holder, live }))
    }

    /// Run `work` holding `name`: claim it for `ttl`, renew it every half
    /// `ttl` while `work` runs, and release it after. `None` when another
    /// node holds it, and `work` is not started.
    ///
    /// A renewal that fails, or finds the lease lost, is logged and the work
    /// goes on: it cannot be stopped half way, and the caller's re-read of the
    /// stored state after claiming is what keeps a job from running twice in
    /// the ordinary case.
    pub async fn hold<T>(
        &self,
        name: &str,
        ttl: Duration,
        work: impl Future<Output = T>,
    ) -> Result<Option<T>> {
        if !self.claim(name, ttl).await? {
            return Ok(None);
        }
        let out = self.keep(name, ttl, work).await;
        if let Err(e) = self.release(name).await {
            sc_log::log_verbose!("lease `{name}`: releasing it failed ({e}); it expires instead");
        }
        Ok(Some(out))
    }

    /// Renew `name` every half `ttl` while `work` runs: the keeper, for a
    /// caller that claimed the lease itself.
    pub async fn keep<T>(&self, name: &str, ttl: Duration, work: impl Future<Output = T>) -> T {
        let every = (ttl / 2).max(MIN_RENEW_EVERY);
        let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut work = std::pin::pin!(work);
        let mut warned = false;
        loop {
            tokio::select! {
                biased;
                out = &mut work => return out,
                _ = ticks.tick() => {
                    // Awaited here, outside the select, so it is never dropped
                    // half done.
                    match self.renew(name, ttl).await {
                        Ok(true) => {}
                        Ok(false) if !warned => {
                            warned = true;
                            sc_log::log_warn!(
                                "lease `{name}`: lost while its job was running; \
                                 another node may start it"
                            );
                        }
                        Ok(false) => {}
                        Err(e) => sc_log::log_warn!("lease `{name}`: renewing it failed: {e}"),
                    }
                }
            }
        }
    }
}
