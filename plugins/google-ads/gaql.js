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
  billing_setup: ["id", "status", "start_date_time", "end_date_time"],
  // Which conversion actions a campaign bids on (GA7.4).
  campaign_conversion_goal: ["resource_name", "campaign", "category", "origin", "biddable"],
  conversion_goal_campaign_config: ["resource_name", "campaign", "goal_config_level", "custom_conversion_goal"],
  custom_conversion_goal: ["id", "resource_name", "name", "status", "conversion_actions"],
  // The mirror (GA4): what each table keeps, the whole row as JSON besides.
  label: ["id", "resource_name", "name", "status"],
  conversion_action: [
    "id",
    "resource_name",
    "name",
    "type",
    "status",
    "category",
    "origin",
    "primary_for_goal",
    "include_in_conversions_metric",
    "counting_type",
    "click_through_lookback_window_days",
    "view_through_lookback_window_days",
    "owner_customer",
  ],
  campaign_budget: ["id", "resource_name", "name", "amount_micros", "delivery_method", "period", "explicitly_shared", "reference_count", "status"],
  bidding_strategy: [
    "id",
    "resource_name",
    "name",
    "type",
    "status",
    "campaign_count",
    "currency_code",
    "target_cpa.target_cpa_micros",
    "target_roas.target_roas",
    "maximize_conversions.target_cpa_micros",
    "maximize_conversion_value.target_roas",
  ],
  campaign: [
    "id",
    "resource_name",
    "name",
    "status",
    "serving_status",
    "primary_status",
    "primary_status_reasons",
    "advertising_channel_type",
    "advertising_channel_sub_type",
    "bidding_strategy_type",
    "bidding_strategy",
    "bidding_strategy_system_status",
    "campaign_budget",
    "target_cpa.target_cpa_micros",
    "target_roas.target_roas",
    "maximize_conversions.target_cpa_micros",
    "maximize_conversion_value.target_roas",
    "network_settings.target_google_search",
    "network_settings.target_search_network",
    "network_settings.target_content_network",
    "network_settings.target_partner_search_network",
    "network_settings.target_youtube",
    "start_date_time",
    "end_date_time",
    "final_url_suffix",
    "tracking_url_template",
    "labels",
  ],
  ad_group: [
    "id",
    "resource_name",
    "name",
    "status",
    "type",
    "campaign",
    "primary_status",
    "primary_status_reasons",
    "cpc_bid_micros",
    "target_cpa_micros",
    "target_roas",
    "labels",
  ],
  asset_group: [
    "id",
    "resource_name",
    "name",
    "campaign",
    "status",
    "primary_status",
    "primary_status_reasons",
    "ad_strength",
    "final_urls",
    "final_url_suffix",
    "path1",
    "path2",
  ],
  ad_group_ad: [
    "resource_name",
    "ad_group",
    "status",
    "primary_status",
    "primary_status_reasons",
    "ad_strength",
    "labels",
    "policy_summary.approval_status",
    "policy_summary.review_status",
    "policy_summary.policy_topic_entries",
    "ad.id",
    "ad.name",
    "ad.type",
    "ad.final_urls",
    "ad.final_url_suffix",
    "ad.tracking_url_template",
    "ad.added_by_google_ads",
    "ad.responsive_search_ad.headlines",
    "ad.responsive_search_ad.descriptions",
    "ad.responsive_search_ad.path1",
    "ad.responsive_search_ad.path2",
    "ad.responsive_display_ad.headlines",
    "ad.responsive_display_ad.long_headline",
    "ad.responsive_display_ad.descriptions",
    "ad.responsive_display_ad.business_name",
    "ad.responsive_display_ad.call_to_action_text",
    "ad.responsive_display_ad.marketing_images",
    "ad.responsive_display_ad.square_marketing_images",
    "ad.responsive_display_ad.logo_images",
    "ad.responsive_display_ad.square_logo_images",
    "ad.responsive_display_ad.youtube_videos",
  ],
  ad_group_criterion: [
    "resource_name",
    "criterion_id",
    "ad_group",
    "type",
    "status",
    "negative",
    "keyword.text",
    "keyword.match_type",
    "primary_status",
    "primary_status_reasons",
    "system_serving_status",
    "approval_status",
    "disapproval_reasons",
    "cpc_bid_micros",
    "effective_cpc_bid_micros",
    "quality_info.quality_score",
    "quality_info.creative_quality_score",
    "quality_info.post_click_quality_score",
    "quality_info.search_predicted_ctr",
    "position_estimates.first_page_cpc_micros",
    "position_estimates.top_of_page_cpc_micros",
    "final_urls",
    "labels",
  ],
  campaign_criterion: ["resource_name", "criterion_id", "campaign", "type", "status", "negative", "keyword.text", "keyword.match_type"],
  shared_set: ["id", "resource_name", "name", "type", "status", "member_count", "reference_count"],
  shared_criterion: ["resource_name", "criterion_id", "shared_set", "type", "keyword.text", "keyword.match_type"],
  campaign_shared_set: ["resource_name", "campaign", "shared_set", "status"],
  // The account's own exclusions (GA9.3): content it is never shown beside, and placements.
  customer_negative_criterion: ["id", "resource_name", "type", "content_label.type", "placement.url", "youtube_channel.channel_id", "placement_list.shared_set"],
  // Targeting searches (GA9.2): Google's audience segments and topics, and where an account's ads showed.
  user_interest: ["user_interest_id", "resource_name", "name", "taxonomy_type", "user_interest_parent", "launched_to_all"],
  topic_constant: ["id", "resource_name", "path", "topic_constant_parent"],
  group_placement_view: ["resource_name", "placement", "placement_type", "display_name", "target_url"],
  asset: [
    "id",
    "resource_name",
    "name",
    "type",
    "source",
    "final_urls",
    "text_asset.text",
    "image_asset.file_size",
    "image_asset.mime_type",
    "image_asset.full_size.url",
    "image_asset.full_size.width_pixels",
    "image_asset.full_size.height_pixels",
    "youtube_video_asset.youtube_video_id",
    "youtube_video_asset.youtube_video_title",
    "sitelink_asset.link_text",
    "sitelink_asset.description1",
    "sitelink_asset.description2",
    "callout_asset.callout_text",
    "structured_snippet_asset.header",
    "structured_snippet_asset.values",
    "policy_summary.approval_status",
    "policy_summary.review_status",
    "policy_summary.policy_topic_entries",
  ],
  customer_asset: ["resource_name", "asset", "field_type", "status", "source", "primary_status"],
  campaign_asset: ["resource_name", "campaign", "asset", "field_type", "status", "source", "primary_status"],
  ad_group_asset: ["resource_name", "ad_group", "asset", "field_type", "status", "source", "primary_status"],
  asset_group_asset: ["resource_name", "asset_group", "asset", "field_type", "status", "source", "primary_status"],
  ad_group_ad_asset_view: ["resource_name", "ad_group_ad", "asset", "field_type", "pinned_field", "source", "enabled", "performance_label"],
  recommendation: ["resource_name", "type", "campaign", "ad_group", "campaign_budget", "campaigns", "dismissed", "impact"],
  recommendation_subscription: ["resource_name", "type", "status", "create_date_time", "modify_date_time"],
  change_status: [
    "resource_name",
    "last_change_date_time",
    "resource_type",
    "resource_status",
    "campaign",
    "campaign_budget",
    "ad_group",
    "ad_group_ad",
    "ad_group_criterion",
    "campaign_criterion",
    "shared_set",
    "campaign_shared_set",
    "asset",
    "customer_asset",
    "campaign_asset",
    "ad_group_asset",
    "asset_group",
  ],
  change_event: [
    "resource_name",
    "change_date_time",
    "change_resource_type",
    "change_resource_name",
    "resource_change_operation",
    "client_type",
    "user_email",
    "changed_fields",
    "old_resource",
    "new_resource",
    "campaign",
    "ad_group",
  ],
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
const INT64 = new Set([
  "customer_client.level",
  "conversion_action.click_through_lookback_window_days",
  "conversion_action.view_through_lookback_window_days",
  "campaign_budget.reference_count",
  "bidding_strategy.campaign_count",
  "shared_set.member_count",
  "shared_set.reference_count",
  "asset.image_asset.file_size",
  "asset.image_asset.full_size.width_pixels",
  "asset.image_asset.full_size.height_pixels",
]);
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
  "campaign_conversion_goal.biddable",
  "campaign.network_settings.target_google_search",
  "campaign.network_settings.target_search_network",
  "campaign.network_settings.target_content_network",
  "campaign.network_settings.target_partner_search_network",
  "campaign.network_settings.target_youtube",
  "ad_group_ad.ad.added_by_google_ads",
  "campaign_criterion.negative",
  "ad_group_ad_asset_view.enabled",
  "recommendation.dismissed",
  "user_interest.launched_to_all",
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

const WALL = /^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?$/;

/** A wall-clock time as milliseconds, as if it were UTC (for arithmetic on wall clocks only). */
function wallMs(value) {
  const m = WALL.exec(String(value || ""));
  if (!m) throw new Error(`not a time like 2026-12-07 10:11:12: ${JSON.stringify(value)}`);
  return Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]);
}

const wallOf = (ms) => new Date(ms).toISOString().slice(0, 19).replace("T", " ");

/**
 * The time now on the account's clock, as Google writes a change's time: `2026-12-07 10:11:12`.
 * An unknown zone is an error.
 */
function nowIn(timeZone, now = Date.now()) {
  let parts;
  try {
    parts = new Intl.DateTimeFormat("en-US", {
      timeZone,
      hourCycle: "h23",
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    }).formatToParts(new Date(now));
  } catch {
    throw new Error(`the time zone ${JSON.stringify(timeZone)} is not one this server knows`);
  }
  const at = (type) => parts.find((p) => p.type === type).value;
  return `${at("year")}-${at("month")}-${at("day")} ${at("hour")}:${at("minute")}:${at("second")}`;
}

/** A wall-clock time moved by `ms`, on the same clock (a change of offset between is ignored). */
const shiftWall = (value, ms) => wallOf(wallMs(value) + ms);

/** A time on the account's clock (`2026-12-07 10:11:12.123456`) as an ISO time in UTC. */
function utcOf(value, timeZone) {
  const wall = wallMs(value);
  const offset = (t) => wallMs(nowIn(timeZone, t)) - Math.floor(t / 1000) * 1000;
  let t = wall - offset(wall);
  t = wall - offset(t);
  const fraction = /\.(\d{1,3})/.exec(String(value));
  return new Date(t + (fraction ? Number(fraction[1].padEnd(3, "0")) : 0)).toISOString();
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
  nowIn,
  shiftWall,
  utcOf,
  between,
  query,
  selected,
  rowOf,
  valueOf,
};
