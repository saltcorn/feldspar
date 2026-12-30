//! Runtime enforcement of ownership formulas (§7.3, TODO Phase 5).
//!
//! The access rule this module implements, stated once: **allowed = the caller
//! meets the operation's `min_role` OR the table's ownership formula grants
//! this row** for this user and operation. Ownership *extends* access below
//! the role floor; it never narrows what a role already has — a caller at or
//! above the floor takes the ordinary unfiltered path and this module never
//! runs for them.
//!
//! Two evaluation strategies, chosen per formula:
//!
//! - **Symbolic** where possible: reads AND the translated predicate
//!   (`UserEnv::Inline`, flags folded) into the SELECT, and guarded writes AND
//!   it into the UPDATE/DELETE's WHERE — the database does the filtering and a
//!   denied row is indistinguishable from an absent one.
//! - **Reified** where not ([`TranslateError::Untranslatable`]): rows are
//!   fetched *with their Ⱶ-join values projected alongside* (one query, not a
//!   round trip per row) and the formula runs in the [`JsEvaluator`]. An
//!   evaluation error **denies** — the evaluator contract — and a missing
//!   evaluator is a configuration error, never an open door.
//!
//! Writes check the row **twice** where it matters (§6's USING/WITH CHECK
//! semantics, here at runtime): an update must be granted on the existing row
//! *and* on the proposed row, so a user cannot move a row out of their own
//! ownership; an insert is checked against the proposed row with `_insert`.

use sc_types::Role;
use std::collections::BTreeMap;
use std::sync::Arc;

use sc_auth::{COL_ID, COL_ROLE, User};
use sc_catalog::{
    Catalog, Principal, Table, Unchecked, prefetch_bindings, prefetch_bindings_in,
    prefetch_relations,
};
use sc_db::Row;
use sc_error::{Error, Result};
use sc_expr::{
    Env, Formula, FormulaCall, JsEvaluator, Operation, TranslateError, UserEnv, join_path_expr,
    translate, translate_rooted,
};
use sc_query::{Expr, OrderBy, Projection, Select, Source, Value};
use serde_json::{Map, Value as Json};

use crate::rows;
use sc_types::value_to_json;

/// The check that stands behind every unchecked row operation this module
/// makes for a caller: the floor it just compared, the formula it just
/// evaluated, or the RLS policies it routes the statement through.
pub const OWNERSHIP_RULE: &str = "the ownership rule (sc-access ownership.rs)";

/// `caller`'s access, as this module has just decided it.
fn decided(caller: &Principal) -> Unchecked<'_> {
    Unchecked::vouched(caller, OWNERSHIP_RULE)
}

/// The system read the ownership checks make of an existing row, to decide on
/// it: a read that returns nothing to the caller.
const CHECK_READ: Unchecked<'static> = Unchecked::system("ownership check: read the existing row");

/// Whether the caller meets a `min_role` floor (lower role = more privileged).
pub fn meets(user: Option<&User>, min_role: Role) -> bool {
    sc_auth::role_of(user).meets(min_role)
}

/// The [`Principal`] a row operation runs under: the caller's role, and —
/// when logged in — their fields as the JSON object the `sc.user` GUC carries,
/// exactly the shape `UserEnv::Guc`'s
/// `current_setting('sc.user', …)::jsonb ->> 'x'` reads. Anonymous callers
/// carry only the role, so the policies' `current_setting('sc.user', true)`
/// reads `NULL` and `user === null` decides.
///
/// It travels with **every** write, not only with the RLS ones it was built for:
/// off an RLS table it sets nothing and decides nothing, and is simply who the
/// table event reports as the cause (§10.2).
pub fn principal_of(user: Option<&User>) -> Principal {
    principal_at(sc_auth::role_of(user), user)
}

/// [`principal_of`] at an **explicit** role — a caller whose authority is not
/// its user's own: an agent run's caller, a code body's handle, a history
/// reader. Never a way to the unchecked layer: that takes an
/// [`AdminPrincipal`](sc_catalog::AdminPrincipal) (TODO-type-hardening H3.1),
/// which an administrator's own row endpoints get from their session proof.
pub fn principal_at(role: Role, user: Option<&User>) -> Principal {
    // The application and the guest session of the request this runs inside
    // (TODO-payments P1.3, P1.5): what the event a write raises reports, and the
    // `sc.session` an RLS policy reads.
    Principal::recorded(role, user.map(User::fields_json)).in_current_origin()
}

/// The user object as the formula sees it: `id`, `role`, and every extra field
/// — the same map both the `Inline` translation env and the reified
/// [`FormulaCall`] consume, so the two evaluators see one user by construction.
fn user_values(user: Option<&User>) -> Option<BTreeMap<String, Value>> {
    user.map(|u| {
        let mut map = u.extra().clone();
        map.insert(COL_ID.to_owned(), Value::Uuid(u.id()));
        map.insert(COL_ROLE.to_owned(), Value::Int(i64::from(u.role())));
        map
    })
}

/// The caller's guest session as a formula sees it (TODO-payments P1.5):
/// `session` bound to `{ id }`, or to null for a caller without one.
///
/// Read from the origin the request runs inside rather than passed down beside
/// the user: every function here is reached with the user alone, and the
/// transport is what knows the session ([`sc_catalog::Origin`]). A signed-in
/// caller never has one — the transport resolves a guest session only for
/// somebody who is not signed in.
fn session_values() -> sc_expr::AmbientValues {
    let origin = sc_catalog::current_origin();
    let mut ambient = sc_expr::session_ambient(origin.session.as_deref());
    // And the values the caller presented, as `_request` (TODO-type-hardening
    // H7.5): an object of strings, empty when nothing was presented.
    ambient.insert(sc_expr::Ambient::Request, Some(origin.request.to_ambient()));
    ambient
}

/// The rows of `table` a caller may read, applying §7.3's rule to a
/// [`RowQuery`](rows::RowQuery) rather than to "everything".
///
/// The one entry point for a reader that is **not** an API surface — today an
/// agent's `query_table` tool (§11.3), which must see exactly what the person
/// chatting would see through the REST API and not one row more. Sharing this
/// function rather than the rule is the point: a second implementation of "meets
/// the floor OR the formula grants it" is a second place for it to be subtly
/// wrong, and the one that is wrong is the one nobody is looking at.
///
/// `role` is passed explicitly rather than read off `user` because a caller is
/// not always a user: a trigger-started agent run carries the trigger's
/// authority (admin) with no user attached, and an anonymous reader carries
/// public with the same. A caller the floor does not admit and no formula
/// extends gets an [`Error::auth`] naming the table — the reader here is a tool
/// result a model has to be able to act on, not an HTTP status.
pub async fn read_rows_as(
    cat: &Catalog,
    table: &Table,
    query: &rows::RowQuery,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<Json> {
    read_rows_as_in(
        cat,
        table,
        query,
        role,
        user,
        evaluator,
        &rows::Executor::Pooled,
    )
    .await
}

/// [`read_rows_as`] on a caller's [`Executor`](rows::Executor): the same rule,
/// read inside the caller's transaction (offline sync's pull reads every table
/// from one snapshot).
pub async fn read_rows_as_in(
    cat: &Catalog,
    table: &Table,
    query: &rows::RowQuery,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<Json> {
    let granted = read_row_values_as_in(cat, table, query, role, user, evaluator, executor).await?;
    Ok(Json::Array(
        granted
            .iter()
            .map(|values| {
                // What this renders is read by a client — an agent's tools, a
                // device's offline pull — so it is an `ApiRow`: no hidden
                // column, and a secret is its sentinel.
                crate::ApiRow::of_values(table, values).into_json()
            })
            .collect(),
    ))
}

/// [`read_rows_as`] as **query values** rather than as the JSON wire shape —
/// the same rule, the same statements, read by a caller that needs the values
/// typed and needs the [`RowQuery::extra`](rows::RowQuery::extra) projections
/// it asked for.
///
/// The GraphQL provider is that caller (§13.4): a `Decimal` must reach the wire
/// exact rather than through a JSON number, and a requested `manager { email }`
/// rides back as an aliased extra column that the row's JSON rendering would
/// drop. Sharing the *function* rather than the rule is the whole point — this
/// is where "meets the floor OR the formula grants it" lives, and
/// [`read_rows_as`] is now a rendering of it.
pub async fn read_row_values_as(
    cat: &Catalog,
    table: &Table,
    query: &rows::RowQuery,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<Vec<BTreeMap<String, Value>>> {
    read_row_values_as_in(
        cat,
        table,
        query,
        role,
        user,
        evaluator,
        &rows::Executor::Pooled,
    )
    .await
}

/// [`read_row_values_as`] on a caller's [`Executor`](rows::Executor).
pub(crate) async fn read_row_values_as_in(
    cat: &Catalog,
    table: &Table,
    query: &rows::RowQuery,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<Vec<BTreeMap<String, Value>>> {
    let ctx = principal_at(role, user);
    read_row_values_by(cat, table, query, &ctx, user, evaluator, executor).await
}

/// [`read_row_values_as_in`] for a caller who is already a [`Principal`]
/// ([`Scoped`](crate::Scoped)): the role is the principal's, and `user` is the
/// principal's user read back as a [`User`] for the ownership formula.
pub(crate) async fn read_row_values_by(
    cat: &Catalog,
    table: &Table,
    query: &rows::RowQuery,
    ctx: &Principal,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<Vec<BTreeMap<String, Value>>> {
    let role = ctx.role();
    if let Some(search) = &query.search {
        crate::search::require_answerable(cat, table, search).await?;
    }
    // The database enforces this table's ownership: run the read in a
    // caller-context transaction and let the policies decide, exactly as the
    // REST provider's RLS path does.
    //
    // A read of an *unprotected* table needs the same transaction when one of
    // its own projections reaches a protected one — a correlated aggregate over
    // an RLS child (§13.4). The context is built either way and the row layer
    // decides whether the statement is wrapped, so the two rules stay in the one
    // place that knows them.
    let reaches_rls = table.rls_enabled || query.in_caller_context;
    if table.rls_enabled {
        return rows::list_row_values_in(cat, table, query, decided(ctx), executor).await;
    }
    if role.meets(table.access.min_role_read) {
        return rows::list_row_values_in(cat, table, query, decided(ctx), executor).await;
    }
    let Some(rule) = table.read_rule() else {
        return Err(Error::auth(format!("you may not read `{}`", table.name)));
    };
    let formula = &*rule;

    let shape = cat.schema_shape()?;
    let env = UserEnv::Inline(user_values(user));
    let session = session_values();
    let calc = table.calc_formulas();
    // One instant for the statement (TODO-type-hardening H7.2): the SQL
    // predicate and every row the evaluator decides read the same `new Date()`.
    let now = chrono::Utc::now();
    match translate(
        formula,
        Operation::Read,
        &Env::new(&env)
            .with_calc(&calc)
            .with_ambient(&session)
            .with_now(now),
        &shape,
        &table.name,
    ) {
        // The database filters, and the caller's own filter, ordering and bound
        // ride along in the same statement.
        Ok(pred) => {
            rows::list_row_values_in(
                cat,
                table,
                &query.clone().and_filter(pred),
                decided(ctx),
                executor,
            )
            .await
        }
        // The formula needs JavaScript. The filter and the ordering still go to
        // the database — the ordering survives because filtering preserves it —
        // but the **bound does not**: a `LIMIT`/`OFFSET` applied before the
        // evaluator has spoken would count rows the caller may not see, and
        // answer "10 rows" with three (or page past rows that were never
        // theirs). So both are applied here, after.
        Err(TranslateError::Untranslatable(_)) => {
            let evaluator = require_evaluator(evaluator)?;
            let fetched = fetch_rows_with_joins(
                cat,
                table,
                formula,
                &shape,
                FetchShape {
                    filter: query.filter.clone(),
                    order: &query.order,
                    extra: &query.extra,
                    context: decided(ctx),
                    reaches_rls,
                    executor: executor.clone(),
                },
            )
            .await?;
            let limit = query.limit.unwrap_or(u64::MAX);
            let offset = query.offset.unwrap_or(0);
            // A per-partition bound is a bound, so it waits for the evaluator
            // for exactly the same reason: "three employees each" counted over
            // rows the caller may not see is three of somebody else's.
            let mut counted: BTreeMap<String, u64> = BTreeMap::new();
            let mut passed = 0_u64;
            let mut granted = Vec::new();
            let mut failed: Option<Error> = None;
            let analysis = formula.validate(&shape, &table.name)?;
            let mut fetched = fetched.into_iter();
            'pages: loop {
                // What the formula reads beyond the row and its Ⱶ-joins, a page
                // of rows at a time, so a bounded read stops early.
                let page: Vec<_> = fetched.by_ref().take(DECIDED_AT_ONCE).collect();
                if page.is_empty() {
                    break;
                }
                let related =
                    prefetch_relations(cat, &analysis, &shape, &page, executor.shared()).await?;
                for (values, related) in page.into_iter().zip(related) {
                    if granted.len() as u64 >= limit {
                        break 'pages;
                    }
                    let mut bound = values.clone();
                    bound.extend(related);
                    let verdict = match prefetch_bindings_in(
                        cat,
                        table,
                        &analysis,
                        &shape,
                        &mut bound,
                        executor.shared(),
                    )
                    .await
                    {
                        Ok(()) => {
                            verdict(evaluator, formula, Operation::Read, user, &bound, None, now)
                                .await
                        }
                        Err(e) => Err(e),
                    };
                    match verdict {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(e) => {
                            failed.get_or_insert(e);
                            continue;
                        }
                    }
                    if let Some(part) = &query.partition {
                        let n = counted
                            .entry(rows::group_key(values.get(&part.by)))
                            .or_insert(0);
                        *n += 1;
                        let skip = part.offset.unwrap_or(0);
                        let last = skip.saturating_add(part.limit.unwrap_or(u64::MAX));
                        if *n <= skip || *n > last {
                            continue;
                        }
                    }
                    passed += 1;
                    if passed > offset {
                        granted.push(values);
                    }
                }
            }
            if let Some(e) = failed {
                log_read_failure(table, formula, user, &e);
            }
            Ok(granted)
        }
        Err(e) => Err(e.into()),
    }
}

/// Whether the caller's read of the one row of `table` whose key is `key`
/// returns it — the verdict a live `row` topic is subscribed and re-checked by
/// (TODO.md "Live updates" §3).
///
/// [`read_row_values_as`] with `pk = key`, so it is **the** read rule and not a
/// copy of it: the floor, the ownership formula (translated or reified), and a
/// table's RLS policies in a caller-context transaction, all exactly as the
/// application's REST read applies them. A row that does not exist and a row
/// the caller may not read are both `false` — deliberately one answer — and so
/// is a key that could not be a key of this table at all (`abc` for an integer
/// key names no row). A caller below the floor of a table with no formula is
/// `false` rather than an error, for the same reason.
pub async fn row_readable_as(
    cat: &Catalog,
    table: &Table,
    key: &str,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<bool> {
    let pooled = rows::Executor::Pooled;
    row_readable_as_in(cat, table, key, role, user, evaluator, &pooled).await
}

/// [`row_readable_as`] on a caller's [`Executor`](rows::Executor), so a row its
/// transaction has written is decided as it is there.
pub async fn row_readable_as_in(
    cat: &Catalog,
    table: &Table,
    key: &str,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<bool> {
    let pk = rows::single_pk(table)?;
    let Ok(filter) = rows::pk_filter(table, &pk, key) else {
        return Ok(false);
    };
    let query = rows::RowQuery {
        filter: Some(filter),
        limit: Some(1),
        ..rows::RowQuery::new()
    };
    match read_row_values_as_in(cat, table, &query, role, user, evaluator, executor).await {
        Ok(found) => Ok(!found.is_empty()),
        // No floor met and no formula to extend it: nothing here is theirs.
        Err(e) if matches!(e.repr(), sc_error::Repr::Auth(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether the caller may **update** the one row of `table` whose key is `key`
/// — what a page publishing on a live `row` topic needs (TODO.md "Live
/// updates" §3 rule 7, L4.1): §7.3's rule for an update, *meets
/// `min_role_write` OR the ownership formula grants `update` on the row as it
/// stands*.
///
/// The row is read as the system (an admin context, so an RLS table's
/// policies do not hide it), and the formula is then decided **reified**
/// against it by [`row_allowed`], the single-row check every sub-floor write
/// takes; an RLS table's policies are specified to give the same verdicts, so
/// one path serves both. Nothing is written. A missing row, a key that could
/// not be this table's, and a refusal are all `false`, for
/// [`row_readable_as`]'s reason.
pub async fn row_updatable_as(
    cat: &Catalog,
    table: &Table,
    key: &str,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<bool> {
    row_writable_as(cat, table, key, Operation::Update, role, user, evaluator).await
}

/// Whether the caller may **delete** the one row of `table` whose key is `key`:
/// [`row_updatable_as`]'s rule for `_delete`. Nothing is written — what a
/// checklist's `data.expect_denied` asks, which must not delete the row it is
/// asking about.
pub async fn row_deletable_as(
    cat: &Catalog,
    table: &Table,
    key: &str,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<bool> {
    row_writable_as(cat, table, key, Operation::Delete, role, user, evaluator).await
}

/// Whether the caller may **insert** `body` into `table`: *meets
/// `min_role_write` OR the ownership formula grants `_insert` on the row as it
/// would be written* (defaults filled in first, as [`insert_row_as`] does).
/// Nothing is written. An RLS table is decided by the same formula its policies
/// were generated from, as [`row_updatable_as`] decides one.
pub async fn row_insertable_as(
    cat: &Catalog,
    table: &Table,
    body: &Json,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<bool> {
    if role.meets(table.access.min_role_write) {
        return Ok(true);
    }
    let Some(formula) = &table.ownership else {
        return Ok(false);
    };
    let caller = principal_at(role, user);
    let pooled = rows::Executor::Pooled;
    let body = rows::fill_defaults(cat, table, body, caller.user(), &pooled).await?;
    let proposed = proposed_insert_row(table, &body)?;
    row_allowed(
        cat,
        table,
        formula,
        Operation::Insert,
        user,
        evaluator,
        &proposed,
    )
    .await
}

/// [`row_updatable_as`] and [`row_deletable_as`], for `op`.
async fn row_writable_as(
    cat: &Catalog,
    table: &Table,
    key: &str,
    op: Operation,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
) -> Result<bool> {
    let pk = rows::single_pk(table)?;
    let Ok(filter) = rows::pk_filter(table, &pk, key) else {
        return Ok(false);
    };
    let context = CHECK_READ;
    let existing = match &table.ownership {
        // With the formula's Ⱶ-join values, which `row_allowed` would
        // otherwise fetch link by link.
        Some(formula) => {
            let shape = cat.schema_shape()?;
            fetch_rows_with_joins(
                cat,
                table,
                formula,
                &shape,
                FetchShape {
                    filter: Some(filter),
                    reaches_rls: table.rls_enabled,
                    ..FetchShape::new(context)
                },
            )
            .await?
        }
        None => {
            let query = rows::RowQuery {
                filter: Some(filter),
                limit: Some(1),
                ..rows::RowQuery::new()
            };
            rows::list_row_values(cat, table, &query, CHECK_READ).await?
        }
    };
    let Some(existing) = existing.into_iter().next() else {
        return Ok(false);
    };
    if role.meets(table.access.min_role_write) {
        return Ok(true);
    }
    let Some(formula) = &table.ownership else {
        return Ok(false);
    };
    row_allowed(cat, table, formula, op, user, evaluator, &existing).await
}

/// One image of a row — as a write left it, or as it was before — held so its
/// read access can be decided for any number of callers (TODO.md "Live
/// updates" §3 rule 5, L3.8).
///
/// The live hub's question about a `table_changes` element is "may *this*
/// subscriber read the row this change carries?", asked once per distinct
/// subscriber and about a row that a read can no longer return: the old image
/// of an update or a delete is gone from the table. So this is §7.3's rule
/// applied to the image itself, the way [`row_allowed`] applies it to a
/// proposed row:
///
/// - a caller who meets `min_role_read` reads it, and nothing is evaluated;
/// - a table with no ownership formula grants nobody else anything;
/// - the formula `owner === user.id` (either way round, `==` too, on a plain
///   column) is a comparison of the column with the caller's id, decided here
///   with no isolate and no I/O — the commonest formula there is;
/// - any other formula is evaluated **reified** in the [`JsEvaluator`] — the
///   reference evaluator, whose verdicts an RLS table's policies and the
///   translated predicate are specified to equal — against the image with its
///   Ⱶ-join and Ↄ-relation values prefetched by
///   [`prefetch_bindings`](sc_catalog::prefetch_bindings). The prefetch is made
///   **once per image**, on the first caller who needs it, and shared by every
///   caller after: the bindings are a function of the row, not of who asks.
///
/// Everything that goes wrong denies, as [`allowed`] does: a formula that no
/// longer validates, a prefetch that fails, a missing evaluator. The error is
/// handed back once so the caller can say so; the verdict is `false` either
/// way, and a failed prefetch is not retried for the next caller.
pub struct RowImage<'a> {
    table: &'a Table,
    values: BTreeMap<String, Value>,
    /// `None` until a caller below the floor needed the formula's bindings;
    /// then whether fetching them worked.
    prepared: Option<std::result::Result<(), String>>,
}

impl<'a> RowImage<'a> {
    /// The image `row` (an event's JSON row) of a row of `table`.
    pub fn new(table: &'a Table, row: &Json) -> RowImage<'a> {
        RowImage {
            table,
            values: rows::row_json_values(table, row),
            prepared: None,
        }
    }

    /// The image's column values, typed by the table's columns.
    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    /// Whether the formula is one this image is decided for without the
    /// evaluator — the role floor, no formula, or `owner === user.id`.
    pub fn needs_evaluator(&self, role: Role) -> bool {
        self.table.access.min_role_read.outranks(role)
            && self
                .table
                .read_rule()
                .is_some_and(|formula| owner_column(self.table, &formula).is_none())
    }

    /// Whether a caller with `role`, signed in as `user` (or not), may read
    /// this image. `Err` only to say why a denial was not a verdict — the
    /// caller treats it as `false`.
    pub async fn readable(
        &mut self,
        cat: &Catalog,
        role: Role,
        user: Option<&User>,
        evaluator: Option<&Arc<dyn JsEvaluator>>,
    ) -> Result<bool> {
        let table = self.table;
        if role.meets(table.access.min_role_read) {
            return Ok(true);
        }
        let Some(rule) = table.read_rule() else {
            return Ok(false);
        };
        let formula = &*rule;
        if let Some(column) = owner_column(table, formula) {
            return Ok(match user {
                // `user.id` of nobody throws in the evaluator, which denies.
                None => false,
                Some(user) => is_user_id(self.values.get(column), user),
            });
        }
        if self.prepared.is_none() {
            let fetched = async {
                let shape = cat.schema_shape()?;
                let analysis = formula.validate(&shape, &table.name)?;
                prefetch_bindings(cat, table, &analysis, &shape, &mut self.values).await
            }
            .await;
            self.prepared = Some(fetched.map_err(|e| sc_error::format_chain(&e)));
            if let Some(Err(reason)) = &self.prepared {
                return Err(Error::msg(format!(
                    "the values `{}`'s ownership formula reads could not be fetched for a \
                     changed row, so nobody below its read role is sent the change: {reason}",
                    table.name
                )));
            }
        }
        if !matches!(self.prepared, Some(Ok(()))) {
            return Ok(false);
        }
        let evaluator = require_evaluator(evaluator)?;
        Ok(allowed(
            evaluator,
            formula,
            Operation::Read,
            user,
            &self.values,
            chrono::Utc::now(),
        )
        .await)
    }
}

/// The column `formula` compares with the caller's id when it is exactly
/// `column === user.id` (or `user.id === column`, or `==`), on a plain, stored
/// column of `table`, optionally behind `_read &&` — `None` for every other
/// formula. Only ever asked about a read.
fn owner_column<'f>(table: &Table, formula: &'f Formula) -> Option<&'f str> {
    use sc_expr::{Ast, BinaryOp, MemberProp};
    let mut ast = formula.ast();
    // `_read && column === user.id` — the users table's self-read rule — is
    // the same comparison for a read, which is all an image is asked.
    if let Ast::Binary {
        op: BinaryOp::And,
        l,
        r,
    } = ast
        && matches!(l.as_ref(), Ast::Ident(flag) if flag == "_read")
    {
        ast = r;
    }
    let Ast::Binary { op, l, r } = ast else {
        return None;
    };
    if !matches!(op, BinaryOp::StrictEq | BinaryOp::Eq) {
        return None;
    }
    let is_user_id = |ast: &Ast| {
        matches!(
            ast,
            Ast::Member { obj, prop: MemberProp::Static(prop), optional: false }
                if prop == COL_ID && matches!(obj.as_ref(), Ast::Ident(name) if name == "user")
        )
    };
    let column = match (l.as_ref(), r.as_ref()) {
        (Ast::Ident(column), other) | (other, Ast::Ident(column)) if is_user_id(other) => column,
        _ => return None,
    };
    let field = table.field(column)?;
    (!field.is_calc()).then_some(column.as_str())
}

/// Whether a column's value is the caller's id, as the evaluator's `===`
/// would find it: the id itself, or text spelling it exactly as the user
/// object does (the hyphenated lower-case form). Null, absent and any other
/// type are not equal to a string.
fn is_user_id(value: Option<&Value>, user: &User) -> bool {
    match value {
        Some(Value::Uuid(id)) => *id == user.id(),
        Some(Value::Text(text)) => *text == user.id().hyphenated().to_string(),
        _ => false,
    }
}

/// How this caller's permission to read `table` can be expressed **inside** a
/// statement — the form an aggregate needs, because an aggregate observes rows
/// without returning them.
///
/// A read that returns rows can decide row by row (the reified path); an
/// aggregate cannot. `count(*)` is computed by the database over whatever the
/// `WHERE` leaves, so either the rule is a predicate the `WHERE` can carry or
/// there is no honest answer at all.
pub enum AggregateGuard {
    /// The rule is the database's: `table` has RLS, so its policies decide —
    /// but only inside a caller-context transaction, which the statement
    /// carrying the aggregate therefore has to run in.
    InContext,
    /// The rule is this predicate (`None` for a caller at or above the floor,
    /// who is restricted by nothing).
    Predicate(Option<Expr>),
}

/// The guard restricting an aggregate over `table` to the rows this caller may
/// read, with the table's columns named through `root` — its own name for an
/// aggregate over the table itself, or a subquery alias for a correlated one.
///
/// The two refusals are the point (docs/GRAPHQL_API.md §5):
///
/// - A caller the floor does not admit and no formula extends may not read the
///   table, so they may not count it either.
/// - An **untranslatable** formula refuses the aggregate, naming the table. A
///   formula only the evaluator can decide cannot filter rows inside a
///   statement, and a count over rows the caller cannot see is a leak that a
///   plausible number hides. A refusal is loud; a wrong number is not.
pub fn aggregate_guard(
    cat: &Catalog,
    table: &Table,
    root: &str,
    role: Role,
    user: Option<&User>,
) -> Result<AggregateGuard> {
    if table.rls_enabled {
        return Ok(AggregateGuard::InContext);
    }
    if role.meets(table.access.min_role_read) {
        return Ok(AggregateGuard::Predicate(None));
    }
    let Some(rule) = table.read_rule() else {
        return Err(Error::auth(format!("you may not read `{}`", table.name)));
    };
    let formula = &*rule;
    let shape = cat.schema_shape()?;
    let env = UserEnv::Inline(user_values(user));
    let session = session_values();
    let calc = table.calc_formulas();
    match translate_rooted(
        formula,
        Operation::Read,
        &Env::new(&env).with_calc(&calc).with_ambient(&session),
        &shape,
        &table.name,
        root,
    ) {
        Ok(pred) => Ok(AggregateGuard::Predicate(Some(pred))),
        Err(TranslateError::Untranslatable(what)) => Err(Error::invalid(format!(
            "`{}` cannot be aggregated for you: its ownership formula ({what}) has to be \
             decided row by row, and an aggregate over rows you may not read would be a \
             number nobody can check",
            table.name
        ))),
        Err(e) => Err(e.into()),
    }
}

/// How this caller's permission to read `table` can be carried by a **Ⱶ-join**
/// — a correlated subquery over `table` projected as a column of some *other*
/// table's read.
///
/// The sibling of [`AggregateGuard`], for the other thing a read does inside
/// somebody else's statement. It has one fewer option, and that is the whole
/// point: a join subquery is built by [`join_path_expr`] out of the schema
/// shape, and there is nowhere in it to AND a predicate. So the rule can be
/// carried by the database's own policies or it cannot be carried at all.
pub enum JoinAccess {
    /// The caller meets the table's read floor, so nothing restricts the join.
    Unrestricted,
    /// The table's rule is the database's: its policies decide, inside a
    /// caller-context transaction the enclosing statement therefore has to run
    /// in.
    InContext,
}

/// Whether a Ⱶ-join into `table` may be projected for this caller.
///
/// A joined row is *read*, and the values it yields are the target table's, so
/// the target table's read rule has to hold — the same argument
/// [`read_row_values_as`] makes for a list and [`aggregate_guard`] makes for a
/// count. Two refusals, both naming the table:
///
/// - A caller the floor does not admit and no formula extends may not read the
///   table, so they may not read it through a key either.
/// - A caller whose access comes from an **ownership formula** is refused too,
///   translatable or not. A formula decides *which rows*, and a join subquery
///   has no `WHERE` this provider owns to put that decision in; answering
///   anyway would hand the caller a row they do not own, one column at a time,
///   which is the quietest possible leak. Reading the table directly still
///   works and still applies the formula.
pub fn join_guard(table: &Table, role: Role) -> Result<JoinAccess> {
    if table.rls_enabled {
        return Ok(JoinAccess::InContext);
    }
    if role.meets(table.access.min_role_read) {
        return Ok(JoinAccess::Unrestricted);
    }
    match table.read_rule() {
        Some(_) => Err(Error::invalid(format!(
            "`{}` cannot be read through a key by you: your access to it comes from its \
             ownership formula, which decides row by row, and a related row is read as a \
             subquery of another table's query with no room for that decision — query \
             `{}` directly instead",
            table.name, table.name
        ))),
        None => Err(Error::auth(format!("you may not read `{}`", table.name))),
    }
}

/// One aggregate read over `table` — the caller's `aggregates`, over the rows
/// `filter` leaves that this caller may read.
///
/// [`read_row_values_as`]'s sibling for a question about rows rather than about
/// a row, and the same rule: the floor, the formula, or the database's own
/// policies, chosen by [`aggregate_guard`]. What it will not do is fall back to
/// the evaluator — see there.
pub async fn aggregate_values_as(
    cat: &Catalog,
    table: &Table,
    aggregates: Vec<Projection>,
    filter: Option<Expr>,
    role: Role,
    user: Option<&User>,
) -> Result<BTreeMap<String, Value>> {
    let query = rows::RowQuery::new().where_(filter);
    let grouped = aggregate_grouped_as(cat, table, aggregates, &query, role, user).await?;
    Ok(grouped.into_iter().next().unwrap_or_default())
}

/// [`aggregate_values_as`] **per group**: the same rule over
/// [`rows::aggregate_grouped`], answering one row per group.
///
/// The rule does not change with the grouping, and that is worth saying rather
/// than assuming: [`aggregate_guard`] narrows the *rows* the aggregate ranges
/// over — in the `WHERE`, or through the database's own policies — and the
/// `GROUP BY` then partitions whatever is left. So a caller whose access comes
/// from an untranslatable ownership formula is refused here for exactly the
/// reason an ungrouped count is: a per-group number computed over rows it could
/// not filter would be several numbers nobody can check instead of one.
pub(crate) async fn aggregate_grouped_as(
    cat: &Catalog,
    table: &Table,
    projections: Vec<Projection>,
    query: &rows::RowQuery,
    role: Role,
    user: Option<&User>,
) -> Result<Vec<BTreeMap<String, Value>>> {
    let ctx = principal_at(role, user);
    let pooled = rows::Executor::Pooled;
    aggregate_grouped_by(cat, table, projections, query, &ctx, user, &pooled).await
}

/// [`aggregate_grouped_as`] for a caller who is already a [`Principal`] (see
/// [`read_row_values_by`]).
pub(crate) async fn aggregate_grouped_by(
    cat: &Catalog,
    table: &Table,
    projections: Vec<Projection>,
    query: &rows::RowQuery,
    ctx: &Principal,
    user: Option<&User>,
    executor: &rows::Executor,
) -> Result<Vec<BTreeMap<String, Value>>> {
    match aggregate_guard(cat, table, &table.name, ctx.role(), user)? {
        AggregateGuard::InContext => {
            rows::aggregate_grouped_in(cat, table, projections, query, decided(ctx), executor).await
        }
        AggregateGuard::Predicate(pred) => {
            let query = match pred {
                Some(pred) => query.clone().and_filter(pred),
                None => query.clone(),
            };
            rows::aggregate_grouped_in(cat, table, projections, &query, decided(ctx), executor)
                .await
        }
    }
}

/// Insert `body` into `table` as a caller who is **not** an API surface — an
/// agent's `insert_row` tool (§11.3).
///
/// The write half of [`read_rows_as`], and the same argument for its existence:
/// §7.3's rule for a write is *meets `min_role_write` OR the formula grants the
/// proposed row*, checked with `_insert` folded true (§6's WITH CHECK, at
/// runtime), and a second implementation of that is a second place for it to be
/// subtly wrong. The write itself goes through [`rows::create_row`], so it is
/// coerced, validated, `File`-field-checked and **observed by triggers** exactly
/// like an API caller's.
///
/// A caller the floor does not admit and no formula extends gets an
/// [`Error::auth`] naming the table, rather than an HTTP status: the reader is a
/// tool result a model has to be able to act on.
///
/// `chain` is what led here — the trigger names whose actions caused this write,
/// so the event it raises knows how deep in a cascade it is. A request is not a
/// firing and passes `&[]`; a delegated write from a code body passes the chain
/// of the trigger running it, which is what keeps `Event::firing`'s cascade
/// bound applying to `db.asUser().t.insert(…)` exactly as it does to
/// `db.t.insert(…)`.
///
/// `executor` is where the **write** lands: a workflow step's transaction when
/// this is reached from inside one (§10.3, decision 6), so a delegated write is
/// as much part of the step's atomic advance as an undelegated one, and
/// [`Pooled`](rows::Executor::Pooled) everywhere else. The ownership *checks*
/// above it read there too, so they decide on the rows as this transaction
/// left them: a row it inserted can be updated, and one it gave away cannot.
#[allow(clippy::too_many_arguments)]
pub async fn insert_row_as(
    cat: &Catalog,
    table: &Table,
    body: &Json,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    chain: &[String],
    executor: &rows::Executor,
) -> Result<Json> {
    let caller = principal_at(role, user).chained(chain.to_vec());
    insert_row_by(cat, table, body, &caller, user, evaluator, executor).await
}

/// [`insert_row_as`] for a caller who is already a [`Principal`] (see
/// [`read_row_values_by`]); the chain is the principal's.
pub(crate) async fn insert_row_by(
    cat: &Catalog,
    table: &Table,
    body: &Json,
    caller: &Principal,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<Json> {
    let role = caller.role();
    // The defaults first, so the check below sees the row that would be
    // written — an `owner` defaulted to `user.id` is what grants it.
    let body = &rows::fill_defaults(cat, table, body, caller.user(), executor).await?;
    // The database enforces this table's ownership: the policies decide, and a
    // `WITH CHECK` they refuse surfaces from `run_in_context`.
    if table.rls_enabled {
        return rows::create_row_in(cat, table, body, decided(caller), executor).await;
    }
    if let Some(formula) = write_formula(table, role, "write")? {
        let proposed = proposed_insert_row(table, body)?;
        if !row_allowed_in(
            cat,
            table,
            formula,
            Operation::Insert,
            user,
            evaluator,
            &proposed,
            executor,
        )
        .await?
        {
            return Err(Error::auth(format!(
                "this row is outside what you may write to `{}`",
                table.name
            )));
        }
    }
    rows::create_row_in(cat, table, body, decided(caller), executor).await
}

/// Update the row of `table` addressed by `id`, as a caller who is not an API
/// surface (§11.3). [`insert_row_as`]'s sibling.
///
/// Checked **twice** where it matters, exactly as the REST path is: granted on
/// the existing row (USING) *and* on the row as it would become (WITH CHECK), so
/// an update cannot move a row out of the caller's own ownership. A row the
/// formula withholds is the **same** not-found an absent row gets — a tool must
/// not become a way to probe which rows exist.
///
/// `chain` is what led here, and `executor` where the write lands, as in
/// [`insert_row_as`].
#[allow(clippy::too_many_arguments)]
pub async fn update_row_as(
    cat: &Catalog,
    table: &Table,
    id: &str,
    body: &Json,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    chain: &[String],
    executor: &rows::Executor,
) -> Result<Json> {
    let caller = principal_at(role, user).chained(chain.to_vec());
    update_row_by(cat, table, id, body, &caller, user, evaluator, executor).await
}

/// [`update_row_as`] for a caller who is already a [`Principal`] (see
/// [`read_row_values_by`]); the chain is the principal's.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_row_by(
    cat: &Catalog,
    table: &Table,
    id: &str,
    body: &Json,
    caller: &Principal,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<Json> {
    let role = caller.role();
    if table.rls_enabled {
        return rows::update_row_in(cat, table, id, body, decided(caller), executor).await;
    }
    let Some(formula) = write_formula(table, role, "write")? else {
        return rows::update_row_in(cat, table, id, body, decided(caller), executor).await;
    };
    let existing = owned_row(
        cat,
        table,
        formula,
        Operation::Update,
        user,
        evaluator,
        id,
        executor,
    )
    .await?;
    let changes = rows::coerce_row_values(table, body)?;
    let merged = merged_row(table, &existing, &changes);
    if !update_allowed_in(
        cat, table, formula, user, evaluator, &existing, &merged, executor,
    )
    .await?
    {
        return Err(Error::auth(format!(
            "that update would move the row out of what you may reach in `{}`",
            table.name
        )));
    }
    // The translated predicate rides in the UPDATE's WHERE where it can, closing
    // the gap between the check and the write.
    let guard = update_guard(cat, table, formula, user, &existing)?;
    rows::update_row_guarded_in(cat, table, id, body, guard, decided(caller), executor).await
}

/// Delete the row of `table` addressed by `id`, as a caller who is not an API
/// surface (§11.3). [`insert_row_as`]'s sibling, and the same not-found rule.
///
/// `chain` is what led here, and `executor` where the write lands, as in
/// [`insert_row_as`].
#[allow(clippy::too_many_arguments)]
pub async fn delete_row_as(
    cat: &Catalog,
    table: &Table,
    id: &str,
    role: Role,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    chain: &[String],
    executor: &rows::Executor,
) -> Result<Json> {
    let caller = principal_at(role, user).chained(chain.to_vec());
    delete_row_by(cat, table, id, &caller, user, evaluator, executor).await
}

/// [`delete_row_as`] for a caller who is already a [`Principal`] (see
/// [`read_row_values_by`]); the chain is the principal's.
pub(crate) async fn delete_row_by(
    cat: &Catalog,
    table: &Table,
    id: &str,
    caller: &Principal,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    executor: &rows::Executor,
) -> Result<Json> {
    let role = caller.role();
    if table.rls_enabled {
        return rows::delete_row_in(cat, table, id, decided(caller), executor).await;
    }
    let Some(formula) = write_formula(table, role, "delete from")? else {
        return rows::delete_row_in(cat, table, id, decided(caller), executor).await;
    };
    owned_row(
        cat,
        table,
        formula,
        Operation::Delete,
        user,
        evaluator,
        id,
        executor,
    )
    .await?;
    let guard = write_guard(cat, table, formula, Operation::Delete, user)?;
    rows::delete_row_guarded_in(cat, table, id, guard, decided(caller), executor).await
}

/// Which formula a sub-floor writer is judged by: `None` when the caller meets
/// `min_role_write` and takes the ordinary path, `Some` when they are below it
/// and the table has one, and an error when they are below it and it has none —
/// which is the same denial the `MinRole` gate would have produced, said in words
/// a tool result can carry.
fn write_formula<'a>(table: &'a Table, role: Role, verb: &str) -> Result<Option<&'a Formula>> {
    if role.meets(table.access.min_role_write) {
        return Ok(None);
    }
    match &table.ownership {
        Some(formula) => Ok(Some(formula)),
        None => Err(Error::auth(format!("you may not {verb} `{}`", table.name))),
    }
}

/// The existing row `id`, granted to the caller by the formula for `op` — or the
/// **same not-found a missing row gets**, which is what makes a denial
/// indistinguishable from an absence. The twin of `RestProvider::owned_row`.
#[allow(clippy::too_many_arguments)]
async fn owned_row(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    id: &str,
    executor: &rows::Executor,
) -> Result<BTreeMap<String, Value>> {
    let not_found = || {
        let pk = rows::single_pk(table)?;
        Err(Error::not_found(format!("no row with {pk} = {id}")))
    };
    let Some(existing) = fetch_row_values(cat, table, formula, id, executor).await? else {
        return not_found();
    };
    if !row_allowed_in(
        cat, table, formula, op, user, evaluator, &existing, executor,
    )
    .await?
    {
        return not_found();
    }
    Ok(existing)
}

/// Whether the formula grants `op` on the row `values` — the single-row check
/// every sub-floor write (and file access) goes through. Join values missing
/// from `values` (a proposed row that has not been stored) are resolved
/// link-by-link first.
pub async fn row_allowed(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    values: &BTreeMap<String, Value>,
) -> Result<bool> {
    let pooled = rows::Executor::Pooled;
    row_allowed_in(cat, table, formula, op, user, evaluator, values, &pooled).await
}

/// [`row_allowed`] on a caller's executor: what the formula reads beyond the
/// row is read in the transaction the write is in.
#[allow(clippy::too_many_arguments)]
async fn row_allowed_in(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    values: &BTreeMap<String, Value>,
    executor: &rows::Executor,
) -> Result<bool> {
    let evaluator = require_evaluator(evaluator)?;
    let shape = cat.schema_shape()?;
    let analysis = formula.validate(&shape, &table.name)?;
    let mut values = values.clone();
    // The join/relation values the evaluator needs but the row does not carry —
    // resolved by `sc_catalog::prefetch_bindings`, which a trigger's `only_if`
    // (Phase 2) shares, so there is one implementation of "what does a reified
    // formula get bound".
    prefetch_bindings_in(
        cat,
        table,
        &analysis,
        &shape,
        &mut values,
        executor.shared(),
    )
    .await?;
    // The existing-row check of an update sees `old` as the row itself, as the
    // translated guard reads it from the row being updated (TODO-type-hardening
    // H7.3); every other operation sees it null.
    let old = (op == Operation::Update).then(|| own_columns(table, &values));
    Ok(allowed_with_old(
        evaluator,
        formula,
        op,
        user,
        &values,
        old.as_ref(),
        chrono::Utc::now(),
    )
    .await)
}

/// A row's own stored columns, without the join values projected beside them:
/// what `old` is bound to.
fn own_columns(table: &Table, values: &BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    values
        .iter()
        .filter(|(name, _)| table.field(name).is_some_and(|f| !f.is_calc()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Whether the caller may make an update that leaves the row as `proposed`:
/// the formula's `_update` verdict on the proposed row, with `old` bound to the
/// row as it is now (TODO-type-hardening H7.3), so a rule can compare the two
/// (`status === old.status || old.status === "draft" && status === "submitted"`).
///
/// [`row_allowed`] for that one check. The existing-row check is
/// [`row_allowed`] itself, where `old` is the row unchanged.
#[allow(clippy::too_many_arguments)]
pub async fn update_allowed(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    existing: &BTreeMap<String, Value>,
    proposed: &BTreeMap<String, Value>,
) -> Result<bool> {
    let pooled = rows::Executor::Pooled;
    update_allowed_in(
        cat, table, formula, user, evaluator, existing, proposed, &pooled,
    )
    .await
}

/// [`update_allowed`] on a caller's executor (see [`row_allowed_in`]).
#[allow(clippy::too_many_arguments)]
async fn update_allowed_in(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    user: Option<&User>,
    evaluator: Option<&Arc<dyn JsEvaluator>>,
    existing: &BTreeMap<String, Value>,
    proposed: &BTreeMap<String, Value>,
    executor: &rows::Executor,
) -> Result<bool> {
    let evaluator = require_evaluator(evaluator)?;
    let shape = cat.schema_shape()?;
    let analysis = formula.validate(&shape, &table.name)?;
    let mut values = proposed.clone();
    prefetch_bindings_in(
        cat,
        table,
        &analysis,
        &shape,
        &mut values,
        executor.shared(),
    )
    .await?;
    let old = own_columns(table, existing);
    Ok(allowed_with_old(
        evaluator,
        formula,
        Operation::Update,
        user,
        &values,
        Some(&old),
        chrono::Utc::now(),
    )
    .await)
}

/// The guard an update's `WHERE` carries: [`write_guard`]'s existing-row
/// predicate, and every `old.x` the formula read pinned to the value the
/// proposed-row check saw (TODO-type-hardening H7.3). A row changed in one of
/// those fields between the check and the write matches nothing, so the
/// update is the not-found it would have been had it come second.
pub(crate) fn update_guard(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    user: Option<&User>,
    existing: &BTreeMap<String, Value>,
) -> Result<Option<Expr>> {
    let guard = write_guard(cat, table, formula, Operation::Update, user)?;
    let shape = cat.schema_shape()?;
    let analysis = formula.validate(&shape, &table.name)?;
    let mut pins = analysis
        .ambient_props(sc_expr::Ambient::Old)
        .filter(|field| table.field(field).is_some_and(|f| !f.is_calc()))
        .map(|field| {
            Expr::binary(
                sc_query::BinOp::IsNotDistinct,
                Expr::col(field),
                Expr::Lit(existing.get(field).cloned().unwrap_or(Value::Null)),
            )
        });
    let Some(first) = pins.next() else {
        return Ok(guard);
    };
    let pinned = pins.fold(first, Expr::and);
    Ok(Some(match guard {
        Some(g) => g.and(pinned),
        None => pinned,
    }))
}

/// The translated guard predicate for a write, when the formula is
/// translatable — ANDed into the UPDATE/DELETE WHERE so the row cannot change
/// hands between the check and the write. `None` for an untranslatable
/// formula, whose single-row reified check already ran.
pub(crate) fn write_guard(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
) -> Result<Option<Expr>> {
    let shape = cat.schema_shape()?;
    let env = UserEnv::Inline(user_values(user));
    let session = session_values();
    let calc = table.calc_formulas();
    match translate(
        formula,
        op,
        &Env::new(&env).with_calc(&calc).with_ambient(&session),
        &shape,
        &table.name,
    ) {
        Ok(pred) => Ok(Some(pred)),
        Err(TranslateError::Untranslatable(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Fetch the full row addressed by `id` — its columns plus every Ⱶ-join value
/// the formula reads, projected in the same query. `None` when no such row.
pub(crate) async fn fetch_row_values(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    id: &str,
    executor: &rows::Executor,
) -> Result<Option<BTreeMap<String, Value>>> {
    let shape = cat.schema_shape()?;
    let pk = rows::single_pk(table)?;
    let filter = rows::pk_filter(table, &pk, id)?;
    let mut fetched = fetch_rows_with_joins(
        cat,
        table,
        formula,
        &shape,
        FetchShape {
            filter: Some(filter),
            executor: executor.clone(),
            ..FetchShape::new(Unchecked::system(
                "ownership check: read the row a formula decides",
            ))
        },
    )
    .await?;
    Ok(fetched.drain(..).next())
}

/// The proposed row of an insert: the body's coerced values, with every stored
/// field the body leaves out bound to `null` — the value the `INSERT` will
/// store, and what a `WITH CHECK` policy sees on an RLS table. So `!owner || …`
/// reads a missing `owner` as null rather than failing as an unbound name.
///
/// Run after [`rows::fill_defaults`], so a default expression has already
/// supplied its field. A column the database fills itself
/// ([`generated`](sc_catalog::DataField::generated): an identity key, a
/// `DEFAULT`) is left unbound — `null` would not be what is stored, and a
/// formula that reads one on insert keeps failing closed.
pub(crate) fn proposed_insert_row(table: &Table, body: &Json) -> Result<BTreeMap<String, Value>> {
    let mut values = rows::coerce_row_values(table, body)?;
    for field in &table.fields {
        if field.is_calc() || field.is_collab_doc() || field.generated.is_some() {
            continue;
        }
        values.entry(field.base.name.clone()).or_insert(Value::Null);
    }
    Ok(values)
}

/// The proposed row of an update: the existing row with the body's coerced
/// values written over it — what §6's WITH CHECK sees, computed at runtime.
/// Stale join values are dropped so [`row_allowed`] re-resolves them against
/// the (possibly changed) foreign keys.
pub fn merged_row(
    table: &Table,
    existing: &BTreeMap<String, Value>,
    changes: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    let mut merged: BTreeMap<String, Value> = existing
        .iter()
        .filter(|(name, _)| table.field(name).is_some())
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    for (name, value) in changes {
        merged.insert(name.clone(), value.clone());
    }
    merged
}

/// Strip a fetched values map back to the table's own columns and render it as
/// the wire row — the projected join values are enforcement inputs, not
/// response payload.
pub fn table_row_json(table: &Table, values: &BTreeMap<String, Value>) -> Json {
    let mut map = Map::new();
    for field in &table.fields {
        if let Some(value) = values.get(&field.base.name) {
            map.insert(field.base.name.clone(), value_to_json(value));
        }
    }
    Json::Object(map)
}

/// Evaluate the formula on one row. An `Err` from the evaluator **denies**, per
/// its contract — a throwing or timed-out formula must never grant. The reason
/// is not surfaced per row (a filtered list cannot carry one); the formula
/// author sees the behaviour, and the §16 error log is where the reason will
/// land once it exists.
///
/// A **write** that an evaluator error denied is logged with the reason: the
/// caller is told only "no row with id = …" (a denial must read as an absence),
/// while the same caller's reads, translated to SQL, never reach the evaluator
/// and still work — so without the log an owner refused by a failing evaluator
/// looks exactly like a wrong formula (TODO-imap M11.3). A read that denied
/// rows this way is logged once per formula and hour ([`log_read_failure`]).
async fn allowed(
    evaluator: &Arc<dyn JsEvaluator>,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
    values: &BTreeMap<String, Value>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    allowed_with_old(evaluator, formula, op, user, values, None, now).await
}

/// [`allowed`], with `old` bound to the existing row: the proposed-row check of
/// an update (TODO-type-hardening H7.3). Everywhere else `old` is null.
async fn allowed_with_old(
    evaluator: &Arc<dyn JsEvaluator>,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
    values: &BTreeMap<String, Value>,
    old: Option<&BTreeMap<String, Value>>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    match verdict(evaluator, formula, op, user, values, old, now).await {
        Ok(granted) => granted,
        Err(e) => {
            if op != Operation::Read {
                eprintln!(
                    "feldspar: an ownership check for {op:?} was denied because the formula \
                     `{}` could not be evaluated: {}",
                    formula.source(),
                    sc_error::format_chain(&e)
                );
            }
            false
        }
    }
}

/// How many rows a read the evaluator decides reads the related rows of at once.
const DECIDED_AT_ONCE: usize = 500;

/// How long a formula whose reads fail is not logged again.
const READ_FAILURE_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Say that a read left out rows because `formula` could not be evaluated on
/// them, which the caller sees only as rows that are not there.
///
/// Once per formula and [`READ_FAILURE_EVERY`]: a list is read over and over,
/// and a formula that throws for some rows does so every time. Not for an
/// anonymous caller, for whom `user.id` throws in every formula that reads it.
fn log_read_failure(table: &Table, formula: &Formula, user: Option<&User>, error: &Error) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::Instant;
    static LOGGED: OnceLock<Mutex<HashMap<(String, String), Instant>>> = OnceLock::new();

    if user.is_none() {
        return;
    }
    let key = (table.name.clone(), formula.source().to_owned());
    {
        let mut logged = LOGGED
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        logged.retain(|_, at| at.elapsed() < READ_FAILURE_EVERY);
        if logged.contains_key(&key) {
            return;
        }
        logged.insert(key, Instant::now());
    }
    sc_log::log_error!(
        "rows of `{}` were left out of a read because its ownership formula `{}` could not be \
         evaluated on them (logged once an hour): {}",
        table.name,
        formula.source(),
        sc_error::format_chain(error)
    );
}

/// The formula's verdict, or why it has none.
async fn verdict(
    evaluator: &Arc<dyn JsEvaluator>,
    formula: &Formula,
    op: Operation,
    user: Option<&User>,
    values: &BTreeMap<String, Value>,
    old: Option<&BTreeMap<String, Value>>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    // An ownership formula has no triggering event, so no `row` is in scope —
    // validation refuses naming one (§7.3's scope is the row's own fields,
    // `user`, `session`, `old` and the flags).
    let mut ambient = session_values();
    ambient.insert(sc_expr::Ambient::Old, old.cloned());
    let call = FormulaCall {
        formula: formula.clone(),
        op,
        row: values.clone(),
        user: user_values(user),
        ambient,
        now,
    };
    evaluator.eval(call).await
}

/// Rows of `table` (optionally filtered) with one extra projected column per
/// Ⱶ-join path the formula uses, aliased as the join identifier itself — the
/// correlated subselect from the symbolic translator, reused as a projection.
/// One query serves both the row data and the evaluator's bindings.
/// The rest of the read [`fetch_rows_with_joins`] performs, beside the formula's
/// own join projections — grouped because they travel together and because a
/// list of eight positional arguments is a list nobody reads.
struct FetchShape<'a> {
    /// `WHERE`, if the caller has one.
    filter: Option<Expr>,
    /// `ORDER BY`. The bound is deliberately *not* here: it cannot be applied
    /// before the evaluator has spoken (see the caller).
    order: &'a [OrderBy],
    /// Extra projections of the caller's own, in the same statement.
    extra: &'a [Projection],
    /// Whose read it is.
    context: Unchecked<'a>,
    /// Whether the statement reaches an RLS-protected table (the table itself,
    /// or one of `extra`'s projections), so it needs the caller's GUCs.
    reaches_rls: bool,
    /// Where the statement runs: the pool, or the caller's transaction.
    executor: rows::Executor,
}

impl<'a> FetchShape<'a> {
    /// Every row, on the pool, read on `context`.
    fn new(context: Unchecked<'a>) -> FetchShape<'a> {
        FetchShape {
            filter: None,
            order: &[],
            extra: &[],
            context,
            reaches_rls: false,
            executor: rows::Executor::Pooled,
        }
    }
}

async fn fetch_rows_with_joins(
    cat: &Catalog,
    table: &Table,
    formula: &Formula,
    shape: &sc_expr::SchemaShape,
    read: FetchShape<'_>,
) -> Result<Vec<BTreeMap<String, Value>>> {
    let FetchShape {
        filter,
        order,
        extra,
        context,
        reaches_rls,
        executor,
    } = read;
    let analysis = formula.validate(shape, &table.name)?;
    let mut columns = vec![Projection::all()];
    for path in &analysis.join_paths {
        let expr = join_path_expr(shape, &table.name, &path.ident).map_err(Error::from)?;
        columns.push(Projection::expr_as(expr, path.ident.clone()));
    }
    // The caller's own extra projections ride in the same statement as the
    // formula's; a GraphQL Ⱶ-join and an ownership Ⱶ-join are the same kind of
    // column and there is no reason for the reified path to cost two queries.
    columns.extend(extra.iter().cloned());
    let mut select = Select::from(Source::table(table.name.clone())).columns(columns);
    if let Some(filter) = filter {
        select = select.filter(filter);
    }
    select.order = order.to_vec();
    // The row layer decides what to do with the context, so this path cannot
    // disagree with the symbolic one about when a statement is a caller-context
    // statement.
    let fetched: Vec<Row> =
        rows::run_read_in(cat, table, &select, context, reaches_rls, &executor).await?;
    Ok(fetched.iter().map(crate::rows::row_values).collect())
}

/// The evaluator, or the loud configuration error. Fail closed: a deployment
/// without an engine cannot run formulas, and the answer is "fix the server",
/// never "let the request through".
fn require_evaluator(evaluator: Option<&Arc<dyn JsEvaluator>>) -> Result<&Arc<dyn JsEvaluator>> {
    evaluator.ok_or_else(|| {
        Error::config(
            "this table's ownership formula needs the JavaScript evaluator, \
             and none is configured on this server",
        )
    })
}
