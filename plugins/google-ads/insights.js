// **Results by day** (TODO-google-ads GA5): what each account's ads, campaigns, keywords and search
// terms cost and did, day by day, kept for longer than Google keeps it, by the service `insights`.
//
// - **Reports.** Five, each a search over a range of days (`REPORTS`): ads by network
//   (`ad_group_ad`) and Performance Max asset groups (`asset_group`, which have no ads) into
//   `ga_insights`; campaigns with their impression share into `ga_campaign_days`; keywords with the
//   quality score of the day (`keyword_view`) into `ga_keyword_days`; search terms by the keyword
//   they matched (`search_term_view`) into `ga_search_terms`. The conversion actions the settings
//   keep as columns are a second search of ads and asset groups, by `segments.conversion_action_name`
//   (Google does not give cost beside that segment), merged into the same rows.
// - **When.** Yesterday and today every hour (every three at Test or Explorer access, to spare its
//   operations); daily, the last `conversion_window_days` again, because Google adds a conversion
//   to the day of its click for as long as the action's window (30 days unless changed, 90 at most)
//   and so restates past days; and a new account's history backfilled a week at a time, newest
//   first, back `backfill_months` (Google keeps results by day for 37 months).
// - **A day read again replaces its rows.** A row is written by its key (the account, day and
//   Google's ids); rows of the range read that Google did not give again are deleted, since Google
//   leaves out what has nothing to report.
// - **Turns, and stopping.** As the mirror (`sync.js`): each pass gives each due account a few
//   searches; Google's quota leaves the read where it was. The backfill's progress is on the
//   account's row (`results_backfill_to`), so it goes on after a restart; a range half read is read
//   again, which changes nothing. A report Google refuses is noted on the row and the rest read.
//
// **Results next to spend** (GA12, `daily.js`) are built after each pass: the days whose rows of
// `ga_insights` were written are marked to be built again.
//
// The account is read only once the mirror has read it whole, so that rows are linked to its
// campaigns, ad groups, ads and keywords; the ids beside each link are kept whatever the mirror has.
// Days are the account's (decision 9) and money is in micros with the account's currency.

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");
const mirror = require("./mirror.js");
const { settingsOf } = require("./settings.js");
const daily = require("./daily.js");

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const iso = (ms) => new Date(ms).toISOString();

const RECENT_MS = HOUR_MS;
/** At Test or Explorer access (2,880 operations a day against real accounts), every three hours. */
const RECENT_SLOW_MS = 3 * HOUR_MS;
const WINDOW_MS = DAY_MS;
/** Days in a piece of the backfill. */
const PIECE_DAYS = 7;
const INTERVAL_MS = MINUTE_MS;
const SOON_MS = 2000;
const RETRY_MS = 15 * MINUTE_MS;
/** Searches in one turn of one account. */
const READS_PER_TURN = 4;
const ROWS = 1000;

const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));
const num = (v) => (v === undefined || v === null || v === "" || !Number.isFinite(Number(v)) ? 0 : Number(v));
/** A day as the database gives it back (a date, or text), as YYYY-MM-DD. */
const asDay = (v) => (v instanceof Date ? v.toISOString() : v ? String(v) : "").slice(0, 10) || null;
/** Google's word for a quality, or null where Google has none (left out, so filled with 0). */
const quality = (v) => (v && v !== "UNSPECIFIED" && v !== "UNKNOWN" && typeof v === "string" ? v : null);

const recentEvery = (settings) => (["test", "explorer"].includes(settings.access_level) ? RECENT_SLOW_MS : RECENT_MS);

//
// The reports
//

const MONEY = ["metrics.cost_micros", "metrics.impressions", "metrics.clicks", "metrics.conversions", "metrics.conversions_value"];
const AD_METRICS = [...MONEY, "metrics.interactions", "metrics.all_conversions", "metrics.all_conversions_value"];

/** The figures every report has. */
const figures = (m) => ({
  cost_micros: num(m.cost_micros),
  impressions: num(m.impressions),
  clicks: num(m.clicks),
  conversions: num(m.conversions),
  conversions_value: num(m.conversions_value),
});

/** An impression share group: null where Google gave none of the three (no impressions there to share). */
function shares(m, prefix, as) {
  const values = [`${prefix}_impression_share`, `${prefix}_budget_lost_impression_share`, `${prefix}_rank_lost_impression_share`].map((k) => num(m[k]));
  const none = values.every((v) => v === 0);
  return {
    [`${as}_impression_share`]: none ? null : values[0],
    [`${as}_budget_lost_impression_share`]: none ? null : values[1],
    [`${as}_rank_lost_impression_share`]: none ? null : values[2],
  };
}

/**
 * Each report: the resource it is read from, the fields, the table, and a row's columns (`row`,
 * with `links`: the mirror's rows it refers to, by resource name). `level` tells apart the two
 * reports that share `ga_insights`. `conversions` reports also have the conversion columns'
 * search.
 */
const REPORTS = {
  ads: {
    from: "ad_group_ad",
    table: "ga_insights",
    level: "ad",
    conversions: true,
    identity: ["ad_group_ad.resource_name", "ad_group_ad.ad.id", "ad_group.id", "ad_group.resource_name", "campaign.id", "campaign.resource_name", "segments.date", "segments.ad_network_type"],
    metrics: [...AD_METRICS, "metrics.video_trueview_views"],
    key: (r, cid) => `${cid}|${r.segments.date}|ad|${r.ad_group.id}~${r.ad_group_ad.ad.id}|${r.segments.ad_network_type}`,
    links: (r) => ({ campaign: r.campaign.resource_name, ad_group: r.ad_group.resource_name, ad: r.ad_group_ad.resource_name }),
    row: (r) => ({
      level: "ad",
      network: str(r.segments.ad_network_type),
      campaign_id: str(r.campaign.id),
      group_id: str(r.ad_group.id),
      ad_id: str(r.ad_group_ad.ad.id),
    }),
    measures: (m) => ({
      ...figures(m),
      interactions: num(m.interactions),
      all_conversions: num(m.all_conversions),
      all_conversions_value: num(m.all_conversions_value),
      video_views: num(m.video_trueview_views),
    }),
  },
  asset_groups: {
    from: "asset_group",
    table: "ga_insights",
    level: "asset_group",
    conversions: true,
    identity: ["asset_group.id", "asset_group.resource_name", "campaign.id", "campaign.resource_name", "segments.date"],
    metrics: AD_METRICS,
    key: (r, cid) => `${cid}|${r.segments.date}|asset_group|${r.asset_group.id}`,
    links: (r) => ({ campaign: r.campaign.resource_name, asset_group: r.asset_group.resource_name }),
    row: (r) => ({ level: "asset_group", network: null, campaign_id: str(r.campaign.id), group_id: str(r.asset_group.id), ad_id: null }),
    measures: (m) => ({ ...figures(m), interactions: num(m.interactions), all_conversions: num(m.all_conversions), all_conversions_value: num(m.all_conversions_value), video_views: 0 }),
  },
  campaigns: {
    from: "campaign",
    table: "ga_campaign_days",
    identity: ["campaign.id", "campaign.resource_name", "campaign.advertising_channel_type", "segments.date"],
    metrics: [
      ...MONEY,
      "metrics.search_impression_share",
      "metrics.search_budget_lost_impression_share",
      "metrics.search_rank_lost_impression_share",
      "metrics.content_impression_share",
      "metrics.content_budget_lost_impression_share",
      "metrics.content_rank_lost_impression_share",
    ],
    key: (r, cid) => `${cid}|${r.segments.date}|${r.campaign.id}`,
    links: (r) => ({ campaign: r.campaign.resource_name }),
    row: (r) => ({ campaign_id: str(r.campaign.id), channel_type: str(r.campaign.advertising_channel_type) }),
    measures: (m) => {
      const out = { ...figures(m), ...shares(m, "search", "search"), ...shares(m, "content", "display") };
      out.budget_limited = (out.search_budget_lost_impression_share || 0) > 0 || (out.display_budget_lost_impression_share || 0) > 0;
      return out;
    },
  },
  keywords: {
    from: "keyword_view",
    table: "ga_keyword_days",
    identity: [
      "ad_group_criterion.resource_name",
      "ad_group_criterion.criterion_id",
      "ad_group_criterion.keyword.text",
      "ad_group_criterion.keyword.match_type",
      "ad_group.id",
      "ad_group.resource_name",
      "campaign.id",
      "campaign.resource_name",
      "segments.date",
    ],
    metrics: [
      ...MONEY,
      "metrics.historical_quality_score",
      "metrics.historical_creative_quality_score",
      "metrics.historical_landing_page_quality_score",
      "metrics.historical_search_predicted_ctr",
    ],
    key: (r, cid) => `${cid}|${r.segments.date}|${r.ad_group.id}~${r.ad_group_criterion.criterion_id}`,
    links: (r) => ({ campaign: r.campaign.resource_name, ad_group: r.ad_group.resource_name, keyword: r.ad_group_criterion.resource_name }),
    row: (r) => ({
      keyword_id: str(r.ad_group_criterion.criterion_id),
      group_id: str(r.ad_group.id),
      campaign_id: str(r.campaign.id),
      text: str(r.ad_group_criterion.keyword && r.ad_group_criterion.keyword.text),
      match_type: str(r.ad_group_criterion.keyword && r.ad_group_criterion.keyword.match_type),
    }),
    measures: (m) => ({
      ...figures(m),
      quality_score: num(m.historical_quality_score) || null,
      ad_relevance: quality(m.historical_creative_quality_score),
      landing_page_experience: quality(m.historical_landing_page_quality_score),
      expected_ctr: quality(m.historical_search_predicted_ctr),
    }),
  },
  search_terms: {
    from: "search_term_view",
    table: "ga_search_terms",
    identity: [
      "search_term_view.search_term",
      "search_term_view.status",
      "ad_group.id",
      "ad_group.resource_name",
      "campaign.id",
      "campaign.resource_name",
      "segments.keyword.ad_group_criterion",
      "segments.keyword.info.text",
      "segments.keyword.info.match_type",
      "segments.date",
    ],
    metrics: MONEY,
    key: (r, cid) => `${cid}|${r.segments.date}|${r.ad_group.id}~${mirror.idOf(r.segments.keyword.ad_group_criterion) || ""}|${r.search_term_view.search_term}`,
    links: (r) => ({ campaign: r.campaign.resource_name, ad_group: r.ad_group.resource_name, keyword: r.segments.keyword.ad_group_criterion }),
    row: (r) => {
      const k = r.segments.keyword || {};
      const criterion = mirror.idOf(k.ad_group_criterion);
      return {
        search_term: str(r.search_term_view.search_term),
        status: str(r.search_term_view.status),
        campaign_id: str(r.campaign.id),
        group_id: str(r.ad_group.id),
        // The resource name ends <ad group id>~<criterion id>.
        keyword_id: criterion ? criterion.split("~").pop() : null,
        keyword_text: str(k.info && k.info.text),
        match_type: str(k.info && k.info.match_type),
      };
    },
    measures: figures,
  },
};

/** The reports in the order a range is read. */
const ORDER = ["ads", "asset_groups", "campaigns", "keywords", "search_terms"];

/** The mirror table each link is to. */
const LINKED = { campaign: "ga_campaigns", ad_group: "ga_ad_groups", ad: "ga_ads", asset_group: "ga_asset_groups", keyword: "ga_keywords" };

/** A report's query over a range of days. */
const reportQuery = (report, from, to) => gaql.query({ select: [...report.identity, ...report.metrics], from: report.from, between: { from, to } });

/** The conversion columns' query of a report: all conversions by action name, of the actions named. */
const conversionsQuery = (report, from, to, columns) =>
  gaql.query({
    select: [...report.identity, "segments.conversion_action_name", "metrics.all_conversions", "metrics.all_conversions_value"],
    from: report.from,
    where: [`segments.conversion_action_name IN (${columns.map((c) => gaql.quote(c.action)).join(", ")})`],
    between: { from, to },
  });

//
// Writing a range
//

/** The values of each row of a report, by key, with the conversion columns merged in. */
async function valuesOf(db, acct, report, rows, convRows, columns) {
  const links = {};
  for (const r of [...rows, ...convRows]) {
    for (const [column, name] of Object.entries(report.links(r))) if (name) (links[column] = links[column] || new Set()).add(name);
  }
  const found = {};
  for (const [column, names] of Object.entries(links)) found[column] = await mirror.byName(db, LINKED[column], [...names]);
  const linked = (r) => Object.fromEntries(Object.entries(report.links(r)).map(([column, name]) => [column, (name && (found[column].get(name) || {}).id) ?? null]));

  const zero = Object.fromEntries(columns.flatMap((c) => [[`conv_${c.key}`, 0], [`conv_${c.key}_value`, 0]]));
  const out = new Map();
  const base = (r, measures) => ({
    account: acct.id,
    client: acct.client ?? null,
    customer_id: acct.customer_id,
    platform: "google",
    day: gaql.day(r.segments.date),
    time_zone: str(acct.time_zone),
    currency: str(acct.currency),
    row_key: report.key(r, acct.customer_id),
    ...linked(r),
    ...report.row(r),
    ...measures,
    ...(report.conversions ? zero : {}),
  });
  for (const r of rows) {
    const v = base(r, report.measures(r.metrics || {}));
    out.set(v.row_key, v);
  }
  // Conversions of the named actions; a row with conversions and nothing else that day is made.
  const byAction = new Map(columns.map((c) => [c.action, c.key]));
  for (const r of convRows) {
    const key = byAction.get(r.segments.conversion_action_name);
    if (!key) continue;
    const k = report.key(r, acct.customer_id);
    if (!out.has(k)) out.set(k, base(r, report.measures({})));
    const v = out.get(k);
    v[`conv_${key}`] += num(r.metrics.all_conversions);
    v[`conv_${key}_value`] += num(r.metrics.all_conversions_value);
  }
  return [...out.values()];
}

const same = (row, v) => Object.keys(v).every((k) => (k === "day" ? asDay(row.day) === v.day : (row[k] ?? null) === v[k]));

/**
 * Write a report's rows for a range, then delete its rows of the range Google did not give again.
 * Answers `{ read, new, changed, removed }`.
 */
async function writeRange(db, acct, report, values, from, to, now) {
  const read_at = iso(now);
  const table = db[report.table];
  const counts = { read: values.length, new: 0, changed: 0, removed: 0 };
  const have = new Map();
  for (const part of mirror.chunks(values.map((v) => v.row_key))) {
    for (const row of await table.where({ row_key: { in: part } }).limit(ROWS).rows()) have.set(row.row_key, row);
  }
  const unchanged = [];
  // The days whose ads' rows changed, for results next to spend (GA12).
  const days = new Set();
  for (const v of values) {
    const row = have.get(v.row_key);
    if (!row) {
      await table.insert({ ...v, read_at });
      counts.new += 1;
      days.add(v.day);
    } else if (same(row, v)) {
      unchanged.push(row.id);
    } else {
      await table.where({ id: row.id }).update({ ...v, read_at });
      counts.changed += 1;
      days.add(v.day);
    }
  }
  for (const part of mirror.chunks(unchanged)) await table.where({ id: { in: part } }).update({ read_at });
  // What the range had that Google no longer gives: restated to nothing.
  const where = { account: acct.id, day: { gte: from, lte: to }, read_at: { lt: read_at } };
  if (report.level) where.level = report.level;
  for (;;) {
    const rows = await table.where(where).limit(ROWS).rows();
    if (!rows.length) break;
    await table.where({ id: { in: rows.map((r) => r.id) } }).delete();
    counts.removed += rows.length;
    for (const r of rows) days.add(asDay(r.day));
    if (rows.length < ROWS) break;
  }
  if (report.table === "ga_insights" && days.size) await daily.markDays(db, days);
  return counts;
}

/** Read one report over a range (one search, two with conversion columns) and write it. */
async function readReport(db, cfg, acct, name, from, to, columns, now) {
  const report = REPORTS[name];
  const opts = { login: acct.login_customer_id || null };
  const rows = await gads.searchStream(acct.customer_id, reportQuery(report, from, to), cfg, opts);
  const named = report.conversions ? columns : [];
  const convRows = named.length ? await gads.searchStream(acct.customer_id, conversionsQuery(report, from, to, named), cfg, opts) : [];
  return writeRange(db, acct, report, await valuesOf(db, acct, report, rows, convRows, named), from, to, now);
}

//
// What is due, and reads in turns
//

/** The earliest day the backfill goes to: `months` before today, with a day to spare. */
function floorOf(today, months) {
  const [y, m, d] = today.split("-").map(Number);
  const first = new Date(Date.UTC(y, m - 1 - months, 1));
  const last = new Date(Date.UTC(first.getUTCFullYear(), first.getUTCMonth() + 1, 0)).getUTCDate();
  first.setUTCDate(Math.min(d, last));
  return gaql.shiftDay(first.toISOString().slice(0, 10), 1);
}

/**
 * What is due for an account now: `{ what, from, to }` — `window` (the days late conversions may
 * still change, daily, and first), `recent` (yesterday and today), `backfill` (the week before the
 * earliest day read) — or null.
 */
function due(acct, settings, now) {
  const today = gaql.todayIn(acct.time_zone, now);
  const since = (at) => (at ? now - Date.parse(at) : Infinity);
  if (since(acct.results_window_at) >= WINDOW_MS) {
    return { what: "window", from: gaql.shiftDay(today, -(settings.conversion_window_days - 1)), to: today };
  }
  if (since(acct.results_recent_at) >= recentEvery(settings)) return { what: "recent", from: gaql.shiftDay(today, -1), to: today };
  const floor = floorOf(today, settings.backfill_months);
  const before = acct.results_backfill_to ? gaql.shiftDay(asDay(acct.results_backfill_to), -1) : null;
  if (settings.backfill_months > 0 && before && before >= floor) {
    const start = gaql.shiftDay(before, -(PIECE_DAYS - 1));
    return { what: "backfill", from: start < floor ? floor : start, to: before };
  }
  return null;
}

const newJob = (range, now) => ({ ...range, started: now, reads: [...ORDER], counts: { read: 0, new: 0, changed: 0, removed: 0 }, notes: [] });

/** A report Google refused: noted, and the rest read. */
const refused = (e) => e instanceof gads.GoogleAdsError;

/** One turn of a read: at most `limit` reports. Answers whether it is finished; a passing failure is thrown. */
async function turn(db, cfg, acct, job, columns, limit = READS_PER_TURN) {
  for (let n = 0; job.reads.length && n < limit; n++) {
    const name = job.reads[0];
    try {
      const c = await readReport(db, cfg, acct, name, job.from, job.to, columns, job.started);
      for (const k of Object.keys(job.counts)) job.counts[k] += c[k];
    } catch (e) {
      if (mirror.passing(e) || !refused(e)) throw e;
      job.notes.push(`${name.replace(/_/g, " ")} could not be read: ${e.message}`);
    }
    job.reads.shift();
  }
  return job.reads.length === 0;
}

/** The accounts whose results are read: those the mirror reads, once it has read them whole. */
async function accountsOf(db) {
  const conns = new Map();
  for (const c of await db.ga_connections.where({ enabled: true }).limit(ROWS).rows()) if (c.credentials) conns.set(c.id, c);
  const accounts = (await db.ga_accounts.where({ reachable: true }).limit(ROWS).rows()).filter(
    (a) => a.client !== null && !a.is_manager && a.status === "ENABLED" && a.time_zone && a.mirror_full_at && conns.has(a.connection),
  );
  return { conns, accounts };
}

/** The account's row once a read is done. */
function finished(acct, job) {
  const at = iso(job.started);
  const done = { results_problem: job.notes.join("; ") || null };
  if (job.what === "window") {
    done.results_window_at = at;
    done.results_recent_at = at;
    if (!acct.results_backfill_to || asDay(acct.results_backfill_to) > job.from) done.results_backfill_to = job.from;
  }
  if (job.what === "recent") done.results_recent_at = at;
  if (job.what === "backfill") done.results_backfill_to = job.from;
  return done;
}

/**
 * One pass: each account with a read due or unfinished gets a turn, those in the middle of one
 * first. Answers `{ more }`, whether a read is left unfinished.
 */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const stopped = context.stopped || (() => false);
  const { conns, accounts } = await accountsOf(db);
  const waiting = (a) => Math.min(...[a.results_recent_at, a.results_window_at].map((t) => (t ? Date.parse(t) : 0)));
  accounts.sort((a, b) => Number(context.jobs.has(b.id)) - Number(context.jobs.has(a.id)) || waiting(a) - waiting(b));

  let more = false;
  for (const acct of accounts) {
    if (stopped()) return { more: true };
    if ((context.waits.get(acct.id) || 0) > now) continue;
    let job = context.jobs.get(acct.id);
    if (!job) {
      const range = due(acct, settings, now);
      if (!range) continue;
      job = newJob(range, now);
      context.jobs.set(acct.id, job);
    }
    const cfg = gads.connection(settings, conns.get(acct.connection).credentials, context.extra);
    const name = acct.name ? `${acct.name} (${acct.customer_id})` : acct.customer_id;
    try {
      if (!(await turn(db, cfg, acct, job, settings.conversion_columns, context.reads_per_turn))) {
        more = true;
        continue;
      }
      await db.ga_accounts.where({ id: acct.id }).update(finished(acct, job));
      context.jobs.delete(acct.id);
      context.waits.delete(acct.id);
      // Another range may be due at once (the backfill's next piece).
      more = more || job.what !== "recent";
      const c = job.counts;
      if (job.what !== "recent" || c.new || c.removed) {
        context.log(`google-ads: ${name}: results ${job.from} to ${job.to} (${job.what}): ${c.read} read, ${c.new} new, ${c.changed} changed, ${c.removed} removed`);
      }
    } catch (e) {
      let problem;
      if (mirror.passing(e)) {
        context.waits.set(acct.id, Math.max(Number(e.retry_at) || 0, e.rate_limited ? 0 : now + RETRY_MS));
        problem = `waiting to go on: ${e.message}`;
      } else {
        context.jobs.delete(acct.id);
        context.waits.set(acct.id, now + RETRY_MS);
        problem = `could not read its results: ${(e && e.message) || e}`;
        if (!refused(e)) context.log.error(`google-ads: ${name}: ${problem}`);
      }
      if (problem !== acct.results_problem) await db.ga_accounts.where({ id: acct.id }).update({ results_problem: problem });
    }
  }
  return { more };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `quota`). */
async function start(ctx, extra) {
  let timer = null;
  let stopped = false;
  const context = { configuration: ctx.configuration, log: ctx.log, extra: extra || {}, jobs: new Map(), waits: new Map(), stopped: () => stopped };
  async function run() {
    timer = null;
    let more = false;
    try {
      more = (await sweep(ctx.db, context)).more;
    } catch (e) {
      ctx.log.error(`google-ads: results: ${(e && e.message) || e}`);
    }
    // Results next to spend (GA12), from what was read and Visits' results.
    try {
      if (!stopped) more = (await daily.sweep(ctx.db, context)).more || more;
    } catch (e) {
      ctx.log.error(`google-ads: results next to spend: ${(e && e.message) || e}`);
    }
    if (!stopped) timer = setTimeout(run, more ? SOON_MS : INTERVAL_MS);
  }
  timer = setTimeout(run, 0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { REPORTS, ORDER, RECENT_MS, RECENT_SLOW_MS, PIECE_DAYS, reportQuery, conversionsQuery, readReport, writeRange, floorOf, due, turn, sweep, start };
