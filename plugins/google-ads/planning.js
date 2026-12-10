// **Help for planning** (TODO-google-ads GA14), for the service `launches`: keyword ideas, keyword
// forecasts and reach forecasts, asked for with a row of `ga_keyword_searches` and answered on it.
//
// - **Keyword ideas** (Keyword Planner's `generateKeywordIdeas`): from up to 20 seed keywords, a
//   landing page (an address, or a brief's live page), or both, for up to 10 locations, one language
//   and Google's search network (with its partners or not). Each idea, with its searches a month for
//   the last twelve months, competition and top-of-page bids, is kept per client in
//   `ga_keyword_ideas`, one row per words and market (locations, language and network): a later
//   search updates it. The same demand data guides paid and organic work.
// - **Keyword forecasts** (`generateKeywordForecastMetrics`): what a Search launch's keywords (or
//   keywords given on the row) would cost and get in the next days, with its bidding, daily budget,
//   locations and languages. Google gives the whole campaign's clicks, cost and average cost per
//   click (conversions instead, when it bids for them); not each keyword's.
// - **Reach forecasts** (the reach planner's `generateReachForecast`): how many people a Demand Gen
//   launch would reach with its budget, locations and audience segments, and the size of the
//   audience. Google's reach planner plans Demand Gen and video campaigns only: a Display launch is
//   answered that Google gives no forecast for it.
//
// Keyword Planner and the reach planner need Basic or Standard access (GA0.1): at Test or Explorer
// access a search is refused before Google is called, said plainly; a refusal of Google's for the
// access level is written the same way. Google allows Keyword Planner's calls one a second per
// customer: the service spaces them. Nothing here changes an account.

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");

const launchesModule = () => require("./launches.js");

const ROWS = 1000;
const DAY_MS = 24 * 60 * 60 * 1000;
/** What a search can ask for. */
const KINDS = ["ideas", "forecast", "reach"];
/** The access levels Google refuses Keyword Planner and the reach planner (GA0.1). */
const REFUSED_LEVELS = new Set(["test", "explorer"]);
/** Google's limits on one idea search. */
const MAX_SEEDS = 20;
const MAX_LOCATIONS = 10;
/** The ideas kept from one search: Google's first, which are the closest to the seeds. */
const IDEAS = 500;
/** The ideas a search's row shows; the rest are in ga_keyword_ideas. */
const SHOWN = 20;
/** Days a forecast covers unless the row says otherwise, and the most it can (Google: within a year; reach: 92 days). */
const DAYS = 30;
const MAX_FORECAST_DAYS = 365;
const MAX_REACH_DAYS = 92;
/** Keyword Planner's calls, at most one a second per customer. */
const GAP_MS = 1000;
const RETRY_MS = 5 * 60 * 1000;
const NETWORKS = { search: "GOOGLE_SEARCH", search_and_partners: "GOOGLE_SEARCH_AND_PARTNERS" };
const MATCH_TYPES = ["EXACT", "PHRASE", "BROAD"];
const BIDDING = ["MAXIMIZE_CLICKS", "MANUAL_CPC", "MAXIMIZE_CONVERSIONS", "MAXIMIZE_CONVERSION_VALUE"];

const iso = (ms) => new Date(ms).toISOString();
const has = (row, k) => row[k] !== null && row[k] !== undefined && row[k] !== "";
const said = (e) => (e && e.message) || String(e);
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered || e.nothing_done || e.waiting));
const num = (v) => (v === null || v === undefined || v === "" || !Number.isFinite(Number(v)) ? null : Number(v));
const int = (v) => (num(v) === null ? null : Math.round(Number(v)));
const day = (ms) => new Date(ms).toISOString().slice(0, 10);
const addDays = (date, n) => day(Date.parse(`${date}T00:00:00Z`) + n * DAY_MS);
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

/** A problem with the row itself: written on it, never tried again. */
const refused = (message) => Object.assign(new Error(message), { refused: true });

/** One a line (or comma), trimmed, without repeats, as written. */
function linesOf(value) {
  const out = [];
  const seen = new Set();
  for (const part of String(value ?? "").split(/[\n,]/)) {
    const t = part.trim().replace(/\s+/g, " ");
    if (t && !seen.has(t.toLowerCase())) {
      seen.add(t.toLowerCase());
      out.push(t);
    }
  }
  return out;
}

/** Google's ids from a JSON list (or one id), checked as whole numbers. */
function idsOf(value, what) {
  const v = launchesModule().json(value);
  const items = v === null || v === undefined || v === "" ? [] : Array.isArray(v) ? v : [v];
  return items.map((x) => {
    const s = String(x ?? "").trim();
    if (!/^[1-9][0-9]*$/.test(s)) throw refused(`${what} are Google's ids, whole numbers like 2826, not ${JSON.stringify(x)}`);
    return s;
  });
}

/** Why the Cloud project's access level keeps a search from Google, or null. */
function accessProblem(settings, kind) {
  if (!REFUSED_LEVELS.has(settings.access_level)) return null;
  const what = kind === "reach" ? "The reach planner" : "Keyword Planner";
  return `${what} needs Basic or Standard access, and the module's access level is ${settings.access_level}, which Google refuses it. Apply for Basic access on the Google Ads API page of the Cloud Console (the project's brand is verified first), then set the access level in the module's settings`;
}

//
// What a search is about
//

/** The account a search goes through: its own, its launch's, or the client's first the module reads. */
async function accountFor(db, search, launch, reach) {
  const id = has(search, "account") ? search.account : launch && has(launch, "account") ? launch.account : null;
  if (id !== null) return reach.accounts.get(id) || null;
  const client = has(search, "client") ? search.client : launch ? launch.client : null;
  if (client === null || client === undefined) return null;
  const mine = [...reach.accounts.values()].filter((a) => a.client === client && !a.is_manager).sort((a, b) => a.id - b.id);
  return mine[0] || null;
}

/** A brief's live page, or why there is none. */
async function briefPage(db, settings, brief) {
  const L = launchesModule();
  const table = db[settings.briefs_table];
  const n = Number(brief);
  const row = table && Number.isInteger(n) ? await table.where({ id: n }).first() : null;
  const found = L.landingOf({ brief }, row, !!table);
  if (found.error) throw refused(found.error);
  if (found.held) throw refused(found.held);
  return found.url;
}

/** An address Google can read: http or https. */
function pageOf(url) {
  let u;
  try {
    u = new URL(String(url).trim());
  } catch {
    throw refused(`The landing page is not an address: ${JSON.stringify(url)}`);
  }
  if (u.protocol !== "https:" && u.protocol !== "http:") throw refused("The landing page must start with https://");
  return u.toString();
}

/** The first day a forecast can start (tomorrow, in the account's time zone, or the launch's start if later), and its last. */
function periodOf(account, launch, days, max, now) {
  let today;
  try {
    today = gaql.todayIn(account.time_zone || "UTC", now);
  } catch {
    today = gaql.todayIn("UTC", now);
  }
  const tomorrow = addDays(today, 1);
  const start = launch && has(launch, "start_date") && launch.start_date > tomorrow ? launch.start_date : tomorrow;
  const want = int(days) ?? DAYS;
  if (want < 1 || want > max) throw refused(`A forecast covers 1 to ${max} days, not ${days}`);
  let end = addDays(start, want - 1);
  if (launch && has(launch, "end_date") && launch.end_date >= start && launch.end_date < end) end = launch.end_date;
  if (end > addDays(today, 365)) throw refused("Google forecasts at most a year ahead: the launch starts too late for these days");
  return { start, end, days: Math.round((Date.parse(end) - Date.parse(start)) / DAY_MS) + 1 };
}

//
// Google's calls
//

/** Wait for Keyword Planner's turn at this customer: one call a second. */
async function spaced(context, customer, cfg) {
  const now = cfg.now ? cfg.now() : Date.now();
  const last = context.planned.get(customer);
  const wait = last === undefined ? 0 : last + GAP_MS - now;
  if (wait > 0) await (cfg.sleep || ((ms) => new Promise((r) => setTimeout(r, ms))))(wait);
  context.planned.set(customer, Math.max(now, (last ?? -Infinity) + GAP_MS));
}

async function ask(context, account, cfg, method, body) {
  const customer = gads.customerOf(account.customer_id);
  await spaced(context, customer, cfg);
  return await gads.call(cfg, { path: `customers/${customer}:${method}`, body, customer, login: account.login_customer_id || null, operations: 1 });
}

//
// Keyword ideas (GA14.1)
//

/** The market a search's ideas are for, as a key: locations, language and network. */
function marketOf(locations, language, network) {
  return `locations:${[...locations].sort((a, b) => Number(a) - Number(b)).join(",") || "all"};language:${language || "all"};network:${network}`;
}

/** Google's idea, as a row of `ga_keyword_ideas`. */
function ideaOf(result, currency) {
  const m = result.keywordIdeaMetrics || {};
  const months = (m.monthlySearchVolumes || []).map((v) => ({
    month: `${v.year}-${String(monthNumber(v.month)).padStart(2, "0")}`,
    searches: int(v.monthlySearches),
  }));
  return {
    text: String(result.text || "").trim(),
    avg_monthly_searches: int(m.avgMonthlySearches),
    monthly_searches: months,
    competition: m.competition && !["UNSPECIFIED", "UNKNOWN"].includes(m.competition) ? m.competition : null,
    competition_index: int(m.competitionIndex),
    low_bid_micros: int(m.lowTopOfPageBidMicros),
    high_bid_micros: int(m.highTopOfPageBidMicros),
    average_cpc_micros: int(m.averageCpcMicros),
    currency: currency || null,
    close_variants: Array.isArray(result.closeVariants) ? result.closeVariants : [],
    concepts: ((result.keywordAnnotations && result.keywordAnnotations.concepts) || []).map((c) => ({ name: c.name, group: c.conceptGroup ? c.conceptGroup.name || null : null })),
  };
}
const MONTH_NAMES = ["JANUARY", "FEBRUARY", "MARCH", "APRIL", "MAY", "JUNE", "JULY", "AUGUST", "SEPTEMBER", "OCTOBER", "NOVEMBER", "DECEMBER"];
const monthNumber = (name) => MONTH_NAMES.indexOf(String(name)) + 1;

/** The request for ideas a search asks for. */
async function ideasRequest(db, settings, search) {
  const keywords = linesOf(search.keywords);
  if (keywords.length > MAX_SEEDS) throw refused(`Give at most ${MAX_SEEDS} seed keywords, not ${keywords.length}`);
  for (const k of keywords) if (k.length > 80) throw refused(`A seed keyword is at most 80 characters: ${JSON.stringify(k)}`);
  let url = null;
  if (has(search, "brief")) url = await briefPage(db, settings, String(search.brief));
  else if (has(search, "url")) url = pageOf(search.url);
  if (!keywords.length && !url) throw refused("Give seed keywords, a landing page or a brief to find ideas from");
  const locations = idsOf(search.locations, "Locations");
  if (locations.length > MAX_LOCATIONS) throw refused(`Google takes at most ${MAX_LOCATIONS} locations for ideas, not ${locations.length}`);
  const languages = idsOf(search.language, "Languages");
  if (languages.length > 1) throw refused("Keyword ideas are for one language: give one, or none for every language");
  const network = has(search, "network") ? String(search.network).trim().toLowerCase() : "search";
  if (!NETWORKS[network]) throw refused(`The network is search or search_and_partners, not ${JSON.stringify(search.network)}`);
  const body = {
    ...(keywords.length && url ? { keywordAndUrlSeed: { url, keywords } } : keywords.length ? { keywordSeed: { keywords } } : { urlSeed: { url } }),
    geoTargetConstants: locations.map((id) => `geoTargetConstants/${id}`),
    ...(languages.length ? { language: `languageConstants/${languages[0]}` } : {}),
    keywordPlanNetwork: NETWORKS[network],
    includeAdultKeywords: false,
    pageSize: IDEAS,
  };
  return { body, market: marketOf(locations, languages[0], NETWORKS[network]), locations: locations.map(Number), language: languages.length ? Number(languages[0]) : null, network: NETWORKS[network], seeds: [...keywords, ...(url ? [url] : [])] };
}

/** Ideas found: kept per client (one row per words and market), and the closest on the search's row. */
async function keepIdeas(db, client, search, request, results, account, now) {
  const kept = [];
  const seen = new Set();
  for (const r of results.slice(0, IDEAS)) {
    const idea = ideaOf(r, account.currency);
    const key = idea.text.toLowerCase();
    if (!idea.text || seen.has(key)) continue;
    seen.add(key);
    const row = {
      ...idea,
      locations: request.locations,
      language: request.language,
      network: request.network,
      search: search.id,
      seeds: request.seeds.join("\n"),
      found_at: iso(now),
    };
    const was = await db.ga_keyword_ideas.where({ client, text: idea.text, market: request.market }).first();
    if (was) await db.ga_keyword_ideas.where({ id: was.id }).update(row);
    else await db.ga_keyword_ideas.insert({ client, market: request.market, ...row });
    kept.push(idea);
  }
  return kept;
}

async function ideas(db, context, settings, search, account, client, cfg, now) {
  const request = await ideasRequest(db, settings, search);
  const json = await ask(context, account, cfg, "generateKeywordIdeas", request.body);
  const kept = await keepIdeas(db, client, search, request, (json && json.results) || [], account, now);
  return {
    results: {
      ideas: kept.length,
      total: int(json && json.totalSize),
      currency: account.currency || null,
      market: request.market,
      closest: kept.slice(0, SHOWN).map((i) => ({ text: i.text, avg_monthly_searches: i.avg_monthly_searches, competition: i.competition, low_bid_micros: i.low_bid_micros, high_bid_micros: i.high_bid_micros })),
    },
    said: kept.length ? `${plural(kept.length, "idea", "ideas")} kept in Google ads keyword ideas` : "Google had no ideas for these seeds",
  };
}

//
// Keyword forecasts (GA14.1)
//

/** Bidding as a forecast takes it. */
function biddingOf(bidding, budget, maxCpc) {
  const b = String(bidding || "MAXIMIZE_CLICKS").toUpperCase();
  if (!BIDDING.includes(b)) throw refused(`A forecast's bidding is ${BIDDING.join(", ")}, not ${JSON.stringify(bidding)}`);
  if (!(budget > 0)) throw refused("A forecast needs a daily budget");
  if (b === "MANUAL_CPC") {
    if (!(maxCpc > 0)) throw refused("A forecast with MANUAL_CPC needs the highest cost per click");
    return { manualCpcBiddingStrategy: { maxCpcBidMicros: String(maxCpc), dailyBudgetMicros: String(budget) } };
  }
  if (b === "MAXIMIZE_CLICKS") return { maximizeClicksBiddingStrategy: { dailyTargetSpendMicros: String(budget), ...(maxCpc > 0 ? { maxCpcBidCeilingMicros: String(maxCpc) } : {}) } };
  return { maximizeConversionsBiddingStrategy: { dailyTargetSpendMicros: String(budget) } };
}

/** The campaign a forecast is of: a Search launch's ad groups and keywords, or the row's keywords. */
async function forecastCampaign(db, search, launch) {
  const L = launchesModule();
  if (launch) {
    if (launch.type !== "search") throw refused(`A keyword forecast is for a Search launch, and this one is ${launch.type}`);
    const groups = await L.allRows(db.ga_launch_groups, { launch: launch.id });
    const keywords = (await L.allRows(db.ga_launch_keywords, { launch: launch.id })).filter((k) => !k.negative && has(k, "group"));
    const adGroups = groups
      .map((g) => ({ keywords: keywords.filter((k) => k.group === g.id).map((k) => ({ text: String(k.text).trim(), matchType: MATCH_TYPES.includes(k.match_type) ? k.match_type : "PHRASE" })) }))
      .filter((g) => g.keywords.length);
    if (!adGroups.length) throw refused("The launch has no keywords to forecast");
    return {
      adGroups,
      keywords: adGroups.reduce((n, g) => n + g.keywords.length, 0),
      bidding: biddingOf(has(search, "bidding") ? search.bidding : launch.bidding, int(search.daily_budget_micros) ?? int(launch.daily_budget_micros), int(search.max_cpc_micros) ?? int(launch.max_cpc_micros)),
      locations: idsOf(has(search, "locations") ? search.locations : launch.locations, "Locations"),
      languages: idsOf(has(search, "language") ? search.language : launch.languages, "Languages"),
    };
  }
  const words = linesOf(search.keywords);
  if (!words.length) throw refused("Give the keywords to forecast, or a Search launch");
  for (const k of words) if (k.length > 80) throw refused(`A keyword is at most 80 characters: ${JSON.stringify(k)}`);
  const matchType = String(search.match_type || "PHRASE").toUpperCase();
  if (!MATCH_TYPES.includes(matchType)) throw refused(`The match type is EXACT, PHRASE or BROAD, not ${JSON.stringify(search.match_type)}`);
  return {
    adGroups: [{ keywords: words.map((text) => ({ text, matchType })) }],
    keywords: words.length,
    bidding: biddingOf(search.bidding, int(search.daily_budget_micros), int(search.max_cpc_micros)),
    locations: idsOf(search.locations, "Locations"),
    languages: idsOf(search.language, "Languages"),
  };
}

async function forecast(db, context, search, launch, account, cfg, now) {
  const campaign = await forecastCampaign(db, search, launch);
  const period = periodOf(account, launch, search.days, MAX_FORECAST_DAYS, now);
  const body = {
    campaign: {
      biddingStrategy: campaign.bidding,
      geoTargetConstants: campaign.locations.map((id) => `geoTargetConstants/${id}`),
      languageConstants: campaign.languages.map((id) => `languageConstants/${id}`),
      adGroups: campaign.adGroups,
    },
    forecastPeriod: { startDate: period.start, endDate: period.end },
  };
  const json = await ask(context, account, cfg, "generateKeywordForecastMetrics", body);
  const m = (json && json.campaignForecastMetrics) || {};
  const results = {
    from: period.start,
    to: period.end,
    days: period.days,
    keywords: campaign.keywords,
    currency: account.currency || null,
    cost_micros: int(m.costMicros),
    clicks: num(m.clicks),
    conversions: num(m.conversions),
    average_cpc_micros: int(m.averageCpcMicros),
    average_cpa_micros: int(m.averageCpaMicros),
  };
  const got = results.clicks !== null ? `${Math.round(results.clicks)} clicks` : results.conversions !== null ? `${Math.round(results.conversions * 10) / 10} conversions` : "nothing";
  return { results, said: `From ${period.start} to ${period.end}: ${got} for ${results.cost_micros === null ? "no cost" : `${(results.cost_micros / 1e6).toFixed(2)} ${results.currency || ""}`.trim()}, as Google forecasts` };
}

//
// Reach forecasts (GA14.2)
//

/** A point of Google's reach curve, as the module keeps it. */
function pointOf(p) {
  const f = p.forecast || {};
  return {
    cost_micros: int(p.costMicros),
    on_target_reach: int(f.onTargetReach),
    total_reach: int(f.totalReach),
    impressions: int(f.totalImpressions),
    on_target_impressions: int(f.onTargetImpressions),
    clicks: int(f.clicks),
    conversions: num(f.conversions),
  };
}

async function reachForecast(db, context, search, launch, account, cfg, now) {
  const L = launchesModule();
  if (!launch) throw refused("A reach forecast is of a Demand Gen launch: name it");
  if (launch.type === "display") throw refused("Google gives no reach forecast for a Display campaign: its reach planner plans Demand Gen and video campaigns only");
  if (launch.type !== "demand_gen") throw refused(`A reach forecast is for a Demand Gen launch, and this one is ${launch.type}`);
  const locations = idsOf(has(search, "locations") ? search.locations : launch.locations, "Locations");
  if (!locations.length) throw refused("The reach planner needs the launch's locations: give it one (all in one country)");
  const daily = int(search.daily_budget_micros) ?? int(launch.daily_budget_micros);
  if (!(daily > 0)) throw refused("A reach forecast needs the launch's daily budget");
  const period = periodOf(account, launch, search.days, MAX_REACH_DAYS, now);
  const rate = num(search.conversion_rate);
  if (rate !== null && !(rate > 0 && rate < 1)) throw refused(`The conversion rate is a fraction between 0 and 1, like 0.02 for 2%, not ${search.conversion_rate}`);
  const product = launch.bidding === "MAXIMIZE_CONVERSIONS" && rate !== null ? "DEMAND_GEN_MAX_CONVERSIONS" : "DEMAND_GEN_MAX_CLICKS";
  const customer = gads.customerOf(account.customer_id);
  const segments = (await L.allRows(db.ga_launch_targets, { launch: launch.id })).filter((t) => t.kind === "segment" && !t.negative && /^[1-9][0-9]*$/.test(String(t.google_id ?? "").trim()));
  const interests = [...new Set(segments.map((t) => String(t.google_id).trim()))];
  const budget = daily * period.days;
  const body = {
    campaignDuration: { dateRange: { startDate: period.start, endDate: period.end } },
    ...(account.currency ? { currencyCode: account.currency } : {}),
    plannedProducts: [{ plannableProductCode: product, budgetMicros: String(budget), ...(rate !== null ? { conversionRate: rate } : {}) }],
    targeting: {
      plannableLocationIds: locations,
      ...(interests.length ? { audienceTargeting: { userInterest: interests.map((id) => ({ userInterestCategory: `customers/${customer}/userInterests/${id}` })) } } : {}),
    },
  };
  const json = await ask(context, account, cfg, "generateReachForecast", body);
  const points = (((json && json.reachCurve) || {}).reachForecasts || []).map(pointOf);
  // The point the budget buys: the dearest within it (Google's curve ends at the budget, or before
  // it when there are not enough people to spend it on).
  const within = points.filter((p) => p.cost_micros !== null && p.cost_micros <= budget).sort((a, b) => a.cost_micros - b.cost_micros);
  const at = within[within.length - 1] || null;
  const size = (json && json.onTargetAudienceMetrics) || {};
  const results = {
    from: period.start,
    to: period.end,
    days: period.days,
    product,
    segments: interests.length,
    currency: account.currency || null,
    budget_micros: budget,
    audience_size: { youtube: int(size.youtubeAudienceSize), census: int(size.censusAudienceSize) },
    forecast: at,
    curve: points,
  };
  const reachSaid = at && at.on_target_reach !== null ? `about ${at.on_target_reach} people of the audience reached` : "no reach Google would forecast (too few people)";
  return { results, said: `From ${period.start} to ${period.end}: ${reachSaid}${results.audience_size.youtube !== null ? `, of ${results.audience_size.youtube} on YouTube` : ""}, as Google forecasts` };
}

//
// The service's part
//

/** Answer one search: `{ status, results, problem }` on its row. Google's passing errors are thrown. */
async function answer(db, context, settings, search, reach, now) {
  const done = (values) => db.ga_keyword_searches.where({ id: search.id }).update({ answered_at: iso(now), ...values });
  const fail = (problem, more = {}) => done({ status: "failed", problem, ...more });
  const kind = String(search.kind || "ideas");
  if (!KINDS.includes(kind)) return await fail(`A search is for ideas, a forecast or reach, not ${JSON.stringify(search.kind)}`);
  const launch = has(search, "launch") ? await db.ga_launches.where({ id: search.launch }).first() : null;
  if (has(search, "launch") && !launch) return await fail(`There is no launch ${search.launch}`);
  if (kind === "ideas" && launch) return await fail("Ideas come from seed keywords, a landing page or a brief, not a launch: a launch is for a forecast");
  const access = accessProblem(settings, kind);
  if (access) return await fail(access);
  const account = await accountFor(db, search, launch, reach);
  if (!account) return await fail("The module does not read an account for this search: it needs a client with an account, an enabled connection, and to be open");
  const client = has(search, "client") ? search.client : launch && has(launch, "client") ? launch.client : account.client;
  if (client === null || client === undefined) return await fail("Name the client the search is for");
  if (launch && has(launch, "client") && launch.client !== client) return await fail("The launch is another client's");
  if (account.client !== client) return await fail("The account is another client's");
  const cfg = reach.cfg(account);
  try {
    const run = kind === "ideas" ? ideas(db, context, settings, search, account, client, cfg, now) : kind === "forecast" ? forecast(db, context, search, launch, account, cfg, now) : reachForecast(db, context, search, launch, account, cfg, now);
    const out = await run;
    return await done({ status: "done", problem: null, client, account: account.id, results: out.results, result: out.said });
  } catch (e) {
    if (e.refused) return await fail(e.message, { client, account: account.id });
    // Google's refusal for the access level, or another of Google's errors about the request: said, not tried again.
    if (!passing(e)) return await fail(said(e), { client, account: account.id });
    throw e;
  }
}

/** Every search not yet answered. Google's quota leaves a search waiting; other failures are written on it. */
async function answerSearches(db, context, settings, reach, now) {
  for (const search of await db.ga_keyword_searches.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows()) {
    if (context.stopped()) return { more: true };
    const key = `keywords:${search.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    try {
      await answer(db, context, settings, search, reach, now);
      context.waits.delete(key);
    } catch (e) {
      if (passing(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ga_keyword_searches.where({ id: search.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else {
        context.log.error(`google-ads: could not answer the keyword search ${search.id}: ${said(e)}`);
        await db.ga_keyword_searches.where({ id: search.id }).update({ status: "failed", answered_at: iso(now), problem: said(e) });
      }
    }
  }
  return { more: false };
}

module.exports = {
  KINDS,
  IDEAS,
  GAP_MS,
  accessProblem,
  marketOf,
  ideaOf,
  ideasRequest,
  biddingOf,
  periodOf,
  answer,
  answerSearches,
};
