//! Counted events: one line per key per time window, rather than one per
//! occurrence (SM6.3's `db_error`, SM6.7's `read_volume`, and later SM6.9's
//! hourly aggregates).
//!
//! A count is kept in memory until its window ends. It is written by whichever
//! comes first: the next count of the same key in a later window, the ticker
//! thread (which looks every ten seconds), or [`crate::flush`] at exit. A
//! window is aligned to the clock (a minute window starts at `:00`), so two
//! processes' counts of one minute say the same `since`.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Map, Value};

/// One key's count in its current window.
struct Entry {
    kind: &'static str,
    /// The window's length, in seconds.
    period: i64,
    /// The window's start, in Unix seconds.
    start: i64,
    /// The key: what the line says the count is of.
    fields: Map<String, Value>,
    /// The counters, by field name.
    counts: Map<String, Value>,
    /// The records read, for a count that is given them ([`tally_records`]).
    records: Option<Records>,
}

/// The most distinct records one key remembers in a window. Past it, the line
/// says `distinct_records` is at least this many.
pub const MAX_DISTINCT_RECORDS: usize = 10_000;

/// How many single-record reads in a row, each the id after (or before) the
/// last, make a window `sequential`: counting through ids.
pub const SEQUENTIAL_RUN: u32 = 20;

/// What a key remembers of the records it read in a window (SM6.7).
#[derive(Default)]
struct Records {
    /// A hash of each distinct record id, up to [`MAX_DISTINCT_RECORDS`].
    distinct: HashSet<u64>,
    /// Whether more were read than `distinct` holds.
    capped: bool,
    /// The id of the last single-record read, when it was a number.
    last: Option<i64>,
    /// How many single-record reads in a row followed each other by one.
    run: u32,
    /// The longest such run in the window.
    longest: u32,
}

impl Records {
    fn add(&mut self, ids: &[String]) {
        for id in ids {
            if self.distinct.len() >= MAX_DISTINCT_RECORDS {
                self.capped |= !self.distinct.contains(&hash(id));
                continue;
            }
            self.distinct.insert(hash(id));
        }
        // Only a read of exactly one record by a numeric id can be a step in a
        // count through ids; any other read breaks the run.
        let single = match ids {
            [id] => id.parse::<i64>().ok(),
            _ => None,
        };
        match (single, self.last) {
            (Some(id), Some(last)) if id.abs_diff(last) == 1 => self.run += 1,
            (Some(_), _) => self.run = 1,
            (None, _) => self.run = 0,
        }
        self.last = single;
        self.longest = self.longest.max(self.run);
    }

    fn fields(&self, into: &mut Map<String, Value>) {
        into.insert("distinct_records".into(), Value::from(self.distinct.len()));
        if self.capped {
            into.insert("distinct_records_capped".into(), Value::Bool(true));
        }
        into.insert("longest_sequence".into(), Value::from(self.longest));
        into.insert(
            "sequential".into(),
            Value::Bool(self.longest >= SEQUENTIAL_RUN),
        );
    }
}

fn hash(id: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// Every key counted and not yet written, by the key's JSON.
fn entries() -> &'static Mutex<HashMap<String, Entry>> {
    static ENTRIES: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    ENTRIES.get_or_init(Mutex::default)
}

/// How often the ticker looks for windows that have ended.
const TICK: Duration = Duration::from_secs(10);

/// Start the ticker the first time anything is counted.
fn ticker() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        // Without the thread a count is still written: by the next count of
        // its key, or by `flush` at exit.
        let _ = std::thread::Builder::new()
            .name("feldspar-event-counts".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(TICK);
                    roll(chrono::Utc::now().timestamp(), false);
                }
            });
    });
}

/// Add `add` to the counters of `(kind, key)` in the window of `period` that
/// holds now. Writes the key's previous window first, when it has ended.
pub fn tally(kind: &'static str, period: Duration, key: Map<String, Value>, add: &[(&str, u64)]) {
    let now = chrono::Utc::now().timestamp();
    tally_at(kind, period, key, add, None, now);
    ticker();
}

/// [`tally`], and remember `ids`, the records this occurrence read: the line
/// says how many distinct records the window read, the longest run of
/// single-record reads by consecutive ids, and `sequential` when that run is
/// [`SEQUENTIAL_RUN`] or longer.
pub fn tally_records(
    kind: &'static str,
    period: Duration,
    key: Map<String, Value>,
    add: &[(&str, u64)],
    ids: &[String],
) {
    let now = chrono::Utc::now().timestamp();
    tally_at(kind, period, key, add, Some(ids), now);
    ticker();
}

pub(crate) fn tally_at(
    kind: &'static str,
    period: Duration,
    mut key: Map<String, Value>,
    add: &[(&str, u64)],
    ids: Option<&[String]>,
    now: i64,
) {
    let period = i64::try_from(period.as_secs()).unwrap_or(i64::MAX).max(1);
    let start = now - now.rem_euclid(period);
    key.retain(|_, v| !v.is_null());
    let id = format!("{kind}\0{period}\0{}", Value::Object(key.clone()));
    let ended = {
        let mut entries = entries().lock().unwrap_or_else(|p| p.into_inner());
        let ended = match entries.get(&id) {
            Some(entry) if entry.start != start => entries.remove(&id),
            _ => None,
        };
        let entry = entries.entry(id).or_insert_with(|| Entry {
            kind,
            period,
            start,
            fields: key,
            counts: Map::new(),
            records: None,
        });
        if let Some(ids) = ids {
            entry.records.get_or_insert_with(Records::default).add(ids);
        }
        for (name, n) in add {
            let counter = entry
                .counts
                .entry((*name).to_owned())
                .or_insert(Value::from(0u64));
            *counter = Value::from(counter.as_u64().unwrap_or(0).saturating_add(*n));
        }
        ended
    };
    if let Some(entry) = ended {
        write_entry(entry);
    }
}

/// Write every count whose window has ended by `now`, or with `all` every
/// count there is.
pub(crate) fn roll(now: i64, all: bool) {
    roll_where(now, all, |_| true);
}

/// [`roll`] of the counts whose key `keep` accepts: a test rolls only its own.
pub(crate) fn roll_where(now: i64, all: bool, keep: impl Fn(&Map<String, Value>) -> bool) {
    let ended: Vec<Entry> = {
        let mut entries = entries().lock().unwrap_or_else(|p| p.into_inner());
        let ids: Vec<String> = entries
            .iter()
            .filter(|(_, e)| (all || e.start + e.period <= now) && keep(&e.fields))
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| entries.remove(id)).collect()
    };
    for entry in ended {
        write_entry(entry);
    }
}

/// The line of one count. Not limited, and not given the request scope of
/// whatever happens to be running when it is written: the key says where the
/// count came from.
fn write_entry(entry: Entry) {
    let mut fields = entry.fields;
    fields.extend(entry.counts);
    if let Some(records) = &entry.records {
        records.fields(&mut fields);
    }
    let since = chrono::DateTime::from_timestamp(entry.start, 0).map(|t| t.to_rfc3339());
    fields.insert("since".into(), Value::from(since));
    crate::deliver(crate::line(entry.kind, fields, chrono::Utc::now(), None));
}
