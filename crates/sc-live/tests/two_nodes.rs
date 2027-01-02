//! Two servers on one database (TODO-bus B5.2): what is written or published
//! on one reaches the subscribers on the other, through the live outbox.
//!
//! Each node here is what `serve` makes: its own catalog, stream supervisor,
//! hub and outbox, on the same Postgres database, the two buses sharing one
//! in-process driver for their hints (the poll makes good a lost hint; that is
//! `sc-bus`'s `outbox.rs`). Both supervisors run the same stored streams, with
//! the same ids, as two servers reading one catalog do.
//!
//! What is claimed:
//!
//! - a row written on B reaches a subscriber to a `table_changes` stream on A,
//!   and its stream trigger fires once, on B;
//!   decided by A's fan-out: a subscriber on A who may not read the row is sent
//!   nothing;
//! - B observes the writes A's subscribers want, and stops when they leave;
//! - a value published to an internal stream on B reaches a subscriber on A,
//!   with its source, and the stream's elements on A are counted as such;
//! - a relay that lost elements tells A's subscribers they lagged;
//! - a member of a presence room on B is in A's list, with its state, and
//!   drops out when B stops renewing it (a killed server);
//! - two editors of one document on two servers see each other's text as they
//!   type, including what was typed before the second opened it, and end up
//!   equal.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sc_access::rows;
use sc_auth::User;
use sc_catalog::sc_bus::{Bus, InProcess, LiveOutbox, OutboxHandler, OutboxSettings};
use sc_catalog::{
    Catalog, DataField, FieldMeta, LIVE_EVENTS, TableEvents, WriteOp, bootstrap_field_meta,
    save_field_meta,
};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_live::{
    ChangeAccess, CollabDoc, ConnectionInfo, Delivery, DocInbox, DocShape, DocTarget, LiveHub,
    LiveLimits, RootKind, RowFilter,
};
use sc_stream::{
    Envelope, Internal, RunningStream, Stream, StreamConfig, StreamConsumer, StreamId,
    StreamProvider, StreamRegistry, StreamSupervisor, TableChanges,
};
use sc_test_harness::TestDb;
use sc_types::{BasicType, COLLAB_DOC, Role, TypeRef};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

/// A stream trigger, counted: how many elements this node fired one for.
#[derive(Default)]
struct Fired(AtomicUsize);

impl StreamConsumer for Fired {
    fn consume(&self, _: &Envelope) -> sc_stream::Delivery {
        self.0.fetch_add(1, Ordering::SeqCst);
        sc_stream::Delivery::Accepted
    }
}

struct Node {
    fired: Arc<Fired>,
    catalog: Arc<Catalog>,
    hub: Arc<LiveHub>,
    outbox: Arc<LiveOutbox>,
    cards: Arc<RunningStream>,
    board: Arc<RunningStream>,
    _supervisor: Arc<StreamSupervisor>,
}

fn fast() -> OutboxSettings {
    OutboxSettings {
        heartbeat: Duration::from_millis(200),
        node_ttl: Duration::from_secs(2),
        poll: Duration::from_millis(100),
        ..OutboxSettings::default()
    }
}

/// The streams both nodes run: stored once, so with one id.
fn streams() -> (Stream, Stream) {
    let mut cards = Stream::new("cards_live", "table_changes");
    cards.configuration = json!({ "table": "cards" }).as_object().cloned().unwrap();
    let mut board = Stream::new("board", "internal");
    board.configuration = json!({
        "keys": [{ "name": "dragging", "type": "int" }],
        "topics": "single",
        "client_publish": true,
        "presence": true,
    })
    .as_object()
    .cloned()
    .unwrap();
    (cards, board)
}

async fn node(db: &TestDb, hints: &Arc<InProcess>, streams: &(Stream, Stream)) -> Result<Node> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(Catalog::init(driver.clone()).await?);
    db.on_teardown(catalog.teardown_hook());
    let bus = Arc::new(Bus::new(hints.clone()));
    catalog.set_bus(Some(bus.clone()));
    catalog.ensure_live_outbox_tables().await?;
    let outbox = LiveOutbox::with_settings(driver, bus, fast());
    catalog.set_live_outbox(Some(outbox.clone()));

    let mut registry = StreamRegistry::new();
    registry.register(Arc::new(TableChanges) as Arc<dyn StreamProvider>)?;
    registry.register(Arc::new(Internal) as Arc<dyn StreamProvider>)?;
    let supervisor = Arc::new(StreamSupervisor::new(
        Arc::new(registry),
        StreamConfig::default(),
    ));
    let fired = Arc::new(Fired::default());
    supervisor.set_consumer(fired.clone());
    let cards = supervisor.start(streams.0.clone()).await?;
    let board = supervisor.start(streams.1.clone()).await?;

    let hub = LiveHub::new(LiveLimits::default());
    hub.set_streams(Arc::clone(&supervisor));
    hub.set_catalog(&catalog);
    hub.set_outbox(catalog.live_outbox());
    catalog.add_table_events(LIVE_EVENTS, Arc::clone(&hub) as Arc<dyn TableEvents>)?;
    Ok(Node {
        fired,
        catalog,
        hub,
        outbox,
        cards,
        board,
        _supervisor: supervisor,
    })
}

/// Two nodes, `cards` made on A and seen by B.
async fn two() -> Result<(TestDb, Node, Node)> {
    let db = TestDb::new().await?;
    let hints = Arc::new(InProcess::new());
    let streams = streams();
    let a = node(&db, &hints, &streams).await?;
    a.catalog
        .create_table(
            "cards",
            &[
                DataField::plain("id", TypeRef::Basic(BasicType::Int))
                    .required()
                    .primary_key(),
                DataField::plain("title", TypeRef::Basic(BasicType::Text)),
            ],
        )
        .await?;
    // `notes(id, body collab_doc)`, with row 1, for the document rooms.
    a.catalog
        .create_table(
            "notes",
            &[
                DataField::plain("id", TypeRef::Basic(BasicType::Int))
                    .required()
                    .primary_key(),
                DataField::plain("body", TypeRef::Basic(BasicType::Bytes)),
            ],
        )
        .await?;
    bootstrap_field_meta(&a.catalog).await?;
    save_field_meta(
        &a.catalog,
        &FieldMeta::new("notes", "body").rich_type(COLLAB_DOC),
    )
    .await?;
    let notes = a.catalog.require("notes")?;
    rows::create_row(
        &a.catalog,
        &notes,
        &json!({ "id": 1 }),
        sc_catalog::Unchecked::system("test"),
    )
    .await?;
    let b = node(&db, &hints, &streams).await?;
    Ok((db, a, b))
}

fn info(user: Option<Uuid>) -> ConnectionInfo {
    ConnectionInfo {
        app: "boards".to_owned(),
        user,
        session: None,
    }
}

fn everything(catalog: &Arc<Catalog>) -> ChangeAccess {
    ChangeAccess {
        catalog: Arc::clone(catalog),
        evaluator: None,
        filter: RowFilter::all(),
    }
}

async fn next(queue: &mut mpsc::Receiver<Delivery>) -> Delivery {
    tokio::time::timeout(Duration::from_secs(10), queue.recv())
        .await
        .expect("a delivery within the timeout")
        .expect("the queue is open")
}

async fn quiet(queue: &mut mpsc::Receiver<Delivery>) {
    if let Ok(Some(delivery)) = tokio::time::timeout(Duration::from_millis(300), queue.recv()).await
    {
        panic!("nothing was expected, got {:?}", delivery.envelope);
    }
}

/// Until `check` holds, or ten seconds.
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn insert(node: &Node, id: i64, title: &str) -> Result<()> {
    let cards = node.catalog.require("cards")?;
    rows::create_row(
        &node.catalog,
        &cards,
        &json!({ "id": id, "title": title }),
        sc_catalog::Unchecked::system("test"),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_row_written_on_one_node_reaches_a_subscriber_on_the_other() -> Result<()> {
    let (_db, a, b) = two().await?;
    assert!(
        !b.catalog.observes_writes("cards", WriteOp::Insert),
        "nobody anywhere is subscribed"
    );

    // On A: an admin, who reads every row, and a member, who reads none.
    let (admin, mut admin_queue) = a.hub.connect(info(Some(Uuid::from_u128(0xad)))).unwrap();
    admin.set_user(Some(User::new(Uuid::from_u128(0xad), Role::ADMIN)));
    let (member, mut member_queue) = a.hub.connect(info(Some(Uuid::from_u128(0x40)))).unwrap();
    member.set_user(Some(User::new(Uuid::from_u128(0x40), Role::of(40))));
    let (_admin_sub, _) = admin.attach_changes(&a.cards, everything(&a.catalog)).await;
    let (_member_sub, _) = member
        .attach_changes(&a.cards, everything(&a.catalog))
        .await;

    // B learns that A wants them, and observes the writes.
    b.outbox.refresh().await?;
    assert!(b.catalog.observes_writes("cards", WriteOp::Insert));
    assert!(b.catalog.observes_writes("cards", WriteOp::Delete));

    let mut raw = a.cards.subscribe_elements().receiver;
    insert(&b, 1, "from b").await?;
    let got = next(&mut admin_queue).await;
    assert_eq!(
        got.envelope.value,
        json!({ "op": "insert", "key": 1, "row": { "id": 1, "title": "from b" } })
    );
    assert_eq!(got.envelope.stream, "cards_live");
    // A's stream carried it once, as a relayed element.
    assert_eq!(raw.recv().await.unwrap().value["row"]["title"], "from b");
    quiet(&mut member_queue).await;
    // Its stream trigger fired once, on B, where the row was written.
    assert_eq!(b.fired.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        a.fired.0.load(Ordering::SeqCst),
        0,
        "a relayed element fires nothing"
    );

    // And a write on A itself still reaches A's admin, once.
    insert(&a, 2, "from a").await?;
    assert_eq!(next(&mut admin_queue).await.envelope.value["key"], 2);
    quiet(&mut admin_queue).await;

    // The subscribers leave: B stops observing.
    drop(_admin_sub);
    drop(_member_sub);
    b.outbox.refresh().await?;
    until("B stops observing once A's subscribers left", || {
        !b.catalog.observes_writes("cards", WriteOp::Insert)
    })
    .await;
    Ok(())
}

#[tokio::test]
async fn a_value_published_on_one_node_reaches_a_subscriber_on_the_other() -> Result<()> {
    let (_db, a, b) = two().await?;
    let (watcher, mut queue) = a.hub.connect(info(Some(Uuid::from_u128(1)))).unwrap();
    let (_sub, _) = watcher.attach(&a.board, None).await;
    b.outbox.refresh().await?;
    until("B sees A listening", || {
        b.outbox.wanted(&format!("publish:{}", b.board.id()))
    })
    .await;

    // A page on B publishes: its source travels with it.
    let (page, _) = b.hub.connect(info(Some(Uuid::from_u128(2)))).unwrap();
    page.publish(&b.board, None, json!({ "dragging": 3 }))?;
    let got = next(&mut queue).await;
    assert_eq!(got.envelope.value["dragging"], 3);
    assert_eq!(got.envelope.stream, "board");
    assert_eq!(
        got.envelope
            .source
            .as_ref()
            .and_then(|s| s["connection"].as_str()),
        Some(page.tag())
    );

    // A server-side publish on B (the `publish` action).
    b.hub.publish("board", None, json!({ "dragging": 4 }))?;
    assert_eq!(next(&mut queue).await.envelope.value["dragging"], 4);
    assert!(a.board.counters().elements >= 2, "{:?}", a.board.counters());
    Ok(())
}

#[tokio::test]
async fn an_observe_screen_on_one_node_sees_a_value_published_on_the_other() -> Result<()> {
    let (_db, a, b) = two().await?;
    // No page subscribes anywhere: only A's Observe screen.
    let observing = a.hub.observe(&a.board);
    let mut elements = a.board.subscribe_elements().receiver;
    b.outbox.refresh().await?;
    until("B sees A observing", || {
        b.outbox.wanted(&format!("publish:{}", b.board.id()))
    })
    .await;
    b.hub.publish("board", None, json!({ "dragging": 5 }))?;
    let got = tokio::time::timeout(Duration::from_secs(10), elements.recv())
        .await
        .expect("the element reaches A's screen")
        .expect("the stream still runs");
    assert_eq!(got.value["dragging"], 5);

    // Closed, the screen stops asking for them.
    drop(observing);
    b.outbox.refresh().await?;
    until("B sees A stop", || {
        !b.outbox.wanted(&format!("publish:{}", b.board.id()))
    })
    .await;
    Ok(())
}

#[tokio::test]
async fn a_lost_relay_tells_the_subscribers_they_lagged() -> Result<()> {
    let (_db, a, _b) = two().await?;
    let (watcher, _queue) = a.hub.connect(info(Some(Uuid::from_u128(1)))).unwrap();
    let (sub, _) = watcher.attach(&a.board, None).await;
    let handler: &dyn OutboxHandler = a.hub.as_ref();
    handler.lost(Some(&format!("publish:{}", a.board.id())));
    until("the subscription is told it lagged", || {
        sub.take_lagged() > 0
    })
    .await;
    Ok(())
}

#[tokio::test]
async fn a_member_on_one_server_is_listed_on_the_other_until_that_server_dies() -> Result<()> {
    let (_db, a, b) = two().await?;
    let room = (a.board.id(), None);
    let alice = Uuid::from_u128(0xa11ce);
    let (on_a, _a_queue) = a.hub.connect(info(Some(alice))).unwrap();
    let (on_b, _b_queue) = b.hub.connect(info(Some(Uuid::from_u128(0xb0b)))).unwrap();
    let (_a_seat, members) = on_a.join_presence(room.clone(), Some(alice), Default::default());
    assert_eq!(members.len(), 1);
    let (b_seat, _) = on_b.join_presence(room.clone(), None, Default::default());

    let listed = |node: &Node| {
        node.hub
            .presence_of(node.board.id())
            .first()
            .map_or(0, |(_, members)| members.len())
    };
    until("A lists Bob", || listed(&a) == 2).await;
    until("B lists Alice", || listed(&b) == 2).await;
    let joined = on_a.take_presence();
    assert!(
        joined.events.iter().any(|(_, event)| matches!(
            event,
            sc_live::PresenceEvent::Joined(m) if m["connection"] == on_b.tag()
        )),
        "Alice's connection hears Bob joined: {joined:?}"
    );

    b_seat.set_state(json!({ "dragging": 4 }));
    until("Bob's state reaches A", || {
        on_a.take_presence().events.iter().any(|(_, event)| {
            matches!(event, sc_live::PresenceEvent::Updated { connection, state }
                if connection == on_b.tag() && state["dragging"] == 4)
        })
    })
    .await;

    // B dies: it stops renewing its members. A drops them after the node
    // time-to-live (2 s here), and Alice's connection hears Bob left.
    b.hub.set_outbox(None);
    until("A no longer lists Bob", || listed(&a) == 1).await;
    assert!(
        on_a.take_presence()
            .events
            .iter()
            .any(|(_, event)| *event == sc_live::PresenceEvent::Left(on_b.tag().to_owned())),
    );
    drop(b_seat);
    Ok(())
}

fn note() -> DocTarget {
    DocTarget {
        stream: StreamId(Uuid::from_u128(7)),
        stream_name: "note_body".into(),
        table: "notes".into(),
        field: "body".into(),
        key: "1".into(),
        shape: DocShape::new("default", RootKind::Text),
        mirror: None,
    }
}

/// What a browser sends: an edit to its copy, which starts from `sync`.
fn typed(sync: &[u8], at_end: &str) -> Vec<u8> {
    let copy = CollabDoc::load(DocShape::new("default", RootKind::Text), Some(sync)).unwrap();
    copy.edit_text(copy.text_len().unwrap(), 0, at_end).unwrap()
}

#[tokio::test]
async fn two_editors_on_two_servers_see_each_other_s_text_and_end_up_equal() -> Result<()> {
    let (_db, a, b) = two().await?;
    let t = note();

    // Alice opens the note on A and types, before anybody opens it on B: her
    // edit is not persisted yet (A persists two seconds later).
    let alice_inbox = DocInbox::new();
    let (alice, sync) = a
        .hub
        .docs()
        .join(&a.catalog, &t, alice_inbox.clone())
        .await?;
    alice.apply(&typed(&sync, "Hello")).unwrap();
    a.outbox.refresh().await?;
    b.outbox.refresh().await?;

    // Bob opens it on B: his room asks A's for what the stored copy lacks.
    let bob_inbox = DocInbox::new();
    let (bob, _) = b.hub.docs().join(&b.catalog, &t, bob_inbox.clone()).await?;
    let started = std::time::Instant::now();
    until("Bob's room has Alice's unpersisted text", || {
        bob.text().is_ok_and(|text| text == "Hello")
    })
    .await;
    assert!(!bob_inbox.is_empty(), "Bob's connection is sent the edit");
    a.outbox.refresh().await?;

    // Bob types; Alice sees it, within a second.
    let bob_state = bob.state()?;
    bob.apply(&typed(&bob_state, " world")).unwrap();
    until("Alice's room has Bob's text", || {
        alice.text().is_ok_and(|text| text == "Hello world")
    })
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    let news = alice_inbox.take();
    assert!(!news.is_empty(), "Alice's connection is sent Bob's edit");

    // Both type at once: they end up equal.
    let (sa, sb) = (alice.state()?, bob.state()?);
    alice.apply(&typed(&sa, "!")).unwrap();
    bob.apply(&typed(&sb, "?")).unwrap();
    until("the two rooms converge", || {
        let (x, y) = (alice.text().unwrap(), bob.text().unwrap());
        x == y && x.len() == "Hello world!?".len()
    })
    .await;
    Ok(())
}
