//! **Counts of an A/B test whose goal is a conversion** (TODO-web-analytics
//! WA9.5, WA9.6): how many visitors each variant was shown to, and how many of
//! them then converted.
//!
//! The Astro module's runtime asks (`op: "visitor"`, `what: "conversions"`)
//! rather than read the visits module's tables. Both modules' tables carry the
//! visitor id, so this is one join:
//! - a conversion counts if it is the same visitor's, was not retracted, and
//!   came after the exposure and within `window` of it, on **any** application;
//! - a visitor exposed less than `settle` ago is left out altogether, so a
//!   variant is not judged before people had time to buy;
//! - a visitor counts once, however often they converted.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use sc_catalog::Catalog;

use sc_error::Result;
use sc_query::{Statement, TrustedSql, Value};

use crate::ab::{CONVERSIONS_TABLE as GOALS_TABLE, EXPOSURES_TABLE};

/// The visits module's conversions table.
const SALES_TABLE: &str = "vc_conversions";

/// What is counted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConversionGoal {
    /// The application the test is on.
    pub site: String,
    /// The test's name.
    pub experiment: String,
    /// The conversion's name: `purchase`.
    pub name: String,
    /// Whether it was written `conversion:purchase`. If not, a goal of the site
    /// with that name wins.
    pub explicit: bool,
    /// How long after the exposure a conversion still counts, in ms.
    pub window_ms: i64,
    /// How long ago an exposure must have been to count, in ms.
    pub settle_ms: i64,
}

/// One variant's counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArmCounts {
    /// Settled visitors it was shown to.
    pub exposures: i64,
    /// Those of them who converted.
    pub conversions: i64,
}

/// The counts by variant as at `now`, or `None` when `goal` is not a conversion:
/// a goal of the site has the name, or nothing has, or a table is missing.
pub async fn conversion_counts(
    catalog: &Catalog,
    goal: &ConversionGoal,
    now: DateTime<Utc>,
) -> Result<Option<BTreeMap<String, ArmCounts>>> {
    for table in [EXPOSURES_TABLE, GOALS_TABLE, SALES_TABLE] {
        if catalog.get(table)?.is_none() {
            return Ok(None);
        }
    }
    let text = |s: &str| Value::Text(s.to_owned());
    if !goal.explicit {
        let site_goal = rows(
            catalog,
            format!("SELECT 1 AS n FROM {GOALS_TABLE} WHERE site = $1 AND goal = $2 LIMIT 1"),
            vec![text(&goal.site), text(&goal.name)],
        )
        .await?;
        if !site_goal.is_empty() {
            return Ok(None);
        }
        let conversion = rows(
            catalog,
            format!("SELECT 1 AS n FROM {SALES_TABLE} WHERE name = $1 AND kind IS NULL LIMIT 1"),
            vec![text(&goal.name)],
        )
        .await?;
        if conversion.is_empty() {
            return Ok(None);
        }
    }
    let sqlite = catalog.primary_info().is_sqlite();
    let ms = |column: &str| {
        if sqlite {
            format!("CAST(round((julianday({column}) - 2440587.5) * 86400000.0) AS INTEGER)")
        } else {
            format!("floor(EXTRACT(EPOCH FROM {column}) * 1000)")
        }
    };
    // SQLite numbers a `$n` by where it first appears, so they appear in order.
    let sql = format!(
        "SELECT e.variant AS variant, count(*) AS shown, \
         count(CASE WHEN EXISTS (SELECT 1 FROM {SALES_TABLE} c \
           WHERE c.visitor = e.visitor AND c.name = $1 AND c.kind IS NULL \
           AND c.retracted_at IS NULL AND c.created_at >= e.created_at \
           AND {sold} - {seen} <= CAST($2 AS bigint)) THEN 1 END) AS won \
         FROM {EXPOSURES_TABLE} e \
         WHERE e.site = $3 AND e.experiment = $4 AND e.created_at <= $5 \
         GROUP BY e.variant",
        sold = ms("c.created_at"),
        seen = ms("e.created_at"),
    );
    let found = rows(
        catalog,
        sql,
        vec![
            text(&goal.name),
            Value::Int(goal.window_ms),
            text(&goal.site),
            text(&goal.experiment),
            Value::Timestamp(now - Duration::milliseconds(goal.settle_ms)),
        ],
    )
    .await?;
    let mut counts = BTreeMap::new();
    for row in found {
        let int = |column: &str| match row.get(column) {
            Some(Value::Int(n)) => *n,
            _ => 0,
        };
        if let Some(Value::Text(variant)) = row.get("variant") {
            counts.insert(
                variant.clone(),
                ArmCounts {
                    exposures: int("shown"),
                    conversions: int("won"),
                },
            );
        }
    }
    Ok(Some(counts))
}

async fn rows(catalog: &Catalog, sql: String, binds: Vec<Value>) -> Result<Vec<sc_db::Row>> {
    catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::raw(TrustedSql::composed(sql), binds))
        .await?
        .try_collect()
        .await
}
