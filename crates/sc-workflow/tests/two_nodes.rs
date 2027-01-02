//! Two servers on one database, each with its own catalog and engine
//! (TODO-bus B4): what the queue's lease and conditional writes already make
//! safe, and what the bus phase added — a resync wakes the engine at once
//! (B4.2), the trust window is long only while a bus reaches the others
//! (B4.3), a cancel on one server stops the run on the other (B4.4), and a
//! batch of due runs is spread rather than raced for (B4.5).

#![allow(
    clippy::disallowed_methods,
    reason = "test code: it waits on a queue from a task of its own"
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};
use sc_action::{
    Action, ActionContext, ActionRegistry, Event, EventKind, Trigger, TriggerBody,
    TriggerDispatcher, TriggerId,
};
use sc_agent::{RunState, bootstrap_runs, require_run, save_run};
use sc_catalog::Catalog;
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_test_harness::TestDb;
use sc_types::clock::{Clock, ManualClock};
use sc_types::{Attrs, BasicType, FormField};
use sc_workflow::machine::WorkflowRun;
use sc_workflow::queue::WorkQueue;
use sc_workflow::{
    Advanced, DatabaseQueue, Driver, Next, Step, StepKind, Workflow, WorkflowEngineTask,
    bootstrap_run_traces, bootstrap_workflow_versions, cancel_run, resume_run, save_workflow,
    start_run,
};
use serde_json::{Value as Json, json};
use tokio::sync::Notify;

/// Every call of the `record` action, on either server: (order id, step).
#[derive(Clone, Default)]
struct Calls(Arc<Mutex<Vec<(i64, String)>>>);

impl Calls {
    fn all(&self) -> Vec<(i64, String)> {
        self.0.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

/// Holds the step named `slow` until released, saying when it got there.
#[derive(Clone, Default)]
struct Gate {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

struct Record {
    calls: Calls,
    gate: Gate,
}

#[async_trait::async_trait]
impl Action for Record {
    fn name(&self) -> &str {
        "record"
    }
    fn description(&self) -> &str {
        "Record the call"
    }
    fn config_spec(&self) -> Vec<FormField> {
        vec![FormField::new("note", BasicType::Text)]
    }
    async fn run(&self, ctx: &mut ActionContext<'_>) -> Result<Json> {
        let order = ctx
            .event
            .row
            .as_ref()
            .and_then(|row| row.get("id"))
            .and_then(Json::as_i64)
            .unwrap_or(-1);
        if let Ok(mut calls) = self.calls.0.lock() {
            calls.push((order, ctx.trigger.to_owned()));
        }
        if ctx.trigger == "slow" {
            self.gate.entered.notify_one();
            self.gate.release.notified().await;
        }
        Ok(Json::Null)
    }
}

/// One server: its own catalog over the test database, and its own dispatcher.
struct Node {
    catalog: Arc<Catalog>,
    dispatcher: Arc<TriggerDispatcher>,
}

async fn node(db: &TestDb, calls: &Calls, gate: &Gate) -> Result<Node> {
    let driver = Arc::new(PgDriver::connect(&db.url()).await?) as Arc<dyn DatabaseDriver>;
    let catalog = Arc::new(Catalog::init(driver).await?);
    db.on_teardown(catalog.teardown_hook());
    // The table the triggers are on: made by the first server, read by the
    // second as it opens.
    if catalog.tables()?.iter().all(|t| t.name != "orders") {
        catalog
            .create_table(
                "orders",
                &[
                    sc_catalog::DataField::plain("id", sc_types::TypeRef::Basic(BasicType::Int))
                        .required()
                        .primary_key(),
                ],
            )
            .await?;
    }
    bootstrap_workflow_versions(&catalog).await?;
    bootstrap_run_traces(&catalog).await?;
    bootstrap_runs(&catalog).await?;
    let mut registry = ActionRegistry::new();
    registry.register(Arc::new(Record {
        calls: calls.clone(),
        gate: gate.clone(),
    }))?;
    Ok(Node {
        catalog,
        dispatcher: Arc::new(TriggerDispatcher::new(Arc::new(registry))),
    })
}

fn trigger(name: &str) -> Trigger {
    Trigger::with_body(
        TriggerId::new(),
        name,
        EventKind::Insert,
        TriggerBody::Workflow,
    )
    .on("orders")
}

fn order(id: i64) -> Event {
    Event::new(EventKind::Insert)
        .on("orders")
        .row(json!({ "id": id }))
}

fn record(name: &str) -> Step {
    Step::new(
        name,
        StepKind::Action {
            action: "record".to_owned(),
            configuration: Attrs::new(),
        },
    )
}

fn engine(node: &Node, name: &str, clock: &Arc<ManualClock>) -> Arc<WorkflowEngineTask> {
    let queue = Arc::new(DatabaseQueue::new(
        Arc::clone(&node.catalog),
        name,
        std::time::Duration::from_millis(1),
    ));
    Arc::new(
        WorkflowEngineTask::with_queue(
            Arc::clone(&node.catalog),
            Arc::clone(&node.dispatcher),
            queue,
            Arc::clone(clock) as Arc<dyn Clock>,
        )
        .with_batch(4),
    )
}

/// Write `count` runs of `workflow`, each due now and claimed by nobody.
async fn due_runs(
    catalog: &Catalog,
    trigger: &Trigger,
    workflow: &Workflow,
    count: i64,
) -> Result<()> {
    for id in 0..count {
        let state = WorkflowRun::new(workflow);
        let mut run = sc_workflow::new_run(trigger, 1, &order(id), vec![], &state);
        run.wake_at = Some(Utc::now() - Duration::seconds(1));
        save_run(catalog, &run).await?;
    }
    Ok(())
}

// ------------------------------------------------------------------ B4.1

#[tokio::test]
async fn many_runs_on_two_engines_run_each_step_once() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let b = node(&db, &calls, &gate).await?;
    let trigger = trigger("fulfil");
    let workflow = Workflow::of(
        trigger.id,
        1,
        vec![
            record("pick").then(Next::step("pack")),
            record("pack").then(Next::End),
        ],
    );
    save_workflow(&a.catalog, &workflow, "v1", None).await?;
    due_runs(&a.catalog, &trigger, &workflow, 24).await?;

    let clock = Arc::new(ManualClock::new(Utc::now()));
    let (on_a, on_b) = (engine(&a, "node-a", &clock), engine(&b, "node-b", &clock));
    let (mut by_a, mut by_b) = (0, 0);
    for _ in 0..20 {
        let (moved_a, moved_b) = tokio::join!(Box::pin(on_a.tick()), Box::pin(on_b.tick()));
        by_a += moved_a.len();
        by_b += moved_b.len();
        if calls.all().len() >= 48 {
            break;
        }
    }

    let mut seen: BTreeMap<(i64, String), usize> = BTreeMap::new();
    for call in calls.all() {
        *seen.entry(call).or_default() += 1;
    }
    assert_eq!(seen.len(), 48, "every step of every run ran");
    assert!(seen.values().all(|n| *n == 1), "a step ran twice: {seen:?}");
    assert_eq!(by_a + by_b, 24);
    assert!(
        by_a > 0 && by_b > 0,
        "one engine did it all: {by_a} / {by_b}"
    );
    Ok(())
}

#[tokio::test]
async fn a_run_a_dead_node_claimed_is_finished_by_the_other_after_its_lease() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let b = node(&db, &calls, &gate).await?;
    let trigger = trigger("fulfil");
    let workflow = Workflow::of(trigger.id, 1, vec![record("pick").then(Next::End)]);
    save_workflow(&a.catalog, &workflow, "v1", None).await?;
    due_runs(&a.catalog, &trigger, &workflow, 1).await?;

    // a claims it and dies before running a step.
    let now = Utc::now();
    let a_queue = DatabaseQueue::new(
        Arc::clone(&a.catalog),
        "node-a",
        std::time::Duration::from_millis(1),
    );
    let claimed = a_queue.claim(now, now + Duration::seconds(60), 4).await?;
    assert_eq!(claimed.len(), 1);
    drop(a);

    let clock = Arc::new(ManualClock::new(now));
    let on_b = engine(&b, "node-b", &clock);
    assert!(on_b.tick().await.is_empty(), "a's lease is still live");
    clock.advance(Duration::seconds(61));
    assert_eq!(on_b.tick().await, vec![claimed[0].id]);
    assert_eq!(calls.all(), vec![(0, "pick".to_owned())]);
    let stored = require_run(&b.catalog, claimed[0].id).await?;
    assert_eq!(stored.state, RunState::Done);
    Ok(())
}

#[tokio::test]
async fn a_form_answered_on_one_node_resumes_a_run_the_other_started() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let b = node(&db, &calls, &gate).await?;
    let trigger = trigger("approve");
    let workflow = Workflow::of(
        trigger.id,
        1,
        vec![
            Step::new(
                "ask",
                StepKind::UserForm {
                    fields: vec![sc_workflow::FieldDecl::new("ok", "bool")],
                    assign_to: "answer".to_owned(),
                    min_role: None,
                    timeout: None,
                },
            )
            .then(Next::step("ship")),
            record("ship").then(Next::End),
        ],
    );
    save_workflow(&a.catalog, &workflow, "v1", None).await?;

    let clock = ManualClock::new(Utc::now());
    let run = start_run(
        &b.catalog,
        &b.dispatcher,
        &clock,
        &trigger,
        &order(7),
        vec![],
    )
    .await?;
    assert_eq!(run.state, RunState::Waiting);

    let answered = resume_run(
        &a.catalog,
        &a.dispatcher,
        &clock,
        run.id,
        [("ok".to_owned(), json!(true))].into_iter().collect(),
    )
    .await?;
    assert_eq!(answered.state, RunState::Done, "{:?}", answered.error);
    assert_eq!(calls.all(), vec![(7, "ship".to_owned())]);
    assert_eq!(require_run(&b.catalog, run.id).await?.state, RunState::Done);
    Ok(())
}

// ------------------------------------------------------------------ B4.2

#[tokio::test]
async fn a_resync_wakes_the_engine_at_once_for_a_run_whose_hint_was_lost() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let b = node(&db, &calls, &gate).await?;
    let trigger = trigger("fulfil");
    let workflow = Workflow::of(trigger.id, 1, vec![record("pick").then(Next::End)]);
    save_workflow(&a.catalog, &workflow, "v1", None).await?;

    // b has looked, found nothing, and trusts that for the whole window.
    let clock = Arc::new(ManualClock::new(Utc::now()));
    let on_b = engine(&b, "node-b", &clock);
    assert!(on_b.tick().await.is_empty());
    assert!(b.catalog.run_wakeups().is_known());

    // a writes a run, and its `wakeups` hint never reaches b.
    due_runs(&a.catalog, &trigger, &workflow, 1).await?;
    assert!(on_b.tick().await.is_empty(), "b's cache still says nothing");

    // b's queue waits a whole hour for its next poll — unless told.
    let slow = DatabaseQueue::new(
        Arc::clone(&b.catalog),
        "node-b",
        std::time::Duration::from_secs(3600),
    );
    let waiting = tokio::spawn(async move { slow.wake().await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!waiting.is_finished());
    // What the bus listener does on a resync, whichever driver reported it.
    b.catalog.run_wakeups().forget();
    tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
        .await
        .expect("the resync woke the queue")
        .expect("the wait ran");
    assert_eq!(on_b.tick().await.len(), 1);
    assert_eq!(calls.all(), vec![(0, "pick".to_owned())]);
    Ok(())
}

#[tokio::test]
async fn a_hint_of_a_run_due_now_wakes_a_waiting_queue() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let b = node(&db, &calls, &gate).await?;
    let queue = DatabaseQueue::new(
        Arc::clone(&b.catalog),
        "node-b",
        std::time::Duration::from_secs(3600),
    );
    let waiting = tokio::spawn(async move { queue.wake().await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    // A run due in an hour does not: the poll before then finds it.
    b.catalog
        .run_wakeups()
        .note(Utc::now() + Duration::hours(1));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!waiting.is_finished());
    // What the listener does with a `wakeups` hint of a run due now.
    b.catalog.run_wakeups().note(Utc::now());
    tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
        .await
        .expect("the hint woke the queue")
        .expect("the wait ran");
    Ok(())
}

// ------------------------------------------------------------------ B4.3

#[tokio::test]
async fn the_trust_window_is_long_only_while_a_shared_bus_is_connected() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let queue = DatabaseQueue::new(
        Arc::clone(&a.catalog),
        "node-a",
        std::time::Duration::from_secs(5),
    );
    let short = Duration::seconds(sc_workflow::DEFAULT_RESCAN_SECONDS);
    let long = Duration::seconds(sc_workflow::BUS_RESCAN_SECONDS);

    // `bus = "off"`: no bus at all.
    assert_eq!(queue.trust_window(), short);

    // One process's own bus reaches nobody else.
    a.catalog
        .set_bus(Some(Arc::new(sc_catalog::sc_bus::Bus::in_process())));
    assert_eq!(queue.trust_window(), short);

    // The table-polling bus, before it has connected and once it has.
    let bus = a
        .catalog
        .install_bus(sc_catalog::sc_bus::BusSetting::Poll)
        .await?;
    assert_eq!(queue.trust_window(), short, "not connected yet");
    let _listening = bus.subscribe(&[]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !bus.status().connected {
        assert!(
            std::time::Instant::now() < deadline,
            "the bus never connected"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(queue.trust_window(), long);

    // A window a caller chose is kept whatever the bus.
    let chosen = DatabaseQueue::new(
        Arc::clone(&a.catalog),
        "node-a",
        std::time::Duration::from_secs(5),
    )
    .with_rescan(Duration::seconds(10));
    assert_eq!(chosen.trust_window(), Duration::seconds(10));
    a.catalog.set_bus(None);
    assert_eq!(queue.trust_window(), short);
    Ok(())
}

// ------------------------------------------------------------------ B4.4

#[tokio::test]
async fn a_run_cancelled_on_one_node_stops_on_the_node_running_it() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let b = node(&db, &calls, &gate).await?;
    let trigger = trigger("fulfil");
    let workflow = Workflow::of(
        trigger.id,
        1,
        vec![
            record("slow").then(Next::step("after")),
            record("after").then(Next::End),
        ],
    );
    save_workflow(&a.catalog, &workflow, "v1", None).await?;
    due_runs(&a.catalog, &trigger, &workflow, 1).await?;

    let now = Utc::now();
    let clock = ManualClock::new(now);
    let b_queue = DatabaseQueue::new(
        Arc::clone(&b.catalog),
        "node-b",
        std::time::Duration::from_millis(1),
    );
    let mut run = b_queue
        .claim(now, now + Duration::seconds(60), 1)
        .await?
        .remove(0);
    let id = run.id;
    let driver = Driver::new(&b.catalog, &b.dispatcher, &clock);

    // b is inside `slow` when a cancels the run; then `slow` returns.
    let cancelling = async {
        gate.entered.notified().await;
        let cancelled = cancel_run(&a.catalog, &clock, id, Some("not wanted")).await;
        gate.release.notify_one();
        cancelled
    };
    let (driven, cancelled) = tokio::join!(Box::pin(driver.drive(&mut run)), cancelling);
    assert_eq!(cancelled?.state, RunState::Aborted);
    assert_eq!(driven?, Advanced::Stopped);

    // b did not carry on to `after`, and did not write the run back to life.
    assert_eq!(calls.all(), vec![(0, "slow".to_owned())]);
    let stored = require_run(&a.catalog, id).await?;
    assert_eq!(stored.state, RunState::Aborted);
    assert_eq!(stored.error.as_deref(), Some("cancelled: not wanted"));
    assert_eq!(
        run.state,
        RunState::Aborted,
        "the run in hand is the stored one"
    );

    // And cancelling it again is refused, as before.
    assert!(cancel_run(&b.catalog, &clock, id, None).await.is_err());
    Ok(())
}

// ------------------------------------------------------------------ B4.5

#[tokio::test]
async fn two_nodes_woken_together_each_fill_their_batch() -> Result<()> {
    let db = TestDb::new().await?;
    let (calls, gate) = (Calls::default(), Gate::default());
    let a = node(&db, &calls, &gate).await?;
    let b = node(&db, &calls, &gate).await?;
    let trigger = trigger("fulfil");
    let workflow = Workflow::of(trigger.id, 1, vec![record("pick").then(Next::End)]);
    save_workflow(&a.catalog, &workflow, "v1", None).await?;
    due_runs(&a.catalog, &trigger, &workflow, 16).await?;

    let now = Utc::now();
    let queue = |node: &Node, name: &str| {
        DatabaseQueue::new(
            Arc::clone(&node.catalog),
            name,
            std::time::Duration::from_millis(1),
        )
    };
    let (qa, qb) = (queue(&a, "node-a"), queue(&b, "node-b"));
    let until = now + Duration::seconds(60);
    // Each asks for four, at the same moment, over the same oldest runs.
    let (got_a, got_b) = tokio::join!(qa.claim(now, until, 4), qb.claim(now, until, 4));
    let (got_a, got_b) = (got_a?, got_b?);
    assert_eq!(got_a.len(), 4, "a lost races and came away short");
    assert_eq!(got_b.len(), 4, "b lost races and came away short");
    let mut ids: Vec<_> = got_a.iter().chain(&got_b).map(|run| run.id).collect();
    ids.sort_by_key(|id| id.0);
    ids.dedup();
    assert_eq!(ids.len(), 8, "a run was claimed twice");
    Ok(())
}
