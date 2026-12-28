//! Row budgets (TODO-security-monitoring SM7.2): how many rows one account
//! may read from one application in an hour, and how many files it may
//! download, before `row_budget_exceeded` says so. Reported only: nothing is
//! refused (that is a later setting, answered with `429`).
//!
//! The count is the account's across every route and table of the
//! application, unlike `read_volume`, which is per route and table. The hour
//! is aligned to the clock, as `read_volume`'s is, and each account is
//! reported at most once per budget per hour.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::fields;

/// The default number of rows one account may read from one application
/// in an hour.
pub const DEFAULT_ROW_BUDGET: u64 = 100_000;

/// The default number of files one account may download from one
/// application in an hour.
pub const DEFAULT_EXPORT_BUDGET: u64 = 1_000;

static ROWS: AtomicU64 = AtomicU64::new(DEFAULT_ROW_BUDGET);
static EXPORTS: AtomicU64 = AtomicU64::new(DEFAULT_EXPORT_BUDGET);

/// Set the budgets every application gets: `rows` read and `exports`
/// downloaded per account per hour.
pub fn set_row_budgets(rows: u64, exports: u64) {
    ROWS.store(rows, Ordering::Relaxed);
    EXPORTS.store(exports, Ordering::Relaxed);
}

/// The most (account, application) pairs remembered in an hour. Past it, a
/// new pair is not counted until the next hour.
const MAX_ACCOUNTS: usize = 100_000;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Budget {
    Rows,
    Exports,
}

impl Budget {
    fn name(self) -> &'static str {
        match self {
            Budget::Rows => "rows",
            Budget::Exports => "exports",
        }
    }
    fn limit(self) -> u64 {
        match self {
            Budget::Rows => ROWS.load(Ordering::Relaxed),
            Budget::Exports => EXPORTS.load(Ordering::Relaxed),
        }
    }
}

struct Spent {
    hour: i64,
    counts: HashMap<(String, String, Budget), (u64, bool)>,
}

/// Add `n` to `account`'s spending of `budget` in `app` this hour, and say
/// so the first time it passes the budget.
pub(crate) fn spend(budget: Budget, account: &str, app: &str, n: u64) {
    spend_at(
        budget,
        budget.limit(),
        account,
        app,
        n,
        chrono::Utc::now().timestamp(),
    );
}

fn spend_at(budget: Budget, limit: u64, account: &str, app: &str, n: u64, now: i64) {
    static SPENT: OnceLock<Mutex<Spent>> = OnceLock::new();
    let hour = now - now.rem_euclid(3600);
    let passed = {
        let mut spent = SPENT
            .get_or_init(|| {
                Mutex::new(Spent {
                    hour,
                    counts: HashMap::new(),
                })
            })
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if spent.hour != hour {
            spent.hour = hour;
            spent.counts.clear();
        }
        let key = (account.to_owned(), app.to_owned(), budget);
        if !spent.counts.contains_key(&key) && spent.counts.len() >= MAX_ACCOUNTS {
            return;
        }
        let entry = spent.counts.entry(key).or_insert((0, false));
        entry.0 = entry.0.saturating_add(n);
        if entry.0 > limit && !entry.1 {
            entry.1 = true;
            Some(entry.0)
        } else {
            None
        }
    };
    if let Some(spent) = passed {
        let since = chrono::DateTime::from_timestamp(hour, 0)
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        crate::emit(
            "row_budget_exceeded",
            fields! {
                "account" => account,
                "app" => app,
                "budget" => budget.name(),
                "limit" => limit,
                "spent" => spent,
                "since" => since,
                "enforced" => false,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(app: &str) -> Vec<serde_json::Value> {
        sc_log::capture::take()
            .iter()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|l| l["type"] == "row_budget_exceeded" && l["app"] == app)
            .collect()
    }

    #[test]
    fn an_account_past_its_budget_is_reported_once_an_hour() {
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        // The start of an hour (1_800_000_000 is a multiple of 3600).
        let hour = 1_800_000_000;
        let app = "budget-app";
        for n in [40, 40] {
            spend_at(Budget::Rows, 100, "h:ann", app, n, hour + 5);
        }
        assert!(reported(app).is_empty());
        // Past it: said once, however much more is read in the hour.
        spend_at(Budget::Rows, 100, "h:ann", app, 40, hour + 6);
        spend_at(Budget::Rows, 100, "h:ann", app, 400, hour + 7);
        // Another account, and the other budget, are counted apart.
        spend_at(Budget::Rows, 100, "h:bob", app, 99, hour + 8);
        spend_at(Budget::Exports, 2, "h:ann", app, 3, hour + 9);
        let lines = reported(app);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0]["account"], "h:ann");
        assert_eq!(lines[0]["budget"], "rows");
        assert_eq!(lines[0]["spent"], 120);
        assert_eq!(lines[0]["limit"], 100);
        assert_eq!(lines[0]["enforced"], false);
        assert_eq!(lines[1]["budget"], "exports");
        // The next hour starts again.
        spend_at(Budget::Rows, 100, "h:ann", app, 101, hour + 3600);
        assert_eq!(reported(app).len(), 1);
    }
}
