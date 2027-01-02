//! Pushes between nodes (TODO-bus B5.2): a `table_changes` element and an
//! element published to an internal stream reach the subscribers on every
//! node, not only the node where the write or the publish happened.
//!
//! The hub is the [`OutboxHandler`] of two kinds of outbox topic:
//!
//! - `changes:{op}:{table}` — a committed write, as the `{op, key, row, old}`
//!   the hub hands its own `table_changes` streams. A node listens to it while
//!   one of its subscriptions is attached to a `table_changes` stream on that
//!   table carrying that op, and the writing node observes the `(table, op)`
//!   while any node listens — so a write nobody anywhere is subscribed to still
//!   costs nothing.
//! - `publish:{stream}` — a value published to an internal stream (the
//!   `publish` action, `live.publish`, a page's publish), with its topic and
//!   source. A node listens to it while it has a subscriber on the stream.
//!
//! The receiving node hands the element to its own running stream
//! ([`RunningStream::publish_relayed`]), so its own fan-out decides who is sent
//! what — ownership, filters, `insert`/`enter`/`leave` against the old image,
//! the echo rule by connection tag (a tag is a random id, unique across
//! nodes) — exactly as for a local element. A relayed element is **not**
//! handed to the stream's triggers: they fired on the node where it started.
//!
//! A third kind, `presence:{stream}:{topic}`, carries each node's own members
//! of a presence room (B5.4): see [`crate::presence`]. A tick every
//! [`PRESENCE_TICK`] pushes the rooms whose members changed, every room again
//! each heartbeat, and drops the lists of nodes not heard from.
//!
//! When the outbox says elements may have been lost, the fan-outs of the
//! streams concerned tell each of their subscriptions it lagged, which is what
//! a subscriber that falls behind is told.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use sc_catalog::WriteOp;
use sc_catalog::sc_bus::{Listening, LiveOutbox, OutboxHandler, Relayed};
use sc_stream::{ChangeSettings, Element, RunningStream, StreamId, TABLE_CHANGES};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{Command, LiveHub, lock};
use crate::presence::RoomKey;

/// The outbox kind of a committed write.
pub(crate) const CHANGES: &str = "changes";
/// The outbox kind of a value published to an internal stream.
pub(crate) const PUBLISH: &str = "publish";
/// The outbox kind of a node's members of a presence room.
pub(crate) const PRESENCE: &str = "presence";

/// How often member changes are pushed: they are batched to this.
pub(crate) const PRESENCE_TICK: Duration = Duration::from_millis(250);

fn presence_topic(room: &RoomKey) -> String {
    format!(
        "{PRESENCE}:{}:{}",
        room.0,
        serde_json::to_string(&room.1).unwrap_or_else(|_| "null".to_owned())
    )
}

fn parse_presence_topic(topic: &str) -> Option<RoomKey> {
    let rest = topic.strip_prefix(PRESENCE)?.strip_prefix(':')?;
    let (stream, key) = rest.split_once(':')?;
    let stream = Uuid::parse_str(stream).ok()?;
    let key: Option<String> = serde_json::from_str(key).ok()?;
    Some((StreamId(stream), key))
}

fn change_topic(op: WriteOp, table: &str) -> String {
    format!("{CHANGES}:{}:{table}", op.as_str())
}

fn publish_topic(stream: StreamId) -> String {
    format!("{PUBLISH}:{stream}")
}

fn parse_op(op: &str) -> Option<WriteOp> {
    match op {
        "insert" => Some(WriteOp::Insert),
        "update" => Some(WriteOp::Update),
        "delete" => Some(WriteOp::Delete),
        _ => None,
    }
}

/// `changes:{op}:{table}` read back.
fn parse_change_topic(topic: &str) -> Option<(WriteOp, &str)> {
    let rest = topic.strip_prefix(CHANGES)?.strip_prefix(':')?;
    let (op, table) = rest.split_once(':')?;
    Some((parse_op(op)?, table))
}

/// `publish:{stream}` read back.
fn parse_publish_topic(topic: &str) -> Option<StreamId> {
    let rest = topic.strip_prefix(PUBLISH)?.strip_prefix(':')?;
    Uuid::parse_str(rest).ok().map(StreamId)
}

/// The relay's part of the hub.
#[derive(Default)]
pub(crate) struct Relay {
    outbox: Option<Arc<LiveOutbox>>,
    /// The outbox topics this node listens to, by topic.
    listening: HashMap<String, Listening>,
    /// The presence rooms listened to, and whether another node wanted each
    /// at the last tick: one that starts to is pushed the list at once.
    presence: HashMap<RoomKey, (Listening, bool)>,
    /// The presence tick, while there is an outbox.
    tick: Option<tokio::task::AbortHandle>,
    /// Streams an admin's Observe screen has open here, with how many
    /// ([`LiveHub::observe`]): listened to as a subscription's are.
    pub(crate) observed: HashMap<StreamId, usize>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(tick) = self.tick.take() {
            tick.abort();
        }
    }
}

impl LiveHub {
    /// Hand the hub this node's outbox, so what is written and published here
    /// reaches the subscribers on the other nodes, and theirs reach these
    /// (TODO-bus B5.2). Once, at boot; without one the hub is a single
    /// server's.
    pub fn set_outbox(self: &Arc<Self>, outbox: Option<Arc<LiveOutbox>>) {
        if let Some(outbox) = &outbox {
            let me: Arc<dyn OutboxHandler> = self.clone();
            outbox.register(CHANGES, Arc::downgrade(&me));
            outbox.register(PUBLISH, Arc::downgrade(&me));
            outbox.register(PRESENCE, Arc::downgrade(&me));
        }
        // Document rooms relay their edits on it too (B5.3).
        self.docs.set_outbox(outbox.clone());
        {
            let mut relay = lock(&self.relay);
            relay.listening.clear();
            relay.presence.clear();
            if let Some(tick) = relay.tick.take() {
                tick.abort();
            }
            if outbox.is_some()
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                relay.tick = Some(handle.spawn(presence_loop(self.me.clone())).abort_handle());
            }
            relay.outbox = outbox;
        }
        self.sync_listens();
    }

    /// One presence tick: listen to the rooms this node has members in, push
    /// the lists that changed (all of them when `heartbeat`), and drop the
    /// lists of nodes not heard from.
    fn presence_tick(&self, heartbeat: bool) {
        let Some(outbox) = self.outbox() else {
            return;
        };
        let (local, dirty) = {
            let mut rooms = lock(&self.rooms);
            rooms.expire(outbox.settings().node_ttl, None);
            if heartbeat {
                rooms.mark_dirty(None);
            }
            (rooms.local_rooms(), rooms.take_dirty())
        };
        let mut push: BTreeSet<RoomKey> = dirty.into_iter().collect();
        {
            let mut relay = lock(&self.relay);
            relay.presence.retain(|room, _| local.contains(room));
            for room in local {
                let topic = presence_topic(&room);
                let wanted = outbox.wanted(&topic);
                match relay.presence.get_mut(&room) {
                    Some((_, was)) => {
                        // A node that just opened the room is sent the list.
                        if wanted && !*was {
                            push.insert(room.clone());
                        }
                        *was = wanted;
                    }
                    None => {
                        let guard = outbox.listen(&topic);
                        relay.presence.insert(room.clone(), (guard, wanted));
                        push.insert(room);
                    }
                }
            }
        }
        if push.is_empty() {
            return;
        }
        let lists: Vec<(RoomKey, Vec<Json>)> = {
            let rooms = lock(&self.rooms);
            push.into_iter()
                .map(|room| {
                    let members = rooms.own_members(&room);
                    (room, members)
                })
                .collect()
        };
        // A room emptied here is pushed once more, empty, so the others drop
        // its members now rather than after the time-to-live.
        for (room, members) in lists {
            outbox.push(&presence_topic(&room), &json!({ "members": members }));
        }
    }

    /// The outbox, when this node has one.
    pub fn outbox(&self) -> Option<Arc<LiveOutbox>> {
        lock(&self.relay).outbox.clone()
    }

    /// Listen to exactly the outbox topics this node's subscriptions need:
    /// what a subscription attaching or leaving calls, outside the hub's other
    /// locks.
    pub(crate) fn sync_listens(&self) {
        let Some(outbox) = self.outbox() else {
            return;
        };
        let mut wanted: BTreeSet<String> = BTreeSet::new();
        for (table, entries) in lock(&self.changes).iter() {
            for entry in entries {
                for op in &entry.ops {
                    wanted.insert(change_topic(*op, table));
                }
            }
        }
        {
            let fanouts = lock(&self.fanouts);
            for (id, fanout) in &fanouts.current {
                if fanouts.subscribers.get(id).copied().unwrap_or(0) > 0
                    && fanout
                        .running
                        .provider()
                        .is_some_and(|p| p.accepts_publish())
                {
                    wanted.insert(publish_topic(*id));
                }
            }
        }
        let mut relay = lock(&self.relay);
        wanted.extend(relay.observed.keys().map(|id| publish_topic(*id)));
        relay.listening.retain(|topic, _| wanted.contains(topic));
        for topic in wanted {
            if let std::collections::hash_map::Entry::Vacant(slot) = relay.listening.entry(topic) {
                let guard = outbox.listen(slot.key());
                slot.insert(guard);
            }
        }
    }

    /// Whether another node has a subscriber to a `table_changes` stream that
    /// carries `op` on `table`: the remote half of
    /// [`observes_changes`](LiveHub::observes_changes).
    pub(crate) fn changes_wanted_elsewhere(&self, table: &str, op: WriteOp) -> bool {
        self.outbox()
            .is_some_and(|outbox| outbox.wanted(&change_topic(op, table)))
    }

    /// Every running `table_changes` stream here that carries `op` on
    /// `table`, subscribed to here or not: what a write another node wants is
    /// handed to, so the stream's triggers fire on the writing node.
    pub(crate) fn writer_streams(&self, table: &str, op: WriteOp) -> Vec<Arc<RunningStream>> {
        let mut streams = self.change_streams(table, op);
        let Some(supervisor) = self.supervisor() else {
            return streams;
        };
        for running in supervisor.streams() {
            if running.provider_name() != TABLE_CHANGES
                || streams.iter().any(|known| known.id() == running.id())
            {
                continue;
            }
            if ChangeSettings::from_config(&running.configuration())
                .is_ok_and(|settings| settings.table == table && settings.ops.contains(&op))
            {
                streams.push(running);
            }
        }
        streams
    }

    /// Push a committed write to the nodes listening to it.
    pub(crate) fn relay_change(&self, table: &str, op: WriteOp, change: &Json) {
        if let Some(outbox) = self.outbox() {
            outbox.push(&change_topic(op, table), change);
        }
    }

    /// Push a value just published to `running` here to the nodes with a
    /// subscriber on it.
    pub(crate) fn relay_publish(
        &self,
        running: &RunningStream,
        topic: Option<&str>,
        value: &Json,
        source: Option<&Json>,
    ) {
        if let Some(outbox) = self.outbox() {
            outbox.push(
                &publish_topic(running.id()),
                &json!({ "topic": topic, "value": value, "source": source }),
            );
        }
    }

    /// Tell every subscription of the fan-out of `stream` that it lagged.
    fn lag_stream(&self, stream: StreamId) {
        if let Some(fanout) = lock(&self.fanouts).current.get(&stream) {
            let _ = fanout.commands.send(Command::Lost);
        }
    }
}

/// The presence tick, until the hub goes.
async fn presence_loop(hub: Weak<LiveHub>) {
    let mut ticks = tokio::time::interval(PRESENCE_TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut beat = Instant::now();
    loop {
        ticks.tick().await;
        let Some(hub) = hub.upgrade() else {
            return;
        };
        let every = hub.outbox().map_or(Duration::from_secs(10), |outbox| {
            outbox.settings().heartbeat
        });
        let heartbeat = beat.elapsed() >= every;
        if heartbeat {
            beat = Instant::now();
        }
        hub.presence_tick(heartbeat);
    }
}

impl OutboxHandler for LiveHub {
    fn relayed(&self, element: &Relayed) {
        if let Some(room) = parse_presence_topic(&element.topic) {
            let mut rooms = lock(&self.rooms);
            if let Some(members) = element.payload["members"].as_array() {
                rooms.remote_list(&room, &element.origin.to_string(), members.clone());
            } else if element.payload["ask"] == Json::Bool(true) {
                rooms.mark_dirty(Some(&room));
            }
            return;
        }
        if let Some((op, table)) = parse_change_topic(&element.topic) {
            for running in self.change_streams(table, op) {
                // A stream stopped here since has nobody to tell.
                let _ = running.publish_relayed(Element {
                    value: element.payload.clone(),
                    source: None,
                    topic: None,
                });
            }
        } else if let Some(stream) = parse_publish_topic(&element.topic) {
            let Some(running) = self.supervisor().and_then(|s| s.get(stream)) else {
                return;
            };
            let topic = element.payload["topic"].as_str().map(str::to_owned);
            let source = match &element.payload["source"] {
                Json::Null => None,
                source => Some(source.clone()),
            };
            if let Err(e) = running.relay_value(topic, element.payload["value"].clone(), source) {
                sc_log::log_verbose!("live: a relayed element was not delivered: {e}");
            }
        }
    }

    fn lost(&self, topic: Option<&str>) {
        // Presence lists lost: ask the other nodes for theirs again.
        let asks: Vec<RoomKey> = match topic {
            Some(topic) => parse_presence_topic(topic).into_iter().collect(),
            None => lock(&self.rooms).local_rooms(),
        };
        if let Some(outbox) = self.outbox() {
            for room in &asks {
                outbox.push(&presence_topic(room), &json!({ "ask": true }));
            }
        }
        if topic.is_some_and(|t| parse_presence_topic(t).is_some()) {
            return;
        }
        let streams: Vec<StreamId> = match topic {
            Some(topic) => {
                if let Some((op, table)) = parse_change_topic(topic) {
                    self.change_streams(table, op)
                        .iter()
                        .map(|r| r.id())
                        .collect()
                } else {
                    parse_publish_topic(topic).into_iter().collect()
                }
            }
            // Everything this node is relayed: the streams it listens for.
            None => {
                let relay = lock(&self.relay);
                let mut streams = Vec::new();
                for topic in relay.listening.keys() {
                    if let Some(stream) = parse_publish_topic(topic) {
                        streams.push(stream);
                    }
                }
                drop(relay);
                for entries in lock(&self.changes).values() {
                    streams.extend(entries.iter().map(|entry| entry.running.id()));
                }
                streams
            }
        };
        for stream in streams {
            self.lag_stream(stream);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_read_back() {
        assert_eq!(
            parse_change_topic(&change_topic(WriteOp::Update, "a:b")),
            Some((WriteOp::Update, "a:b"))
        );
        let id = StreamId(Uuid::new_v4());
        assert_eq!(parse_publish_topic(&publish_topic(id)), Some(id));
        assert_eq!(parse_change_topic("publish:x"), None);
        for topic in [None, Some("a:b".to_owned())] {
            let room = (id, topic);
            assert_eq!(parse_presence_topic(&presence_topic(&room)), Some(room));
        }
    }
}
