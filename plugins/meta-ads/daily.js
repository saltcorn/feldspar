// **Results next to spend** (TODO-meta-ads MA8): what each ad cost, beside what its visitors did on
// the landing pages, in plain tables the Analytics UI's datasets and the client portal read without
// joins. Written by the service `sync`, after each pass of the mirror and the history.
//
// - `ma_daily` (MA8.1): one row per ad and day, with its client, ad account, campaign and ad set
//   (ids and names), Meta's figures from `ma_insights` (spend, impressions, clicks, and Meta's own
//   count of the conversions: purchases, leads and registrations, with their value), and Visits'
//   from the Marketing module's `mk_results` (read through `reads`, decision 5): visits, visitors,
//   conversions and revenue. They are joined on the ad id and the day as each gives it: Meta's day
//   is the ad account's, Visits' is UTC (decision 6). Only Visits' rows of the platform `meta` with
//   an ad id count; a small group Visits merged into "other" names no ad, and is left out.
//   Revenue is in the ad's currency (`currency`); a sale in another currency is in
//   `revenue_other`, by currency, never added to it. An ad Visits names that the mirror does not
//   have still gets a row (`in_mirror` off), with what Visits says of its campaign and ad set.
// - `ma_periods` (MA8.2): the same added up by week (from Monday) and calendar month, for each
//   client, campaign, ad set and ad, with the cost per conversion and the return on ad spend by
//   Visits' count and by Meta's side by side. A row per currency: nothing is added across them.
// - `ma_landing_pages` (MA8.3): for each ad Meta still has (not archived or deleted), where it
//   sends people, the brief that page is of (found through the launch that made the ad, the ad ids
//   on the brief, or the brief's live address), and the brief's status on its property; with a
//   problem when an ad runs to a page that is not published, retired, refused or past its last day.
//
// **Which days are built.** A day of `ma_daily` is built again when its figures change, and only
// then. `ma_daily_days` keeps per day whether it is to be built (`dirty`) and whether its week and
// month are to be added up again (`periods_dirty`):
// - the history (`insights.js`) marks the days whose rows it inserts, changes or deletes;
// - Visits' results are read by their row ids: the Marketing module replaces a day's results by
//   deleting them and inserting new rows, so a row with an id above the highest read
//   (`results_seen`) marks its day. A day whose results were only deleted is found by counting
//   them, daily;
// - hourly, the days of rows for an ad the mirror did not have, once it has it, and the days of an
//   account whose client changed;
// - the first time, every day of the history.
// Days are built newest first, a few at a time, so a long history does not hold up today's.

"use strict";

const { settingsOf } = require("./settings.js");
const { EVENTS } = require("./tables.js");
const { stable, byMetaId } = require("./common.js");

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const ROWS = 1000;

/** At most this many days built, periods added up and pages of results read in one pass. */
const DAYS_PER_TURN = 20;
const PERIODS_PER_TURN = 20;
const RESULT_PAGES_PER_TURN = 20;

/** How often the rows of ads the mirror did not have, the accounts' clients and the landing pages
 * are looked at again, and how often Visits' days are counted. */
const RECHECK_MS = HOUR_MS;
const COUNT_MS = DAY_MS;

/** Meta's own count of conversions: the events that are one (an add to cart is not). */
const CONVERSIONS = EVENTS.filter((e) => ["purchase", "lead", "complete_registration"].includes(e.key));

/** The levels `ma_periods` adds up at, and the ad statuses whose landing pages are followed. */
const LEVELS = ["client", "campaign", "adset", "ad"];
const GONE = new Set(["ARCHIVED", "DELETED"]);
/** A brief's status that is a problem for an ad that runs, and what is said of it. */
const NOT_LIVE = {
  retired: "is retired",
  refused: "was refused on its property",
  received: "is not published yet",
  building: "is not published yet",
  ready: "is not published yet",
};

const iso = (ms) => new Date(ms).toISOString();
const dayMs = (day) => Date.parse(`${day}T00:00:00Z`);
const addDays = (day, n) => iso(dayMs(day) + n * DAY_MS).slice(0, 10);
/** A date as the database gives it (a `Date` or text), as `2027-03-10`. */
const asDay = (value) => (value instanceof Date ? value.toISOString() : value ? String(value) : "").slice(0, 10) || null;
const monday = (day) => addDays(day, -((new Date(dayMs(day)).getUTCDay() + 6) % 7));
const monthOf = (day) => `${day.slice(0, 7)}-01`;
function monthEnd(day) {
  const d = new Date(dayMs(monthOf(day)));
  d.setUTCMonth(d.getUTCMonth() + 1);
  return addDays(d.toISOString().slice(0, 10), -1);
}
const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));
const num = (v) => (v === undefined || v === null || v === "" || !Number.isFinite(Number(v)) ? 0 : Number(v));
const round = (n, places) => (n === null || n === undefined ? null : Math.round(n * 10 ** places) / 10 ** places);
const upper = (v) => (str(v) ? String(v).trim().toUpperCase() : null);
const json = (v) => {
  if (typeof v !== "string") return v ?? null;
  try {
    return JSON.parse(v);
  } catch {
    return null;
  }
};

/** Every row of `table` that matches `where`, a page at a time. */
async function allRows(table, where = {}) {
  const out = [];
  let last = 0;
  for (;;) {
    const rows = await table.where({ ...where, id: { gt: last } }).orderBy("id").limit(ROWS).rows();
    out.push(...rows);
    if (rows.length < ROWS) return out;
    last = rows[rows.length - 1].id;
  }
}

/** Each of `ids` that is a number, in chunks `in` takes. */
async function byIds(table, ids) {
  const out = new Map();
  const unique = [...new Set(ids.filter((v) => v !== null && v !== undefined))];
  for (let i = 0; i < unique.length; i += ROWS) {
    for (const r of await table.where({ id: { in: unique.slice(i, i + ROWS) } }).limit(ROWS).rows()) out.set(r.id, r);
  }
  return out;
}

/** Upsert `values` (by `keyOf`) over `have`, deleting what `have` has that `values` does not. */
async function replace(table, have, values, keyOf) {
  const old = new Map(have.map((r) => [keyOf(r), r]));
  for (const v of values) {
    const row = old.get(keyOf(v));
    old.delete(keyOf(v));
    if (!row) await table.insert(v);
    else if (!sameRow(row, v)) await table.where({ id: row.id }).update(v);
  }
  const gone = [...old.values()].map((r) => r.id);
  for (let i = 0; i < gone.length; i += ROWS) await table.where({ id: { in: gone.slice(i, i + ROWS) } }).delete();
}

/** Whether a row already says what `values` would write (the times it was written apart). */
function sameRow(row, values) {
  return Object.entries(values).every(([k, v]) => {
    if (k === "built_at" || k === "checked_at") return true;
    const had = row[k] ?? null;
    if (v && typeof v === "object") return stable(json(had)) === stable(v);
    if (typeof v === "number" || typeof had === "number") return had !== null && v !== null && Number(had) === v;
    if (had instanceof Date || /^\d{4}-\d\d-\d\d$/.test(String(v ?? ""))) return asDay(had) === v;
    return had === v;
  });
}

//
// Which days are to be built
//

/**
 * Mark days to be built again. `days` is a list of days, or a `Map` of day to the highest id of
 * Visits' results read of it.
 */
async function markDays(db, days) {
  const seen = days instanceof Map ? days : new Map([...days].map((d) => [d, null]));
  for (const [raw, resultId] of seen) {
    const day = asDay(raw);
    if (!day) continue;
    const row = await db.ma_daily_days.where({ day }).first();
    if (!row) await db.ma_daily_days.insert({ day, dirty: true, periods_dirty: false, results_seen: resultId });
    else {
      const results_seen = resultId === null ? row.results_seen : Math.max(Number(row.results_seen) || 0, resultId);
      if (!row.dirty || results_seen !== row.results_seen) await db.ma_daily_days.where({ id: row.id }).update({ dirty: true, results_seen });
    }
  }
}

/** The first time: every day of the history is to be built. */
async function seed(db) {
  if (await db.ma_daily_days.first()) return;
  const first = await db.ma_insights.orderBy("day").first();
  const last = await db.ma_insights.orderBy("day", "desc").first();
  if (!first || !last) return;
  const days = [];
  for (let d = asDay(first.day); d <= asDay(last.day); d = addDays(d, 1)) days.push(d);
  await markDays(db, days);
}

/** Visits' results the module has not read yet mark their days. Answers whether there are more. */
async function readNewResults(db, results) {
  const top = await db.ma_daily_days.where({ results_seen: { gt: 0 } }).orderBy("results_seen", "desc").first();
  let last = Number(top?.results_seen) || 0;
  for (let pages = 0; pages < RESULT_PAGES_PER_TURN; pages++) {
    const rows = await results.where({ id: { gt: last } }).orderBy("id").limit(ROWS).rows();
    if (!rows.length) return false;
    const days = new Map();
    for (const r of rows) {
      const day = asDay(r.day);
      if (day) days.set(day, Math.max(days.get(day) || 0, r.id));
    }
    await markDays(db, days);
    last = rows[rows.length - 1].id;
    if (rows.length < ROWS) return false;
  }
  return true;
}

/** Days whose rows are of an ad the mirror has now, or of an account whose client is another. */
async function recheck(db) {
  const unknown = await allRows(db.ma_daily, { in_mirror: false });
  const known = await byMetaId(db, "ma_ads", unknown.map((r) => r.ad_meta_id));
  const days = new Set(unknown.filter((r) => known.has(r.ad_meta_id)).map((r) => asDay(r.day)));
  for (const acct of await allRows(db.ma_accounts)) {
    const all = await db.ma_daily.where({ account: acct.id }).count();
    if (!all || all === (await db.ma_daily.where({ account: acct.id, client: acct.client ?? null }).count())) continue;
    for (const r of await allRows(db.ma_daily, { account: acct.id })) days.add(asDay(r.day));
  }
  if (days.size) await markDays(db, days);
}

/** Days whose number of Visits' results is not what it was when built (some were only deleted). */
async function recount(db, results) {
  const built = await allRows(db.ma_daily_days, { dirty: false, results_rows: { gt: 0 } });
  const days = [];
  for (const d of built) if ((await results.where({ day: asDay(d.day) }).count()) !== Number(d.results_rows)) days.push(asDay(d.day));
  if (days.length) await markDays(db, days);
}

//
// A day of `ma_daily` (MA8.1)
//

/** A row of Visits' results that is about a Meta ad. */
const isMetaAd = (r) => String(r.platform || "").trim().toLowerCase() === "meta" && /^\d+$/.test(String(r.ad || "").trim()) && !r.merged;

/** Meta's own count of conversions in a row of the history, and their value. */
const metaConversions = (ins) => CONVERSIONS.reduce((n, e) => n + num(ins[e.count]), 0);
const metaValue = (ins) => CONVERSIONS.reduce((n, e) => n + num(ins[e.value]), 0);

/** Build one day of `ma_daily` from the history and Visits' results. */
async function buildDay(db, results, day, now) {
  const insights = await allRows(db.ma_insights, { day });
  const visits = results ? await allRows(results, { day }) : [];
  const metaVisits = visits.filter(isMetaAd);

  const byAd = new Map();
  const of = (id) => {
    if (!byAd.has(id)) byAd.set(id, { ins: null, res: [] });
    return byAd.get(id);
  };
  for (const r of insights) of(String(r.ad_meta_id)).ins = r;
  for (const r of metaVisits) of(String(r.ad).trim()).res.push(r);

  const ids = [...byAd.keys()];
  const ads = await byMetaId(db, "ma_ads", ids);
  const adsetIds = [];
  const campaignIds = [];
  for (const [id, { ins, res }] of byAd) {
    const ad = ads.get(id);
    adsetIds.push(ins?.adset_meta_id ?? ad?.adset_meta_id ?? res[0]?.ad_set);
    campaignIds.push(ins?.campaign_meta_id ?? ad?.campaign_meta_id ?? res[0]?.campaign_id);
  }
  const adsets = await byMetaId(db, "ma_adsets", adsetIds);
  const campaigns = await byMetaId(db, "ma_campaigns", campaignIds);
  const accounts = await byIds(db.ma_accounts, [...byAd.values()].map(({ ins }) => ins?.account).concat([...ads.values()].map((a) => a.account)));

  const built_at = iso(now);
  const values = [];
  for (const [id, { ins, res }] of byAd) {
    const ad = ads.get(id) || null;
    const account = accounts.get(ins?.account ?? ad?.account) || null;
    const adset_meta_id = str(ins?.adset_meta_id ?? ad?.adset_meta_id ?? res.find((r) => str(r.ad_set))?.ad_set);
    const campaign_meta_id = str(ins?.campaign_meta_id ?? ad?.campaign_meta_id ?? res.find((r) => str(r.campaign_id))?.campaign_id);
    const adset = adsets.get(adset_meta_id) || null;
    const campaign = campaigns.get(campaign_meta_id) || null;
    const currencies = [...new Set(res.filter((r) => num(r.revenue)).map((r) => upper(r.currency)).filter(Boolean))].sort();
    const currency = upper(ins?.currency) || upper(account?.currency) || (currencies.length === 1 ? currencies[0] : null);
    // Spend: Meta's figure, nothing for an ad Meta gave no row of, unknown for an ad it does not have.
    const known = !!(ins || ad);
    const meta = (v) => (ins ? v : known ? 0 : null);
    let revenue = results ? 0 : null;
    const other = {};
    for (const r of res) {
      const value = num(r.revenue);
      if (!value) continue;
      const cur = upper(r.currency);
      if (cur && cur === currency) revenue += value;
      else if (cur) other[cur] = round((other[cur] || 0) + value, 4);
    }
    const sum = (k) => (results ? res.reduce((n, r) => n + num(r[k]), 0) : null);
    values.push({
      client: account?.client ?? null,
      account: account?.id ?? null,
      campaign: campaign?.id ?? null,
      adset: adset?.id ?? null,
      ad: ad?.id ?? null,
      campaign_meta_id,
      adset_meta_id,
      ad_meta_id: id,
      campaign_name: str(campaign?.name) ?? str(res.find((r) => str(r.campaign))?.campaign),
      adset_name: str(adset?.name),
      ad_name: str(ad?.name),
      day,
      timezone: str(ins?.timezone) ?? str(account?.timezone),
      currency,
      spend: meta(round(num(ins?.spend), 4)),
      impressions: meta(num(ins?.impressions)),
      clicks: meta(num(ins?.clicks)),
      link_clicks: meta(num(ins?.link_clicks)),
      result_type: str(ins?.result_type),
      results: ins ? round(num(ins.results), 4) : null,
      meta_conversions: meta(ins ? metaConversions(ins) : 0),
      meta_conversion_value: meta(ins ? round(metaValue(ins), 4) : 0),
      visits: sum("visits"),
      visitors: sum("visitors"),
      conversions: sum("conversions"),
      revenue: revenue === null ? null : round(revenue, 4),
      revenue_other: Object.keys(other).length ? other : null,
      in_mirror: !!ad,
      built_at,
    });
  }
  await replace(db.ma_daily, await allRows(db.ma_daily, { day }), values, (r) => String(r.ad_meta_id));
  return { rows: values.length, results_rows: results ? visits.length : null };
}

/** Build the days marked, newest first. Answers whether there are more. */
async function buildDays(db, results, now) {
  const days = await db.ma_daily_days.where({ dirty: true }).orderBy("day", "desc").limit(DAYS_PER_TURN + 1).rows();
  for (const d of days.slice(0, DAYS_PER_TURN)) {
    const day = asDay(d.day);
    const built = await buildDay(db, results, day, now);
    await db.ma_daily_days.where({ id: d.id }).update({ dirty: false, periods_dirty: true, built_at: iso(now), built_rows: built.rows, results_rows: built.results_rows });
  }
  return days.length > DAYS_PER_TURN;
}

//
// Weeks and months (MA8.2)
//

const SUMS = ["spend", "impressions", "clicks", "link_clicks", "meta_conversions", "meta_conversion_value", "visits", "conversions", "revenue"];

/** What a row of `ma_daily` is at a level: its key's id, or nothing (an ad with no campaign). */
function idAt(level, row) {
  if (level === "client") return row.client ?? "none";
  return str(row[`${level}_meta_id`]);
}

/** Add up one week or month of `ma_daily`. */
async function buildPeriod(db, period, starts, now) {
  const ends = period === "week" ? addDays(starts, 6) : monthEnd(starts);
  const rows = await allRows(db.ma_daily, { day: { gte: starts, lte: ends } });
  const clients = await byIds(db.ma_clients, rows.map((r) => r.client));
  const groups = new Map();
  for (const r of rows) {
    const day = asDay(r.day);
    for (const level of LEVELS) {
      const id = idAt(level, r);
      if (id === null) continue;
      const key = `${level} ${id} ${upper(r.currency) ?? "-"}`;
      let g = groups.get(key);
      if (!g) {
        g = {
          period, starts, ends, level, group_key: key,
          client: r.client ?? null,
          account: level === "client" ? null : r.account ?? null,
          meta_id: level === "client" ? null : id,
          name: level === "client" ? str(clients.get(r.client)?.name) : null,
          currency: upper(r.currency),
          ...Object.fromEntries(SUMS.map((k) => [k, null])),
          revenue_other: null,
          days: 0,
          _days: new Set(),
          _named: "",
        };
        groups.set(key, g);
      }
      for (const k of SUMS) if (r[k] !== null && r[k] !== undefined) g[k] = (g[k] ?? 0) + Number(r[k]);
      for (const [cur, value] of Object.entries(json(r.revenue_other) || {})) g.revenue_other = { ...g.revenue_other, [cur]: round((g.revenue_other?.[cur] || 0) + num(value), 4) };
      g._days.add(day);
      // The name it has on its latest day.
      const name = level === "client" ? null : str(r[`${level}_name`]);
      if (name && day >= g._named) Object.assign(g, { name, _named: day });
    }
  }
  const built_at = iso(now);
  const values = [...groups.values()].map(({ _days, _named, ...g }) => {
    for (const k of SUMS) if (g[k] !== null) g[k] = round(g[k], 4);
    const per = (a, b) => (a !== null && b ? round(a / b, 2) : null);
    return {
      ...g,
      days: _days.size,
      cost_per_conversion: per(g.spend, g.conversions),
      meta_cost_per_conversion: per(g.spend, g.meta_conversions),
      roas: per(g.revenue, g.spend),
      meta_roas: per(g.meta_conversion_value, g.spend),
      built_at,
    };
  });
  await replace(db.ma_periods, await allRows(db.ma_periods, { period, starts }), values, (r) => r.group_key);
}

/** Add up again the weeks and months of the days built. Answers whether there are more. */
async function buildPeriods(db, now) {
  const days = await db.ma_daily_days.where({ periods_dirty: true }).orderBy("day", "desc").limit(ROWS).rows();
  const periods = new Map();
  const done = [];
  for (const d of days) {
    const day = asDay(d.day);
    const mine = [`week ${monday(day)}`, `month ${monthOf(day)}`];
    const fresh = mine.filter((p) => !periods.has(p));
    if (periods.size + fresh.length > PERIODS_PER_TURN) break;
    for (const p of fresh) periods.set(p, p.split(" "));
    done.push(d.id);
  }
  for (const [period, starts] of periods.values()) await buildPeriod(db, period, starts, now);
  for (let i = 0; i < done.length; i += ROWS) await db.ma_daily_days.where({ id: { in: done.slice(i, i + ROWS) } }).update({ periods_dirty: false });
  return done.length < days.length || days.length === ROWS;
}

//
// Landing pages (MA8.3)
//

/** An address without its query, fragment and last slash, for comparing two. */
function pageOf(address) {
  if (!str(address)) return null;
  try {
    const u = new URL(String(address).trim());
    return `${u.protocol}//${u.host.toLowerCase()}${u.pathname.replace(/\/+$/, "")}`;
  } catch {
    return null;
  }
}

/** Where each ad Meta still has sends people, and the brief that page is of. */
async function landingPages(db, settings, now) {
  const accounts = new Map((await allRows(db.ma_accounts)).filter((a) => a.client !== null && a.client !== undefined).map((a) => [a.id, a]));
  const ads = (await allRows(db.ma_ads, { at_meta: true })).filter((a) => accounts.has(a.account) && !GONE.has(String(a.effective_status || a.status || "").toUpperCase()));
  const creatives = await byIds(db.ma_creatives, ads.map((a) => a.creative));
  // The launches that made them, and the briefs those name.
  const launched = new Map();
  const ids = ads.map((a) => a.meta_id);
  for (let i = 0; i < ids.length; i += ROWS) {
    for (const l of await db.ma_launch_ads.where({ meta_id: { in: ids.slice(i, i + ROWS) } }).limit(ROWS).rows()) launched.set(String(l.meta_id), l);
  }
  const briefTable = db[settings.briefs_table];
  const propertyTable = db[settings.properties_table];
  const briefs = briefTable ? await allRows(briefTable) : [];
  const properties = propertyTable ? new Map((await allRows(propertyTable)).map((p) => [p.id, p])) : new Map();
  const briefById = new Map(briefs.map((b) => [String(b.id), b]));
  const briefByAd = new Map();
  const briefByPage = new Map();
  for (const b of briefs) {
    for (const ad of Array.isArray(json(b.ads)) ? json(b.ads) : []) briefByAd.set(String(ad), b);
    const page = pageOf(b.live_url);
    if (page && !briefByPage.has(page)) briefByPage.set(page, b);
  }
  const today = iso(now).slice(0, 10);
  const checked_at = iso(now);
  const values = ads.map((ad) => {
    const creative = creatives.get(ad.creative) || null;
    const launch = launched.get(String(ad.meta_id)) || null;
    const address = str(creative?.link_url) ?? str(launch?.landing_url);
    const page = pageOf(address);
    let brief = null;
    let found_by = null;
    if (launch && str(launch.brief) && briefById.has(String(launch.brief))) [brief, found_by] = [briefById.get(String(launch.brief)), "launch"];
    else if (briefByAd.has(String(ad.meta_id))) [brief, found_by] = [briefByAd.get(String(ad.meta_id)), "brief"];
    else if (page && briefByPage.has(page)) [brief, found_by] = [briefByPage.get(page), "address"];
    const status = str(brief?.status);
    const running = String(ad.effective_status || "").toUpperCase() === "ACTIVE";
    let problem = null;
    if (brief && running) {
      const ends = asDay(brief.ends_on);
      if (NOT_LIVE[status]) problem = `Its landing page ${NOT_LIVE[status]}, and the ad runs`;
      else if (ends && ends < today) problem = `Its landing page's last day (${ends}) has passed, and the ad runs`;
      else if (page && pageOf(brief.live_url) && page !== pageOf(brief.live_url)) problem = `It sends people to ${page}, not to its brief's live address ${pageOf(brief.live_url)}`;
    }
    const property = brief ? properties.get(brief.property) : null;
    return {
      ad: ad.id,
      ad_meta_id: String(ad.meta_id),
      ad_name: str(ad.name),
      ad_status: str(ad.effective_status),
      client: accounts.get(ad.account).client,
      account: ad.account,
      campaign_meta_id: str(ad.campaign_meta_id),
      address: page,
      brief: brief && Number.isInteger(Number(brief.id)) ? Number(brief.id) : null,
      found_by,
      brief_title: str(brief?.title),
      property_name: str(property?.name),
      application: str(brief?.application),
      path: str(brief?.path),
      brief_status: status,
      live_url: str(brief?.live_url),
      ends_on: asDay(brief?.ends_on),
      problem,
      checked_at,
    };
  });
  await replace(db.ma_landing_pages, await allRows(db.ma_landing_pages), values, (r) => String(r.ad_meta_id));
}

//
// The pass
//

/**
 * One pass, after the mirror and the history: the days to build marked, some built, their weeks
 * and months added up, and hourly the landing pages. Answers whether there is more to do soon.
 */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const state = (context.daily ??= { recheckAt: 0, countAt: 0 });
  // Visits' results, when the module's settings name the table and the server admits it.
  const results = db[settings.results_table] || null;
  let more = false;
  await seed(db);
  if (results) more = (await readNewResults(db, results)) || more;
  if (now >= state.recheckAt) {
    await recheck(db);
    await landingPages(db, settings, now);
    state.recheckAt = now + RECHECK_MS;
  }
  if (results && now >= state.countAt) {
    await recount(db, results);
    state.countAt = now + COUNT_MS;
  }
  more = (await buildDays(db, results, now)) || more;
  more = (await buildPeriods(db, now)) || more;
  return { more };
}

module.exports = { CONVERSIONS, LEVELS, allRows, byIds, monday, addDays, markDays, buildDay, buildPeriod, landingPages, pageOf, isMetaAd, sweep };
