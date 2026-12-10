// **Results next to spend** (TODO-google-ads GA12): what each ad cost, beside what its visitors did
// on the landing pages, in plain tables the Analytics UI's datasets and the client portal read
// without joins. Written by the service `insights`, after each pass of the results by day. Meta ads'
// `daily.js` (MA8) is the model.
//
// - `ga_daily` (GA12.1): one row per ad and day, or per Performance Max asset group and day (it has
//   no ads), its networks added together, with the columns every ads module's daily table shares
//   (decision 8: `platform`, `client`, `account`, `account_currency`, `account_time_zone`, the
//   campaign's, group's and ad's ids and names, `spend` and the rest), then Google's own (the
//   micros, each network's share, interactions, video views, all conversions). Google's figures come
//   from `ga_insights`; Visits' (visits, visitors, conversions, revenue) from the Marketing module's
//   results, read through `reads` (decision 7):
//   - an ad's from `mk_results`, whose `ad` is the ad id (`utm_content={creative}`);
//   - an asset group's from `mk_param_results`, whose `params.assetgroup` is its id
//     (`assetgroup={assetgroupid}`, GA7.3). Performance Max fills no `{creative}`, so its rows of
//     `mk_results` name no ad and are not counted twice.
//   Only Visits' rows of the platform `google` count; a small group Visits merged into "other" names
//   no ad, and is left out. They are joined on the id and the day as each gives it: Google's day is
//   the account's, Visits' is UTC (decision 9). Revenue is in the account's currency; a sale in
//   another is in `revenue_other`, by currency, never added to it. An ad Visits names that the
//   mirror does not have still gets a row (`in_mirror` off), with what Visits says of its campaign
//   and ad group, and no spend.
// - `ga_periods` (GA12.2): the same added up by week (from Monday) and calendar month, for each
//   client, campaign, group and ad, with the cost per conversion and the return on ad spend by
//   Visits' count and by Google's side by side. A row per currency: nothing is added across them.
// - `ga_landing_pages` (GA12.3): for each ad and asset group Google still has, where it sends
//   people, the brief that page is of (through the launch that made it, the ad ids on the brief, or
//   the brief's live address), and the brief's status on its property; with a problem when one runs
//   to a page that is not published, retired, refused or past its last day.
//
// **Which days are built.** A day of `ga_daily` is built again when its figures change, and only
// then. `ga_daily_days` keeps per day whether it is to be built (`dirty`) and whether its week and
// month are to be added up again (`periods_dirty`):
// - the results by day (`insights.js`) mark the days whose rows of `ga_insights` they insert, change
//   or delete;
// - Visits' results are read by their row ids, each table on its own: the Marketing module replaces
//   a day's results by deleting them and inserting new rows, so a row with an id above the highest
//   read marks its day. A day whose results were only deleted is found by counting them, daily;
// - hourly, the days of rows for an ad the mirror did not have, once it has it, and the days of an
//   account whose client changed;
// - the first time, every day of the results.
// Days are built newest first, a few at a time, so a long history does not hold up today's.

"use strict";

const { settingsOf } = require("./settings.js");

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const ROWS = 1000;
const MICROS = 1e6;

/** At most this many days built, periods added up and pages of results read in one pass. */
const DAYS_PER_TURN = 20;
const PERIODS_PER_TURN = 20;
const RESULT_PAGES_PER_TURN = 20;

/** How often the rows of ads the mirror did not have, the accounts' clients and the landing pages
 * are looked at again, and how often Visits' days are counted. */
const RECHECK_MS = HOUR_MS;
const COUNT_MS = DAY_MS;

/** The levels `ga_periods` adds up at. */
const LEVELS = ["client", "campaign", "group", "ad"];
/** A brief's status that is a problem for an ad that runs, and what is said of it. */
const NOT_LIVE = {
  retired: "is retired",
  refused: "was refused on its property",
  received: "is not published yet",
  building: "is not published yet",
  ready: "is not published yet",
  scheduled: "is not published yet",
};
/** Google's serving statuses of something that does not run. */
const NOT_RUNNING = new Set(["PAUSED", "REMOVED", "ENDED", "PENDING", "NOT_ELIGIBLE"]);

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
const str = (v) => (v === undefined || v === null || v === "" ? null : String(v).trim() || null);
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
const list = (v) => (Array.isArray(json(v)) ? json(v) : []);
const stable = (v) => JSON.stringify(v, (_, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : 1))) : x));
const googleId = (v) => (/^\d+$/.test(String(v ?? "").trim()) ? String(v).trim() : null);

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

/** The rows of `table` whose `column` is one of `values`, by that column. */
async function byColumn(table, column, values) {
  const out = new Map();
  const unique = [...new Set(values.filter((v) => v !== null && v !== undefined))];
  for (let i = 0; i < unique.length; i += ROWS) {
    for (const r of await table.where({ [column]: { in: unique.slice(i, i + ROWS) } }).limit(ROWS).rows()) if (!out.has(r[column])) out.set(r[column], r);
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

//
// Which days are to be built
//

/** The Marketing module's results tables this module reads, and the column of `ga_daily_days` that
 * keeps how far each was read. */
const SOURCES = [
  { setting: "results_table", seen: "results_seen", rows: "results_rows" },
  { setting: "param_results_table", seen: "param_results_seen", rows: "param_results_rows" },
];

/**
 * Mark days to be built again. `days` is a list of days, or a `Map` of day to the highest id of
 * Visits' results read of it, kept in the column `seen`.
 */
async function markDays(db, days, seen = "results_seen") {
  const given = days instanceof Map ? days : new Map([...days].map((d) => [d, null]));
  for (const [raw, resultId] of given) {
    const day = asDay(raw);
    if (!day) continue;
    const row = await db.ga_daily_days.where({ day }).first();
    if (!row) await db.ga_daily_days.insert({ day, dirty: true, periods_dirty: false, [seen]: resultId });
    else {
      const had = row[seen] ?? null;
      const now = resultId === null ? had : Math.max(Number(had) || 0, resultId);
      if (!row.dirty || now !== had) await db.ga_daily_days.where({ id: row.id }).update({ dirty: true, [seen]: now });
    }
  }
}

/** The first time: every day of the results is to be built. */
async function seed(db) {
  if (await db.ga_daily_days.first()) return;
  const first = await db.ga_insights.orderBy("day").first();
  const last = await db.ga_insights.orderBy("day", "desc").first();
  if (!first || !last) return;
  const days = [];
  for (let d = asDay(first.day); d <= asDay(last.day); d = addDays(d, 1)) days.push(d);
  await markDays(db, days);
}

/** One table of Visits' results the module has not read yet marks its days. Answers whether there are more. */
async function readNewResults(db, results, seen) {
  const top = await db.ga_daily_days.where({ [seen]: { gt: 0 } }).orderBy(seen, "desc").first();
  let last = Number(top?.[seen]) || 0;
  for (let pages = 0; pages < RESULT_PAGES_PER_TURN; pages++) {
    const rows = await results.where({ id: { gt: last } }).orderBy("id").limit(ROWS).rows();
    if (!rows.length) return false;
    const days = new Map();
    for (const r of rows) {
      const day = asDay(r.day);
      if (day) days.set(day, Math.max(days.get(day) || 0, r.id));
    }
    await markDays(db, days, seen);
    last = rows[rows.length - 1].id;
    if (rows.length < ROWS) return false;
  }
  return true;
}

/** Days whose rows are of an ad the mirror has now, or of an account whose client is another. */
async function recheck(db) {
  const unknown = await allRows(db.ga_daily, { in_mirror: false });
  const ads = await byColumn(db.ga_ads, "google_id", unknown.filter((r) => r.level === "ad").map((r) => r.ad_id));
  const groups = await byColumn(db.ga_asset_groups, "google_id", unknown.filter((r) => r.level === "asset_group").map((r) => r.group_id));
  const days = new Set(unknown.filter((r) => (r.level === "ad" ? ads.has(r.ad_id) : groups.has(r.group_id))).map((r) => asDay(r.day)));
  for (const acct of await allRows(db.ga_accounts)) {
    const all = await db.ga_daily.where({ account: acct.id }).count();
    if (!all || all === (await db.ga_daily.where({ account: acct.id, client: acct.client ?? null }).count())) continue;
    for (const r of await allRows(db.ga_daily, { account: acct.id })) days.add(asDay(r.day));
  }
  if (days.size) await markDays(db, days);
}

/** Days whose number of Visits' results is not what it was when built (some were only deleted). */
async function recount(db, sources) {
  const days = new Set();
  for (const { table, rows } of sources) {
    for (const d of await allRows(db.ga_daily_days, { dirty: false, [rows]: { gt: 0 } })) {
      if ((await table.where({ day: asDay(d.day) }).count()) !== Number(d[rows])) days.add(asDay(d.day));
    }
  }
  if (days.size) await markDays(db, days);
}

//
// A day of `ga_daily` (GA12.1)
//

const isGoogle = (r) => String(r.platform || "").trim().toLowerCase() === "google" && !r.merged;
/** The key of what a row of `mk_results` is about: a Google ad, or nothing. */
const adOfResult = (r) => (isGoogle(r) && googleId(r.ad) ? `ad ${googleId(r.ad)}` : null);
/** The key of what a row of `mk_param_results` is about: a Performance Max asset group, or nothing. */
const assetGroupOfResult = (r) => {
  const id = isGoogle(r) ? googleId((json(r.params) || {}).assetgroup) : null;
  return id ? `asset_group ${id}` : null;
};

/** The key of a row of `ga_insights`. */
const keyOfInsight = (r) => (r.level === "asset_group" ? `asset_group ${r.group_id}` : `ad ${r.ad_id}`);

const SUMMED = ["cost_micros", "impressions", "clicks", "interactions", "video_views", "conversions", "conversions_value", "all_conversions", "all_conversions_value"];

/** The briefs, readable by id, by their ad ids, by their live address and by their page. */
async function briefIndex(db, settings) {
  const briefTable = db[settings.briefs_table];
  const propertyTable = db[settings.properties_table];
  const briefs = briefTable ? await allRows(briefTable) : [];
  const index = {
    readable: !!briefTable,
    byId: new Map(briefs.map((b) => [String(b.id), b])),
    byAd: new Map(),
    byAddress: new Map(),
    byPath: new Map(),
    properties: propertyTable ? new Map((await allRows(propertyTable)).map((p) => [p.id, p])) : new Map(),
  };
  for (const b of briefs) {
    for (const ad of list(b.ads)) if (!index.byAd.has(String(ad))) index.byAd.set(String(ad), b);
    const page = pageOf(b.live_url);
    if (page && !index.byAddress.has(page)) index.byAddress.set(page, b);
    const path = `${b.property}|${str(b.application)}|${str(b.path)}`;
    if (!index.byPath.has(path)) index.byPath.set(path, b);
  }
  return index;
}

/** Build one day of `ga_daily` from the results by day and Visits' results. */
async function buildDay(db, sources, day, now, briefs = null) {
  const insights = await allRows(db.ga_insights, { day });
  const visits = {};
  for (const s of sources) visits[s.seen] = await allRows(s.table, { day });
  const google = [
    ...(visits.results_seen || []).map((r) => [adOfResult(r), r]),
    ...(visits.param_results_seen || []).map((r) => [assetGroupOfResult(r), r]),
  ].filter(([key]) => key);
  const readable = { ad: sources.some((s) => s.seen === "results_seen"), asset_group: sources.some((s) => s.seen === "param_results_seen") };

  const byKey = new Map();
  const of = (key) => {
    if (!byKey.has(key)) byKey.set(key, { ins: [], res: [] });
    return byKey.get(key);
  };
  for (const r of insights) of(keyOfInsight(r)).ins.push(r);
  for (const [key, r] of google) of(key).res.push(r);

  const idsOf = (level) => [...byKey.keys()].filter((k) => k.startsWith(`${level} `)).map((k) => k.slice(level.length + 1));
  const ads = await byColumn(db.ga_ads, "google_id", idsOf("ad"));
  const assetGroups = await byColumn(db.ga_asset_groups, "google_id", idsOf("asset_group"));
  // The parents, by reference from the mirror and by Google's id from the results.
  const adGroupsById = await byColumn(db.ga_ad_groups, "id", [...ads.values()].map((a) => a.ad_group));
  const campaignsById = await byColumn(db.ga_campaigns, "id", [...ads.values(), ...assetGroups.values()].map((o) => o.campaign));
  const groupIds = [];
  const campaignIds = [];
  for (const { ins, res } of byKey.values()) {
    groupIds.push(ins[0]?.group_id, ...res.map((r) => r.ad_set));
    campaignIds.push(ins[0]?.campaign_id, ...res.map((r) => r.campaign_id));
  }
  const adGroups = await byColumn(db.ga_ad_groups, "google_id", groupIds.map(googleId));
  const campaigns = await byColumn(db.ga_campaigns, "google_id", campaignIds.map(googleId));
  const accounts = await byColumn(
    db.ga_accounts,
    "id",
    [...byKey.values()].map(({ ins }) => ins[0]?.account).concat([...ads.values(), ...assetGroups.values()].map((o) => o.account)),
  );
  const pages = await byColumn(db.ga_landing_pages, "object_key", [...byKey.keys()].map((k) => k.replace(" ", ":")));

  const built_at = iso(now);
  const values = [];
  for (const [key, { ins, res }] of byKey) {
    const [level, id] = key.split(" ");
    const obj = (level === "ad" ? ads : assetGroups).get(id) || null;
    const first = ins[0] || null;
    const account = accounts.get(first?.account ?? obj?.account) || null;
    const objCampaign = obj ? campaignsById.get(obj.campaign) : null;
    const campaign_id = str(first?.campaign_id) ?? str(objCampaign?.google_id) ?? str(res.map((r) => googleId(r.campaign_id)).find(Boolean));
    const campaign = campaigns.get(campaign_id) || objCampaign || null;
    let group_id;
    let group_name;
    let adGroup = null;
    if (level === "ad") {
      const objGroup = obj ? adGroupsById.get(obj.ad_group) : null;
      group_id = str(first?.group_id) ?? str(objGroup?.google_id) ?? str(res.map((r) => googleId(r.ad_set)).find(Boolean));
      adGroup = adGroups.get(group_id) || objGroup || null;
      group_name = str(adGroup?.name);
    } else {
      group_id = id;
      group_name = str(obj?.name);
    }
    const currencies = [...new Set(res.filter((r) => num(r.revenue)).map((r) => upper(r.currency)).filter(Boolean))].sort();
    const currency = upper(first?.currency) || upper(account?.currency) || (currencies.length === 1 ? currencies[0] : null);
    // Google's figures: its own, nothing for what it gave no row of, unknown for what the module does not have.
    const known = !!(first || obj);
    const sum = Object.fromEntries(SUMMED.map((k) => [k, ins.reduce((n, r) => n + num(r[k]), 0)]));
    const g = (v) => (first ? v : known ? 0 : null);
    const networks = {};
    for (const r of ins) {
      if (!r.network) continue;
      const n = (networks[r.network] ||= { cost_micros: 0, impressions: 0, clicks: 0 });
      n.cost_micros += num(r.cost_micros);
      n.impressions += num(r.impressions);
      n.clicks += num(r.clicks);
    }
    const spentOn = Object.keys(networks).filter((n) => networks[n].cost_micros || networks[n].impressions || networks[n].clicks);
    // Visits' figures, when its table can be read.
    const counted = readable[level];
    let revenue = counted ? 0 : null;
    const other = {};
    for (const r of res) {
      const value = num(r.revenue);
      if (!value) continue;
      const cur = upper(r.currency);
      if (cur && cur === currency) revenue += value;
      else if (cur) other[cur] = round((other[cur] || 0) + value, 4);
    }
    const visitsOf = (k) => (counted ? res.reduce((n, r) => n + num(r[k]), 0) : null);
    // Where its visitors landed: the landing pages' row, its final URL, else the brief of Visits' page.
    const page = pages.get(`${level}:${id}`) || null;
    const most = [...res].sort((a, b) => num(b.visits) - num(a.visits))[0] || null;
    const visited = most && briefs ? briefs.byPath.get(`${most.property}|${str(most.application)}|${str(most.landing_page)}`) || null : null;
    const finalUrl = pageOf(list(obj?.final_urls)[0]);
    values.push({
      platform: "google",
      client: account?.client ?? null,
      account: account?.id ?? null,
      account_currency: currency,
      account_time_zone: str(first?.time_zone) ?? str(account?.time_zone),
      campaign_id,
      campaign_name: str(campaign?.name) ?? str(res.map((r) => str(r.campaign)).find(Boolean)),
      group_id,
      group_name,
      ad_id: level === "ad" ? id : null,
      ad_name: level === "ad" ? str(obj?.name) : null,
      day,
      spend: g(round(sum.cost_micros / MICROS, 6)),
      impressions: g(sum.impressions),
      clicks: g(sum.clicks),
      link_clicks: g(sum.clicks),
      platform_conversions: g(round(sum.conversions, 4)),
      platform_conversion_value: g(round(sum.conversions_value, 4)),
      visits: visitsOf("visits"),
      conversions: visitsOf("conversions"),
      revenue: revenue === null ? null : round(revenue, 4),
      revenue_other: Object.keys(other).length ? other : null,
      in_mirror: !!obj,
      landing_page: str(page?.address) ?? finalUrl ?? pageOf(visited?.live_url) ?? str(most?.landing_page),
      brief: page?.brief ?? (visited && Number.isInteger(Number(visited.id)) ? Number(visited.id) : null),
      row_key: `${level}|${id}|${day}`,
      level,
      customer_id: str(account?.customer_id),
      channel_type: str(campaign?.channel_type),
      campaign: campaign?.id ?? null,
      ad_group: level === "ad" ? adGroup?.id ?? null : null,
      asset_group: level === "asset_group" ? obj?.id ?? null : null,
      ad: level === "ad" ? obj?.id ?? null : null,
      cost_micros: g(sum.cost_micros),
      network: spentOn.length === 1 ? spentOn[0] : null,
      networks: Object.keys(networks).length ? networks : null,
      interactions: g(sum.interactions),
      video_views: g(sum.video_views),
      all_conversions: g(round(sum.all_conversions, 4)),
      all_conversions_value: g(round(sum.all_conversions_value, 4)),
      visitors: visitsOf("visitors"),
      built_at,
    });
  }
  await replace(db.ga_daily, await allRows(db.ga_daily, { day }), values, (r) => r.row_key);
  const counts = Object.fromEntries(sources.map((s) => [s.rows, visits[s.seen].length]));
  return { rows: values.length, ...counts };
}

/** Build the days marked, newest first. Answers whether there are more. */
async function buildDays(db, sources, now, briefs) {
  const days = await db.ga_daily_days.where({ dirty: true }).orderBy("day", "desc").limit(DAYS_PER_TURN + 1).rows();
  for (const d of days.slice(0, DAYS_PER_TURN)) {
    const built = await buildDay(db, sources, asDay(d.day), now, briefs);
    const counts = Object.fromEntries(SOURCES.map((s) => [s.rows, built[s.rows] ?? null]));
    await db.ga_daily_days.where({ id: d.id }).update({ dirty: false, periods_dirty: true, built_at: iso(now), built_rows: built.rows, ...counts });
  }
  return days.length > DAYS_PER_TURN;
}

//
// Weeks and months (GA12.2)
//

const SUMS = ["spend", "impressions", "clicks", "platform_conversions", "platform_conversion_value", "visits", "conversions", "revenue"];

/** What a row of `ga_daily` is at a level: its key's id, or nothing (an ad with no campaign). */
function idAt(level, row) {
  if (level === "client") return row.client ?? "none";
  if (level === "campaign") return str(row.campaign_id);
  if (level === "group") return str(row.group_id) ? `${row.level === "asset_group" ? "asset_group" : "ad_group"}:${row.group_id}` : null;
  return str(row.ad_id);
}

/** Add up one week or month of `ga_daily`. */
async function buildPeriod(db, period, starts, now) {
  const ends = period === "week" ? addDays(starts, 6) : monthEnd(starts);
  const rows = await allRows(db.ga_daily, { day: { gte: starts, lte: ends } });
  const clients = await byColumn(db.ga_clients, "id", rows.map((r) => r.client));
  const groups = new Map();
  for (const r of rows) {
    const day = asDay(r.day);
    for (const level of LEVELS) {
      const id = idAt(level, r);
      if (id === null) continue;
      const key = `${level} ${id} ${upper(r.account_currency) ?? "-"}`;
      let g = groups.get(key);
      if (!g) {
        g = {
          period, starts, ends, level, group_key: key,
          platform: "google",
          client: r.client ?? null,
          account: level === "client" ? null : r.account ?? null,
          google_id: level === "client" ? null : level === "group" ? str(r.group_id) : id,
          kind: level === "group" ? (r.level === "asset_group" ? "asset_group" : "ad_group") : null,
          name: level === "client" ? str(clients.get(r.client)?.name) : null,
          currency: upper(r.account_currency),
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
      platform_cost_per_conversion: per(g.spend, g.platform_conversions),
      roas: per(g.revenue, g.spend),
      platform_roas: per(g.platform_conversion_value, g.spend),
      built_at,
    };
  });
  await replace(db.ga_periods, await allRows(db.ga_periods, { period, starts }), values, (r) => r.group_key);
}

/** Add up again the weeks and months of the days built. Answers whether there are more. */
async function buildPeriods(db, now) {
  const days = await db.ga_daily_days.where({ periods_dirty: true }).orderBy("day", "desc").limit(ROWS).rows();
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
  for (let i = 0; i < done.length; i += ROWS) await db.ga_daily_days.where({ id: { in: done.slice(i, i + ROWS) } }).update({ periods_dirty: false });
  return done.length < days.length || days.length === ROWS;
}

//
// Landing pages (GA12.3)
//

/** Whether an ad or asset group runs: enabled, and Google serves it (its parents are in its serving status). */
const runs = (o) => String(o.status || "").toUpperCase() === "ENABLED" && !NOT_RUNNING.has(String(o.primary_status || "").toUpperCase());

/** Where each ad and asset group Google still has sends people, and the brief that page is of. */
async function landingPages(db, settings, now, briefs = null) {
  briefs = briefs || (await briefIndex(db, settings));
  const accounts = new Map((await allRows(db.ga_accounts)).filter((a) => a.client !== null && a.client !== undefined).map((a) => [a.id, a]));
  const keep = (o) => o.at_google !== false && accounts.has(o.account) && String(o.status || "").toUpperCase() !== "REMOVED";
  const ads = (await allRows(db.ga_ads, { at_google: true })).filter(keep);
  const assetGroups = (await allRows(db.ga_asset_groups, { at_google: true })).filter(keep);
  const adGroups = await byColumn(db.ga_ad_groups, "id", ads.map((a) => a.ad_group));
  const campaigns = await byColumn(db.ga_campaigns, "id", [...ads, ...assetGroups].map((o) => o.campaign));
  // The launches that made them, and the briefs their rows name.
  const launchedAds = await byColumn(db.ga_launch_ads, "resource_name", ads.map((a) => a.resource_name));
  const launchedGroups = await byColumn(db.ga_launch_groups, "resource_name", assetGroups.map((g) => g.resource_name));
  const groupBriefs = new Map();
  for (const g of launchedGroups.values()) {
    const withBrief = (await db.ga_launch_ads.where({ group: g.id }).orderBy("id").limit(ROWS).rows()).find((a) => str(a.brief));
    if (withBrief) groupBriefs.set(g.resource_name, withBrief.brief);
  }
  const today = iso(now).slice(0, 10);
  const checked_at = iso(now);
  const values = [];
  for (const [level, o] of [...ads.map((a) => ["ad", a]), ...assetGroups.map((g) => ["asset_group", g])]) {
    const address = pageOf(list(o.final_urls)[0]);
    const fromLaunch = level === "ad" ? str(launchedAds.get(o.resource_name)?.brief) : str(groupBriefs.get(o.resource_name));
    let brief = null;
    let found_by = null;
    if (fromLaunch && briefs.byId.has(fromLaunch)) [brief, found_by] = [briefs.byId.get(fromLaunch), "launch"];
    else if (level === "ad" && briefs.byAd.has(String(o.google_id))) [brief, found_by] = [briefs.byAd.get(String(o.google_id)), "brief"];
    else if (address && briefs.byAddress.has(address)) [brief, found_by] = [briefs.byAddress.get(address), "address"];
    const status = str(brief?.status);
    let problem = null;
    if (brief && runs(o)) {
      const ends = asDay(brief.ends_on);
      if (NOT_LIVE[status]) problem = `Its landing page ${NOT_LIVE[status]}, and the ${level === "ad" ? "ad" : "asset group"} runs`;
      else if (ends && ends < today) problem = `Its landing page's last day (${ends}) has passed, and the ${level === "ad" ? "ad" : "asset group"} runs`;
      else if (address && pageOf(brief.live_url) && address !== pageOf(brief.live_url)) problem = `It sends people to ${address}, not to its brief's live address ${pageOf(brief.live_url)}`;
    }
    const property = brief ? briefs.properties.get(brief.property) : null;
    const campaign = campaigns.get(o.campaign) || null;
    values.push({
      object_key: `${level}:${o.google_id}`,
      level,
      ad: level === "ad" ? o.id : null,
      asset_group: level === "asset_group" ? o.id : null,
      google_id: str(o.google_id),
      name: str(o.name),
      status: str(o.status),
      serving: str(o.primary_status),
      client: accounts.get(o.account).client,
      account: o.account,
      campaign_id: str(campaign?.google_id),
      group_id: level === "ad" ? str(adGroups.get(o.ad_group)?.google_id) : str(o.google_id),
      address,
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
    });
  }
  await replace(db.ga_landing_pages, await allRows(db.ga_landing_pages), values, (r) => r.object_key);
}

//
// The pass
//

/** The Marketing module's results tables the server lets the module read, as the settings name them. */
function sourcesOf(db, settings) {
  return SOURCES.map((s) => ({ ...s, table: db[settings[s.setting]] || null })).filter((s) => s.table);
}

/**
 * One pass, after the results by day: the days to build marked, some built, their weeks and months
 * added up, and hourly the landing pages. Answers whether there is more to do soon.
 */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const state = (context.daily ??= { recheckAt: 0, countAt: 0 });
  const sources = sourcesOf(db, settings);
  let more = false;
  await seed(db);
  for (const s of sources) more = (await readNewResults(db, s.table, s.seen)) || more;
  let briefs = null;
  if (now >= state.recheckAt) {
    briefs = await briefIndex(db, settings);
    await recheck(db);
    await landingPages(db, settings, now, briefs);
    state.recheckAt = now + RECHECK_MS;
  }
  if (sources.length && now >= state.countAt) {
    await recount(db, sources);
    state.countAt = now + COUNT_MS;
  }
  if (await db.ga_daily_days.where({ dirty: true }).first()) {
    briefs = briefs || (await briefIndex(db, settings));
    more = (await buildDays(db, sources, now, briefs)) || more;
  }
  more = (await buildPeriods(db, now)) || more;
  return { more };
}

module.exports = { LEVELS, SOURCES, allRows, byColumn, monday, addDays, markDays, seed, buildDay, buildPeriod, landingPages, pageOf, adOfResult, assetGroupOfResult, sourcesOf, briefIndex, sweep };
