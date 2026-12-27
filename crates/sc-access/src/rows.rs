//! Table row CRUD, shared by every API surface (design §13.1, §13.4).
//!
//! Reading and writing a table's rows as JSON is the substance of *both* the
//! admin API's row endpoints and an application's REST API: same tables, same
//! query layer, same wire shape. So it lives here once, below both, rather than
//! in either. `sc-server`'s admin handlers call these functions, and so does
//! `sc_api::RestProvider` — which is what makes "the app's API and
//! the admin API are the same machinery" true in the code and not just in the
//! docs.
//!
//! Rows cross the wire as plain JSON objects keyed by column name;
//! [`sc_types::json`] bridges those to the query layer's [`Value`]. A row is
//! addressed by its **single-column primary key** (composite keys are post-MVP).
//! These functions do no authorization of their own — the caller enforces the
//! endpoint's `AuthRequirement` (sc-api) first, so every API
//! surface goes through the same §7 layer. That is why each operation takes an
//! [`Unchecked`] token rather than an `Authority`: the system, an
//! administrator, or a caller a named check already decided for
//! (TODO-code-quality Q3.5). Anybody else reads and writes through
//! [`Scoped`](crate::Scoped).

use std::borrow::Cow;

use crate::calc_read::CalcPlan;
use sc_catalog::{
    Authority, Catalog, DataField, DataFieldKind, Principal, SharedTx, Table, TableWrite,
    Unchecked, WriteOp,
};
use sc_db::Row;
use sc_error::{Error, Repr, Result};
use sc_query::{
    Assignment, BinOp, Delete, Expr, Insert, OrderBy, Projection, Select, Source, Statement,
    Update, Value,
};
use sc_types::{BasicType, TypeRef};
use serde_json::{Map, Value as Json};

use crate::user_rows;
use sc_types::{json_to_value, value_to_json};

/// Where a row operation's statement actually runs.
///
/// Almost always [`Pooled`](Executor::Pooled): the table's provider takes a
/// connection from the pool, or — on a table with row-level security — a
/// one-statement transaction that sets the caller GUCs first. The exceptions are
/// the two callers that hold **one transaction open across many writes**: a CSV
/// import (§13.1), whose foreign-key checks are deferred to its commit and whose
/// reads must see the rows it has already written, and a **workflow step**
/// (§10.3, decision 6), whose writes commit with the run's advance or not at all.
///
/// It is an explicit parameter rather than something hidden in the context
/// because it changes when a write becomes visible and when it becomes
/// permanent. Two consequences the caller owns: **events fire as the rows are
/// written**, before the commit (a trigger reading the table on another
/// connection will not see them yet), and a rollback undoes rows whose events
/// have already gone out.
#[derive(Clone, Default)]
pub enum Executor {
    /// The ordinary path: the table's provider, or an RLS caller-context
    /// transaction when the table has policies.
    #[default]
    Pooled,
    /// A transaction the caller opened and will finish. Every statement for a
    /// table that transaction [`serves`](sc_catalog::SharedTx::serves) joins it,
    /// carrying its own caller — the GUCs are re-applied per writer rather than
    /// set once, because a shared transaction has more than one (§10.3).
    ///
    /// A table it does **not** serve — one on another database connection, or one
    /// a module provides — takes the pooled path instead: those rows are not
    /// reachable from this transaction, and pretending otherwise would write them
    /// somewhere else entirely.
    Transaction(SharedTx),
}

impl Executor {
    /// The executor for an optional transaction: the caller's when it has one,
    /// [`Pooled`](Executor::Pooled) when it does not.
    ///
    /// Every caller that *may* be inside a step transaction spells the choice
    /// this way, so "am I in one?" is asked once, here, instead of at each of the
    /// row layer's entry points.
    pub fn of(tx: Option<SharedTx>) -> Executor {
        match tx {
            Some(tx) => Executor::Transaction(tx),
            None => Executor::Pooled,
        }
    }

    /// The transaction this executor runs `table`'s statements in, if any: `None`
    /// for the pooled path, and `None` for a table the transaction does not
    /// serve.
    fn serving(&self, table: &Table) -> Option<&SharedTx> {
        self.shared().filter(|tx| tx.serves(table))
    }

    /// The transaction this executor runs in, if any, whichever tables it
    /// serves.
    pub fn shared(&self) -> Option<&SharedTx> {
        match self {
            Executor::Pooled => None,
            Executor::Transaction(tx) => Some(tx),
        }
    }
}

/// Every row of `table`, as a JSON array of objects — through an RLS caller
/// context on an RLS-enabled (FORCE'd) table: the admin API's row viewer passes
/// the admin, whose role clears every policy's role floor, while a non-RLS table
/// takes the ordinary path.
pub async fn list_rows(catalog: &Catalog, table: &Table, context: Unchecked<'_>) -> Result<Json> {
    list_rows_where(catalog, table, None, context).await
}

/// Update the row of `table` whose primary key is `id`, returning the updated
/// row. The primary key addresses the row and is not reassignable through the
/// body.
pub async fn update_row(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    body: &Json,
    context: Unchecked<'_>,
) -> Result<Json> {
    update_row_guarded(catalog, table, id, body, None, context).await
}

/// Delete the row of `table` whose primary key is `id`, returning the deleted
/// row.
pub async fn delete_row(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    context: Unchecked<'_>,
) -> Result<Json> {
    delete_row_guarded(catalog, table, id, None, context).await
}

/// The rows of `table` matching `filter` (all of them for `None`), as a JSON
/// array. The filter is how ownership enforcement (§7.3) narrows a read to the
/// rows a formula grants — ANDed in by the caller as a translated predicate.
///
/// `context` routes the read through an RLS caller-context transaction (§7.3)
/// when the table's ownership is enforced by the database; `None` runs it on a
/// pooled connection through the provider, as every non-RLS read does.
pub(crate) async fn list_rows_where(
    catalog: &Catalog,
    table: &Table,
    filter: Option<Expr>,
    context: Unchecked<'_>,
) -> Result<Json> {
    list_rows_query(catalog, table, &RowQuery::new().where_(filter), context).await
}

/// Which rows of a table to read, in what order, and how many at most.
///
/// The shape of a read that is not "everything": a filter, an ordering and a
/// bound. It exists because an agent's `query_table` tool (§11.3) asks for
/// exactly those three and must not be able to ask for anything else — a tool
/// that could name its own projection or its own SQL would be a second row layer
/// with none of this one's rules. Every field is optional, so
/// [`RowQuery::new`] is "every row, in no particular order".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RowQuery {
    /// `WHERE`, if any. Ownership enforcement ANDs its own predicate into this.
    pub filter: Option<Expr>,
    /// `ORDER BY` keys, in precedence order.
    pub order: Vec<OrderBy>,
    /// The most rows to return.
    pub limit: Option<u64>,
    /// How many rows to skip first.
    pub offset: Option<u64>,
    /// Extra projections computed in the **same** `SELECT` as the row, each
    /// aliased to the name the caller will read the value back by.
    ///
    /// What a GraphQL `manager { email }` lowers to (§13.4): the Ⱶ-join's
    /// correlated subquery, projected as another column of this query rather
    /// than fetched in a second one. It is the same trick ownership's reified
    /// path already uses for the join values a formula reads — one query serves
    /// the row and everything derived from it.
    pub extra: Vec<Projection>,
    /// A bound applied **within each group** of rows rather than to the read as
    /// a whole. `None` for every ordinary read.
    pub partition: Option<Partition>,
    /// `GROUP BY` keys, for an **aggregate** read ([`aggregate_grouped`]): one
    /// answer row per distinct combination of these.
    ///
    /// Empty for every row read, and necessarily so — a row read projects the
    /// table's own columns, and `SELECT *, count(*) … GROUP BY x` is not a
    /// statement. Grouping lives on this struct rather than beside the
    /// aggregate's projections because the rest of the question is the same one
    /// a row read asks — which rows, in what order, how many at most — and a
    /// second struct for it would be that question answered twice.
    pub group: Vec<Expr>,
    /// `HAVING`: the bound on the **groups** rather than on the rows, so it is
    /// written in terms of the aggregates and not of the columns. `None` for
    /// every read that is not a grouped aggregate.
    pub having: Option<Expr>,
    /// Whether this read must run inside a caller-context transaction even
    /// though its own table is not protected by row-level security.
    ///
    /// Ordinarily the **table** decides (see `in_context`): its policies are the
    /// only thing a `SET LOCAL` here would be read by. But an [`extra`](Self::extra)
    /// projection can be a correlated subquery over a *different* table — a
    /// GraphQL `employees_aggregate { count }` inside a `departments` read
    /// (§13.4) — and if that table is RLS-protected, its policies apply to the
    /// subquery and see whatever an unset GUC makes of them: no caller, so no
    /// rows, so a count of zero nobody would investigate. Setting this makes the
    /// statement a caller-context one so the child's policies decide as they
    /// would in a read of their own.
    ///
    /// It only ever *adds* a transaction; it never removes a table's own.
    pub in_caller_context: bool,
    /// Leave out the calculated fields computed **after** the read
    /// (milestone 31 §4): only what the `SELECT` itself computes comes back.
    ///
    /// For one caller, a model's dataset read, and for a reason that is not
    /// an optimisation. A dataset reads its own columns, not the table's
    /// calculated fields — and a field of that table that calls
    /// `predict("…")` of a model over it would read that model's dataset to
    /// compute itself, which would compute the field again, forever.
    pub sql_only: bool,
    /// The full-text search this read is narrowed by, if any (TODO-agent-skills
    /// AS1.3). Its match is already in [`filter`](Self::filter) — see
    /// [`searching`](Self::searching) — and it is kept here so the read can ask
    /// whether an index answers it before running it.
    pub search: Option<sc_query::TextSearch>,
    /// The vector this read is ordered nearest to, if any (TODO-agent-skills
    /// AS2.4). Unresolved until the read runs — text is embedded then — and
    /// put first in [`order`](Self::order) by [`crate::vector`].
    pub nearest: Option<crate::vector::Nearest>,
}

/// At most `limit` rows for each distinct value of `by`, after skipping
/// `offset` of them, in the query's own order.
///
/// The one thing a batched child list needs that `LIMIT` cannot express: one
/// `SELECT` answers `employees(limit: 3)` for *every* department at once, and
/// "three each" is not "three". It lowers to `row_number() OVER (PARTITION BY
/// … ORDER BY …)` numbered inside the read and filtered outside it — after the
/// ownership predicate has been ANDed in, so the numbering never counts a row
/// the caller may not see.
#[derive(Debug, Clone, PartialEq)]
pub struct Partition {
    /// The column the rows are grouped by — a child table's key, in the one
    /// case that needs this.
    pub by: String,
    /// The most rows to return per group.
    pub limit: Option<u64>,
    /// How many rows to skip in each group first.
    pub offset: Option<u64>,
}

/// The alias the per-partition row number rides back under. Structural — chosen
/// here, never user data — and prefixed so it cannot be a column of a table an
/// admin declared.
const PARTITION_ROW_NUMBER: &str = "_fd_rn";

/// The alias the partitioned read's inner query is exposed under. Same rule.
const PARTITION_SOURCE: &str = "_fd_part";

impl RowQuery {
    /// Every row, unordered and unbounded.
    pub fn new() -> RowQuery {
        RowQuery::default()
    }

    /// Restrict to the rows matching `filter` (`None` leaves it unrestricted).
    pub fn where_(mut self, filter: Option<Expr>) -> RowQuery {
        self.filter = filter;
        self
    }

    /// Order by these keys.
    pub fn order_by(mut self, order: Vec<OrderBy>) -> RowQuery {
        self.order = order;
        self
    }

    /// Return at most `n` rows.
    pub fn limit(mut self, n: u64) -> RowQuery {
        self.limit = Some(n);
        self
    }

    /// Skip the first `n` rows.
    pub fn offset(mut self, n: u64) -> RowQuery {
        self.offset = Some(n);
        self
    }

    /// Project `extra` alongside the row's own columns.
    pub fn projecting(mut self, extra: Vec<Projection>) -> RowQuery {
        self.extra = extra;
        self
    }

    /// Bound the rows *within each group* of `partition` rather than as a whole.
    pub fn per_partition(mut self, partition: Partition) -> RowQuery {
        self.partition = Some(partition);
        self
    }

    /// Group an [`aggregate_grouped`] read by these keys — one answer row per
    /// distinct combination.
    pub fn group_by(mut self, group: Vec<Expr>) -> RowQuery {
        self.group = group;
        self
    }

    /// Keep only the groups this predicate admits (`HAVING`).
    pub fn having(mut self, having: Option<Expr>) -> RowQuery {
        self.having = having;
        self
    }

    /// Require this read to run inside a caller-context transaction — see
    /// [`in_caller_context`](Self::in_caller_context). `false` leaves the
    /// decision where it normally lives, with the table.
    pub fn requiring_caller_context(mut self, required: bool) -> RowQuery {
        self.in_caller_context = required;
        self
    }

    /// Leave out the calculated fields computed after the read — see
    /// [`sql_only`](Self::sql_only).
    pub fn sql_only(mut self) -> RowQuery {
        self.sql_only = true;
        self
    }

    /// Narrow the read to the rows matching `search` — built by
    /// [`crate::search::text_search`], which decides which fields the caller may
    /// search. Order by [`crate::search::relevance`] for the best match first.
    pub fn searching(mut self, search: sc_query::TextSearch) -> RowQuery {
        self.search = Some(search.clone());
        self.and_filter(Expr::TextMatch(Box::new(search)))
    }

    /// Order the rows nearest first to `nearest` — the distance comes before
    /// any other ordering, and an unbounded read is bounded to
    /// [`DEFAULT_NEAREST`](crate::vector::DEFAULT_NEAREST) rows.
    pub fn nearest(mut self, nearest: crate::vector::Nearest) -> RowQuery {
        self.nearest = Some(nearest);
        self
    }

    /// This query with `extra` ANDed into its filter — how an ownership
    /// predicate joins a caller's own one without either being able to drop the
    /// other.
    pub fn and_filter(mut self, extra: Expr) -> RowQuery {
        self.filter = Some(match self.filter {
            Some(existing) => existing.and(extra),
            None => extra,
        });
        self
    }
}

/// [`list_rows_where`] with an ordering and a bound: the general read.
pub async fn list_rows_query(
    catalog: &Catalog,
    table: &Table,
    query: &RowQuery,
    context: Unchecked<'_>,
) -> Result<Json> {
    let query = &*crate::vector::prepare(catalog, table, query).await?;
    let plan = CalcPlan::of(catalog, table)?;
    let rows = run_read(
        catalog,
        table,
        &planned_select(table, &plan, query)?,
        context,
        query.in_caller_context,
    )
    .await?;
    let rows = match query.sql_only {
        true => rows,
        false => plan.complete(catalog, table, rows).await?,
    };
    Ok(Json::Array(rows.iter().map(row_to_json).collect()))
}

/// [`list_rows_query`] as **query values** keyed by column rather than as the
/// JSON wire shape — the same statement, the same RLS routing, read by a caller
/// that needs the values typed.
///
/// A GraphQL read is that caller: `Decimal` must reach the wire exact rather
/// than through a JSON number, and the [`RowQuery::extra`] projections it adds
/// are not columns of the table, so the JSON renderer would drop them.
pub async fn list_row_values(
    catalog: &Catalog,
    table: &Table,
    query: &RowQuery,
    context: Unchecked<'_>,
) -> Result<Vec<std::collections::BTreeMap<String, Value>>> {
    list_row_values_in(catalog, table, query, context, &Executor::Pooled).await
}

/// [`list_row_values`] on a caller's [`Executor`] — the same read, inside the
/// caller's transaction, which is the only way to see what that transaction has
/// written but not yet committed.
pub(crate) async fn list_row_values_in(
    catalog: &Catalog,
    table: &Table,
    query: &RowQuery,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Vec<std::collections::BTreeMap<String, Value>>> {
    let query = &*crate::vector::prepare(catalog, table, query).await?;
    let plan = CalcPlan::of(catalog, table)?;
    let rows = run_read_in(
        catalog,
        table,
        &planned_select(table, &plan, query)?,
        context,
        query.in_caller_context,
        executor,
    )
    .await?;
    let rows = match query.sql_only {
        true => rows,
        false => plan.complete(catalog, table, rows).await?,
    };
    Ok(rows.iter().map(row_values).collect())
}

/// The one row an **aggregate** read returns: `aggregates` projected over the
/// rows of `table` that `filter` leaves, with no `GROUP BY`.
///
/// The counterpart of [`list_row_values`] for a question about rows rather than
/// about a row. It is a separate function because an aggregate `SELECT` is not a
/// row read with extra columns: `SELECT *, count(*)` is not a legal statement,
/// and the calculated fields have nothing to compute over here. Every projection
/// is the caller's, aliased by the key it will be read back under — the
/// expressions themselves come from `sc_expr`'s shared builder, so the wire and
/// a formula answer the same question the same way.
///
/// A scalar aggregate always has exactly one row — it is
/// [`aggregate_grouped`] with nothing to group by — and an empty result would
/// mean the database answered something else; the empty map that comes back then
/// resolves as nulls rather than as invented zeroes.
pub async fn aggregate_values(
    catalog: &Catalog,
    table: &Table,
    aggregates: Vec<Projection>,
    filter: Option<Expr>,
    context: Unchecked<'_>,
) -> Result<std::collections::BTreeMap<String, Value>> {
    let query = RowQuery::new().where_(filter);
    let grouped = aggregate_grouped(catalog, table, aggregates, &query, context).await?;
    Ok(grouped.into_iter().next().unwrap_or_default())
}

/// [`aggregate_values`] **per group**: `projections` computed over the rows
/// `query` leaves, once for each distinct combination of its
/// [`group`](RowQuery::group) keys, in the query's own order and bound.
///
/// One row per group rather than one row full stop, which is the only difference
/// — and the reason it is the general function and the scalar one is sugar for
/// it: `db.orders.groupBy("customer").aggregate({ n: "count()" }).rows()` and
/// `db.orders.count()` are the same statement with and without a `GROUP BY`, and
/// two builders for that would be two places for the filter, the ordering or the
/// caller context to be applied differently.
///
/// The grouping keys are `query.group`, and the caller projects them too if it
/// wants them in the answer: a group key is an expression, and only the caller
/// knows the name it wants to read the value back under.
pub async fn aggregate_grouped(
    catalog: &Catalog,
    table: &Table,
    projections: Vec<Projection>,
    query: &RowQuery,
    context: Unchecked<'_>,
) -> Result<Vec<std::collections::BTreeMap<String, Value>>> {
    aggregate_grouped_in(
        catalog,
        table,
        projections,
        query,
        context,
        &Executor::Pooled,
    )
    .await
}

/// [`aggregate_grouped`] on a caller's executor, so an aggregate inside a
/// transaction counts the rows that transaction has already written, as a row
/// read there does ([`list_row_values_in`]).
pub async fn aggregate_grouped_in(
    catalog: &Catalog,
    table: &Table,
    projections: Vec<Projection>,
    query: &RowQuery,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Vec<std::collections::BTreeMap<String, Value>>> {
    if let Some(search) = &query.search {
        crate::search::require_answerable(catalog, table, search).await?;
    }
    // A count or a sum over a filter the row read would refuse is refused the
    // same way, so a grid's count and its rows cannot disagree about why.
    CalcPlan::of(catalog, table)?.refuse_query(table, query.filter.as_ref(), &query.order)?;
    let mut select = Select::from(Source::table(table.name.clone())).columns(projections);
    select.filter = query.filter.clone();
    select.group = query.group.clone();
    select.having = query.having.clone();
    select.order = query.order.clone();
    select.limit = query.limit;
    select.offset = query.offset;
    let rows = run_read_in(
        catalog,
        table,
        &select,
        context,
        query.in_caller_context,
        executor,
    )
    .await?;
    Ok(rows.iter().map(row_values).collect())
}

/// The alias `count_rows` reads its one value back under. Structural — chosen
/// here, never user data — so it cannot collide with a column an admin declared.
const ROW_COUNT_KEY: &str = "_fd_count";

/// How many rows `table` has, as [`aggregate_values`] answers it.
///
/// A count rather than the length of a listing: the admin's table page shows
/// this beside the link to the rows, and reading every row of a large table to
/// find out how many there are would make the page cost what the data costs.
/// It goes through the same read path, so an RLS-enforced table counts the rows
/// the caller may see rather than the rows that exist.
pub async fn count_rows(catalog: &Catalog, table: &Table, context: Unchecked<'_>) -> Result<i64> {
    count_rows_where(catalog, table, None, context).await
}

/// [`count_rows`] over the rows a filter leaves.
///
/// The admin grid's scrollbar is as long as this number, and the rows it scrolls
/// are what `list_rows_query` returns for the same filter — so the two take the
/// same predicate, from the same parse of the same query string, rather than
/// counting one population and paging another.
pub async fn count_rows_where(
    catalog: &Catalog,
    table: &Table,
    filter: Option<Expr>,
    context: Unchecked<'_>,
) -> Result<i64> {
    let count = sc_expr::aggregate_expr(&sc_expr::AggFunc::Count, false, None, &table.name)?;
    let values = aggregate_values(
        catalog,
        table,
        vec![Projection::expr_as(count, ROW_COUNT_KEY)],
        filter,
        context,
    )
    .await?;
    match values.get(ROW_COUNT_KEY) {
        Some(Value::Int(n)) => Ok(*n),
        // `count(*)` is `bigint` in Postgres and an integer everywhere else, so
        // anything but an int here means the driver mapped it to something this
        // does not know about rather than that the table is empty.
        other => Err(Error::msg(format!(
            "`count(*)` over `{}` came back as {other:?}",
            table.name
        ))),
    }
}

/// The `SELECT` one [`RowQuery`] renders to: every column plus the calculated
/// fields SQL can compute and the query's own extra projections, filtered,
/// ordered and bounded.
///
/// A calculated field computed **after** the read is not in it, and the
/// caller that runs it completes the rows with [`CalcPlan::complete`]; one
/// that only renders it (a code body's query plan) gets the statement the
/// database would run.
pub fn read_select(catalog: &Catalog, table: &Table, query: &RowQuery) -> Result<Select> {
    planned_select(table, &CalcPlan::of(catalog, table)?, query)
}

/// [`read_select`] with the calculated fields already planned.
fn planned_select(table: &Table, plan: &CalcPlan, query: &RowQuery) -> Result<Select> {
    plan.refuse_query(table, query.filter.as_ref(), &query.order)?;
    let mut columns = user_rows::projection(table);
    columns.extend(plan.projections.iter().cloned());
    columns.extend(query.extra.iter().cloned());
    let Some(partition) = &query.partition else {
        let mut select = Select::from(Source::table(table.name.clone())).columns(columns);
        if let Some(filter) = query.filter.clone() {
            select = select.filter(filter);
        }
        select.order = query.order.clone();
        select.limit = query.limit;
        select.offset = query.offset;
        return Ok(select);
    };

    // A per-group bound is not a `LIMIT`: the rows have to be *numbered* first,
    // inside the same read that the filter (and so the ownership predicate)
    // applies to, and the numbering compared afterwards. Hence the wrap.
    columns.push(Projection::expr_as(
        Expr::row_number(vec![Expr::col(partition.by.clone())], query.order.clone()),
        PARTITION_ROW_NUMBER,
    ));
    let mut inner = Select::from(Source::table(table.name.clone())).columns(columns);
    if let Some(filter) = query.filter.clone() {
        inner = inner.filter(filter);
    }
    let mut select = Select::from(Source::Subquery {
        query: Box::new(inner),
        alias: PARTITION_SOURCE.to_owned(),
    });
    let rn = || Expr::col(PARTITION_ROW_NUMBER);
    let skip = partition.offset.unwrap_or(0);
    let mut bound = (skip > 0).then(|| Expr::binary(BinOp::Gt, rn(), Expr::lit(skip as i64)));
    if let Some(take) = partition.limit {
        let last = skip.saturating_add(take);
        let within = Expr::binary(BinOp::Le, rn(), Expr::lit(last as i64));
        bound = Some(match bound {
            Some(b) => b.and(within),
            None => within,
        });
    }
    select.filter = bound;
    select.order = query.order.clone();
    select.limit = query.limit;
    select.offset = query.offset;
    Ok(select)
}

/// The text a row (or a caller looking one up) is grouped by on one column.
///
/// [`Value`] is not `Hash` — it carries floats and decimals — and a key column
/// is small, so grouping goes through its `Debug` rendering, which distinguishes
/// `Int(1)` from `Text("1")` and so cannot collapse two different keys into one
/// bucket. An absent column groups as `NULL`, which is where it belongs: a child
/// row whose key is null belongs to no parent.
pub fn group_key(value: Option<&Value>) -> String {
    format!("{:?}", value.unwrap_or(&Value::Null))
}

/// One fetched row as a map from column name to its value.
pub(crate) fn row_values(row: &Row) -> std::collections::BTreeMap<String, Value> {
    row.columns()
        .iter()
        .cloned()
        .zip(row.values().iter().cloned())
        .collect()
}

/// The rows of `table` matching `filter` as **query values** keyed by column,
/// including any non-stored calculated field.
///
/// The evaluation-side counterpart of [`list_rows_where`]: same rows, same RLS
/// routing, but as the `Value` map a formula is evaluated against rather than the
/// JSON wire shape. This is what an action's `where` predicate selects with — it
/// needs the values *typed* to bind them, and it needs the calculated fields
/// because a formula may read one.
pub async fn select_values(
    catalog: &Catalog,
    table: &Table,
    filter: Option<Expr>,
    context: Unchecked<'_>,
) -> Result<Vec<std::collections::BTreeMap<String, Value>>> {
    select_values_in(catalog, table, filter, context, &Executor::Pooled).await
}

/// [`select_values`] on a caller's [`Executor`] — a read inside the caller's
/// transaction, which is the only way to see the rows that transaction has
/// written but not yet committed.
pub async fn select_values_in(
    catalog: &Catalog,
    table: &Table,
    filter: Option<Expr>,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Vec<std::collections::BTreeMap<String, Value>>> {
    let plan = CalcPlan::of(catalog, table)?;
    plan.refuse_query(table, filter.as_ref(), &[])?;
    let mut columns = user_rows::projection(table);
    columns.extend(plan.projections.iter().cloned());
    let mut select = Select::from(Source::table(table.name.clone())).columns(columns);
    if let Some(filter) = filter {
        select = select.filter(filter);
    }
    let fetched = run_read_in(catalog, table, &select, context, false, executor).await?;
    let fetched = plan.complete(catalog, table, fetched).await?;
    Ok(fetched.iter().map(row_values).collect())
}

/// Insert a row from a JSON object, returning the inserted row (with any
/// database-generated columns filled in) — routed through an RLS caller context
/// (§7.3) on an RLS table, so an `INSERT` a policy's `WITH CHECK` rejects
/// surfaces as the same not-found a missing row gets.
pub async fn create_row(
    catalog: &Catalog,
    table: &Table,
    body: &Json,
    context: Unchecked<'_>,
) -> Result<Json> {
    create_row_in(catalog, table, body, context, &Executor::Pooled).await
}

/// [`create_row`] on a caller's [`Executor`] — the same insert, the same
/// coercion, the same event, run wherever the caller says.
pub async fn create_row_in(
    catalog: &Catalog,
    table: &Table,
    body: &Json,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Json> {
    let body = &Box::pin(fill_defaults(
        catalog,
        table,
        body,
        context.principal().and_then(|c| c.user()),
        executor,
    ))
    .await?;
    let body = &*crate::vector::embed_insert(catalog, table, body).await?;
    let obj = require_object(body)?;
    reject_calc_writes(table, obj)?;
    reject_document_writes(table, obj)?;
    user_rows::check_insert(table, obj, context.authority())?;
    let mut columns = Vec::with_capacity(obj.len());
    let mut values = Vec::with_capacity(obj.len());
    for (key, json) in obj {
        let value = column_value(table, key, json)?;
        // A secret is sealed here and nowhere else, and its sentinel is left out.
        let Some(value) = sc_catalog::secrets::seal_for_write(catalog, table, key, value)? else {
            continue;
        };
        validate_file_write(catalog, table, key, &value)?;
        if !may_attach_file(catalog, table, key, &value, context.authority()).await? {
            return Err(not_attachable(key, &value));
        }
        columns.push(key.clone());
        values.push(sc_catalog::write_expr(table.field(key), value));
    }
    if columns.is_empty() {
        return Err(Error::invalid("no fields to insert"));
    }
    let plan = CalcPlan::of(catalog, table)?;
    let mut returning = user_rows::projection(table);
    returning.extend(plan.projections.iter().cloned());
    let insert = Insert::row(table.name.clone(), columns, values).returning(returning);
    let rows = run_write_in(catalog, table, Statement::from(insert), context, executor).await?;
    let rows = complete_written(catalog, table, &plan, rows, executor).await?;
    let row = rows
        .into_iter()
        .next()
        .ok_or_else(|| Error::not_found("the insert was refused"))?;
    let row = row_to_json(&row);
    emit(
        catalog,
        table,
        WriteOp::Insert,
        &row,
        None,
        context.authority(),
        executor,
    )
    .await;
    Ok(row)
}

/// The insert `body` with every field that has a
/// [default expression](DataField::default_expression) and is left out, or sent
/// as `null`, filled in from it.
///
/// Each expression is evaluated with `user` (the writing user's object, or
/// `null` for none), `session` (the guest session's `{ id }`, or `null`),
/// `visitor()` (the request's visitor id, or `null`) and
/// the row's other values in scope — the values the body
/// gives, then the defaults already filled, in field order — under the
/// `_insert` flag. It may follow a Key with Ⱶ and call a module function, which
/// are fetched first, exactly as a calculated field's are.
///
/// Idempotent: a body whose defaulted fields are all given is returned as it
/// is. That is what lets an ownership check fill the defaults before deciding
/// (an `owner` defaulted to `user.id` is what the formula then grants on) and
/// [`create_row_in`] fill them again for the callers that check nothing.
///
/// An expression that throws, yields a value the field's type refuses, or yields
/// nothing (`null` or `undefined` — `user.email` with no user) for a `NOT NULL`
/// field fails the insert naming the field, rather than leaving the database to
/// report a null it cannot say the origin of.
pub(crate) async fn fill_defaults(
    catalog: &Catalog,
    table: &Table,
    body: &Json,
    user: Option<&Json>,
    executor: &Executor,
) -> Result<Json> {
    let obj = require_object(body)?;
    let missing = |f: &&DataField| {
        f.default_expression.is_some() && obj.get(&f.base.name).is_none_or(Json::is_null)
    };
    if !table.fields.iter().any(|f| missing(&f)) {
        return Ok(body.clone());
    }
    let failed = |field: &str, e: &dyn std::fmt::Display| {
        Error::invalid(format!(
            "the default value of `{}.{field}` could not be computed: {e}",
            table.name
        ))
    };
    let evaluator = catalog.formula_evaluator();
    let shape = catalog.schema_shape()?;
    let user: Option<std::collections::BTreeMap<String, Value>> =
        user.and_then(Json::as_object).map(|u| {
            u.iter()
                .map(|(k, v)| (k.clone(), sc_types::value_from_json(v)))
                .collect()
        });
    // The row the expressions see: what the body gives, coerced as the insert
    // will coerce it. A key that is not a stored field is left for the insert
    // to refuse by name.
    let mut row = std::collections::BTreeMap::new();
    for (key, json) in obj {
        if table
            .field(key)
            .is_some_and(|f| !f.is_calc() && !f.is_collab_doc())
        {
            row.insert(key.clone(), column_value(table, key, json)?);
        }
    }
    let mut filled = obj.clone();
    for field in table.fields.iter().filter(missing) {
        let name = &field.base.name;
        let Some(source) = &field.default_expression else {
            continue;
        };
        let Some(evaluator) = &evaluator else {
            return Err(failed(name, &"no formula evaluator is running"));
        };
        let formula = sc_expr::Formula::parse(source).map_err(|e| failed(name, &e))?;
        let analysis = formula
            .validate(&shape, &table.name)
            .map_err(|e| failed(name, &e))?;
        let mut bound = row.clone();
        sc_catalog::prefetch_bindings_in(
            catalog,
            table,
            &analysis,
            &shape,
            &mut bound,
            executor.shared(),
        )
        .await
        .map_err(|e| failed(name, &e))?;
        // `visitor()` (TODO-web-analytics WA1.10): the visitor id of the
        // browser request this insert runs inside, or null.
        if analysis.visitor {
            bound.insert(
                sc_expr::VISITOR_CALL.to_owned(),
                sc_catalog::current_origin()
                    .visitor
                    .map_or(Value::Null, Value::Text),
            );
        }
        let call = sc_expr::FormulaCall {
            formula,
            op: sc_expr::Operation::Insert,
            row: bound,
            user: user.clone(),
            // `session` (TODO-payments P1.5): the guest session of the request
            // this insert runs inside, so a basket's `session_id` can default
            // to `session.id`.
            ambient: sc_expr::session_ambient(sc_catalog::current_origin().session.as_deref()),
            now: chrono::Utc::now(),
        };
        let json = evaluator
            .eval_value(call)
            .await
            .map_err(|e| failed(name, &e))?;
        if json.is_null() {
            if field.required {
                return Err(failed(name, &"it gave no value, and the field is required"));
            }
            continue;
        }
        let value = column_value(table, name, &json)?;
        row.insert(name.clone(), value);
        filled.insert(name.clone(), json);
    }
    Ok(Json::Object(filled))
}

/// [`update_row`] with an extra `guard` predicate ANDed into the WHERE —
/// ownership enforcement's translated formula (§7.3) — and an optional RLS
/// caller `context`. A row the guard (or a policy) excludes produces the
/// **same** not-found as a row that is not there: a caller must not be able to
/// probe which rows exist beyond the ones they may reach.
pub async fn update_row_guarded(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    body: &Json,
    guard: Option<Expr>,
    context: Unchecked<'_>,
) -> Result<Json> {
    update_row_guarded_in(catalog, table, id, body, guard, context, &Executor::Pooled).await
}

/// [`update_row`] on a caller's [`Executor`] — see [`create_row_in`].
pub async fn update_row_in(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    body: &Json,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Json> {
    update_row_guarded_in(catalog, table, id, body, None, context, executor).await
}

pub(crate) async fn update_row_guarded_in(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    body: &Json,
    guard: Option<Expr>,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Json> {
    let obj = require_object(body)?;
    reject_document_writes(table, obj)?;
    update_row_unchecked_in(catalog, table, id, obj, guard, context, executor, true).await
}

/// Point row `id`'s `File` field `field` at `path`, a file the caller has **just
/// uploaded** through the field's own endpoint.
///
/// The one update that skips the [`may_attach_file`] check: the upload already
/// decided the caller may put a file at that path (a new name, or one they may
/// replace), and it must not depend on the store having recorded them as its
/// owner — a backend that keeps no metadata records nobody.
pub async fn attach_uploaded_file(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    field: &str,
    path: &str,
    context: Unchecked<'_>,
) -> Result<Json> {
    let mut obj = Map::new();
    obj.insert(field.to_owned(), Json::String(path.to_owned()));
    update_row_unchecked_in(
        catalog,
        table,
        id,
        &obj,
        None,
        context,
        &Executor::Pooled,
        false,
    )
    .await
}

/// Persist a collaborative document (live updates L5.4): write the
/// `collab_doc` column `field` of row `id` — and the stream's text mirror, if
/// it has one — as a **system write** through the row layer, so update
/// triggers and `table_changes` streams see it like any other update. The
/// only writer of a `collab_doc` column; every API refuses one
/// ([`reject_document_writes`]). The caller holds the row's lock, in
/// `executor`'s transaction, and has merged what was stored.
#[allow(clippy::too_many_arguments)]
pub async fn write_document_in(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    field: &str,
    state: &[u8],
    mirror: Option<(&str, &str)>,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Json> {
    if !table.field(field).is_some_and(DataField::is_collab_doc) {
        return Err(Error::invalid(format!(
            "`{}.{field}` is not a collaborative document",
            table.name
        )));
    }
    let mut obj = Map::new();
    obj.insert(
        field.to_owned(),
        value_to_json(&Value::Bytes(state.to_vec())),
    );
    if let Some((column, text)) = mirror {
        obj.insert(column.to_owned(), Json::String(text.to_owned()));
    }
    update_row_unchecked_in(catalog, table, id, &obj, None, context, executor, true).await
}

/// The update itself, after the refusals that depend on who is writing.
/// `check_attach` is false only for [`attach_uploaded_file`].
#[allow(clippy::too_many_arguments)]
async fn update_row_unchecked_in(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    obj: &Map<String, Json>,
    guard: Option<Expr>,
    access: Unchecked<'_>,
    executor: &Executor,
    check_attach: bool,
) -> Result<Json> {
    let context = access.authority();
    reject_calc_writes(table, obj)?;
    let guard = user_rows::and_guard(guard, user_rows::update_guard(table, id, obj, context)?);
    let pk = single_pk(table)?;
    // An `embed_from` field is computed again when the update changes what its
    // formula reads (TODO-agent-skills AS2.5).
    let embedded = crate::vector::embed_update(catalog, table, obj, || {
        read_row_in(catalog, table, &pk, id, access, executor)
    })
    .await?;
    let obj = &*embedded;
    let mut assignments = Vec::with_capacity(obj.len());
    for (key, json) in obj {
        if key == &pk {
            continue;
        }
        let value = column_value(table, key, json)?;
        // A secret sent back as its sentinel keeps what is stored.
        let Some(value) = sc_catalog::secrets::seal_for_write(catalog, table, key, value)? else {
            continue;
        };
        validate_file_write(catalog, table, key, &value)?;
        if check_attach && !may_attach_file(catalog, table, key, &value, context).await? {
            // A whole-row save sends the path back as it was, and whoever may
            // write the row may do that whoever put the file there. The stored
            // path is read under the same guard the update runs under, so a row
            // the caller may not write answers as the update itself would.
            let filter = guarded_filter(table, &pk, id, guard.clone())?;
            let select = Select::from(Source::table(table.name.clone()))
                .columns(vec![Projection::expr(Expr::col(key.as_str()))])
                .filter(filter);
            let stored = run_read_in(catalog, table, &select, access, false, executor).await?;
            let stored = stored
                .first()
                .ok_or_else(|| Error::not_found(format!("no row with {pk} = {id}")))?;
            if stored.values().first() != Some(&value) {
                return Err(not_attachable(key, &value));
            }
        }
        assignments.push(Assignment::new(
            key.clone(),
            sc_catalog::write_expr(table.field(key), value),
        ));
    }
    if assignments.is_empty() {
        // Only secrets sent back as their sentinel: nothing changes, and the
        // row is answered as it is, rather than as a refusal of a save that
        // touched nothing.
        if obj
            .keys()
            .any(|k| k != &pk && sc_catalog::secrets::is_secret_column(table, k))
        {
            let filter = guarded_filter(table, &pk, id, guard)?;
            let select = Select::from(Source::table(table.name.clone()))
                .columns(user_rows::projection(table))
                .filter(filter);
            let rows = run_read_in(catalog, table, &select, access, false, executor).await?;
            let row = rows
                .first()
                .ok_or_else(|| Error::not_found(format!("no row with {pk} = {id}")))?;
            return Ok(row_to_json(row));
        }
        return Err(Error::invalid("no fields to update"));
    }
    // The pre-image, for the event's `old_row` — read **only when something
    // listens** (§10.2's emit seam), so an update on a table with no update
    // trigger costs exactly what it always did. There is no transaction around
    // the pair: dispatch is after-commit by design (decision 1), and a row that
    // changed in between is a race the event reports rather than prevents.
    let old_row = match catalog.observes_writes(&table.name, WriteOp::Update) {
        true => read_row_in(catalog, table, &pk, id, access, executor).await?,
        false => None,
    };
    let plan = CalcPlan::of(catalog, table)?;
    let mut returning = user_rows::projection(table);
    returning.extend(plan.projections.iter().cloned());
    let update = Update {
        table: table.name.clone(),
        assignments,
        filter: Some(guarded_filter(table, &pk, id, guard)?),
        returning,
    };
    let rows = run_write_in(catalog, table, Statement::from(update), access, executor).await?;
    let rows = complete_written(catalog, table, &plan, rows, executor).await?;
    let row = rows
        .into_iter()
        .next()
        .ok_or_else(|| Error::not_found(format!("no row with {pk} = {id}")))?;
    let row = row_to_json(&row);
    emit(
        catalog,
        table,
        WriteOp::Update,
        &row,
        old_row,
        context,
        executor,
    )
    .await;
    Ok(row)
}

/// [`delete_row`] with an extra `guard` predicate and optional RLS `context`;
/// same probe-free rule as [`update_row_guarded`].
pub async fn delete_row_guarded(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    guard: Option<Expr>,
    context: Unchecked<'_>,
) -> Result<Json> {
    delete_row_guarded_in(catalog, table, id, guard, context, &Executor::Pooled).await
}

/// [`delete_row`] on a caller's [`Executor`] — see [`create_row_in`].
pub(crate) async fn delete_row_in(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Json> {
    delete_row_guarded_in(catalog, table, id, None, context, executor).await
}

pub(crate) async fn delete_row_guarded_in(
    catalog: &Catalog,
    table: &Table,
    id: &str,
    guard: Option<Expr>,
    context: Unchecked<'_>,
    executor: &Executor,
) -> Result<Json> {
    let guard = user_rows::and_guard(guard, user_rows::delete_guard(table, context.authority())?);
    let pk = single_pk(table)?;
    let delete = Delete {
        table: table.name.clone(),
        filter: Some(guarded_filter(table, &pk, id, guard)?),
        // The whole row, not just the key: a delete event carries the row **as it
        // was**, which is the only copy of it anyone will ever get. No calc
        // projections — those are correlated subqueries, and correlating them
        // against a row being deleted in the same statement is a question with no
        // good answer.
        returning: user_rows::projection(table),
    };
    let rows = run_write_in(catalog, table, Statement::from(delete), context, executor).await?;
    let Some(row) = rows.first() else {
        return Err(Error::not_found(format!("no row with {pk} = {id}")));
    };
    let row = row_to_json(row);
    remove_deleted_files(catalog, table, std::slice::from_ref(&row), executor).await;
    emit(
        catalog,
        table,
        WriteOp::Delete,
        &row,
        None,
        context.authority(),
        executor,
    )
    .await;
    Ok(row)
}

/// Delete every row of `table` the caller may delete, returning how many went.
///
/// One statement, not a loop over [`delete_row`]: it has no key to address rows
/// by, so a table with no primary key can be emptied too. The same guards
/// apply, and a delete event is still raised for each row (§10.2), because a
/// trigger watching deletes is watching these as well. The whole rows are read
/// back only when something is listening: otherwise a constant is all the
/// count needs, and emptying a large table does not ship it to the server.
pub async fn delete_all_rows(
    catalog: &Catalog,
    table: &Table,
    context: Unchecked<'_>,
) -> Result<u64> {
    let executor = Executor::Pooled;
    let observed = catalog.observes_writes(&table.name, WriteOp::Delete);
    let removes_files = !files_removed_on_delete(table).is_empty();
    let delete = Delete {
        table: table.name.clone(),
        filter: user_rows::delete_guard(table, context.authority())?,
        returning: if observed || removes_files {
            user_rows::projection(table)
        } else {
            // Text, because a literal goes out as a bind parameter and a
            // parameter in a `RETURNING` list has no column to take a type from:
            // Postgres calls it `text` and would refuse an integer.
            vec![Projection::expr_as(Expr::lit(""), "deleted")]
        },
    };
    let rows = run_write_in(catalog, table, Statement::from(delete), context, &executor).await?;
    if removes_files {
        let deleted: Vec<Json> = rows.iter().map(row_to_json).collect();
        remove_deleted_files(catalog, table, &deleted, &executor).await;
    }
    if observed {
        for row in &rows {
            let row = row_to_json(row);
            emit(
                catalog,
                table,
                WriteOp::Delete,
                &row,
                None,
                context.authority(),
                &executor,
            )
            .await;
        }
    }
    Ok(rows.len() as u64)
}

/// The `File` fields of `table` whose file goes with the row now:
/// `(column, store)`. None on a table with history on, which keeps the files
/// while a restore may still want them; the change log's cleanup removes them
/// when the delete entry expires (§14.12 "Files").
fn files_removed_on_delete(table: &Table) -> Vec<(&str, &str)> {
    if table.history_enabled() {
        return Vec::new();
    }
    table.files_removed_on_delete()
}

/// Remove the files deleted `rows` referenced through `on_delete: remove_file`
/// fields.
///
/// A file another row of the table still references is kept: two rows may
/// share a path, and the delete of one must not break the other. That check
/// runs where the delete did, so inside a transaction it sees the transaction's
/// own writes; on an RLS table, a row the server's connection cannot see does
/// not count. The file itself goes only once the delete is durable: at once on
/// the pooled path, and after the commit inside a transaction, so a rollback
/// leaves both the row and its file. Deletes the database cascades from
/// another table are not seen here.
///
/// Like a trigger's failure, a removal that fails is reported, not raised: the
/// row is already gone, and the caller's delete succeeded.
/// The system authority a delete's `remove_file` cleanup reaches the store
/// with: the row is already gone, and the file it named goes with it.
const FILE_CLEANUP: Unchecked<'static> =
    Unchecked::system("file cleanup: remove the file a deleted row named");

async fn remove_deleted_files(
    catalog: &Catalog,
    table: &Table,
    rows: &[Json],
    executor: &Executor,
) {
    for (column, store_name) in files_removed_on_delete(table) {
        let store = match catalog.file_store(store_name, FILE_CLEANUP) {
            Ok(Some(store)) => store,
            _ => continue,
        };
        let mut seen = std::collections::BTreeSet::new();
        for row in rows {
            let Some(path) = row
                .get(column)
                .and_then(Json::as_str)
                .filter(|p| !p.is_empty())
            else {
                continue;
            };
            if !seen.insert(path.to_owned()) {
                continue;
            }
            match still_referenced(catalog, table, column, path, executor).await {
                Ok(false) => {}
                Ok(true) => continue,
                Err(e) => {
                    eprintln!(
                        "feldspar: keeping `{path}` after a delete from `{}`: checking for \
                         other references failed: {}",
                        table.name,
                        sc_error::format_chain(&e)
                    );
                    continue;
                }
            }
            let store = store.clone();
            let path = path.to_owned();
            let remove = async move {
                let removed = match sc_files::StorePath::parse(&path) {
                    Ok(at) => store.delete(&at).await,
                    Err(e) => Err(e),
                };
                if let Err(e) = removed {
                    eprintln!(
                        "feldspar: removing `{path}` after its row was deleted: {}",
                        sc_error::format_chain(&e)
                    );
                }
            };
            match executor.serving(table) {
                Some(tx) => tx.after_commit(move || {
                    sc_catalog::spawn_scoped(remove);
                }),
                None => remove.await,
            }
        }
    }
}

/// Whether some row of `table` still has `path` in `column`.
async fn still_referenced(
    catalog: &Catalog,
    table: &Table,
    column: &str,
    path: &str,
    executor: &Executor,
) -> Result<bool> {
    let filter = Expr::col(column).eq(Expr::lit(Value::Text(path.to_owned())));
    let select = read_select(
        catalog,
        table,
        &RowQuery::new().where_(Some(filter)).limit(1),
    )?;
    Ok(!run_read_in(
        catalog,
        table,
        &select,
        Unchecked::system("file cleanup: is the file still referenced"),
        false,
        executor,
    )
    .await?
    .is_empty())
}

/// Raise the event one committed write is (§10.2), if anything is listening.
///
/// Two properties this function exists to hold, both of them in the TODO's words:
///
/// - **A write nobody observes pays nothing.** The `observes_writes` lookup comes
///   first, so the row is not even cloned for a table with no trigger on it.
/// - **A failing trigger does not fail the request or lose the write.** The write
///   has already committed by the time this runs, so an error here is *reported*
///   and the row still goes back to the caller. The dispatcher reports each
///   trigger's own failure; what reaches here is dispatch itself failing.
async fn emit(
    catalog: &Catalog,
    table: &Table,
    op: WriteOp,
    row: &Json,
    old_row: Option<Json>,
    caller: Authority<'_>,
    executor: &Executor,
) {
    if !catalog.observes_writes(&table.name, op) {
        return;
    }
    let write = TableWrite {
        table,
        op,
        row: row.clone(),
        old_row,
        caller: caller.principal(),
        // The transaction the write was made in travels with the event, so what
        // a listening trigger writes about it lands in the same transaction and
        // shares its fate (§10.3, decision 6). `None` on the pooled path, which
        // is every write outside a step or an import.
        tx: executor.serving(table).cloned(),
    };
    if let Err(e) = catalog.emit_write(write).await {
        eprintln!(
            "feldspar: dispatching the {op} event for `{}`: {}",
            table.name,
            sc_error::format_chain(&e)
        );
    }
}

/// One row by primary key, as the JSON an event carries — the pre-image an
/// update's `old_row` needs. `None` when no such row (or none the caller may
/// see, which for an event is the same thing: the update will not match either).
///
/// Read on the caller's [`Executor`], so a pre-image taken inside a transaction
/// sees what that transaction has written.
async fn read_row_in(
    catalog: &Catalog,
    table: &Table,
    pk: &str,
    id: &str,
    access: Unchecked<'_>,
    executor: &Executor,
) -> Result<Option<Json>> {
    let filter = pk_filter(table, pk, id)?;
    let select = read_select(catalog, table, &RowQuery::new().where_(Some(filter)))?;
    let rows = run_read_in(catalog, table, &select, access, false, executor).await?;
    Ok(rows.first().map(row_to_json))
}

/// `pk = id`, ANDed with the ownership guard when one applies.
fn guarded_filter(table: &Table, pk: &str, id: &str, guard: Option<Expr>) -> Result<Expr> {
    let base = pk_filter(table, pk, id)?;
    Ok(match guard {
        Some(guard) => base.and(guard),
        None => base,
    })
}

/// Coerce a whole JSON row body through [`column_value`], keyed by column — the
/// values an ownership formula is checked against before an insert or update
/// (§7.3) sees the database. Unknown columns are refused by name, exactly as
/// the write itself would.
pub(crate) fn coerce_row_values(
    table: &Table,
    body: &Json,
) -> Result<std::collections::BTreeMap<String, Value>> {
    let obj = require_object(body)?;
    let mut values = std::collections::BTreeMap::new();
    for (key, json) in obj {
        values.insert(key.clone(), column_value(table, key, json)?);
    }
    Ok(values)
}

/// The stored value of one column of the row addressed by `id` — a single cell,
/// for a caller that needs it for something other than serving the row (an
/// application's file endpoints resolve a `File` field's stored path this way,
/// §4). A missing row is a [`NotFound`](Error::not_found), exactly as
/// [`update_row`] reports one; an unknown column is refused by name. Routed
/// through an RLS caller context (§7.3) on an RLS table, so a cell a policy
/// withholds is a not-found rather than a leak.
pub async fn read_field(
    catalog: &Catalog,
    table: &Table,
    column: &str,
    id: &str,
    context: Unchecked<'_>,
) -> Result<Value> {
    if table.field(column).is_none() {
        return Err(Error::invalid(format!(
            "`{}` has no field `{column}`",
            table.name
        )));
    }
    let pk = single_pk(table)?;
    let select = Select::from(Source::table(table.name.clone()))
        .columns(vec![Projection::expr(Expr::col(column))])
        .filter(pk_filter(table, &pk, id)?);
    let rows = run_read(catalog, table, &select, context, false).await?;
    let row = rows
        .into_iter()
        .next()
        .ok_or_else(|| Error::not_found(format!("no row with {pk} = {id}")))?;
    row.values()
        .first()
        .cloned()
        .ok_or_else(|| Error::msg("single-column select returned no column"))
}

/// A row as a JSON object keyed by column name, values in natural JSON.
pub fn row_to_json(row: &Row) -> Json {
    let mut map = Map::with_capacity(row.len());
    for (name, value) in row.columns().iter().zip(row.values()) {
        map.insert(name.clone(), value_to_json(value));
    }
    Json::Object(map)
}

/// A written row's calculated fields computed after the read
/// ([`CalcPlan::complete`]), once the write has committed.
///
/// Two differences from a read, both because the row has already been
/// written. A failure says so — "the row was saved, but …" — rather than
/// reading as a write that did not happen. And inside a caller's
/// **transaction** the fields are left out: the row is not committed, and a
/// prediction reads it through the model's dataset on another connection,
/// where it is not there yet (or is still its old self).
async fn complete_written(
    catalog: &Catalog,
    table: &Table,
    plan: &CalcPlan,
    rows: Vec<Row>,
    executor: &Executor,
) -> Result<Vec<Row>> {
    if plan.is_complete() || executor.serving(table).is_some() {
        return Ok(rows);
    }
    plan.complete(catalog, table, rows).await.map_err(|e| {
        Error::invalid(format!(
            "the row was saved, but a calculated field of `{}` could not be computed for it: \
             {e}",
            table.name
        ))
    })
}

/// Refuse a write that names a non-stored calculated field — it has no column
/// (Phase 8). Called by insert and update before building the statement.
pub fn reject_calc_writes(table: &Table, columns: &Map<String, Json>) -> Result<()> {
    for key in columns.keys() {
        if table.field(key).is_some_and(|f| f.is_calc()) {
            return Err(Error::invalid(format!(
                "`{key}` is a calculated field and cannot be written"
            )));
        }
    }
    Ok(())
}

/// Refuse a write that names a `collab_doc` field (live updates L5.1) — from
/// REST, an action, the admin's row editor, GraphQL or a code body alike. A
/// document is merged, never overwritten: a whole value written over it would
/// discard every edit made concurrently with it. Only the document stream's
/// room and `live.document` write one, through [`write_document_in`].
fn reject_document_writes(table: &Table, columns: &Map<String, Json>) -> Result<()> {
    for key in columns.keys() {
        if table.field(key).is_some_and(DataField::is_collab_doc) {
            return Err(Error::invalid(format!(
                "`{key}` is a collaborative document and cannot be written directly: a whole \
                 value would overwrite the edits other people are making to it. It is edited \
                 through its document stream, or with `live.document` in a code body"
            )));
        }
    }
    Ok(())
}

/// Coerce a JSON value for a named column of `table`, validating it against the
/// field's type and attributes, and rejecting unknown columns.
///
/// Two steps (§2.3). First the JSON is coerced to a [`Value`] of the column's
/// **storage** type — the SQL type the column actually has, which a rich type
/// sits on. Then the value is checked against the field's full
/// [`TypeRef`](sc_types::TypeRef) *and* its configured attributes via
/// [`validate_with`](sc_types::TypeRef::validate_with): a basic type checks the
/// value family; a rich type also enforces its attributes (a `String`'s
/// `max_length`/`options`/`regex`, an `Integer`'s `min`/`max`).
///
/// Both failures are reported as an [`Error::invalid`] (an HTTP 400) **naming the
/// field**, because this message is shown to a user of an application, not only
/// to the admin — "`age`: must be at most 120, got 999" lands them on the input
/// to fix.
pub fn column_value(table: &Table, column: &str, json: &Json) -> Result<Value> {
    let field = table
        .field(column)
        .ok_or_else(|| Error::invalid(format!("`{}` has no field `{column}`", table.name)))?;
    let type_ = &field.base.type_;

    let value = json_to_value(&storage_type(type_), json).map_err(|e| field_error(column, e))?;
    type_
        .validate_with(&value, &field.base.attributes)
        .map_err(|e| field_error(column, e))?;
    Ok(value)
}

/// Validate a value written to a `File` field against its store, folder and MIME
/// rules (§3.5). A no-op for any field that is not a `File` kind, or a null/empty
/// value (nullability is a separate check).
///
/// The path must resolve to a **connected** store — an unresolvable store is an
/// error naming the store and the field, because a reference into a store that is
/// not there points at nothing — and its shape must satisfy the field's folder
/// and MIME constraints ([`sc_files::validate_file_path`]). The error names the
/// field, as it is shown to a user of an application, not only the admin.
fn validate_file_write(
    catalog: &Catalog,
    table: &Table,
    column: &str,
    value: &Value,
) -> Result<()> {
    let Some(field) = table.field(column) else {
        return Ok(());
    };
    let DataFieldKind::File {
        store,
        folder,
        mime_allow,
        ..
    } = &field.kind
    else {
        return Ok(());
    };
    // A null or empty path is absence, governed by the column's nullability, not
    // by the file rules.
    let path = match value {
        Value::Text(path) if !path.is_empty() => path.as_str(),
        _ => return Ok(()),
    };

    if !catalog.has_file_store(&store.0)? {
        return Err(Error::invalid(format!(
            "`{column}`: file store `{}` is not resolvable",
            store.0
        )));
    }
    sc_files::validate_file_path(path, folder.as_deref(), mime_allow)
        .map_err(|e| field_error(column, e))
}

/// Whether the writer may point the `File` field `column` at the path in `value`
/// — the check that keeps a File field from being a way to read (or, with
/// `on_delete: remove_file`, delete) a file by naming its path.
///
/// The field's download endpoint serves whatever path the row holds to whoever
/// may read the row, so the path a caller writes has to be one that is theirs to
/// hand out. The rule is the one [`sc_files::check_write`] applies to replacing
/// a file: a file with an **owner** may be attached by that owner alone, and one
/// with no owner by a caller whose role clears the path's floor. And the file
/// must **be there**: a caller who could name a path nothing is at yet would
/// hold a reference to whatever somebody else later uploads to it.
///
/// Admin authority — the admin's row editor, a trigger, a code body that was not
/// delegated — and a write with no caller at all attach any path, as they may
/// read any file. Not a `File` field, or a null/empty value, is nothing to check.
async fn may_attach_file(
    catalog: &Catalog,
    table: &Table,
    column: &str,
    value: &Value,
    context: Authority<'_>,
) -> Result<bool> {
    let Some(context) = context.principal() else {
        return Ok(true);
    };
    let Some(DataFieldKind::File { store, .. }) = table.field(column).map(|f| &f.kind) else {
        return Ok(true);
    };
    let path = match value {
        Value::Text(path) if !path.is_empty() => path.as_str(),
        _ => return Ok(true),
    };
    if context.role().is_admin() {
        return Ok(true);
    }
    let files = sc_catalog::open_checked_store(catalog, &store.0, context).await?;
    // Both or neither: a file the caller may write, and one that is there.
    let Ok(file) = files.writable(path).await else {
        return Ok(false);
    };
    Ok(matches!(file.stat().await, Ok(Some(stat)) if !stat.is_dir))
}

/// The refusal for a path [`may_attach_file`] turned down. One message whether
/// the file is missing or somebody else's, so that a write cannot be used to
/// find out which paths exist.
fn not_attachable(column: &str, value: &Value) -> Error {
    let path = match value {
        Value::Text(path) => path.as_str(),
        _ => "",
    };
    Error::invalid(format!(
        "`{column}`: `{path}` is not a file you may attach: upload it first, or use one you \
         uploaded"
    ))
}

/// A row the database **returned** — an insert's or a delete's `RETURNING` —
/// back as the typed values a reader works in.
///
/// The inverse of [`row_to_json`], and deliberately not [`column_value`]: these
/// values came out of the column, so there is nothing to validate them against.
/// Holding a returned row to the field's attribute rules would refuse a row the
/// database already holds — a `max_length` tightened after the row was written
/// is the admin's problem to fix, not a reason a delete cannot say what it
/// removed.
///
/// A column the table does not declare, and one whose text will not parse as
/// its declared type, is carried as the JSON it arrived as rather than dropped:
/// a value nobody asked about must not silently disappear on the way back.
pub fn json_row_values(table: &Table, row: &Json) -> std::collections::BTreeMap<String, Value> {
    let mut values = std::collections::BTreeMap::new();
    let Json::Object(obj) = row else {
        return values;
    };
    for (name, json) in obj {
        let typed = table
            .field(name)
            .map(|field| storage_type(&field.base.type_))
            .and_then(|basic| sc_types::json_to_value(&basic, json).ok())
            .unwrap_or_else(|| match json {
                Json::Null => Value::Null,
                other => Value::Json(other.clone()),
            });
        values.insert(name.clone(), typed);
    }
    values
}

/// A row as JSON — an event's row — as the typed values a formula or a filter
/// is evaluated against, each column coerced through its storage type. The
/// public door to the row layer's own reading of a row (see
/// [`json_row_values`]'s rules).
pub fn row_json_values(table: &Table, row: &Json) -> std::collections::BTreeMap<String, Value> {
    json_row_values(table, row)
}

/// The basic (storage) type a JSON value is coerced through: the type itself for
/// a basic field, or the SQL type a rich field sits on (a `String` stores as
/// `text`, an `Integer` as `int8`).
fn storage_type(type_: &TypeRef) -> BasicType {
    match type_.as_basic() {
        Some(basic) => basic.clone(),
        None => BasicType::from_sql_type(type_.sql_type()),
    }
}

/// Re-raise a value error against a named field, preserving the `Invalid` kind
/// (so it stays a 400) and prefixing the field name (§2.3). The specific
/// violation — from either coercion or validation, both `Invalid` — is kept; any
/// other kind falls back to its full display.
pub fn field_error(column: &str, e: Error) -> Error {
    let detail = match e.repr() {
        Repr::Invalid(message) => message.clone(),
        _ => e.to_string(),
    };
    Error::invalid(format!("`{column}`: {detail}"))
}

/// The single primary-key column of `table`, or an error when the table has a
/// composite or absent key (row addressing needs exactly one — composite keys
/// are post-MVP).
pub fn single_pk(table: &Table) -> Result<String> {
    match table.primary_key.as_slice() {
        [pk] => Ok(pk.clone()),
        [] => Err(Error::invalid(format!(
            "table `{}` has no primary key to address rows by",
            table.name
        ))),
        _ => Err(Error::invalid(format!(
            "table `{}` has a composite primary key (unsupported for row addressing)",
            table.name
        ))),
    }
}

/// The primary key of a **read** row, in the two forms a caller writing that row
/// back needs: the string [`update_row`] and [`delete_row`] address it by,
/// and the JSON an answer reports it as.
///
/// One function because there is one rule and it is easy to get subtly wrong: the
/// value goes out through the same rendering an API response uses, and the
/// *string* form is that rendering unquoted — a uuid key is its own text, an
/// integer key is its digits — which is exactly what [`pk_filter`] coerces back.
/// Both callers that resolve rows by predicate and then write them one at a time
/// (a row action's `update_rows`, a code body's `db.…update()`) share it.
pub fn row_key(
    table: &Table,
    pk: &str,
    values: &std::collections::BTreeMap<String, Value>,
) -> Result<(String, Json)> {
    let value = values.get(pk).filter(|v| !v.is_null()).ok_or_else(|| {
        Error::msg(format!(
            "a row selected from `{}` carries no `{pk}` to address it by",
            table.name
        ))
    })?;
    let json = value_to_json(value);
    let id = match &json {
        Json::String(s) => s.clone(),
        other => other.to_string(),
    };
    Ok((id, json))
}

/// `pk = <id>`, coercing the path-parameter string to the key column's type.
pub fn pk_filter(table: &Table, pk: &str, id: &str) -> Result<Expr> {
    let value = column_value(table, pk, &Json::String(id.to_owned()))?;
    Ok(Expr::col(pk).eq(Expr::lit(value)))
}

/// Whether this statement runs inside a caller-context transaction: **the table
/// decides**, not the caller — unless the statement itself reaches a table that
/// does.
///
/// It used to be "whenever a context was given", which worked only while the
/// context existed for RLS alone. Now the caller travels with every write (an
/// event has to say who caused it), so a `Some` on an ordinary table must not
/// silently wrap it in a transaction and a `SET LOCAL` no policy will ever read.
/// A context is still *required* to reach the policies: without one they see
/// `NULL` and deny, which is the fail-closed shape §7.3 depends on.
///
/// `reaches_rls` is the second half of that rule, and it is a property of the
/// *statement*: a read of an ordinary table that projects a correlated subquery
/// over an RLS-protected one runs that table's policies, so it needs the GUCs
/// too (see [`RowQuery::in_caller_context`]).
fn in_context<'a>(
    table: &Table,
    context: Option<&'a Principal>,
    reaches_rls: bool,
) -> Option<&'a Principal> {
    context.filter(|_| table.rls_enabled || reaches_rls)
}

/// The caller context a write runs in: [`in_context`]'s, and on a table whose
/// changes are recorded (§14.11, §14.12) the caller's too, because the
/// change-log trigger reads the writer's changeset from the same GUCs.
///
/// The system writes to an RLS table as the admin role; to a table that is only
/// change-logged it takes the provider, as it always has, and the trigger mints
/// the write's changeset.
fn write_context<'a>(table: &Table, context: Authority<'a>) -> Option<Cow<'a, Principal>> {
    if context.is_system() {
        return table.rls_enabled.then(|| context.as_principal());
    }
    let principal = context.principal();
    in_context(table, principal, false)
        .or(principal.filter(|_| table.change_log_enabled()))
        .map(Cow::Borrowed)
}

/// Run a `SELECT`, collecting its rows — through an RLS caller-context
/// transaction on an RLS table (§7.3) or one whose subqueries reach one, else on
/// a pooled connection via the table's provider.
pub(crate) async fn run_read(
    catalog: &Catalog,
    table: &Table,
    select: &Select,
    context: Unchecked<'_>,
    reaches_rls: bool,
) -> Result<Vec<Row>> {
    run_read_in(
        catalog,
        table,
        select,
        context,
        reaches_rls,
        &Executor::Pooled,
    )
    .await
}

/// [`run_read`] on a caller's executor: unchanged when it is
/// [`Pooled`](Executor::Pooled), and otherwise the caller's transaction, whose
/// GUCs (and whose deferred constraints) are already set.
pub(crate) async fn run_read_in(
    catalog: &Catalog,
    table: &Table,
    select: &Select,
    access: Unchecked<'_>,
    reaches_rls: bool,
    executor: &Executor,
) -> Result<Vec<Row>> {
    let context = access.authority();
    if let Some(tx) = executor.serving(table) {
        // The caller travels with the statement here, not with the transaction:
        // a step transaction has several writers, and each one's statements are
        // decided by the policies as *itself* (`SharedTx::run`).
        return tx
            .run(access, &Statement::Select(Box::new(select.clone())))
            .await;
    }
    // The system reaches an RLS table's policies as the admin role (`Authority`).
    let system = context.is_system().then(|| context.as_principal());
    let principal = context.principal().or(system.as_deref());
    match in_context(table, principal, reaches_rls) {
        // The context is `access`'s own authority (the admin role with no user
        // for the system), which is what `run_in_context` sets the GUCs from.
        Some(_) => {
            sc_catalog::run_in_context(
                catalog,
                access,
                &Statement::Select(Box::new(select.clone())),
            )
            .await
        }
        None => {
            catalog
                .provider(table, access)?
                .query(select)
                .await?
                .try_collect()
                .await
        }
    }
}

/// Run a write statement, collecting `RETURNING` rows — on the caller's
/// executor: their transaction when it serves this table, else an RLS
/// caller-context transaction on an RLS table, else the provider (see
/// [`run_read_in`]).
async fn run_write_in(
    catalog: &Catalog,
    table: &Table,
    statement: Statement,
    access: Unchecked<'_>,
    executor: &Executor,
) -> Result<Vec<Row>> {
    let context = access.authority();
    let outcome = match executor.serving(table) {
        Some(tx) => tx.run(access, &statement).await,
        None => match write_context(table, context) {
            // The context is `access`'s own authority (see `run_read_in`).
            Some(_) => sc_catalog::run_in_context(catalog, access, &statement).await,
            None => match catalog.provider(table, access)?.write(&statement).await {
                Ok(stream) => stream.try_collect().await,
                Err(e) => Err(e),
            },
        },
    };
    let deleting = matches!(statement, Statement::Delete(_));
    outcome.map_err(|e| constraint_message(table, deleting, e))
}

/// A constraint violation, said in the admin's own words.
///
/// A jointly-unique constraint is enforced by the database, so what a caller
/// sees when they break it is Postgres's `duplicate key value violates unique
/// constraint "sc_uq_member_org_email"` — which names an object they have never
/// heard of and does not say what to do. The admin wrote a sentence for exactly
/// this moment (it is why the constraint form asks for one); this is where it is
/// substituted, on **one** funnel, so every write path gets it: the admin UI,
/// the REST API, an action, a CSV import.
///
/// A row constraint arrives the same way — its trigger names itself in the
/// error's `CONSTRAINT` field, exactly as Postgres does for a unique violation,
/// so one lookup serves both. What the constraint changes is not only the
/// wording: a rule the *caller* broke is a 400 naming it, not the 500 an
/// unexplained database error deserves.
///
/// The integrity violations no admin wrote a message for — a foreign key, a
/// primary key, a field's own `UNIQUE`, a `CHECK`, a `NOT NULL` — are the
/// caller's fault just as surely, so they are a 400 too, in a sentence of ours
/// (see [`integrity_message`]): Postgres's says it in the *server's* locale and
/// names the table and the constraint.
///
/// Any other error passes through untouched, because inventing a friendly
/// message for a fault nobody anticipated is how a real one gets hidden.
fn constraint_message(table: &Table, deleting: bool, error: Error) -> Error {
    let chain = sc_error::format_chain(&error);
    match sc_catalog::violated_constraint(&table.constraints, &chain) {
        Some(constraint) => Error::invalid(match (&constraint.error_message, &constraint.kind) {
            (Some(message), _) => message.clone(),
            (None, sc_catalog::ConstraintKind::Unique { fields }) => unique_message(fields),
            // A row constraint's own sentence, raised by the trigger we
            // generated and naming the rule. Better than the whole chain, which
            // carries the statement and its bind count.
            (None, _) => database_message(&chain),
        }),
        None => integrity_message(table, deleting, &chain).map_or(error, Error::invalid),
    }
}

/// A sentence for an integrity violation (SQLSTATE `23502`, `23503`, `23505`,
/// `23514`) that names no constraint of the table's, or `None` for any other
/// error.
///
/// Read from the SQLSTATE and the constraint name `sc-db-postgres` appends,
/// never from the message, which is in whatever locale the server runs in. The
/// field is found by Postgres's default constraint names (`<table>_<field>_fkey`,
/// `_key`, `_check`, and `<table>_pkey`), which are the names Saltcorn's own
/// DDL gets because it names none of these. A constraint named any other way
/// (by hand, by an import, or on SQLite, which reports no name) still gets the
/// sentence, without the field. A foreign key that refuses a *delete* is
/// another table's, pointing at this row, and says so.
///
/// One `23514` keeps its own sentence: one a trigger *raised*, which is a
/// sentence somebody wrote for this moment rather than the server's. That is a
/// `23514` naming no constraint, or naming a Saltcorn row constraint
/// (`sc_ck_…`) of another table, reached by a cascading write.
fn integrity_message(table: &Table, deleting: bool, chain: &str) -> Option<String> {
    let constraint = violated_constraint_name(chain);
    let fields = constraint.map_or_else(Vec::new, |name| violated_fields(table, name));
    let named = |sentence: &str| match fields.is_empty() {
        true => sentence.to_owned(),
        false => format!("{}: {sentence}", fields.join(", ")),
    };
    match sqlstate(chain)? {
        "23502" => Some(match violated_column(chain) {
            Some(column) => format!("{column}: a value is required"),
            None => "a required field has no value".to_owned(),
        }),
        "23503" if deleting => Some("other rows still refer to this row".to_owned()),
        "23503" => Some(named("the referenced row does not exist")),
        "23505" => Some(unique_message(&fields)),
        "23514" => match constraint {
            None => Some(database_message(chain)),
            Some(name) if name.starts_with("sc_ck_") => Some(database_message(chain)),
            Some(_) => Some(named("the value breaks a rule of this table")),
        },
        _ => None,
    }
}

/// The constraint name `sc-db-postgres` appends to an error, when it has one.
fn violated_constraint_name(chain: &str) -> Option<&str> {
    appended(chain, "constraint")
}

/// The column name `sc-db-postgres` appends to an error, when the server named
/// one.
fn violated_column(chain: &str) -> Option<&str> {
    appended(chain, "column")
}

/// The name in ` (<what> "<name>")`.
fn appended<'a>(chain: &'a str, what: &str) -> Option<&'a str> {
    chain
        .split_once(&format!(" ({what} \""))
        .and_then(|(_, rest)| rest.split_once("\")"))
        .map(|(name, _)| name)
}

/// The refusal of a duplicate, naming the fields that must be unique.
fn unique_message(fields: &[String]) -> String {
    match fields {
        [] => "a row with this value already exists".to_owned(),
        [field] => format!("{field}: a row with this value already exists"),
        _ => format!(
            "{}: a row with these values already exists",
            fields.join(", ")
        ),
    }
}

/// The fields the constraint `name` is over, by its default Postgres name.
fn violated_fields(table: &Table, name: &str) -> Vec<String> {
    if name == format!("{}_pkey", table.name) {
        return table.primary_key.clone();
    }
    table
        .fields
        .iter()
        .map(|f| f.base.name.as_str())
        .find(|field| {
            ["fkey", "key", "check"]
                .iter()
                .any(|suffix| name == format!("{}_{field}_{suffix}", table.name))
        })
        .map(|field| vec![field.to_owned()])
        .unwrap_or_default()
}

/// The SQLSTATE in a driver error chain: the five characters `sc-db-postgres`
/// (and `sc-db-sqlite`, for the codes it maps) put in brackets after the
/// server's message.
fn sqlstate(chain: &str) -> Option<&str> {
    chain.match_indices(" [").find_map(|(i, _)| {
        let code = chain.get(i + 2..i + 7)?;
        let closed = chain.get(i + 7..i + 8) == Some("]");
        (closed && code.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(code)
    })
}

/// The server's own sentence out of a driver error chain.
///
/// `sc-db-postgres` formats a database failure as `<message> [<sqlstate>]`
/// (optionally ` (constraint "…")`) followed by the statement, so the message is
/// everything before the SQLSTATE. A chain in any other shape is returned whole:
/// a half-parsed error is worse than a verbose one.
pub fn database_message(chain: &str) -> String {
    let start = chain.find(": ").map_or(0, |i| i + 2);
    match chain[start..].find(" [") {
        Some(end) => chain[start..start + end].trim().to_owned(),
        None => chain.to_owned(),
    }
}

/// A JSON body that must be an object, e.g. a row.
pub fn require_object(body: &Json) -> Result<&Map<String, Json>> {
    body.as_object()
        .ok_or_else(|| Error::invalid("expected a JSON object body"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_catalog::DbId;
    use sc_db::PhysicalTable;
    use sc_types::Role;

    fn table(rls_enabled: bool) -> Table {
        let mut table = Table::from_physical(
            DbId::primary(),
            &PhysicalTable {
                name: "books".into(),
                schema: None,
                columns: Vec::new(),
                primary_key: vec!["id".into()],
                foreign_keys: Vec::new(),
                constraints: Vec::new(),
            },
        );
        table.rls_enabled = rls_enabled;
        table
    }

    /// The rule the caller context changed meaning under: it is *who is writing*
    /// (every write has one, so an event can say who caused it), and whether the
    /// statement runs in a GUC transaction is the **table's** business.
    ///
    /// Worth its own test because both halves are silent failures. Routing an
    /// ordinary write through a policy transaction costs a transaction and a
    /// `SET LOCAL` no policy will ever read; *not* routing an RLS one leaves the
    /// GUCs unset, which every generated policy reads as no access — the
    /// fail-closed shape §7.3 depends on.
    #[test]
    fn the_table_decides_the_caller_context_transaction_not_the_caller() {
        let caller = Principal::recorded(Role::ADMIN, None);
        assert!(in_context(&table(true), Some(&caller), false).is_some());
        assert!(in_context(&table(false), Some(&caller), false).is_none());
        assert!(in_context(&table(true), None, false).is_none());
    }

    /// …and the one thing that is *not* the table's business: a statement whose
    /// own subqueries reach a protected table.
    ///
    /// A GraphQL read of an ordinary `departments` that projects
    /// `employees_aggregate { count }` over an RLS-protected `employees` runs
    /// the employees' policies inside the departments' statement. Without the
    /// GUCs those policies see no caller and grant nothing, and the aggregate
    /// comes back `0` — a number that looks like an answer. So the *statement*
    /// gets to ask for the transaction the table did not need.
    #[test]
    fn a_statement_reaching_a_protected_table_asks_for_the_transaction_itself() {
        let caller = Principal::recorded(Role::ADMIN, None);
        assert!(in_context(&table(false), Some(&caller), true).is_some());
        // Still fail-closed on the other half: no context is no transaction,
        // whatever the statement reaches.
        assert!(in_context(&table(false), None, true).is_none());
    }

    /// `mail_account_prefs`, with an `account` key to another table.
    fn prefs() -> Table {
        let column = |name: &str| sc_db::Column {
            name: name.into(),
            sql_type: "text".into(),
            nullable: true,
            generated: None,
        };
        Table::from_physical(
            DbId::primary(),
            &PhysicalTable {
                name: "mail_account_prefs".into(),
                schema: None,
                columns: vec![column("id"), column("account"), column("signature")],
                primary_key: vec!["id".into()],
                foreign_keys: Vec::new(),
                constraints: Vec::new(),
            },
        )
    }

    /// An integrity violation no admin wrote a message for is a 400 in our
    /// sentence, naming the field and never the table or the constraint, and
    /// whatever locale the database server answers in.
    #[test]
    fn an_integrity_violation_is_refused_in_our_words_naming_the_field() {
        let message = |chain: &str| {
            let error = constraint_message(&prefs(), false, Error::database(chain.to_owned()));
            assert!(matches!(error.repr(), Repr::Invalid(_)), "{error}");
            error.to_string()
        };
        // The report's own text, from a server running in German.
        let german = "query failed: Einfügen oder Aktualisieren in Tabelle »mail_account_prefs« \
                      verletzt Fremdschlüssel-Constraint »mail_account_prefs_account_fkey« \
                      [23503] (constraint \"mail_account_prefs_account_fkey\"): INSERT …";
        let said = message(german);
        assert_eq!(said, "invalid: account: the referenced row does not exist");
        assert!(
            !said.contains("fkey") && !said.contains("Tabelle"),
            "{said}"
        );

        assert_eq!(
            message("duplicate key value [23505] (constraint \"mail_account_prefs_pkey\")"),
            "invalid: id: a row with this value already exists"
        );
        assert_eq!(
            message("dup [23505] (constraint \"mail_account_prefs_signature_key\")"),
            "invalid: signature: a row with this value already exists"
        );
        assert_eq!(
            message("verletzt Check-Constraint [23514] (constraint \"short_signature\")"),
            "invalid: the value breaks a rule of this table"
        );
        assert_eq!(
            message("Null-Wert in Spalte »signature« [23502] (column \"signature\")"),
            "invalid: signature: a value is required"
        );
        assert_eq!(
            message("NOT NULL constraint failed [23502]"),
            "invalid: a required field has no value"
        );
        // A delete another table's key forbids is about *this* row.
        let error = constraint_message(
            &prefs(),
            true,
            Error::database("verletzt [23503] (constraint \"mail_rules_prefs_fkey\")"),
        );
        assert_eq!(
            error.to_string(),
            "invalid: other rows still refer to this row"
        );
        // SQLite names no constraint: the sentence, without the field.
        assert_eq!(
            message("FOREIGN KEY constraint failed [23503]"),
            "invalid: the referenced row does not exist"
        );
        // A sentence a trigger raised was written for this moment, and stays.
        let raised = message("query failed: salaries are paid [23514]\n  sql: UPDATE …");
        assert!(raised.contains("salaries are paid"), "{raised}");
        assert!(!raised.contains("UPDATE"), "{raised}");
    }

    /// Anything that is not an integrity violation is left as it was: a fault
    /// of the server's is not the caller's to be told about politely.
    #[test]
    fn any_other_database_error_passes_through() {
        for chain in [
            "connection refused",
            "relation does not exist [42P01]",
            "permission denied [42501] (constraint \"x\")",
        ] {
            let error = constraint_message(&prefs(), false, Error::database(chain.to_owned()));
            assert!(matches!(error.repr(), Repr::Database(_)), "{error}");
        }
    }
}
