//! Reading the usage log back (TODO LU1.6): call counts and sums of tokens,
//! units and cost over the rows a filter picks, grouped by any of day, model,
//! provider, application, user, kind and source kind — what the admin API's
//! `listLlmUsage` answers, and its MCP tool.
//!
//! The filter is SQL (the log's indexes are on the columns it filters by); the
//! grouping is done here, over the matching rows as they stream, so a day is
//! the same UTC day on Postgres and SQLite and nothing is held but one total
//! per group.
//!
//! ## An unknown cost
//!
//! A call whose model has no prices has no cost, and a total that silently
//! counted it as free would understate the bill. So a group's `cost` is `None`
//! as soon as one of its calls that answered is unpriced, and `unpriced` says
//! how many were — as the agent ledger treats an unknown cost. A failed call
//! counts in `calls` and `failed` but not in the cost: what a provider bills
//! for a failure is not reported to anyone.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use rust_decimal::Decimal;
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_query::{BinOp, Expr, Select, Source, Statement, Value};
use uuid::Uuid;

use crate::model::ModelKind;
use crate::usage::{
    COL_APPLICATION, COL_AT, COL_KIND, COL_MODEL, COL_SOURCE_KIND, COL_USER, LLM_USAGE_TABLE,
    SourceKind, UsageEntry, entry_from_row,
};

/// What a usage total is grouped by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UsageGroupBy {
    /// The UTC day of the call, `YYYY-MM-DD`.
    Day,
    /// The model, as sent on the wire.
    Model,
    /// The provider's name.
    Provider,
    /// The application the call was made through.
    Application,
    /// The user it was made for.
    User,
    /// The kind of call (`chat`, `embedding`, …).
    Kind,
    /// What made it (`agent`, `code`, …).
    SourceKind,
}

impl UsageGroupBy {
    /// Every grouping, in the order a group's keys are listed.
    pub const ALL: [UsageGroupBy; 7] = [
        UsageGroupBy::Day,
        UsageGroupBy::Model,
        UsageGroupBy::Provider,
        UsageGroupBy::Application,
        UsageGroupBy::User,
        UsageGroupBy::Kind,
        UsageGroupBy::SourceKind,
    ];

    /// The name a request uses for it.
    pub fn as_str(self) -> &'static str {
        match self {
            UsageGroupBy::Day => "day",
            UsageGroupBy::Model => "model",
            UsageGroupBy::Provider => "provider",
            UsageGroupBy::Application => "application",
            UsageGroupBy::User => "user",
            UsageGroupBy::Kind => "kind",
            UsageGroupBy::SourceKind => "source_kind",
        }
    }

    /// The grouping `name` names; `app` is accepted for `application`.
    pub fn parse(name: &str) -> Result<UsageGroupBy> {
        let name = name.trim();
        if name == "app" {
            return Ok(UsageGroupBy::Application);
        }
        UsageGroupBy::ALL
            .into_iter()
            .find(|g| g.as_str() == name)
            .ok_or_else(|| {
                let known: Vec<&str> = UsageGroupBy::ALL.iter().map(|g| g.as_str()).collect();
                Error::invalid(format!(
                    "`{name}` is not a usage grouping; group by any of {}",
                    known.join(", ")
                ))
            })
    }

    /// `entry`'s key for this grouping.
    fn key(self, entry: &UsageEntry) -> Option<String> {
        match self {
            UsageGroupBy::Day => Some(entry.at.date_naive().to_string()),
            UsageGroupBy::Model => Some(entry.model.clone()),
            UsageGroupBy::Provider => Some(entry.provider.clone()),
            UsageGroupBy::Application => entry.application_id.map(|a| a.to_string()),
            UsageGroupBy::User => entry.user_id.map(|u| u.to_string()),
            UsageGroupBy::Kind => Some(entry.kind.as_str().to_owned()),
            UsageGroupBy::SourceKind => Some(entry.source_kind.as_str().to_owned()),
        }
    }
}

/// Which rows of the log a usage report covers, and how they are grouped.
#[derive(Debug, Clone, Default)]
pub struct UsageQuery {
    /// Calls at or after this instant.
    pub from: Option<DateTime<Utc>>,
    /// Calls before this instant.
    pub to: Option<DateTime<Utc>>,
    /// Calls made through this application.
    pub application: Option<Uuid>,
    /// Calls made for this user.
    pub user: Option<Uuid>,
    /// Calls to this model.
    pub model: Option<String>,
    /// Calls of this kind.
    pub kind: Option<ModelKind>,
    /// Calls made by this kind of thing.
    pub source_kind: Option<SourceKind>,
    /// The groupings, each once; none is one total over every matching call.
    pub group_by: Vec<UsageGroupBy>,
}

impl UsageQuery {
    /// The SQL filter for this query's conditions, `None` for every row.
    fn filter(&self) -> Option<Expr> {
        let lit = |v: Value| Expr::Lit(v);
        let at =
            |op, t: DateTime<Utc>| Expr::binary(op, Expr::col(COL_AT), lit(Value::Timestamp(t)));
        let text = |s: &str| lit(Value::Text(s.to_owned()));
        [
            self.from.map(|t| at(BinOp::Ge, t)),
            self.to.map(|t| at(BinOp::Lt, t)),
            self.application
                .map(|a| Expr::col(COL_APPLICATION).eq(lit(Value::Uuid(a)))),
            self.user
                .map(|u| Expr::col(COL_USER).eq(lit(Value::Uuid(u)))),
            self.model
                .as_deref()
                .map(|m| Expr::col(COL_MODEL).eq(text(m))),
            self.kind.map(|k| Expr::col(COL_KIND).eq(text(k.as_str()))),
            self.source_kind
                .map(|k| Expr::col(COL_SOURCE_KIND).eq(text(k.as_str()))),
        ]
        .into_iter()
        .flatten()
        .reduce(Expr::and)
    }
}

/// One group's totals.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageGroup {
    /// The group's key: one entry per grouping asked for, by its name. A
    /// call with no application or no user has `null` there.
    pub key: BTreeMap<&'static str, Option<String>>,
    /// Calls made.
    pub calls: u64,
    /// Of them, calls that failed.
    pub failed: u64,
    /// Input tokens, cached ones included.
    pub input_tokens: u64,
    /// Input tokens read from the provider's cache.
    pub cached_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Units: texts embedded, images, characters spoken, seconds transcribed.
    pub units: u64,
    /// What the calls cost, at their models' prices; `None` when one that
    /// answered had no price.
    pub cost: Option<f64>,
    /// Calls that answered with no price, so `cost` is unknown.
    pub unpriced: u64,
    /// LLM credits charged for them.
    pub credits_charged: Decimal,
}

impl UsageGroup {
    fn new(key: BTreeMap<&'static str, Option<String>>) -> UsageGroup {
        UsageGroup {
            key,
            calls: 0,
            failed: 0,
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
            units: 0,
            cost: Some(0.0),
            unpriced: 0,
            credits_charged: Decimal::ZERO,
        }
    }

    fn add(&mut self, entry: &UsageEntry) {
        self.calls += 1;
        self.input_tokens += entry.usage.input_tokens;
        self.cached_tokens += entry.usage.cached_input_tokens;
        self.output_tokens += entry.usage.output_tokens;
        self.units += entry.units;
        self.credits_charged += entry.credits_charged.unwrap_or_default();
        if !entry.ok() {
            self.failed += 1;
            return;
        }
        match entry.cost {
            Some(cost) => self.cost = self.cost.map(|c| c + cost),
            None => {
                self.unpriced += 1;
                self.cost = None;
            }
        }
    }
}

/// The usage `query` asks for: a group per distinct key, in key order; no
/// group when no call matches.
pub async fn summarize_llm_usage(catalog: &Catalog, query: &UsageQuery) -> Result<Vec<UsageGroup>> {
    if catalog.get(LLM_USAGE_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    let mut group_by = query.group_by.clone();
    group_by.sort();
    group_by.dedup();
    let mut select = Select::from(Source::table(LLM_USAGE_TABLE));
    select.filter = query.filter();
    let mut rows = catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::from(select))
        .await?;
    let mut groups: BTreeMap<Vec<Option<String>>, UsageGroup> = BTreeMap::new();
    while let Some(row) = rows.next().await {
        let entry = entry_from_row(&row?)?;
        let key: Vec<Option<String>> = group_by.iter().map(|g| g.key(&entry)).collect();
        groups
            .entry(key.clone())
            .or_insert_with(|| {
                UsageGroup::new(group_by.iter().map(|g| g.as_str()).zip(key).collect())
            })
            .add(&entry);
    }
    Ok(groups.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Usage;

    fn entry(cost: Option<f64>) -> UsageEntry {
        UsageEntry::of_chat("p", "m", Usage::default(), cost, 1, SourceKind::Code)
    }

    #[test]
    fn an_unpriced_call_makes_the_cost_unknown_and_a_failed_one_does_not() {
        let mut group = UsageGroup::new(BTreeMap::new());
        group.add(&entry(Some(0.5)));
        group.add(&UsageEntry::failed(
            "p",
            "m",
            ModelKind::Chat,
            1,
            &Error::msg("down"),
            SourceKind::Code,
        ));
        assert_eq!((group.calls, group.failed, group.cost), (2, 1, Some(0.5)));
        group.add(&entry(None));
        assert_eq!((group.cost, group.unpriced), (None, 1));
        group.add(&entry(Some(0.25)));
        assert_eq!(group.cost, None, "unknown stays unknown");
    }

    #[test]
    fn a_grouping_parses_by_its_name() {
        for g in UsageGroupBy::ALL {
            assert_eq!(UsageGroupBy::parse(g.as_str()).ok(), Some(g));
        }
        assert_eq!(
            UsageGroupBy::parse("app").ok(),
            Some(UsageGroupBy::Application)
        );
        assert!(UsageGroupBy::parse("month").is_err());
    }
}
