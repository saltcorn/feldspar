// **The performance history** (TODO-meta-ads MA4): what each ad of every mirrored ad account cost
// and did, by day (`ma_insights`) and by week split by age and gender, placement and device
// (`ma_insights_breakdowns`), kept for longer than Meta keeps it. Read by the service `sync`, after
// the mirror (`sync.js`), from Meta's insights edge at the ad level.
//
// Per account, once its mirror has had a whole read, in this order of urgency:
//
// - **recent**, every hour: yesterday and today, in one read (`time_increment=1`);
// - **window**, daily: the last 28 days again, because Meta revises its figures within its
//   attribution window, and the breakdowns from the Monday before that, by week
//   (`time_increment=7` from a Monday). These are asynchronous report runs;
// - **backfill**, until the history reaches as far back as the settings say (37 months, the most
//   Meta keeps): pieces of four weeks, Monday to Sunday, going back from before the window, each the
//   days and the three breakdowns, as asynchronous report runs. How far it has got is on the
//   account (`insights_backfilled_to`), so after a restart it goes on from the piece it was in.
//
// **A day read again replaces its row**: rows are written by their key (ad and day; ad, week,
// breakdown and group), and when a read of a range is finished, the rows of that range it did not
// give are deleted, since Meta leaves out an ad and day with nothing to report. Every read asks for
// ads in every status, deleted and archived included, which Meta's insights leave out unless asked,
// so that their history is not taken for revised to nothing.
//
// Days are the ad account's (decision 6): Meta reports by day in the account's time zone, and
// "today" is today there. Money is as Meta gives it — spend and values as decimals in the
// currency's major unit, each row with its account's currency — and never added across currencies.
//
// Reads go in turns as the mirror's do: a turn is at most `PAGES_PER_TURN` pages or polls, and a
// report Meta has not finished is looked at again after `POLL_MS`, other accounts going meanwhile.

"use strict";

const graph = require("./graph.js");
const { settingsOf } = require("./settings.js");
const { BREAKDOWNS, EVENTS } = require("./tables.js");
const { STATUSES } = require("./sync.js");
const { stable, byMetaId } = require("./common.js");
const { markDays } = require("./daily.js");

const MINUTE_MS = 60 * 1000;
const DAY_MS = 24 * 60 * MINUTE_MS;
const iso = (ms) => new Date(ms).toISOString();

/** How often yesterday and today are read, and the days read again daily. */
const RECENT_MS = 60 * MINUTE_MS;
const WINDOW_DAYS = 28;
/** A piece of the backfill: four weeks, Monday to Sunday. */
const PIECE_DAYS = 28;
/** How soon a report run Meta has not finished is looked at again. */
const POLL_MS = 10 * 1000;
/** How often a report run Meta failed (or forgot) is asked for again before the read gives up. */
const RUN_TRIES = 3;
/** How long an account whose read failed (other than for the rate limit) is left alone. */
const RETRY_MS = 15 * MINUTE_MS;

const PAGES_PER_TURN = 20;
const PAGE = 500;
const ROWS = 1000;
/** Ads per lookup of a breakdown's existing rows: each has a row per group (up to about 25). */
const ADS_PER_LOOKUP = 30;

const FIELDS = [
  "account_id", "account_currency", "campaign_id", "adset_id", "ad_id", "date_start", "date_stop",
  "spend", "impressions", "reach", "frequency", "clicks", "inline_link_clicks", "ctr", "cpm",
  "actions", "action_values", "video_p50_watched_actions", "video_p100_watched_actions", "video_thruplay_watched_actions",
];

// Every status, as the mirror reads them: Meta's insights leave out deleted and archived ads
// unless asked for, and a re-read without them would delete their history.
const AD_STATUSES = STATUSES.ad;

//
// Days, in the ad account's time zone
//

const dayMs = (day) => Date.parse(`${day}T00:00:00Z`);
const addDays = (day, n) => iso(dayMs(day) + n * DAY_MS).slice(0, 10);

/** A date field's value as `YYYY-MM-DD`: the database may give a Date. */
const asDay = (value) => (value instanceof Date ? value.toISOString() : value ? String(value) : "").slice(0, 10) || null;

/** A timestamp field's value in milliseconds. */
const msOf = (value) => (value instanceof Date ? value.getTime() : value ? Date.parse(value) : NaN);

/** The day it is at `ms` in the time zone `tz` (an IANA name, as Meta's `timezone_name`); UTC
 * when the account has none, or one this runtime does not know. */
function today(tz, ms) {
  try {
    const parts = new Intl.DateTimeFormat("en-US", { timeZone: tz || "UTC", year: "numeric", month: "2-digit", day: "2-digit" }).formatToParts(new Date(ms));
    const part = (type) => parts.find((p) => p.type === type).value;
    return `${part("year")}-${part("month")}-${part("day")}`;
  } catch {
    return iso(ms).slice(0, 10);
  }
}

/** The Monday of the week `day` is in. */
const monday = (day) => addDays(day, -((new Date(dayMs(day)).getUTCDay() + 6) % 7));

/** `day` moved by `n` months, the day of the month kept where the month has it. */
function addMonths(day, n) {
  const [y, m, d] = day.split("-").map(Number);
  const first = new Date(Date.UTC(y, m - 1 + n, 1));
  const last = new Date(Date.UTC(first.getUTCFullYear(), first.getUTCMonth() + 1, 0)).getUTCDate();
  return iso(Date.UTC(first.getUTCFullYear(), first.getUTCMonth(), Math.min(d, last))).slice(0, 10);
}

/** The oldest day Meta still has results of, `months` back from `day`, with a day to spare. */
const oldestDay = (day, months) => addDays(addMonths(day, -months), 1);

//
// Meta's figures as columns (MA4.1)
//

const num = (v) => {
  const n = typeof v === "number" ? v : typeof v === "string" && v.trim() ? Number(v) : NaN;
  return Number.isFinite(n) ? n : null;
};
const int = (v) => {
  const n = num(v);
  return n === null ? null : Math.round(n);
};
const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));
/** Rounded, to keep the float noise of a division out of the table. */
const round = (n, places = 4) => (n === null ? null : Math.round(n * 10 ** places) / 10 ** places);

/** Meta's list of `{ action_type, value }` as a map of totals. */
function byType(list) {
  const out = new Map();
  for (const a of Array.isArray(list) ? list : []) {
    const value = num(a?.value);
    if (a?.action_type && value !== null) out.set(a.action_type, (out.get(a.action_type) || 0) + value);
  }
  return out;
}
const total = (list) => [...byType(list).values()].reduce((a, b) => a + b, 0);
/** The first of `types` Meta gave: one conversion has several names, and is counted once. */
const firstOf = (map, types) => {
  for (const t of types) if (map.has(t)) return map.get(t);
  return 0;
};

const FAMILY = Object.fromEntries(EVENTS.map((e) => [e.key, e.types]));
const BY_EVENT = Object.fromEntries(EVENTS.map((e) => [e.event, e.key]));

/** What a result is for an optimisation goal that is not a conversion on the dataset. */
const GOALS = {
  LINK_CLICKS: "link_click",
  LANDING_PAGE_VIEWS: "landing_page_view",
  REACH: "reach",
  IMPRESSIONS: "impressions",
  THRUPLAY: "thruplay",
  POST_ENGAGEMENT: "post_engagement",
  PAGE_LIKES: "like",
  LEAD_GENERATION: "lead",
  QUALITY_LEAD: "lead",
  CONVERSATIONS: "onsite_conversion.messaging_conversation_started_7d",
  APP_INSTALLS: "mobile_app_install",
};
/** Results counted per 1,000, as Ads Manager shows their cost. */
const PER_THOUSAND = new Set(["reach", "impressions"]);

const parsed = (v) => {
  if (typeof v !== "string") return v;
  try {
    return JSON.parse(v);
  } catch {
    return null;
  }
};

/**
 * What a result is for an ad set of the mirror (a row of `ma_adsets`): a conversion family of
 * `EVENTS`, an action type, or a metric (`reach`, `impressions`, `link_click`, `thruplay`). Null
 * when the ad set is not mirrored or its goal has no plain count. This is how Ads Manager counts
 * results for the goals it covers; for others, `actions` has what Meta counted.
 */
function goalOf(adset) {
  if (!adset) return null;
  const goal = adset.optimization_goal;
  if (goal === "OFFSITE_CONVERSIONS" || goal === "VALUE") {
    const promoted = parsed(adset.data)?.promoted_object || {};
    if (promoted.custom_conversion_id) return `offsite_conversion.custom.${promoted.custom_conversion_id}`;
    const event = adset.conversion_event;
    if (!event) return null;
    return BY_EVENT[event] || `offsite_conversion.fb_pixel_${String(event).toLowerCase()}`;
  }
  return GOALS[goal] || null;
}

/** One row of Meta's insights as the history's figures, its results counted as `result_type` says. */
function metrics(r, result_type) {
  const actions = byType(r.actions);
  const values = byType(r.action_values);
  const out = {
    spend: num(r.spend) ?? 0,
    impressions: int(r.impressions) ?? 0,
    reach: int(r.reach),
    frequency: num(r.frequency),
    clicks: int(r.clicks) ?? 0,
    link_clicks: int(r.inline_link_clicks) ?? 0,
    ctr: num(r.ctr),
    cpm: num(r.cpm),
  };
  for (const e of EVENTS) {
    out[e.count] = Math.round(firstOf(actions, e.types));
    out[e.value] = round(firstOf(values, e.types), 2);
  }
  out.video_3s_plays = Math.round(actions.get("video_view") || 0);
  out.video_p50 = Math.round(total(r.video_p50_watched_actions));
  out.video_p100 = Math.round(total(r.video_p100_watched_actions));
  out.thruplays = Math.round(total(r.video_thruplay_watched_actions));

  let results = null;
  if (result_type === "reach") results = out.reach;
  else if (result_type === "impressions") results = out.impressions;
  else if (result_type === "link_click") results = out.link_clicks;
  else if (result_type === "thruplay") results = out.thruplays;
  else if (result_type && FAMILY[result_type]) results = firstOf(actions, FAMILY[result_type]);
  else if (result_type) results = actions.get(result_type) || 0;
  out.result_type = result_type;
  out.results = results;
  out.cost_per_result = results ? round((out.spend / results) * (PER_THOUSAND.has(result_type) ? 1000 : 1)) : null;
  out.actions = r.actions ?? null;
  out.action_values = r.action_values ?? null;
  return out;
}

//
// Writing what was read
//

/** Where a read writes: the table, the period column, and a row's key within a period. */
function targetOf(read) {
  if (!read.breakdown) return { table: "ma_insights", period: "day", key: (v) => `${v.ad_meta_id}` };
  return { table: "ma_insights_breakdowns", period: "week", key: (v) => `${v.ad_meta_id}|${v.segment}` };
}

/** A breakdown's columns of one row: its group's values, and those together as its `segment`. */
function groupOf(breakdown, r) {
  const keys = BREAKDOWNS[breakdown];
  const columns = { age: null, gender: null, publisher_platform: null, platform_position: null, device: null };
  for (const k of keys) columns[k === "impression_device" ? "device" : k] = str(r[k]);
  return { breakdown, segment: keys.map((k) => str(r[k]) ?? "unknown").join("/"), ...columns };
}

/**
 * Write one page of Meta's insights: each row inserted, or its existing row (same key) updated
 * when a figure changed, or else only stamped as read.
 */
async function writePage(db, acct, read, rows, job, now) {
  const read_at = iso(now);
  const { table, period, key } = targetOf(read);
  rows = rows.filter((r) => r && r.ad_id && r.date_start);
  if (!rows.length) return;
  const ads = await byMetaId(db, "ma_ads", rows.map((r) => r.ad_id));
  const adsets = await byMetaId(db, "ma_adsets", rows.map((r) => r.adset_id));
  const campaigns = await byMetaId(db, "ma_campaigns", rows.map((r) => r.campaign_id));

  const values = rows.map((r) => {
    const adset = adsets.get(String(r.adset_id));
    return {
      account: acct.id,
      campaign: campaigns.get(String(r.campaign_id))?.id ?? null,
      adset: adset?.id ?? null,
      ad: ads.get(String(r.ad_id))?.id ?? null,
      campaign_meta_id: str(r.campaign_id),
      adset_meta_id: str(r.adset_id),
      ad_meta_id: String(r.ad_id),
      [period]: String(r.date_start).slice(0, 10),
      ...(read.breakdown ? groupOf(read.breakdown, r) : {}),
      timezone: str(acct.timezone),
      currency: str(r.account_currency) || str(acct.currency),
      ...metrics(r, goalOf(adset)),
    };
  });

  // The rows there are of these keys, a period at a time.
  const have = new Map();
  const periods = new Map();
  for (const v of values) {
    if (!periods.has(v[period])) periods.set(v[period], new Set());
    periods.get(v[period]).add(v.ad_meta_id);
  }
  const chunk = read.breakdown ? ADS_PER_LOOKUP : ROWS;
  for (const [p, idSet] of periods) {
    const ids = [...idSet];
    for (let i = 0; i < ids.length; i += chunk) {
      const where = { [period]: p, ad_meta_id: { in: ids.slice(i, i + chunk) } };
      if (read.breakdown) where.breakdown = read.breakdown;
      for (const row of await db[table].where(where).limit(ROWS).rows()) have.set(`${asDay(row[period])}|${key(row)}`, row);
    }
  }

  const unchanged = [];
  // The days whose figures changed, for the results next to spend (MA8) to build again.
  const changedDays = new Set();
  for (const v of values) {
    const row = have.get(`${v[period]}|${key(v)}`);
    if (!row) {
      await db[table].insert({ ...v, read_at });
      job.counts.new += 1;
      changedDays.add(v[period]);
      continue;
    }
    const same = Object.keys(v).every((k) => k === period || (typeof v[k] === "object" && v[k] !== null ? stable(parsed(row[k])) === stable(v[k]) : (row[k] ?? null) === v[k]));
    if (same) unchanged.push(row.id);
    else {
      await db[table].where({ id: row.id }).update({ ...v, read_at });
      job.counts.changed += 1;
      changedDays.add(v[period]);
    }
  }
  if (!read.breakdown && changedDays.size) await markDays(db, changedDays);
  for (let i = 0; i < unchanged.length; i += ROWS) await db[table].where({ id: { in: unchanged.slice(i, i + ROWS) } }).update({ read_at });
  job.counts.read += values.length;
}

/** After a read of a range: its rows that the read did not give are no more (revised to nothing). */
async function forget(db, acct, read, job) {
  const { table, period } = targetOf(read);
  const where = { account: acct.id, [period]: { gte: read.from, lte: read.to }, read_at: { lt: iso(job.started) } };
  if (read.breakdown) where.breakdown = read.breakdown;
  for (;;) {
    const rows = await db[table].where(where).limit(ROWS).rows();
    if (!rows.length) return;
    await db[table].where({ id: { in: rows.map((r) => r.id) } }).delete();
    job.counts.removed += rows.length;
    if (!read.breakdown) await markDays(db, rows.map((r) => asDay(r.day)));
    if (rows.length < ROWS) return;
  }
}

//
// A read of one account, in turns
//

/** The parameters of an insights read of a range: every ad, by day or (a breakdown) by week. */
function paramsOf(read) {
  const params = {
    level: "ad",
    time_range: { since: read.from, until: read.to },
    time_increment: read.breakdown ? 7 : 1,
    fields: FIELDS,
    filtering: [{ field: "ad.effective_status", operator: "IN", value: AD_STATUSES }],
    // Each ad set's own attribution setting, as Ads Manager counts.
    use_unified_attribution_setting: true,
  };
  if (read.breakdown) params.breakdowns = BREAKDOWNS[read.breakdown];
  return params;
}

const dailyRead = (from, to, async) => ({ breakdown: null, from, to, async });
const withBreakdowns = (from, to) => Object.keys(BREAKDOWNS).map((breakdown) => ({ breakdown, from, to, async: true }));

/** The next piece of the backfill of `acct`, `{ from, to }`, or null when the history is complete. */
function backfillPiece(acct, now, months) {
  if (!months) return null;
  const t = today(acct.timezone, now);
  const oldest = oldestDay(t, months);
  const done = asDay(acct.insights_backfilled_to);
  // The first piece ends before the weeks the window reads again.
  const to = done ? addDays(done, -1) : addDays(monday(addDays(t, -WINDOW_DAYS)), -1);
  if (to < oldest) return null;
  const from = addDays(to, -(PIECE_DAYS - 1));
  return { from: from < oldest ? oldest : from, to };
}

/** What is due for an account now: "recent", "window", "backfill", or null. Once its mirror has
 * had a whole read, so that the ads and ad sets the results are about are there. */
function due(acct, now, months) {
  if (!acct.mirror_full_at) return null;
  const since = (t) => {
    const ms = msOf(t);
    return Number.isFinite(ms) ? now - ms : Infinity;
  };
  if (since(acct.insights_recent_at) >= RECENT_MS) return "recent";
  if (since(acct.insights_window_at) >= DAY_MS) return "window";
  if (backfillPiece(acct, now, months)) return "backfill";
  return null;
}

/** A new read of one account. */
function newJob(acct, what, now, months) {
  const t = today(acct.timezone, now);
  const job = { what, started: now, counts: { read: 0, new: 0, changed: 0, removed: 0 }, polling: false };
  if (what === "recent") {
    Object.assign(job, { from: addDays(t, -1), to: t, reads: [dailyRead(addDays(t, -1), t, false)] });
  } else if (what === "window") {
    const from = addDays(t, -(WINDOW_DAYS - 1));
    Object.assign(job, { from, to: t, reads: [dailyRead(from, t, true), ...withBreakdowns(monday(addDays(t, -WINDOW_DAYS)), t)] });
  } else {
    const { from, to } = backfillPiece(acct, now, months);
    Object.assign(job, { from, to, reads: [dailyRead(from, to, true), ...withBreakdowns(from, to)] });
  }
  for (const read of job.reads) Object.assign(read, { run: null, ready: false, next: null, tries: 0 });
  return job;
}

/** A report run to ask for again; after `RUN_TRIES`, the read gives up. */
function again(read, why) {
  read.tries += 1;
  read.run = null;
  read.ready = false;
  read.next = null;
  if (read.tries >= RUN_TRIES) throw new Error(`${why} (${read.tries} times)`);
}

/**
 * One turn of a read: at most `limit` pages or looks at a report run. Answers whether the read is
 * finished; `job.polling` says it stopped to wait for Meta to finish a report. A failure is thrown
 * with the read left where it was.
 */
async function turn(db, cfg, acct, job, now, limit = PAGES_PER_TURN) {
  const account = acct.meta_id;
  for (let steps = 0; job.reads.length && steps < limit; steps++) {
    const read = job.reads[0];
    if (read.async && !read.ready) {
      if (!read.run) {
        const answer = await graph.startInsightsReport(`act_${account}`, paramsOf(read), cfg);
        if (!answer?.report_run_id) throw new Error("Meta did not start the report");
        read.run = String(answer.report_run_id);
      }
      let run;
      try {
        run = await graph.graphFetch(`/${read.run}`, { query: { fields: "id,async_status,async_percent_completion" }, account }, cfg);
      } catch (e) {
        // Meta keeps a report run for a while only.
        if (e instanceof graph.MetaError && +e.code === 100) {
          again(read, "Meta no longer had its report");
          continue;
        }
        throw e;
      }
      const status = run?.async_status;
      if (status === "Job Completed") read.ready = true;
      else if (status === "Job Failed" || status === "Job Skipped") again(read, `Meta's report of ${read.from} to ${read.to} ${status === "Job Failed" ? "failed" : "was skipped"}`);
      else {
        job.polling = true;
        return false;
      }
      continue;
    }
    const json = read.next
      ? await graph.graphFetch(read.next, { account }, cfg)
      : read.async
        ? await graph.graphFetch(`/${read.run}/insights`, { query: { limit: PAGE }, account }, cfg)
        : await graph.graphFetch(`/act_${account}/insights`, { query: { ...paramsOf(read), limit: PAGE }, account }, cfg);
    await writePage(db, acct, read, Array.isArray(json?.data) ? json.data : [], job, now);
    if (json?.paging?.next) read.next = json.paging.next;
    else {
      await forget(db, acct, read, job);
      job.reads.shift();
    }
  }
  return job.reads.length === 0;
}

/** A failure that passes: Meta's rate limit, or no answer. The read goes on from where it stopped. */
const passing = (e) => !!(e?.rate || e?.rate_limited || e?.transient || e?.unanswered);

/**
 * One pass: each mirrored account with a read due or unfinished gets one turn, those in the middle
 * of a read first. Answers `{ more }`: whether the next pass should come soon (a read is unfinished,
 * or another is due at once). `context.insights` keeps each account's read and how long it is left
 * alone between passes; `pages_per_turn` is for tests.
 */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const state = context.insights || (context.insights = { jobs: new Map(), waits: new Map() });
  const stopped = context.stopped || (() => false);
  const conns = new Map();
  for (const c of await db.ma_connections.where({ enabled: true }).limit(ROWS).rows()) if (c.token) conns.set(c.id, c);
  const accounts = (await db.ma_accounts.where({ reachable: true }).limit(ROWS).rows()).filter((a) => a.client !== null && conns.has(a.connection) && a.mirror_full_at);
  const waiting = (a) => msOf(a.insights_recent_at) || 0;
  accounts.sort((a, b) => (state.jobs.has(b.id) ? 1 : 0) - (state.jobs.has(a.id) ? 1 : 0) || waiting(a) - waiting(b));

  let more = false;
  for (const acct of accounts) {
    if (stopped()) return { more: true };
    let job = state.jobs.get(acct.id);
    if ((state.waits.get(acct.id) || 0) > now) {
      if (job?.polling) more = true;
      continue;
    }
    if (!job) {
      const what = due(acct, now, settings.backfill_months);
      if (!what) continue;
      job = newJob(acct, what, now, settings.backfill_months);
      state.jobs.set(acct.id, job);
    }
    job.polling = false;
    const cfg = graph.connection(settings, conns.get(acct.connection).token, context.extra);
    const name = acct.name || `act_${acct.meta_id}`;
    try {
      if (!(await turn(db, cfg, acct, job, now, context.pages_per_turn))) {
        if (job.polling) state.waits.set(acct.id, now + POLL_MS);
        more = true;
        continue;
      }
      const done = { insights_problem: null };
      if (job.what === "recent") done.insights_recent_at = iso(job.started);
      if (job.what === "window") done.insights_recent_at = done.insights_window_at = iso(job.started);
      if (job.what === "backfill") done.insights_backfilled_to = job.from;
      await db.ma_accounts.where({ id: acct.id }).update(done);
      state.jobs.delete(acct.id);
      state.waits.delete(acct.id);
      const c = job.counts;
      if (job.what !== "recent" || c.new || c.changed || c.removed) {
        context.log(`meta-ads: ${name}: results ${job.what} ${job.from} to ${job.to}: ${c.read} read, ${c.new} new, ${c.changed} changed, ${c.removed} removed`);
      }
      // A new account has its window and its backfill to read next.
      if (due({ ...acct, ...done }, now, settings.backfill_months)) more = true;
    } catch (e) {
      let problem;
      if (passing(e)) {
        state.waits.set(acct.id, Math.max(Number(e.retry_at) || 0, e.rate_limited ? 0 : now + RETRY_MS));
        problem = `waiting to go on: ${e.message}`;
      } else {
        state.jobs.delete(acct.id);
        state.waits.set(acct.id, now + RETRY_MS);
        problem = `could not read its results: ${(e && e.message) || e}`;
        if (!(e instanceof graph.MetaError)) context.log.error(`meta-ads: ${name}: ${problem}`);
      }
      if (problem !== acct.insights_problem) await db.ma_accounts.where({ id: acct.id }).update({ insights_problem: problem });
    }
  }
  return { more };
}

module.exports = {
  FIELDS,
  AD_STATUSES,
  RECENT_MS,
  WINDOW_DAYS,
  PIECE_DAYS,
  POLL_MS,
  today,
  monday,
  addDays,
  addMonths,
  oldestDay,
  goalOf,
  metrics,
  backfillPiece,
  due,
  writePage,
  sweep,
};
