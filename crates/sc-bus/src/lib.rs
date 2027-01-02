//! The message bus (TODO-bus, TECHNICAL_DESIGN §16 "Message bus"): how a
//! running process hears about a change made by another one on the same
//! database — another node, or the command line.
//!
//! # The rule: the database holds the state, the bus carries hints
//!
//! A message can be lost: a `NOTIFY` sent while a listener is reconnecting, a
//! node that was restarting, a full queue. So no message is ever the only
//! record of anything:
//!
//! - Whoever makes a change writes it to the database first, as it is written
//!   without a bus, and then publishes a small **hint** ("sessions of user 42
//!   ended", "config key `app_switches` changed"). A subscriber that gets a hint
//!   re-reads that piece of state.
//! - Every subscriber re-reads everything it cares about when the driver
//!   reports a [`Delivery::Resync`] (after a reconnect, a gap in a polled
//!   sequence, a subscriber that fell behind), and on a slow timer as a
//!   backstop. The bus makes a change fast; the stored state keeps it correct.
//! - Messages are small: a whole [`Message`], as JSON, is at most
//!   [`MAX_MESSAGE_BYTES`] (1 KiB; `NOTIFY` allows 8000). They carry ids, never
//!   content or secrets, and every one has a topic and a version.
//! - Delivery is **at most once and unordered across topics**. A subscriber is
//!   idempotent and does not rely on order. Within one topic a driver delivers
//!   in publish order where it can, and says when it cannot (a resync).
//! - The publishing process gets its own message too. Code does not
//!   special-case "it was me".
//! - A hint is published **after the transaction commits**
//!   ([`Bus::publish_after_commit`]), never inside it: a rolled-back change
//!   sends nothing, and a reader that reacts at once sees the committed state.
//!
//! # The drivers
//!
//! - [`InProcess`]: a broadcast channel. Tests, and a process on its own.
//! - [`PollDriver`]: the `_fd_bus` table, read every second. SQLite, and
//!   PostgreSQL where `LISTEN` cannot be used (PgBouncer in transaction mode).
//! - [`NotifyDriver`]: PostgreSQL `LISTEN`/`NOTIFY` on one connection of its
//!   own, outside the pool, reconnecting with backoff and reporting a resync
//!   after each reconnect.
//! - [`DualDriver`]: `NOTIFY` with the table behind it, which `auto` picks on
//!   PostgreSQL: published to both, duplicates removed by message id.
//! - [`RedisDualDriver`]: Redis publish/subscribe with the table behind it,
//!   `bus = "redis"` (B6.1). [`RedisDriver`] is Redis alone.
//!
//! [`choose`] picks one from the `bus` setting ([`BusSetting`]).
//!
//! # Leases
//!
//! A job that must run once across nodes (a periodic trigger, a backup) is
//! not decided by a message, which can be lost, but by a lease in the
//! database: [`Leases`], over `_fd_leases`. See the `lease` module's docs
//! (TODO-bus §4).
//!
//! # Pushes between nodes
//!
//! A live push is content, not a hint, so it goes through a table:
//! [`LiveOutbox`], over `_fd_live_outbox` and the node list `_fd_nodes`, with a
//! hint on [`topics::LIVE`]. See the `outbox` module's docs (TODO-bus §5).
//!
//! A driver's background work (polling, listening) starts with the first
//! [`subscribe`](Bus::subscribe), so a command-line process that only
//! publishes opens nothing. It stops when the driver is dropped: every
//! [`Subscription`] then ends. A subscriber's task must therefore not hold the
//! [`Bus`] itself, or it would keep its own stream alive.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sc_error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio::sync::broadcast;
use uuid::Uuid;

mod choose;
mod lease;
mod memory;
mod notify;
mod outbox;
mod poll;
mod redis;

pub use choose::{BusSetting, Hearing, choose, hearing};
pub use lease::{LEASES_TABLE, LeaseHolder, Leases, ensure_leases_table, holder_id};
pub use memory::InProcess;
pub use notify::{CHANNEL, DualDriver, NotifyDriver};
pub use outbox::{
    Listening, LiveOutbox, NODES_TABLE, NodeInfo, OUTBOX_TABLE, OtherNode, OutboxHandler,
    OutboxSettings, OutboxStats, Relayed, ensure_outbox_tables,
};
pub use poll::{BUS_TABLE, PollDriver, ensure_table};
pub use redis::{
    DATABASE_ID_TABLE, REDIS_CHANNEL_PREFIX, RedisDriver, RedisDualDriver, RedisUrl,
    database_channel,
};

/// The most a message may weigh, as JSON: 1 KiB (TODO-bus §1).
pub const MAX_MESSAGE_BYTES: usize = 1024;

/// The topics there are (TODO-bus B1–B2). A topic is a string, so a later one
/// needs no change here; these are the names the code shares.
pub mod topics {
    /// Sessions ended: `{"user": id}`, `{"token_hash": hex}`,
    /// `{"user": id, "except_token_hash": hex}` or `{"all": true}`.
    pub const SESSIONS: &str = "sessions";
    /// A configuration value written: `{"key": name}`.
    pub const CONFIG: &str = "config";
    /// A catalog entity changed: `{"kind": kind, "id": id}`.
    pub const CATALOG: &str = "catalog";
    /// A workflow run is due: `{"run": id}`.
    pub const WAKEUPS: &str = "wakeups";
    /// The live outbox (B5): `{"seq": n}`, rows written up to `n`; or
    /// `{"nodes": id}`, a node changed the topics it listens to.
    pub const LIVE: &str = "live";
}

/// This process's id: the `origin` of every message it publishes.
static ORIGIN: LazyLock<Uuid> = LazyLock::new(Uuid::new_v4);

/// The id messages published by this process carry as their origin.
pub fn process_id() -> Uuid {
    *ORIGIN
}

/// One hint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Unique per message: what a driver that delivers by two routes removes
    /// duplicates by.
    pub id: Uuid,
    /// What it is about ([`topics`]).
    pub topic: String,
    /// The shape of `payload` within the topic, from 1.
    #[serde(rename = "v")]
    pub version: u32,
    /// The bus that published it ([`Bus::origin`]; [`process_id`] for a
    /// message made outside a bus).
    pub origin: Uuid,
    /// When it was published.
    pub at: DateTime<Utc>,
    /// Ids, never content or secrets.
    pub payload: Json,
}

impl Message {
    /// A message of `topic` at `version` 1, from this process, now.
    pub fn new(topic: &str, payload: Json) -> Result<Message> {
        Message::versioned(topic, 1, payload)
    }

    /// A message of `topic` at `version`, checked against
    /// [`MAX_MESSAGE_BYTES`].
    pub fn versioned(topic: &str, version: u32, payload: Json) -> Result<Message> {
        if topic.is_empty() {
            return Err(Error::invalid("a bus message needs a topic"));
        }
        let message = Message {
            id: Uuid::new_v4(),
            topic: topic.to_owned(),
            version,
            origin: process_id(),
            at: Utc::now(),
            payload,
        };
        let size = message.to_json().len();
        if size > MAX_MESSAGE_BYTES {
            return Err(Error::invalid(format!(
                "a bus message of topic `{topic}` is {size} bytes, over the \
                 {MAX_MESSAGE_BYTES} a hint may be: send ids, not content"
            )));
        }
        Ok(message)
    }

    /// The message as the JSON a driver sends.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Read a message a driver received; `None` for anything else, which a
    /// driver drops (a hint that does not read is a hint lost, and the
    /// backstop covers it).
    pub fn from_json(text: &str) -> Option<Message> {
        serde_json::from_str(text).ok()
    }
}

/// What a subscription yields.
#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    /// A hint of one of the subscribed topics.
    Message(Message),
    /// Hints may have been lost: re-read everything. `reason` says why, for the
    /// log.
    Resync {
        /// Why: "reconnected", "a gap in the polled sequence", ….
        reason: String,
    },
}

/// What [`Bus::status`] reports: what `/health/ready` shows an administrator
/// (TODO-bus B0.4).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BusStatus {
    /// The driver's name: `in-process`, `poll`, `notify`, `notify+poll`,
    /// `redis` or `redis+poll`.
    pub driver: &'static str,
    /// Whether its background work is connected: `false` while a listening
    /// connection is down or the table cannot be read, and before anything
    /// subscribed.
    pub connected: bool,
    /// Whether anything has subscribed, so that the background work runs.
    pub listening: bool,
    /// When a message was last delivered, from anywhere.
    pub last_message_at: Option<DateTime<Utc>>,
    /// How many resyncs it has reported.
    pub resyncs: u64,
}

/// One way of carrying hints between processes.
///
/// A driver delivers everything it receives, of every topic, to the
/// [`Hub`] it was built with; [`Bus`] filters by topic.
#[async_trait]
pub trait BusDriver: Send + Sync + 'static {
    /// The name [`BusStatus::driver`] shows.
    fn name(&self) -> &'static str;

    /// Send `message` to every process, this one included.
    async fn publish(&self, message: &Message) -> Result<()>;

    /// Start the background work that receives, if it has not started: called
    /// by the first [`subscribe`](BusDriver::subscribe). Must not block.
    fn start(&self) {}

    /// Where deliveries arrive.
    fn hub(&self) -> &Arc<Hub>;

    /// A stream of the messages of `topics` (all of them when empty), and of
    /// every resync.
    fn subscribe(&self, topics: &[&str]) -> Subscription {
        let receiver = self.hub().sender.subscribe();
        self.hub().listening.store(true, Ordering::Relaxed);
        self.start();
        Subscription {
            receiver,
            topics: topics.iter().map(|t| (*t).to_owned()).collect(),
        }
    }
}

/// How many deliveries a subscriber may be behind before it is told to resync.
const HUB_CAPACITY: usize = 1024;

/// How many recent message ids a hub remembers, to drop a second copy.
const SEEN_IDS: usize = 4096;

/// Where a driver's deliveries go: a broadcast to every subscription, with
/// what [`BusStatus`] reports.
pub struct Hub {
    sender: broadcast::Sender<Delivery>,
    connected: AtomicBool,
    listening: AtomicBool,
    last_message_at: Mutex<Option<DateTime<Utc>>>,
    resyncs: AtomicU64,
    seen: Mutex<(VecDeque<Uuid>, HashSet<Uuid>)>,
}

impl Hub {
    /// A hub nobody listens to yet.
    pub fn new() -> Arc<Hub> {
        let (sender, _) = broadcast::channel(HUB_CAPACITY);
        Arc::new(Hub {
            sender,
            connected: AtomicBool::new(false),
            listening: AtomicBool::new(false),
            last_message_at: Mutex::new(None),
            resyncs: AtomicU64::new(0),
            seen: Mutex::new((VecDeque::new(), HashSet::new())),
        })
    }

    /// Deliver `message`, unless a message of its id was delivered already.
    pub fn deliver(&self, message: Message) {
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            if !seen.1.insert(message.id) {
                return;
            }
            seen.0.push_back(message.id);
            if seen.0.len() > SEEN_IDS
                && let Some(old) = seen.0.pop_front()
            {
                seen.1.remove(&old);
            }
        }
        *self
            .last_message_at
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Utc::now());
        let _ = self.sender.send(Delivery::Message(message));
    }

    /// Tell every subscription to re-read everything, and count it
    /// (`bus_resync`, docs/SECURITY_EVENTS.md).
    pub fn resync(&self, driver: &'static str, reason: &str) {
        self.resyncs.fetch_add(1, Ordering::Relaxed);
        sc_log::log_verbose!("bus: resync ({driver}): {reason}");
        let mut key = serde_json::Map::new();
        key.insert("driver".into(), Json::from(driver));
        sc_events::tally(
            "bus_resync",
            Duration::from_secs(3600),
            key,
            &[("count", 1)],
        );
        let _ = self.sender.send(Delivery::Resync {
            reason: reason.to_owned(),
        });
    }

    /// Record whether the driver's background work is connected.
    pub fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::Relaxed);
    }

    /// Whether it is.
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    fn status(&self, driver: &'static str) -> BusStatus {
        BusStatus {
            driver,
            connected: self.connected(),
            listening: self.listening.load(Ordering::Relaxed),
            last_message_at: *self
                .last_message_at
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            resyncs: self.resyncs.load(Ordering::Relaxed),
        }
    }
}

/// The deliveries of some topics. Ends when the driver is dropped.
pub struct Subscription {
    receiver: broadcast::Receiver<Delivery>,
    topics: Vec<String>,
}

impl Subscription {
    /// The next delivery, or `None` once the bus is gone.
    ///
    /// A subscription that fell more than [`HUB_CAPACITY`] behind gets a
    /// resync in place of what it missed.
    pub async fn next(&mut self) -> Option<Delivery> {
        loop {
            match self.receiver.recv().await {
                Ok(Delivery::Message(message)) => {
                    if self.topics.is_empty() || self.topics.contains(&message.topic) {
                        return Some(Delivery::Message(message));
                    }
                }
                Ok(resync) => return Some(resync),
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    return Some(Delivery::Resync {
                        reason: format!("the subscriber fell {missed} deliveries behind"),
                    });
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// What can run a callback once a transaction commits: `SharedTx` in
/// sc-catalog, which sits above this crate.
pub trait OnCommit {
    /// Run `callback` after the commit, and never if it rolls back.
    fn on_commit(&self, callback: Box<dyn FnOnce() + Send>);
}

/// Publishes not yet finished, process-wide: what [`flush`] waits for.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static SETTLED: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

struct InFlight;

impl InFlight {
    fn start() -> InFlight {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        InFlight
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if IN_FLIGHT.fetch_sub(1, Ordering::SeqCst) == 1 {
            SETTLED.notify_waiters();
        }
    }
}

/// Wait, at most `timeout`, for every publish this process started to finish:
/// what a command-line process does before it exits, so that a hint it
/// announced after a commit is not lost with it (TODO-bus B0.5). Returns
/// whether they all did.
pub async fn flush(timeout: Duration) -> bool {
    let wait = async {
        loop {
            let settled = SETTLED.notified();
            if IN_FLIGHT.load(Ordering::SeqCst) == 0 {
                return;
            }
            settled.await;
        }
    };
    tokio::time::timeout(timeout, wait).await.is_ok()
}

/// The bus a process holds: one driver, and the rules of §1 around it.
pub struct Bus {
    driver: Arc<dyn BusDriver>,
    /// The `origin` of what this bus publishes: one per bus, so two nodes in
    /// one process (a test) tell their own messages from each other's.
    origin: Uuid,
}

impl Bus {
    /// A bus over `driver`.
    pub fn new(driver: Arc<dyn BusDriver>) -> Bus {
        Bus {
            driver,
            origin: Uuid::new_v4(),
        }
    }

    /// The `origin` of every message this bus publishes: what a subscriber
    /// compares a delivery's [`Message::origin`] with to skip its own.
    pub fn origin(&self) -> Uuid {
        self.origin
    }

    /// `topic` and `payload` as a message from this bus.
    fn message(&self, topic: &str, payload: Json) -> Result<Message> {
        let mut message = Message::new(topic, payload)?;
        message.origin = self.origin;
        Ok(message)
    }

    /// A bus that reaches this process only.
    pub fn in_process() -> Bus {
        Bus::new(Arc::new(InProcess::new()))
    }

    /// Publish a hint of `topic` now. Use
    /// [`publish_after_commit`](Bus::publish_after_commit) for a change made in
    /// a transaction.
    pub async fn publish(&self, topic: &str, payload: Json) -> Result<()> {
        let message = self.message(topic, payload)?;
        let _in_flight = InFlight::start();
        self.driver.publish(&message).await
    }

    /// Publish a hint of `topic` from a task of its own, without waiting: what
    /// a caller that cannot await, or should not wait on the bus, uses. A
    /// failure is logged; the backstop covers the hint.
    pub fn publish_detached(&self, topic: &str, payload: Json) -> Result<()> {
        let message = self.message(topic, payload)?;
        spawn_publish(self.driver.clone(), message);
        Ok(())
    }

    /// Publish a hint of `topic` once `tx` commits, and never if it rolls back.
    ///
    /// The message is checked now, so an oversized hint is the caller's error
    /// rather than a silent loss later.
    pub fn publish_after_commit(
        &self,
        tx: &dyn OnCommit,
        topic: &str,
        payload: Json,
    ) -> Result<()> {
        let message = self.message(topic, payload)?;
        let driver = self.driver.clone();
        tx.on_commit(Box::new(move || spawn_publish(driver, message)));
        Ok(())
    }

    /// The deliveries of `topics` (every topic when empty), and every resync.
    pub fn subscribe(&self, topics: &[&str]) -> Subscription {
        self.driver.subscribe(topics)
    }

    /// The driver's state, for `/health/ready`.
    pub fn status(&self) -> BusStatus {
        self.driver.hub().status(self.driver.name())
    }

    /// The driver's name.
    pub fn driver_name(&self) -> &'static str {
        self.driver.name()
    }
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus")
            .field("driver", &self.driver.name())
            .finish()
    }
}

/// Publish `message` on a task of its own, counted for [`flush`].
fn spawn_publish(driver: Arc<dyn BusDriver>, message: Message) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        sc_log::log_warn!(
            "bus: a `{}` hint was not published: there is no runtime to publish it on",
            message.topic
        );
        return;
    };
    let in_flight = InFlight::start();
    runtime.spawn(async move {
        let _in_flight = in_flight;
        if let Err(e) = driver.publish(&message).await {
            sc_log::log_warn!(
                "bus: a `{}` hint was not published ({e}); other processes see the change at their next re-read",
                message.topic
            );
        }
    });
}

/// Abort a background task when dropped: how a driver's pump stops with it.
pub(crate) struct Pump(Mutex<Option<tokio::task::AbortHandle>>);

impl Pump {
    pub(crate) fn new() -> Pump {
        Pump(Mutex::new(None))
    }

    /// Run `start` to spawn the pump, unless it is running already.
    pub(crate) fn start_once(&self, start: impl FnOnce() -> Option<tokio::task::AbortHandle>) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = start();
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        if let Some(handle) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            handle.abort();
        }
    }
}

/// Spawn `task` on the current runtime, if there is one.
pub(crate) fn spawn_pump(
    task: impl std::future::Future<Output = ()> + Send + 'static,
) -> Option<tokio::task::AbortHandle> {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => Some(runtime.spawn(task).abort_handle()),
        Err(_) => {
            sc_log::log_warn!("bus: no runtime to receive messages on");
            None
        }
    }
}
