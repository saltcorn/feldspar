//! Access records: which account saw which row (technical design §14.13,
//! `TODO-security-monitoring.md` SM10).
//!
//! Off unless an admin switches it on for a table (`attributes.access_records`).
//! A read path calls [`record`] with the keys of the rows it is about to return;
//! that merges them into an in-memory buffer, one entry per account, row and way
//! per UTC hour, and returns. A writer task ([`install_access_records`]) drains
//! the buffer every few seconds into `_fd_access_records` with an upsert that
//! adds to the hour's count, so two servers on one database, or two batches of
//! one hour, still make one row. The buffer is bounded: a record that does not
//! fit is counted as lost in its hour, and the hours that lost any are written to
//! `_fd_access_record_gaps`, which is what a report calls incomplete.
//!
//! A record holds the row's key and never its values. Recording never fails and
//! never waits on the database; a table with the switch off costs one attribute
//! lookup.
//!
//! The functions here read and write the records with the catalog's own access.
//! Who may read them is decided above this crate (`sc_api::access_records`).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use chrono::{DateTime, DurationRound, TimeDelta, Utc};
use sc_db::{IndexOn, SchemaChange};
use sc_error::{Error, Result};
use sc_query::{Statement, TrustedSql, Value};
use sc_types::{Attrs, BasicType, Role, TypeRef};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use uuid::Uuid;

use crate::catalog::{Catalog, SchemaStep};
use crate::constraint::{ConstraintKind, TableConstraint};
use crate::field::DataField;
use crate::table::Table;

/// The table attribute holding the per-table settings:
/// `{ "enabled": true, "min_role": 40, "keep_days": 30 }`.
pub const ATTR_ACCESS_RECORDS: &str = "access_records";

/// The records.
pub const ACCESS_RECORDS_TABLE: &str = "_fd_access_records";
/// The hours whose records are incomplete, and by how many.
pub const ACCESS_RECORD_GAPS_TABLE: &str = "_fd_access_record_gaps";

/// How many distinct records (account, row, way, hour) the buffer holds before
/// it starts losing them.
pub const BUFFER_CAPACITY: usize = 100_000;
/// How many records one upsert writes.
const BATCH: usize = 500;
/// How often the writer drains the buffer when nothing hurries it.
const FLUSH_EVERY: Duration = Duration::from_secs(5);
/// The most records one listing answers.
pub const READ_CAP: u64 = 1000;

const ACCESS: crate::Unchecked<'static> = crate::Unchecked::system("access records");

// --- the per-table settings ---------------------------------------------------

/// Whether `attributes` asks for access records. An old schema has no key, and
/// reads as off.
pub fn access_records_enabled(attributes: &Attrs) -> bool {
    attributes
        .get(ATTR_ACCESS_RECORDS)
        .and_then(|s| s.get("enabled"))
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// Switch access records on or off in `attributes`. On keeps the other settings;
/// off removes the key, so a table that never kept records and one that stopped
/// look the same.
pub fn set_access_records_enabled(attributes: &mut Attrs, enabled: bool) {
    if enabled {
        let mut settings = match attributes.remove(ATTR_ACCESS_RECORDS) {
            Some(Json::Object(settings)) => settings,
            _ => serde_json::Map::new(),
        };
        settings.insert("enabled".into(), Json::Bool(true));
        attributes.insert(ATTR_ACCESS_RECORDS.into(), Json::Object(settings));
    } else {
        attributes.remove(ATTR_ACCESS_RECORDS);
    }
}

/// The least role that may read a table's records: the admin's unless the
/// settings open them wider.
pub fn access_records_min_role(attributes: &Attrs) -> Role {
    attributes
        .get(ATTR_ACCESS_RECORDS)
        .and_then(|h| h.get("min_role"))
        .and_then(Json::as_u64)
        .and_then(|r| Role::try_from(r).ok())
        .unwrap_or(Role::ADMIN)
}

/// Set who may read a table's records. Only while they are on; the admin's role
/// removes the key.
pub fn set_access_records_min_role(attributes: &mut Attrs, role: Role) {
    let Some(Json::Object(settings)) = attributes.get_mut(ATTR_ACCESS_RECORDS) else {
        return;
    };
    if role.is_admin() {
        settings.remove("min_role");
    } else {
        settings.insert("min_role".into(), Json::from(role));
    }
}

/// How many days a table keeps its records, when it says; `None` for the
/// instance's default.
pub fn access_records_keep_days(attributes: &Attrs) -> Option<i64> {
    attributes
        .get(ATTR_ACCESS_RECORDS)
        .and_then(|h| h.get("keep_days"))
        .and_then(Json::as_i64)
        .filter(|days| *days > 0)
}

/// Set how many days a table keeps its records; `0` returns it to the
/// instance's default. Only while they are on.
pub fn set_access_records_keep_days(attributes: &mut Attrs, days: u32) {
    let Some(Json::Object(settings)) = attributes.get_mut(ATTR_ACCESS_RECORDS) else {
        return;
    };
    if days == 0 {
        settings.remove("keep_days");
    } else {
        settings.insert("keep_days".into(), Json::from(days));
    }
}

/// Why access records cannot be switched on for `table`, or the key column the
/// records name a row by.
pub fn access_records_key(table: &Table) -> Result<String> {
    let name = &table.name;
    if name == ACCESS_RECORDS_TABLE || name == ACCESS_RECORD_GAPS_TABLE {
        return Err(Error::invalid(format!(
            "`{name}` is where access records are kept; they cannot be kept of it"
        )));
    }
    match table.primary_key.as_slice() {
        [pk] => Ok(pk.clone()),
        [] => Err(Error::invalid(format!(
            "table `{name}` has no primary key; an access record names a row by its key, so \
             the table needs one"
        ))),
        _ => Err(Error::invalid(format!(
            "table `{name}` has a primary key of several columns; an access record names a \
             row by a key of one column"
        ))),
    }
}

// --- the way a row was read -----------------------------------------------------

/// How a row was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// The REST list, and the client's `get`, which is a list.
    List,
    /// A GraphQL query.
    Graphql,
    /// A server-rendered view.
    View,
    /// A code body's `db` read.
    Code,
    /// A custom SQL query whose result has the table's key.
    CustomQuery,
    /// A live subscription: its snapshot and each row pushed.
    Live,
    /// A CSV export.
    Export,
    /// A file download.
    Download,
    /// The admin interface's table data.
    Admin,
    /// An agent's `query_table` for the person chatting.
    Agent,
    /// Offline sync: rows pulled to a device.
    Sync,
}

impl Way {
    /// Every way, in a stable order.
    pub const ALL: [Way; 11] = [
        Way::List,
        Way::Graphql,
        Way::View,
        Way::Code,
        Way::CustomQuery,
        Way::Live,
        Way::Export,
        Way::Download,
        Way::Admin,
        Way::Agent,
        Way::Sync,
    ];

    /// The name stored and shown.
    pub fn as_str(self) -> &'static str {
        match self {
            Way::List => "list",
            Way::Graphql => "graphql",
            Way::View => "view",
            Way::Code => "code",
            Way::CustomQuery => "custom_query",
            Way::Live => "live",
            Way::Export => "export",
            Way::Download => "download",
            Way::Admin => "admin",
            Way::Agent => "agent",
            Way::Sync => "sync",
        }
    }

    /// The way named `name`.
    pub fn parse(name: &str) -> Option<Way> {
        Way::ALL.into_iter().find(|w| w.as_str() == name)
    }
}

// --- the recorder ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    hour: DateTime<Utc>,
    user_id: Uuid,
    table: String,
    row_key: String,
    way: Way,
}

#[derive(Debug, Clone)]
struct Pending {
    application_id: Option<Uuid>,
    route: Option<String>,
    request_id: Option<String>,
    reads: u64,
    first_at: DateTime<Utc>,
    last_at: DateTime<Utc>,
}

#[derive(Default)]
struct Buffer {
    records: HashMap<Key, Pending>,
    /// Records lost by the hour they were in.
    lost: BTreeMap<DateTime<Utc>, u64>,
}

/// The catalog's recorder: the buffer the read paths merge into and the
/// writer drains. Installed by [`install_access_records`].
pub struct AccessRecorder {
    buffer: Mutex<Buffer>,
    capacity: usize,
    /// The instance switch (`access_records_enabled`); on until told otherwise.
    enabled: AtomicBool,
    /// Wakes the writer when the buffer is half full.
    wake: tokio::sync::Notify,
    lost: AtomicU64,
    /// One drain at a time, so a flush waits for the writer's batch in flight.
    writing: tokio::sync::Mutex<()>,
}

impl AccessRecorder {
    fn with_capacity(capacity: usize) -> AccessRecorder {
        AccessRecorder {
            buffer: Mutex::new(Buffer::default()),
            capacity: capacity.max(1),
            enabled: AtomicBool::new(true),
            wake: tokio::sync::Notify::new(),
            lost: AtomicU64::new(0),
            writing: tokio::sync::Mutex::new(()),
        }
    }

    /// Turn the whole instance's recording on or off: off, nothing is recorded
    /// whatever the tables say.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// Whether the instance records at all.
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// How many records were lost since the start because the buffer was full.
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }

    fn push(&self, reads: Reads<'_>, keys: &mut dyn Iterator<Item = String>) {
        let now = reads.at;
        let hour = hour_of(now);
        let mut lost = 0u64;
        let half_full;
        {
            let mut buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
            for row_key in keys {
                let key = Key {
                    hour,
                    user_id: reads.user_id,
                    table: reads.table.to_owned(),
                    row_key,
                    way: reads.way,
                };
                let full = buffer.records.len() >= self.capacity;
                match buffer.records.get_mut(&key) {
                    Some(pending) => {
                        pending.reads += 1;
                        pending.last_at = now;
                    }
                    None if full => lost += 1,
                    None => {
                        buffer.records.insert(
                            key,
                            Pending {
                                application_id: reads.application_id,
                                route: reads.route.clone(),
                                request_id: reads.request_id.clone(),
                                reads: 1,
                                first_at: now,
                                last_at: now,
                            },
                        );
                    }
                }
            }
            if lost > 0 {
                *buffer.lost.entry(hour).or_default() += lost;
            }
            half_full = buffer.records.len() * 2 >= self.capacity;
        }
        if lost > 0 {
            let total = self.lost.fetch_add(lost, Ordering::Relaxed) + lost;
            if total == lost || total / 10_000 != (total - lost) / 10_000 {
                sc_log::log_warn!(
                    "access records are behind; {total} read(s) were not recorded (the hours \
                     are marked incomplete)"
                );
            }
        }
        if half_full {
            self.wake.notify_one();
        }
    }

    fn take(&self) -> Buffer {
        let mut buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *buffer)
    }

    /// Write everything buffered. A batch the database refuses is counted as
    /// lost in its hours, so the report says so.
    async fn drain(&self, catalog: &Catalog) {
        let _one = self.writing.lock().await;
        let Buffer { records, mut lost } = self.take();
        let records: Vec<(Key, Pending)> = records.into_iter().collect();
        for batch in records.chunks(BATCH) {
            if let Err(e) = upsert(catalog, batch).await {
                sc_log::log_warn!(
                    "access records could not write {} record(s): {e}",
                    batch.len()
                );
                for (key, _) in batch {
                    *lost.entry(key.hour).or_default() += 1;
                }
            }
        }
        for (hour, count) in lost {
            if let Err(e) = add_gap(catalog, hour, count).await {
                sc_log::log_warn!("access records could not mark an incomplete hour: {e}");
            }
        }
    }
}

/// What a read path tells [`record`] about the reads, besides the keys.
#[derive(Debug, Clone)]
struct Reads<'a> {
    table: &'a str,
    user_id: Uuid,
    way: Way,
    application_id: Option<Uuid>,
    route: Option<String>,
    request_id: Option<String>,
    at: DateTime<Utc>,
}

/// The start of the UTC hour `at` is in.
pub fn hour_of(at: DateTime<Utc>) -> DateTime<Utc> {
    at.duration_trunc(TimeDelta::hours(1)).unwrap_or(at)
}

/// Record that `user` read the rows of `table` keyed `keys`, by `way`.
///
/// Nothing when the table does not keep records, the instance switch is off,
/// the catalog has no recorder, or there is no account (background work, an
/// anonymous visitor). Never waits on the database and never fails.
pub fn record<I, K>(catalog: &Catalog, table: &Table, user: Option<Uuid>, way: Way, keys: I)
where
    I: IntoIterator<Item = K>,
    K: Into<String>,
{
    if !access_records_enabled(&table.attributes) {
        return;
    }
    let Some(user_id) = user else {
        return;
    };
    let Some(recorder) = catalog.extension::<AccessRecorder>() else {
        return;
    };
    if !recorder.enabled() {
        return;
    }
    let reads = Reads {
        table: &table.name,
        user_id,
        way,
        application_id: crate::current_origin().app.map(|app| app.id),
        route: sc_events::request_route(),
        request_id: sc_events::request_id(),
        at: Utc::now(),
    };
    recorder.push(reads, &mut keys.into_iter().map(Into::into));
}

/// Record the rows `user` read of `table`, by `way`, their keys read off the
/// rows. A row without its key column (a projection that left it out) is not
/// recorded. Costs nothing past one check when the table keeps no records.
pub fn record_rows<'a, I>(catalog: &Catalog, table: &Table, user: Option<Uuid>, way: Way, rows: I)
where
    I: IntoIterator<Item = &'a BTreeMap<String, Value>>,
{
    if !access_records_enabled(&table.attributes) || user.is_none() {
        return;
    }
    record(
        catalog,
        table,
        user,
        way,
        rows.into_iter().filter_map(|row| row_key_of(table, row)),
    );
}

/// [`record_rows`] over rows as JSON: an array of objects, or one object.
pub fn record_json(
    catalog: &Catalog,
    table: &Table,
    user: Option<Uuid>,
    way: Way,
    rows: &serde_json::Value,
) {
    let one = std::slice::from_ref(rows);
    record_json_rows(
        catalog,
        table,
        user,
        way,
        rows.as_array().map_or(one, Vec::as_slice),
    );
}

/// [`record_json`] over a slice of JSON rows.
pub fn record_json_rows(
    catalog: &Catalog,
    table: &Table,
    user: Option<Uuid>,
    way: Way,
    rows: &[serde_json::Value],
) {
    if !access_records_enabled(&table.attributes) || user.is_none() {
        return;
    }
    let [pk] = table.primary_key.as_slice() else {
        return;
    };
    record(
        catalog,
        table,
        user,
        way,
        rows.iter().filter_map(|row| json_key_text(row.get(pk)?)),
    );
}

/// A key value in JSON as the text a record stores: what [`key_text`] makes of
/// the same value read from the database.
pub fn json_key_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        other => Some(other.to_string()),
    }
}

// --- custom SQL ------------------------------------------------------------------

/// The one table of `catalog` that keeps access records and that `sql` reads,
/// when its rows can be attributed to it: every name after a `FROM` or a
/// `JOIN` that is a table of the catalog is that one table. A query over two
/// tables, or none that keeps records, is not attributed (§14.13 "What is not
/// recorded"). A lexical scan, not a parse: strings, quoted names and comments
/// are read as such; a name in a `WITH` is not a table, so it is not counted.
pub fn sql_table(catalog: &Catalog, sql: &str) -> Option<Table> {
    let mut found: Option<Table> = None;
    for name in names_after_from(sql) {
        let Ok(Some(table)) = catalog.get(&name) else {
            continue;
        };
        match &found {
            Some(seen) if seen.name != table.name => return None,
            Some(_) => {}
            None => found = Some(table),
        }
    }
    found.filter(|table| access_records_enabled(&table.attributes))
}

/// Record the rows of a custom SQL result that `user` read by `way`: those
/// of [`sql_table`]`(sql)`, by the result's column named like its key.
pub fn record_sql_rows(
    catalog: &Catalog,
    sql: &str,
    user: Option<Uuid>,
    way: Way,
    rows: &[sc_db::Row],
) {
    if user.is_none() || rows.is_empty() {
        return;
    }
    let Some(table) = sql_table(catalog, sql) else {
        return;
    };
    let [pk] = table.primary_key.as_slice() else {
        return;
    };
    record(
        catalog,
        &table,
        user,
        way,
        rows.iter().filter_map(|row| key_text(row.get(pk)?)),
    );
}

/// The names that follow `FROM` and `JOIN` in `sql`, lowercased unless quoted,
/// without a schema.
fn names_after_from(sql: &str) -> Vec<String> {
    // Keywords that end a `FROM` list.
    const END_FROM: [&str; 16] = [
        "where",
        "group",
        "order",
        "limit",
        "offset",
        "having",
        "union",
        "except",
        "intersect",
        "window",
        "on",
        "using",
        "returning",
        "select",
        "set",
        "values",
    ];
    let mut out: Vec<String> = Vec::new();
    // A name is expected next.
    let mut after_from = false;
    // The token before was a name just pushed, which a dot makes a schema.
    let mut pushed = false;
    // For each open parenthesis (and the statement itself): inside a `FROM`
    // list, where a comma names another table.
    let mut in_from = vec![false];
    for token in sql_tokens(sql) {
        let was_pushed = std::mem::take(&mut pushed);
        match token {
            SqlToken::Word(word) => {
                let lower = word.to_ascii_lowercase();
                if lower == "from" || lower == "join" {
                    after_from = true;
                    if let Some(top) = in_from.last_mut() {
                        *top = true;
                    }
                } else if after_from && (lower == "lateral" || lower == "only") {
                } else if after_from {
                    out.push(lower);
                    after_from = false;
                    pushed = true;
                } else if END_FROM.contains(&lower.as_str())
                    && let Some(top) = in_from.last_mut()
                {
                    *top = false;
                }
            }
            SqlToken::Quoted(name) => {
                if after_from {
                    out.push(name);
                    after_from = false;
                    pushed = true;
                }
            }
            // `schema.table`: the table is the part after the dot.
            SqlToken::Dot if was_pushed => {
                out.pop();
                after_from = true;
            }
            SqlToken::Comma => after_from = in_from.last().copied().unwrap_or(false),
            SqlToken::Open => {
                after_from = false;
                in_from.push(false);
            }
            SqlToken::Close => {
                after_from = false;
                if in_from.len() > 1 {
                    in_from.pop();
                }
            }
            SqlToken::Dot | SqlToken::Other => after_from = false,
        }
    }
    out
}

enum SqlToken {
    Word(String),
    Quoted(String),
    Dot,
    Comma,
    Open,
    Close,
    Other,
}

fn sql_tokens(sql: &str) -> Vec<SqlToken> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else if c == '\'' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' && chars.get(i + 1) == Some(&'\'') {
                    i += 2;
                } else if chars[i] == '\'' {
                    break;
                } else {
                    i += 1;
                }
            }
            i += 1;
            out.push(SqlToken::Other);
        } else if c == '"' {
            let mut name = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == '"' && chars.get(i + 1) == Some(&'"') {
                    name.push('"');
                    i += 2;
                } else if chars[i] == '"' {
                    break;
                } else {
                    name.push(chars[i]);
                    i += 1;
                }
            }
            i += 1;
            out.push(SqlToken::Quoted(name));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            out.push(SqlToken::Word(chars[start..i].iter().collect()));
        } else if let Some(token) = match c {
            '.' => Some(SqlToken::Dot),
            ',' => Some(SqlToken::Comma),
            '(' => Some(SqlToken::Open),
            ')' => Some(SqlToken::Close),
            _ => None,
        } {
            i += 1;
            out.push(token);
        } else {
            i += 1;
            out.push(SqlToken::Other);
        }
    }
    out
}

/// The key of `row` in `table` as an access record names it, when the row
/// carries its key: the text of the single key column's value.
pub fn row_key_of(table: &Table, row: &BTreeMap<String, Value>) -> Option<String> {
    let [pk] = table.primary_key.as_slice() else {
        return None;
    };
    key_text(row.get(pk)?)
}

/// A key value as the text a record stores.
pub fn key_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Text(t) => Some(t.clone()),
        Value::Int(n) => Some(n.to_string()),
        Value::Uuid(u) => Some(u.to_string()),
        other => Some(format!("{other:?}")),
    }
}

/// Write what `catalog`'s recorder has buffered, now. What a test reads back
/// after, and a clean shutdown; nothing when it has no recorder.
pub async fn flush_access_records(catalog: &Catalog) {
    if let Some(recorder) = catalog.extension::<AccessRecorder>() {
        recorder.drain(catalog).await;
    }
}

/// Ensure the two tables exist, then install a recorder on `catalog` and start
/// its writer. Needs a Tokio runtime. `enabled` is the instance switch as it is
/// stored.
pub async fn install_access_records(catalog: &Arc<Catalog>, enabled: bool) -> Result<()> {
    install_with_capacity(catalog, enabled, BUFFER_CAPACITY).await
}

/// [`install_access_records`] with a buffer of `capacity`: what a test of the
/// bound uses.
pub async fn install_with_capacity(
    catalog: &Arc<Catalog>,
    enabled: bool,
    capacity: usize,
) -> Result<()> {
    bootstrap_access_records(catalog).await?;
    let recorder = Arc::new(AccessRecorder::with_capacity(capacity));
    recorder.set_enabled(enabled);
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: the recorder's writer, at no caller's behalf, so it must not inherit the starting task's scope"
    )]
    tokio::spawn(write_records(
        Arc::downgrade(catalog),
        Arc::downgrade(&recorder),
    ));
    catalog.set_extension(Some(recorder));
    Ok(())
}

/// Tell `catalog`'s recorder the instance switch changed.
pub fn set_instance_enabled(catalog: &Catalog, on: bool) {
    if let Some(recorder) = catalog.extension::<AccessRecorder>() {
        recorder.set_enabled(on);
    }
}

/// Whether `catalog`'s recorder records at all; `true` without one, which is
/// the switch's default.
pub fn instance_enabled(catalog: &Catalog) -> bool {
    catalog
        .extension::<AccessRecorder>()
        .is_none_or(|recorder| recorder.enabled())
}

/// The writer: drain every [`FLUSH_EVERY`], or sooner when the buffer is half
/// full, until the catalog or its recorder goes.
async fn write_records(catalog: Weak<Catalog>, recorder: Weak<AccessRecorder>) {
    loop {
        let Some(waiting) = recorder.upgrade() else {
            return;
        };
        tokio::select! {
            () = waiting.wake.notified() => {}
            () = tokio::time::sleep(FLUSH_EVERY) => {}
        }
        drop(waiting);
        let (Some(catalog), Some(recorder)) = (catalog.upgrade(), recorder.upgrade()) else {
            return;
        };
        // A recorder replaced (or removed by teardown) stops its writer.
        match catalog.extension::<AccessRecorder>() {
            Some(current) if Arc::ptr_eq(&current, &recorder) => {}
            _ => {
                recorder.drain(&catalog).await;
                return;
            }
        }
        recorder.drain(&catalog).await;
    }
}

// --- storage -------------------------------------------------------------------

const COL_ID: &str = "id";
const COL_HOUR: &str = "hour";
const COL_USER: &str = "user_id";
const COL_APPLICATION: &str = "application_id";
const COL_TABLE: &str = "table_name";
const COL_ROW: &str = "row_key";
const COL_WAY: &str = "way";
const COL_ROUTE: &str = "route";
const COL_REQUEST: &str = "request_id";
const COL_READS: &str = "reads";
const COL_FIRST: &str = "first_at";
const COL_LAST: &str = "last_at";
const COL_LOST: &str = "lost";

const COLUMNS: [&str; 12] = [
    COL_ID,
    COL_HOUR,
    COL_USER,
    COL_APPLICATION,
    COL_TABLE,
    COL_ROW,
    COL_WAY,
    COL_ROUTE,
    COL_REQUEST,
    COL_READS,
    COL_FIRST,
    COL_LAST,
];

/// The key an upsert merges on, which also serves "who saw this row".
const UNIQUE: [&str; 5] = [COL_TABLE, COL_ROW, COL_USER, COL_WAY, COL_HOUR];
/// Serves "what did this account see".
const BY_USER: [&str; 2] = [COL_USER, COL_HOUR];

fn record_fields() -> Vec<DataField> {
    let text = || TypeRef::Basic(BasicType::Text);
    let uuid = || TypeRef::Basic(BasicType::Uuid);
    let ts = || TypeRef::Basic(BasicType::Timestamp);
    vec![
        DataField::plain(COL_ID, uuid()).required().primary_key(),
        DataField::plain(COL_HOUR, ts()).required(),
        // Not a foreign key: deleting the account keeps its records until
        // retention removes them (§14.13, erasure).
        DataField::plain(COL_USER, uuid()).required(),
        DataField::plain(COL_APPLICATION, uuid()),
        DataField::plain(COL_TABLE, text()).required(),
        DataField::plain(COL_ROW, text()).required(),
        DataField::plain(COL_WAY, text()).required(),
        DataField::plain(COL_ROUTE, text()),
        DataField::plain(COL_REQUEST, text()),
        DataField::plain(COL_READS, TypeRef::Basic(BasicType::Int)).required(),
        DataField::plain(COL_FIRST, ts()).required(),
        DataField::plain(COL_LAST, ts()).required(),
    ]
}

fn gap_fields() -> Vec<DataField> {
    vec![
        DataField::plain(COL_HOUR, TypeRef::Basic(BasicType::Timestamp))
            .required()
            .primary_key(),
        DataField::plain(COL_LOST, TypeRef::Basic(BasicType::Int)).required(),
    ]
}

/// Ensure `_fd_access_records`, its key and index, and the gaps table exist.
/// Idempotent.
pub async fn bootstrap_access_records(catalog: &Catalog) -> Result<()> {
    let table = catalog
        .bootstrap_table(ACCESS_RECORDS_TABLE, &record_fields())
        .await?;
    catalog
        .bootstrap_table(ACCESS_RECORD_GAPS_TABLE, &gap_fields())
        .await?;
    let unique = ConstraintKind::Unique {
        fields: UNIQUE.iter().map(|c| (*c).to_owned()).collect(),
    };
    let index = ConstraintKind::Index {
        fields: BY_USER.iter().map(|c| (*c).to_owned()).collect(),
        expression: None,
        method: "btree".to_owned(),
    };
    let has_unique = table.constraints.iter().any(|c| c.kind == unique);
    let has_index = table.constraints.iter().any(|c| match &c.kind {
        ConstraintKind::Index { fields, .. } => fields.iter().map(String::as_str).eq(BY_USER),
        _ => false,
    });
    let mut steps = Vec::new();
    if !has_unique {
        steps.push(SchemaStep::Change(SchemaChange::AddUniqueConstraint {
            table: ACCESS_RECORDS_TABLE.to_owned(),
            name: TableConstraint::derived_name(ACCESS_RECORDS_TABLE, &unique, ""),
            columns: UNIQUE.iter().map(|c| (*c).to_owned()).collect(),
        }));
    }
    if !has_index {
        steps.push(SchemaStep::Change(SchemaChange::CreateIndex {
            table: ACCESS_RECORDS_TABLE.to_owned(),
            name: TableConstraint::derived_name(ACCESS_RECORDS_TABLE, &index, ""),
            on: IndexOn::Columns(BY_USER.iter().map(|c| (*c).to_owned()).collect()),
            method: None,
        }));
    }
    if !steps.is_empty() {
        catalog.apply_schema_batch(&steps).await?;
        catalog.reload().await?;
    }
    Ok(())
}

fn q(catalog: &Catalog, ident: &str) -> String {
    catalog.primary_driver().dialect().quote_ident(ident)
}

fn ph(catalog: &Catalog, n: usize) -> String {
    catalog.primary_driver().dialect().placeholder(n)
}

async fn run(catalog: &Catalog, sql: String, binds: Vec<Value>) -> Result<Vec<sc_db::Row>> {
    catalog
        .primary(ACCESS)
        .query(&Statement::raw(TrustedSql::composed(sql), binds))
        .await?
        .try_collect()
        .await
}

fn opt_text(text: &Option<String>) -> Value {
    text.as_ref()
        .map_or(Value::Null, |t| Value::Text(t.clone()))
}

fn int(n: u64) -> Value {
    Value::Int(i64::try_from(n).unwrap_or(i64::MAX))
}

/// One `INSERT … ON CONFLICT … DO UPDATE` for `batch`: a record already there
/// for the hour gets the batch's reads added and its first and last moved.
async fn upsert(catalog: &Catalog, batch: &[(Key, Pending)]) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let t = q(catalog, ACCESS_RECORDS_TABLE);
    let cols: Vec<String> = COLUMNS.iter().map(|c| q(catalog, c)).collect();
    let mut binds = Vec::with_capacity(batch.len() * COLUMNS.len());
    let mut rows = Vec::with_capacity(batch.len());
    for (key, pending) in batch {
        let base = binds.len();
        binds.extend([
            Value::Uuid(Uuid::new_v4()),
            Value::Timestamp(key.hour),
            Value::Uuid(key.user_id),
            pending.application_id.map_or(Value::Null, Value::Uuid),
            Value::Text(key.table.clone()),
            Value::Text(key.row_key.clone()),
            Value::Text(key.way.as_str().to_owned()),
            opt_text(&pending.route),
            opt_text(&pending.request_id),
            int(pending.reads),
            Value::Timestamp(pending.first_at),
            Value::Timestamp(pending.last_at),
        ]);
        let phs: Vec<String> = (1..=COLUMNS.len()).map(|i| ph(catalog, base + i)).collect();
        rows.push(format!("({})", phs.join(", ")));
    }
    let conflict: Vec<String> = UNIQUE.iter().map(|c| q(catalog, c)).collect();
    let (reads, first, last) = (
        q(catalog, COL_READS),
        q(catalog, COL_FIRST),
        q(catalog, COL_LAST),
    );
    let sql = format!(
        "INSERT INTO {t} ({cols}) VALUES {rows} ON CONFLICT ({conflict}) DO UPDATE SET \
         {reads} = {t}.{reads} + excluded.{reads}, \
         {first} = CASE WHEN excluded.{first} < {t}.{first} THEN excluded.{first} ELSE {t}.{first} END, \
         {last} = CASE WHEN excluded.{last} > {t}.{last} THEN excluded.{last} ELSE {t}.{last} END",
        cols = cols.join(", "),
        rows = rows.join(", "),
        conflict = conflict.join(", "),
    );
    run(catalog, sql, binds).await?;
    Ok(())
}

async fn add_gap(catalog: &Catalog, hour: DateTime<Utc>, lost: u64) -> Result<()> {
    let t = q(catalog, ACCESS_RECORD_GAPS_TABLE);
    let (h, l) = (q(catalog, COL_HOUR), q(catalog, COL_LOST));
    let sql = format!(
        "INSERT INTO {t} ({h}, {l}) VALUES ({p1}, {p2}) ON CONFLICT ({h}) DO UPDATE SET \
         {l} = {t}.{l} + excluded.{l}",
        p1 = ph(catalog, 1),
        p2 = ph(catalog, 2),
    );
    run(catalog, sql, vec![Value::Timestamp(hour), int(lost)]).await?;
    Ok(())
}

// --- reading ---------------------------------------------------------------------

/// One stored record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessRecord {
    /// The start of the UTC hour.
    pub hour: DateTime<Utc>,
    /// The account that read.
    pub user_id: Uuid,
    /// The application the reads came through.
    pub application_id: Option<Uuid>,
    /// The table.
    pub table: String,
    /// The row's key, as text.
    pub row_key: String,
    /// How it was read.
    pub way: Way,
    /// The first read's route in the hour.
    pub route: Option<String>,
    /// The first read's request in the hour.
    pub request_id: Option<String>,
    /// How many reads.
    pub reads: u64,
    /// The first of them.
    pub first_at: DateTime<Utc>,
    /// The last of them.
    pub last_at: DateTime<Utc>,
}

/// An hour some records of were lost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// The start of the UTC hour.
    pub hour: DateTime<Utc>,
    /// How many records it lost.
    pub lost: u64,
}

/// Which records to list.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Only this table's.
    pub table: Option<String>,
    /// Only this row's (with `table`).
    pub row_key: Option<String>,
    /// Only this account's.
    pub user_id: Option<Uuid>,
    /// Only hours that end after this.
    pub since: Option<DateTime<Utc>>,
    /// Only hours that start before this.
    pub until: Option<DateTime<Utc>>,
    /// At most this many (capped at [`READ_CAP`]).
    pub limit: Option<u64>,
}

fn ts_of(row: &sc_db::Row, col: &str) -> Result<DateTime<Utc>> {
    match row.get(col) {
        Some(Value::Timestamp(t)) => Ok(*t),
        Some(Value::Text(t)) => DateTime::parse_from_rfc3339(t)
            .map(|t| t.with_timezone(&Utc))
            .or_else(|_| {
                chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S%.f")
                    .map(|n| n.and_utc())
            })
            .map_err(|_| Error::database(format!("access record: `{col}` is not a time"))),
        _ => Err(Error::database(format!(
            "access record: `{col}` is not a time"
        ))),
    }
}

fn uuid_of(row: &sc_db::Row, col: &str) -> Option<Uuid> {
    match row.get(col) {
        Some(Value::Uuid(id)) => Some(*id),
        Some(Value::Text(t)) => t.parse().ok(),
        _ => None,
    }
}

fn text_of(row: &sc_db::Row, col: &str) -> Option<String> {
    match row.get(col) {
        Some(Value::Text(t)) => Some(t.clone()),
        _ => None,
    }
}

fn u64_of(row: &sc_db::Row, col: &str) -> u64 {
    match row.get(col) {
        Some(Value::Int(n)) => u64::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

fn record_of(row: &sc_db::Row) -> Result<AccessRecord> {
    let bad = |col: &str| Error::database(format!("access record: `{col}` is missing"));
    Ok(AccessRecord {
        hour: ts_of(row, COL_HOUR)?,
        user_id: uuid_of(row, COL_USER).ok_or_else(|| bad(COL_USER))?,
        application_id: uuid_of(row, COL_APPLICATION),
        table: text_of(row, COL_TABLE).ok_or_else(|| bad(COL_TABLE))?,
        row_key: text_of(row, COL_ROW).ok_or_else(|| bad(COL_ROW))?,
        way: text_of(row, COL_WAY)
            .and_then(|w| Way::parse(&w))
            .ok_or_else(|| bad(COL_WAY))?,
        route: text_of(row, COL_ROUTE),
        request_id: text_of(row, COL_REQUEST),
        reads: u64_of(row, COL_READS),
        first_at: ts_of(row, COL_FIRST)?,
        last_at: ts_of(row, COL_LAST)?,
    })
}

/// The records `filter` picks, newest first. Unchecked: the caller decides who
/// may see them.
pub async fn list(catalog: &Catalog, filter: &Filter) -> Result<Vec<AccessRecord>> {
    if catalog.get(ACCESS_RECORDS_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    let mut wheres = Vec::new();
    let mut binds = Vec::new();
    let mut cond = |col: &str, op: &str, value: Value, binds: &mut Vec<Value>| {
        binds.push(value);
        wheres.push(format!(
            "{} {op} {}",
            q(catalog, col),
            ph(catalog, binds.len())
        ));
    };
    if let Some(table) = &filter.table {
        cond(COL_TABLE, "=", Value::Text(table.clone()), &mut binds);
    }
    if let Some(row) = &filter.row_key {
        cond(COL_ROW, "=", Value::Text(row.clone()), &mut binds);
    }
    if let Some(user) = filter.user_id {
        cond(COL_USER, "=", Value::Uuid(user), &mut binds);
    }
    if let Some(since) = filter.since {
        cond(COL_HOUR, ">=", Value::Timestamp(hour_of(since)), &mut binds);
    }
    if let Some(until) = filter.until {
        cond(COL_HOUR, "<", Value::Timestamp(until), &mut binds);
    }
    let limit = filter.limit.unwrap_or(READ_CAP).clamp(1, READ_CAP);
    let sql = format!(
        "SELECT {cols} FROM {t}{wh} ORDER BY {last} DESC, {table}, {row} LIMIT {limit}",
        cols = COLUMNS
            .iter()
            .map(|c| q(catalog, c))
            .collect::<Vec<_>>()
            .join(", "),
        t = q(catalog, ACCESS_RECORDS_TABLE),
        wh = if wheres.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", wheres.join(" AND "))
        },
        last = q(catalog, COL_LAST),
        table = q(catalog, COL_TABLE),
        row = q(catalog, COL_ROW),
    );
    run(catalog, sql, binds)
        .await?
        .iter()
        .map(record_of)
        .collect()
}

/// The hours between `since` and `until` some records of were lost, oldest
/// first.
pub async fn gaps(
    catalog: &Catalog,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
) -> Result<Vec<Gap>> {
    if catalog.get(ACCESS_RECORD_GAPS_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    let h = q(catalog, COL_HOUR);
    let mut wheres = Vec::new();
    let mut binds = Vec::new();
    if let Some(since) = since {
        binds.push(Value::Timestamp(hour_of(since)));
        wheres.push(format!("{h} >= {}", ph(catalog, binds.len())));
    }
    if let Some(until) = until {
        binds.push(Value::Timestamp(until));
        wheres.push(format!("{h} < {}", ph(catalog, binds.len())));
    }
    let sql = format!(
        "SELECT {h}, {l} FROM {t}{wh} ORDER BY {h}",
        l = q(catalog, COL_LOST),
        t = q(catalog, ACCESS_RECORD_GAPS_TABLE),
        wh = if wheres.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", wheres.join(" AND "))
        },
    );
    run(catalog, sql, binds)
        .await?
        .iter()
        .map(|row| {
            Ok(Gap {
                hour: ts_of(row, COL_HOUR)?,
                lost: u64_of(row, COL_LOST),
            })
        })
        .collect()
}

/// How many access records there are, on every table: what a backup offers.
/// None when the records table is not there.
pub async fn count(catalog: &Catalog) -> Result<u64> {
    if catalog.get(ACCESS_RECORDS_TABLE)?.is_none() {
        return Ok(0);
    }
    let sql = format!(
        "SELECT COUNT(*) AS n FROM {}",
        q(catalog, ACCESS_RECORDS_TABLE)
    );
    let rows = run(catalog, sql, Vec::new()).await?;
    Ok(rows
        .first()
        .and_then(|r| r.get("n"))
        .and_then(|v| match v {
            Value::Int(n) => u64::try_from(*n).ok(),
            _ => None,
        })
        .unwrap_or(0))
}

/// Put backed-up records and gaps in, as a restore does: a record whose id, or
/// whose account, row, way and hour, is already here is left as it is, so a
/// second restore of one backup adds nothing. `user_ids` maps an account's id
/// in the backup to its id here. Returns how many records went in.
pub async fn restore_records(
    catalog: &Catalog,
    records: &[AccessRecord],
    ids: &[Uuid],
    user_ids: &std::collections::BTreeMap<String, String>,
) -> Result<u64> {
    if records.is_empty() {
        return Ok(0);
    }
    let t = q(catalog, ACCESS_RECORDS_TABLE);
    let cols = [
        COL_ID,
        COL_HOUR,
        COL_USER,
        COL_APPLICATION,
        COL_TABLE,
        COL_ROW,
        COL_WAY,
        COL_ROUTE,
        COL_REQUEST,
        COL_READS,
        COL_FIRST,
        COL_LAST,
    ];
    let mut binds = Vec::with_capacity(records.len() * cols.len());
    let mut tuples = Vec::with_capacity(records.len());
    for (record, id) in records.iter().zip(ids) {
        let user = user_ids
            .get(&record.user_id.to_string())
            .and_then(|u| u.parse().ok())
            .unwrap_or(record.user_id);
        let base = binds.len();
        binds.extend([
            Value::Uuid(*id),
            Value::Timestamp(record.hour),
            Value::Uuid(user),
            record.application_id.map_or(Value::Null, Value::Uuid),
            Value::Text(record.table.clone()),
            Value::Text(record.row_key.clone()),
            Value::Text(record.way.as_str().to_owned()),
            opt_text(&record.route),
            opt_text(&record.request_id),
            int(record.reads),
            Value::Timestamp(record.first_at),
            Value::Timestamp(record.last_at),
        ]);
        let marks: Vec<String> = (1..=cols.len()).map(|n| ph(catalog, base + n)).collect();
        tuples.push(format!("({})", marks.join(", ")));
    }
    let names: Vec<String> = cols.iter().map(|c| q(catalog, c)).collect();
    let sql = format!(
        "INSERT INTO {t} ({}) VALUES {} ON CONFLICT DO NOTHING RETURNING {}",
        names.join(", "),
        tuples.join(", "),
        q(catalog, COL_ID)
    );
    Ok(run(catalog, sql, binds).await?.len() as u64)
}

/// Put backed-up gap hours in; an hour already marked keeps the larger loss.
pub async fn restore_gaps(catalog: &Catalog, gaps: &[(DateTime<Utc>, u64)]) -> Result<()> {
    for (hour, lost) in gaps {
        let t = q(catalog, ACCESS_RECORD_GAPS_TABLE);
        let (h, l) = (q(catalog, COL_HOUR), q(catalog, COL_LOST));
        let sql = format!(
            "INSERT INTO {t} ({h}, {l}) VALUES ({}, {}) \
             ON CONFLICT ({h}) DO UPDATE SET {l} = CASE WHEN {t}.{l} > excluded.{l} \
             THEN {t}.{l} ELSE excluded.{l} END",
            ph(catalog, 1),
            ph(catalog, 2)
        );
        run(catalog, sql, vec![Value::Timestamp(*hour), int(*lost)]).await?;
    }
    Ok(())
}

/// Delete the records of `table`, or of `user`, or both; how many went.
pub async fn delete(catalog: &Catalog, table: Option<&str>, user: Option<Uuid>) -> Result<u64> {
    if table.is_none() && user.is_none() {
        return Err(Error::invalid(
            "say whose access records to delete: a table's, an account's, or both",
        ));
    }
    if catalog.get(ACCESS_RECORDS_TABLE)?.is_none() {
        return Ok(0);
    }
    let mut wheres = Vec::new();
    let mut binds = Vec::new();
    if let Some(table) = table {
        binds.push(Value::Text(table.to_owned()));
        wheres.push(format!(
            "{} = {}",
            q(catalog, COL_TABLE),
            ph(catalog, binds.len())
        ));
    }
    if let Some(user) = user {
        binds.push(Value::Uuid(user));
        wheres.push(format!(
            "{} = {}",
            q(catalog, COL_USER),
            ph(catalog, binds.len())
        ));
    }
    let sql = format!(
        "DELETE FROM {t} WHERE {wh} RETURNING {id}",
        t = q(catalog, ACCESS_RECORDS_TABLE),
        wh = wheres.join(" AND "),
        id = q(catalog, COL_ID),
    );
    Ok(run(catalog, sql, binds).await?.len() as u64)
}

/// Delete what retention says may go at `now`: a table's records past its own
/// `keep_days`, every other table's past `default_days` (`None` keeps them),
/// and the gaps past `default_days`. How many records went.
pub async fn prune(
    catalog: &Catalog,
    now: DateTime<Utc>,
    default_days: Option<u64>,
) -> Result<u64> {
    if catalog.get(ACCESS_RECORDS_TABLE)?.is_none() {
        return Ok(0);
    }
    let cutoff = |days: i64| hour_of(now - TimeDelta::days(days.min(1_000_000)));
    let t = q(catalog, ACCESS_RECORDS_TABLE);
    let (hour, table_col, id) = (
        q(catalog, COL_HOUR),
        q(catalog, COL_TABLE),
        q(catalog, COL_ID),
    );
    let mut own: Vec<(String, i64)> = Vec::new();
    for table in catalog.tables()? {
        if access_records_enabled(&table.attributes) {
            if let Some(days) = access_records_keep_days(&table.attributes) {
                own.push((table.name.clone(), days));
            }
        }
    }
    let mut gone = 0u64;
    for (name, days) in &own {
        let sql = format!(
            "DELETE FROM {t} WHERE {table_col} = {p1} AND {hour} < {p2} RETURNING {id}",
            p1 = ph(catalog, 1),
            p2 = ph(catalog, 2),
        );
        gone += run(
            catalog,
            sql,
            vec![Value::Text(name.clone()), Value::Timestamp(cutoff(*days))],
        )
        .await?
        .len() as u64;
    }
    if let Some(days) = default_days
        .and_then(|d| i64::try_from(d).ok())
        .filter(|d| *d > 0)
    {
        let mut binds = vec![Value::Timestamp(cutoff(days))];
        let mut not_in = String::new();
        if !own.is_empty() {
            let phs: Vec<String> = own
                .iter()
                .map(|(name, _)| {
                    binds.push(Value::Text(name.clone()));
                    ph(catalog, binds.len())
                })
                .collect();
            not_in = format!(" AND {table_col} NOT IN ({})", phs.join(", "));
        }
        let sql = format!(
            "DELETE FROM {t} WHERE {hour} < {p1}{not_in} RETURNING {id}",
            p1 = ph(catalog, 1),
        );
        gone += run(catalog, sql, binds).await?.len() as u64;
        if catalog.get(ACCESS_RECORD_GAPS_TABLE)?.is_some() {
            let sql = format!(
                "DELETE FROM {g} WHERE {hour} < {p1}",
                g = q(catalog, ACCESS_RECORD_GAPS_TABLE),
                p1 = ph(catalog, 1),
            );
            run(catalog, sql, vec![Value::Timestamp(cutoff(days))]).await?;
        }
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_names_a_query_reads_from() {
        let names = |sql| super::names_after_from(sql);
        assert_eq!(
            names("select id, name from orders where id = $1"),
            ["orders"]
        );
        assert_eq!(
            names("SELECT o.id FROM public.orders o WHERE o.x = 'from people'"),
            ["orders"]
        );
        assert_eq!(
            names("select * from \"Orders\" join items i on i.order_id = id -- from staff"),
            ["Orders", "items"]
        );
        assert_eq!(
            names("with x as (select * from orders) select id from x /* join people */"),
            ["orders", "x"]
        );
        assert_eq!(
            names("select count(*) from lateral f(1), only orders"),
            ["f", "orders"]
        );
        assert_eq!(
            names("select a.id, b.x from orders a, people b"),
            ["orders", "people"]
        );
        assert_eq!(
            names("select id, (select max(x) from items) from orders where f(a, b)"),
            ["items", "orders"]
        );
        assert!(names("select 1").is_empty());
    }

    use super::*;

    #[test]
    fn switching_off_removes_the_settings() {
        let mut attrs = Attrs::new();
        assert!(!access_records_enabled(&attrs));
        set_access_records_enabled(&mut attrs, true);
        set_access_records_min_role(&mut attrs, Role::try_from(40u8).unwrap());
        set_access_records_keep_days(&mut attrs, 30);
        assert!(access_records_enabled(&attrs));
        assert_eq!(i64::from(access_records_min_role(&attrs)), 40);
        assert_eq!(access_records_keep_days(&attrs), Some(30));
        set_access_records_enabled(&mut attrs, false);
        assert!(attrs.is_empty());
        assert!(access_records_min_role(&attrs).is_admin());
    }

    #[test]
    fn the_buffer_merges_an_hour_and_loses_past_its_bound() {
        let recorder = AccessRecorder::with_capacity(2);
        let at = DateTime::parse_from_rfc3339("2026-12-28T10:15:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let reads = |user| Reads {
            table: "t",
            user_id: user,
            way: Way::List,
            application_id: None,
            route: None,
            request_id: None,
            at,
        };
        let user = Uuid::new_v4();
        recorder.push(
            reads(user),
            &mut ["1".to_owned(), "2".to_owned()].into_iter(),
        );
        recorder.push(
            reads(user),
            &mut ["1".to_owned(), "3".to_owned()].into_iter(),
        );
        let buffer = recorder.take();
        assert_eq!(buffer.records.len(), 2);
        let one = buffer
            .records
            .iter()
            .find(|(k, _)| k.row_key == "1")
            .unwrap();
        assert_eq!(one.1.reads, 2);
        assert_eq!(one.0.hour.to_rfc3339(), "2026-12-28T10:00:00+00:00");
        assert_eq!(buffer.lost.values().sum::<u64>(), 1);
        assert_eq!(recorder.lost(), 1);
    }

    /// The cost budget (§14.13): recording a row stays cheap enough that a
    /// 1,000-row list pays milliseconds. The bound is loose enough for a loaded
    /// debug build; the number measured is printed.
    #[test]
    fn recording_a_row_costs_microseconds() {
        let recorder = AccessRecorder::with_capacity(BUFFER_CAPACITY);
        let user = Uuid::new_v4();
        let keys: Vec<String> = (0..1000).map(|n| n.to_string()).collect();
        let start = std::time::Instant::now();
        for _ in 0..50 {
            let reads = Reads {
                table: "patients",
                user_id: user,
                way: Way::List,
                application_id: None,
                route: Some("GET /api/patients".into()),
                request_id: Some("r".into()),
                at: Utc::now(),
            };
            recorder.push(reads, &mut keys.iter().cloned());
        }
        let per_row = start.elapsed() / 50_000;
        println!("access records: {per_row:?} per row");
        assert!(per_row < Duration::from_micros(10), "{per_row:?} per row");
    }
}
