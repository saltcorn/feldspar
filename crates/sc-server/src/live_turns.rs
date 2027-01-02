//! Agent turns that outlive their client, and following them from anywhere
//! (TODO-bus B5.5).
//!
//! A chat turn runs in a task of its own, and its events go through a
//! [`LiveTurn`]: kept for the turn's life (the replay a client that rejoins is
//! sent first), handed to every connection that follows it, and — when another
//! server has somebody following it — pushed through the live outbox on
//! `chat:{run}`. A stop is a signal to the task, so it can come from any of the
//! followers, or from another server on `chatctl:{run}`.
//!
//! Whether a turn stops when its client goes is the client's choice: by
//! default it does (the rule the admin chat and the application agents have
//! always had), and a client that asks for `keep_running` leaves it running,
//! to be rejoined.
//!
//! **Another server's turn.** The server running a turn listens to
//! `chatctl:{run}` while it runs; that is how another server knows the turn is
//! live ([`LiveOutbox::wanted`]), and where it sends a stop. A follower there
//! listens to `chat:{run}` and is handed what arrives from the moment it
//! joined; what came before is on the run's row, which every step writes. A
//! follower whose turn's server is no longer heard from stops following and
//! reads the run's row instead.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use sc_catalog::sc_bus::{Listening, LiveOutbox, OutboxHandler, Relayed};
use serde_json::{Value as Json, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use uuid::Uuid;

/// The outbox kind of a turn's events.
const CHAT: &str = "chat";
/// The outbox kind of a stop sent to the server running a turn.
const CHATCTL: &str = "chatctl";

/// How many of a turn's events are kept for a client that rejoins; past it
/// the oldest deltas go, and the rejoiner is told to read the row for them.
const REPLAY_CAP: usize = 4096;

fn chat_topic(run: Uuid) -> String {
    format!("{CHAT}:{run}")
}

fn ctl_topic(run: Uuid) -> String {
    format!("{CHATCTL}:{run}")
}

fn topic_run(topic: &str) -> Option<(&str, Uuid)> {
    let (kind, run) = topic.split_once(':')?;
    Some((kind, Uuid::parse_str(run).ok()?))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Every turn running on this server, and the followers of turns running on
/// others. Cheap to clone: the clones share it.
#[derive(Clone, Default)]
pub(crate) struct LiveTurns {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    turns: Mutex<HashMap<Uuid, Arc<LiveTurn>>>,
    /// Followers here of turns running elsewhere, by run.
    remote: Mutex<HashMap<Uuid, Vec<UnboundedSender<Json>>>>,
    /// The outbox registered with, if any.
    outbox: Mutex<Option<Arc<LiveOutbox>>>,
}

/// How a turn is told to stop: held by the task driving it and by whatever
/// may stop it.
#[derive(Clone)]
pub(crate) struct Stop(Arc<watch::Sender<bool>>);

impl Default for Stop {
    fn default() -> Stop {
        Stop(Arc::new(watch::channel(false).0))
    }
}

impl Stop {
    /// Ask the turn to stop.
    pub(crate) fn stop(&self) {
        self.0.send_replace(true);
    }

    /// Resolves when the turn has been asked to stop.
    pub(crate) async fn requested(&self) {
        let mut seen = self.0.subscribe();
        // The sender lives as long as `self`, so this only ends on a stop.
        let _ = seen.wait_for(|stopped| *stopped).await;
    }
}

/// One running turn's events.
pub(crate) struct LiveTurn {
    run: Uuid,
    state: Mutex<TurnState>,
    stop: Stop,
    outbox: Option<Arc<LiveOutbox>>,
    _listening: Option<Listening>,
}

#[derive(Default)]
struct TurnState {
    sent: Vec<Json>,
    /// Whether the replay lost its oldest events.
    trimmed: bool,
    followers: Vec<UnboundedSender<Json>>,
}

/// A follower of a turn running on another server.
pub(crate) struct RemoteFollow {
    turns: LiveTurns,
    run: Uuid,
    outbox: Arc<LiveOutbox>,
    /// The events, from when it joined.
    pub events: UnboundedReceiver<Json>,
    _listening: Listening,
}

impl LiveTurns {
    /// Register with `outbox` if it is not the one registered with already.
    fn outbox_for(&self, outbox: Option<Arc<LiveOutbox>>) -> Option<Arc<LiveOutbox>> {
        let outbox = outbox?;
        let mut current = lock(&self.inner.outbox);
        if !current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &outbox)) {
            let handler: Weak<dyn OutboxHandler> = Arc::downgrade(&self.inner) as _;
            outbox.register(CHAT, handler.clone());
            outbox.register(CHATCTL, handler);
            *current = Some(Arc::clone(&outbox));
        }
        Some(outbox)
    }

    /// A turn of `run` begins here, stopped through `stop`, its events going
    /// first to `first` (the client that started it).
    pub(crate) fn begin(
        &self,
        run: Uuid,
        outbox: Option<Arc<LiveOutbox>>,
        stop: Stop,
        first: UnboundedSender<Json>,
    ) -> Arc<LiveTurn> {
        let outbox = self.outbox_for(outbox);
        let turn = Arc::new(LiveTurn {
            run,
            state: Mutex::new(TurnState {
                followers: vec![first],
                ..TurnState::default()
            }),
            stop,
            _listening: outbox.as_ref().map(|o| o.listen(&ctl_topic(run))),
            outbox,
        });
        lock(&self.inner.turns).insert(run, Arc::clone(&turn));
        turn
    }

    /// The turn of `run` has ended.
    pub(crate) fn end(&self, turn: &Arc<LiveTurn>) {
        let mut turns = lock(&self.inner.turns);
        if turns.get(&turn.run).is_some_and(|t| Arc::ptr_eq(t, turn)) {
            turns.remove(&turn.run);
        }
    }

    /// The turn of `run`, if it is running on this server.
    pub(crate) fn local(&self, run: Uuid) -> Option<Arc<LiveTurn>> {
        lock(&self.inner.turns).get(&run).cloned()
    }

    /// Follow the turn of `run` on another server, if one is running it.
    #[allow(
        clippy::disallowed_methods,
        reason = "unbounded: a turn's events are sent from the synchronous run observer, and the turn's step and token limits bound them"
    )]
    pub(crate) fn remote(
        &self,
        run: Uuid,
        outbox: Option<Arc<LiveOutbox>>,
    ) -> Option<RemoteFollow> {
        let outbox = self.outbox_for(outbox)?;
        if !outbox.wanted(&ctl_topic(run)) {
            return None;
        }
        let (tx, events) = unbounded_channel();
        lock(&self.inner.remote).entry(run).or_default().push(tx);
        Some(RemoteFollow {
            turns: self.clone(),
            run,
            _listening: outbox.listen(&chat_topic(run)),
            outbox,
            events,
        })
    }
}

impl LiveTurn {
    /// One event of the turn: to every follower, the replay, and the other
    /// servers following it.
    pub(crate) fn send(&self, event: Json) {
        let mut state = lock(&self.state);
        state.followers.retain(|f| f.send(event.clone()).is_ok());
        if state.sent.len() >= REPLAY_CAP {
            state.sent.remove(0);
            state.trimmed = true;
        }
        state.sent.push(event.clone());
        drop(state);
        if let Some(outbox) = &self.outbox {
            outbox.push(&chat_topic(self.run), &event);
        }
    }

    /// The turn's events so far, then each as it comes.
    #[allow(
        clippy::disallowed_methods,
        reason = "unbounded: a turn's events are sent from the synchronous run observer, and the turn's step and token limits bound them"
    )]
    pub(crate) fn follow(&self) -> UnboundedReceiver<Json> {
        let (tx, rx) = unbounded_channel();
        let mut state = lock(&self.state);
        if state.trimmed {
            let _ = tx.send(json!({ "type": "replay_trimmed" }));
        }
        for event in &state.sent {
            let _ = tx.send(event.clone());
        }
        state.followers.push(tx);
        rx
    }

    /// How to stop it.
    pub(crate) fn stopper(&self) -> &Stop {
        &self.stop
    }
}

impl RemoteFollow {
    /// Ask the server running the turn to stop it.
    pub(crate) fn stop(&self) {
        self.outbox
            .push_anyway(&ctl_topic(self.run), &json!({ "stop": true }));
    }

    /// Whether the server running the turn is still heard from.
    pub(crate) fn live(&self) -> bool {
        self.outbox.wanted(&ctl_topic(self.run))
    }
}

impl Drop for RemoteFollow {
    fn drop(&mut self) {
        let mut remote = lock(&self.turns.inner.remote);
        if let Some(followers) = remote.get_mut(&self.run) {
            followers.retain(|f| !f.is_closed());
            if followers.is_empty() {
                remote.remove(&self.run);
            }
        }
    }
}

impl OutboxHandler for Inner {
    fn relayed(&self, element: &Relayed) {
        match topic_run(&element.topic) {
            Some((CHAT, run)) => {
                if let Some(followers) = lock(&self.remote).get_mut(&run) {
                    followers.retain(|f| f.send(element.payload.clone()).is_ok());
                }
            }
            Some((CHATCTL, run)) if element.payload["stop"] == Json::Bool(true) => {
                if let Some(turn) = lock(&self.turns).get(&run) {
                    turn.stop.stop();
                }
            }
            _ => {}
        }
    }

    fn lost(&self, topic: Option<&str>) {
        let notice = json!({
            "type": "error",
            "message": "some of the agent's output did not arrive; the conversation's history has all of it",
        });
        let mut remote = lock(&self.remote);
        match topic.and_then(topic_run) {
            Some((CHAT, run)) => {
                if let Some(followers) = remote.get_mut(&run) {
                    followers.retain(|f| f.send(notice.clone()).is_ok());
                }
            }
            Some(_) => {}
            None => {
                for followers in remote.values_mut() {
                    followers.retain(|f| f.send(notice.clone()).is_ok());
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "test code")]
mod tests {
    use super::*;

    #[test]
    fn a_rejoiner_is_handed_the_turn_so_far_then_what_follows() {
        let turns = LiveTurns::default();
        let run = Uuid::from_u128(1);
        let (first, mut starter) = unbounded_channel();
        let stop = Stop::default();
        let turn = turns.begin(run, None, stop.clone(), first);
        turn.send(json!({ "type": "text", "delta": "a" }));
        let mut late = turn.follow();
        turn.send(json!({ "type": "text", "delta": "b" }));
        assert_eq!(starter.try_recv().unwrap()["delta"], "a");
        assert_eq!(late.try_recv().unwrap()["delta"], "a");
        assert_eq!(late.try_recv().unwrap()["delta"], "b");
        assert!(turns.local(run).is_some());
        turns.local(run).unwrap().stopper().stop();
        assert!(*stop.0.borrow());
        turns.end(&turn);
        assert!(turns.local(run).is_none());
    }

    #[test]
    fn a_topic_names_its_run() {
        let run = Uuid::from_u128(9);
        assert_eq!(topic_run(&chat_topic(run)), Some((CHAT, run)));
        assert_eq!(topic_run(&ctl_topic(run)), Some((CHATCTL, run)));
        assert_eq!(topic_run("chat:nope"), None);
    }
}
