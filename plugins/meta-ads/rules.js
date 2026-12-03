// **Rules** (TODO-meta-ads MA9.1, MA9.2): what the guidance service looks for in the mirror, the
// history and the results, and the alerts it raises. Rules suggest; they never act (MA9.4): nothing
// here calls Meta, and an alert's `details.suggest` says what a person might do, with the action
// and Meta id where one of the module's actions would do it, for a trigger on `ma_alerts` to use.
//
// `ma_rules` has a row per kind for all clients, made on the service's first pass with the kind's
// thresholds, and may have a row per kind for one client, which wins for that client. A threshold a
// client's row leaves out is the all-clients row's, and one neither gives is the default; a
// client's row's On and Email are its own. A rule switched off raises nothing, and its open alerts
// end. `email` off keeps its alerts out of the emails (MA9.3).
//
// Some kinds are raised by the other services (a token about to end, a disabled account, a launch
// that failed); their rows are here so their emails can be switched off. Turning one of those off
// does not stop it being raised: the problem is still written on the row it concerns.
//
// Each check reads what the sync service last wrote. Days are the ad account's days (decision 6),
// compared with today's UTC date, so a rule may see a day late or early by the hours between them.

"use strict";

const alerts = require("./alerts.js");
const { allRows, byIds, addDays } = require("./daily.js");
const { EVENTS } = require("./tables.js");

const HOUR_MS = 60 * 60 * 1000;
const iso = (ms) => new Date(ms).toISOString();
const today = (now) => iso(now).slice(0, 10);
const asDay = (v) => (v instanceof Date ? v.toISOString() : v ? String(v) : "").slice(0, 10) || null;
const num = (v) => (v === undefined || v === null || v === "" || !Number.isFinite(Number(v)) ? 0 : Number(v));
const round = (n, places = 2) => Math.round(n * 10 ** places) / 10 ** places;
const money = (n, currency) => `${round(n).toFixed(2)}${currency ? ` ${currency}` : ""}`;
const pct = (n) => `${round(n, 2)}%`;
const parsed = (v) => {
  if (typeof v !== "string") return v;
  try {
    return JSON.parse(v);
  } catch {
    return null;
  }
};

/** What the history's result is a conversion of: a cost per result is compared with the client's
 * target only for these. */
const CONVERSION_RESULTS = new Set(EVENTS.map((e) => e.key));
const isConversion = (type) => !!type && (CONVERSION_RESULTS.has(type) || String(type).startsWith("offsite_conversion."));

/**
 * The built-in kinds (MA9.2), with their thresholds and what they watch. `checks` is the function
 * that looks; a kind without one is raised by another service and is here for its email.
 */
const KINDS = {
  tired_creative: {
    about: "An ad people are tired of: over the last days, people saw it more often and clicked less.",
    thresholds: { days: 7, ctr_drop_pct: 20, min_impressions: 1000 },
  },
  pacing: {
    about: "A client's spend this calendar month against its monthly spend limit: passed, or on course to pass it.",
    thresholds: { warn_at_pct: 100 },
  },
  not_spending: {
    about: "A campaign that is on, with ads on, that has spent nothing for some days.",
    thresholds: { days: 2 },
  },
  cost_above_target: {
    about: "An ad set whose cost per result (a sale, a lead, a registration) was above the client's target on each of the last days.",
    thresholds: { days: 3 },
  },
  limited_learning: {
    about: "An ad set that is on and in limited learning: Meta cannot get the results a week it needs to learn.",
    thresholds: {},
  },
  ad_refused: {
    about: "An ad Meta's review refused, in some or all placements. A launch's ads are watched by the launches service.",
    thresholds: {},
  },
  landing_page: {
    about: "An ad that runs to a landing page that is not published, retired, refused or past its last day.",
    thresholds: {},
  },
  account_status: { about: "An ad account that is disabled, or whose payment failed. Raised by the health service.", thresholds: {}, elsewhere: true },
  token_ending: { about: "A token about to end. Raised by the health service.", thresholds: {}, elsewhere: true },
  data_access_ending: { about: "A token's data access about to end. Raised by the health service.", thresholds: {}, elsewhere: true },
  token_invalid: { about: "A token Meta no longer accepts. Raised by the health service.", thresholds: {}, elsewhere: true },
  token_scopes: { about: "A token that lacks a permission. Raised by the health service.", thresholds: {}, elsewhere: true },
  lists_refused: { about: "A list Meta would not give a connection (a missing permission, a business that removed access). Raised by the health service.", thresholds: {}, elsewhere: true },
  unreachable: { about: "An ad account, page or dataset no connection reaches any more. Raised by the health service.", thresholds: {}, elsewhere: true },
  launch_failed: { about: "A launch that was not published or turned on. Raised by the launches service.", thresholds: {}, elsewhere: true },
  media_failed: { about: "A film Meta could not process. Raised by the media service.", thresholds: {}, elsewhere: true },
};

/** Make the all-clients row of each kind that has none. */
async function seedRules(db) {
  const have = new Set((await db.ma_rules.where({ client: null }).limit(1000).rows()).map((r) => r.kind));
  for (const [kind, k] of Object.entries(KINDS)) {
    if (have.has(kind)) continue;
    await db.ma_rules.insert({ kind, client: null, enabled: true, email: true, thresholds: { ...k.thresholds }, about: k.about });
  }
}

/** A threshold as a number, or the reason it is not one. */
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
 * row as its `problem` (the default is used meanwhile).
 */
async function loadRules(db) {
  const rows = await allRows(db.ma_rules);
  const fixes = new Map();
  const cache = new Map();
  const ruleFor = (kind, client) => {
    const key = `${kind} ${client ?? ""}`;
    if (cache.has(key)) return cache.get(key);
    const all = rows.find((r) => r.kind === kind && (r.client === null || r.client === undefined));
    const own = client === null || client === undefined ? null : rows.find((r) => r.kind === kind && r.client === client);
    const chain = [all, own].filter(Boolean);
    const { thresholds, problems } = thresholdsOf(kind, chain);
    for (const [id, p] of problems) fixes.set(id, p);
    const pick = (field) => (own && own[field] !== null && own[field] !== undefined ? !!own[field] : all ? all[field] !== false : true);
    const rule = { enabled: pick("enabled"), email: pick("email"), thresholds };
    cache.set(key, rule);
    return rule;
  };
  for (const r of rows) if (KINDS[r.kind]) ruleFor(r.kind, r.client ?? null);
  for (const r of rows) {
    const problem = KINDS[r.kind] ? fixes.get(r.id) ?? null : `${r.kind} is not a kind of rule: ${Object.keys(KINDS).join(", ")}`;
    if ((r.problem || null) !== problem) await db.ma_rules.where({ id: r.id }).update({ problem });
  }
  return { ruleFor };
}

/** What the checks read once: the accounts with a client, the clients, and the mirror's names. */
async function worldOf(db) {
  const accounts = (await allRows(db.ma_accounts)).filter((a) => a.client !== null && a.client !== undefined);
  const byId = new Map(accounts.map((a) => [a.id, a]));
  const clients = await byIds(db.ma_clients, accounts.map((a) => a.client));
  return { accounts, byId, clients };
}

/** Rows of the history from `from` on, of the accounts with a client. */
async function historyFrom(db, world, from) {
  return (await allRows(db.ma_insights, { day: { gte: from } })).filter((r) => world.byId.has(r.account)).map((r) => ({ ...r, day: asDay(r.day) }));
}

const live = (o) => o && o.at_meta !== false && o.effective_status === "ACTIVE";

/**
 * The checks. Each answers the alerts it sees as `[{ object, message, client, account, details }]`
 * and is given `ruleOf(client)`; a client whose rule is off is skipped.
 */
const CHECKS = {
  // Tired creative: the days split in two halves; the later half's frequency is higher and its CTR
  // lower by at least `ctr_drop_pct`, over at least `min_impressions`.
  async tired_creative(db, world, ruleOf, now) {
    const longest = Math.max(...[...world.clients.keys()].map((c) => ruleOf(c).thresholds.days), 0);
    if (!longest) return [];
    const ads = new Map((await allRows(db.ma_ads, { effective_status: "ACTIVE" })).filter((a) => live(a) && world.byId.has(a.account)).map((a) => [a.meta_id, a]));
    const rows = await historyFrom(db, world, addDays(today(now), -longest));
    const byAd = new Map();
    for (const r of rows) {
      if (!ads.has(r.ad_meta_id) || r.day >= today(now)) continue;
      if (!byAd.has(r.ad_meta_id)) byAd.set(r.ad_meta_id, []);
      byAd.get(r.ad_meta_id).push(r);
    }
    const out = [];
    for (const [id, all] of byAd) {
      const ad = ads.get(id);
      const account = world.byId.get(ad.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled) continue;
      const { days, ctr_drop_pct, min_impressions } = rule.thresholds;
      const from = addDays(today(now), -days);
      const shown = all.filter((r) => r.day >= from && num(r.impressions) > 0).sort((a, b) => (a.day < b.day ? -1 : 1));
      if (shown.length < 4) continue;
      const impressions = shown.reduce((n, r) => n + num(r.impressions), 0);
      if (impressions < min_impressions) continue;
      const half = Math.floor(shown.length / 2);
      const halves = [shown.slice(0, half), shown.slice(shown.length - half)].map((part) => {
        const imp = part.reduce((n, r) => n + num(r.impressions), 0);
        const clicks = part.reduce((n, r) => n + num(r.clicks), 0);
        const freq = part.reduce((n, r) => n + num(r.frequency), 0) / part.length;
        return { frequency: round(freq), ctr: imp ? round((clicks / imp) * 100) : 0 };
      });
      const [before, after] = halves;
      if (!(before.ctr > 0 && after.frequency > before.frequency && after.ctr <= before.ctr * (1 - ctr_drop_pct / 100))) continue;
      out.push({
        object: id,
        client: account.client,
        account: account.id,
        message:
          `People are tired of the ad ${ad.name || id}: over the last ${days} days they saw it more often (frequency ${before.frequency} → ${after.frequency}) ` +
          `and clicked less (CTR ${pct(before.ctr)} → ${pct(after.ctr)}). Try new pictures or text`,
        details: { before, after, days: shown.length, impressions, suggest: "Give the ad set a new ad with new pictures or text, and pause this one", action: "meta_ads_pause", meta_id: id },
      });
    }
    return out;
  },

  // Pacing: the client's spend this month, in its currency, against its monthly limit, passed or
  // on course to pass `warn_at_pct` of it at the rate of the month's days before today.
  async pacing(db, world, ruleOf, now) {
    const day = today(now);
    const month = `${day.slice(0, 7)}-01`;
    const rows = await historyFrom(db, world, month);
    const date = new Date(now);
    const daysInMonth = new Date(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0)).getUTCDate();
    const dayOfMonth = date.getUTCDate();
    const out = [];
    for (const [clientId, client] of world.clients) {
      const rule = ruleOf(clientId);
      if (!rule.enabled || client.monthly_spend_limit === null || client.monthly_spend_limit === undefined) continue;
      const limit = Number(client.monthly_spend_limit) / 100;
      const mine = world.accounts.filter((a) => a.client === clientId);
      const currency = client.currency || [...new Set(mine.map((a) => a.currency).filter(Boolean))].join("") || null;
      const counted = mine.filter((a) => !currency || !a.currency || a.currency === currency);
      const left = mine.filter((a) => !counted.includes(a)).map((a) => a.name || `act_${a.meta_id}`);
      const ids = new Set(counted.map((a) => a.id));
      const theirs = rows.filter((r) => ids.has(r.account));
      const spent = theirs.reduce((n, r) => n + num(r.spend), 0);
      const before = theirs.filter((r) => r.day < day).reduce((n, r) => n + num(r.spend), 0);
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
        details: { month: month.slice(0, 7), spent: round(spent), projected: projected === null ? null : round(projected), limit, currency, suggest: "Lower the budgets of the client's campaigns, or pause some" },
      });
    }
    return out;
  },

  // Not spending: a campaign on, with an ad on, started before the last `days` days began, whose
  // history for those days (today included) has no spend, in an account whose history was read in
  // the last two hours.
  async not_spending(db, world, ruleOf, now) {
    const day = today(now);
    const campaigns = (await allRows(db.ma_campaigns, { effective_status: "ACTIVE" })).filter((c) => live(c) && world.byId.has(c.account));
    if (!campaigns.length) return [];
    const ads = (await allRows(db.ma_ads, { effective_status: "ACTIVE" })).filter(live);
    const withAds = new Set(ads.map((a) => a.campaign_meta_id));
    const longest = Math.max(...[...world.clients.keys()].map((c) => ruleOf(c).thresholds.days), 1);
    const rows = await historyFrom(db, world, addDays(day, -(longest - 1)));
    const out = [];
    for (const c of campaigns) {
      const account = world.byId.get(c.account);
      const rule = ruleOf(account.client);
      if (!rule.enabled || !withAds.has(c.meta_id)) continue;
      const read = account.insights_recent_at ? Date.parse(account.insights_recent_at) : 0;
      if (now - read > 2 * HOUR_MS) continue;
      const from = addDays(day, -(rule.thresholds.days - 1));
      const fromMs = Date.parse(`${from}T00:00:00Z`);
      const started = [c.start_time, c.created_time].filter(Boolean).map((t) => Date.parse(t));
      if (!started.length || Math.max(...started) > fromMs) continue;
      if (c.stop_time && Date.parse(c.stop_time) <= now) continue;
      const spent = rows.filter((r) => r.campaign_meta_id === c.meta_id && r.day >= from).reduce((n, r) => n + num(r.spend), 0);
      if (spent > 0) continue;
      out.push({
        object: c.meta_id,
        client: account.client,
        account: account.id,
        message: `The campaign ${c.name || c.meta_id} is on but has spent nothing since ${from}: look at its ads' review, its budget, its schedule and the account's payment`,
        details: { since: from, suggest: "Look at the ads' review and delivery in Ads Manager" },
      });
    }
    return out;
  },

  // Cost above target: an ad set whose result is a conversion, in the client's currency, whose cost
  // per result was above the client's target on each of the last `days` days before today (a day
  // with spend and no result counts when the spend alone is above it).
  async cost_above_target(db, world, ruleOf, now) {
    const day = today(now);
    const targeted = [...world.clients.values()].filter((c) => c.target_cost_per_result !== null && c.target_cost_per_result !== undefined && ruleOf(c.id).enabled);
    if (!targeted.length) return [];
    const adsets = new Map((await allRows(db.ma_adsets, { effective_status: "ACTIVE" })).filter((s) => live(s) && world.byId.has(s.account)).map((s) => [s.meta_id, s]));
    const longest = Math.max(...targeted.map((c) => ruleOf(c.id).thresholds.days), 1);
    const rows = (await historyFrom(db, world, addDays(day, -longest))).filter((r) => r.day < day && adsets.has(r.adset_meta_id));
    const byAdset = new Map();
    for (const r of rows) {
      if (!byAdset.has(r.adset_meta_id)) byAdset.set(r.adset_meta_id, new Map());
      const days = byAdset.get(r.adset_meta_id);
      const d = days.get(r.day) || { spend: 0, results: 0, types: new Set(), currency: r.currency };
      d.spend += num(r.spend);
      d.results += num(r.results);
      if (r.result_type) d.types.add(r.result_type);
      days.set(r.day, d);
    }
    const out = [];
    for (const [id, days] of byAdset) {
      const adset = adsets.get(id);
      const account = world.byId.get(adset.account);
      const client = world.clients.get(account.client);
      const rule = ruleOf(account.client);
      if (!rule.enabled || client.target_cost_per_result === null || client.target_cost_per_result === undefined) continue;
      const target = Number(client.target_cost_per_result) / 100;
      const n = rule.thresholds.days;
      if (!n) continue;
      const wanted = Array.from({ length: n }, (_, i) => addDays(day, -(i + 1))).reverse();
      const seen = wanted.map((d) => days.get(d));
      if (seen.some((d) => !d || d.spend <= 0)) continue;
      const types = new Set(seen.flatMap((d) => [...d.types]));
      if (!types.size || ![...types].every(isConversion)) continue;
      const currency = seen[0].currency;
      if (client.currency && currency && client.currency !== currency) continue;
      const costs = seen.map((d) => (d.results ? d.spend / d.results : null));
      if (!seen.every((d, i) => (costs[i] === null ? d.spend > target : costs[i] > target))) continue;
      const what = [...types].join(", ");
      out.push({
        object: id,
        client: account.client,
        account: account.id,
        message:
          `The ad set ${adset.name || id} cost more per result (${what}) than ${client.name}'s target of ${money(target, currency)} on each of the last ${n} days: ` +
          costs.map((c, i) => (c === null ? `${money(seen[i].spend, null)} spent, none` : money(c, null))).join(", "),
        details: { days: wanted, costs: costs.map((c) => (c === null ? null : round(c))), target, currency, suggest: "Look at its audience, its ads and its landing page, or lower its budget", action: "meta_ads_set_budget", meta_id: id },
      });
    }
    return out;
  },

  // Limited learning: an ad set on, whose learning stage Meta says failed.
  async limited_learning(db, world, ruleOf) {
    const out = [];
    for (const s of await allRows(db.ma_adsets, { learning_stage: "FAIL" })) {
      if (!live(s) || !world.byId.has(s.account)) continue;
      const account = world.byId.get(s.account);
      if (!ruleOf(account.client).enabled) continue;
      out.push({
        object: s.meta_id,
        client: account.client,
        account: account.id,
        message: `The ad set ${s.name || s.meta_id} is in limited learning: Meta cannot get the results a week it needs to learn. A larger budget, a broader audience, or fewer ad sets sharing it would help`,
        details: { suggest: "Raise its budget, broaden its audience, or join it with a like ad set" },
      });
    }
    return out;
  },

  // Refused ads not made by a launch (a launch's are the launches service's, MA7.6).
  async ad_refused(db, world, ruleOf) {
    const launched = new Set((await allRows(db.ma_launch_ads)).map((a) => a.meta_id).filter(Boolean).map(String));
    const out = [];
    const ads = [...(await allRows(db.ma_ads, { effective_status: "DISAPPROVED" })), ...(await allRows(db.ma_ads, { effective_status: "WITH_ISSUES" }))];
    for (const ad of ads) {
      if (ad.at_meta === false || !world.byId.has(ad.account) || launched.has(String(ad.meta_id))) continue;
      const why = ad.refused_because || (ad.effective_status === "DISAPPROVED" ? "Meta refused it without saying why" : null);
      if (!why) continue;
      const account = world.byId.get(ad.account);
      if (!ruleOf(account.client).enabled) continue;
      out.push({
        object: ad.meta_id,
        client: account.client,
        account: account.id,
        message: `Meta refused the ad ${ad.name || ad.meta_id}: ${why}`,
        details: { suggest: "Change the ad as Meta's review asks, or ask Meta to review it again" },
      });
    }
    return out;
  },

  // Landing pages: an ad that runs to a page with a problem (MA8.3's `ma_landing_pages`).
  async landing_page(db, world, ruleOf) {
    const out = [];
    for (const p of await allRows(db.ma_landing_pages)) {
      if (!p.problem) continue;
      const client = p.client ?? world.byId.get(p.account)?.client ?? null;
      if (client === null || !ruleOf(client).enabled) continue;
      out.push({
        object: p.ad_meta_id,
        client,
        account: p.account ?? null,
        message: `The ad ${p.ad_name || p.ad_meta_id} runs to ${p.address || "a landing page"}, but ${p.problem}`,
        details: { brief: p.brief ?? null, suggest: "Pause the ad, or publish its landing page again", action: "meta_ads_pause", meta_id: p.ad_meta_id },
      });
    }
    return out;
  },
};

/**
 * Run every check and keep its alerts: raise what is seen, end what is no longer seen. Answers
 * how many each kind raised (open). A launch's refused ads are left to the launches service.
 */
async function evaluate(db, now = Date.now()) {
  await seedRules(db);
  const { ruleFor } = await loadRules(db);
  const world = await worldOf(db);
  const counts = {};
  const launched = new Set((await allRows(db.ma_launch_ads)).map((a) => a.meta_id).filter(Boolean).map(String));
  for (const [kind, check] of Object.entries(CHECKS)) {
    const found = await check(db, world, (client) => ruleFor(kind, client), now);
    const seen = new Set();
    for (const a of found) {
      seen.add(String(a.object));
      await alerts.raise(db, { kind, ...a }, now);
    }
    for (const open of await allRows(db.ma_alerts, { kind, resolved_at: null })) {
      if (seen.has(open.object) || (kind === "ad_refused" && launched.has(open.object))) continue;
      await alerts.resolve(db, kind, open.object, now);
    }
    counts[kind] = found.length;
  }
  return counts;
}

module.exports = { KINDS, CHECKS, seedRules, loadRules, evaluate, isConversion };
