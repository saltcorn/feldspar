// **Rules** (TODO-google-ads GA13.1, GA13.2, GA13.4): what the guidance service looks for in the
// mirror, the results by day and the results next to spend, and the alerts it raises. Meta ads'
// `rules.js` (MA9) is the model. Rules suggest; they never act (GA13.4): nothing here calls Google,
// and an alert's `details` say what a person might do (`suggest`) and, where one of the module's
// actions would do it, which (`action`), on what (`resource_name`) and with what (`payload`), for
// a person to run or for the agency's own trigger on `ga_alerts`.
//
// `ga_rules` has a row per kind for all clients, made on the service's first pass with the kind's
// thresholds, and may have a row per kind for one client, which wins for that client. A threshold a
// client's row leaves out is the all-clients row's, and one neither gives is the default; a
// client's row's On and Email are its own. A rule switched off raises nothing, and its open alerts
// end. Email off keeps its alerts out of the emails (GA13.3).
//
// Some kinds are raised by the other services (the health service's account, billing and credential
// alerts, the tracking service's tagging and conversion alerts, a launch that failed); their rows are
// here so their emails can be switched off. Turning one of those off does not stop it being raised:
// the problem is still written on the row it concerns.
//
// Days are the accounts' days (decision 9), compared with today's UTC date, so a rule may see a day
// late or early by the hours between them. The rules that add up days leave today out: it is not over.
// Money is compared only in the client's currency (or the account's, for a client without one);
// rows in another are left out, and the message says so where it matters.

"use strict";

const alerts = require("./alerts.js");
const { allRows, byColumn, addDays } = require("./daily.js");
const { API_VERSION, API_SUNSETS, settingsOf } = require("./settings.js");

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const MICROS = 1e6;
const iso = (ms) => new Date(ms).toISOString();
const today = (now) => iso(now).slice(0, 10);
const asDay = (v) => (v instanceof Date ? v.toISOString() : v ? String(v) : "").slice(0, 10) || null;
const num = (v) => (v === undefined || v === null || v === "" || !Number.isFinite(Number(v)) ? 0 : Number(v));
const has = (v) => v !== undefined && v !== null && v !== "";
const round = (n, places = 2) => Math.round(n * 10 ** places) / 10 ** places;
const money = (n, currency) => `${round(n).toFixed(2)}${currency ? ` ${currency}` : ""}`;
const pct = (share) => `${round(share * 100, 1)}%`;
const upper = (v) => String(v ?? "").trim().toUpperCase();
const parsed = (v) => {
  if (typeof v !== "string") return v;
  try {
    return JSON.parse(v);
  } catch {
    return null;
  }
};
const list = (v) => (Array.isArray(parsed(v)) ? parsed(v) : []);

/** A results row from a newer read that is still being rewritten is no older than this: an account
 * whose results were read longer ago is not said to be spending nothing (Explorer access reads
 * them every three hours). */
const RESULTS_FRESH_MS = 4 * HOUR_MS;

/** Statuses that say a campaign, ad group, ad or keyword is not meant to serve now. */
const STOPPED = new Set(["PAUSED", "REMOVED", "ENDED", "PENDING"]);

/**
 * The built-in kinds (GA13.2), with their thresholds and what they watch. A kind with `elsewhere`
 * is raised by another service and is here for its email.
 */
const KINDS = {
  budget_limited: {
    about:
      "A campaign limited by its budget on some of the last days that converts below the client's target cost per conversion (or above its target return on ad spend): a candidate for more budget.",
    thresholds: { days: 7, limited_days: 3, min_conversions: 3 },
  },
  rank_lost: {
    about: "A campaign that lost a large share of the impressions it could have had to its ad rank (its bids and quality) over the last days.",
    thresholds: { days: 7, lost_pct: 30, min_impressions: 1000 },
  },
  low_quality_keyword: {
    about: "A keyword on, with a low quality score, that spent over the last days.",
    thresholds: { max_quality_score: 4, days: 30, min_spend: 20 },
  },
  ad_refused: {
    about: "An ad Google's policy review disapproved, or approved with limits (in some places only, or not to everyone), with the policy topics Google gave.",
    thresholds: {},
  },
  no_conversions: {
    about: "A campaign on that had clicks but no conversion, by Google's count or Visits', over the last days.",
    thresholds: { days: 14, min_clicks: 50 },
  },
  search_term: {
    about:
      "A search term of the last days worth adding as a keyword (it converted) or as a negative (clicks and no conversion), each a suggestion a person accepts with google_ads_add_keyword or google_ads_add_negative.",
    thresholds: { days: 30, add_conversions: 2, exclude_clicks: 20 },
  },
  ad_strength: {
    about: "An ad or Performance Max asset group on whose ad strength Google rates poor: more and more varied headlines, descriptions and pictures would help.",
    thresholds: {},
  },
  cost_above_target: {
    about: "A campaign whose cost per conversion over the last days was above the client's target, by Google's count (Visits' is given beside it).",
    thresholds: { days: 7, over_pct: 0, min_spend: 0 },
  },
  pacing: {
    about: "A client's spend this calendar month against its monthly spend limit: passed, or on course to pass it.",
    thresholds: { warn_at_pct: 100 },
  },
  not_spending: {
    about: "A campaign that is on, started before the last days, that has spent nothing in them.",
    thresholds: { days: 2 },
  },
  auto_applied: {
    about: "An account with Google's auto-applied recommendations on, which change its campaigns without a person here (decision 13). Turn them off in Google Ads.",
    thresholds: {},
  },
  landing_page: {
    about: "An ad or asset group that runs to a landing page that is not published, retired, refused or past its last day, or not its brief's live address.",
    thresholds: {},
  },
  api_version: {
    about: "The Google Ads API version the module calls is near the end Google set for it (decision 14): move to the next one, as the README says.",
    thresholds: { days_before: 90 },
  },
  credentials: { about: "A connection whose credentials Google refuses. Raised by the health service.", thresholds: {}, elsewhere: true },
  access_level: { about: "A connection whose Cloud project's access reaches test accounts only. Raised by the health service.", thresholds: {}, elsewhere: true },
  reach: { about: "A connection that reaches no Google Ads account. Raised by the health service.", thresholds: {}, elsewhere: true },
  manager: { about: "A connection that does not reach the manager account of the settings. Raised by the health service.", thresholds: {}, elsewhere: true },
  lists_refused: { about: "A list of accounts Google would not give a connection. Raised by the health service.", thresholds: {}, elsewhere: true },
  account_status: { about: "An account Google suspended, cancelled or closed. Raised by the health service.", thresholds: {}, elsewhere: true },
  billing: { about: "An account without billing set up. Raised by the health service.", thresholds: {}, elsewhere: true },
  manager_client: { about: "A manager account given a client. Raised by the health service.", thresholds: {}, elsewhere: true },
  account_read: { about: "An account whose settings could not be read. Raised by the health service.", thresholds: {}, elsewhere: true },
  unreachable: { about: "An account no connection reaches any more. Raised by the health service.", thresholds: {}, elsewhere: true },
  tracking: { about: "An account not tagged for Visits: auto-tagging off, or a final URL suffix or tracking template wrong. Raised by the tracking service.", thresholds: {}, elsewhere: true },
  conversions: { about: "A conversion action Visits sends to missing, of the wrong kind or not primary, or a campaign bidding on nothing. Raised by the tracking service.", thresholds: {}, elsewhere: true },
  launch_failed: { about: "A launch that was not published or turned on. Raised by the launches service.", thresholds: {}, elsewhere: true },
};

/** Make the all-clients row of each kind that has none. */
async function seedRules(db) {
  const have = new Set((await allRows(db.ga_rules, { client: null })).map((r) => r.kind));
  for (const [kind, k] of Object.entries(KINDS)) {
    if (have.has(kind)) continue;
    await db.ga_rules.insert({ kind, client: null, enabled: true, email: true, thresholds: { ...k.thresholds }, about: k.about });
  }
}

/** The thresholds of `kind` over the rows of the chain (all clients, then the client's), with each row's problem. */
function thresholdsOf(kind, rows) {
  const out = { ...KINDS[kind].thresholds };
  const problems = new Map();
  for (const row of rows) {
    const given = parsed(row.thresholds) || {};
    const wrong = [];
    for (const [name, value] of Object.entries(given)) {
      if (!(name in out)) wrong.push(`${name} is not a threshold of ${kind} (it has ${Object.keys(out).join(", ") || "none"})`);
      else if (value === null || value === "") continue;
      else if (!Number.isFinite(Number(value)) || Number(value) < 0) wrong.push(`${name} must be a number, not ${JSON.stringify(value)}`);
      else out[name] = Number(value);
    }
    problems.set(row.id, wrong.length ? wrong.join("; ") : null);
  }
  return { thresholds: out, problems };
}

/**
 * The rules as they apply: `ruleFor(kind, client)` is `{ enabled, email, thresholds }`, the client's
 * row over the all-clients row over the defaults. Writes a threshold that is not a number on the
 * row as its `problem` (the default is used meanwhile), and a kind that is none.
 */
async function loadRules(db) {
  const rows = await allRows(db.ga_rules);
  const fixes = new Map();
  const cache = new Map();
  const ruleFor = (kind, client) => {
    const key = `${kind} ${client ?? ""}`;
    if (cache.has(key)) return cache.get(key);
    if (!KINDS[kind]) return { enabled: true, email: true, thresholds: {} };
    const all = rows.find((r) => r.kind === kind && !has(r.client));
    const own = has(client) ? rows.find((r) => r.kind === kind && r.client === client) : null;
    const { thresholds, problems } = thresholdsOf(kind, [all, own].filter(Boolean));
    for (const [id, p] of problems) fixes.set(id, p);
    const pick = (field) => (own && own[field] !== null && own[field] !== undefined ? !!own[field] : all ? all[field] !== false : true);
    const rule = { enabled: pick("enabled"), email: pick("email"), thresholds };
    cache.set(key, rule);
    return rule;
  };
  for (const r of rows) if (KINDS[r.kind]) ruleFor(r.kind, r.client ?? null);
  for (const r of rows) {
    const problem = KINDS[r.kind] ? fixes.get(r.id) ?? null : `${r.kind} is not a kind of rule: ${Object.keys(KINDS).join(", ")}`;
    if ((r.problem || null) !== problem) await db.ga_rules.where({ id: r.id }).update({ problem });
  }
  return { ruleFor };
}

/** What the checks read once: the accounts with a client and the clients. */
async function worldOf(db) {
  const accounts = (await allRows(db.ga_accounts)).filter((a) => has(a.client) && !a.is_manager);
  const byId = new Map(accounts.map((a) => [a.id, a]));
  const clients = await byColumn(db.ga_clients, "id", accounts.map((a) => a.client));
  /** The currency money of `account` is compared in: its client's, or its own. */
  const currencyOf = (account) => clients.get(account.client)?.currency || account.currency || null;
  return { accounts, byId, clients, currencyOf };
}

/** Whether a mirrored object is at Google and meant to serve: enabled, and not stopped by Google. */
const live = (o) => !!o && o.at_google !== false && upper(o.status) === "ENABLED" && !STOPPED.has(upper(o.primary_status));

/** Rows of `table` of the accounts with a client, whose day is from `from` (and before `to`, when given). */
async function daysOf(table, world, from, to = null) {
  const where = { day: to ? { gte: from, lt: to } : { gte: from } };
  return (await allRows(table, where)).filter((r) => world.byId.has(r.account)).map((r) => ({ ...r, day: asDay(r.day) }));
}

/** The campaigns at Google of the accounts with a client, by id. */
async function campaignsOf(db, world) {
  return new Map((await allRows(db.ga_campaigns, { at_google: true })).filter((c) => world.byId.has(c.account)).map((c) => [c.id, c]));
}

/** The longest of a threshold over the clients whose rule is on. */
const longest = (world, ruleOf, name, least = 0) =>
  Math.max(least, ...[...world.clients.keys()].filter((c) => ruleOf(c).enabled).map((c) => num(ruleOf(c).thresholds[name])));

/** A campaign's days added up from `from` to before `to`, in the currency `currency` (others left out). */
function sumDays(rows, from, to, currency) {
  const out = { cost: 0, clicks: 0, impressions: 0, conversions: 0, value: 0, days: new Set(), other: new Set() };
  for (const r of rows) {
    if (r.day < from || r.day >= to) continue;
    if (currency && r.currency && r.currency !== currency) {
      out.other.add(r.currency);
      continue;
    }
    out.cost += num(r.cost_micros) / MICROS;
    out.clicks += num(r.clicks);
    out.impressions += num(r.impressions);
    out.conversions += num(r.conversions);
    out.value += num(r.conversions_value);
    out.days.add(r.day);
  }
  return out;
}

/** Group rows by a key. */
function groupBy(rows, keyOf) {
  const out = new Map();
  for (const r of rows) {
    const k = keyOf(r);
    if (k === null || k === undefined) continue;
    if (!out.has(k)) out.set(k, []);
    out.get(k).push(r);
  }
  return out;
}

/** What Visits counted for each campaign (by Google's id) from `from` to before `to`: conversions and revenue. */
async function visitsByCampaign(db, world, from, to) {
  const out = new Map();
  for (const r of await daysOf(db.ga_daily, world, from, to)) {
    if (!r.campaign_id) continue;
    const v = out.get(r.campaign_id) || { conversions: 0, revenue: 0, visits: 0 };
    v.conversions += num(r.conversions);
    v.revenue += num(r.revenue);
    v.visits += num(r.visits);
    out.set(r.campaign_id, v);
  }
  return out;
}

const nameOf = (o, what) => `${what} ${o.name || o.text || o.google_id || o.resource_name}`;

/**
 * The checks. Each answers the alerts it sees as `[{ object, message, client, account, details }]`,
 * given `ruleOf(client)`; a client whose rule is off is skipped. `object` is the resource name of
 * what the alert is about, where there is one.
 */
const CHECKS = {
  // Limited by budget on at least `limited_days` of the last `days` (before today), with at least
  // `min_conversions` conversions in them and a cost per conversion below the client's target (or a
  // return on ad spend above it).
  async budget_limited(db, world, ruleOf, now) {
    const day = today(now);
    const span = longest(world, ruleOf, "days");
    if (!span) return [];
    const campaigns = await campaignsOf(db, world);
    const rows = groupBy(await daysOf(db.ga_campaign_days, world, addDays(day, -span), day), (r) => r.campaign);
    const out = [];
    for (const [id, days] of rows) {
      const c = campaigns.get(id);
      if (!live(c)) continue;
      const account = world.byId.get(c.account);
      const client = world.clients.get(account.client);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const cpaTarget = has(client.target_cpa_micros) ? num(client.target_cpa_micros) / MICROS : null;
      const roasTarget = has(client.target_roas) ? num(client.target_roas) : null;
      if (cpaTarget === null && roasTarget === null) continue;
      const { days: n, limited_days, min_conversions } = rule.thresholds;
      const from = addDays(day, -n);
      const currency = world.currencyOf(account);
      const sum = sumDays(days, from, day, currency);
      const limited = days.filter((r) => r.day >= from && r.budget_limited === true).length;
      if (limited < limited_days || sum.conversions < Math.max(min_conversions, 1) || sum.cost <= 0) continue;
      const cpa = sum.cost / sum.conversions;
      const roas = sum.value / sum.cost;
      let why = null;
      if (cpaTarget !== null && cpa < cpaTarget) why = `${money(cpa, currency)} a conversion against ${client.name}'s target of ${money(cpaTarget, currency)}`;
      else if (cpaTarget === null && roasTarget !== null && roas > roasTarget) why = `a return on ad spend of ${round(roas)} against ${client.name}'s target of ${roasTarget}`;
      if (!why) continue;
      out.push({
        object: c.resource_name,
        client: account.client,
        account: account.id,
        message: `The campaign ${c.name || c.google_id} was limited by its budget on ${limited} of the last ${n} days, and converts well (${why}): a candidate for more budget`,
        details: {
          days: n, limited_days: limited, cost: round(sum.cost), conversions: round(sum.conversions), cost_per_conversion: round(cpa), roas: round(roas), currency,
          suggest: "Raise its daily budget, within the client's limits",
          action: "google_ads_set_budget", resource_name: c.resource_name, payload: { resource_name: c.resource_name },
        },
      });
    }
    return out;
  },

  // Impression share lost to rank: the mean of the days' share lost to rank (Search, or Display for
  // a campaign without Search's) over the last `days`, at least `lost_pct`, over `min_impressions`.
  async rank_lost(db, world, ruleOf, now) {
    const day = today(now);
    const span = longest(world, ruleOf, "days");
    if (!span) return [];
    const campaigns = await campaignsOf(db, world);
    const rows = groupBy(await daysOf(db.ga_campaign_days, world, addDays(day, -span), day), (r) => r.campaign);
    const out = [];
    for (const [id, days] of rows) {
      const c = campaigns.get(id);
      if (!live(c)) continue;
      const account = world.byId.get(c.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const { days: n, lost_pct, min_impressions } = rule.thresholds;
      const from = addDays(day, -n);
      const mine = days.filter((r) => r.day >= from);
      const impressions = mine.reduce((s, r) => s + num(r.impressions), 0);
      if (impressions < min_impressions) continue;
      const mean = (field) => {
        const seen = mine.filter((r) => has(r[field]));
        return seen.length ? seen.reduce((s, r) => s + num(r[field]), 0) / seen.length : null;
      };
      const search = mean("search_rank_lost_impression_share");
      const [where, lost] = search !== null ? ["Search", search] : ["Display", mean("display_rank_lost_impression_share")];
      if (lost === null || lost * 100 < lost_pct) continue;
      out.push({
        object: c.resource_name,
        client: account.client,
        account: account.id,
        message:
          `The campaign ${c.name || c.google_id} lost ${pct(lost)} of the impressions it could have had on ${where} to its ad rank over the last ${n} days: ` +
          `its bids, or its ads' and landing pages' quality, keep it from showing`,
        details: { days: n, network: where, lost_share: round(lost, 4), impressions, suggest: "Look at its keywords' quality scores, its ads and its bids or target", resource_name: c.resource_name },
      });
    }
    return out;
  },

  // A keyword on, with a quality score of at most `max_quality_score`, that spent at least
  // `min_spend` over the last `days`.
  async low_quality_keyword(db, world, ruleOf, now) {
    const day = today(now);
    const span = longest(world, ruleOf, "days");
    if (!span) return [];
    const keywords = (await allRows(db.ga_keywords, { at_google: true })).filter((k) => world.byId.has(k.account) && live(k) && has(k.quality_score));
    if (!keywords.length) return [];
    const spend = groupBy(await daysOf(db.ga_keyword_days, world, addDays(day, -span), day), (r) => r.keyword);
    const out = [];
    for (const k of keywords) {
      const account = world.byId.get(k.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const { max_quality_score, days: n, min_spend } = rule.thresholds;
      if (num(k.quality_score) > max_quality_score) continue;
      const currency = world.currencyOf(account);
      const sum = sumDays(spend.get(k.id) || [], addDays(day, -n), day, currency);
      if (sum.cost < min_spend || sum.cost <= 0) continue;
      const parts = [
        ["expected click-through rate", k.expected_ctr],
        ["ad relevance", k.ad_relevance],
        ["landing page experience", k.landing_page_experience],
      ]
        .filter(([, v]) => upper(v) === "BELOW_AVERAGE")
        .map(([what]) => what);
      out.push({
        object: k.resource_name,
        client: account.client,
        account: account.id,
        message:
          `The keyword ${k.text}${k.match_type ? ` (${String(k.match_type).toLowerCase()})` : ""} has a quality score of ${k.quality_score} and spent ${money(sum.cost, currency)} in the last ${n} days` +
          (parts.length ? `: its ${parts.join(", ")} ${parts.length === 1 ? "is" : "are"} below average` : ""),
        details: {
          quality_score: num(k.quality_score), spend: round(sum.cost), currency, below_average: parts,
          suggest: "Make its ad group's ads and landing page closer to it, or pause it",
          action: "google_ads_pause", resource_name: k.resource_name, payload: { resource_name: k.resource_name },
        },
      });
    }
    return out;
  },

  // An ad at Google, not removed, that Google's review disapproved or approved with limits.
  async ad_refused(db, world, ruleOf) {
    const out = [];
    for (const ad of await allRows(db.ga_ads, { at_google: true })) {
      if (!world.byId.has(ad.account) || upper(ad.status) === "REMOVED") continue;
      const approval = upper(ad.approval_status);
      if (!["DISAPPROVED", "APPROVED_LIMITED", "AREA_OF_INTEREST_ONLY"].includes(approval)) continue;
      const account = world.byId.get(ad.account);
      if (!ruleOf(account.client).enabled) continue;
      const topics = list(ad.policy_topics).map((t) => (t && typeof t === "object" ? t.topic || t.name : t)).filter(Boolean);
      const why = ad.refused_because || (approval === "DISAPPROVED" ? "Disapproved, without Google saying why" : "Approved, limited");
      out.push({
        object: ad.resource_name,
        client: account.client,
        account: account.id,
        message: `${approval === "DISAPPROVED" ? "Google disapproved" : "Google limited"} the ad ${ad.name || ad.google_id}: ${why}`,
        details: {
          approval_status: approval, topics,
          suggest: approval === "DISAPPROVED" ? "Change the ad as Google's policy asks (a new ad), or ask for an exemption where Google allows one" : "Look at where Google limits it, and change it if it matters",
          action: "google_ads_pause", resource_name: ad.resource_name, payload: { resource_name: ad.resource_name },
        },
      });
    }
    return out;
  },

  // A campaign on with at least `min_clicks` clicks over the last `days` and no conversion, by
  // Google's count nor by Visits'.
  async no_conversions(db, world, ruleOf, now) {
    const day = today(now);
    const span = longest(world, ruleOf, "days");
    if (!span) return [];
    const campaigns = await campaignsOf(db, world);
    const rows = groupBy(await daysOf(db.ga_campaign_days, world, addDays(day, -span), day), (r) => r.campaign);
    const visitsFrom = new Map();
    const out = [];
    for (const [id, days] of rows) {
      const c = campaigns.get(id);
      if (!live(c)) continue;
      const account = world.byId.get(c.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const { days: n, min_clicks } = rule.thresholds;
      const from = addDays(day, -n);
      const sum = sumDays(days, from, day, null);
      if (sum.clicks < min_clicks || sum.conversions > 0) continue;
      if (!visitsFrom.has(from)) visitsFrom.set(from, await visitsByCampaign(db, world, from, day));
      const visits = visitsFrom.get(from).get(String(c.google_id)) || { conversions: 0, visits: 0 };
      if (visits.conversions > 0) continue;
      out.push({
        object: c.resource_name,
        client: account.client,
        account: account.id,
        message:
          `The campaign ${c.name || c.google_id} had ${sum.clicks} clicks in the last ${n} days and no conversion, by Google's count or Visits'` +
          ` (${visits.visits} visits): look at its landing page, its search terms and its conversion tracking`,
        details: { days: n, clicks: sum.clicks, visits: visits.visits, suggest: "Look at its landing page, its search terms and that its conversions are counted", resource_name: c.resource_name },
      });
    }
    return out;
  },

  // Search terms of the last `days`, of ad groups at Google, that are neither a keyword nor a
  // negative: one with at least `add_conversions` conversions is worth adding as a keyword; one
  // with at least `exclude_clicks` clicks and none, as a negative. Each is a suggestion.
  async search_term(db, world, ruleOf, now) {
    const day = today(now);
    const span = longest(world, ruleOf, "days");
    if (!span) return [];
    const rows = (await daysOf(db.ga_search_terms, world, addDays(day, -span), day)).filter((r) => upper(r.status || "NONE") === "NONE" && r.search_term);
    const groups = await byColumn(db.ga_ad_groups, "id", rows.map((r) => r.ad_group));
    const out = [];
    for (const [, terms] of groupBy(rows, (r) => `${r.group_id}\u0000${String(r.search_term).toLowerCase()}`)) {
      const first = terms[0];
      const account = world.byId.get(first.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const group = groups.get(first.ad_group);
      if (group && (group.at_google === false || upper(group.status) === "REMOVED")) continue;
      const { days: n, add_conversions, exclude_clicks } = rule.thresholds;
      const from = addDays(day, -n);
      const mine = terms.filter((r) => r.day >= from);
      if (!mine.length) continue;
      const currency = world.currencyOf(account);
      const sum = sumDays(mine, from, day, null);
      const latest = mine.reduce((a, b) => (b.day > a.day || (b.day === a.day && b.id > a.id) ? b : a));
      const where = group ? `the ad group ${group.name || group.google_id}` : `the ad group ${first.group_id}`;
      const figures = `${sum.clicks} clicks, ${round(sum.conversions)} conversions, ${money(sum.cost, latest.currency || currency)}`;
      let message = null;
      let details = null;
      if (add_conversions > 0 && sum.conversions >= add_conversions) {
        message = `The search term "${first.search_term}" brought conversions in ${where} (${figures} in the last ${n} days) and is not a keyword: add it`;
        details = { suggest: "Add it as an exact match keyword of its ad group", action: "google_ads_add_keyword", payload: { search_term: latest.id, match_type: "EXACT" } };
      } else if (exclude_clicks > 0 && sum.clicks >= exclude_clicks && sum.conversions === 0) {
        message = `The search term "${first.search_term}" had clicks but no conversion in ${where} (${figures} in the last ${n} days): add it as a negative`;
        details = { suggest: "Add it as an exact match negative of its ad group", action: "google_ads_add_negative", payload: { search_term: latest.id, match_type: "EXACT" } };
      }
      if (!message) continue;
      const parent = group?.resource_name || null;
      out.push({
        object: `search_term ${first.group_id} ${String(first.search_term).toLowerCase()}`,
        client: account.client,
        account: account.id,
        message,
        details: { ...details, search_term: first.search_term, clicks: sum.clicks, conversions: round(sum.conversions), cost: round(sum.cost), resource_name: parent },
      });
    }
    return out;
  },

  // Ads and asset groups on whose ad strength is POOR.
  async ad_strength(db, world, ruleOf) {
    const out = [];
    const items = [
      ...(await allRows(db.ga_ads, { at_google: true })).map((o) => ["ad", o]),
      ...(await allRows(db.ga_asset_groups, { at_google: true })).map((o) => ["asset group", o]),
    ];
    for (const [what, o] of items) {
      if (!world.byId.has(o.account) || !live(o) || upper(o.ad_strength) !== "POOR") continue;
      const account = world.byId.get(o.account);
      if (!ruleOf(account.client).enabled) continue;
      out.push({
        object: o.resource_name,
        client: account.client,
        account: account.id,
        message: `Google rates the ad strength of the ${nameOf(o, what)} poor: more headlines and descriptions, less alike${what === "asset group" ? ", and more pictures and videos" : ""}, would help it show`,
        details: { ad_strength: "POOR", suggest: what === "ad" ? "Make a new ad with more and more varied headlines and descriptions (an ad's text cannot change at Google)" : "Add headlines, descriptions, pictures and videos to it", resource_name: o.resource_name },
      });
    }
    return out;
  },

  // A campaign whose cost per conversion over the last `days` (Google's count) is above the client's
  // target by more than `over_pct`, with at least `min_spend` spent; with no conversion, when the
  // spend alone is above it.
  async cost_above_target(db, world, ruleOf, now) {
    const day = today(now);
    const targeted = [...world.clients.values()].filter((c) => has(c.target_cpa_micros) && ruleOf(c.id).enabled);
    if (!targeted.length) return [];
    const span = Math.max(1, ...targeted.map((c) => num(ruleOf(c.id).thresholds.days)));
    const campaigns = await campaignsOf(db, world);
    const rows = groupBy(await daysOf(db.ga_campaign_days, world, addDays(day, -span), day), (r) => r.campaign);
    const visitsFrom = new Map();
    const out = [];
    for (const [id, days] of rows) {
      const c = campaigns.get(id);
      if (!live(c)) continue;
      const account = world.byId.get(c.account);
      const client = world.clients.get(account.client);
      const rule = ruleOf(account.client);
      if (!rule.enabled || !has(client.target_cpa_micros)) continue;
      const { days: n, over_pct, min_spend } = rule.thresholds;
      if (!n) continue;
      const from = addDays(day, -n);
      const currency = world.currencyOf(account);
      const sum = sumDays(days, from, day, currency);
      if (sum.cost <= 0 || sum.cost < min_spend) continue;
      const target = num(client.target_cpa_micros) / MICROS;
      const limit = target * (1 + over_pct / 100);
      const cpa = sum.conversions > 0 ? sum.cost / sum.conversions : null;
      if (cpa === null ? sum.cost <= limit : cpa <= limit) continue;
      if (!visitsFrom.has(from)) visitsFrom.set(from, await visitsByCampaign(db, world, from, day));
      const visits = visitsFrom.get(from).get(String(c.google_id)) || { conversions: 0 };
      const byVisits = visits.conversions > 0 ? money(sum.cost / visits.conversions, currency) : "none counted";
      out.push({
        object: c.resource_name,
        client: account.client,
        account: account.id,
        message:
          `The campaign ${c.name || c.google_id} cost ${cpa === null ? `${money(sum.cost, currency)} with no conversion` : `${money(cpa, currency)} a conversion`} by Google's count in the last ${n} days, ` +
          `above ${client.name}'s target of ${money(target, currency)} (by Visits' count: ${byVisits})`,
        details: {
          days: n, cost: round(sum.cost), conversions: round(sum.conversions), cost_per_conversion: cpa === null ? null : round(cpa),
          visits_conversions: visits.conversions, target, currency,
          suggest: "Look at its keywords, search terms, ads and landing page, or lower its budget",
          action: "google_ads_set_budget", resource_name: c.resource_name, payload: { resource_name: c.resource_name },
        },
      });
    }
    return out;
  },

  // A client's spend this calendar month (the accounts' days), in its currency, against its
  // monthly limit: passed, or on course to pass `warn_at_pct` of it at the rate of the month's
  // days before today.
  async pacing(db, world, ruleOf, now) {
    const day = today(now);
    const month = `${day.slice(0, 7)}-01`;
    const rows = await daysOf(db.ga_campaign_days, world, month);
    const date = new Date(now);
    const daysInMonth = new Date(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0)).getUTCDate();
    const dayOfMonth = date.getUTCDate();
    const out = [];
    for (const [clientId, client] of world.clients) {
      const rule = ruleOf(clientId);
      if (!rule.enabled || !has(client.monthly_spend_limit_micros)) continue;
      const limit = num(client.monthly_spend_limit_micros) / MICROS;
      const mine = world.accounts.filter((a) => a.client === clientId);
      const currency = client.currency || [...new Set(mine.map((a) => a.currency).filter(Boolean))].join("") || null;
      const counted = mine.filter((a) => !currency || !a.currency || a.currency === currency);
      const left = mine.filter((a) => !counted.includes(a)).map((a) => a.name || a.customer_id);
      const ids = new Set(counted.map((a) => a.id));
      const theirs = rows.filter((r) => ids.has(r.account));
      const spent = theirs.reduce((n, r) => n + num(r.cost_micros), 0) / MICROS;
      const before = theirs.filter((r) => r.day < day).reduce((n, r) => n + num(r.cost_micros), 0) / MICROS;
      const projected = dayOfMonth > 1 ? (before / (dayOfMonth - 1)) * daysInMonth : null;
      const warnAt = (limit * rule.thresholds.warn_at_pct) / 100;
      let message = null;
      if (spent >= limit) message = `${client.name} has spent ${money(spent, currency)} this month, passing its monthly limit of ${money(limit, currency)}`;
      else if (projected !== null && projected >= warnAt) {
        message = `${client.name} is on course to spend about ${money(projected, currency)} this month, against its monthly limit of ${money(limit, currency)} (${money(spent, currency)} spent so far)`;
      }
      if (!message) continue;
      if (left.length) message += `. Not counted, in another currency: ${left.join(", ")}`;
      out.push({
        object: `client ${clientId} ${month.slice(0, 7)}`,
        client: clientId,
        message,
        details: { month: month.slice(0, 7), spent: round(spent), projected: projected === null ? null : round(projected), limit, currency, suggest: "Lower the budgets of the client's campaigns, or pause some", action: "google_ads_set_budget" },
      });
    }
    return out;
  },

  // A campaign on (Google may say it is not eligible: that is the point), started before the last
  // `days` days began and not ended, whose days from then (today included) have no spend, in an
  // account whose results were read lately.
  async not_spending(db, world, ruleOf, now) {
    const day = today(now);
    const campaigns = [...(await campaignsOf(db, world)).values()].filter((c) => c.at_google !== false && upper(c.status) === "ENABLED" && !STOPPED.has(upper(c.primary_status)));
    if (!campaigns.length) return [];
    const span = longest(world, ruleOf, "days", 1);
    const rows = groupBy(await daysOf(db.ga_campaign_days, world, addDays(day, -(span - 1))), (r) => r.campaign);
    const out = [];
    for (const c of campaigns) {
      const account = world.byId.get(c.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const read = account.results_recent_at ? Date.parse(account.results_recent_at) : 0;
      if (now - read > RESULTS_FRESH_MS) continue;
      const n = Math.max(1, rule.thresholds.days);
      const from = addDays(day, -(n - 1));
      if (!c.start_date || asDay(c.start_date) >= from) continue;
      if (c.end_date && asDay(c.end_date) < day) continue;
      const spent = (rows.get(c.id) || []).filter((r) => r.day >= from).reduce((s, r) => s + num(r.cost_micros), 0);
      if (spent > 0) continue;
      const serving = upper(c.primary_status);
      out.push({
        object: c.resource_name,
        client: account.client,
        account: account.id,
        message:
          `The campaign ${c.name || c.google_id} is on but has spent nothing since ${from}` +
          (serving && serving !== "ELIGIBLE" ? ` (Google says ${serving.toLowerCase().replace(/_/g, " ")})` : "") +
          ": look at its ads' review, its budget, its bids, its schedule and the account's billing",
        details: { since: from, primary_status: serving || null, reasons: list(c.primary_status_reasons), suggest: "Look at its ads' review and its serving status in Google Ads", resource_name: c.resource_name },
      });
    }
    return out;
  },

  // An account with auto-applied recommendations on (decision 13): the module never changes that.
  async auto_applied(db, world, ruleOf) {
    const out = [];
    for (const account of world.accounts) {
      const on = list(account.auto_applied_recommendations).filter((s) => !s || typeof s !== "object" || !s.status || upper(s.status) === "ENABLED");
      if (!on.length || !ruleOf(account.client).enabled) continue;
      const types = [...new Set(on.map((s) => (s && typeof s === "object" ? s.type : s)).filter(Boolean))].map((t) => String(t).toLowerCase().replace(/_/g, " "));
      out.push({
        object: account.customer_id,
        client: account.client,
        account: account.id,
        message:
          `The account ${account.name || account.customer_id} lets Google apply its recommendations by itself${types.length ? ` (${types.join(", ")})` : ""}, ` +
          `which changes its campaigns without a person here: turn them off in Google Ads, under Recommendations, Auto-apply`,
        details: { types, suggest: "Turn auto-apply off in Google Ads; the module does not change it" },
      });
    }
    return out;
  },

  // An ad or asset group that runs to a page with a problem (GA12.3's `ga_landing_pages`).
  async landing_page(db, world, ruleOf) {
    const pages = (await allRows(db.ga_landing_pages)).filter((p) => p.problem);
    if (!pages.length) return [];
    const ads = await byColumn(db.ga_ads, "id", pages.map((p) => p.ad));
    const groups = await byColumn(db.ga_asset_groups, "id", pages.map((p) => p.asset_group));
    const out = [];
    for (const p of pages) {
      const client = p.client ?? world.byId.get(p.account)?.client ?? null;
      if (!has(client) || !world.clients.has(client) || !ruleOf(client).enabled) continue;
      const o = p.level === "asset_group" ? groups.get(p.asset_group) : ads.get(p.ad);
      const what = p.level === "asset_group" ? "asset group" : "ad";
      out.push({
        object: o?.resource_name || p.object_key,
        client,
        account: p.account ?? null,
        message: `The ${what} ${p.name || p.google_id}${p.address ? `, to ${p.address}` : ""}: ${p.problem}`,
        details: {
          brief: p.brief ?? null, address: p.address ?? null,
          suggest: `Pause the ${what}, or publish its landing page again`,
          ...(o?.resource_name ? { action: "google_ads_pause", resource_name: o.resource_name, payload: { resource_name: o.resource_name } } : {}),
        },
      });
    }
    return out;
  },

  // The API version the settings call, within `days_before` days of the end Google set for it.
  async api_version(db, world, ruleOf, now, settings) {
    const rule = ruleOf(null);
    if (!rule.enabled) return [];
    const version = settings?.api_version || API_VERSION;
    const ends = API_SUNSETS[version];
    if (!ends) return [];
    const left = Math.ceil((Date.parse(`${ends}T00:00:00Z`) - now) / DAY_MS);
    if (left > rule.thresholds.days_before) return [];
    return [
      {
        object: `api ${version}`,
        client: null,
        message:
          left > 0
            ? `The Google Ads API version ${version} the module calls may be turned off by Google from ${ends}, in ${left} days: move to the next version, as the module's README says`
            : `The Google Ads API version ${version} the module calls may have been turned off by Google since ${ends}: move to the next version, as the module's README says`,
        details: { version, ends, days_left: left, suggest: "Upgrade the module, or set the API version in its settings once a newer one is supported" },
      },
    ];
  },
};

/**
 * Run every check and keep its alerts: raise what is seen, end what is no longer seen. Answers how
 * many each kind sees. `configuration` is the module's settings (the API version).
 */
async function evaluate(db, now = Date.now(), configuration = {}) {
  await seedRules(db);
  const { ruleFor } = await loadRules(db);
  const world = await worldOf(db);
  let settings = null;
  try {
    settings = settingsOf(configuration);
  } catch {
    settings = null;
  }
  const counts = {};
  for (const [kind, check] of Object.entries(CHECKS)) {
    const found = await check(db, world, (client) => ruleFor(kind, client), now, settings);
    const seen = new Set();
    for (const a of found) {
      if (seen.has(String(a.object))) continue;
      seen.add(String(a.object));
      await alerts.raise(db, { kind, ...a }, now);
    }
    for (const open of await allRows(db.ga_alerts, { kind, resolved_at: null })) {
      if (!seen.has(open.object)) await alerts.resolve(db, kind, open.object, now);
    }
    counts[kind] = seen.size;
  }
  return counts;
}

module.exports = { KINDS, CHECKS, seedRules, loadRules, evaluate };
