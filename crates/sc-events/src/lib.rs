//! Security events: what a monitor (BoxKeeper, a SIEM, an operator with
//! `journalctl`) needs to see an attack, as **one JSON object per line on
//! stderr** (TODO-security-monitoring Part I §3, decision D3).
//!
//! ```json
//! {"feldspar_event":1,"type":"login_failed","time":"2026-12-28T10:15:02.120Z","client":"203.0.113.7","route":"/api/login","status":401,"account":"h:5b1e…","request_id":"…"}
//! ```
//!
//! The rules, which `docs/SECURITY_EVENTS.md` documents as stable:
//!
//! - `feldspar_event` is the schema version, [`SCHEMA_VERSION`]. Within a
//!   version a field is never renamed or retyped.
//! - Every event goes through [`emit`], never through the ordinary log
//!   macros, so the verbosity cannot switch it off.
//! - An event carries no password, token, cookie, query string, body, row
//!   value, SQL text or bound value. People are named by [`pseudonym`], never by
//!   email: people type passwords into the email box.
//! - Identical events are limited per type and client ([`LIMIT_PER_SECOND`] a
//!   second); what was left out is counted in a `suppressed` event, so a flood of
//!   failed logins cannot fill the disk.
//! - `request_id` is the id of the request the event happened in
//!   ([`with_request_id`]), the same one an error response quotes, so a user's
//!   report, the log and an event meet.
//! - An event never slows or fails what raised it: [`emit`] puts the line on a
//!   bounded queue ([`QUEUE_CAPACITY`]) that one thread writes out, and a line
//!   that finds the queue full is counted and reported in a `dropped` event.
//!   A process that exits soon after raising one calls [`flush`].

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::Duration;

use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;

mod budget;
mod tally;
pub use budget::{DEFAULT_EXPORT_BUDGET, DEFAULT_ROW_BUDGET, set_row_budgets};
pub use tally::{MAX_DISTINCT_RECORDS, SEQUENTIAL_RUN, tally, tally_records};

/// The version of the event schema: the value of every event's `feldspar_event`.
pub const SCHEMA_VERSION: u64 = 1;

/// How many events of one type from one client are written in one second; the
/// rest are counted.
pub const LIMIT_PER_SECOND: u32 = 10;

/// Every event type this build can emit, in the order `docs/SECURITY_EVENTS.md`
/// lists them. A test there checks the two agree, so a new event cannot ship
/// undocumented.
pub const EVENT_TYPES: &[&str] = &[
    "hello",
    "suppressed",
    "dropped",
    "request",
    "login_failed",
    "login_throttled",
    "second_factor_failed",
    "api_token_refused",
    "signup_throttled",
    "reset_throttled",
    "session_started",
    "session_ended",
    "login",
    "admin_created",
    "role_changed",
    "user_disabled",
    "second_factor_changed",
    "api_token_created",
    "mcp_token_created",
    "module_installed",
    "code_changed",
    "config_changed",
    "db_error",
    "query_fingerprint",
    "query_count",
    "read_volume",
    "outbound",
    "statement_slow",
    "row_budget_exceeded",
    "access_records_changed",
    "access_records_read",
    "access_records_deleted",
    "sessions_revoked",
    "app_switch_changed",
    "bus_resync",
];

/// How many lines may wait for the writer thread. Past it a line is dropped
/// and counted ([`emit`]): a journal that stalls must not stall a request.
pub const QUEUE_CAPACITY: usize = 10_000;

/// Longest `route` an event carries, in bytes: enough to recognise a scanner's
/// probe, not enough to log a payload.
pub const MAX_ROUTE_BYTES: usize = 200;

/// What the request being served is, for the events raised while serving it.
#[derive(Debug, Clone)]
struct RequestScope {
    id: String,
    /// The path, through [`route_for_log`].
    route: Option<String>,
    /// The client's address, as the trusted proxies let it be known.
    client: Option<String>,
    /// The application the request reached, once the router knows
    /// ([`set_request_app`]).
    app: Arc<Mutex<Option<String>>>,
    /// The id of the account the request was authenticated as, once a
    /// credential has been checked ([`set_request_actor`]).
    actor: Arc<Mutex<Option<String>>>,
}

tokio::task_local! {
    /// The request this task is serving.
    static REQUEST: RequestScope;
}

/// Run `fut` as the request `id`: [`request_id`] reads it anywhere below,
/// across awaits.
pub async fn with_request_id<F: Future>(id: String, fut: F) -> F::Output {
    let scope = RequestScope {
        id,
        route: None,
        client: None,
        app: Default::default(),
        actor: Default::default(),
    };
    REQUEST.scope(scope, fut).await
}

/// Run `fut` as the request `id` for `path` from `client`: events raised below
/// carry all three, the path without its query ([`route_for_log`]).
pub async fn with_request<F: Future>(
    id: String,
    path: &str,
    client: Option<String>,
    fut: F,
) -> F::Output {
    let scope = RequestScope {
        id,
        route: Some(route_for_log(path)),
        client,
        app: Default::default(),
        actor: Default::default(),
    };
    REQUEST.scope(scope, fut).await
}

/// The client of the request being served, when there is one and its address
/// is known.
pub fn request_client() -> Option<String> {
    REQUEST.try_with(|r| r.client.clone()).ok().flatten()
}

/// Name the application the request being served reached: its subdomain, which
/// every event raised for the rest of the request carries as `app`. Outside a
/// request, nothing.
pub fn set_request_app(app: &str) {
    let _ = REQUEST.try_with(|r| {
        *r.app.lock().unwrap_or_else(|p| p.into_inner()) = Some(app.to_owned());
    });
}

/// The application the request being served reached, once it is known.
pub fn request_app() -> Option<String> {
    REQUEST
        .try_with(|r| r.app.lock().unwrap_or_else(|p| p.into_inner()).clone())
        .ok()
        .flatten()
}

/// Name the account the request being served is authenticated as, by the id
/// of its row: what an administration event's `by` is made from
/// ([`emit_by`]). Set where a credential is verified; outside a request,
/// nothing.
pub fn set_request_actor(user_id: &str) {
    let _ = REQUEST.try_with(|r| {
        *r.actor.lock().unwrap_or_else(|p| p.into_inner()) = Some(user_id.to_owned());
    });
}

/// The pseudonym of the account the request being served is authenticated
/// as, when there is one and a pseudonym key is set.
pub fn request_actor() -> Option<String> {
    let id = REQUEST
        .try_with(|r| r.actor.lock().unwrap_or_else(|p| p.into_inner()).clone())
        .ok()
        .flatten()?;
    pseudonym(&Subject::User(&id))
}

/// The pseudonym of the account with this id, for an event's `account`.
pub fn account(user_id: &str) -> Option<String> {
    pseudonym(&Subject::User(user_id))
}

/// The id of the request being served, when there is one.
pub fn request_id() -> Option<String> {
    REQUEST.try_with(|r| r.id.clone()).ok()
}

/// The route of the request being served, when there is one.
pub fn request_route() -> Option<String> {
    REQUEST.try_with(|r| r.route.clone()).ok().flatten()
}

/// A new request id: 16 hex digits, unique within this process and unlikely to
/// repeat across processes. Not a secret; it is quoted to users.
pub fn new_request_id() -> String {
    static PREFIX: OnceLock<u32> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let prefix = *PREFIX.get_or_init(|| {
        let mut bytes = [0u8; 4];
        // Without randomness the ids are still unique within the process.
        let _ = getrandom::fill(&mut bytes);
        u32::from_le_bytes(bytes)
    });
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix:08x}{:08x}", n & 0xffff_ffff)
}

/// The path an event names for a request with no matched route: the path
/// without its query string, cut to [`MAX_ROUTE_BYTES`] at a character
/// boundary.
pub fn route_for_log(path: &str) -> String {
    let path = path.split_once('?').map_or(path, |(p, _)| p);
    if path.len() <= MAX_ROUTE_BYTES {
        return path.to_owned();
    }
    let mut end = MAX_ROUTE_BYTES;
    while !path.is_char_boundary(end) {
        end -= 1;
    }
    path[..end].to_owned()
}

/// Build an event's fields: `fields!{ "client" => ip, "status" => 401 }`.
#[macro_export]
macro_rules! fields {
    ($($key:expr => $value:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut map = ::serde_json::Map::new();
        $( map.insert(($key).to_string(), ::serde_json::json!($value)); )*
        map
    }};
}

/// Write one security event of `kind` with `fields`.
///
/// `client`, when present, is the key the limiter counts by together with the
/// type. A field whose value is `null` is left out. Never fails and never
/// blocks for longer than a mutex held to count.
pub fn emit(kind: &str, mut fields: Map<String, Value>) {
    // The request's own client, when the caller did not name one.
    if fields.get("client").is_none_or(Value::is_null) {
        if let Some(client) = request_client() {
            fields.insert("client".into(), Value::from(client));
        }
    }
    let client = fields
        .get("client")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let now = chrono::Utc::now();
    match limiter().admit(kind, &client, now.timestamp()) {
        Admit::Write { suppressed_before } => {
            if suppressed_before > 0 {
                write(
                    "suppressed",
                    fields! { "of" => kind, "client" => client, "count" => suppressed_before },
                    now,
                );
            }
            write(kind, fields, now);
        }
        Admit::Suppress => {}
    }
}

/// [`emit`] for an act of administration: `by` is the pseudonym of the
/// account the request was authenticated as ([`set_request_actor`]), unless
/// the caller named one. Without a request (the `feldspar` command run on the
/// host) there is no `by`, and no `request_id` either.
pub fn emit_by(kind: &str, mut fields: Map<String, Value>) {
    if fields.get("by").is_none_or(Value::is_null) {
        if let Some(by) = request_actor() {
            fields.insert("by".into(), Value::from(by));
        }
    }
    emit(kind, fields);
}

/// A `code_changed` event (SM6.1): code the server runs was saved or deleted.
/// `kind` is what holds it (`trigger`, `code_library`, `custom_query`), `id`
/// the object's id or name — never its text — `change` is `saved` or
/// `deleted`, and `app_id` the application it belongs to, when it belongs to
/// one.
pub fn code_changed(kind: &str, id: &str, change: &str, app_id: Option<&str>) {
    emit_by(
        "code_changed",
        fields! { "kind" => kind, "id" => id, "change" => change, "app_id" => app_id },
    );
}

/// A `config_changed` event (SM6.2): what an application serves has changed,
/// so new query fingerprints and new routes from here on are expected rather
/// than suspicious. `cause` says what changed (`deployment`, `application`,
/// `trigger`, `code_library`, `schema`), `app` the application's subdomain
/// when there is one, and `routes` the paths affected when fewer than the
/// whole app.
pub fn config_changed(cause: &str, app: Option<&str>, routes: &[String]) {
    let routes = (!routes.is_empty()).then_some(routes);
    emit_by(
        "config_changed",
        fields! { "cause" => cause, "app" => app, "routes" => routes },
    );
}

/// Count a statement the database refused as malformed (SM6.3): SQLSTATE
/// class `42` (syntax errors, unknown columns and tables, access rule
/// violations) and `22P02` (invalid text representation), which are what an
/// injection probe produces. Only a request's statements are counted, and they
/// are written as one `db_error` per (application, route, SQLSTATE) per minute.
/// Any other SQLSTATE is ignored, so a driver can call this for every error it
/// has a code for.
pub fn db_error(sqlstate: &str) {
    if !(sqlstate.starts_with("42") || sqlstate == "22P02") {
        return;
    }
    let Some(route) = request_route() else {
        return;
    };
    tally(
        "db_error",
        Duration::from_secs(60),
        fields! { "sqlstate" => sqlstate, "app" => request_app(), "route" => route },
        &[("count", 1)],
    );
}

/// Count one read of a table's rows by a request (SM6.7): `ids` are the
/// primary keys of the rows answered, as text. Written as one `read_volume`
/// per (account, application, route, table) per hour, saying how many
/// requests, rows and distinct records, and whether single records were read
/// in sequence by id (`sequential`). Outside a request nothing is counted.
pub fn rows_read(table: &str, user_id: Option<&str>, ids: &[String]) {
    volume(
        table,
        user_id,
        ids,
        &[("requests", 1), ("rows", ids.len() as u64)],
    );
}

/// Count one file downloaded from a row's field (SM6.7): an export, so it has
/// a counter of its own (`downloads`) on the same hourly `read_volume` line
/// as the reads, and its row counts among the distinct records.
pub fn file_downloaded(table: &str, user_id: Option<&str>, id: &str) {
    volume(table, user_id, &[id.to_owned()], &[("downloads", 1)]);
}

fn volume(table: &str, user_id: Option<&str>, ids: &[String], add: &[(&str, u64)]) {
    let Some(route) = request_route() else {
        return;
    };
    // Without a key an account cannot be named, and a line keyed on none would
    // add every account together: nothing is counted until the server sets one.
    let account = match user_id {
        Some(id) => match self::account(id) {
            Some(pseudonym) => pseudonym,
            None => return,
        },
        None => "anonymous".to_owned(),
    };
    let app = request_app();
    if let Some(app) = &app {
        for (counter, n) in add {
            let budget = match *counter {
                "rows" => budget::Budget::Rows,
                "downloads" => budget::Budget::Exports,
                _ => continue,
            };
            budget::spend(budget, &account, app, *n);
        }
    }
    tally_records(
        "read_volume",
        Duration::from_secs(3600),
        fields! { "account" => account, "app" => app, "route" => route, "table" => table },
        add,
        ids,
    );
}

/// Count one outbound HTTP request to `host` (SM6.9), or with `bytes` the
/// body of an answer read from it. Written as one `outbound` per
/// (application, host) per hour; the application is the request's being
/// served, when there is one.
pub fn outbound(host: &str, requests: u64, bytes: u64) {
    tally(
        "outbound",
        Duration::from_secs(3600),
        fields! { "app" => request_app(), "host" => host.to_ascii_lowercase() },
        &[("requests", requests), ("bytes_received", bytes)],
    );
}

/// Record one run of an authored statement (SM6.5): a custom SQL query or a
/// code body's `db.sql()`. `shape` is its text with the values taken out
/// (`sc_query::sql_shape`), and `source` says which surface it came from
/// (`custom_query`, `code`).
///
/// The shape is not written: its HMAC under the installation's key is, as
/// `q:` and 32 hex digits, so a fingerprint does not reveal the statement. The
/// first time an (application, route, fingerprint) is seen since the start, a
/// `query_fingerprint` event says so; every run is counted in an hourly
/// `query_count`. Without a key (before the server has set one) nothing is
/// recorded.
pub fn query_fingerprint(shape: &str, source: &str) {
    let Some(fingerprint) = statement_fingerprint(shape) else {
        return;
    };
    let app = request_app();
    let route = request_route();
    let first = {
        static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
        let mut seen = SEEN
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let key = format!(
            "{}\0{}\0{fingerprint}",
            app.as_deref().unwrap_or_default(),
            route.as_deref().unwrap_or_default()
        );
        // Bounded: past it, a shape is counted but no longer announced, and
        // the counts still carry it.
        seen.len() < SEEN_CAPACITY && seen.insert(key)
    };
    if first {
        emit(
            "query_fingerprint",
            fields! { "fingerprint" => fingerprint.as_str(), "source" => source },
        );
    }
    tally(
        "query_count",
        Duration::from_secs(3600),
        fields! {
            "fingerprint" => fingerprint,
            "source" => source,
            "app" => app,
            "route" => route,
        },
        &[("count", 1)],
    );
}

/// The time past which a statement run for an application's request is
/// reported as `statement_slow` (SM7.1), in milliseconds: 30 s unless the
/// server set another ([`set_slow_statement`]).
static SLOW_STATEMENT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(DEFAULT_SLOW_STATEMENT_MS);

/// The default for [`set_slow_statement`]: the `statement_timeout` a later
/// release will enforce on an application's requests.
pub const DEFAULT_SLOW_STATEMENT: Duration = Duration::from_millis(DEFAULT_SLOW_STATEMENT_MS);
const DEFAULT_SLOW_STATEMENT_MS: u64 = 30_000;

/// Set the time past which a statement run for an application's request is
/// reported ([`statement_ran`]).
pub fn set_slow_statement(limit: Duration) {
    SLOW_STATEMENT_MS.store(
        u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Report a statement that took `elapsed` (SM7.1, release 1: log only). Past
/// the limit, and only for a statement run while an application's request is
/// served (not admin work, migrations, backups or background tasks, which have
/// no application), it writes `statement_slow` and a warning saying the
/// statement would have been stopped once the limit is enforced. `shape`
/// gives the statement's shape (`sc_query::sql_shape`), asked only for a slow
/// one, and used only for its fingerprint: it is never written.
pub fn statement_ran(shape: impl FnOnce() -> String, elapsed: Duration) {
    let limit = SLOW_STATEMENT_MS.load(std::sync::atomic::Ordering::Relaxed);
    let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    if ms <= limit {
        return;
    }
    let Some(app) = request_app() else {
        return;
    };
    let route = request_route();
    sc_log::log_warn!(
        "a statement for application {app}{} took {ms} ms; once statement_timeout is enforced \
         it would be stopped at {limit} ms",
        route
            .as_deref()
            .map(|r| format!(" ({r})"))
            .unwrap_or_default()
    );
    emit(
        "statement_slow",
        fields! {
            "app" => app,
            "route" => route,
            "elapsed_ms" => ms,
            "limit_ms" => limit,
            "fingerprint" => statement_fingerprint(&shape()),
            "enforced" => false,
        },
    );
}

/// How many (application, route, fingerprint) triples a process remembers
/// having announced.
const SEEN_CAPACITY: usize = 100_000;

/// `q:` and the HMAC of `shape` under this process's key.
fn statement_fingerprint(shape: &str) -> Option<String> {
    let guard = key_slot().read().unwrap_or_else(|p| p.into_inner());
    let key = guard.as_deref()?;
    #[allow(clippy::expect_used)]
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(b"statement:");
    mac.update(shape.as_bytes());
    let digest = mac.finalize().into_bytes();
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("q:{hex}"))
}

/// Write one event without the limiter: for the access log, whose volume is
/// the traffic's and which is on only when asked for (SM1.4).
pub fn emit_unlimited(kind: &str, fields: Map<String, Value>) {
    write(kind, fields, chrono::Utc::now());
}

/// Serialise and write one event, bypassing the limiter.
fn write(kind: &str, mut fields: Map<String, Value>, now: chrono::DateTime<chrono::Utc>) {
    // A type nobody documented is a type a reader of the log cannot act on.
    debug_assert!(
        EVENT_TYPES.contains(&kind),
        "security event `{kind}` is not in EVENT_TYPES (and docs/SECURITY_EVENTS.md)"
    );
    if let Some(route) = request_route() {
        fields.entry("route").or_insert(Value::from(route));
    }
    if let Some(app) = request_app() {
        fields.entry("app").or_insert(Value::from(app));
    }
    deliver(line(kind, fields, now, request_id()));
}

/// The lines waiting for the writer thread, and what was dropped.
#[derive(Default)]
struct Queue {
    state: Mutex<QueueState>,
    /// The writer waits on it for lines.
    ready: Condvar,
    /// [`flush`] waits on it for the queue to empty.
    drained: Condvar,
}

#[derive(Default)]
struct QueueState {
    lines: VecDeque<String>,
    /// Lines left out because the queue was full, not yet reported.
    dropped: u64,
    /// Whether the writer holds lines it has taken but not yet written.
    writing: bool,
}

/// The queue once [`queue`] has made it.
static QUEUE: OnceLock<Option<&'static Queue>> = OnceLock::new();

/// The queue, with its writer thread started the first time; `None` when no
/// thread could be started, so lines are written where they are raised.
fn queue() -> Option<&'static Queue> {
    *QUEUE.get_or_init(|| {
        let queue: &'static Queue = Box::leak(Box::default());
        std::thread::Builder::new()
            .name("feldspar-events".into())
            .spawn(move || writer(queue))
            .ok()
            .map(|_| queue)
    })
}

/// Hand `line` to the writer thread, or count it when the queue is full.
fn deliver(line: String) {
    // A test capturing this thread's lines must see them on this thread.
    if sc_log::capturing() {
        sc_log::write_unconditional(line);
        return;
    }
    match queue() {
        Some(queue) => push(queue, line),
        None => sc_log::write_unconditional(line),
    }
}

/// Queue `line` on `queue`, or count it when the queue is full. Never waits
/// for the writer, only for the mutex the writer holds to swap the queue out.
fn push(queue: &Queue, line: String) {
    let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
    if state.lines.len() >= QUEUE_CAPACITY {
        state.dropped += 1;
    } else {
        state.lines.push_back(line);
    }
    drop(state);
    queue.ready.notify_one();
}

/// The writer thread: everything queued, in order, then a `dropped` event for
/// what did not fit.
fn writer(queue: &'static Queue) {
    let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        while state.lines.is_empty() && state.dropped == 0 {
            state.writing = false;
            queue.drained.notify_all();
            state = queue.ready.wait(state).unwrap_or_else(|p| p.into_inner());
        }
        let lines = std::mem::take(&mut state.lines);
        let dropped = std::mem::take(&mut state.dropped);
        state.writing = true;
        drop(state);
        for line in lines {
            sc_log::write_unconditional(line);
        }
        if dropped > 0 {
            sc_log::write_unconditional(dropped_line(dropped, chrono::Utc::now()));
        }
        state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
    }
}

/// The `dropped` event for `count` lines the full queue left out.
fn dropped_line(count: u64, now: chrono::DateTime<chrono::Utc>) -> String {
    line("dropped", fields! { "count" => count }, now, None)
}

/// Wait, at most `timeout`, until every event raised so far is written: for a
/// process about to exit (a `feldspar` command, a server that has stopped).
/// Answers whether the queue emptied in time.
pub fn flush(timeout: Duration) -> bool {
    // The counts not yet written go first, so they are among what is waited for.
    tally::roll(chrono::Utc::now().timestamp(), true);
    let Some(queue) = QUEUE.get().copied().flatten() else {
        return true;
    };
    let deadline = std::time::Instant::now() + timeout;
    let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
    while !state.lines.is_empty() || state.dropped > 0 || state.writing {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        state = queue
            .drained
            .wait_timeout(state, left)
            .unwrap_or_else(|p| p.into_inner())
            .0;
    }
    true
}

/// The line for one event: the marker first, so `grep '"feldspar_event"'` finds
/// it, then the type, time and request id, then the fields. `serde_json`
/// escapes quotes, newlines and control characters, so whatever a client chose
/// to send stays inside one line.
pub fn line(
    kind: &str,
    fields: Map<String, Value>,
    now: chrono::DateTime<chrono::Utc>,
    request_id: Option<String>,
) -> String {
    let mut out = Map::new();
    out.insert("feldspar_event".into(), Value::from(SCHEMA_VERSION));
    out.insert("type".into(), Value::from(kind));
    out.insert(
        "time".into(),
        Value::from(now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
    );
    for (key, value) in fields {
        if value.is_null() || out.contains_key(&key) {
            continue;
        }
        out.insert(key, value);
    }
    if let Some(id) = request_id {
        out.entry("request_id").or_insert(Value::from(id));
    }
    Value::Object(out).to_string()
}

/// Whether one event is written.
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    /// Write it, after a `suppressed` event if this key lost any in its last
    /// second.
    Write { suppressed_before: u64 },
    /// Count it and write nothing.
    Suppress,
}

/// Per (type, client): the second being counted, how many were written in it,
/// and how many were left out since the last written one.
#[derive(Default)]
struct Limiter {
    seen: Mutex<HashMap<(String, String), Counted>>,
}

/// One (type, client) pair's second, written count and left-out count.
type Counted = (i64, u32, u64);

/// Most keys the limiter holds before it forgets the ones from earlier seconds.
const MAX_KEYS: usize = 10_000;

impl Limiter {
    fn admit(&self, kind: &str, client: &str, second: i64) -> Admit {
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        if seen.len() >= MAX_KEYS {
            seen.retain(|_, (at, _, suppressed)| *at == second || *suppressed > 0);
        }
        let entry = seen
            .entry((kind.to_owned(), client.to_owned()))
            .or_insert((second, 0, 0));
        if entry.0 != second {
            entry.0 = second;
            entry.1 = 0;
        }
        if entry.1 >= LIMIT_PER_SECOND {
            entry.2 += 1;
            return Admit::Suppress;
        }
        entry.1 += 1;
        let suppressed_before = std::mem::take(&mut entry.2);
        Admit::Write { suppressed_before }
    }
}

fn limiter() -> &'static Limiter {
    static LIMITER: OnceLock<Limiter> = OnceLock::new();
    LIMITER.get_or_init(Limiter::default)
}

/// The installation's pseudonym key (decision D7), set once the database has
/// been read.
fn key_slot() -> &'static RwLock<Option<Vec<u8>>> {
    static KEY: OnceLock<RwLock<Option<Vec<u8>>>> = OnceLock::new();
    KEY.get_or_init(|| RwLock::new(None))
}

/// Make `key` the pseudonym key of this process.
pub fn set_pseudonym_key(key: Vec<u8>) {
    *key_slot().write().unwrap_or_else(|p| p.into_inner()) = Some(key);
}

/// Whether a pseudonym key has been set.
pub fn has_pseudonym_key() -> bool {
    key_slot()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .is_some()
}

/// What a person is named by in events (decision D7): `h:` and the first 16
/// bytes of HMAC-SHA-256 under the installation's key, in hex.
pub fn pseudonym_with(key: &[u8], subject: &Subject<'_>) -> String {
    #[allow(clippy::expect_used)]
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    match subject {
        Subject::User(id) => {
            mac.update(b"user:");
            mac.update(id.as_bytes());
        }
        Subject::Typed(email) => {
            mac.update(b"email:");
            mac.update(email.trim().to_lowercase().as_bytes());
        }
    }
    let digest = mac.finalize().into_bytes();
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("h:{hex}")
}

/// Who a pseudonym is of.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    /// A user, by the id of their row.
    User(&'a str),
    /// What was typed into an email box, for a sign-in that matched nobody (or
    /// somebody): lower-cased and trimmed, so one person typing their address
    /// twice gets one pseudonym.
    Typed(&'a str),
}

/// [`pseudonym_with`] under this process's key; `None` before one is set.
pub fn pseudonym(subject: &Subject<'_>) -> Option<String> {
    key_slot()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .as_deref()
        .map(|key| pseudonym_with(key, subject))
}

/// A new random pseudonym key: 32 bytes.
pub fn new_pseudonym_key() -> Vec<u8> {
    let mut key = vec![0u8; 32];
    if getrandom::fill(&mut key).is_err() {
        // No randomness: a key from the clock is weaker but still per
        // installation; the caller stores it, so it is made once.
        let nanos = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        key[..8].copy_from_slice(&nanos.to_le_bytes());
    }
    key
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// The one pseudonym key every test here sets: the key is global, and a
    /// test that set its own would change another's pseudonyms mid-run.
    const TEST_KEY: &[u8] = b"sc-events tests";

    fn at() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-12-28T10:15:02.120Z")
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    /// SM1.1: a path a client chose, with quotes, newlines and control
    /// characters, stays one valid JSON line.
    #[test]
    fn a_hostile_path_stays_one_valid_json_line() {
        let path = "/a\"b\nc\r\u{1b}[31m\u{0}d\\e\u{2028}";
        let out = line(
            "request",
            fields! { "route" => path, "status" => 404 },
            at(),
            Some("abc".into()),
        );
        assert!(!out.contains('\n') && !out.contains('\r'), "{out}");
        assert!(!out.contains('\u{1b}') && !out.contains('\u{0}'), "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["route"], path);
        assert_eq!(parsed["feldspar_event"], 1);
        assert_eq!(parsed["type"], "request");
        assert_eq!(parsed["time"], "2026-12-28T10:15:02.120Z");
        assert_eq!(parsed["request_id"], "abc");
        assert!(out.starts_with("{\"feldspar_event\":1,"), "{out}");
    }

    #[test]
    fn a_field_cannot_overwrite_the_marker_and_nulls_are_left_out() {
        let out = line(
            "login_failed",
            fields! { "feldspar_event" => 99, "type" => "x", "app" => Value::Null },
            at(),
            None,
        );
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["feldspar_event"], 1);
        assert_eq!(parsed["type"], "login_failed");
        assert!(parsed.get("app").is_none());
        assert!(parsed.get("request_id").is_none());
    }

    /// SM6: a full queue drops and counts instead of waiting, and the count
    /// becomes one `dropped` event.
    #[test]
    fn a_full_queue_counts_what_it_drops() {
        let queue = Queue::default();
        for n in 0..(QUEUE_CAPACITY + 3) {
            push(&queue, format!("line {n}"));
        }
        let state = queue.state.lock().unwrap();
        assert_eq!(state.lines.len(), QUEUE_CAPACITY);
        assert_eq!(state.dropped, 3);
        assert_eq!(state.lines.front().map(String::as_str), Some("line 0"));
        let dropped: Value = serde_json::from_str(&dropped_line(3, at())).unwrap();
        assert_eq!(dropped["type"], "dropped");
        assert_eq!(dropped["count"], 3);
    }

    /// SM6's budget: raising an event costs under 1 % of a request. A quick
    /// request is served in about 2 ms, so an event may take 20 µs; raising
    /// one only formats a line and queues it, which takes far less, even in a
    /// debug build. The best of many short batches is what counts: the others
    /// include whatever else the machine was running (the rest of the suite).
    #[test]
    fn raising_an_event_stays_within_the_request_budget() {
        assert!(!sc_log::capturing());
        let batch = 50;
        let each = (0..40)
            .map(|_| {
                let started = std::time::Instant::now();
                for n in 0..batch {
                    emit_unlimited(
                        "request",
                        fields! { "route" => "/budget", "status" => 200, "duration_ms" => n },
                    );
                }
                started.elapsed() / batch
            })
            .min()
            .unwrap();
        assert!(
            flush(Duration::from_secs(10)),
            "the writer did not catch up"
        );
        assert!(each < Duration::from_micros(20), "{each:?} an event");
    }

    /// SM6.1: an act of administration names who did it, by the pseudonym of
    /// the account the request was authenticated as.
    #[tokio::test]
    async fn an_administration_event_names_the_request_s_account() {
        set_pseudonym_key(TEST_KEY.to_vec());
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        with_request("r1".into(), "/api/users", None, async {
            emit_by(
                "role_changed",
                fields! { "account" => account("7"), "from" => 80, "to" => 1 },
            );
            set_request_actor("42");
            emit_by(
                "role_changed",
                fields! { "account" => account("7"), "from" => 80, "to" => 1 },
            );
        })
        .await;
        let lines: Vec<Value> = sc_log::capture::take()
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].get("by").is_none(), "no credential checked yet");
        assert_eq!(lines[1]["by"], Value::from(account("42")));
        assert_ne!(lines[1]["by"], lines[1]["account"]);
        assert_eq!(lines[1]["route"], "/api/users");
    }

    #[tokio::test]
    async fn malformed_statements_are_counted_per_route_and_minute() {
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        with_request("r2".into(), "/api/probe", None, async {
            set_request_app("probed");
            for _ in 0..3 {
                db_error("42601");
            }
            db_error("22P02");
            // A unique violation is a user's mistake, not a probe.
            db_error("23505");
        })
        .await;
        // Outside a request (a boot step probing for a table): not counted.
        db_error("42P01");
        assert!(
            sc_log::capture::take().is_empty(),
            "nothing is written before the minute ends"
        );
        tally::roll_where(chrono::Utc::now().timestamp() + 120, false, |key| {
            key["route"] == "/api/probe"
        });
        let lines: Vec<Value> = sc_log::capture::take()
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|l| l["route"] == "/api/probe")
            .collect();
        let mut counts: Vec<(String, u64)> = lines
            .iter()
            .map(|l| {
                assert_eq!(l["type"], "db_error");
                assert_eq!(l["app"], "probed");
                assert!(
                    l["since"]
                        .as_str()
                        .is_some_and(|s| s.ends_with(":00+00:00"))
                );
                (
                    l["sqlstate"].as_str().unwrap().to_owned(),
                    l["count"].as_u64().unwrap(),
                )
            })
            .collect();
        counts.sort();
        assert_eq!(counts, [("22P02".into(), 1), ("42601".into(), 3)]);
    }

    #[test]
    fn a_count_is_written_when_its_key_comes_back_in_a_later_window() {
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        let key = || fields! { "route" => "/later-window" };
        tally::tally_at(
            "db_error",
            Duration::from_secs(60),
            key(),
            &[("count", 2)],
            None,
            600,
        );
        tally::tally_at(
            "db_error",
            Duration::from_secs(60),
            key(),
            &[("count", 1)],
            None,
            659,
        );
        assert!(sc_log::capture::take().is_empty());
        tally::tally_at(
            "db_error",
            Duration::from_secs(60),
            key(),
            &[("count", 5)],
            None,
            660,
        );
        let lines = sc_log::capture::take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(line["count"], 3);
        assert_eq!(line["since"], "1970-01-01T00:10:00+00:00");
    }

    /// SM6.7: one hourly line per account, route and table; a count through
    /// ids is `sequential`, a list of the same rows is not.
    #[tokio::test]
    async fn reads_are_counted_per_hour_with_distinct_records_and_sequences() {
        set_pseudonym_key(TEST_KEY.to_vec());
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        let ids = |r: std::ops::Range<i64>| r.map(|n| n.to_string()).collect::<Vec<_>>();
        with_request("v1".into(), "/api/volume-counted", None, async {
            // Someone counting through ids, one request each…
            for n in 100..100 + i64::from(SEQUENTIAL_RUN) {
                rows_read("books", Some("7"), &ids(n..n + 1));
            }
            file_downloaded("books", Some("7"), "100");
            // …and someone listing the same rows a page at a time.
            rows_read("books", Some("8"), &ids(100..110));
            rows_read("books", Some("8"), &ids(110..120));
            rows_read("books", None, &[]);
        })
        .await;
        rows_read("books", Some("7"), &ids(1..2)); // not in a request
        assert!(
            sc_log::capture::take().is_empty(),
            "nothing before the hour ends"
        );
        tally::roll_where(i64::MAX / 2, false, |key| {
            key["route"] == "/api/volume-counted"
        });
        let lines: Vec<Value> = sc_log::capture::take()
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|l| l["type"] == "read_volume")
            .collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        let by = |who: &str| lines.iter().find(|l| l["account"] == who).unwrap();
        let counter = by(&account("7").unwrap());
        assert_eq!(counter["requests"], SEQUENTIAL_RUN);
        assert_eq!(counter["rows"], SEQUENTIAL_RUN);
        assert_eq!(counter["downloads"], 1);
        assert_eq!(counter["distinct_records"], SEQUENTIAL_RUN);
        assert_eq!(counter["longest_sequence"], SEQUENTIAL_RUN);
        assert_eq!(counter["sequential"], true);
        let lister = by(&account("8").unwrap());
        assert_eq!(lister["requests"], 2);
        assert_eq!(lister["rows"], 20);
        assert_eq!(lister["distinct_records"], 20);
        assert_eq!(lister["sequential"], false);
        assert_eq!(by("anonymous")["rows"], 0);
        assert_eq!(counter["table"], "books");
    }

    #[tokio::test]
    async fn an_authored_statement_is_announced_once_per_route_and_then_counted() {
        set_pseudonym_key(TEST_KEY.to_vec());
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        let shape = "select title from books where id = ?";
        with_request("r3".into(), "/api/fingerprinted", None, async {
            for _ in 0..3 {
                query_fingerprint(shape, "custom_query");
            }
            query_fingerprint("select 1", "custom_query");
        })
        .await;
        let announced: Vec<Value> = sc_log::capture::take()
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|l| l["route"] == "/api/fingerprinted")
            .collect();
        assert_eq!(announced.len(), 2, "one per shape: {announced:?}");
        let fingerprint = announced[0]["fingerprint"].as_str().unwrap().to_owned();
        assert!(fingerprint.starts_with("q:") && fingerprint.len() == 34);
        assert!(!announced.iter().any(|l| l.to_string().contains("books")));
        tally::roll_where(i64::MAX / 2, false, |key| {
            key["route"] == "/api/fingerprinted"
        });
        let counts: Vec<Value> = sc_log::capture::take()
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|l| l["type"] == "query_count" && l["fingerprint"] == fingerprint.as_str())
            .collect();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0]["count"], 3);
    }

    #[test]
    fn identical_events_are_limited_and_counted() {
        let limiter = Limiter::default();
        for _ in 0..LIMIT_PER_SECOND {
            assert_eq!(
                limiter.admit("login_failed", "1.2.3.4", 100),
                Admit::Write {
                    suppressed_before: 0
                }
            );
        }
        assert_eq!(
            limiter.admit("login_failed", "1.2.3.4", 100),
            Admit::Suppress
        );
        assert_eq!(
            limiter.admit("login_failed", "1.2.3.4", 100),
            Admit::Suppress
        );
        // Another client and another type have their own counts.
        assert_eq!(
            limiter.admit("login_failed", "5.6.7.8", 100),
            Admit::Write {
                suppressed_before: 0
            }
        );
        assert_eq!(
            limiter.admit("request", "1.2.3.4", 100),
            Admit::Write {
                suppressed_before: 0
            }
        );
        // The next second writes again, and says how many were left out.
        assert_eq!(
            limiter.admit("login_failed", "1.2.3.4", 101),
            Admit::Write {
                suppressed_before: 2
            }
        );
    }

    #[test]
    fn emitting_writes_a_suppressed_count_once_the_flood_ends() {
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        let client = "198.51.100.77";
        for _ in 0..(LIMIT_PER_SECOND + 5) {
            emit("login_failed", fields! { "client" => client });
        }
        let lines = sc_log::capture::take();
        // Within one second at most the limit is written (a second boundary in
        // the middle can let a second batch through, with a suppressed count).
        let written = lines
            .iter()
            .filter(|l| l.contains("\"login_failed\""))
            .count();
        assert!(written >= LIMIT_PER_SECOND as usize, "{lines:?}");
        assert!(
            written < (LIMIT_PER_SECOND + 5) as usize
                || lines.iter().any(|l| l.contains("suppressed"))
        );
    }

    /// SM1.2: the same input gives the same pseudonym; another installation's
    /// key gives another.
    #[test]
    fn a_pseudonym_is_stable_per_installation_and_differs_between_them() {
        let a = new_pseudonym_key();
        let b = new_pseudonym_key();
        assert_ne!(a, b);
        let user = Subject::User("42");
        assert_eq!(pseudonym_with(&a, &user), pseudonym_with(&a, &user));
        assert_ne!(pseudonym_with(&a, &user), pseudonym_with(&b, &user));
        let p = pseudonym_with(&a, &user);
        assert!(p.starts_with("h:") && p.len() == 34, "{p}");
        // A typed email is normalised, and is not the same as a user id.
        assert_eq!(
            pseudonym_with(&a, &Subject::Typed(" Ann@Example.com ")),
            pseudonym_with(&a, &Subject::Typed("ann@example.com"))
        );
        assert_ne!(
            pseudonym_with(&a, &Subject::Typed("42")),
            pseudonym_with(&a, &Subject::User("42"))
        );
    }

    #[test]
    fn a_route_has_no_query_and_is_cut_short() {
        assert_eq!(route_for_log("/login?next=/x&token=1"), "/login");
        let long = format!("/{}", "é".repeat(300));
        let cut = route_for_log(&long);
        assert!(cut.len() <= MAX_ROUTE_BYTES);
        assert!(cut.starts_with("/é"));
    }

    #[tokio::test]
    async fn the_request_id_follows_the_request_across_awaits() {
        assert_eq!(request_id(), None);
        let id = new_request_id();
        assert_eq!(id.len(), 16);
        assert_ne!(id, new_request_id());
        let seen = with_request_id(id.clone(), async {
            tokio::task::yield_now().await;
            request_id()
        })
        .await;
        assert_eq!(seen, Some(id));
        let (route, client) = with_request(
            "x".into(),
            "/login?password=hunter2",
            Some("192.0.2.1".into()),
            async { (request_route(), request_client()) },
        )
        .await;
        assert_eq!(route.as_deref(), Some("/login"));
        assert_eq!(client.as_deref(), Some("192.0.2.1"));
        // The app, once the router names it, for the rest of the request only.
        let app = with_request("y".into(), "/", None, async {
            assert_eq!(request_app(), None);
            set_request_app("shop");
            tokio::task::yield_now().await;
            request_app()
        })
        .await;
        assert_eq!(app.as_deref(), Some("shop"));
        set_request_app("nowhere");
        assert_eq!(request_app(), None);
    }
}
