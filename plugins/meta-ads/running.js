// **Changes to what runs** (TODO-meta-ads MA7.5, MA7.7): pausing and resuming a campaign, ad set or
// ad, changing a budget, and setting an end, by Meta id, each a logged change (`ma_changes`, with
// what it was before and after) and each that could spend more checked against the client's limits
// first. The actions of `actions.js` call these, for a person or for a trigger of an application's
// own rules.
//
// An object is found by its Meta id in the mirror (`ma_campaigns`, `ma_adsets`, `ma_ads`), or in a
// launch's rows for one the mirror has not read yet. Its budget is the mirror's, or the launch's;
// a launch's rows are changed with it, so the launch says what runs.
//
// The limits: the client's daily budget limit for one campaign or ad set (a lifetime budget a day
// over what is left of its schedule), and its monthly limit against what the client's accounts have
// spent this month and the most these budgets could spend in the rest of it. As for launches
// (MA6.5), other campaigns' budgets are not counted: that is the pacing rule's (MA9.2).
//
// A new ad in an ad set, and a running ad's new text or media, are a launch's: add or change the ad
// in the launch and approve it (`publish.js`).

"use strict";

const graph = require("./graph.js");
const { settingsOf } = require("./settings.js");
const { changeLog } = require("./changes.js");
const launches = require("./launches.js");

const DAY_MS = 24 * 60 * 60 * 1000;
const iso = (ms) => new Date(ms).toISOString();
const ms = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.getTime() : Date.parse(v));
const has = (v) => v !== null && v !== undefined && v !== "";
const ROWS = 1000;

/** A change of budget past which Meta's learning starts again. */
const LEARNING_CHANGE = 0.2;

const MIRROR = { campaign: "ma_campaigns", adset: "ma_adsets", ad: "ma_ads" };
const LAUNCH_ROWS = { campaign: "ma_launches", adset: "ma_launch_adsets", ad: "ma_launch_ads" };
const NAMES = { campaign: "campaign", adset: "ad set", ad: "ad" };

/**
 * What a Meta id is: `{ kind, meta_id, name, mirror, row, launch, account }`, from the mirror and a
 * launch's rows (either may be missing). Throws when the module knows neither.
 */
async function findObject(db, metaId) {
  const id = String(metaId ?? "").trim();
  if (!/^\d+$/.test(id)) throw new Error(`Not a Meta id: ${JSON.stringify(metaId ?? null)}`);
  for (const kind of ["campaign", "adset", "ad"]) {
    const mirror = await db[MIRROR[kind]].where({ meta_id: id }).first();
    const row = await db[LAUNCH_ROWS[kind]].where({ meta_id: id }).first();
    if (!mirror && !row) continue;
    const launch = !row ? null : kind === "campaign" ? row : await db.ma_launches.where({ id: row.launch }).first();
    const accountId = mirror?.account ?? launch?.account ?? null;
    const account = accountId !== null ? await db.ma_accounts.where({ id: accountId }).first() : null;
    return { kind, meta_id: id, name: mirror?.name || row?.name || id, mirror, row, launch, account };
  }
  throw new Error(`The module does not know ${id}: it is not in the mirror or a launch`);
}

/** An object's budget: `{ daily, lifetime }`, each null when it has none. */
function budgetOf(o) {
  const pick = (k) => (o.mirror && has(o.mirror[k]) ? Number(o.mirror[k]) : null);
  if (o.mirror) return { daily: pick("daily_budget"), lifetime: pick("lifetime_budget") };
  if (o.kind === "campaign" && o.row.budget_level === "campaign") return { daily: has(o.row.daily_budget) ? Number(o.row.daily_budget) : null, lifetime: has(o.row.lifetime_budget) ? Number(o.row.lifetime_budget) : null };
  if (o.kind === "adset" && o.launch?.budget_level !== "campaign") return { daily: has(o.row.daily_budget) ? Number(o.row.daily_budget) : null, lifetime: has(o.row.lifetime_budget) ? Number(o.row.lifetime_budget) : null };
  return { daily: null, lifetime: null };
}
const holdsBudget = (o) => {
  const b = budgetOf(o);
  return b.daily !== null || b.lifetime !== null;
};

/** When an object stops: an ad set's end, a campaign's stop, or its launch's end. */
const endOf = (o) => ms(o.mirror?.end_time ?? o.mirror?.stop_time ?? o.launch?.end_time ?? null);

/** The parent of an ad or ad set, by its Meta id. */
async function parentOf(db, o) {
  if (o.kind === "ad") {
    const id = o.mirror?.adset_meta_id || (o.row ? (await db.ma_launch_adsets.where({ id: o.row.adset }).first())?.meta_id : null);
    return id ? await findObject(db, id) : null;
  }
  if (o.kind === "adset") {
    const id = o.mirror?.campaign_meta_id || o.launch?.meta_id;
    return id ? await findObject(db, id) : null;
  }
  return null;
}

/** A campaign's ad sets, by the mirror and its launch. */
async function adsetsOf(db, o) {
  const ids = new Set();
  for (const s of await db.ma_adsets.where({ campaign_meta_id: o.meta_id }).limit(ROWS).rows()) if (s.at_meta !== false) ids.add(s.meta_id);
  if (o.launch) for (const s of await db.ma_launch_adsets.where({ launch: o.launch.id }).limit(ROWS).rows()) if (s.meta_id) ids.add(s.meta_id);
  const out = [];
  for (const id of ids) out.push(await findObject(db, id));
  return out;
}

/**
 * What holds the budget an object spends from: an ad's ad set or campaign, an ad set's own budget or
 * its campaign's, a campaign's own or its ad sets'. Throws when the module does not know it.
 */
async function budgetHolders(db, o) {
  if (o.kind === "ad") {
    const parent = await parentOf(db, o);
    if (!parent) throw new Error(`The module does not know the ad set of the ad ${o.name} yet: wait for the mirror to read it`);
    return await budgetHolders(db, parent);
  }
  if (holdsBudget(o)) return [o];
  if (o.kind === "adset") {
    const parent = await parentOf(db, o);
    if (parent && holdsBudget(parent)) return [parent];
  } else {
    const sets = (await adsetsOf(db, o)).filter(holdsBudget);
    if (sets.length) return sets;
  }
  throw new Error(`The module does not know the budget of the ${NAMES[o.kind]} ${o.name} yet: wait for the mirror to read it`);
}

/**
 * The client's limits for budgets that are to run (`[{ name, daily, lifetime, end }]`) on an ad
 * account: what is wrong, as messages.
 */
async function limitProblems(db, account, budgets, now) {
  if (!account) return ["The module does not know its ad account"];
  const client = account.client !== null && account.client !== undefined ? await db.ma_clients.where({ id: account.client }).first() : null;
  if (!client) return [`The ad account ${account.name || account.meta_id} has no client, so there are no limits to check it against`];
  const currency = account.currency;
  const limits = ["daily_budget_limit", "monthly_spend_limit"].filter((k) => has(client[k]));
  if (!limits.length) return [];
  if (!currency) return ["The ad account's currency is not known yet"];
  if (!client.currency) return [`${client.name}'s limits have no currency: give the client one`];
  if (client.currency.toUpperCase() !== currency.toUpperCase()) return [`${client.name}'s limits are in ${client.currency}, and the ad account spends ${currency}: the limits cannot be applied`];
  const out = [];
  const money = (v) => launches.money(v, currency);
  if (has(client.daily_budget_limit)) {
    const limit = Number(client.daily_budget_limit);
    for (const b of budgets) {
      if (b.daily !== null && b.daily > limit) out.push(`The daily budget of ${money(b.daily)} for ${b.name} is over ${client.name}'s limit of ${money(limit)}`);
      if (b.lifetime !== null && b.end !== null && b.end > now) {
        const perDay = b.lifetime / Math.max(1, (b.end - now) / DAY_MS);
        if (perDay > limit) out.push(`The lifetime budget of ${money(b.lifetime)} for ${b.name} comes to ${money(Math.round(perDay))} a day until it ends, over ${client.name}'s daily limit of ${money(limit)}`);
      }
    }
  }
  if (has(client.monthly_spend_limit)) {
    const limit = Number(client.monthly_spend_limit);
    const ends = budgets.map((b) => b.end);
    const end = ends.some((e) => e === null) ? null : Math.max(...ends);
    const months = launches.spendByMonth({ budget_level: "adset", start_time: null, end_time: end === null ? null : iso(end) }, budgets.map((b) => ({ daily_budget: b.daily, lifetime_budget: b.lifetime })), now);
    const spent = await launches.spentThisMonth(db, client, account, now);
    const thisMonth = iso(now).slice(0, 7);
    for (const { month, most } of months) {
      const already = month === thisMonth ? spent : 0;
      if (most + already > limit) out.push(`In ${launches.monthName(month)} it could spend up to ${money(most)}${already ? `, and ${money(already)} has been spent already` : ""}: over ${client.name}'s monthly limit of ${money(limit)}`);
    }
  }
  return out;
}

const asBudget = (o, change = {}) => ({ name: `the ${NAMES[o.kind]} ${o.name}`, ...budgetOf(o), end: endOf(o), ...change });

/** A connection for an object's ad account, whose writes are logged as `who`'s. */
async function connectionFor(db, settings, account, who, extra = {}) {
  if (!account) throw new Error("The module does not know its ad account");
  if (account.reachable === false) throw new Error(`No connection reaches the ad account ${account.name || account.meta_id} any more`);
  const conn = account.connection !== null && account.connection !== undefined ? await db.ma_connections.where({ id: account.connection }).first() : null;
  if (!conn || !conn.enabled || !conn.token) throw new Error(`No enabled connection reaches the ad account ${account.name || account.meta_id}`);
  return graph.connection(settings, conn.token, { ...extra, changes: changeLog(db, { who, now: extra.now }) });
}

/** Write to an object at Meta, and keep the mirror and the launch's row as it now is. */
async function change(db, settings, o, params, before, who, extra) {
  const cfg = await connectionFor(db, settings, o.account, who, extra);
  await graph.post(`/${o.meta_id}`, params, cfg, { account: o.account.meta_id, object: o.meta_id, who, before, after: params });
  if (o.mirror) await db[MIRROR[o.kind]].where({ id: o.mirror.id }).update(params);
  const own = {};
  for (const k of ["daily_budget", "lifetime_budget"]) if (k in params && o.row) own[k] = params[k];
  if (Object.keys(own).length) await db[LAUNCH_ROWS[o.kind]].where({ id: o.row.id }).update(own);
}

/** Pause a campaign, ad set or ad. */
async function pause(db, configuration, metaId, who, extra = {}) {
  const o = await findObject(db, metaId);
  await change(db, settingsOf(configuration), o, { status: "PAUSED" }, { status: o.mirror?.status ?? null }, who, extra);
  return { meta_id: o.meta_id, kind: o.kind, status: "PAUSED" };
}

/** Resume a campaign, ad set or ad: its budget is checked against the client's limits first. */
async function resume(db, configuration, metaId, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, metaId);
  const holders = await budgetHolders(db, o);
  const problems = await limitProblems(db, o.account, holders.map((h) => asBudget(h)), now);
  if (problems.length) throw new Error(`The ${NAMES[o.kind]} ${o.name} was not resumed: ${problems.join("; ")}`);
  await change(db, settingsOf(configuration), o, { status: "ACTIVE" }, { status: o.mirror?.status ?? null }, who, extra);
  return { meta_id: o.meta_id, kind: o.kind, status: "ACTIVE" };
}

/**
 * Change the budget of a campaign or ad set that holds one: `{ daily_budget }` or
 * `{ lifetime_budget }`, in cents, of the kind it has. Answers with a warning when the change is
 * more than a fifth, which restarts Meta's learning.
 */
async function setBudget(db, configuration, metaId, { daily_budget, lifetime_budget }, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, metaId);
  if (o.kind === "ad") throw new Error("An ad has no budget: change its ad set's, or its campaign's");
  const kind = has(daily_budget) ? "daily_budget" : has(lifetime_budget) ? "lifetime_budget" : null;
  if (!kind || (has(daily_budget) && has(lifetime_budget))) throw new Error("Give a daily_budget or a lifetime_budget, in cents");
  const value = Number(kind === "daily_budget" ? daily_budget : lifetime_budget);
  if (!Number.isInteger(value) || value <= 0) throw new Error("A budget is a whole number of cents, more than nothing");
  const current = budgetOf(o);
  if (current.daily === null && current.lifetime === null) {
    throw new Error(o.kind === "adset" ? `The ad set ${o.name} has no budget of its own: change its campaign's` : `The campaign ${o.name} has no budget of its own: change its ad sets'`);
  }
  const was = kind === "daily_budget" ? current.daily : current.lifetime;
  if (was === null) throw new Error(`The ${NAMES[o.kind]} ${o.name} has a ${kind === "daily_budget" ? "lifetime" : "daily"} budget, and Meta does not change one kind into the other`);
  const problems = await limitProblems(db, o.account, [asBudget(o, kind === "daily_budget" ? { daily: value } : { lifetime: value })], now);
  if (problems.length) throw new Error(`The budget was not changed: ${problems.join("; ")}`);
  await change(db, settingsOf(configuration), o, { [kind]: value }, { [kind]: was }, who, extra);
  const warning =
    Math.abs(value - was) > LEARNING_CHANGE * was
      ? `A change of ${Math.round((Math.abs(value - was) / was) * 100)}% is more than ${LEARNING_CHANGE * 100}%: Meta's learning starts again for the ${NAMES[o.kind]}`
      : null;
  return { meta_id: o.meta_id, kind: o.kind, [kind]: value, before: was, warning };
}

/**
 * Set when an ad set stops, or each ad set of a campaign: `end_time`, in the future. A lifetime
 * budget is checked again for the days it now has.
 */
async function setEnd(db, configuration, metaId, endTime, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, metaId);
  if (o.kind === "ad") throw new Error("An ad runs as long as its ad set: set the ad set's end");
  const end = ms(endTime);
  if (!Number.isFinite(end)) throw new Error(`Not a time: ${JSON.stringify(endTime ?? null)}`);
  if (end <= now) throw new Error("The end is in the past: pause it instead");
  const sets = o.kind === "adset" ? [o] : await adsetsOf(db, o);
  if (!sets.length) throw new Error(`The module does not know the ad sets of the campaign ${o.name} yet: wait for the mirror to read them`);
  // A lifetime budget, wherever it is, now has these days to be spent in.
  const holders = [];
  for (const s of sets) for (const h of await budgetHolders(db, s)) if (!holders.some((x) => x.meta_id === h.meta_id)) holders.push(h);
  const problems = await limitProblems(db, o.account, holders.map((h) => asBudget(h, { end })), now);
  if (problems.length) throw new Error(`The end was not set: ${problems.join("; ")}`);
  const settings = settingsOf(configuration);
  const end_time = iso(end);
  for (const s of sets) await change(db, settings, s, { end_time }, { end_time: s.mirror?.end_time ? iso(ms(s.mirror.end_time)) : null }, who, extra);
  if (o.kind === "campaign" && o.launch) await db.ma_launches.where({ id: o.launch.id }).update({ end_time });
  return { meta_id: o.meta_id, kind: o.kind, end_time, adsets: sets.map((s) => s.meta_id) };
}

module.exports = { LEARNING_CHANGE, findObject, budgetHolders, limitProblems, pause, resume, setBudget, setEnd };
