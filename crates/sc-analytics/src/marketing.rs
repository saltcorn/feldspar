//! **Totals for a marketing instance** (TODO-web-analytics WA10.2): what visits and A/B tests came
//! to, by day and where the visitors came from. No row is about a visitor, and no id is in it.
//!
//! - A conversion is counted on **the day of the visit it came from**. A late sale or a refund
//!   therefore changes a past day's totals, so a past day can be asked for again.
//! - **A small group is merged into "other".** A group is small when it has fewer different visitors
//!   than the link's smallest group. "Other" is merged in the same way until it is large enough: see
//!   [`merge`]. A day with too few visitors altogether is not given at all.
//! - Only whole days (UTC) that are over are given, and only those whose page views are all still
//!   kept.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Days, NaiveDate, NaiveTime, Utc};
use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_query::{Statement, TrustedSql, Value};
use serde_json::{Value as Json, json};

use crate::ab::EXPOSURES_TABLE;

const PAGEVIEWS: &str = "vc_pageviews";
const SALES: &str = "vc_conversions";

/// The most days one call may ask for.
pub const MAX_DAYS: u64 = 31;

/// How long after a variant was shown a conversion still counts for it, in days.
const TEST_WINDOW_DAYS: u64 = 30;

/// The most visits or exposures one call reads.
const MAX_ROWS: usize = 500_000;

/// What a merged group says in place of its values.
const OTHER: &str = "other";

/// What to count.
#[derive(Debug, Clone, Copy)]
pub struct Wanted {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub min_group: usize,
    /// How long page views are kept, in days: an older day's are partly deleted.
    pub kept_days: u64,
    /// How long A/B test rows are kept, in days, if not for ever.
    pub tests_kept_days: Option<u64>,
}

/// One group before merging.
#[derive(Debug, Clone, Default, PartialEq)]
struct Group {
    /// Who is in it. Never leaves this file.
    visitors: BTreeSet<String>,
    visits: i64,
    conversions: i64,
    revenue: BTreeMap<String, f64>,
}

impl Group {
    fn take(&mut self, from: Group) {
        self.visitors.extend(from.visitors);
        self.visits += from.visits;
        self.conversions += from.conversions;
        for (currency, value) in from.revenue {
            *self.revenue.entry(currency).or_default() += value;
        }
    }

    fn sale(&mut self, sale: &Sale) {
        self.conversions += 1;
        if let Some(currency) = &sale.currency {
            *self.revenue.entry(currency.clone()).or_default() += sale.value;
        }
    }
}

/// What a group is of: the application first, then the rest in the table's own order.
type Key = Vec<String>;

/// The groups of one day, with the small ones merged.
///
/// Small groups of an application become its "other". An application's "other" that is still small
/// becomes the day's. A day's "other" that is still small takes in the smallest groups left, so it
/// cannot be worked out from them. If that is everything and still too small, nothing is left.
fn merge(groups: BTreeMap<Key, Group>, min: usize) -> BTreeMap<Key, Group> {
    let small = |g: &Group| g.visitors.len() < min;
    let width = groups.keys().next().map_or(0, Vec::len);
    let other = |site: &str| -> Key {
        let mut key = vec![OTHER.to_owned(); width];
        if let Some(first) = key.first_mut() {
            *first = site.to_owned();
        }
        key
    };
    let mut kept: BTreeMap<Key, Group> = BTreeMap::new();
    let mut of_site: BTreeMap<String, Group> = BTreeMap::new();
    for (key, group) in groups {
        if small(&group) {
            let site = key.first().cloned().unwrap_or_default();
            of_site.entry(site).or_default().take(group);
        } else {
            kept.insert(key, group);
        }
    }
    let mut rest: Option<Group> = None;
    for (site, group) in of_site {
        if small(&group) {
            rest.get_or_insert_default().take(group);
        } else {
            kept.entry(other(&site)).or_default().take(group);
        }
    }
    if let Some(mut rest) = rest {
        while small(&rest) {
            let Some(key) = kept
                .iter()
                .min_by_key(|(_, g)| g.visitors.len())
                .map(|(key, _)| key.clone())
            else {
                return BTreeMap::new();
            };
            if let Some(group) = kept.remove(&key) {
                rest.take(group);
            }
        }
        kept.entry(other(OTHER)).or_default().take(rest);
    }
    kept
}

/// A conversion that still counts.
struct Sale {
    visitor: Option<String>,
    at: DateTime<Utc>,
    day: NaiveDate,
    value: f64,
    currency: Option<String>,
    site: String,
    /// Its own words for where it came from, for one whose visit is not known.
    said: Vec<String>,
    /// The page view it landed on.
    landing: Option<String>,
}

/// The totals `wanted` asks for, as the link answers them.
pub async fn totals(catalog: &Catalog, wanted: Wanted, now: DateTime<Utc>) -> Result<Json> {
    if wanted.to < wanted.from || (wanted.to - wanted.from).num_days() >= MAX_DAYS as i64 {
        return Err(Error::invalid(format!(
            "ask for 1 to {MAX_DAYS} days, the first of them first"
        )));
    }
    let today = now.date_naive();
    let before = |days: u64| today.checked_sub_days(Days::new(days)).unwrap_or(today);
    let to = wanted.to.min(before(1));
    // The oldest day kept is partly deleted.
    let from = wanted.from.max(before(wanted.kept_days.saturating_sub(1)));
    let tests_from = wanted
        .tests_kept_days
        .map_or(from, |days| from.max(before(days.saturating_sub(1))));
    let mut traffic = Vec::new();
    let mut tests = Vec::new();
    let has = |table: &str| Ok::<_, Error>(catalog.get(table)?.is_some());
    if from <= to && has(PAGEVIEWS)? && has(SALES)? {
        let sales = sales(catalog, from).await?;
        traffic = traffic_of(catalog, from, to, &sales, wanted.min_group).await?;
        if tests_from <= to && has(EXPOSURES_TABLE)? {
            tests = tests_of(catalog, tests_from, to, &sales, wanted.min_group).await?;
        }
    }
    let covered = (from <= to).then(|| json!({ "from": from, "to": to }));
    Ok(json!({
        // The days these totals replace. A day in it with no rows had none to give.
        "covered": covered,
        "tests_from": tests_from,
        "min_group": wanted.min_group,
        "traffic": traffic,
        "tests": tests,
    }))
}

const TRAFFIC_KEY: [&str; 7] = [
    "application",
    "landing_page",
    "platform",
    "campaign",
    "campaign_id",
    "ad_set",
    "ad",
];

const TESTS_KEY: [&str; 8] = [
    "application",
    "experiment",
    "variant",
    "platform",
    "campaign",
    "campaign_id",
    "ad_set",
    "ad",
];

/// The columns that say where a visit came from, as the module names them.
const ORIGIN: [&str; 5] = ["platform", "campaign", "campaign_id", "adgroup_id", "ad_id"];

type Groups = BTreeMap<NaiveDate, BTreeMap<Key, Group>>;

/// The rows of `groups`, merged.
fn out(groups: Groups, names: &[&str], visits: bool, min: usize) -> Vec<Json> {
    let mut rows = Vec::new();
    for (day, of_day) in groups {
        for (key, group) in merge(of_day, min) {
            let mut row = serde_json::Map::new();
            row.insert("day".into(), json!(day));
            for (name, value) in names.iter().zip(&key) {
                row.insert((*name).into(), json!(value));
            }
            // "Other" is also what a site might call a campaign.
            let merged = key.iter().skip(1).all(|v| v == OTHER);
            row.insert("merged".into(), json!(merged));
            row.insert("visitors".into(), json!(group.visitors.len()));
            if visits {
                row.insert("visits".into(), json!(group.visits));
            }
            row.insert("conversions".into(), json!(group.conversions));
            let revenue: BTreeMap<String, f64> = group
                .revenue
                .into_iter()
                .map(|(currency, value)| (currency, (value * 100.0).round() / 100.0))
                .collect();
            row.insert("revenue".into(), json!(revenue));
            rows.push(Json::Object(row));
        }
    }
    rows
}

async fn traffic_of(
    catalog: &Catalog,
    from: NaiveDate,
    to: NaiveDate,
    sales: &[Sale],
    min: usize,
) -> Result<Vec<Json>> {
    let origin = ORIGIN.map(|c| format!("p.{c} AS {c}")).join(", ");
    let found = rows(
        catalog,
        format!(
            "SELECT p.page_id AS page_id, p.site AS site, p.path AS path, \
             coalesce(p.identity, p.session) AS who, p.created_at AS at, {origin} \
             FROM {PAGEVIEWS} p WHERE p.entry AND p.created_at >= $1 AND p.created_at < $2 \
             LIMIT {limit}",
            limit = MAX_ROWS + 1
        ),
        vec![start(from), end(to)],
    )
    .await?;
    few_enough(&found)?;
    let mut groups = Groups::new();
    let mut landed: HashMap<String, (NaiveDate, Key)> = HashMap::new();
    for row in &found {
        let Some(at) = time(row, "at") else { continue };
        let mut key = vec![text(row, "site"), text(row, "path")];
        key.extend(ORIGIN.iter().map(|c| text(row, c)));
        let day = at.date_naive();
        let group = groups
            .entry(day)
            .or_default()
            .entry(key.clone())
            .or_default();
        group.visits += 1;
        group.visitors.insert(text(row, "who"));
        landed.insert(text(row, "page_id"), (day, key));
    }
    for sale in sales {
        let (day, key) = match &sale.landing {
            Some(page) => match landed.get(page) {
                Some((day, key)) => (*day, key.clone()),
                // It landed on a day that was not asked for.
                None => continue,
            },
            // Nobody's visit: on its own day, by what it says itself.
            None if (from..=to).contains(&sale.day) => {
                let mut key = vec![sale.site.clone(), String::new()];
                key.extend(sale.said.iter().cloned());
                (sale.day, key)
            }
            None => continue,
        };
        groups
            .entry(day)
            .or_default()
            .entry(key)
            .or_default()
            .sale(sale);
    }
    Ok(out(groups, &TRAFFIC_KEY, true, min))
}

async fn tests_of(
    catalog: &Catalog,
    from: NaiveDate,
    to: NaiveDate,
    sales: &[Sale],
    min: usize,
) -> Result<Vec<Json>> {
    // Where the visitor came from when they saw the variant: their last entry page before it.
    let origin = ORIGIN.map(|c| format!("p.{c} AS {c}")).join(", ");
    let found = rows(
        catalog,
        format!(
            "SELECT e.site AS site, e.experiment AS experiment, e.variant AS variant, \
             e.visitor AS who, e.created_at AS at, {origin} \
             FROM {EXPOSURES_TABLE} e LEFT JOIN {PAGEVIEWS} p ON p.page_id = (\
               SELECT q.page_id FROM {PAGEVIEWS} q WHERE q.visitor = e.visitor AND q.entry \
               ORDER BY CASE WHEN q.created_at <= e.created_at THEN 0 ELSE 1 END, \
               CASE WHEN q.created_at <= e.created_at THEN q.created_at END DESC, \
               q.created_at LIMIT 1) \
             WHERE e.created_at >= $1 AND e.created_at < $2 LIMIT {limit}",
            limit = MAX_ROWS + 1
        ),
        vec![start(from), end(to)],
    )
    .await?;
    few_enough(&found)?;
    let mut by_visitor: HashMap<&str, Vec<&Sale>> = HashMap::new();
    for sale in sales {
        if let Some(visitor) = &sale.visitor {
            by_visitor.entry(visitor).or_default().push(sale);
        }
    }
    let mut groups = Groups::new();
    for row in &found {
        let Some(at) = time(row, "at") else { continue };
        let who = text(row, "who");
        let mut key = vec![
            text(row, "site"),
            text(row, "experiment"),
            text(row, "variant"),
        ];
        key.extend(ORIGIN.iter().map(|c| text(row, c)));
        let group = groups
            .entry(at.date_naive())
            .or_default()
            .entry(key)
            .or_default();
        for sale in by_visitor.get(who.as_str()).into_iter().flatten() {
            if sale.at >= at && sale.at - at <= chrono::Duration::days(TEST_WINDOW_DAYS as i64) {
                group.sale(sale);
            }
        }
        group.visitors.insert(who);
    }
    Ok(out(groups, &TESTS_KEY, false, min))
}

/// The conversions since `from` that were not withdrawn, each with the page its visit landed on: the
/// visitor's last entry page from the same campaign and ad, or else their session's, or else their
/// last.
async fn sales(catalog: &Catalog, from: NaiveDate) -> Result<Vec<Sale>> {
    let said = ORIGIN.map(|c| format!("c.last_{c} AS {c}")).join(", ");
    let same = |column: &str| format!("coalesce(p.{column}, '') = coalesce(c.last_{column}, '')");
    let matches = ["platform", "campaign_id", "ad_id"].map(same).join(" AND ");
    let found = rows(
        catalog,
        format!(
            "SELECT c.visitor AS visitor, c.created_at AS at, c.value AS value, \
             c.restated_value AS restated, c.currency AS currency, \
             coalesce(c.landing_site, c.site) AS site, {said}, \
             (SELECT p.page_id FROM {PAGEVIEWS} p \
               WHERE p.entry AND p.created_at <= c.created_at \
               AND (p.visitor = c.visitor OR p.session = c.session) \
               ORDER BY CASE WHEN c.last_platform IS NOT NULL AND {matches} THEN 0 \
                 WHEN p.session = c.session THEN 1 ELSE 2 END, p.created_at DESC LIMIT 1) \
             AS landing \
             FROM {SALES} c WHERE c.kind IS NULL AND c.retracted_at IS NULL \
             AND c.created_at >= $1 LIMIT {limit}",
            limit = MAX_ROWS + 1
        ),
        vec![start(from)],
    )
    .await?;
    few_enough(&found)?;
    let optional =
        |row: &sc_db::Row, column: &str| Some(text(row, column)).filter(|value| !value.is_empty());
    Ok(found
        .iter()
        .filter_map(|row| {
            let at = time(row, "at")?;
            Some(Sale {
                visitor: optional(row, "visitor"),
                at,
                day: at.date_naive(),
                value: number(row, "restated")
                    .or_else(|| number(row, "value"))
                    .unwrap_or(0.0),
                currency: optional(row, "currency"),
                site: text(row, "site"),
                said: ORIGIN.iter().map(|c| text(row, c)).collect(),
                landing: optional(row, "landing"),
            })
        })
        .collect())
}

fn few_enough(found: &[sc_db::Row]) -> Result<()> {
    if found.len() > MAX_ROWS {
        return Err(Error::invalid(
            "there are too many visits in these days to add up at once: ask for fewer days",
        ));
    }
    Ok(())
}

fn start(day: NaiveDate) -> Value {
    Value::Timestamp(day.and_time(NaiveTime::MIN).and_utc())
}

/// The moment `day` is over.
fn end(day: NaiveDate) -> Value {
    start(day.checked_add_days(Days::new(1)).unwrap_or(day))
}

fn text(row: &sc_db::Row, column: &str) -> String {
    match row.get(column) {
        Some(Value::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

fn number(row: &sc_db::Row, column: &str) -> Option<f64> {
    match row.get(column) {
        Some(Value::Float(n)) => Some(*n),
        Some(Value::Int(n)) => Some(*n as f64),
        _ => None,
    }
}

/// A raw query's timestamp: SQLite gives it as it is stored.
fn time(row: &sc_db::Row, column: &str) -> Option<DateTime<Utc>> {
    match row.get(column) {
        Some(Value::Timestamp(at)) => Some(*at),
        Some(Value::Text(text)) => DateTime::parse_from_rfc3339(text)
            .map(|at| at.with_timezone(&Utc))
            .ok()
            .or_else(|| {
                ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"]
                    .iter()
                    .find_map(|f| chrono::NaiveDateTime::parse_from_str(text, f).ok())
                    .map(|at| at.and_utc())
            }),
        _ => None,
    }
}

async fn rows(catalog: &Catalog, sql: String, binds: Vec<Value>) -> Result<Vec<sc_db::Row>> {
    catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::raw(TrustedSql::composed(sql), binds))
        .await?
        .try_collect()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(sizes: &[(&str, &str, usize)]) -> BTreeMap<Key, Group> {
        sizes
            .iter()
            .map(|(site, page, n)| {
                let group = Group {
                    visitors: (0..*n).map(|i| format!("{site}{page}{i}")).collect(),
                    visits: *n as i64,
                    ..Group::default()
                };
                (vec![(*site).to_owned(), (*page).to_owned()], group)
            })
            .collect()
    }

    fn merged(sizes: &[(&str, &str, usize)]) -> Vec<(String, usize)> {
        merge(groups(sizes), 10)
            .into_iter()
            .map(|(key, g)| (key.join(" "), g.visitors.len()))
            .collect()
    }

    fn expected(list: &[(&str, usize)]) -> Vec<(String, usize)> {
        list.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect()
    }

    #[test]
    fn small_groups_become_other() {
        assert_eq!(
            merged(&[("a", "/", 20), ("a", "/x", 6), ("a", "/y", 5)]),
            expected(&[("a /", 20), ("a other", 11)])
        );
        // One application's other is too small, so it is the day's.
        assert_eq!(
            merged(&[("a", "/", 20), ("a", "/x", 6), ("b", "/y", 5)]),
            expected(&[("a /", 20), ("other other", 11)])
        );
        // So is the day's, so it takes in the smallest group there is.
        assert_eq!(
            merged(&[("a", "/", 20), ("a", "/z", 12), ("b", "/y", 3)]),
            expected(&[("a /", 20), ("other other", 15)])
        );
        // A day too small altogether is not given.
        assert_eq!(merged(&[("a", "/", 5), ("b", "/", 4)]), vec![]);
    }

    #[test]
    fn one_visitor_in_many_small_groups_is_one_visitor() {
        let mut all = groups(&[]);
        for page in 0..30 {
            let group = Group {
                visitors: ["same".to_owned()].into(),
                ..Group::default()
            };
            all.insert(vec!["a".into(), format!("/{page}")], group);
        }
        assert!(merge(all, 10).is_empty());
    }
}
