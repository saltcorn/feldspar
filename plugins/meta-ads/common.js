// **Meta's values as rows** (TODO-meta-ads MA1.6): the parts of v1's `common.js` the mirror (MA3)
// and the performance history (MA4) need — the query for one kind of object or for insights,
// nested objects flattened, and Meta's strings turned into numbers and dates.
//
// v1's table provider half (column types guessed from a sample, filtering, sorting and paging rows
// in memory, pushing a filter down to a narrower endpoint) is not carried over: this module keeps
// Meta's objects in tables of its own, which the database filters.

"use strict";

const { DEFAULT_FIELDS, NUMERIC_INSIGHTS_FIELDS, insightsFields } = require("./graph.js");

const splitList = (s) =>
  typeof s === "string"
    ? s
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean)
    : Array.isArray(s)
      ? s
      : [];

const parseJSONish = (s) => {
  if (!s) return undefined;
  if (typeof s !== "string") return s;
  try {
    return JSON.parse(s);
  } catch {
    throw new Error(`Meta: not valid JSON: ${s}`);
  }
};

/** Which fields the API will be asked for: those given, or the kind's defaults. */
const fieldsFor = (kind, config) => {
  const chosen = splitList(config?.fields);
  if (chosen.length) return chosen;
  if (kind === "insights") return insightsFields(config?.level);
  return DEFAULT_FIELDS[kind] || ["id", "name"];
};

/**
 * Graph API query parameters for one kind of object (`campaign`, `adset`, `ad`, …) or for
 * `insights`: fields, a limit, statuses (as the JSON list Meta wants), and for insights the level,
 * the period (a range beats a preset), the day-by-day increment and the breakdowns.
 */
const buildQuery = (kind, config = {}) => {
  const query = { fields: fieldsFor(kind, config) };
  if (config.limit) query.limit = config.limit;

  if (kind === "insights") {
    if (config.level) query.level = config.level;
    if (config.since && config.until) query.time_range = { since: config.since, until: config.until };
    else if (config.date_preset) query.date_preset = config.date_preset;
    if (config.time_increment) query.time_increment = config.time_increment;
    const breakdowns = splitList(config.breakdowns);
    if (breakdowns.length) query.breakdowns = breakdowns;
    const actionBreakdowns = splitList(config.action_breakdowns);
    if (actionBreakdowns.length) query.action_breakdowns = actionBreakdowns;
    if (config.use_account_attribution_setting) query.use_account_attribution_setting = true;
  } else {
    const statuses = splitList(config.effective_status);
    // Meta expects this one as a JSON array, not a comma separated list
    if (statuses.length) query.effective_status = JSON.stringify(statuses);
  }
  if (config.filtering) query.filtering = parseJSONish(config.filtering);
  if (config.extra_params) Object.assign(query, parseJSONish(config.extra_params) || {});
  return query;
};

/**
 * Graph API rows nest sub-objects (creative, targeting). Flatten the shallow
 * ones into creative_id, creative_name and so on; leave arrays and deeper
 * objects as JSON.
 */
const flattenRow = (row, prefix = "", out = {}, depth = 0) => {
  Object.entries(row || {}).forEach(([k, v]) => {
    const key = prefix ? `${prefix}_${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v) && depth < 2) flattenRow(v, key, out, depth + 1);
    else out[key] = v;
  });
  return out;
};

const INTEGER_FIELDS = new Set(["impressions", "reach", "clicks", "unique_clicks", "inline_link_clicks", "account_status", "disable_reason", "timezone_id"]);

// Budgets and spend come back as strings in the account's minor currency unit
const MONEY_FIELD_RE =
  /(^|_)(daily_budget|lifetime_budget|budget_remaining|bid_amount|amount_spent|balance|spend_cap|min_daily_budget)$/;

/** The type a field of Meta's is kept as: money in minor units and counts as integers, metrics
 * as floats. `null` for a field this does not know. */
const fieldType = (name) => {
  if (INTEGER_FIELDS.has(name) || MONEY_FIELD_RE.test(name)) return "Integer";
  if (NUMERIC_INSIGHTS_FIELDS.has(name)) return "Float";
  return null;
};

const coerceValue = (value, type) => {
  if (value === null || typeof value === "undefined") return null;
  switch (type) {
    case "Integer": {
      const n = parseInt(value, 10);
      return Number.isNaN(n) ? null : n;
    }
    case "Float": {
      const n = parseFloat(value);
      return Number.isNaN(n) ? null : n;
    }
    case "Bool":
      return typeof value === "boolean" ? value : ["true", "1", "yes"].includes(`${value}`.toLowerCase());
    case "Date": {
      const d = value instanceof Date ? value : new Date(value);
      return isNaN(d.getTime()) ? null : d;
    }
    case "JSON":
      return value;
    case "String":
      return typeof value === "object" ? JSON.stringify(value) : `${value}`;
    default:
      return value;
  }
};

/** JSON with every object's keys in order: the database may give a JSON column back reordered. */
const stable = (v) =>
  JSON.stringify(v ?? null, (_k, x) =>
    x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, x[k]])) : x,
  );

/** The rows of the module's `table` with these Meta ids (`meta_id`), by Meta id, a thousand to a read. */
async function byMetaId(db, table, ids) {
  const out = new Map();
  const unique = [...new Set(ids.filter(Boolean).map(String))];
  for (let i = 0; i < unique.length; i += 1000) {
    for (const r of await db[table].where({ meta_id: { in: unique.slice(i, i + 1000) } }).rows()) out.set(r.meta_id, r);
  }
  return out;
}

module.exports = { splitList, parseJSONish, fieldsFor, buildQuery, flattenRow, fieldType, coerceValue, MONEY_FIELD_RE, stable, byMetaId };
