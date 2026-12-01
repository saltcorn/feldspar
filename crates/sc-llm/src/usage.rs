//! The usage log (TODO LU1): one `_fd_llm_usage` row per provider call, from
//! wherever it was made — an agent's step, a code body's `llm.*`, a tool's
//! image or speech — queryable by application, user and model with plain SQL.
//!
//! What it replaces is summing `_fd_runs.context->'ledger'`, which sees agent
//! runs only, and an application keeping its own table for the rest.
//!
//! ## Recording never slows or fails the call
//!
//! [`record`] hands the entry to the catalog's [`UsageLog`] and returns: a
//! bounded queue, drained by one task that inserts what it finds in batches.
//! The insert is on its own connection, **outside the caller's transaction**,
//! so a trigger rolled back still leaves the row — the money was spent. A full
//! queue drops the entry with a warning rather than make a model call wait on
//! the database, and a catalog with no log installed (a plain test, a
//! `feldspar` command) records nothing.
//!
//! The log is a typed extension on the catalog ([`Catalog::set_extension`]), so
//! [`Catalog::teardown`] drops it with the other services. The writer holds the
//! catalog only weakly and only while it writes a batch, and ends when the
//! queue closes — which is when the log is dropped.
//!
//! ## What a row says
//!
//! Which call (`provider`, `model`, `kind`), for whom (`application_id`,
//! `user_id`), from where (`source_kind` and `source`: an agent row's source is
//! its run id, so it joins to `_fd_runs`; a code body's is its trigger chain),
//! what it took (the tokens and [`ModelCall::units`]), what it cost (`cost` at
//! the model's prices, NULL when they are unknown — never 0 — and
//! `credits_charged` when it was charged), how long it took, and whether it
//! failed. `name` is who made it — the agent or the trigger — where there is
//! one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sc_catalog::{Catalog, ConstraintKind, DataField, SchemaStep, Table};
use sc_db::{IndexOn, Row, SchemaChange};
use sc_error::{Error, Result};
use sc_query::{Expr, Insert, OrderBy, Select, Source, Statement, Value};
use sc_types::{BasicType, TypeRef};
use serde_json::Value as Json;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::endpoint::ModelCall;
use crate::message::Usage;
use crate::model::ModelKind;

/// Name of the usage table in the primary database.
pub const LLM_USAGE_TABLE: &str = "_fd_llm_usage";

/// How many entries wait for the writer before a new one is dropped.
pub const USAGE_QUEUE_CAPACITY: usize = 4096;

/// The most rows one insert writes.
const BATCH: usize = 256;

pub(crate) const COL_ID: &str = "id";
pub(crate) const COL_NAME: &str = "name";
pub(crate) const COL_DESCRIPTION: &str = "description";
pub(crate) const COL_AT: &str = "at";
pub(crate) const COL_PROVIDER: &str = "provider";
pub(crate) const COL_MODEL: &str = "model";
pub(crate) const COL_KIND: &str = "kind";
pub(crate) const COL_APPLICATION: &str = "application_id";
pub(crate) const COL_USER: &str = "user_id";
pub(crate) const COL_SOURCE_KIND: &str = "source_kind";
pub(crate) const COL_SOURCE: &str = "source";
pub(crate) const COL_INPUT_TOKENS: &str = "input_tokens";
pub(crate) const COL_CACHED_TOKENS: &str = "cached_tokens";
pub(crate) const COL_OUTPUT_TOKENS: &str = "output_tokens";
pub(crate) const COL_UNITS: &str = "units";
pub(crate) const COL_COST: &str = "cost";
pub(crate) const COL_CREDITS: &str = "credits_charged";
pub(crate) const COL_ELAPSED: &str = "elapsed_ms";
pub(crate) const COL_OK: &str = "ok";
pub(crate) const COL_ERROR: &str = "error";
pub(crate) const COL_ATTRIBUTES: &str = "attributes";

/// The columns an insert writes, in [`entry_values`] order.
const COLUMNS: [&str; 21] = [
    COL_ID,
    COL_NAME,
    COL_DESCRIPTION,
    COL_AT,
    COL_PROVIDER,
    COL_MODEL,
    COL_KIND,
    COL_APPLICATION,
    COL_USER,
    COL_SOURCE_KIND,
    COL_SOURCE,
    COL_INPUT_TOKENS,
    COL_CACHED_TOKENS,
    COL_OUTPUT_TOKENS,
    COL_UNITS,
    COL_COST,
    COL_CREDITS,
    COL_ELAPSED,
    COL_OK,
    COL_ERROR,
    COL_ATTRIBUTES,
];

/// The indexes the readers filter by, each led by its filter and ending in the
/// time, so "this app's calls last month" is one range scan.
const INDEXES: [&[&str]; 4] = [
    &[COL_AT],
    &[COL_APPLICATION, COL_AT],
    &[COL_USER, COL_AT],
    &[COL_MODEL, COL_AT],
];

/// What made a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// An agent run: its steps, its summaries, its tools' calls.
    Agent,
    /// A code body's `llm.*` run for a request.
    Code,
    /// A code body's `llm.*` run by a trigger or a workflow step.
    Trigger,
    /// A vector field's automatic embedding.
    Vector,
    /// The LLM translator.
    Translation,
    /// An admin's call from the admin UI (testing a connection).
    Admin,
}

impl SourceKind {
    /// The word stored in `source_kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::Agent => "agent",
            SourceKind::Code => "code",
            SourceKind::Trigger => "trigger",
            SourceKind::Vector => "vector",
            SourceKind::Translation => "translation",
            SourceKind::Admin => "admin",
        }
    }

    /// The kind `name` stores.
    pub fn parse(name: &str) -> Result<SourceKind> {
        Ok(match name {
            "agent" => SourceKind::Agent,
            "code" => SourceKind::Code,
            "trigger" => SourceKind::Trigger,
            "vector" => SourceKind::Vector,
            "translation" => SourceKind::Translation,
            "admin" => SourceKind::Admin,
            other => {
                return Err(Error::invalid(format!(
                    "`{other}` is not a kind of LLM usage source"
                )));
            }
        })
    }
}

/// One provider call, as the usage log records it.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageEntry {
    /// When the call ended.
    pub at: DateTime<Utc>,
    /// The provider's name.
    pub provider: String,
    /// The model's name, as sent on the wire.
    pub model: String,
    /// What kind of call it was.
    pub kind: ModelKind,
    /// The application the request came through, if any.
    pub application_id: Option<Uuid>,
    /// The user it was made for, if anyone.
    pub user_id: Option<Uuid>,
    /// What made it.
    pub source_kind: SourceKind,
    /// Which one: an agent's run id, a code body's trigger chain.
    pub source: Option<String>,
    /// Who made it: the agent's or the trigger's name.
    pub name: Option<String>,
    /// The tokens the provider reported.
    pub usage: Usage,
    /// What was made, as [`ModelCall::units`] counts it; zero for a chat call.
    pub units: u64,
    /// What it cost at the model's prices; `None` when they are unknown.
    pub cost: Option<f64>,
    /// The LLM credits it was charged, when it was charged.
    pub credits_charged: Option<Decimal>,
    /// How long it took, in milliseconds.
    pub elapsed_ms: u64,
    /// Why it failed; `None` for a call that answered.
    pub error: Option<String>,
}

impl UsageEntry {
    fn new(provider: &str, model: &str, kind: ModelKind, source_kind: SourceKind) -> UsageEntry {
        UsageEntry {
            at: Utc::now(),
            provider: provider.to_owned(),
            model: model.to_owned(),
            kind,
            application_id: None,
            user_id: None,
            source_kind,
            source: None,
            name: None,
            usage: Usage::default(),
            units: 0,
            cost: None,
            credits_charged: None,
            elapsed_ms: 0,
            error: None,
        }
    }

    /// A non-chat call, from what it reported.
    pub fn of_call(call: &ModelCall, source_kind: SourceKind) -> UsageEntry {
        UsageEntry {
            usage: call.usage,
            units: call.units,
            cost: call.cost,
            elapsed_ms: call.elapsed_ms,
            ..UsageEntry::new(&call.provider, &call.model, call.kind, source_kind)
        }
    }

    /// A chat call that answered with `usage`, costing `cost`.
    pub fn of_chat(
        provider: &str,
        model: &str,
        usage: Usage,
        cost: Option<f64>,
        elapsed_ms: u64,
        source_kind: SourceKind,
    ) -> UsageEntry {
        UsageEntry {
            usage,
            cost,
            elapsed_ms,
            ..UsageEntry::new(provider, model, ModelKind::Chat, source_kind)
        }
    }

    /// A call of `kind` that failed with `error`. What it cost is unknown: a
    /// provider may bill a call it then failed, and nothing reported it.
    pub fn failed(
        provider: &str,
        model: &str,
        kind: ModelKind,
        elapsed_ms: u64,
        error: &Error,
        source_kind: SourceKind,
    ) -> UsageEntry {
        UsageEntry {
            elapsed_ms,
            error: Some(error.to_string()),
            ..UsageEntry::new(provider, model, kind, source_kind)
        }
    }

    /// Made for `user`.
    #[must_use]
    pub fn user(mut self, user: Option<Uuid>) -> UsageEntry {
        self.user_id = user;
        self
    }

    /// Made through the application `app`.
    #[must_use]
    pub fn application(mut self, app: Option<Uuid>) -> UsageEntry {
        self.application_id = app;
        self
    }

    /// Made through the application the running request came through, if any
    /// ([`sc_catalog::current_origin`]).
    #[must_use]
    pub fn in_current_origin(self) -> UsageEntry {
        let app = sc_catalog::current_origin().app.map(|a| a.id);
        self.application(app)
    }

    /// Made by `source`, called `name`.
    #[must_use]
    pub fn source(mut self, source: Option<String>, name: Option<String>) -> UsageEntry {
        self.source = source.filter(|s| !s.is_empty());
        self.name = name.filter(|s| !s.is_empty());
        self
    }

    /// Charged `credits`.
    #[must_use]
    pub fn charged(mut self, credits: Option<Decimal>) -> UsageEntry {
        self.credits_charged = credits;
        self
    }

    /// Whether the call answered.
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
}

/// What the writer is sent.
enum Message {
    Entry(Box<UsageEntry>),
    /// Answer once everything sent before has been written.
    Flush(oneshot::Sender<()>),
}

/// The catalog's usage log: the queue's sending end. Installed by
/// [`install_usage_log`], found by [`record`].
pub struct UsageLog {
    queue: mpsc::Sender<Message>,
    dropped: AtomicU64,
}

impl UsageLog {
    /// A log over a queue of `capacity`, and the queue's other end.
    fn with_capacity(capacity: usize) -> (UsageLog, mpsc::Receiver<Message>) {
        let (queue, receiver) = mpsc::channel(capacity.max(1));
        let log = UsageLog {
            queue,
            dropped: AtomicU64::new(0),
        };
        (log, receiver)
    }

    /// Queue `entry`, or drop it when the queue is full.
    pub fn push(&self, entry: UsageEntry) {
        match self.queue.try_send(Message::Entry(Box::new(entry))) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
                // Once, then every thousandth: a database that has stopped
                // keeping up should not also flood the log.
                if dropped == 1 || dropped % 1000 == 0 {
                    sc_log::log_warn!(
                        "the LLM usage log is behind; {dropped} call(s) were not recorded"
                    );
                }
            }
            // The writer has gone: the catalog is being dropped.
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// How many entries were dropped because the queue was full.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Wait until everything queued before this call has been written (or
    /// failed to be). What a test reads back after, and a clean shutdown.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        if self.queue.send(Message::Flush(done)).await.is_ok() {
            let _ = wait.await;
        }
    }
}

/// Record `entry` in `catalog`'s usage log, if it has one. Never waits and
/// never fails: see the module docs.
pub fn record(catalog: &Catalog, entry: UsageEntry) {
    if let Some(log) = catalog.extension::<UsageLog>() {
        log.push(entry);
    }
}

/// Wait for `catalog`'s usage log to write what it has been given; nothing
/// when it has none.
pub async fn flush_usage(catalog: &Catalog) {
    if let Some(log) = catalog.extension::<UsageLog>() {
        log.flush().await;
    }
}

/// Ensure `_fd_llm_usage` and its indexes exist, then start the writer and
/// install the log on `catalog`, replacing any earlier one. Needs a Tokio
/// runtime, which the writer runs on.
pub async fn install_usage_log(catalog: &Arc<Catalog>) -> Result<()> {
    bootstrap_llm_usage(catalog).await?;
    let (log, receiver) = UsageLog::with_capacity(USAGE_QUEUE_CAPACITY);
    // Unscoped: the rows are written for every caller, outside any caller's
    // changeset — which is the point (a rolled-back trigger keeps its row).
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: the log's writer, at no caller's behalf, so it must not inherit the starting task's scope"
    )]
    tokio::spawn(write_entries(Arc::downgrade(catalog), receiver));
    catalog.set_extension(Some(Arc::new(log)));
    Ok(())
}

/// The fields of `_fd_llm_usage`, in declaration order.
fn usage_fields() -> Vec<DataField> {
    let text = || TypeRef::Basic(BasicType::Text);
    let int = || TypeRef::Basic(BasicType::Int);
    let uuid = || TypeRef::Basic(BasicType::Uuid);
    vec![
        DataField::plain(COL_ID, uuid()).required().primary_key(),
        DataField::plain(COL_NAME, text()),
        DataField::plain(COL_DESCRIPTION, text()),
        DataField::plain(COL_AT, TypeRef::Basic(BasicType::Timestamp)).required(),
        DataField::plain(COL_PROVIDER, text()).required(),
        DataField::plain(COL_MODEL, text()).required(),
        DataField::plain(COL_KIND, text()).required(),
        // Neither is a foreign key: the row is a record of money spent, and
        // deleting the application or the user must neither take it with them
        // nor be blocked by it.
        DataField::plain(COL_APPLICATION, uuid()),
        DataField::plain(COL_USER, uuid()),
        DataField::plain(COL_SOURCE_KIND, text()).required(),
        DataField::plain(COL_SOURCE, text()),
        DataField::plain(COL_INPUT_TOKENS, int()).required(),
        DataField::plain(COL_CACHED_TOKENS, int()).required(),
        DataField::plain(COL_OUTPUT_TOKENS, int()).required(),
        DataField::plain(COL_UNITS, int()).required(),
        DataField::plain(COL_COST, TypeRef::Basic(BasicType::Float)),
        DataField::plain(COL_CREDITS, TypeRef::Basic(BasicType::Decimal)),
        DataField::plain(COL_ELAPSED, int()).required(),
        DataField::plain(COL_OK, TypeRef::Basic(BasicType::Bool)).required(),
        DataField::plain(COL_ERROR, text()),
        DataField::plain(COL_ATTRIBUTES, TypeRef::Basic(BasicType::Json)).required(),
    ]
}

/// Ensure `_fd_llm_usage` exists with its indexes, and return it. Idempotent;
/// an index that is already there, whoever made it, is not made again.
pub async fn bootstrap_llm_usage(catalog: &Catalog) -> Result<Table> {
    let table = catalog
        .bootstrap_table(LLM_USAGE_TABLE, &usage_fields())
        .await?;
    let missing: Vec<SchemaStep> = INDEXES
        .iter()
        .filter(|wanted| {
            !table.constraints.iter().any(|c| match &c.kind {
                ConstraintKind::Index { fields, .. } => {
                    fields.iter().map(String::as_str).eq(wanted.iter().copied())
                }
                _ => false,
            })
        })
        .map(|fields| {
            let fields: Vec<String> = fields.iter().map(|f| (*f).to_owned()).collect();
            let kind = ConstraintKind::Index {
                fields: fields.clone(),
                expression: None,
                method: "btree".to_owned(),
            };
            SchemaStep::Change(SchemaChange::CreateIndex {
                table: LLM_USAGE_TABLE.to_owned(),
                name: sc_catalog::TableConstraint::derived_name(LLM_USAGE_TABLE, &kind, ""),
                on: IndexOn::Columns(fields),
                method: None,
            })
        })
        .collect();
    if missing.is_empty() {
        return Ok(table);
    }
    catalog.apply_schema_batch(&missing).await?;
    catalog.reload().await?;
    catalog.require(LLM_USAGE_TABLE)
}

/// The writer: take what is queued, a batch at a time, and insert it, until
/// the queue closes.
async fn write_entries(catalog: Weak<Catalog>, mut queue: mpsc::Receiver<Message>) {
    while let Some(first) = queue.recv().await {
        let mut batch = Vec::new();
        let mut flushes = Vec::new();
        let mut next = Some(first);
        while let Some(message) = next.take() {
            match message {
                Message::Entry(entry) => batch.push(*entry),
                Message::Flush(done) => flushes.push(done),
            }
            if batch.len() < BATCH {
                next = queue.try_recv().ok();
            }
        }
        if !batch.is_empty() {
            match catalog.upgrade() {
                Some(catalog) => {
                    if let Err(e) = insert(&catalog, &batch).await {
                        sc_log::log_warn!(
                            "the LLM usage log could not write {} call(s): {e}",
                            batch.len()
                        );
                    }
                }
                None => return,
            }
        }
        for done in flushes {
            let _ = done.send(());
        }
    }
}

async fn insert(catalog: &Catalog, batch: &[UsageEntry]) -> Result<()> {
    let insert = Insert {
        table: LLM_USAGE_TABLE.to_owned(),
        columns: COLUMNS.iter().map(|c| (*c).to_owned()).collect(),
        rows: batch
            .iter()
            .map(|entry| entry_values(entry).into_iter().map(Expr::Lit).collect())
            .collect(),
        returning: Vec::new(),
    };
    catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::from(insert))
        .await?
        .try_collect()
        .await?;
    Ok(())
}

fn int(n: u64) -> Value {
    Value::Int(i64::try_from(n).unwrap_or(i64::MAX))
}

fn text_or_null(text: Option<&String>) -> Value {
    text.map_or(Value::Null, |t| Value::Text(t.clone()))
}

fn entry_values(entry: &UsageEntry) -> Vec<Value> {
    vec![
        Value::Uuid(Uuid::new_v4()),
        text_or_null(entry.name.as_ref()),
        Value::Null,
        Value::Timestamp(entry.at),
        Value::Text(entry.provider.clone()),
        Value::Text(entry.model.clone()),
        Value::Text(entry.kind.as_str().to_owned()),
        entry.application_id.map_or(Value::Null, Value::Uuid),
        entry.user_id.map_or(Value::Null, Value::Uuid),
        Value::Text(entry.source_kind.as_str().to_owned()),
        text_or_null(entry.source.as_ref()),
        int(entry.usage.input_tokens),
        int(entry.usage.cached_input_tokens),
        int(entry.usage.output_tokens),
        int(entry.units),
        entry.cost.map_or(Value::Null, Value::Float),
        entry.credits_charged.map_or(Value::Null, Value::Decimal),
        int(entry.elapsed_ms),
        Value::Bool(entry.ok()),
        text_or_null(entry.error.as_ref()),
        Value::Json(Json::Object(serde_json::Map::new())),
    ]
}

/// How many days of the log are kept: the `llm_usage_retention_days` setting,
/// its default when it is unset (or there is no settings table), `None` for 0
/// (keep everything).
pub async fn usage_retention_days(catalog: &Catalog) -> Result<Option<u64>> {
    let days = if catalog.get(sc_config::CONFIG_TABLE)?.is_some() {
        sc_config::config_value(catalog, sc_config::LLM_USAGE_RETENTION_DAYS)
            .await?
            .as_i64()
            .unwrap_or(sc_config::DEFAULT_LLM_USAGE_RETENTION_DAYS)
    } else {
        sc_config::DEFAULT_LLM_USAGE_RETENTION_DAYS
    };
    Ok(u64::try_from(days).ok().filter(|d| *d > 0))
}

/// Delete the rows older than the retention (TODO LU1.5) as it stands at
/// `now`, answering how many went. Nothing when the retention is 0, or the log
/// was never made.
pub async fn prune_llm_usage(catalog: &Catalog, now: DateTime<Utc>) -> Result<u64> {
    if catalog.get(LLM_USAGE_TABLE)?.is_none() {
        return Ok(0);
    }
    let Some(days) = usage_retention_days(catalog).await? else {
        return Ok(0);
    };
    // A retention past a million days (2,700 years) is forever.
    let days = i64::try_from(days.min(1_000_000)).unwrap_or(1_000_000);
    let cutoff = now - chrono::Duration::days(days);
    let delete = sc_query::Delete {
        table: LLM_USAGE_TABLE.to_owned(),
        filter: Some(Expr::binary(
            sc_query::BinOp::Lt,
            Expr::col(COL_AT),
            Expr::Lit(Value::Timestamp(cutoff)),
        )),
        returning: vec![sc_query::Projection::expr(Expr::col(COL_ID))],
    };
    let gone: Vec<Row> = catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::from(delete))
        .await?
        .try_collect()
        .await?;
    Ok(gone.len() as u64)
}

/// The most recent `limit` rows, newest first — a reader for tests and the
/// admin's tools until `listLlmUsage` (TODO LU1.6) groups them.
pub async fn recent_llm_usage(catalog: &Catalog, limit: u64) -> Result<Vec<UsageEntry>> {
    let mut select = Select::from(Source::table(LLM_USAGE_TABLE)).limit(limit);
    select.order = vec![OrderBy::desc(Expr::col(COL_AT))];
    let rows: Vec<Row> = catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::from(select))
        .await?
        .try_collect()
        .await?;
    rows.iter().map(entry_from_row).collect()
}

fn bad(column: &str, what: &str, got: Option<&Value>) -> Error {
    Error::invalid(format!(
        "{LLM_USAGE_TABLE}.{column} should be {what}, got {got:?}"
    ))
}

fn get_text(row: &Row, column: &str) -> Result<String> {
    match row.get(column) {
        Some(Value::Text(t)) => Ok(t.clone()),
        other => Err(bad(column, "text", other)),
    }
}

fn get_optional_text(row: &Row, column: &str) -> Result<Option<String>> {
    match row.get(column) {
        Some(Value::Text(t)) => Ok(Some(t.clone())),
        Some(Value::Null) | None => Ok(None),
        other => Err(bad(column, "text", other)),
    }
}

fn get_count(row: &Row, column: &str) -> Result<u64> {
    match row.get(column) {
        Some(Value::Int(n)) => Ok(u64::try_from(*n).unwrap_or(0)),
        other => Err(bad(column, "a count", other)),
    }
}

fn get_uuid(row: &Row, column: &str) -> Result<Option<Uuid>> {
    match row.get(column) {
        Some(Value::Uuid(u)) => Ok(Some(*u)),
        Some(Value::Null) | None => Ok(None),
        other => Err(bad(column, "a uuid", other)),
    }
}

pub(crate) fn entry_from_row(row: &Row) -> Result<UsageEntry> {
    Ok(UsageEntry {
        at: match row.get(COL_AT) {
            Some(Value::Timestamp(at)) => *at,
            other => return Err(bad(COL_AT, "a timestamp", other)),
        },
        provider: get_text(row, COL_PROVIDER)?,
        model: get_text(row, COL_MODEL)?,
        kind: ModelKind::parse(&get_text(row, COL_KIND)?)?,
        application_id: get_uuid(row, COL_APPLICATION)?,
        user_id: get_uuid(row, COL_USER)?,
        source_kind: SourceKind::parse(&get_text(row, COL_SOURCE_KIND)?)?,
        source: get_optional_text(row, COL_SOURCE)?,
        name: get_optional_text(row, COL_NAME)?,
        usage: Usage {
            input_tokens: get_count(row, COL_INPUT_TOKENS)?,
            output_tokens: get_count(row, COL_OUTPUT_TOKENS)?,
            cached_input_tokens: get_count(row, COL_CACHED_TOKENS)?,
            cache_write_input_tokens: 0,
        },
        units: get_count(row, COL_UNITS)?,
        cost: match row.get(COL_COST) {
            Some(Value::Float(c)) => Some(*c),
            Some(Value::Int(c)) => Some(*c as f64),
            Some(Value::Null) | None => None,
            other => return Err(bad(COL_COST, "a number", other)),
        },
        credits_charged: match row.get(COL_CREDITS) {
            Some(Value::Decimal(d)) => Some(*d),
            Some(Value::Int(n)) => Some(Decimal::from(*n)),
            Some(Value::Float(f)) => Decimal::try_from(*f).ok(),
            Some(Value::Text(t)) => t.parse().ok(),
            Some(Value::Null) | None => None,
            other => return Err(bad(COL_CREDITS, "a decimal", other)),
        },
        elapsed_ms: get_count(row, COL_ELAPSED)?,
        error: get_optional_text(row, COL_ERROR)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(model: &str) -> UsageEntry {
        UsageEntry::of_chat("p", model, Usage::default(), None, 1, SourceKind::Code)
    }

    #[tokio::test]
    async fn a_full_queue_drops_without_waiting() {
        // No writer: nothing drains the queue.
        let (log, _receiver) = UsageLog::with_capacity(2);
        for n in 0..5 {
            log.push(entry(&format!("m{n}")));
        }
        assert_eq!(log.dropped(), 3);
    }

    #[tokio::test]
    async fn a_closed_queue_is_not_counted_as_full() {
        let (log, receiver) = UsageLog::with_capacity(2);
        drop(receiver);
        log.push(entry("m"));
        assert_eq!(log.dropped(), 0);
        // And a flush on it does not wait forever.
        log.flush().await;
    }

    #[test]
    fn every_column_is_written() {
        let fields = usage_fields();
        assert_eq!(fields.len(), COLUMNS.len());
        for (field, column) in fields.iter().zip(COLUMNS) {
            assert_eq!(field.base.name, column);
        }
        assert_eq!(entry_values(&entry("m")).len(), COLUMNS.len());
    }

    #[test]
    fn a_source_kind_round_trips() {
        for kind in [
            SourceKind::Agent,
            SourceKind::Code,
            SourceKind::Trigger,
            SourceKind::Vector,
            SourceKind::Translation,
            SourceKind::Admin,
        ] {
            assert_eq!(SourceKind::parse(kind.as_str()).ok(), Some(kind));
        }
        assert!(SourceKind::parse("nope").is_err());
    }

    #[test]
    fn a_failed_call_is_not_ok_and_has_no_cost() {
        let e = UsageEntry::failed(
            "p",
            "m",
            ModelKind::Speech,
            7,
            &Error::msg("boom"),
            SourceKind::Agent,
        );
        assert!(!e.ok());
        assert_eq!(e.cost, None);
        assert!(e.error.as_deref().is_some_and(|m| m.contains("boom")));
    }
}
