//! Dispatch: turning one event into the runs of the triggers that listen for it
//! (design §10.2, TODO Phases 4 and 5).
//!
//! For a **table write** this is the other side of the [emit
//! seam](sc_catalog::TableEvents): the row layer says *a write happened*, and
//! [`TriggerDispatcher`] decides what that means. It is installed into the
//! catalog once at boot, so the layering stays one-way — nothing below layer 6
//! names a trigger, and the writer above it names only the catalog.
//!
//! Every **other** event is raised by something that already sits above this
//! crate and can simply hold the dispatcher: a successful login and an error
//! becoming a response are fired by the server (one place each, so no handler has
//! to remember to), `startup` by the boot path, and a `none` trigger by whoever
//! asks for it ([`run_trigger`](TriggerDispatcher::run_trigger)). Those need no
//! seam — the seam exists for the row layer's sake, not for the layering's.
//!
//! Three entry points, differing only in what happens to a failure:
//! [`dispatch`](TriggerDispatcher::dispatch) returns every outcome,
//! [`fire`](TriggerDispatcher::fire) reports them (nobody is waiting), and
//! [`run_trigger`](TriggerDispatcher::run_trigger) returns the one result
//! (somebody is).
//!
//! ## What one dispatch does
//!
//! Look up the triggers for the event's `(kind, channel)` — a **lookup**, from
//! the cached [`Triggers`] set, never a query — and for each, in name order:
//!
//! 1. **Check the depth** ([`Event::firing`]). A trigger past `MAX_DEPTH` does not
//!    run, and the error names the whole chain. The refusal is also handed to the
//!    nearest caller that is waiting ([`sc_catalog::cascade`]): running a trigger
//!    by name, a code body, an agent's tool call. That caller fails, even where
//!    the refused trigger hung off a write whose other failures are only reported.
//! 2. **Evaluate the `only_if`** against the affected row, reified. An evaluator
//!    error means the trigger does **not** run — the same fail-closed contract an
//!    ownership formula has, for the same reason: a predicate that could not be
//!    decided has not said yes.
//! 3. **Run the body**, with the chain [`firing`](Event::firing) returned, so
//!    any write *it* makes carries what led there and the next level down knows
//!    how deep it is. An `Action` body runs its action here and answers what it
//!    returned; a `Workflow` body starts a durable run through the
//!    [`WorkflowEngine`](crate::WorkflowEngine) seam and answers the run's id and
//!    state, because a workflow may still be going long after this call is over
//!    (§10.3).
//!
//! ## One trigger's failure is one trigger's failure
//!
//! Every run is independent: a failing action is reported and the next trigger
//! still runs, and none of it reaches the write that caused it — which has
//! already committed (decision 1). A request that inserted a row gets its row
//! back even when the audit trigger it fired is misconfigured, and the reason is
//! reported rather than lost. Where "reported" lands is §16's error log, which is
//! not this milestone; for now it is stderr, like every other server-side
//! diagnostic.

use sc_types::Role;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use sc_catalog::{
    Authority, Catalog, SharedTx, TableEvents, TableWrite, WriteOp, prefetch_bindings,
};
use sc_email::Mailer;
use sc_error::{Error, Result};
use sc_expr::{Ambient, CodeAdapter, ConsoleLine, ConsoleSink, Formula, JsEvaluator, Operation};
use sc_query::Value;
use sc_types::Attrs;
use sc_types::value_from_json;
use serde_json::Value as Json;

use crate::action::{ActionContext, RunBudget};
use crate::event::{Event, EventKind};
use crate::registry::ActionRegistry;
use crate::scope::typed_value;
use crate::trigger::Trigger;
use crate::triggers::Triggers;
use crate::validate::trigger_shape;

/// What one trigger did about one event.
#[derive(Debug)]
pub struct TriggerRun {
    /// The trigger's name.
    pub trigger: String,
    /// `Ok(Some(result))` — it ran, and this is what its action returned;
    /// `Ok(None)` — its `only_if` did not select this row, so nothing ran;
    /// `Err` — it could not run, or its action failed.
    pub outcome: Result<Option<Json>>,
}

impl TriggerRun {
    /// Whether the action actually ran.
    pub fn fired(&self) -> bool {
        matches!(self.outcome, Ok(Some(_)))
    }
}

/// The process-wide things an action run may need but cannot build for itself:
/// the JavaScript engine, the mail transport, and the adapters for the other
/// languages a code body may be written in.
///
/// One struct rather than a growing list of parameters, because these have
/// exactly the same shape and exactly the same rule — the process that serves
/// requests installs them once, a process that does not (a build tool, a unit
/// test) installs neither, and an action that needs one it was not given says so
/// by name instead of doing nothing. Adding the next one (§18's queue, a metrics
/// sink) is a field here rather than another argument at every call site.
#[derive(Default, Clone)]
pub struct ActionServices {
    /// The server's one isolate (§7.3), which an `only_if` and most actions'
    /// configuration need.
    pub evaluator: Option<Arc<dyn JsEvaluator>>,
    /// The mail transport (§18.2), which `send_email` needs.
    pub mailer: Option<Arc<dyn Mailer>>,
    /// The **other guest languages** a code body may be written in, keyed by
    /// [`CodeAdapter::language`] — `"python"`, and whatever comes after it.
    ///
    /// A map rather than a field per language, which is the whole point of the
    /// trait: adding a language is a registration at boot and a `run_*_code`
    /// action that asks for it by name, and nothing between the two has to
    /// learn there is a third. JavaScript is **not** in here — `run_js_code`
    /// holds the concrete [`JsEvaluator`], which is also the thing that carries
    /// the formula isolate, and giving it a second way in would be two answers
    /// to which engine runs a JavaScript body.
    pub adapters: BTreeMap<String, Arc<dyn CodeAdapter>>,
}

/// The live trigger set, the actions it can run, and the services they run with
/// — everything one dispatch needs, held in one place a server installs once.
///
/// Cheap to share (`Arc` it): the trigger set is behind an `RwLock` so a save can
/// swap it in ([`set_triggers`](TriggerDispatcher::set_triggers)) while events
/// keep firing.
pub struct TriggerDispatcher {
    registry: RwLock<Arc<ActionRegistry>>,
    triggers: RwLock<Arc<Triggers>>,
    services: ActionServices,
    observer: RwLock<Option<Arc<dyn crate::TriggerObserver>>>,
    /// The engine a **workflow** body is run by (§10.3), installed by whoever
    /// built one. `None` in a process that has none, where a workflow trigger
    /// refuses by name rather than doing nothing.
    ///
    /// An `RwLock` for the reason the registry is one: the engine is started
    /// after the dispatcher exists (the dispatcher is what it is installed
    /// *on*), so it arrives on a handle that is already shared.
    engine: RwLock<Option<Arc<dyn crate::WorkflowEngine>>>,
    /// The shared handle this dispatcher lives in, when it was shared through
    /// [`into_shared`](TriggerDispatcher::into_shared) — so an action it is
    /// running can hand *the* dispatcher on to something that keeps an `Arc`
    /// (`run_agent`'s agent, whose tools run triggers). Weak, because a
    /// dispatcher must not keep itself alive.
    this: std::sync::Weak<TriggerDispatcher>,
}

impl TriggerDispatcher {
    /// Share this dispatcher, remembering the handle so
    /// [`shared`](TriggerDispatcher::shared) can answer it. What a server does
    /// once its dispatcher is built; `Arc::new` works too, and leaves an action
    /// that wants the shared handle without one.
    pub fn into_shared(self) -> Arc<TriggerDispatcher> {
        Arc::new_cyclic(|this| TriggerDispatcher {
            this: this.clone(),
            ..self
        })
    }

    /// The shared handle this dispatcher lives in, if it was shared through
    /// [`into_shared`](TriggerDispatcher::into_shared).
    pub fn shared(&self) -> Option<Arc<TriggerDispatcher>> {
        self.this.upgrade()
    }

    /// A dispatcher over `registry`, with no triggers yet — a server calls
    /// [`reload`](TriggerDispatcher::reload) once the catalog is up.
    pub fn new(registry: Arc<ActionRegistry>) -> TriggerDispatcher {
        TriggerDispatcher {
            registry: RwLock::new(registry),
            triggers: RwLock::new(Arc::new(Triggers::empty())),
            services: ActionServices::default(),
            observer: RwLock::new(None),
            engine: RwLock::new(None),
            this: std::sync::Weak::new(),
        }
    }

    /// Supply the JavaScript engine (the server's one isolate, §7.3), which an
    /// `only_if` and most actions' configuration need.
    pub fn with_evaluator(mut self, evaluator: Arc<dyn JsEvaluator>) -> TriggerDispatcher {
        self.services.evaluator = Some(evaluator);
        self
    }

    /// Supply a guest-language adapter (§15's seam), registered under its own
    /// [`language`](CodeAdapter::language) — `"python"` for
    /// [`PythonRuntime`](https://docs.rs/sc-python).
    ///
    /// Installing one twice replaces it, which is what a process that rebuilds
    /// its services wants; there is nothing to collide with, because the name
    /// is the adapter's own and not something an admin typed.
    pub fn with_adapter(mut self, adapter: Arc<dyn CodeAdapter>) -> TriggerDispatcher {
        self.services
            .adapters
            .insert(adapter.language().to_owned(), adapter);
        self
    }

    /// Supply the mail transport (§18.2), which `send_email` needs.
    ///
    /// Optional in the same way the evaluator is: a process that installs no
    /// mailer runs every other action normally, and a trigger that sends mail
    /// fails there with a message saying so rather than at a half-written
    /// `Option` somewhere further in.
    ///
    /// Installed [withholding](sc_email::Withholding): what a checklist run
    /// sends goes to the run's outbox (TODO-checklists C4.1).
    pub fn with_mailer(mut self, mailer: Arc<dyn Mailer>) -> TriggerDispatcher {
        self.services.mailer = Some(sc_email::Withholding::wrap(mailer));
        self
    }

    /// The actions this dispatcher can run.
    ///
    /// A clone of the handle rather than a borrow, because the set is
    /// **swappable**: installing a module adds actions to a live server, and a
    /// borrow would hold the lock across whatever the caller does next.
    pub fn registry(&self) -> Arc<ActionRegistry> {
        match self.registry.read() {
            Ok(guard) => Arc::clone(&guard),
            // A poisoned lock means a panic while the set was being swapped.
            // The set itself is an `Arc` that was either replaced or not, so
            // the honest answer is the one that is in there.
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    /// The services an action run is given: the JavaScript engine, the mail
    /// transport and the guest-language adapters this process assembled, or
    /// none of them.
    ///
    /// Exposed for the **workflow engine** (§10.3), which builds an
    /// [`ActionContext`] of its own for every step it runs and must build it
    /// with what a trigger's own action would have got. An engine that assembled
    /// its own evaluator would be a second isolate, and one that assembled none
    /// would make `run_js_code` work as a trigger and fail as a step.
    pub fn services(&self) -> &ActionServices {
        &self.services
    }

    /// Replace the actions this dispatcher can run — what installing,
    /// configuring or removing a **module** does (TODO decision 5).
    ///
    /// The caller rebuilds the whole set (the built-ins plus every loaded
    /// module's actions) and swaps it in one act, rather than adding to the
    /// live one: a registry half way through a rebuild is a registry a firing
    /// trigger could read. Reloading the trigger set afterwards is the caller's
    /// job and is what turns a trigger that was broken ("unknown action
    /// `mqtt_publish`") back into a working one.
    pub fn set_registry(&self, registry: Arc<ActionRegistry>) -> Result<()> {
        let mut guard = self
            .registry
            .write()
            .map_err(|_| Error::msg("action registry lock poisoned"))?;
        *guard = registry;
        Ok(())
    }

    /// The live trigger set, including the ones that failed validation and why.
    pub fn triggers(&self) -> Result<Arc<Triggers>> {
        let guard = self
            .triggers
            .read()
            .map_err(|_| Error::msg("trigger set lock poisoned"))?;
        Ok(Arc::clone(&guard))
    }

    /// Replace the live trigger set.
    pub fn set_triggers(&self, triggers: Triggers) -> Result<()> {
        let mut guard = self
            .triggers
            .write()
            .map_err(|_| Error::msg("trigger set lock poisoned"))?;
        *guard = Arc::new(triggers);
        Ok(())
    }

    /// Install the observer notified whenever the live set is reloaded — the
    /// mount registry, so an application's exposed-trigger endpoints follow a
    /// change with no restart.
    ///
    /// Set once, at boot, by whoever holds both handles; a later call replaces
    /// it. Takes `&self` because the dispatcher is already shared behind an
    /// `Arc` by the time a server has anything to install.
    pub fn set_observer(&self, observer: Arc<dyn crate::TriggerObserver>) {
        if let Ok(mut guard) = self.observer.write() {
            *guard = Some(observer);
        }
    }

    /// Install the engine that runs a **workflow** body (§10.3) — what
    /// `WorkflowEngineTask` does when `serve` starts it.
    ///
    /// Takes `&self`, as [`set_observer`](TriggerDispatcher::set_observer) does
    /// and for the same reason: the engine is built after the dispatcher is
    /// already shared behind an `Arc`, because the engine holds the dispatcher.
    pub fn set_workflow_engine(&self, engine: Arc<dyn crate::WorkflowEngine>) {
        if let Ok(mut guard) = self.engine.write() {
            *guard = Some(engine);
        }
    }

    /// Let go of the workflow engine and the observer, both of which hold this
    /// dispatcher (or its catalog) back — what a test's `Catalog::teardown`
    /// reaches through [`TableEvents::teardown`].
    pub fn teardown(&self) {
        let engine = match self.engine.write() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        let observer = match self.observer.write() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop((engine, observer));
    }

    /// The workflow engine, if this process has one.
    pub fn workflow_engine(&self) -> Option<Arc<dyn crate::WorkflowEngine>> {
        match self.engine.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Load and validate every stored trigger into the live set — at boot, and
    /// after any change to `_fd_triggers`.
    ///
    /// Every writer of a trigger calls this afterwards, which is what makes it
    /// the place the [`TriggerObserver`](crate::TriggerObserver) is notified: an
    /// admin's save, a restore, and an agent's `save_trigger` all arrive here,
    /// and none of them has to remember to re-project anything.
    pub async fn reload(&self, catalog: &Catalog) -> Result<()> {
        self.reload_from_elsewhere(catalog).await?;
        // The other processes on this database load the set again too
        // (TODO-bus B2.1).
        catalog.announce(
            sc_catalog::sc_bus::topics::CATALOG,
            serde_json::json!({ "kind": "trigger" }),
        );
        Ok(())
    }

    /// [`reload`](TriggerDispatcher::reload), without telling the other
    /// processes: what a node does on hearing that another one changed the set.
    pub async fn reload_from_elsewhere(&self, catalog: &Catalog) -> Result<()> {
        let triggers = Triggers::load(catalog, &self.registry()).await?;
        self.set_triggers(triggers)?;
        self.notify(catalog);
        Ok(())
    }

    /// Tell the observer the set moved, reporting — never returning — a failed
    /// reaction.
    ///
    /// The trigger *is* saved by the time this runs, so an error here is a
    /// mounted application that keeps its previous projection, not a save that
    /// did not happen; failing the caller would report the opposite of what
    /// occurred. The app names the missing or changed trigger when it is next
    /// built or mounted.
    fn notify(&self, catalog: &Catalog) {
        let observer = match self.observer.read() {
            Ok(guard) => guard.clone(),
            Err(_) => return,
        };
        if let Some(observer) = observer
            && let Err(e) = observer.triggers_changed(catalog)
        {
            eprintln!(
                "feldspar: the trigger set changed, but an application could not be \
                 re-projected and keeps its previous mount: {}",
                sc_error::format_chain(&e)
            );
        }
    }

    /// Fire every trigger listening for `event`, in name order, and report what
    /// each of them did.
    ///
    /// Never fails as a whole: a trigger that cannot run contributes an `Err`
    /// outcome and the rest still run. The caller decides what to do with those —
    /// the emit path logs them, a test asserts on them.
    pub async fn dispatch(&self, catalog: &Catalog, event: &Event) -> Vec<TriggerRun> {
        self.dispatch_in(catalog, event, None).await
    }

    /// [`dispatch`](TriggerDispatcher::dispatch) **inside a transaction**: every
    /// row these triggers write joins `tx` (§10.3, decision 6).
    ///
    /// This is how a workflow step's atomicity survives a cascade. The step's
    /// write raised this event, and a trigger listening to it writes an audit
    /// row, a total, a notification — work that is part of the step, and must
    /// commit with the step or vanish with it. `None` is the ordinary case and
    /// is exactly [`dispatch`](TriggerDispatcher::dispatch).
    pub async fn dispatch_in(
        &self,
        catalog: &Catalog,
        event: &Event,
        tx: Option<&SharedTx>,
    ) -> Vec<TriggerRun> {
        // Cloned out of the lock: an action writes rows, which fire events, which
        // arrive back here — so nothing may be held across the await.
        let matched: Vec<Trigger> = match self.triggers() {
            Ok(triggers) => triggers.for_event(event).cloned().collect(),
            Err(e) => {
                return vec![TriggerRun {
                    trigger: String::new(),
                    outcome: Err(e),
                }];
            }
        };
        let mut runs = Vec::with_capacity(matched.len());
        for trigger in matched {
            let outcome = fire_trigger_in(self, catalog, &trigger, event, tx).await;
            runs.push(TriggerRun {
                trigger: trigger.name,
                outcome,
            });
        }
        runs
    }

    /// Fire `event` and **report** each trigger's failure rather than returning
    /// it — the fire-and-forget form every event that is not a request uses
    /// (login, startup, error, and the row layer's writes through
    /// [`emit`](TableEvents::emit)).
    ///
    /// The caller of a login is being logged in, and the caller of an error is
    /// already being told about a different failure; neither has any use for "and
    /// also your audit trigger is misconfigured", and neither should be made to
    /// fail for it. So the failure goes where a server-side failure goes, which
    /// is the log until §16's error log exists.
    ///
    /// **The `error` event is guarded against re-entrancy here**, and here only,
    /// so it cannot be bypassed by firing one another way: while this task is
    /// dispatching an error event, another error event on the same task is
    /// dropped. A misconfigured trigger must not become an infinite loop at the
    /// worst possible moment — which is precisely when an error event fires.
    pub async fn fire(&self, catalog: &Catalog, event: &Event) {
        self.fire_in(catalog, event, None).await;
    }

    /// [`fire`](TriggerDispatcher::fire) **inside a transaction** — see
    /// [`dispatch_in`](TriggerDispatcher::dispatch_in).
    pub async fn fire_in(&self, catalog: &Catalog, event: &Event, tx: Option<&SharedTx>) {
        self.fire_keyed(catalog, event, tx, None).await;
    }

    /// [`fire_in`](TriggerDispatcher::fire_in), with the primary key of the
    /// event's row — what a failure's `error` event names the row by
    /// ([`Event::trigger_failure`]). Only the row layer knows the key.
    async fn fire_keyed(
        &self,
        catalog: &Catalog,
        event: &Event,
        tx: Option<&SharedTx>,
        key: Option<Json>,
    ) {
        if event.kind != EventKind::Error {
            self.report(catalog, event, tx, key).await;
            return;
        }
        if HANDLING_ERROR.try_with(|()| ()).is_ok() {
            // Already inside an error event's dispatch on this task: the error
            // this one describes came from handling the last one.
            return;
        }
        HANDLING_ERROR
            .scope((), async { self.report(catalog, event, tx, None).await })
            .await;
    }

    /// [`dispatch`](TriggerDispatcher::dispatch), logging what failed — and
    /// raising each failure as an `error` event (§16), so an application can
    /// observe a trigger that failed where nobody was waiting for it: a mail
    /// that was never accepted is otherwise invisible to everything but stderr.
    ///
    /// Not for a failure *while handling* an error event, which is what the
    /// re-entrancy guard in [`fire_in`](TriggerDispatcher::fire_in) is for; it
    /// is skipped here rather than left for the guard to drop, so the rule
    /// reads where it applies. In `tx`, like the failed run: the alert's writes
    /// land where the event's did, and a transaction that holds the write lock
    /// is never waited on by a write outside it.
    async fn report(
        &self,
        catalog: &Catalog,
        event: &Event,
        tx: Option<&SharedTx>,
        key: Option<Json>,
    ) {
        for run in self.dispatch_in(catalog, event, tx).await {
            if let Err(e) = run.outcome {
                eprintln!(
                    "feldspar: trigger `{}` on the {} event: {}",
                    run.trigger,
                    event.kind,
                    sc_error::format_chain(&e)
                );
                if event.kind != EventKind::Error {
                    let failure = Event::trigger_failure(event, &run.trigger, &e, key.clone());
                    Box::pin(self.fire_in(catalog, &failure, tx)).await;
                }
            }
        }
    }

    /// Where `trigger` stands with running as system (TODO-type-hardening
    /// H8.10): off, a pending request, or approved by a person for its current
    /// configuration — which for a workflow includes the current definition's
    /// fingerprint, asked of the engine.
    pub async fn system_state(
        &self,
        catalog: &Catalog,
        trigger: &Trigger,
    ) -> Result<crate::SystemState> {
        if !trigger.runs_as_system() {
            return Ok(crate::SystemState::Off);
        }
        Ok(trigger.system_state(&self.configuration_hash(catalog, trigger).await?))
    }

    /// [`Trigger::configuration_hash`], with the workflow fingerprint the
    /// engine gives for a workflow body.
    pub async fn configuration_hash(&self, catalog: &Catalog, trigger: &Trigger) -> Result<String> {
        let fingerprint = match (&trigger.body, self.workflow_engine()) {
            (crate::TriggerBody::Workflow, Some(engine)) => {
                engine.fingerprint(catalog, trigger).await?
            }
            _ => None,
        };
        Ok(trigger.configuration_hash(fingerprint.as_deref()))
    }

    /// Run **one trigger by name**, with `payload` as the event's payload, and
    /// return what its action returned.
    ///
    /// This is the `none` event's whole story — a trigger with no intrinsic
    /// occurrence runs when something asks it to — and it is the same call the
    /// admin's "run this now" button and an application's exposed trigger
    /// endpoint make. Unlike [`fire`](TriggerDispatcher::fire), the failure is
    /// **returned**: someone asked, so someone is waiting for the answer.
    ///
    /// The event is built from the trigger's own kind, so what a directly-run
    /// trigger sees matches what it would see when it fired by itself, minus what
    /// only the occurrence can supply: run a table trigger this way and there is
    /// no row, which its `only_if` will say so about rather than guess.
    /// `Json::Null` comes back when an `only_if` declines.
    pub async fn run_trigger(
        &self,
        catalog: &Catalog,
        name: &str,
        payload: Json,
        caller: Authority<'_>,
    ) -> Result<Json> {
        self.run_trigger_in(catalog, name, payload, caller, None)
            .await
    }

    /// [`run_trigger`](TriggerDispatcher::run_trigger) **inside a transaction**:
    /// what the trigger writes joins `tx`.
    ///
    /// A code body inside a workflow step calls `trigger("name")`, and what that
    /// trigger writes is as much the step's work as what the body wrote itself —
    /// see [`dispatch_in`](TriggerDispatcher::dispatch_in).
    pub async fn run_trigger_in(
        &self,
        catalog: &Catalog,
        name: &str,
        payload: Json,
        caller: Authority<'_>,
        tx: Option<&SharedTx>,
    ) -> Result<Json> {
        let triggers = self.triggers()?;
        // `require` distinguishes "no such trigger" from "stored but not usable,
        // and here is why" — the second is the answer the asker needs.
        let trigger = triggers.require(name)?;
        // Disabled means disabled however it is asked. `require` resolves one
        // (that is how it stays fixable), so the check belongs here: an admin who
        // switched a trigger off and then pressed Run expects the switch to win.
        if !trigger.is_enabled() {
            return Err(Error::invalid(format!("trigger `{name}` is disabled")));
        }
        let mut event = Event::new(trigger.when.run_as(false)).payload(payload);
        if let Some(channel) = &trigger.channel {
            event = event.on(channel.clone());
        }
        event = match caller.principal() {
            Some(caller) => event.caused_by(caller),
            // The server's own authority: an event with no human cause.
            None => event.by_system(),
        };
        // Somebody is waiting, so a trigger the cascade bound refused anywhere
        // under this one fails the call rather than only being reported.
        let result = sc_catalog::cascade::surfacing_refusals(fire_trigger_in(
            self, catalog, trigger, &event, tx,
        ))
        .await?;
        Ok(result.unwrap_or(Json::Null))
    }

    /// Run an application's JavaScript or Python **custom query** (§13.4) on
    /// `action` (`run_js_code` / `run_python_code`), as
    /// [`run_code`](TriggerDispatcher::run_code) does — except whose authority
    /// its handles default to.
    ///
    /// A custom query answers an outside request, so its `db`, `fs`, `models`
    /// and `trigger(...)` act **as the caller** unless the body says
    /// `asAdmin()`: the table's role rules and ownership formula decide every
    /// row exactly as they would on the row API, and the endpoint an agent
    /// writes without thinking about authority is the narrow one.
    ///
    /// `timeout` is the query's own wall clock (its `timeout_ms`), handed to the
    /// action as a trigger's configured one is — bounded by the action the same
    /// way, and the engine's default when `None`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_query_code(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        code: &str,
        request: Attrs,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
        file_urls: Option<Arc<dyn crate::FileUrls>>,
        timeout: Option<std::time::Duration>,
    ) -> Result<Json> {
        self.run_code_as(
            catalog,
            action,
            name,
            code,
            request,
            caller,
            application,
            file_urls,
            None,
            timeout,
            true,
            true,
        )
        .await
    }

    /// Run a **code body that is not a trigger's** — a server-rendered page's
    /// entry, or a body run by hand — on `action` (`run_js_code` /
    /// `run_python_code`).
    ///
    /// The same action, with the same host surfaces, bounds and authority, that
    /// an exposed trigger's body would have: the event is a `none` event carrying
    /// the caller, and `name` stands where the trigger's name would — in the
    /// cascade chain and in an error message. What differs is scope: the body
    /// sees `request`'s names (`body`, `query`) and `user`, and no `payload`,
    /// and its `lib()` imports `application`'s code libraries over the
    /// instance's. A custom query runs through
    /// [`run_query_code`](TriggerDispatcher::run_query_code) instead.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_code(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        code: &str,
        request: Attrs,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
        file_urls: Option<Arc<dyn crate::FileUrls>>,
    ) -> Result<Json> {
        self.run_code_traced(
            catalog,
            action,
            name,
            code,
            request,
            caller,
            application,
            file_urls,
            None,
        )
        .await
    }

    /// [`run_code`](TriggerDispatcher::run_code), recording into `trace` the
    /// tables the body's `db` calls named and whether it wrote a row or ran a
    /// trigger — what a cache of its answer needs to know (`sc_app`'s render
    /// cache).
    #[allow(clippy::too_many_arguments)]
    pub async fn run_code_traced(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        code: &str,
        request: Attrs,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
        file_urls: Option<Arc<dyn crate::FileUrls>>,
        trace: Option<sc_expr::TraceSink>,
    ) -> Result<Json> {
        self.run_code_as(
            catalog,
            action,
            name,
            code,
            request,
            caller,
            application,
            file_urls,
            trace,
            None,
            false,
            true,
        )
        .await
    }

    /// Run an **agent tool's code body** (a library tool, a code tool, a
    /// composer button, `preload_code`) on `action`, as
    /// [`run_code`](TriggerDispatcher::run_code) does, except that it is **not a
    /// level of the cascade**: the chain it hands down is the caller's own.
    ///
    /// The agent run is already counted by the trigger that started it, and its
    /// tool calls are bounded by the run's step limit, so counting each call as
    /// well spent the cascade bound on something that is not a trigger firing
    /// (TODO T1). Whatever the body runs or writes is counted as usual.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_tool_code(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        code: &str,
        request: Attrs,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
    ) -> Result<Json> {
        self.run_code_as(
            catalog,
            action,
            name,
            code,
            request,
            caller,
            application,
            None,
            None,
            None,
            false,
            false,
        )
        .await
    }

    /// The one implementation of the three above: `timeout` is the body's wall
    /// clock when it states one, `as_caller` is whose authority
    /// the body's handles default to, and `counted` whether the body is a level
    /// of the cascade.
    #[allow(clippy::too_many_arguments)]
    async fn run_code_as(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        code: &str,
        request: Attrs,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
        file_urls: Option<Arc<dyn crate::FileUrls>>,
        trace: Option<sc_expr::TraceSink>,
        timeout: Option<std::time::Duration>,
        as_caller: bool,
        counted: bool,
    ) -> Result<Json> {
        let mut event = Event::new(EventKind::None);
        event = match caller.principal() {
            Some(caller) => event.caused_by(caller),
            // The server's own authority: an event with no human cause.
            None => event.by_system(),
        };
        let chain = if counted {
            event.firing(name)?
        } else {
            event.chain.clone()
        };
        let mut config: Attrs = [("code".to_owned(), Json::String(code.to_owned()))]
            .into_iter()
            .collect();
        if let Some(timeout) = timeout {
            // The same setting a trigger's body is configured with, so the action
            // bounds it exactly as it bounds theirs.
            let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
            config.insert("timeout_ms".to_owned(), Json::from(ms));
        }
        let registry = self.registry();
        let action = registry.require(action)?;
        let mut ctx = with_services(ActionContext::new(catalog, &event, &config, name), self)
            .with_chain(chain)
            .with_request(request)
            .with_application(application)
            .with_file_urls(file_urls)
            .as_caller(as_caller);
        if let Some(trace) = trace {
            ctx = ctx.with_trace(trace);
        }
        // Somebody is waiting for the body's answer, so a trigger the cascade
        // bound refused under it fails the call (`sc_catalog::cascade`).
        sc_catalog::cascade::surfacing_refusals(sc_catalog::with_origin(
            event.origin(),
            action.run(&mut ctx),
        ))
        .await
    }

    /// Run one trigger **as a test**: the admin pressed Test run, and what comes
    /// back is everything they need to read — the result or the failure, and
    /// what the body printed on its way to either.
    ///
    /// Three things make it a different call from
    /// [`run_trigger`](TriggerDispatcher::run_trigger) rather than an argument
    /// to it:
    ///
    /// - the **failure is a value**, not an `Err`. A test run that failed is a
    ///   test run that succeeded at its job, and the console lines that explain
    ///   the failure have to come back with it;
    /// - the **console is collected**, into a sink this call owns and empties;
    /// - a **row may be supplied**. An `insert`/`update`/`delete` trigger has no
    ///   occurrence of its own here, and a body that reads `row.title` against
    ///   nothing would fail for a reason that is about the test and not about
    ///   the trigger. The caller picks the row — a row is read through the row
    ///   layer, which is above this crate — and an `update` sees it as both
    ///   `row` and `old`, which is the shape of an update that changed nothing.
    ///
    /// The console reaches this trigger's own body and no further: a trigger
    /// this one runs logs where every other firing does.
    pub async fn test_run_trigger(
        &self,
        catalog: &Catalog,
        name: &str,
        payload: Json,
        row: Option<Json>,
        caller: Authority<'_>,
    ) -> TestRun {
        let console = sc_expr::console_sink();
        let result = self
            .test_run_inner(catalog, name, payload, row, caller, &console)
            .await;
        TestRun {
            result,
            console: sc_expr::take_console(&console),
        }
    }

    /// [`test_run_trigger`](TriggerDispatcher::test_run_trigger)'s fallible half,
    /// so the sink is read on both paths from one place.
    async fn test_run_inner(
        &self,
        catalog: &Catalog,
        name: &str,
        payload: Json,
        row: Option<Json>,
        caller: Authority<'_>,
        console: &ConsoleSink,
    ) -> Result<Json> {
        let triggers = self.triggers()?;
        let trigger = triggers.require(name)?;
        if !trigger.is_enabled() {
            return Err(Error::invalid(format!("trigger `{name}` is disabled")));
        }
        let with_row = row.is_some() && trigger.when.is_table_event();
        let mut event = Event::new(trigger.when.run_as(with_row)).payload(payload);
        if let Some(channel) = &trigger.channel {
            event = event.on(channel.clone());
        }
        if let Some(mut row) = row.filter(|_| trigger.when.is_table_event()) {
            // The row is the stored one; the action sees its secrets' plaintext,
            // as a real firing's would (TODO-imap M2).
            if let Some(table) = trigger
                .channel
                .as_deref()
                .and_then(|t| catalog.get(t).ok().flatten())
            {
                sc_catalog::secrets::reveal_json(catalog, &table, &mut row)?;
            }
            // `old` as well on an update, because a body that names it must not
            // find `undefined` where a real firing would have had a row.
            if event.kind == EventKind::Update {
                event = event.old_row(row.clone());
            }
            event = event.row(row);
        }
        event = match caller.principal() {
            Some(caller) => event.caused_by(caller),
            // The server's own authority: an event with no human cause.
            None => event.by_system(),
        };
        let result = fire_trigger_with(self, catalog, trigger, &event, None, Some(console)).await?;
        Ok(result.unwrap_or(Json::Null))
    }

    /// Run a **snippet**: a code body that belongs to no trigger, once, on
    /// `action` (`run_js_code`, `run_python_code`), with its console collected —
    /// the MCP `run_code` tool, which is what an admin wrote a throwaway trigger
    /// for before.
    ///
    /// The body runs inside **one transaction on the primary database**, which
    /// it shares with whatever its writes cascade into. A body that fails is
    /// rolled back, so a migration that stops half way leaves nothing half
    /// done; one that succeeds is committed, unless `rollback` asks for the
    /// trial run, in which case it is rolled back too. What a transaction
    /// cannot take back is not taken back: a `fetch`, a file write, an email a
    /// cascaded trigger sent, a row on another database or a module's table.
    ///
    /// `config` is the action's configuration (`code`, and `timeout_ms` if
    /// given). With an `application`, its `lib()` imports that application's
    /// code libraries over the instance's, as one of its queries does. The run
    /// is a level of the cascade, named `name`, bounded by `budget`. With `as_caller` its handles act as `caller` unless it
    /// says `asAdmin()`, as a custom query's do, rather than as the admin. The
    /// failure is a value, for the reason [`test_run_trigger`](TriggerDispatcher::test_run_trigger)'s is.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_snippet(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        config: &Attrs,
        payload: Json,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
        rollback: bool,
        budget: RunBudget,
        as_caller: bool,
    ) -> TestRun {
        let console = sc_expr::console_sink();
        let result = self
            .run_snippet_inner(
                catalog,
                action,
                name,
                config,
                payload,
                caller,
                application,
                rollback,
                budget,
                as_caller,
                &console,
            )
            .await;
        TestRun {
            result,
            console: sc_expr::take_console(&console),
        }
    }

    /// [`run_snippet`](TriggerDispatcher::run_snippet)'s fallible half.
    #[allow(clippy::too_many_arguments)]
    async fn run_snippet_inner(
        &self,
        catalog: &Catalog,
        action: &str,
        name: &str,
        config: &Attrs,
        payload: Json,
        caller: Authority<'_>,
        application: Option<uuid::Uuid>,
        rollback: bool,
        budget: RunBudget,
        as_caller: bool,
        console: &ConsoleSink,
    ) -> Result<Json> {
        let mut event = Event::new(EventKind::None).payload(payload);
        event = match caller.principal() {
            Some(caller) => event.caused_by(caller),
            // The server's own authority: an event with no human cause.
            None => event.by_system(),
        };
        let chain = event.firing(name)?;
        let registry = self.registry();
        let action = registry.require(action)?;
        let tx = SharedTx::begin_primary(catalog)?;
        let mut ctx = with_services(ActionContext::new(catalog, &event, config, name), self)
            .with_chain(chain)
            .with_transaction(tx.clone())
            .with_application(application)
            .with_budget(budget)
            .joining_reads()
            .as_caller(as_caller)
            .with_console(Arc::clone(console));
        let outcome = sc_catalog::cascade::surfacing_refusals(sc_catalog::with_origin(
            event.origin(),
            sc_catalog::changeset::scope_if(event.changeset.clone(), action.run(&mut ctx)),
        ))
        .await;
        drop(ctx);
        match (outcome, rollback) {
            (Ok(value), true) => {
                tx.rollback().await?;
                Ok(value)
            }
            (outcome, _) => tx.finish(outcome).await,
        }
    }
}

/// What a [`test_run_trigger`](TriggerDispatcher::test_run_trigger) came back
/// with: the outcome, and the transcript either way.
///
/// One value rather than a `Result` with the lines hidden in the error, because
/// the caller renders both halves the same way whichever half it got — and the
/// lines a *failing* body printed are the ones an admin is looking for.
pub struct TestRun {
    /// What the action returned, or why it did not run or did not finish.
    pub result: Result<Json>,
    /// What the body printed, in order, bounded by
    /// [`sc_expr::MAX_CONSOLE_LINES`].
    pub console: Vec<ConsoleLine>,
}

tokio::task_local! {
    /// Set for the duration of an error event's dispatch, so an error raised
    /// while handling one does not fire another (see
    /// [`fire`](TriggerDispatcher::fire)).
    ///
    /// A **task**-local rather than a flag on the dispatcher: the guard is about
    /// this error's own handling, and a shared flag would drop a genuinely
    /// unrelated error that happened to overlap with it. Two requests failing at
    /// once are two errors, and both deserve their event.
    static HANDLING_ERROR: ();
}

#[async_trait::async_trait]
impl TableEvents for TriggerDispatcher {
    /// Whether any enabled trigger listens for this write — the lookup that keeps
    /// the feature free for the writes that do not use it.
    fn observes(&self, table: &str, op: WriteOp) -> bool {
        match self.triggers() {
            Ok(triggers) => triggers
                .matching(event_kind(op), Some(table))
                .next()
                .is_some(),
            Err(_) => false,
        }
    }

    async fn emit(&self, catalog: &Catalog, write: TableWrite<'_>) -> Result<()> {
        // The write has happened, so a trigger that failed is reported rather
        // than returned — the same rule every non-request event follows.
        //
        // In the transaction the write was made in, when it was made in one: a
        // step's cascade is part of the step, and lands where the step lands
        // (§10.3, decision 6).
        let mut event = table_event(&write);
        reveal_secrets(catalog, write.table, &mut event);
        let key = row_key(write.table, &write.row);
        self.fire_keyed(catalog, &event, write.tx.as_ref(), key)
            .await;
        Ok(())
    }

    fn teardown(&self) {
        TriggerDispatcher::teardown(self);
    }
}

/// The event a committed write raises.
///
/// The caller travels with the write ([`Principal`](sc_catalog::Principal)),
/// which is where the role, the user and the **chain** come from: a write made by
/// a request carries an empty chain (depth 0), and one made by a trigger's action
/// carries what `Event::firing` handed that action.
fn table_event(write: &TableWrite<'_>) -> Event {
    let mut event = Event::new(event_kind(write.op))
        .on(write.table.name.clone())
        .row(write.row.clone());
    if let Some(old) = &write.old_row {
        event = event.old_row(old.clone());
    }
    match write.caller {
        Some(caller) => event.caused_by(caller),
        // A write at the server's own authority (an import, a restore, a
        // system job): its triggers have no human cause either.
        None => event
            .caller(Role::PUBLIC, None)
            .in_changeset(sc_catalog::changeset::current())
            .by_system(),
    }
}

/// The primary key of a written row, as a trigger failure's `error` event names
/// it: the value for a single-column key, an object of the key's columns for a
/// composite one, and `None` for a table with no key.
fn row_key(table: &sc_catalog::Table, row: &Json) -> Option<Json> {
    match table.primary_key.as_slice() {
        [] => None,
        [column] => row.get(column).cloned(),
        columns => Some(Json::Object(
            columns
                .iter()
                .map(|c| (c.clone(), row.get(c).cloned().unwrap_or(Json::Null)))
                .collect(),
        )),
    }
}

/// Reveal the secrets of an event's rows (TODO-imap M2).
///
/// A write carries its row as stored, secrets sealed; the event its triggers
/// see carries them revealed, because an event is what server-side code — a
/// template, a code body — reads a row through. A secret that cannot be opened
/// is left sealed and said in the log, rather than dropping the event.
fn reveal_secrets(catalog: &Catalog, table: &sc_catalog::Table, event: &mut Event) {
    for row in [event.row.as_mut(), event.old_row.as_mut()]
        .into_iter()
        .flatten()
    {
        if let Err(e) = sc_catalog::secrets::reveal_json(catalog, table, row) {
            eprintln!(
                "feldspar: a secret of `{}` could not be revealed to its triggers: {}",
                table.name,
                sc_error::format_chain(&e)
            );
        }
    }
}

/// The event kind a write op raises. The two enums are deliberately separate —
/// one is a fact about a statement, the other about what can be listened for —
/// and this is the single place they meet.
fn event_kind(op: WriteOp) -> EventKind {
    match op {
        WriteOp::Insert => EventKind::Insert,
        WriteOp::Update => EventKind::Update,
        WriteOp::Delete => EventKind::Delete,
    }
}

/// Run one trigger for one event: the depth check, the `only_if`, the action.
///
/// `Ok(None)` means the `only_if` did not select this row — a trigger that
/// deliberately did nothing, which is not a failure and must not read as one.
///
/// Takes **the dispatcher** rather than its registry and services separately,
/// because an action may need the dispatcher itself: `run_js_code`'s `trigger(…)`
/// runs another trigger, and what it must run is the one the admin configured,
/// through the same path every other event takes. Passing `&self` down is what
/// gives it that without an `Arc` cycle — the borrow is this stack frame, and the
/// recursion it allows (a body running a trigger whose action is a body) is
/// bounded where every other cascade is, by [`Event::firing`].
pub async fn fire_trigger(
    dispatcher: &TriggerDispatcher,
    catalog: &Catalog,
    trigger: &Trigger,
    event: &Event,
) -> Result<Option<Json>> {
    fire_trigger_in(dispatcher, catalog, trigger, event, None).await
}

/// [`fire_trigger`] **inside a transaction**: the action's row writes join `tx`
/// (§10.3, decision 6), and so do the writes of whatever they cascade into.
///
/// A **workflow** body is the one thing `tx` does not reach into: starting a run
/// writes a run row that has to survive whatever happens to the transaction that
/// started it, and its steps open transactions of their own, one per step. So a
/// workflow fired from inside a step is its own unit of durability, which is what
/// a run has always been.
pub async fn fire_trigger_in(
    dispatcher: &TriggerDispatcher,
    catalog: &Catalog,
    trigger: &Trigger,
    event: &Event,
    tx: Option<&SharedTx>,
) -> Result<Option<Json>> {
    fire_trigger_with(dispatcher, catalog, trigger, event, tx, None).await
}

/// [`fire_trigger_in`] **collecting what the action's code body prints**, for
/// the admin's Test run ([`TriggerDispatcher::test_run_trigger`]).
///
/// The one place the three arguments meet, so that a firing with a transcript
/// and one without are the same firing: everything below here — the depth
/// check, the `only_if`, the workflow branch — is written once.
pub async fn fire_trigger_with(
    dispatcher: &TriggerDispatcher,
    catalog: &Catalog,
    trigger: &Trigger,
    event: &Event,
    tx: Option<&SharedTx>,
    console: Option<&ConsoleSink>,
) -> Result<Option<Json>> {
    let services = &dispatcher.services;
    // The cascade bound, checked before anything else runs: past it, the trigger
    // does not fire and the error names the whole chain (§10.2). The refusal is
    // also recorded for the nearest caller that is waiting (`sc_catalog::cascade`),
    // because on a write's path this error is only reported, and the work that
    // was cut short would otherwise look like it succeeded.
    let chain = event.firing(&trigger.name).inspect_err(|e| {
        sc_catalog::cascade::record_refusal(e.message());
    })?;
    if !only_if_selects(catalog, services.evaluator.as_ref(), trigger, event).await? {
        return Ok(None);
    }
    // Which engine runs it is the body's question, and the only one dispatch
    // asks about it (§10.3): an action runs here and now, a workflow starts a
    // run that outlives this call.
    let (action, configuration) = match &trigger.body {
        crate::TriggerBody::Action {
            action,
            configuration,
        } => (action, configuration),
        crate::TriggerBody::Workflow => {
            let engine = dispatcher.workflow_engine().ok_or_else(|| {
                Error::config(format!(
                    "trigger `{}` is a workflow, but no workflow engine is \
                     available in this context",
                    trigger.name
                ))
            })?;
            let started = engine.start(catalog, trigger, event, chain).await?;
            return Ok(Some(started.to_json()));
        }
    };
    let registry = dispatcher.registry();
    let action = registry.require(action.trim())?;
    // Approved by a person to run as system, for this configuration
    // (TODO-type-hardening H8.10)? Then its own statements are the system's.
    let approved = dispatcher
        .system_state(catalog, trigger)
        .await?
        .approved()
        .cloned();
    let mut ctx = with_services(
        ActionContext::new(catalog, event, configuration, &trigger.name),
        dispatcher,
    )
    .with_chain(chain)
    .with_system_approval(approved);
    if let Some(tx) = tx {
        ctx = ctx.with_transaction(tx.clone());
    }
    if let Some(console) = console {
        ctx = ctx.with_console(Arc::clone(console));
    }
    // The action runs inside the event's origin (TODO-payments P1.3, P1.5), so
    // a caller context it builds — a code body's `asUser()` write, a row it
    // inserts — carries the application and the guest session of the request
    // that raised the event, whichever task the event is being handled on.
    // And in the event's changeset, so whatever the action writes joins the
    // action that raised the event (§14.12), however it builds its caller.
    sc_catalog::with_origin(
        event.origin(),
        sc_catalog::changeset::scope_if(event.changeset.clone(), action.run(&mut ctx)),
    )
    .await
    .map(Some)
}

/// What every action run is handed by the dispatcher running it: the
/// dispatcher itself, and its services.
fn with_services<'a>(
    ctx: ActionContext<'a>,
    dispatcher: &'a TriggerDispatcher,
) -> ActionContext<'a> {
    let services = &dispatcher.services;
    let mut ctx = ctx.with_triggers(dispatcher);
    if let Some(evaluator) = &services.evaluator {
        ctx = ctx.with_evaluator(evaluator);
    }
    if let Some(mailer) = &services.mailer {
        ctx = ctx.with_mailer(mailer);
    }
    ctx.with_adapters(&services.adapters)
}

/// Whether the trigger's `only_if` selects this event's row. No formula is
/// "always".
///
/// Always **reified**: there is no statement for a translation to ride in on —
/// the row is in hand, already written. The formula ranges over the event's table
/// (decision 7's bare scope), with the event's `row`/`old`/`user` ambient, and
/// every Ⱶ-path or Ↄ-relation it reads resolved by the same `prefetch_bindings`
/// an ownership check and an action's `where` use.
///
/// An evaluator error propagates: the trigger does not run. "Could not decide"
/// is not "yes", and a trigger that fired on a broken predicate would be a write
/// nobody asked for.
async fn only_if_selects(
    catalog: &Catalog,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    trigger: &Trigger,
    event: &Event,
) -> Result<bool> {
    let Some(source) = trigger
        .only_if
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(true);
    };
    let named = |e: Error| Error::invalid(format!("trigger `{}`: `only if`: {e}", trigger.name));

    // A **stream** element is not a row of anything (§8), so its predicate
    // ranges over `EVENT_SCOPE` — an empty table — and reads the envelope
    // through `payload`. Nothing to require from the catalog, nothing to
    // prefetch, and the same two scopes validation accepted on save, so a
    // formula that saved cannot be unbound here.
    let table = match event.kind {
        EventKind::Stream => None,
        _ => Some(catalog.require(event.require_channel()?)?),
    };
    let formula = Formula::parse(source).map_err(named)?;
    let (shape, scope) = match &table {
        Some(table) => (
            trigger_shape(catalog, Some(&table.name))?,
            table.name.clone(),
        ),
        None => (
            crate::scope::action_shape(catalog, None)?,
            crate::scope::EVENT_SCOPE.to_owned(),
        ),
    };
    let analysis = formula.validate(&shape, &scope).map_err(named)?;

    // The event's objects, each field typed by its own column, so what the
    // predicate reads and what a prefetch correlates on agree with the database.
    let bindings = crate::scope::EventBindings::with_values(event, |ambient, field, json| {
        match ambient {
            // Neither the caller nor the payload is typed here: neither ever
            // correlates a prefetch (and the payload has no columns to be typed
            // against at all).
            Ambient::User
            | Ambient::Payload
            | Ambient::Context
            | Ambient::Session
            | Ambient::Request => value_from_json(json),
            Ambient::Row | Ambient::Old => typed_value(table.as_ref(), field, json),
        }
    });
    // The bare scope is the **affected row**: `status` is the row this event is
    // about, `row.status` the same thing spelled the other way (and `old.status`
    // what it replaced).
    let mut values: BTreeMap<String, Value> = bindings
        .ambient
        .get(&Ambient::Row)
        .cloned()
        .flatten()
        .unwrap_or_default();
    // A row-less event has no table to correlate a Ⱶ-path against, and the
    // shape it validated in has no fields for one to start from, so there is
    // nothing to fetch.
    if let Some(table) = &table {
        prefetch_bindings(catalog, table, &analysis, &shape, &mut values).await?;
    }

    let evaluator = evaluator.ok_or_else(|| {
        Error::config(format!(
            "trigger `{}` has an `only if` formula but no JavaScript engine \
             is available in this context",
            trigger.name
        ))
    })?;
    let call = bindings.call(&formula, operation(event.kind), &values);
    evaluator.eval(call).await.map_err(named)
}

/// The operation an event's flags would fold to. An `only_if` may not name them
/// (validation refuses it — the trigger's own event *is* the operation), so this
/// only ever matters for honesty at the call.
fn operation(kind: EventKind) -> Operation {
    match kind {
        EventKind::Insert => Operation::Insert,
        EventKind::Update => Operation::Update,
        EventKind::Delete => Operation::Delete,
        _ => Operation::Read,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_catalog::Principal;
    use serde_json::json;

    /// A `TableWrite` needs a `Table`, and a `Table` needs no database to be
    /// built from a physical description — which is what lets the event-shaping
    /// half of dispatch be tested here rather than only through the router.
    fn table(name: &str) -> sc_catalog::Table {
        sc_catalog::Table::from_physical(
            sc_catalog::DbId::primary(),
            &sc_db::PhysicalTable {
                name: name.to_owned(),
                schema: None,
                columns: vec![sc_db::Column {
                    name: "id".into(),
                    sql_type: "int8".into(),
                    nullable: false,
                    generated: None,
                }],
                primary_key: vec!["id".into()],
                foreign_keys: Vec::new(),
                constraints: Vec::new(),
            },
        )
    }

    #[test]
    fn a_write_becomes_the_event_its_caller_describes() {
        let books = table("books");
        let caller = Principal::recorded(Role::ADMIN, Some(json!({ "email": "a@b.c" })))
            .chained(vec!["audit".into()]);
        let event = table_event(&TableWrite {
            table: &books,
            op: WriteOp::Update,
            row: json!({ "id": 1, "title": "now" }),
            old_row: Some(json!({ "id": 1, "title": "was" })),
            caller: Some(&caller),
            tx: None,
        });
        assert_eq!(event.kind, EventKind::Update);
        assert_eq!(event.channel.as_deref(), Some("books"));
        assert_eq!(event.old_row.as_ref().unwrap()["title"], json!("was"));
        assert_eq!(event.role, Role::ADMIN);
        assert_eq!(event.user.as_ref().unwrap()["email"], json!("a@b.c"));
        // The chain travels with the caller, which is what bounds a cascade: this
        // event is already one deep.
        assert_eq!(event.depth(), 1);

        // A write with no caller is anonymous and at depth 0 — an insert's `old`
        // is absent, not null.
        let event = table_event(&TableWrite {
            table: &books,
            op: WriteOp::Insert,
            row: json!({ "id": 2 }),
            old_row: None,
            caller: None,
            tx: None,
        });
        assert_eq!(event.kind, EventKind::Insert);
        assert_eq!(event.role, Role::PUBLIC);
        assert!(event.old_row.is_none());
        assert_eq!(event.depth(), 0);
    }

    #[test]
    fn nothing_is_observed_until_a_trigger_says_so() {
        let dispatcher = TriggerDispatcher::new(Arc::new(ActionRegistry::new()));
        assert!(!dispatcher.observes("books", WriteOp::Insert));

        let mut off = Trigger::new("off", EventKind::Delete, "insert_row").on("books");
        off.set_enabled(false);
        dispatcher
            .set_triggers(Triggers::of(vec![
                Trigger::new("audit", EventKind::Insert, "insert_row").on("books"),
                off,
            ]))
            .unwrap();

        assert!(dispatcher.observes("books", WriteOp::Insert));
        // The wrong table, the wrong operation, and a disabled trigger each mean
        // the write pays nothing: no pre-image fetch, no dispatch.
        assert!(!dispatcher.observes("authors", WriteOp::Insert));
        assert!(!dispatcher.observes("books", WriteOp::Update));
        assert!(!dispatcher.observes("books", WriteOp::Delete));
    }

    #[test]
    fn an_insert_or_update_trigger_observes_both_writes_but_not_a_delete() {
        let dispatcher = TriggerDispatcher::new(Arc::new(ActionRegistry::new()));
        let geocode = Trigger::new("geocode", EventKind::InsertOrUpdate, "insert_row").on("places");
        dispatcher
            .set_triggers(Triggers::of(vec![geocode]))
            .unwrap();
        assert!(dispatcher.observes("places", WriteOp::Insert));
        assert!(dispatcher.observes("places", WriteOp::Update));
        assert!(!dispatcher.observes("places", WriteOp::Delete));
        assert!(!dispatcher.observes("books", WriteOp::Insert));
    }
}
