// **Queries and rows** (TODO-google-ads GA2.2): the Google Ads Query Language as the module writes
// it, and Google's answers as plain objects.
//
// - **Fields from a list per resource** (`FIELDS`), so a query names what it reads and a test can
//   check every name against the pinned version's fields (`test/fixtures/fields-v26.json`).
// - **Rows** in GAQL's own names (`metrics.cost_micros`, not the JSON's `costMicros`), with 64-bit
//   integers, which Google sends as strings, as numbers: micros are integers. Ids stay strings.
//   Google leaves out a value that is its type's default, so a field the query asked for and the
//   answer lacks is filled in: a metric 0, a flag false, anything else null.
// - **Dates are the account's.** `segments.date` is a day in the account's time zone, so "today" and
//   a window of days are worked out there, not on the server's clock.
//
// The date helpers and `quote` are carried over from v1's plugin (`saltcorn/google-ads`, its
// `gaql.js`).

"use strict";

/** The fields read of each resource, without the resource's name in front. */
const FIELDS = Object.freeze({
  customer: [
    "id",
    "descriptive_name",
    "currency_code",
    "time_zone",
    "status",
    "manager",
    "test_account",
    "auto_tagging_enabled",
    "tracking_url_template",
    "final_url_suffix",
  ],
  customer_client: [
    "client_customer",
    "id",
    "descriptive_name",
    "currency_code",
    "time_zone",
    "status",
    "manager",
    "test_account",
    "hidden",
    "level",
  ],
  campaign: [
    "id",
    "name",
    "status",
    "serving_status",
    "primary_status",
    "advertising_channel_type",
    "advertising_channel_sub_type",
    "bidding_strategy_type",
    "campaign_budget",
    "start_date_time",
    "end_date_time",
    "final_url_suffix",
    "tracking_url_template",
  ],
  campaign_budget: ["id", "name", "amount_micros", "delivery_method", "period", "explicitly_shared", "status"],
  ad_group: ["id", "name", "status", "type", "campaign", "cpc_bid_micros", "primary_status"],
  ad_group_ad: [
    "ad.id",
    "ad.name",
    "ad.type",
    "ad.final_urls",
    "status",
    "primary_status",
    "ad_group",
    "policy_summary.approval_status",
    "ad_strength",
  ],
  ad_group_criterion: [
    "criterion_id",
    "type",
    "status",
    "negative",
    "keyword.text",
    "keyword.match_type",
    "ad_group",
    "quality_info.quality_score",
    "approval_status",
    "cpc_bid_micros",
  ],
  conversion_action: ["id", "name", "type", "status", "category", "primary_for_goal", "include_in_conversions_metric", "origin"],
  billing_setup: ["id", "status", "start_date_time", "end_date_time"],
});

/** The metrics a performance query reads. */
const METRICS = Object.freeze([
  "metrics.impressions",
  "metrics.clicks",
  "metrics.cost_micros",
  "metrics.conversions",
  "metrics.conversions_value",
  "metrics.all_conversions",
]);

/**
 * Fields outside `metrics` whose JSON is not what the row should hold: 64-bit integers that are not
 * ids (Google sends them as strings), and flags (left out when false). Every other field is as
 * Google sends it. A test checks this against the pinned version's types.
 */
const INT64 = new Set(["customer_client.level"]);
const BOOLEAN = new Set([
  "customer.manager",
  "customer.test_account",
  "customer.auto_tagging_enabled",
  "customer_client.manager",
  "customer_client.test_account",
  "customer_client.hidden",
  "campaign_budget.explicitly_shared",
  "ad_group_criterion.negative",
  "conversion_action.primary_for_goal",
  "conversion_action.include_in_conversions_metric",
]);

const FIELD_NAME = /^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$/;
const RESOURCE_NAME = /^[a-z][a-z0-9_]*$/;
const DAY = /^(\d{4})-(\d{2})-(\d{2})$/;

/** The listed fields of a resource, with its name in front: `campaign.id`, … */
function fieldsOf(resource) {
  const list = FIELDS[resource];
  if (!list) throw new Error(`no field list for the resource ${resource}`);
  return list.map((f) => `${resource}.${f}`);
}

/** A GAQL string literal: single quotes, with backslashes and quotes escaped. */
const quote = (s) => `'${String(s).replace(/\\/g, "\\\\").replace(/'/g, "\\'")}'`;

/** A day, checked: YYYY-MM-DD and a real date. */
function day(value, what = "a day") {
  const m = DAY.exec(String(value));
  if (m) {
    const d = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3]));
    if (d.getUTCFullYear() === +m[1] && d.getUTCMonth() === +m[2] - 1 && d.getUTCDate() === +m[3]) return m[0];
  }
  throw new Error(`${what} must be a date like 2026-12-07, not ${JSON.stringify(value)}`);
}

/**
 * Today in an IANA time zone, as YYYY-MM-DD: the account's day, which is what `segments.date`
 * counts in. An unknown zone is an error, not the server's day: a row on the wrong day is worse than
 * none.
 */
function todayIn(timeZone, now = Date.now()) {
  let parts;
  try {
    parts = new Intl.DateTimeFormat("en-US", { timeZone, year: "numeric", month: "2-digit", day: "2-digit" }).formatToParts(new Date(now));
  } catch {
    throw new Error(`the time zone ${JSON.stringify(timeZone)} is not one this server knows`);
  }
  const at = (type) => parts.find((p) => p.type === type).value;
  return `${at("year")}-${at("month")}-${at("day")}`;
}

/** A day moved by whole days, in UTC so that no offset or clock change can move it. */
function shiftDay(value, days) {
  const m = DAY.exec(day(value));
  const d = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3] + days));
  return d.toISOString().slice(0, 10);
}

/** The last `days` days in the account's time zone, up to and including today: `{ from, to }`. */
function lastDays(days, timeZone, now = Date.now()) {
  const n = Math.floor(Number(days));
  if (!(n >= 1)) throw new Error(`a window must be one day or more, not ${JSON.stringify(days)}`);
  const to = todayIn(timeZone, now);
  return { from: shiftDay(to, -(n - 1)), to };
}

/** A `segments.date` condition for the days from `from` to `to`, both included. */
function between(from, to) {
  const a = day(from, "the first day");
  const b = day(to, "the last day");
  if (a > b) throw new Error(`the first day ${a} is after the last ${b}`);
  return `segments.date BETWEEN ${quote(a)} AND ${quote(b)}`;
}

/**
 * A GAQL query. `select` is a list of fields (a resource's own from `fieldsOf`, metrics, segments),
 * `from` the resource, `where` conditions joined with AND (GAQL has no OR), `between` a pair of
 * days, `orderBy` a field (with ` DESC` allowed), `limit` a count.
 */
function query({ select, from, where = [], between: days, orderBy, limit }) {
  if (!RESOURCE_NAME.test(String(from || ""))) throw new Error(`a query needs a resource to select from, not ${JSON.stringify(from)}`);
  if (!Array.isArray(select) || !select.length) throw new Error("a query needs at least one field");
  for (const f of select) if (!FIELD_NAME.test(f)) throw new Error(`not a field name: ${JSON.stringify(f)}`);
  const conditions = [...where];
  if (days) conditions.push(between(days.from, days.to));
  const parts = [`SELECT ${[...new Set(select)].join(", ")}`, `FROM ${from}`];
  if (conditions.length) parts.push(`WHERE ${conditions.join(" AND ")}`);
  if (orderBy) {
    const [field, dir] = String(orderBy).trim().split(/\s+/);
    if (!FIELD_NAME.test(field) || (dir && !/^(ASC|DESC)$/i.test(dir))) throw new Error(`not an ordering: ${JSON.stringify(orderBy)}`);
    parts.push(`ORDER BY ${field}${dir ? ` ${dir.toUpperCase()}` : ""}`);
  }
  if (limit !== undefined && limit !== null) {
    const n = Math.floor(Number(limit));
    if (!(n >= 1)) throw new Error(`a limit must be one or more, not ${JSON.stringify(limit)}`);
    parts.push(`LIMIT ${n}`);
  }
  return parts.join(" ");
}

/** The fields a query selects, read back from its text (a query the module wrote). */
function selected(gaql) {
  const m = /^\s*SELECT\s+([\s\S]*?)\s+FROM\s/i.exec(String(gaql || ""));
  return m ? m[1].split(",").map((s) => s.trim()).filter((s) => FIELD_NAME.test(s)) : [];
}

const snake = (s) => s.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
const INTEGER = /^-?\d+$/;

/** One JSON value with GAQL's names; `at` is its field so far, for knowing which strings are numbers. */
function convert(value, at) {
  if (Array.isArray(value)) return value.map((v) => convert(v, at));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [snake(k), convert(v, at ? `${at}.${snake(k)}` : snake(k))]));
  }
  if (typeof value === "string" && INTEGER.test(value)) {
    const last = at.slice(at.lastIndexOf(".") + 1);
    const metric = at.startsWith("metrics.");
    if (metric || last.endsWith("_micros") || INT64.has(at)) return Number(value);
  }
  return value;
}

/** What a field Google left out of an answer was: its type's default. */
// Google leaves out a value that is its type's default: a metric's or a listed int64's is 0.
const missing = (field) => (field.startsWith("metrics.") || INT64.has(field) ? 0 : BOOLEAN.has(field) ? false : null);

/**
 * One result of a search as a plain object: `{ campaign: { id, name, … }, metrics: { cost_micros } }`,
 * in GAQL's names. `fields` are the query's (`selected`), filled in when Google left them out.
 */
function rowOf(result, fields = []) {
  const row = convert(result || {}, "");
  for (const field of fields) {
    const path = field.split(".");
    let node = row;
    for (const key of path.slice(0, -1)) {
      if (node[key] === undefined || node[key] === null) node[key] = {};
      node = node[key];
    }
    const last = path[path.length - 1];
    if (node[last] === undefined) node[last] = missing(field);
  }
  return row;
}

/** The value of a field in a row: `valueOf(row, "metrics.cost_micros")`. */
const valueOf = (row, field) => field.split(".").reduce((o, k) => (o === undefined || o === null ? undefined : o[k]), row);

module.exports = {
  FIELDS,
  METRICS,
  INT64,
  BOOLEAN,
  fieldsOf,
  quote,
  day,
  todayIn,
  shiftDay,
  lastDays,
  between,
  query,
  selected,
  rowOf,
  valueOf,
};
