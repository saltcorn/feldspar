//! Document rooms: one per open `(document stream, row)` (TODO.md "Live
//! updates" L5.2–L5.4).
//!
//! A [`DocRoom`] holds a document in memory while somebody has it open. It is
//! loaded from the row's `collab_doc` field (an empty document if the field is
//! null) by its first member, applies every authorised update, relays each one
//! to its other members, and **persists** the merged state back into the field
//! — debounced ([`LiveLimits::doc_persist_debounce`], 2 s) and once more when
//! its last member leaves.
//!
//! ## Members and their inboxes
//!
//! A member is a [`DocSeat`], held by one subscription (or briefly by a code
//! body's `live.document`). Its connection's [`DocInbox`] is handed every other
//! member's update — a list behind a lock and a bell, never a wait, like
//! presence's. An inbox past [`DOC_INBOX_CAP`] drops that seat's updates and
//! marks it for a **resync**: the connection sends the whole document again
//! (`doc_sync`), which a Yjs client merges idempotently. A member's copy is
//! patched in order or replaced, never silently behind.
//!
//! ## Persisting
//!
//! One persist at a time per room, in **one transaction**: the stored value is
//! read with `SELECT … FOR UPDATE` (on Postgres; SQLite's write transaction
//! holds the database), merged into the room — so whatever another process
//! persisted meanwhile is kept, and relayed to this room's members — and the
//! merged state is written with the text mirror through the row layer as a
//! system write ([`sc_access::rows::write_document_in`]), so update triggers and
//! `table_changes` streams see it. CRDT merges are idempotent and commutative,
//! which is why two processes persisting one document lose nothing. A persist
//! is **skipped** when nothing changed since the last one, so a room closing
//! after its last persist writes nothing.
//!
//! ## Several servers
//!
//! With an outbox (TODO-bus B5.3), a room listens to `doc:{stream}:{key}` and
//! pushes each edit applied here on it, so a room for the same document on
//! another server applies it and hands it to its own members: each sees the
//! other's edits as they are made, not when the other persists. A relayed edit
//! is not persisted by the room that receives it — the room where it was made
//! persists it — but any persist here writes the whole merged state, so it is
//! kept either way. Edits merge in any order, so a repeat is harmless.
//!
//! A room that opens asks the rooms open elsewhere for what its stored copy
//! lacks (their edits not yet persisted), by pushing its state vector; each
//! answers with the difference. After a loss the room re-reads the stored
//! document, merges it and asks again; its members are sent what was new.
//!
//! ## Size
//!
//! An update that would take the document past
//! [`LiveLimits::max_doc_bytes`] is refused (`too_large`) and not applied. The
//! room keeps an upper bound of its encoded size (the state when loaded plus
//! every update since; merges only shrink it) and encodes the document to
//! measure it exactly only when that bound says it might be too big.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use sc_catalog::sc_bus::{Listening, LiveOutbox, OutboxHandler, Relayed};
use serde_json::{Value as Json, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use sc_access::rows;
use sc_catalog::{Catalog, SharedTx, Unchecked};

/// The authority a room persists its merged state under, after the join's own
/// access check (the system-authority inventory lists it).
const PERSIST: Unchecked<'static> = Unchecked::system("live document: persist merged state");
use sc_error::{Error, Result};
use sc_query::{Expr, Projection, Select, Source, Statement, Value};
use sc_stream::{DocSettings, RunningStream, StreamId};
use tokio::sync::{Notify, OnceCell};

use crate::doc::{CollabDoc, DocShape, MirrorFormat, RootKind};

/// How many updates one connection's inbox holds before a seat's are dropped
/// for a resync.
pub const DOC_INBOX_CAP: usize = 1024;

/// The outbox kind of a document's edits (TODO-bus B5.3).
pub(crate) const DOC: &str = "doc";

/// How often a room asks the other servers again after a loss: a reply too
/// big to relay is itself a loss, and must not become a loop.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(5);

fn doc_topic(key: &DocKey) -> String {
    format!("{DOC}:{}:{}", key.0, key.1)
}

fn parse_doc_topic(topic: &str) -> Option<DocKey> {
    let rest = topic.strip_prefix(DOC)?.strip_prefix(':')?;
    let (stream, key) = rest.split_once(':')?;
    let stream = uuid::Uuid::parse_str(stream).ok()?;
    Some((StreamId(stream), key.to_owned()))
}

/// A room's key: the stream and the row's key, as a topic spells it.
pub type DocKey = (StreamId, String);

/// What a document stream reads and writes, for one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocTarget {
    /// The stream.
    pub stream: StreamId,
    /// The stream's name, for sentences.
    pub stream_name: String,
    /// The table.
    pub table: String,
    /// The `collab_doc` column.
    pub field: String,
    /// The row's key.
    pub key: String,
    /// The root the stream reads.
    pub shape: DocShape,
    /// The mirror column and its format, if the stream keeps one.
    pub mirror: Option<(String, MirrorFormat)>,
}

impl DocTarget {
    /// The target of a `document` stream's row `key`, from the stream's
    /// settings.
    pub fn of(running: &RunningStream, key: &str) -> Result<DocTarget> {
        let settings = DocSettings::from_config(&running.configuration())?;
        DocTarget::from_settings(running.id(), &running.name(), &settings, key)
    }

    /// The target `settings` describe for row `key`.
    pub fn from_settings(
        stream: StreamId,
        stream_name: &str,
        settings: &DocSettings,
        key: &str,
    ) -> Result<DocTarget> {
        let kind = RootKind::parse(&settings.root_kind).ok_or_else(|| {
            Error::invalid(format!("`{}` is not a root kind", settings.root_kind))
        })?;
        let format = MirrorFormat::parse(&settings.mirror_format).ok_or_else(|| {
            Error::invalid(format!(
                "`{}` is not a mirror format",
                settings.mirror_format
            ))
        })?;
        Ok(DocTarget {
            stream,
            stream_name: stream_name.to_owned(),
            table: settings.table.clone(),
            field: settings.field.clone(),
            key: key.to_owned(),
            shape: DocShape::new(settings.root.clone(), kind),
            mirror: settings.text_mirror.clone().map(|m| (m, format)),
        })
    }

    fn room_key(&self) -> DocKey {
        (self.stream, self.key.clone())
    }
}

/// Why an update was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocRefusal {
    /// It would take the document past the size limit. The sentence says so.
    TooLarge(String),
    /// It is not a Yjs update, or the room could not load its document.
    Invalid(String),
}

/// What a member's connection is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocNews {
    /// Another member's update, to send as `doc_update`.
    Update(Arc<Vec<u8>>),
    /// Updates were dropped: send the whole document (`doc_sync`) instead.
    Resync,
}

/// One connection's document updates waiting to be sent, per seat.
#[derive(Debug, Default)]
pub struct DocInbox {
    pending: Mutex<VecDeque<(u64, DocNews)>>,
    bell: Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl DocInbox {
    /// An empty inbox.
    pub fn new() -> Arc<DocInbox> {
        Arc::new(DocInbox::default())
    }

    fn push(&self, seat: u64, news: DocNews) {
        let mut pending = lock(&self.pending);
        if pending
            .iter()
            .any(|(s, n)| *s == seat && *n == DocNews::Resync)
        {
            return;
        }
        if pending.len() >= DOC_INBOX_CAP || news == DocNews::Resync {
            // The whole document replaces everything queued for this seat.
            pending.retain(|(s, _)| *s != seat);
            pending.push_back((seat, DocNews::Resync));
        } else {
            pending.push_back((seat, news));
        }
        drop(pending);
        self.bell.notify_one();
    }

    /// Everything waiting, oldest first.
    pub fn take(&self) -> Vec<(u64, DocNews)> {
        lock(&self.pending).drain(..).collect()
    }

    /// Wait until something is pushed.
    pub async fn rung(&self) {
        self.bell.notified().await;
    }

    /// Whether anything is waiting.
    pub fn is_empty(&self) -> bool {
        lock(&self.pending).is_empty()
    }
}

/// The hub's open documents.
pub struct DocRooms {
    rooms: Mutex<HashMap<DocKey, Arc<DocRoom>>>,
    next_seat: AtomicU64,
    max_doc_bytes: usize,
    debounce: Duration,
    /// This server's outbox, when there are others (TODO-bus B5.3).
    outbox: Mutex<Option<Arc<LiveOutbox>>>,
    me: Weak<DocRooms>,
}

impl DocRooms {
    /// No rooms, with these limits.
    pub fn new(max_doc_bytes: usize, debounce: Duration) -> Arc<DocRooms> {
        Arc::new_cyclic(|me| DocRooms {
            rooms: Mutex::new(HashMap::new()),
            next_seat: AtomicU64::new(1),
            max_doc_bytes,
            debounce,
            outbox: Mutex::new(None),
            me: me.clone(),
        })
    }

    /// Relay edits to the rooms for the same documents on the other servers,
    /// and theirs to these (TODO-bus B5.3). Rooms opened from here on.
    pub fn set_outbox(&self, outbox: Option<Arc<LiveOutbox>>) {
        if let (Some(outbox), Some(me)) = (&outbox, self.me.upgrade()) {
            let me: Arc<dyn OutboxHandler> = me;
            outbox.register(DOC, Arc::downgrade(&me));
        }
        *lock(&self.outbox) = outbox;
    }

    fn outbox(&self) -> Option<Arc<LiveOutbox>> {
        lock(&self.outbox).clone()
    }

    /// Seat a member whose connection's inbox is `inbox` in the room for
    /// `target`, opened (and its document loaded) if it was not. The seat is
    /// taken under the registry's lock, so a room closing with its last member
    /// cannot be forgotten between finding it and joining it — a member of a
    /// forgotten room would edit a copy no later joiner shares.
    async fn seat(
        &self,
        catalog: &Arc<Catalog>,
        target: &DocTarget,
        inbox: Arc<DocInbox>,
    ) -> Result<DocSeat> {
        let id = self.next_seat.fetch_add(1, Ordering::Relaxed);
        let room = {
            let mut rooms = lock(&self.rooms);
            let room = match rooms.get(&target.room_key()) {
                // A configuration change (a new root, a new field) is a new
                // room: the old one closes with its last member, persisting
                // on its own debounce until then.
                Some(room) if room.target == *target => Arc::clone(room),
                _ => {
                    let outbox = self.outbox();
                    let listening = outbox
                        .as_ref()
                        .map(|outbox| outbox.listen(&doc_topic(&target.room_key())));
                    let room = Arc::new_cyclic(|me| DocRoom {
                        target: target.clone(),
                        catalog: Arc::clone(catalog),
                        doc: OnceCell::new(),
                        members: Mutex::new(HashMap::new()),
                        version: AtomicU64::new(0),
                        persisted: AtomicU64::new(0),
                        size_bound: AtomicU64::new(0),
                        scheduled: AtomicBool::new(false),
                        persisting: tokio::sync::Mutex::new(()),
                        max_doc_bytes: self.max_doc_bytes,
                        debounce: self.debounce,
                        rooms: self.me.clone(),
                        outbox,
                        _listening: listening,
                        asked_at: Mutex::new(None),
                        me: me.clone(),
                    });
                    rooms.insert(target.room_key(), Arc::clone(&room));
                    room
                }
            };
            lock(&room.members).insert(id, inbox);
            room
        };
        // From here the seat leaves (and the room closes) when dropped, also
        // when the document fails to load.
        let seat = DocSeat { room, id };
        let first = seat.room.doc.get().is_none();
        seat.room.loaded().await?;
        if first {
            // What the rooms open elsewhere have not persisted yet.
            seat.room.ask_others();
        }
        Ok(seat)
    }

    /// Join the document `target` names as a member whose connection's inbox
    /// is `inbox`. Answers the seat and the whole document, to send as
    /// `doc_sync`.
    pub async fn join(
        &self,
        catalog: &Arc<Catalog>,
        target: &DocTarget,
        inbox: Arc<DocInbox>,
    ) -> Result<(DocSeat, Vec<u8>)> {
        let seat = self.seat(catalog, target, inbox).await?;
        let state = seat.room.state()?;
        Ok((seat, state))
    }

    /// Open `target` for a server-side writer (`live.document`) — a member
    /// with nobody to tell.
    pub async fn open(&self, catalog: &Arc<Catalog>, target: &DocTarget) -> Result<DocSeat> {
        Ok(self.join(catalog, target, DocInbox::new()).await?.0)
    }

    /// How many rooms are open, and members in them.
    pub fn counts(&self) -> (usize, usize) {
        let rooms = lock(&self.rooms);
        let members = rooms.values().map(|r| lock(&r.members).len()).sum();
        (rooms.len(), members)
    }

    /// The room open for `key`, if one is.
    pub fn get(&self, key: &DocKey) -> Option<Arc<DocRoom>> {
        lock(&self.rooms).get(key).cloned()
    }

    /// Forget `room` if it is still the one under its key and nobody joined it
    /// while it was closing.
    fn forget_if_empty(&self, room: &Arc<DocRoom>) {
        let mut rooms = lock(&self.rooms);
        let key = room.target.room_key();
        if rooms.get(&key).is_some_and(|r| Arc::ptr_eq(r, room)) && lock(&room.members).is_empty() {
            rooms.remove(&key);
        }
    }
}

/// One open document.
pub struct DocRoom {
    target: DocTarget,
    catalog: Arc<Catalog>,
    doc: OnceCell<Mutex<CollabDoc>>,
    members: Mutex<HashMap<u64, Arc<DocInbox>>>,
    /// Updates applied since the room opened.
    version: AtomicU64,
    /// `version` at the last persist.
    persisted: AtomicU64,
    /// An upper bound of the encoded document's size.
    size_bound: AtomicU64,
    /// Whether a debounced persist is waiting to run.
    scheduled: AtomicBool,
    /// One persist at a time.
    persisting: tokio::sync::Mutex<()>,
    max_doc_bytes: usize,
    debounce: Duration,
    rooms: Weak<DocRooms>,
    /// The outbox its edits are relayed through, and its topic listened to
    /// there while it is open (TODO-bus B5.3).
    outbox: Option<Arc<LiveOutbox>>,
    _listening: Option<Listening>,
    /// When it last asked the other servers for what it lacks.
    asked_at: Mutex<Option<Instant>>,
    /// This room, for the debounced persist it spawns. Not the registry's
    /// entry: a room replaced there still has members, and keeps persisting.
    me: Weak<DocRoom>,
}

impl std::fmt::Debug for DocRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocRoom")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl DocRoom {
    /// What the room is of.
    pub fn target(&self) -> &DocTarget {
        &self.target
    }

    /// How many members it has.
    pub fn members(&self) -> usize {
        lock(&self.members).len()
    }

    /// The document, loaded from the row on first use.
    async fn loaded(&self) -> Result<&Mutex<CollabDoc>> {
        self.doc
            .get_or_try_init(|| async {
                let stored = self.read_stored().await?;
                let doc = CollabDoc::load(self.target.shape.clone(), stored.as_deref())?;
                let size = stored.as_ref().map_or(0, Vec::len);
                self.size_bound.store(size as u64, Ordering::Relaxed);
                Ok::<_, Error>(Mutex::new(doc))
            })
            .await
    }

    fn doc(&self) -> Result<MutexGuard<'_, CollabDoc>> {
        self.doc
            .get()
            .map(lock)
            .ok_or_else(|| Error::msg("the document room has not loaded its document"))
    }

    /// The row's stored document, `None` when the field is null. A row that
    /// is not there is an error: there is nothing to edit.
    async fn read_stored(&self) -> Result<Option<Vec<u8>>> {
        let table = self.catalog.require(&self.target.table)?;
        match rows::read_field(
            &self.catalog,
            &table,
            &self.target.field,
            &self.target.key,
            Unchecked::system("live document: load the stored state"),
        )
        .await?
        {
            Value::Bytes(bytes) => Ok(Some(bytes)),
            Value::Null => Ok(None),
            other => Err(Error::invalid(format!(
                "`{}.{}` holds {}, not a document",
                self.target.table,
                self.target.field,
                other.kind()
            ))),
        }
    }

    /// The whole document as one update — `doc_sync`.
    pub fn state(&self) -> Result<Vec<u8>> {
        Ok(self.doc()?.state())
    }

    /// The document's plain text.
    pub fn text(&self) -> Result<String> {
        Ok(self.doc()?.text())
    }

    /// The document as HTML.
    pub fn html(&self) -> Result<String> {
        Ok(self.doc()?.html())
    }

    /// Apply a member's update, relay it to the other members and schedule a
    /// persist.
    fn apply_from(&self, seat: u64, update: &[u8]) -> std::result::Result<(), DocRefusal> {
        {
            let doc = self.doc().map_err(|e| DocRefusal::Invalid(e.to_string()))?;
            self.check_size(&doc, update.len())?;
            doc.apply(update)
                .map_err(|e| DocRefusal::Invalid(e.to_string()))?;
        }
        self.applied(Some(seat), Arc::new(update.to_vec()));
        Ok(())
    }

    /// Refuse an update that would take the document past the limit.
    fn check_size(&self, doc: &CollabDoc, adding: usize) -> std::result::Result<(), DocRefusal> {
        let limit = self.max_doc_bytes as u64;
        let bound = self.size_bound.load(Ordering::Relaxed) + adding as u64;
        if bound <= limit {
            return Ok(());
        }
        // The bound says it might be too big: measure.
        let exact = doc.state().len() as u64;
        self.size_bound.store(exact, Ordering::Relaxed);
        if exact + adding as u64 > limit {
            return Err(DocRefusal::TooLarge(format!(
                "this edit would make the document larger than the {} the stream `{}` allows, \
                 so it was not applied; the document is {} now",
                human_bytes(limit),
                self.target.stream_name,
                human_bytes(exact)
            )));
        }
        Ok(())
    }

    /// An update was applied: count it, relay it, schedule a persist.
    fn applied(&self, from: Option<u64>, update: Arc<Vec<u8>>) {
        self.size_bound
            .fetch_add(update.len() as u64, Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::AcqRel);
        self.relay(from, &update);
        self.push(json!({ "u": BASE64.encode(update.as_slice()) }));
        self.schedule();
    }

    /// Push `payload` to the rooms for this document on the other servers.
    fn push(&self, payload: Json) {
        if let Some(outbox) = &self.outbox {
            outbox.push(&doc_topic(&self.target.room_key()), &payload);
        }
    }

    /// Ask the rooms open elsewhere for what this one lacks.
    fn ask_others(&self) {
        let Some(outbox) = &self.outbox else {
            return;
        };
        // Another server that opened the document moments ago may not have
        // been heard announcing it yet: ask whenever there is another server.
        if outbox.stats().peers == 0 {
            return;
        }
        {
            let mut asked = lock(&self.asked_at);
            if asked.is_some_and(|at| at.elapsed() < ASK_AGAIN_AFTER) {
                return;
            }
            *asked = Some(Instant::now());
        }
        if let Ok(doc) = self.doc() {
            let sv = doc.state_vector();
            drop(doc);
            outbox.push_anyway(
                &doc_topic(&self.target.room_key()),
                &json!({ "sv": BASE64.encode(sv) }),
            );
        }
    }

    /// Apply an edit made in the room for this document on another server,
    /// and hand it to every member here. Not persisted from here: the room
    /// where it was made persists it.
    fn apply_relayed(&self, update: &[u8]) {
        let news = {
            let Ok(doc) = self.doc() else {
                return;
            };
            let before = doc.state_vector();
            if let Err(e) = doc.apply(update) {
                sc_log::log_verbose!(
                    "live: an edit relayed for the document `{}` was not applied: {e}",
                    self.target.key
                );
                return;
            }
            if doc.state_vector() == before {
                return;
            }
            update.to_vec()
        };
        self.size_bound
            .fetch_add(news.len() as u64, Ordering::Relaxed);
        self.relay(None, &Arc::new(news));
    }

    /// Another server asks for what its copy (`sv`) lacks: answer with the
    /// difference, when there is one.
    fn answer(&self, sv: &[u8]) {
        let diff = match self.doc() {
            Ok(doc) => {
                let mine = doc.state_vector();
                if mine == sv {
                    return;
                }
                match doc.diff(sv) {
                    Ok(diff) => diff,
                    Err(_) => return,
                }
            }
            Err(_) => return,
        };
        // It asked, so it listens, announced or not yet.
        if let Some(outbox) = &self.outbox {
            outbox.push_anyway(
                &doc_topic(&self.target.room_key()),
                &json!({ "u": BASE64.encode(diff) }),
            );
        }
    }

    /// Edits relayed here may have been lost: merge the stored document, tell
    /// the members what was new, and ask the other servers again.
    async fn catch_up(&self) -> Result<()> {
        if self.doc.get().is_none() {
            return Ok(());
        }
        let stored = self.read_stored().await?;
        if let Some(bytes) = stored.filter(|b| !b.is_empty()) {
            self.apply_relayed(&bytes);
        }
        self.ask_others();
        Ok(())
    }

    /// Hand `update` to every member but `from`.
    fn relay(&self, from: Option<u64>, update: &Arc<Vec<u8>>) {
        for (seat, inbox) in lock(&self.members).iter() {
            if Some(*seat) != from {
                inbox.push(*seat, DocNews::Update(Arc::clone(update)));
            }
        }
    }

    /// Persist after the debounce, unless one is already waiting.
    fn schedule(&self) {
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(room) = self.me.upgrade() else {
            self.scheduled.store(false, Ordering::Release);
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.scheduled.store(false, Ordering::Release);
            return;
        };
        handle.spawn(async move {
            tokio::time::sleep(room.debounce).await;
            room.scheduled.store(false, Ordering::Release);
            if let Err(e) = room.persist().await {
                sc_log::log_warn!(
                    "persisting the document `{}` of stream `{}` failed: {}",
                    room.target.key,
                    room.target.stream_name,
                    sc_error::format_chain(&e)
                );
            }
        });
    }

    /// Persist now, if anything changed since the last persist. Answers
    /// whether it wrote.
    pub async fn persist(&self) -> Result<bool> {
        let _one = self.persisting.lock().await;
        if self.doc.get().is_none() {
            return Ok(false);
        }
        let version = self.version.load(Ordering::Acquire);
        if version == self.persisted.load(Ordering::Acquire) {
            return Ok(false);
        }
        let table = self.catalog.require(&self.target.table)?;
        let pk = rows::single_pk(&table)?;
        let tx = SharedTx::begin(&self.catalog, &table.database)?;
        let outcome = async {
            let filter = rows::pk_filter(&table, &pk, &self.target.key)?;
            let select = Select::from(Source::table(table.name.clone()))
                .columns(vec![Projection::expr(Expr::col(self.target.field.clone()))])
                .filter(filter)
                .for_update();
            let found = tx.run(PERSIST, &Statement::from(select)).await?;
            let row = found.first().ok_or_else(|| {
                Error::not_found(format!(
                    "the row `{}` of `{}` holding this document is gone",
                    self.target.key, self.target.table
                ))
            })?;
            let stored = match row.get(&self.target.field) {
                Some(Value::Bytes(bytes)) => Some(bytes.clone()),
                _ => None,
            };
            // Merge what is stored into the room: another process's edits
            // are kept, and this room's members are told about them.
            let (state, mirror, news) = {
                let doc = self.doc()?;
                let before = doc.state_vector();
                if let Some(bytes) = stored.as_deref().filter(|b| !b.is_empty()) {
                    doc.apply(bytes)?;
                }
                let news = (doc.state_vector() != before)
                    .then(|| doc.diff(&before))
                    .transpose()?;
                let mirror = self
                    .target
                    .mirror
                    .as_ref()
                    .map(|(column, format)| (column.clone(), doc.mirror(*format)));
                (doc.state(), mirror, news)
            };
            if let Some(news) = news {
                self.relay(None, &Arc::new(news));
            }
            self.size_bound.store(state.len() as u64, Ordering::Relaxed);
            rows::write_document_in(
                &self.catalog,
                &table,
                &self.target.key,
                &self.target.field,
                &state,
                mirror.as_ref().map(|(c, t)| (c.as_str(), t.as_str())),
                PERSIST,
                &rows::Executor::Transaction(tx.clone()),
            )
            .await?;
            Ok::<_, Error>(())
        }
        .await;
        tx.finish(outcome).await?;
        self.persisted.store(version, Ordering::Release);
        Ok(true)
    }

    /// A member left: close the room — persisting first — when it was the last.
    fn leave(self: &Arc<Self>, seat: u64) {
        let empty = {
            let mut members = lock(&self.members);
            members.remove(&seat);
            members.is_empty()
        };
        if !empty {
            return;
        }
        let room = Arc::clone(self);
        let close = async move {
            if let Err(e) = room.persist().await {
                sc_log::log_warn!(
                    "persisting the document `{}` of stream `{}` as its room closed failed: {}",
                    room.target.key,
                    room.target.stream_name,
                    sc_error::format_chain(&e)
                );
            }
            if let Some(rooms) = room.rooms.upgrade() {
                rooms.forget_if_empty(&room);
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(close);
            }
            Err(_) => {
                if let Some(rooms) = self.rooms.upgrade() {
                    rooms.forget_if_empty(self);
                }
            }
        }
    }
}

impl OutboxHandler for DocRooms {
    fn relayed(&self, element: &Relayed) {
        let Some(key) = parse_doc_topic(&element.topic) else {
            return;
        };
        let Some(room) = self.get(&key) else {
            return;
        };
        let bytes = |field: &str| {
            element.payload[field]
                .as_str()
                .and_then(|b| BASE64.decode(b).ok())
        };
        if let Some(update) = bytes("u") {
            room.apply_relayed(&update);
        } else if let Some(sv) = bytes("sv") {
            room.answer(&sv);
        }
    }

    fn lost(&self, topic: Option<&str>) {
        let rooms: Vec<Arc<DocRoom>> = match topic.and_then(parse_doc_topic) {
            Some(key) => self.get(&key).into_iter().collect(),
            None if topic.is_none() => lock(&self.rooms).values().cloned().collect(),
            None => Vec::new(),
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        for room in rooms {
            handle.spawn(async move {
                if let Err(e) = room.catch_up().await {
                    sc_log::log_warn!(
                        "re-reading the document `{}` of stream `{}` after a lost relay failed: {}",
                        room.target.key,
                        room.target.stream_name,
                        sc_error::format_chain(&e)
                    );
                }
            });
        }
    }
}

/// A membership of a document room. Dropping it leaves; the last to leave
/// closes the room, persisting what changed.
pub struct DocSeat {
    room: Arc<DocRoom>,
    id: u64,
}

impl std::fmt::Debug for DocSeat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocSeat")
            .field("id", &self.id)
            .field("room", &self.room.target)
            .finish()
    }
}

impl DocSeat {
    /// The seat's id: what its inbox entries are addressed to.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The room.
    pub fn room(&self) -> &Arc<DocRoom> {
        &self.room
    }

    /// Apply this member's update and relay it to the others.
    pub fn apply(&self, update: &[u8]) -> std::result::Result<(), DocRefusal> {
        self.room.apply_from(self.id, update)
    }

    /// The whole document — `doc_sync` again.
    pub fn state(&self) -> Result<Vec<u8>> {
        self.room.state()
    }

    /// The document's plain text.
    pub fn text(&self) -> Result<String> {
        self.room.text()
    }

    /// The document as HTML.
    pub fn html(&self) -> Result<String> {
        self.room.html()
    }

    /// Edit the document on the server (`live.document`): `edit` makes the
    /// change and answers it as an update, which every member is sent.
    pub fn edit(&self, edit: impl FnOnce(&CollabDoc) -> Result<Vec<u8>>) -> Result<()> {
        let update = {
            let doc = self.room.doc()?;
            // A document already at its limit takes no more from the server
            // either. (One edit may still pass it: undo is not a CRDT
            // operation, so the check comes first.)
            if let Err(DocRefusal::TooLarge(why) | DocRefusal::Invalid(why)) =
                self.room.check_size(&doc, 0)
            {
                return Err(Error::invalid(why));
            }
            edit(&doc)?
        };
        self.room.applied(Some(self.id), Arc::new(update));
        Ok(())
    }

    /// Persist now, if anything changed.
    pub async fn persist(&self) -> Result<bool> {
        self.room.persist().await
    }
}

impl Drop for DocSeat {
    fn drop(&mut self) {
        self.room.leave(self.id);
    }
}

/// `n` bytes as a person reads it.
fn human_bytes(n: u64) -> String {
    const MB: u64 = 1024 * 1024;
    const KB: u64 = 1024;
    if n >= MB {
        format!("{:.1} MB", n as f64 / MB as f64)
    } else if n >= KB {
        format!("{} KB", n / KB)
    } else {
        format!("{n} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inbox_past_its_cap_resyncs_that_seat_only() {
        let inbox = DocInbox::new();
        let update = Arc::new(vec![1u8]);
        inbox.push(2, DocNews::Update(Arc::clone(&update)));
        for _ in 0..DOC_INBOX_CAP + 5 {
            inbox.push(1, DocNews::Update(Arc::clone(&update)));
        }
        inbox.push(2, DocNews::Update(Arc::clone(&update)));
        let taken = inbox.take();
        let ones: Vec<_> = taken.iter().filter(|(s, _)| *s == 1).collect();
        assert_eq!(ones, vec![&(1, DocNews::Resync)], "seat 1 is sent whole");
        let twos = taken.iter().filter(|(s, _)| *s == 2).count();
        assert!(twos >= 1, "seat 2 keeps its own updates");
        assert!(inbox.is_empty());
    }

    #[test]
    fn a_document_s_topic_reads_back() {
        let key: DocKey = (StreamId(uuid::Uuid::new_v4()), "a:b".to_owned());
        assert_eq!(parse_doc_topic(&doc_topic(&key)), Some(key));
        assert_eq!(parse_doc_topic("changes:insert:t"), None);
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(human_bytes(2 * 1024 * 1024), "2.0 MB");
        assert_eq!(human_bytes(2048), "2 KB");
        assert_eq!(human_bytes(12), "12 bytes");
    }
}
