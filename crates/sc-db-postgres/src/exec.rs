//! Statement and DDL execution against a `tokio_postgres` connection.
//!
//! Factored out of the driver so the exact same code path runs a statement
//! whether it is issued on a pooled connection ([`PgDriver`](crate::PgDriver))
//! or inside a transaction ([`PgTransaction`](crate::transaction::PgTransaction)).
//! Both hold a `deadpool` connection that derefs to a `tokio_postgres::Client`.

use std::sync::Arc;

use futures::{StreamExt, TryStreamExt};
use sc_db::{DescribedColumn, Row, RowStream, SchemaChange};
use sc_error::{Error, Result};
use sc_query::{SqlDialect, Statement};
use tokio_postgres::Client;
use tokio_postgres::types::{Kind, ToSql, Type};

use crate::dialect::PgDialect;
use crate::value::{PgParam, decode, decodes};

/// What went wrong, as the *server* said it — the part a
/// `tokio_postgres::Error` hides behind a terse "db error".
///
/// Three things come out of a `DbError` and all three matter upstream:
///
/// - the **SQLSTATE**, which is the only reliable classification of a failure
///   (`23505` unique violation, `23514` check violation, `42501` policy
///   violation) — matching on message text is guesswork, and `sc-catalog`'s
///   policy mapping was reduced to exactly that for want of the code;
/// - the server's **message**, which for a row constraint's trigger *is* the
///   sentence the admin wrote for this moment;
/// - the **constraint** it names, which is how the layer above knows *which*
///   rule was broken and whose message to say instead.
///
/// The format is stable because upper layers read it back
/// (`sc_access::rows::constraint_message`): `<message> [<sqlstate>]` with, when
/// there is one, ` (constraint "<name>")`, and then, when the server names one
/// (a `NOT NULL` violation does), ` (column "<name>")`.
pub(crate) fn db_error(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => {
            // A malformed statement is counted for the security log (SM6.3);
            // any other SQLSTATE is ignored there.
            sc_events::db_error(db.code().code());
            let constraint = db
                .constraint()
                .map(|c| format!(" (constraint \"{c}\")"))
                .unwrap_or_default();
            let column = db
                .column()
                .map(|c| format!(" (column \"{c}\")"))
                .unwrap_or_default();
            // A key violation's columns, from `Key (email)=(ann@…) already
            // exists.` — the names only: the detail's value is a row's, and an
            // application's user is told which field, never what was in it
            // (TODO-security-monitoring SM2.2).
            let key = db
                .detail()
                .and_then(|d| d.strip_prefix("Key ("))
                .and_then(|d| d.split_once(")=("))
                .map(|(cols, _)| format!(" (key \"{cols}\")"))
                .unwrap_or_default();
            format!(
                "{} [{}]{constraint}{column}{key}",
                db.message(),
                db.code().code()
            )
        }
        // A connection or protocol failure has no SQLSTATE; the chain is all
        // there is, and it is what this always printed.
        None => sc_error::format_chain(e),
    }
}

/// What a statement with no bind parameters passes to
/// [`sc_log::log_sql`] — DDL, a raw batch, a transaction verb.
pub(crate) const NO_BINDS: &[sc_query::Value] = &[];

/// A statement rendered and prepared on one connection, ready to run.
struct Ready {
    sql: String,
    binds: Vec<sc_query::Value>,
    /// Whether the statement stated its parameter types ([`Statement::Raw`]).
    typed: bool,
    prepared: tokio_postgres::Statement,
}

impl Ready {
    fn params(&self) -> Vec<PgParam<'_>> {
        self.binds.iter().map(PgParam).collect()
    }

    fn failed(&self, e: &tokio_postgres::Error) -> Error {
        failed(e, &self.sql, self.binds.len(), self.typed)
    }

    /// The result's column names, which every row of it shares.
    fn columns(&self) -> Arc<Vec<String>> {
        Arc::new(
            self.prepared
                .columns()
                .iter()
                .map(|c| c.name().to_owned())
                .collect(),
        )
    }
}

/// `tokio_postgres::Error` displays as a terse "db error"; the real
/// cause (the server's SQLSTATE + message) is only in its source chain.
/// The failing SQL is included so the error is actionable; the bind
/// *values* are not — only their count — because they may hold secrets
/// (passwords, tokens) and this message is also returned to the client.
fn failed(e: &tokio_postgres::Error, sql: &str, binds: usize, typed: bool) -> Error {
    let cause = if typed {
        sc_error::format_chain(e)
    } else {
        db_error(e)
    };
    Error::database(format!(
        "query failed: {cause}\n  sql: {sql}\n  ({binds} bind parameter(s))"
    ))
}

/// Render `stmt` to Postgres SQL, log it, and prepare it on `client`.
async fn prepare(client: &Client, dialect: &PgDialect, stmt: &Statement) -> Result<Ready> {
    let (sql, binds) = dialect.render(stmt)?;
    // Every statement this backend sends passes through here, which is why the
    // echo is here and not at each of the dozen call sites that build one.
    sc_log::log_sql(&sql, &binds);

    // A raw statement may state its parameter types (see `Statement::Raw`).
    // When it does, they are the types it was *described* under, so preparing
    // with them is what makes running it agree with the shape its endpoint
    // promises — and is the only way a placeholder whose type Postgres cannot
    // infer (`WHERE :q IS NULL`) can be sent at all.
    let types: Option<Vec<Type>> = match stmt {
        Statement::Raw { param_types, .. } if !param_types.is_empty() => Some(
            param_types
                .iter()
                .map(|name| crate::value::pg_type(name))
                .collect::<Result<_>>()?,
        ),
        _ => None,
    };
    let typed = types.is_some();
    let failed = |e: &tokio_postgres::Error, sql: &str| failed(e, sql, binds.len(), typed);
    // Preparing first is what running `&str` does anyway (one Parse/Describe
    // round trip), and it says the result's column types before any row comes.
    let prepare = async |sql: &str| match &types {
        Some(types) => client.prepare_typed(sql, types).await,
        None => client.prepare(sql).await,
    };
    let mut prepared = prepare(&sql).await.map_err(|e| failed(&e, &sql))?;
    // A column of a type this driver cannot decode (`sparsevec`, `interval`, an
    // array) is read as its text instead, or an array as JSON when the
    // statement asks for that: the same statement, wrapped, with that column
    // cast. Only such a statement pays the second prepare.
    if prepared.columns().iter().any(|c| !decodes(c.type_())) {
        let arrays = matches!(stmt, Statement::Raw { arrays: true, .. });
        let wrapped = read_as_text(dialect, &sql, prepared.columns(), arrays)?;
        sc_log::log_sql(&wrapped, &binds);
        prepared = prepare(&wrapped).await.map_err(|e| failed(&e, &wrapped))?;
    }
    Ok(Ready {
        sql,
        binds,
        typed,
        prepared,
    })
}

/// One row off the wire as a [`Row`] under `columns`.
fn decode_row(pg: &tokio_postgres::Row, columns: &Arc<Vec<String>>) -> Result<Row> {
    let mut values = Vec::with_capacity(pg.len());
    for i in 0..pg.len() {
        values.push(decode(pg, i)?);
    }
    Row::new(columns.clone(), values)
}

/// Render `stmt` to Postgres SQL, run it on `client`, and materialise the rows.
///
/// Any statement kind is accepted; a non-`RETURNING` mutation simply yields no
/// rows. The whole result is read before this answers, so the connection is free
/// again by then; [`run_query_streamed`] is for a result too large for that.
pub(crate) async fn run_query(
    client: &Client,
    dialect: &PgDialect,
    stmt: &Statement,
) -> Result<RowStream> {
    let ready = prepare(client, dialect, stmt).await?;
    // Bind values are wrapped so the whole ordered set can be passed as
    // `&[&(dyn ToSql + Sync)]`.
    let params = ready.params();
    let param_refs: Vec<&(dyn ToSql + Sync)> =
        params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();

    // Timed for `statement_slow` (TODO-security-monitoring SM7.1).
    let started = std::time::Instant::now();
    let pg_rows = client.query(&ready.prepared, &param_refs).await;
    sc_events::statement_ran(|| sc_query::sql_shape(&ready.sql), started.elapsed());
    let pg_rows = pg_rows.map_err(|e| ready.failed(&e))?;

    let columns = ready.columns();
    let rows = pg_rows
        .iter()
        .map(|pg| decode_row(pg, &columns))
        .collect::<Result<_>>()?;
    Ok(RowStream::from_rows(rows))
}

/// [`run_query`] with the rows read off the socket **as the caller takes them**.
///
/// `tokio_postgres` stops reading the socket while the caller has not taken what
/// it read last, so the server, blocked on a full socket, is what waits: a few
/// rows are in memory here, however many the statement yields.
///
/// The connection is busy until the stream ends. Another statement sent on it
/// meanwhile waits for that, so a caller must not wait for one while it holds
/// the stream. After a stream dropped early, the next statement waits while the
/// rest of the result is read and discarded.
pub(crate) async fn run_query_streamed(
    client: &Client,
    dialect: &PgDialect,
    stmt: &Statement,
) -> Result<RowStream> {
    let ready = prepare(client, dialect, stmt).await?;
    let started = std::time::Instant::now();
    let first = async {
        // Fused, because it is read again below: past its end, the stream of a
        // statement answers that the connection is closed.
        let rows = client.query_raw(&ready.prepared, ready.params()).await?;
        let mut rows = Box::pin(rows.fuse());
        let first = rows.as_mut().try_next().await?;
        Ok::<_, tokio_postgres::Error>((first, rows))
    }
    .await;
    // Timed to the first row: from there on the time is the caller's.
    sc_events::statement_ran(|| sc_query::sql_shape(&ready.sql), started.elapsed());
    let (first, rows) = first.map_err(|e| ready.failed(&e))?;

    let columns = ready.columns();
    let rows = futures::stream::iter(first.map(Ok))
        .chain(rows)
        .map(move |row| match row {
            Ok(pg) => decode_row(&pg, &columns),
            Err(e) => Err(ready.failed(&e)),
        });
    Ok(RowStream::new(rows.boxed()))
}

/// `sql` wrapped so that each of its result `columns` of a type [`decodes`] does
/// not cover comes back as text, in the same order and under the same name:
/// `WITH "_fd_q" AS (<sql>) SELECT "_fd_q"."id", "_fd_q"."vec"::text AS "vec" FROM "_fd_q"`.
/// With `arrays`, a column of an array type comes back as `to_jsonb` of it.
///
/// A CTE rather than a subquery, so a data-modifying statement with `RETURNING`
/// wraps too (Postgres allows one in a top-level `WITH`). The rows keep their
/// order: an `ORDER BY` inside keeps the inner query from being flattened into
/// the outer one, which only projects it.
///
/// Two result columns of the same name cannot be told apart from outside, so
/// that statement is refused with a sentence saying what to do instead.
fn read_as_text(
    dialect: &PgDialect,
    sql: &str,
    columns: &[tokio_postgres::Column],
    arrays: bool,
) -> Result<String> {
    const INNER: &str = "_fd_q";
    let inner = dialect.quote_ident(INNER);
    let mut list = Vec::with_capacity(columns.len());
    for (i, column) in columns.iter().enumerate() {
        if columns[..i].iter().any(|c| c.name() == column.name()) {
            let text = columns.iter().find(|c| !decodes(c.type_()));
            return Err(Error::database(format!(
                "the result has a column `{}` of type `{}`, which has to be converted, and two \
                 columns named `{}`; give them different names",
                text.map_or("", |c| c.name()),
                text.map_or(String::new(), |c| c.type_().to_string()),
                column.name()
            )));
        }
        let name = dialect.quote_ident(column.name());
        list.push(if decodes(column.type_()) {
            format!("{inner}.{name}")
        } else if arrays && matches!(column.type_().kind(), Kind::Array(_)) {
            format!("to_jsonb({inner}.{name}) AS {name}")
        } else {
            format!("{inner}.{name}::text AS {name}")
        });
    }
    let body = sql.trim_end().trim_end_matches(';');
    Ok(format!(
        "WITH {inner} AS ({body}) SELECT {} FROM {inner}",
        list.join(", ")
    ))
}

/// Prepare `sql` with its parameters typed as `param_types`, and report the
/// result columns Postgres says it will produce.
///
/// `prepare_typed` plans the statement without running it, and the returned
/// `Statement::columns()` carries each output column's name and type — which is
/// how a custom SQL query is typed by the database rather than by an
/// administrator's declaration (§13.4). The prepared statement is dropped
/// immediately; nothing is cached and nothing is executed.
///
/// A statement that will not prepare comes back as **Postgres's own message**,
/// the whole point of describing at save time: "column `titel` does not exist"
/// lands the author on the typo.
pub(crate) async fn describe(
    client: &Client,
    sql: &str,
    param_types: &[String],
) -> Result<Vec<DescribedColumn>> {
    let types: Vec<Type> = param_types
        .iter()
        .map(|name| crate::value::pg_type(name))
        .collect::<Result<_>>()?;
    // Preparing is not running, but it *is* traffic to the database and the
    // statement is one an admin typed, so an SQL log that omitted it would be
    // missing exactly the statement they are debugging.
    sc_log::log_sql(sql, NO_BINDS);
    let prepared = client.prepare_typed(sql, &types).await.map_err(|e| {
        // As in `run_query`: the terse Display hides the server's own message,
        // which here is the only useful part.
        Error::database(format!(
            "this SQL will not prepare: {}",
            sc_error::format_chain(&e)
        ))
    })?;
    Ok(prepared
        .columns()
        .iter()
        .map(|c| DescribedColumn {
            name: c.name().to_owned(),
            sql_type: c.type_().name().to_owned(),
        })
        .collect())
}

/// Render `change` to a single DDL statement and run it over the simple-query
/// protocol (DDL takes no binds).
pub(crate) async fn run_ddl(
    client: &Client,
    dialect: &PgDialect,
    change: &SchemaChange,
) -> Result<()> {
    let sql = crate::ddl::render(dialect, change)?;
    sc_log::log_sql(&sql, NO_BINDS);
    client.batch_execute(&sql).await.map_err(|e| {
        Error::database(format!(
            "apply_schema failed: {}\n  sql: {sql}",
            db_error(&e)
        ))
    })?;
    Ok(())
}
