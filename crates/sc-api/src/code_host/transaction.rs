//! `db.transaction(async (tx) => …, options)`: the transaction a code body
//! opens, works in and finishes itself.
//!
//! The guest sends `{ op: "transaction", what: "begin" }`, then its plans
//! tagged with the id it was answered, then `commit` or `rollback`. The open
//! transaction is kept here, between those requests, on the run's `db` handle,
//! so a run that ends without finishing one (its time was up, it forgot the
//! `await`) drops it, and dropping it rolls it back.
//!
//! What else a body may do meanwhile:
//!
//! - **`fetch`, `llm`, `mail` and the file stores** work as ever. None of them
//!   is part of the transaction, and nothing undoes them.
//! - **A trigger** it runs joins the transaction, as one run from a workflow
//!   step joins the step's. On a connection of its own it could wait for a row
//!   this transaction has locked, while the body waits for the trigger.
//! - **The outer `db`** is refused, for that reason, and because a write
//!   through it would stay when the transaction is rolled back.
//!
//! Inside a transaction already (a workflow step, `run_code`, a trigger that
//! joined one) this is a savepoint of it.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sc_access::rows;
use sc_catalog::{Isolation, SharedTx, Timeouts, TxSettings};
use sc_error::{Error, Result};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use tokio::sync::oneshot;

use super::TableHost;

/// The savepoint a transaction inside a transaction is.
const SAVEPOINT: &str = "sc_code_tx";

/// `db.transaction()`'s second argument.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    /// How long the transaction may stay open.
    timeout_ms: Option<u64>,
    /// How long a statement in it may wait for somebody else's lock.
    lock_timeout_ms: Option<u64>,
    /// Refuse writes.
    #[serde(default)]
    read_only: bool,
    isolation: Option<IsolationName>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
enum IsolationName {
    #[serde(rename = "read committed")]
    ReadCommitted,
    #[serde(rename = "repeatable read")]
    RepeatableRead,
    #[serde(rename = "serializable")]
    Serializable,
}

impl From<IsolationName> for Isolation {
    fn from(name: IsolationName) -> Isolation {
        match name {
            IsolationName::ReadCommitted => Isolation::ReadCommitted,
            IsolationName::RepeatableRead => Isolation::RepeatableRead,
            IsolationName::Serializable => Isolation::Serializable,
        }
    }
}

/// When a transaction's `timeout_ms` is up.
#[derive(Debug, Clone, Copy)]
struct Deadline {
    at: Instant,
    ms: u64,
}

impl Deadline {
    /// What is left, or the error once nothing is.
    fn left(&self) -> Result<Duration> {
        let left = self.at.saturating_duration_since(Instant::now());
        match left.is_zero() {
            true => Err(self.passed()),
            false => Ok(left),
        }
    }

    fn passed(&self) -> Error {
        Error::invalid(format!(
            "db.transaction() was open for longer than its `timeout_ms` ({} ms), so it was \
             rolled back",
            self.ms
        ))
    }
}

/// The transaction a run has open.
struct Open {
    id: u64,
    tx: SharedTx,
    /// The savepoint's own settings are undone when it ends; `None` for a
    /// transaction this run began, which takes its settings with it.
    savepoint: Option<Timeouts>,
    deadline: Option<Deadline>,
    /// Whether anything in it has failed, so a commit has to ask whether the
    /// database gave the transaction up.
    failed: bool,
    /// Dropped with this, which stops the task that would roll it back at its
    /// deadline.
    _expiry: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct Slot {
    /// How many this run has opened: the ids.
    opened: u64,
    open: Option<Open>,
}

/// The transaction a run has open, if any, shared by the run's `db` and
/// `trigger` handles.
#[derive(Clone, Default)]
pub struct RunTransaction(Arc<Mutex<Slot>>);

impl RunTransaction {
    /// The slot, recovered from poisoning: every change to it is one
    /// assignment.
    fn slot(&self) -> MutexGuard<'_, Slot> {
        match self.0.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// What a trigger the body runs now should join.
    pub(super) fn current(&self) -> Option<SharedTx> {
        self.slot().open.as_ref().map(|open| open.tx.clone())
    }

    /// Note that something in the open transaction failed.
    pub(super) fn mark_failed(&self) {
        if let Some(open) = self.slot().open.as_mut() {
            open.failed = true;
        }
    }

    fn get(&self, id: u64) -> Result<(SharedTx, Option<Deadline>)> {
        self.slot()
            .open
            .as_ref()
            .filter(|open| open.id == id)
            .map(|open| (open.tx.clone(), open.deadline))
            .ok_or_else(finished)
    }

    fn take(&self, id: u64) -> Result<Open> {
        self.slot()
            .open
            .take_if(|open| open.id == id)
            .ok_or_else(finished)
    }
}

fn finished() -> Error {
    Error::invalid("this db.transaction() has already finished")
}

fn positive(name: &str, ms: Option<u64>) -> Result<Option<u64>> {
    match ms {
        Some(0) => Err(Error::invalid(format!(
            "db.transaction()'s `{name}` must be a positive number of milliseconds"
        ))),
        ms => Ok(ms),
    }
}

/// Answer `{ op: "transaction", what, … }`.
pub(super) async fn answer(host: &TableHost<'_>, request: &Json) -> Result<Json> {
    let id = || request.get("id").and_then(Json::as_u64).unwrap_or(0);
    match request.get("what").and_then(Json::as_str) {
        Some("begin") => begin(host, request.get("options")).await,
        Some("commit") => commit(host.transaction.take(id())?).await,
        Some("rollback") => {
            undo(&host.transaction.take(id())?).await;
            Ok(Json::Null)
        }
        _ => Err(Error::invalid(
            "a transaction request is a begin, a commit or a rollback",
        )),
    }
}

async fn begin(host: &TableHost<'_>, options: Option<&Json>) -> Result<Json> {
    let options: Options = match options {
        None | Some(Json::Null) => Options::default(),
        Some(options) => Options::deserialize(options)
            .map_err(|e| Error::invalid(format!("db.transaction()'s options: {e}")))?,
    };
    let timeout = positive("timeout_ms", options.timeout_ms)?;
    let lock_timeout = positive("lock_timeout_ms", options.lock_timeout_ms)?;
    let within = match &host.executor {
        rows::Executor::Transaction(tx) => Some(tx.clone()),
        rows::Executor::Pooled => None,
    };
    if within.is_some() && options.isolation.is_some() {
        return Err(Error::invalid(
            "db.transaction()'s `isolation` cannot be set here: this code already runs inside \
             a transaction (a workflow step's, or that of the run that started it), whose \
             isolation is decided",
        ));
    }
    let deadline = timeout.map(|ms| Deadline {
        at: Instant::now() + Duration::from_millis(ms),
        ms,
    });
    let tx = match &within {
        Some(tx) => tx.clone(),
        None => SharedTx::begin_primary(host.catalog)?,
    };
    // Taken before anything is awaited, so of two begun at once one is refused.
    let id = {
        let mut slot = host.transaction.slot();
        if slot.open.is_some() {
            return Err(Error::invalid(
                "a db.transaction() is already open in this run, and a run has one at a time: \
                 await it before beginning another",
            ));
        }
        slot.opened += 1;
        let id = slot.opened;
        slot.open = Some(Open {
            id,
            tx: tx.clone(),
            savepoint: None,
            deadline,
            failed: false,
            _expiry: None,
        });
        id
    };
    let settings = TxSettings {
        isolation: options.isolation.map(Isolation::from),
        read_only: options.read_only,
        lock_timeout: lock_timeout.map(Duration::from_millis),
        statement_timeout: timeout.map(Duration::from_millis),
    };
    match prepare(&tx, settings, within.is_some()).await {
        Ok(before) => {
            let expiry = deadline
                .filter(|_| within.is_none())
                .map(|deadline| expire(tx, deadline));
            if let Some(open) = host.transaction.slot().open.as_mut() {
                open.savepoint = within.is_some().then_some(before);
                open._expiry = expiry;
            }
            Ok(json!({ "id": id }))
        }
        Err(e) => {
            drop(host.transaction.take(id));
            if within.is_none() {
                tx.abandon().await;
            }
            Err(e)
        }
    }
}

/// Take the savepoint, when this is one, and apply the settings.
async fn prepare(tx: &SharedTx, settings: TxSettings, savepoint: bool) -> Result<Timeouts> {
    if savepoint {
        tx.savepoint(SAVEPOINT).await?;
    }
    let configured = tx.configure(settings).await;
    if savepoint && configured.is_err() {
        // Its own failure is the news; the enclosing transaction goes on.
        let _ = tx.rollback_to_savepoint(SAVEPOINT).await;
    }
    configured
}

/// Roll `tx` back at its deadline, unless what is answered is dropped first:
/// a body waiting for a slow service makes no request that could notice, and
/// its locks are what the deadline is there to end. A savepoint has none of
/// this (its locks are the enclosing transaction's to hold); it is refused
/// at its next request, or its commit.
fn expire(tx: SharedTx, deadline: Deadline) -> oneshot::Sender<()> {
    let (stop, mut stopped) = oneshot::channel::<()>();
    sc_catalog::spawn_scoped(async move {
        // Only the wait is given up, never a rollback half done.
        let wait = deadline.at.saturating_duration_since(Instant::now());
        if tokio::time::timeout(wait, &mut stopped).await.is_err() {
            tx.abandon().await;
        }
    });
    stop
}

async fn commit(open: Open) -> Result<Json> {
    let ready = match &open.deadline {
        Some(deadline) => deadline.left().map(|_| ()),
        None => Ok(()),
    };
    let ready = match ready {
        Ok(()) if open.failed => open.tx.check_usable().await.map_err(|_| {
            Error::invalid(
                "a statement in this db.transaction() failed, and the database undoes the \
                 whole transaction then, so nothing was saved. The code caught that error: \
                 let it out of the function",
            )
        }),
        ready => ready,
    };
    if let Err(e) = ready {
        undo(&open).await;
        return Err(e);
    }
    match &open.savepoint {
        None => open.tx.commit().await?,
        Some(before) => {
            open.tx.release_savepoint(SAVEPOINT).await?;
            open.tx.restore_timeouts(before).await?;
        }
    }
    Ok(Json::Null)
}

/// Undo everything done in it. For a savepoint, that includes its settings.
async fn undo(open: &Open) {
    match open.savepoint {
        None => {
            // Already rolled back when its deadline passed.
            if open.tx.is_open().await {
                open.tx.abandon().await;
            }
        }
        Some(_) => {
            let undone = async {
                open.tx.rollback_to_savepoint(SAVEPOINT).await?;
                open.tx.release_savepoint(SAVEPOINT).await
            };
            if let Err(e) = undone.await {
                sc_log::log_verbose!("a code body's savepoint could not be rolled back: {e}");
            }
        }
    }
}

/// Answer a plan made on `tx`: what it would be on `db`, in the transaction
/// `id` names.
pub(super) async fn within(host: &TableHost<'_>, id: u64, request: Json) -> Result<Json> {
    let (tx, deadline) = host.transaction.get(id)?;
    if request.get("import").and_then(Json::as_bool) == Some(true) {
        // Minted on the run's own handle, so all its imports are one.
        host.import_changeset();
    }
    let outcome = async {
        if let Some(deadline) = &deadline {
            tx.limit_statements(deadline.left()?).await?;
        }
        host.inside(tx).answer(request).await
    }
    .await;
    outcome.map_err(|e| {
        host.transaction.mark_failed();
        match deadline.map(|d| d.left()) {
            Some(Err(passed)) => passed,
            _ => e,
        }
    })
}

/// Refuse a request made on the run's own `db` while a transaction is open,
/// or say which transaction it should run in: a model's reads and write-backs
/// have no `tx` handle to be made on, so they join.
pub(super) fn outside(host: &TableHost<'_>, op: Option<&str>) -> Result<Option<SharedTx>> {
    let Some(tx) = host.transaction.current() else {
        return Ok(None);
    };
    match op {
        // No rows of the application's: they do not wait for its locks.
        Some("llm" | "oauth" | "mail" | "visitor") => Ok(None),
        // Refused by `pdf` itself, in its own words: a render would hold the
        // transaction's locks for seconds.
        Some("pdf") => Ok(None),
        Some("models") => Ok(Some(tx)),
        _ => Err(Error::invalid(
            "a db.transaction() is open, and this call was made on `db` instead of the handle \
             the function was given, so it would not be part of it and could wait for its \
             locks. Write `db.transaction(async (tx) => { … })` and use `tx` for every call \
             inside",
        )),
    }
}
