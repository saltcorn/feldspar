//! The live outbox and the node list (TODO-bus §5, B5.1): how a live push made
//! on one node reaches the sockets on the others.
//!
//! A hint is at most 1 KiB and carries no content, and a live push is content:
//! a changed row with its old image, a document edit, a member joining a room.
//! So the node that has the push writes it to `_fd_live_outbox`, a short-lived
//! table no API reads, and publishes `{"seq": n}` on the bus topic
//! [`live`](crate::topics::LIVE). Every other node reads the rows past the last
//! one it has seen and hands each to the [`OutboxHandler`] registered for its
//! kind, which gives it to its own subscribers: **access is checked by the node
//! that holds the socket**, by the code that checks a local element.
//!
//! ## Topics, and nothing written that nobody reads
//!
//! An outbox topic is `kind:rest` (`stream:42`, `doc:7:row-3`): the kind picks
//! the handler, the rest is the handler's. A node [`listen`](LiveOutbox::listen)s
//! to the topics it has subscribers for, and announces them in `_fd_nodes`
//! (id, topics, last seen), at once when they change and every
//! [`heartbeat`](OutboxSettings::heartbeat) otherwise. Each node keeps the
//! other live nodes' topics in memory, so [`push`](LiveOutbox::push) asks
//! "does any other node listen to this?" without a query, and writes nothing
//! when none does: a single server writes no outbox rows. A node that stops
//! announcing itself is no longer a listener after
//! [`node_ttl`](OutboxSettings::node_ttl).
//!
//! A node that starts listening publishes `{"nodes": id}` on `live`, so the
//! others read the node list again now rather than at their next heartbeat.
//! Until they have, a push to the new topic is not written: the new listener's
//! subscribers were just attached and are reading the current state anyway.
//!
//! ## Writing
//!
//! [`push`](LiveOutbox::push) does not wait: it queues the element, and one
//! writer task takes what is queued and inserts it in one statement, so many
//! pushes at once (presence, chat deltas) are batched by themselves. One writer
//! also keeps a node's pushes in order. Something the writer could not write —
//! the database failed, the queue was full, a payload over
//! [`max_payload`](OutboxSettings::max_payload) — is written as a **loss
//! marker** (a row with no payload) once it can be, so the readers tell their
//! subscribers to reload rather than go on as if nothing was missed.
//!
//! ## Reading
//!
//! A node reads on every `live` hint, and on a timer
//! ([`poll`](OutboxSettings::poll)) while it listens to anything: a lost hint
//! costs a second. It reads every row past its position, in order, skipping
//! its own. A **gap** in the sequence is a row not committed yet, one never
//! to be, or one pruned before this node read it: the reader keeps its place
//! for [`GAP_GRACE`](crate::poll::GAP_GRACE), as the polled bus does, and then
//! moves past it and tells every handler that elements may have been lost
//! ([`OutboxHandler::lost`]) — which is what a subscriber that falls behind is
//! told today. A bus resync only makes it read now: it continues from its
//! position, because the rows are the record and the hint is not.
//!
//! Rows are pruned after [`retention`](OutboxSettings::retention), the newest
//! kept so a sequence number is never handed out twice, and nodes not seen for
//! an hour are removed from the list.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, Instant};

use sc_db::DatabaseDriver;
use sc_error::Result;
use sc_query::{Statement, TrustedSql, Value};
use serde::Serialize;
use serde_json::{Value as Json, json};
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::lease::db_now;
use crate::poll::GAP_GRACE;
use crate::{Bus, Delivery, topics};

/// The table of pushed elements.
pub const OUTBOX_TABLE: &str = "_fd_live_outbox";

/// The table of nodes and the topics they listen to.
pub const NODES_TABLE: &str = "_fd_nodes";

/// The topic of a loss marker that covers every topic.
const EVERY_TOPIC: &str = "*";

/// The most rows one insert or one read takes.
const BATCH: usize = 500;

/// How long the writer waits before it tries a loss marker again.
const RETRY_MARKER: Duration = Duration::from_millis(500);

/// How often a node prunes the outbox and the node list.
const PRUNE_EVERY: Duration = Duration::from_secs(60);

/// How long a node that stopped announcing itself stays in the list, for the
/// operator, before it is removed. It stopped listening long before.
const FORGET_NODES_AFTER: Duration = Duration::from_secs(3600);

/// The timings and sizes of an outbox. [`Default`] is the production one; a
/// test shortens them.
#[derive(Debug, Clone)]
pub struct OutboxSettings {
    /// How often a node announces itself and reads the node list.
    pub heartbeat: Duration,
    /// How long after its last announcement a node is still a listener.
    pub node_ttl: Duration,
    /// How often a node that listens reads the outbox with no hint.
    pub poll: Duration,
    /// How long a row is kept.
    pub retention: Duration,
    /// The largest payload, as JSON, that is relayed; a larger one is a loss
    /// marker for its topic, and the subscribers on other nodes reload.
    pub max_payload: usize,
    /// How many pushes may wait for the writer before a push is dropped (and
    /// counted as a loss).
    pub queue: usize,
}

impl Default for OutboxSettings {
    fn default() -> OutboxSettings {
        OutboxSettings {
            heartbeat: Duration::from_secs(10),
            node_ttl: Duration::from_secs(30),
            poll: Duration::from_secs(1),
            retention: Duration::from_secs(300),
            max_payload: 256 * 1024,
            queue: 10_000,
        }
    }
}

/// One element another node pushed.
#[derive(Debug, Clone, PartialEq)]
pub struct Relayed {
    /// Its place in the outbox.
    pub seq: i64,
    /// Its topic, `kind:rest`.
    pub topic: String,
    /// The node that pushed it.
    pub origin: Uuid,
    /// The element.
    pub payload: Json,
}

/// What a kind of topic does with what other nodes push: registered with
/// [`LiveOutbox::register`].
pub trait OutboxHandler: Send + Sync {
    /// An element pushed on another node, on a topic this node listens to.
    /// Called on the outbox's reading task: hand it on, do not wait.
    fn relayed(&self, element: &Relayed);

    /// Elements may have been lost: on `topic`, or on every topic of this kind
    /// when `None`. The subscribers reload, as they do when they fall behind.
    fn lost(&self, topic: Option<&str>);
}

/// What [`LiveOutbox::stats`] reports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OutboxStats {
    /// Elements written for other nodes.
    pub written: u64,
    /// Pushes not written because no other node listens to their topic.
    pub skipped: u64,
    /// Elements from other nodes handed to a handler.
    pub relayed: u64,
    /// Times the handlers were told elements may have been lost.
    pub losses: u64,
    /// Other live nodes.
    pub peers: usize,
}

/// One node as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeInfo {
    /// Its id: its bus's origin.
    pub id: Uuid,
    /// The topics it listens to.
    pub topics: Vec<String>,
    /// When it last announced itself, in milliseconds since the epoch.
    pub last_seen: i64,
    /// Its bus driver's name ([`crate::BusStatus::driver`]) (TODO-bus B6.2);
    /// `None` for a node of a release before it was recorded.
    pub bus: Option<String>,
}

/// Another live node, and how this one hears it (TODO-bus B6.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OtherNode {
    /// Its id: its bus's origin.
    pub id: Uuid,
    /// Its bus driver's name, when its release records it.
    pub bus: Option<String>,
    /// How the two hear each other: `None` when its driver is not known here.
    pub hearing: Option<crate::Hearing>,
}

/// Make `_fd_live_outbox` and `_fd_nodes` if they are not there: the
/// bootstrap's step, on both databases. Their own DDL, like `_fd_bus`: an
/// `AUTOINCREMENT` key on SQLite, and times as milliseconds compared in SQL.
pub async fn ensure_outbox_tables(db: &dyn DatabaseDriver) -> Result<()> {
    let sqlite = db.dialect().is_sqlite();
    let exists = if sqlite {
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_fd_nodes'"
    } else {
        "SELECT 1 WHERE to_regclass('\"_fd_nodes\"') IS NOT NULL"
    };
    if !run(db, exists.to_owned(), Vec::new()).await?.is_empty() {
        return ensure_bus_column(db).await;
    }
    let (outbox, nodes) = if sqlite {
        (
            "CREATE TABLE IF NOT EXISTS \"_fd_live_outbox\" (\
             \"seq\" INTEGER PRIMARY KEY AUTOINCREMENT, \
             \"topic\" TEXT NOT NULL, \
             \"payload\" TEXT, \
             \"origin\" TEXT NOT NULL, \
             \"created_at\" INTEGER NOT NULL)",
            "CREATE TABLE IF NOT EXISTS \"_fd_nodes\" (\
             \"id\" TEXT PRIMARY KEY NOT NULL, \
             \"topics\" TEXT NOT NULL, \
             \"bus\" TEXT, \
             \"started_at\" INTEGER NOT NULL, \
             \"last_seen\" INTEGER NOT NULL)",
        )
    } else {
        (
            "CREATE TABLE IF NOT EXISTS \"_fd_live_outbox\" (\
             \"seq\" BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, \
             \"topic\" TEXT NOT NULL, \
             \"payload\" TEXT, \
             \"origin\" TEXT NOT NULL, \
             \"created_at\" BIGINT NOT NULL)",
            "CREATE TABLE IF NOT EXISTS \"_fd_nodes\" (\
             \"id\" TEXT PRIMARY KEY, \
             \"topics\" TEXT NOT NULL, \
             \"bus\" TEXT, \
             \"started_at\" BIGINT NOT NULL, \
             \"last_seen\" BIGINT NOT NULL)",
        )
    };
    run(db, outbox.to_owned(), Vec::new()).await?;
    run(
        db,
        "CREATE INDEX IF NOT EXISTS \"_fd_live_outbox_created_at\" \
         ON \"_fd_live_outbox\" (\"created_at\")"
            .to_owned(),
        Vec::new(),
    )
    .await?;
    // Last, so "the node table is there" means both are.
    run(db, nodes.to_owned(), Vec::new()).await?;
    Ok(())
}

/// `_fd_nodes.bus` (TODO-bus B6.2), on a table made before it: a nullable
/// column, the bootstrap's to add. Looked for first, so that when it is there
/// nothing takes the table's lock: every process runs this at start.
async fn ensure_bus_column(db: &dyn DatabaseDriver) -> Result<()> {
    let sqlite = db.dialect().is_sqlite();
    let exists = if sqlite {
        "SELECT 1 FROM pragma_table_info('_fd_nodes') WHERE name = 'bus'"
    } else {
        "SELECT 1 FROM information_schema.columns WHERE table_schema = current_schema() \
         AND table_name = '_fd_nodes' AND column_name = 'bus'"
    };
    if !run(db, exists.to_owned(), Vec::new()).await?.is_empty() {
        return Ok(());
    }
    let add = if sqlite {
        "ALTER TABLE \"_fd_nodes\" ADD COLUMN \"bus\" TEXT"
    } else {
        "ALTER TABLE \"_fd_nodes\" ADD COLUMN IF NOT EXISTS \"bus\" TEXT"
    };
    match run(db, add.to_owned(), Vec::new()).await {
        Ok(_) => Ok(()),
        // Another process added it first (SQLite has no `IF NOT EXISTS` here).
        Err(_) if !run(db, exists.to_owned(), Vec::new()).await?.is_empty() => Ok(()),
        Err(e) => Err(e),
    }
}

async fn run(db: &dyn DatabaseDriver, sql: String, binds: Vec<Value>) -> Result<Vec<sc_db::Row>> {
    db.query(&Statement::raw(TrustedSql::composed(sql), binds))
        .await?
        .try_collect()
        .await
}

fn placeholder(sqlite: bool, n: usize) -> String {
    if sqlite {
        format!("?{n}")
    } else {
        format!("${n}")
    }
}

fn int(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Int(n)) => Some(*n),
        _ => None,
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::Text(s)) => Some(s),
        _ => None,
    }
}

fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The kind of a topic: what comes before its first `:`.
fn kind_of(topic: &str) -> &str {
    topic.split(':').next().unwrap_or(topic)
}

/// One push waiting for the writer: an element, or a loss marker (`None`).
struct Pending {
    topic: String,
    payload: Option<String>,
}

/// What the tasks and the guards share.
struct Inner {
    db: Arc<dyn DatabaseDriver>,
    bus: Arc<Bus>,
    node: Uuid,
    settings: OutboxSettings,
    handlers: RwLock<HashMap<String, Weak<dyn OutboxHandler>>>,
    /// Topic → how many listeners on this node.
    listening: Mutex<HashMap<String, usize>>,
    /// Set when `listening` gained or lost a topic, until announced.
    topics_changed: AtomicBool,
    /// Where the reader starts: the newest row when this node first looked,
    /// taken before it announces a topic, so nothing written for it is
    /// behind its start.
    start: tokio::sync::OnceCell<i64>,
    /// Wakes the node task: topics changed, or another node announced itself.
    announce: Notify,
    /// Topic → how many other live nodes listen to it.
    peers: RwLock<PeerTopics>,
    queue: mpsc::Sender<Pending>,
    /// Pushes that could not be queued: the writer writes a marker for them.
    dropped: AtomicBool,
    /// Pushes queued and not yet written (or given up on).
    in_flight: AtomicU64,
    flushed: Notify,
    written: AtomicU64,
    skipped: AtomicU64,
    relayed: AtomicU64,
    losses: AtomicU64,
    /// Nodes already warned of for being on another bus.
    warned_nodes: Mutex<std::collections::HashSet<Uuid>>,
}

#[derive(Default)]
struct PeerTopics {
    topics: HashMap<String, usize>,
    nodes: usize,
    /// The other live nodes.
    others: Vec<NodeInfo>,
}

/// The outbox of one node. Its tasks stop when it is dropped.
pub struct LiveOutbox {
    inner: Arc<Inner>,
    tasks: Vec<AbortHandle>,
}

impl Drop for LiveOutbox {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        // Leave the list now rather than after the node ttl; best effort.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let db = self.inner.db.clone();
            let node = self.inner.node;
            runtime.spawn(async move {
                let sql = format!(
                    "DELETE FROM \"_fd_nodes\" WHERE \"id\" = {}",
                    placeholder(db.dialect().is_sqlite(), 1)
                );
                let _ = run(db.as_ref(), sql, vec![Value::Text(node.to_string())]).await;
            });
        }
    }
}

/// A topic this node listens to, for as long as it is held.
pub struct Listening {
    inner: Arc<Inner>,
    topic: String,
}

impl Drop for Listening {
    fn drop(&mut self) {
        let mut listening = lock(&self.inner.listening);
        if let Some(count) = listening.get_mut(&self.topic) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                listening.remove(&self.topic);
                self.inner.topics_changed.store(true, Ordering::SeqCst);
                self.inner.announce.notify_one();
            }
        }
    }
}

impl std::fmt::Debug for Listening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listening")
            .field("topic", &self.topic)
            .finish()
    }
}

impl LiveOutbox {
    /// Start the outbox of the node whose bus is `bus`, on `db`, whose tables
    /// exist ([`ensure_outbox_tables`]). Needs a runtime; its tasks stop when
    /// it is dropped.
    pub fn start(db: Arc<dyn DatabaseDriver>, bus: Arc<Bus>) -> Arc<LiveOutbox> {
        LiveOutbox::with_settings(db, bus, OutboxSettings::default())
    }

    /// [`start`](LiveOutbox::start) with other timings.
    pub fn with_settings(
        db: Arc<dyn DatabaseDriver>,
        bus: Arc<Bus>,
        settings: OutboxSettings,
    ) -> Arc<LiveOutbox> {
        let (queue, receiver) = mpsc::channel(settings.queue.max(1));
        let node = bus.origin();
        let subscription = bus.subscribe(&[topics::LIVE]);
        let inner = Arc::new(Inner {
            db,
            bus,
            node,
            settings,
            handlers: RwLock::new(HashMap::new()),
            listening: Mutex::new(HashMap::new()),
            topics_changed: AtomicBool::new(false),
            start: tokio::sync::OnceCell::new(),
            announce: Notify::new(),
            peers: RwLock::new(PeerTopics::default()),
            queue,
            dropped: AtomicBool::new(false),
            in_flight: AtomicU64::new(0),
            flushed: Notify::new(),
            written: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            relayed: AtomicU64::new(0),
            losses: AtomicU64::new(0),
            warned_nodes: Mutex::new(std::collections::HashSet::new()),
        });
        let mut tasks = Vec::new();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            tasks.push(
                runtime
                    .spawn(write_loop(inner.clone(), receiver))
                    .abort_handle(),
            );
            tasks.push(runtime.spawn(node_loop(inner.clone())).abort_handle());
            tasks.push(
                runtime
                    .spawn(read_loop(inner.clone(), subscription))
                    .abort_handle(),
            );
        } else {
            sc_log::log_warn!("bus: no runtime to run the live outbox on");
        }
        Arc::new(LiveOutbox { inner, tasks })
    }

    /// This node's id: its bus's origin.
    pub fn node(&self) -> Uuid {
        self.inner.node
    }

    /// Hand the elements of topics of `kind` to `handler`. Held weakly: the
    /// handler usually holds the outbox.
    pub fn register(&self, kind: &str, handler: Weak<dyn OutboxHandler>) {
        if let Ok(mut handlers) = self.inner.handlers.write() {
            handlers.insert(kind.to_owned(), handler);
        }
    }

    /// Listen to `topic` for as long as the guard is held: announced to the
    /// other nodes at once, so they start writing what they push on it.
    pub fn listen(&self, topic: &str) -> Listening {
        let mut listening = lock(&self.inner.listening);
        let count = listening.entry(topic.to_owned()).or_insert(0);
        *count += 1;
        if *count == 1 {
            self.inner.topics_changed.store(true, Ordering::SeqCst);
            self.inner.announce.notify_one();
        }
        Listening {
            inner: self.inner.clone(),
            topic: topic.to_owned(),
        }
    }

    /// The timings it was started with.
    pub fn settings(&self) -> &OutboxSettings {
        &self.inner.settings
    }

    /// Whether another live node listens to `topic`, as last read. No query.
    pub fn wanted(&self, topic: &str) -> bool {
        self.inner.wanted(topic)
    }

    /// Push `payload` on `topic` to the other nodes that listen to it, after
    /// the change it describes has committed. Returns at once: whether it was
    /// queued to be written (`false` when no other node listens, which costs
    /// nothing).
    pub fn push(&self, topic: &str, payload: &Json) -> bool {
        if !self.inner.wanted(topic) {
            self.inner.skipped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.push_anyway(topic, payload)
    }

    /// [`push`](LiveOutbox::push) whether or not another node is known to
    /// listen: an answer to a node that just asked, which may not have been
    /// heard announcing the topic yet.
    pub fn push_anyway(&self, topic: &str, payload: &Json) -> bool {
        let text = payload.to_string();
        let payload = if text.len() > self.inner.settings.max_payload {
            sc_log::log_verbose!(
                "bus: a live push on `{topic}` is {} bytes, over the {} relayed; the other \
                 nodes' subscribers reload instead",
                text.len(),
                self.inner.settings.max_payload
            );
            None
        } else {
            Some(text)
        };
        self.inner.enqueue(Pending {
            topic: topic.to_owned(),
            payload,
        })
    }

    /// Wait, at most `timeout`, until every push queued so far is written or
    /// given up on. Whether they all were.
    pub async fn flush(&self, timeout: Duration) -> bool {
        let inner = &self.inner;
        let wait = async {
            loop {
                let settled = inner.flushed.notified();
                if inner.in_flight.load(Ordering::SeqCst) == 0 {
                    return;
                }
                settled.await;
            }
        };
        tokio::time::timeout(timeout, wait).await.is_ok()
    }

    /// Announce this node and read the node list now, rather than at the next
    /// heartbeat.
    pub async fn refresh(&self) -> Result<()> {
        self.inner.topics_changed.store(false, Ordering::SeqCst);
        self.inner.heartbeat().await?;
        self.inner.read_peers().await
    }

    /// The counters, and how many other nodes are live.
    pub fn stats(&self) -> OutboxStats {
        let inner = &self.inner;
        OutboxStats {
            written: inner.written.load(Ordering::Relaxed),
            skipped: inner.skipped.load(Ordering::Relaxed),
            relayed: inner.relayed.load(Ordering::Relaxed),
            losses: inner.losses.load(Ordering::Relaxed),
            peers: inner.peers.read().map(|p| p.nodes).unwrap_or(0),
        }
    }

    /// The other live nodes as last read, each with its bus and how this
    /// node hears it (TODO-bus B6.2): what `/health/ready` shows.
    pub fn others(&self) -> Vec<OtherNode> {
        let ours = self.inner.bus.driver_name();
        let others = self
            .inner
            .peers
            .read()
            .map(|p| p.others.clone())
            .unwrap_or_default();
        others
            .into_iter()
            .map(|node| OtherNode {
                hearing: node
                    .bus
                    .as_deref()
                    .and_then(|theirs| crate::hearing(ours, theirs)),
                id: node.id,
                bus: node.bus,
            })
            .collect()
    }

    /// Every node in the list, live or not, newest first.
    pub async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        let rows = run(
            self.inner.db.as_ref(),
            "SELECT \"id\", \"topics\", \"last_seen\", \"bus\" FROM \"_fd_nodes\" \
             ORDER BY \"last_seen\" DESC"
                .to_owned(),
            Vec::new(),
        )
        .await?;
        Ok(rows.iter().filter_map(node_info).collect())
    }
}

impl std::fmt::Debug for LiveOutbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveOutbox")
            .field("node", &self.inner.node)
            .finish()
    }
}

fn node_info(row: &sc_db::Row) -> Option<NodeInfo> {
    let id = Uuid::parse_str(text(row.get_index(0))?).ok()?;
    let topics = serde_json::from_str(text(row.get_index(1))?).unwrap_or_default();
    Some(NodeInfo {
        id,
        topics,
        last_seen: int(row.get_index(2))?,
        bus: text(row.get_index(3)).map(str::to_owned),
    })
}

impl Inner {
    fn wanted(&self, topic: &str) -> bool {
        self.peers
            .read()
            .map(|peers| peers.topics.contains_key(topic))
            .unwrap_or(false)
    }

    fn listens(&self, topic: &str) -> bool {
        lock(&self.listening).contains_key(topic)
    }

    fn listens_to_anything(&self) -> bool {
        !lock(&self.listening).is_empty()
    }

    fn enqueue(&self, pending: Pending) -> bool {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        if self.queue.try_send(pending).is_err() {
            self.settle(1);
            // Written as a marker once the writer catches up.
            self.dropped.store(true, Ordering::SeqCst);
            return false;
        }
        true
    }

    fn settle(&self, n: u64) {
        if self.in_flight.fetch_sub(n, Ordering::SeqCst) == n {
            self.flushed.notify_waiters();
        }
    }

    fn handler(&self, kind: &str) -> Option<Arc<dyn OutboxHandler>> {
        self.handlers.read().ok()?.get(kind)?.upgrade()
    }

    fn handlers(&self) -> Vec<Arc<dyn OutboxHandler>> {
        match self.handlers.read() {
            Ok(handlers) => handlers.values().filter_map(Weak::upgrade).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Tell the handlers elements may be lost: of `topic`'s kind, or all.
    fn lost(&self, topic: Option<&str>) {
        self.losses.fetch_add(1, Ordering::Relaxed);
        match topic {
            Some(topic) => {
                if let Some(handler) = self.handler(kind_of(topic)) {
                    handler.lost(Some(topic));
                }
            }
            None => {
                for handler in self.handlers() {
                    handler.lost(None);
                }
            }
        }
    }

    /// Write `batch` in one statement; the highest sequence number written.
    async fn insert(&self, batch: &[Pending]) -> Result<Option<i64>> {
        let sqlite = self.db.dialect().is_sqlite();
        let now = chrono::Utc::now().timestamp_millis();
        let origin = self.node.to_string();
        let mut values = Vec::with_capacity(batch.len());
        let mut binds = Vec::with_capacity(batch.len() * 4);
        for pending in batch {
            let n = binds.len();
            values.push(format!(
                "({}, {}, {}, {})",
                placeholder(sqlite, n + 1),
                placeholder(sqlite, n + 2),
                placeholder(sqlite, n + 3),
                placeholder(sqlite, n + 4)
            ));
            binds.push(Value::Text(pending.topic.clone()));
            binds.push(match &pending.payload {
                Some(text) => Value::Text(text.clone()),
                None => Value::Null,
            });
            binds.push(Value::Text(origin.clone()));
            binds.push(Value::Int(now));
        }
        let sql = format!(
            "INSERT INTO \"_fd_live_outbox\" (\"topic\", \"payload\", \"origin\", \"created_at\") \
             VALUES {} RETURNING \"seq\"",
            values.join(", ")
        );
        let rows = run(self.db.as_ref(), sql, binds).await?;
        Ok(rows.iter().filter_map(|row| int(row.get_index(0))).max())
    }

    /// Where the reader starts ([`Inner::start`]).
    async fn start_floor(&self) -> Result<i64> {
        self.start.get_or_try_init(|| self.max_seq()).await.copied()
    }

    /// Announce this node and the topics it listens to.
    async fn heartbeat(&self) -> Result<()> {
        self.start_floor().await?;
        let sqlite = self.db.dialect().is_sqlite();
        let mut topics: Vec<String> = lock(&self.listening).keys().cloned().collect();
        topics.sort();
        let now = db_now(sqlite);
        let sql = format!(
            "INSERT INTO \"_fd_nodes\" (\"id\", \"topics\", \"bus\", \"started_at\", \"last_seen\") \
             VALUES ({p1}, {p2}, {p3}, {now}, {now}) \
             ON CONFLICT (\"id\") DO UPDATE SET \"topics\" = {p2}, \"bus\" = {p3}, \
             \"last_seen\" = {now}",
            p1 = placeholder(sqlite, 1),
            p2 = placeholder(sqlite, 2),
            p3 = placeholder(sqlite, 3),
        );
        run(
            self.db.as_ref(),
            sql,
            vec![
                Value::Text(self.node.to_string()),
                Value::Text(serde_json::to_string(&topics).unwrap_or_else(|_| "[]".into())),
                Value::Text(self.bus.driver_name().to_owned()),
            ],
        )
        .await?;
        Ok(())
    }

    /// Read which topics the other live nodes listen to.
    async fn read_peers(&self) -> Result<()> {
        let sqlite = self.db.dialect().is_sqlite();
        let sql = format!(
            "SELECT \"id\", \"topics\", \"last_seen\", \"bus\" FROM \"_fd_nodes\" \
             WHERE \"id\" <> {} AND \"last_seen\" > {} - {}",
            placeholder(sqlite, 1),
            db_now(sqlite),
            placeholder(sqlite, 2)
        );
        let rows = run(
            self.db.as_ref(),
            sql,
            vec![
                Value::Text(self.node.to_string()),
                Value::Int(millis(self.settings.node_ttl)),
            ],
        )
        .await?;
        let mut peers = PeerTopics::default();
        for node in rows.iter().filter_map(node_info) {
            peers.nodes += 1;
            for topic in &node.topics {
                *peers.topics.entry(topic.clone()).or_insert(0) += 1;
            }
            self.say_if_deaf(&node);
            peers.others.push(node);
        }
        if let Ok(mut guard) = self.peers.write() {
            *guard = peers;
        }
        Ok(())
    }

    /// Warn, once per node, of one on another bus (TODO-bus B6.2).
    fn say_if_deaf(&self, node: &NodeInfo) {
        let ours = self.bus.driver_name();
        let Some(theirs) = node.bus.as_deref().filter(|theirs| *theirs != ours) else {
            return;
        };
        if !lock(&self.warned_nodes).insert(node.id) {
            return;
        }
        let consequence = match crate::hearing(ours, theirs) {
            Some(crate::Hearing::AtOnce) => return,
            Some(crate::Hearing::ThroughTheTable) => {
                "they hear each other through the table only, within its poll interval"
            }
            Some(crate::Hearing::Not) => {
                "they do not hear each other: a change made on one reaches the other at its \
                 backstop re-read"
            }
            None => "this release does not know that driver",
        };
        sc_log::log_warn!(
            "bus: node {} uses the bus `{theirs}` and this one `{ours}`; {consequence}. \
             Give every server the same `bus` setting.",
            node.id
        );
    }

    async fn prune(&self) -> Result<()> {
        let sqlite = self.db.dialect().is_sqlite();
        let cutoff = chrono::Utc::now().timestamp_millis() - millis(self.settings.retention);
        let sql = format!(
            "DELETE FROM \"_fd_live_outbox\" WHERE \"created_at\" < {} \
             AND \"seq\" < (SELECT MAX(\"seq\") FROM \"_fd_live_outbox\")",
            placeholder(sqlite, 1)
        );
        run(self.db.as_ref(), sql, vec![Value::Int(cutoff)]).await?;
        let sql = format!(
            "DELETE FROM \"_fd_nodes\" WHERE \"last_seen\" < {} - {}",
            db_now(sqlite),
            placeholder(sqlite, 1)
        );
        run(
            self.db.as_ref(),
            sql,
            vec![Value::Int(millis(FORGET_NODES_AFTER))],
        )
        .await?;
        Ok(())
    }

    async fn max_seq(&self) -> Result<i64> {
        let rows = run(
            self.db.as_ref(),
            "SELECT MAX(\"seq\") FROM \"_fd_live_outbox\"".to_owned(),
            Vec::new(),
        )
        .await?;
        Ok(rows.first().and_then(|r| int(r.get_index(0))).unwrap_or(0))
    }

    async fn read_past(&self, floor: i64) -> Result<Vec<Row>> {
        let sql = format!(
            "SELECT \"seq\", \"topic\", \"payload\", \"origin\" FROM \"_fd_live_outbox\" \
             WHERE \"seq\" > {} ORDER BY \"seq\" LIMIT {BATCH}",
            placeholder(self.db.dialect().is_sqlite(), 1)
        );
        let rows = run(self.db.as_ref(), sql, vec![Value::Int(floor)]).await?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                Some(Row {
                    seq: int(row.get_index(0))?,
                    topic: text(row.get_index(1))?.to_owned(),
                    payload: text(row.get_index(2)).map(str::to_owned),
                    origin: Uuid::parse_str(text(row.get_index(3))?).ok()?,
                })
            })
            .collect())
    }

    /// Hand one row to its handler, if this node listens to its topic.
    fn dispatch(&self, row: Row) {
        if row.origin == self.node {
            return;
        }
        if row.topic == EVERY_TOPIC {
            if self.listens_to_anything() {
                self.lost(None);
            }
            return;
        }
        if !self.listens(&row.topic) {
            return;
        }
        let Some(payload) = row.payload else {
            self.lost(Some(&row.topic));
            return;
        };
        let Ok(payload) = serde_json::from_str::<Json>(&payload) else {
            self.lost(Some(&row.topic));
            return;
        };
        let Some(handler) = self.handler(kind_of(&row.topic)) else {
            return;
        };
        self.relayed.fetch_add(1, Ordering::Relaxed);
        handler.relayed(&Relayed {
            seq: row.seq,
            topic: row.topic,
            origin: row.origin,
            payload,
        });
    }
}

/// One row read from the outbox.
struct Row {
    seq: i64,
    topic: String,
    payload: Option<String>,
    origin: Uuid,
}

/// The writer: what is queued, in batches, with a loss marker for what could
/// not be written. A failed batch is not retried: a live push is stale by the
/// time the database is back, and the marker makes the readers reload.
async fn write_loop(inner: Arc<Inner>, mut receiver: mpsc::Receiver<Pending>) {
    let marker = || Pending {
        topic: EVERY_TOPIC.to_owned(),
        payload: None,
    };
    let mut owed_marker = false;
    loop {
        let mut batch = Vec::new();
        let first = if owed_marker {
            // Write the marker soon, even if nothing else is pushed.
            match tokio::time::timeout(RETRY_MARKER, receiver.recv()).await {
                Ok(first) => first.map(Some),
                Err(_) => Some(None),
            }
        } else {
            receiver.recv().await.map(Some)
        };
        let Some(first) = first else {
            return;
        };
        batch.extend(first);
        while batch.len() < BATCH {
            match receiver.try_recv() {
                Ok(next) => batch.push(next),
                Err(_) => break,
            }
        }
        let taken = batch.len() as u64;
        if inner.dropped.swap(false, Ordering::SeqCst) {
            owed_marker = true;
        }
        if owed_marker {
            batch.insert(0, marker());
        }
        match inner.insert(&batch).await {
            Ok(seq) => {
                owed_marker = false;
                inner.written.fetch_add(taken, Ordering::Relaxed);
                if let Some(seq) = seq {
                    inner
                        .bus
                        .publish_detached(topics::LIVE, json!({ "seq": seq }))
                        .ok();
                }
            }
            Err(e) => {
                sc_log::log_warn!("bus: writing to {OUTBOX_TABLE} failed: {e}");
                owed_marker = true;
            }
        }
        if taken > 0 {
            inner.settle(taken);
        }
    }
}

/// The node task: announce, read the list, prune.
async fn node_loop(inner: Arc<Inner>) {
    let mut last_prune: Option<Instant> = None;
    let mut failing = false;
    loop {
        let announced_topics = inner.topics_changed.swap(false, Ordering::SeqCst);
        let step = async {
            inner.heartbeat().await?;
            inner.read_peers().await?;
            if last_prune.is_none_or(|at| at.elapsed() >= PRUNE_EVERY) {
                last_prune = Some(Instant::now());
                inner.prune().await?;
            }
            Ok::<_, sc_error::Error>(())
        };
        match step.await {
            Ok(()) => {
                failing = false;
                if announced_topics {
                    // The others read the list now, so they start writing.
                    inner
                        .bus
                        .publish_detached(topics::LIVE, json!({ "nodes": inner.node }))
                        .ok();
                }
            }
            Err(e) => {
                if !failing {
                    sc_log::log_warn!("bus: announcing this node in {NODES_TABLE} failed: {e}");
                }
                failing = true;
                if announced_topics {
                    inner.topics_changed.store(true, Ordering::SeqCst);
                }
            }
        }
        let wait = if failing {
            inner.settings.poll.max(Duration::from_millis(100))
        } else {
            inner.settings.heartbeat
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = inner.announce.notified() => {}
        }
    }
}

/// Where the reader is: every number up to `floor` is done with, and `seen`
/// holds the ones past it handled already, past a gap.
struct Position {
    floor: i64,
    seen: BTreeSet<i64>,
    gap_since: Option<Instant>,
}

impl Position {
    /// Keep the rows of `rows` not handled yet, in order, and whether a gap has
    /// outlived its grace (elements may be lost).
    fn take(&mut self, rows: Vec<Row>, now: Instant) -> (Vec<Row>, bool) {
        let mut fresh = Vec::new();
        for row in rows {
            if row.seq <= self.floor || !self.seen.insert(row.seq) {
                continue;
            }
            fresh.push(row);
        }
        while self.seen.first() == Some(&(self.floor + 1)) {
            self.floor += 1;
            self.seen.pop_first();
        }
        if self.seen.is_empty() {
            self.gap_since = None;
            return (fresh, false);
        }
        let since = *self.gap_since.get_or_insert(now);
        if now.duration_since(since) < GAP_GRACE {
            return (fresh, false);
        }
        self.floor = self.seen.last().copied().unwrap_or(self.floor);
        self.seen.clear();
        self.gap_since = None;
        (fresh, true)
    }
}

/// The reader: on every hint, on a resync, and on the timer while listening.
async fn read_loop(inner: Arc<Inner>, mut subscription: crate::Subscription) {
    let mut position: Option<Position> = None;
    let mut failing = false;
    let mut poll = tokio::time::interval(inner.settings.poll);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // A gap waiting to be filled is looked at again soon, whatever the
        // poll: its grace is what decides.
        let gap = position.as_ref().is_some_and(|p| !p.seen.is_empty());
        let read = tokio::select! {
            delivery = subscription.next() => match delivery {
                None => {
                    // The bus is gone: read on the timer alone.
                    poll.tick().await;
                    inner.listens_to_anything()
                }
                Some(Delivery::Message(message)) => {
                    if message.origin == inner.node {
                        false
                    } else if message.payload.get("nodes").is_some() {
                        if let Err(e) = inner.read_peers().await {
                            sc_log::log_verbose!("bus: reading {NODES_TABLE} failed: {e}");
                        }
                        false
                    } else {
                        message.payload.get("seq").is_some()
                    }
                }
                Some(Delivery::Resync { .. }) => true,
            },
            // The first tick is at once: it takes the position.
            _ = poll.tick() => position.is_none() || inner.listens_to_anything(),
            () = tokio::time::sleep(GAP_GRACE / 4), if gap => true,
        };
        if !read {
            continue;
        }
        loop {
            let step = async {
                let position = match &mut position {
                    Some(position) => position,
                    None => position.insert(Position {
                        floor: inner.start_floor().await?,
                        seen: BTreeSet::new(),
                        gap_since: None,
                    }),
                };
                let rows = inner.read_past(position.floor).await?;
                let full = rows.len() >= BATCH;
                let (rows, lost) = position.take(rows, Instant::now());
                Ok::<_, sc_error::Error>((rows, lost, full))
            };
            match step.await {
                Ok((rows, lost, full)) => {
                    failing = false;
                    for row in rows {
                        inner.dispatch(row);
                    }
                    if lost && inner.listens_to_anything() {
                        sc_log::log_verbose!(
                            "bus: a gap in {OUTBOX_TABLE}; live subscribers reload"
                        );
                        inner.lost(None);
                    }
                    if full {
                        continue;
                    }
                }
                Err(e) => {
                    if !failing {
                        sc_log::log_warn!("bus: reading {OUTBOX_TABLE} failed: {e}");
                    }
                    failing = true;
                }
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(seq: i64) -> Row {
        Row {
            seq,
            topic: "t:1".into(),
            payload: Some("1".into()),
            origin: Uuid::nil(),
        }
    }

    #[test]
    fn a_gap_holds_the_position_and_then_counts_as_a_loss() {
        let start = Instant::now();
        let mut position = Position {
            floor: 0,
            seen: BTreeSet::new(),
            gap_since: None,
        };
        let (fresh, lost) = position.take(vec![row(1), row(3)], start);
        assert_eq!(fresh.len(), 2);
        assert!(!lost);
        assert_eq!(position.floor, 1);
        // 3 again is not handed over twice; 2 arrives late and is.
        let (fresh, lost) = position.take(vec![row(2), row(3)], start);
        assert_eq!(fresh.iter().map(|r| r.seq).collect::<Vec<_>>(), [2]);
        assert!(!lost);
        assert_eq!(position.floor, 3);
        // 5 without 4, past the grace: a loss.
        let (_, lost) = position.take(vec![row(5)], start);
        assert!(!lost);
        let (_, lost) = position.take(Vec::new(), start + GAP_GRACE);
        assert!(lost);
        assert_eq!(position.floor, 5);
    }

    #[test]
    fn a_topic_s_kind_is_before_its_first_colon() {
        assert_eq!(kind_of("stream:42"), "stream");
        assert_eq!(kind_of("doc:7:row"), "doc");
        assert_eq!(kind_of("bare"), "bare");
    }
}
