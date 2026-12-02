//! **Every call a marketing link made** (TODO-web-analytics WA10.1): kept for [`KEEP_DAYS`].
//!
//! A call with a token that is not known is not kept here, so a stranger cannot fill the table; it
//! is in the server's log.

use chrono::{DateTime, Duration, Utc};
use sc_catalog::{Catalog, DataField};
use sc_error::Result;
use sc_query::{
    BinOp, Delete, Expr, Insert, OrderBy, Projection, Select, Source, Statement, Value,
};
use sc_types::{BasicType, TypeRef};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{Columns, or_null, rows};

/// The table of calls.
pub const CALLS_TABLE: &str = "_fd_marketing_calls";

/// How long a call is kept, in days.
pub const KEEP_DAYS: i64 = 90;

pub(super) async fn bootstrap(catalog: &Catalog) -> Result<()> {
    let text = || TypeRef::Basic(BasicType::Text);
    let fields = vec![
        DataField::plain("id", TypeRef::Basic(BasicType::Uuid))
            .required()
            .primary_key(),
        DataField::plain("link", TypeRef::Basic(BasicType::Uuid)).required(),
        DataField::plain("at", TypeRef::Basic(BasicType::Timestamp)).required(),
        DataField::plain("call", text()).required(),
        DataField::plain("status", TypeRef::Basic(BasicType::Int)).required(),
        DataField::plain("ip", text()),
    ];
    catalog.bootstrap_table(CALLS_TABLE, &fields).await?;
    Ok(())
}

/// Record a call of `link`: what it was (`PUT /briefs/…`) and the status answered.
pub async fn record_call(
    catalog: &Catalog,
    link: Uuid,
    call: &str,
    status: u16,
    ip: Option<String>,
) -> Result<()> {
    let insert = Insert::row(
        CALLS_TABLE,
        ["id", "link", "at", "call", "status", "ip"]
            .map(str::to_owned)
            .to_vec(),
        [
            Value::Uuid(Uuid::new_v4()),
            Value::Uuid(link),
            Value::Timestamp(Utc::now()),
            Value::Text(call.chars().take(200).collect()),
            Value::Int(i64::from(status)),
            or_null(ip, Value::Text),
        ]
        .map(Expr::Lit)
        .to_vec(),
    );
    rows(catalog, Statement::from(insert)).await?;
    Ok(())
}

/// The last `limit` calls, newest first, as the admin API answers them.
pub async fn list_calls(catalog: &Catalog, limit: u64) -> Result<Vec<Json>> {
    let select = Select::from(Source::table(CALLS_TABLE)).limit(limit);
    let select = Select {
        order: vec![OrderBy::desc(Expr::col("at"))],
        ..select
    };
    rows(catalog, Statement::from(select))
        .await?
        .iter()
        .map(|row| {
            let c = Columns {
                table: CALLS_TABLE,
                row,
            };
            Ok(json!({
                "link": c.uuid("link")?,
                "at": c.time("at")?.ok_or_else(|| c.bad("at"))?,
                "call": c.text("call")?,
                "status": c.int("status")?,
                "ip": c.text_or_none("ip")?,
            }))
        })
        .collect()
}

/// Delete the calls older than [`KEEP_DAYS`]: how many.
pub async fn prune_calls(catalog: &Catalog, now: DateTime<Utc>) -> Result<usize> {
    let delete = Delete {
        returning: vec![Projection::expr(Expr::col("id"))],
        ..Delete::from(CALLS_TABLE).filter(Expr::binary(
            BinOp::Lt,
            Expr::col("at"),
            Expr::lit(now - Duration::days(KEEP_DAYS)),
        ))
    };
    Ok(rows(catalog, Statement::from(delete)).await?.len())
}
