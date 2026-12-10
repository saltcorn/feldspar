// **Changes to what runs** (TODO-google-ads GA11.6, GA11.7): pausing and resuming a campaign, ad
// group, ad or keyword; a campaign's budget, last day and target cost per conversion or return on ad
// spend; keywords and negatives added (a search term too) and removed. Each is one write to Google,
// by resource name, in the change log (`ga_changes`, with what it was before and after and who asked:
// the user, or the trigger that ran it), and each that could spend more is checked against the
// client's limits first. The actions of `actions.js` call these, for a person or for a trigger of an
// application's own rules.
//
// An object is found by its resource name in the mirror (`ga_campaigns`, `ga_ad_groups`, `ga_ads`,
// `ga_keywords`, `ga_negatives`), or in a launch's rows for one the mirror has not read yet. The
// mirror's row is changed with it, and so is a launch's, so the launch says what runs: its version is
// what was published again, since the change was checked and logged here.
//
// The limits are the launches' (GA8.7, `launches.limitsOf`): the client's largest daily budget, and
// the most the campaign could spend in each calendar month it runs in with what the client's
// accounts spent this month. As for launches, other campaigns' budgets are not counted.
//
// A new ad in an ad group, and a running ad's new text, are a launch's: add or change the ad in the
// launch and approve it (`publish.js`). Google does not change an ad's text: the changed ad is a new
// ad, and the old one is paused.

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");
const { settingsOf } = require("./settings.js");
const { changeLog } = require("./changes.js");
const launches = require("./launches.js");

const has = (row, k) => row && row[k] !== null && row[k] !== undefined && row[k] !== "";

/** What a resource name may be, and where the module keeps it. */
const KINDS = {
  campaigns: { kind: "campaign", mirror: ["ga_campaigns"], launch: "ga_launches", status: true },
  campaignBudgets: { kind: "budget", mirror: ["ga_budgets"], launch: null, status: false },
  adGroups: { kind: "ad group", mirror: ["ga_ad_groups"], launch: "ga_launch_groups", status: true },
  adGroupAds: { kind: "ad", mirror: ["ga_ads"], launch: "ga_launch_ads", status: true },
  adGroupCriteria: { kind: "keyword", mirror: ["ga_keywords", "ga_negatives"], launch: "ga_launch_keywords", status: true },
  campaignCriteria: { kind: "negative", mirror: ["ga_negatives"], launch: "ga_launch_keywords", status: false },
};
/** The googleAds operation of each kind. */
const OPERATION = {
  campaigns: "campaignOperation",
  campaignBudgets: "campaignBudgetOperation",
  adGroups: "adGroupOperation",
  adGroupAds: "adGroupAdOperation",
  adGroupCriteria: "adGroupCriterionOperation",
  campaignCriteria: "campaignCriterionOperation",
};

const RESOURCE = /^customers\/(\d{10})\/([a-zA-Z]+)\/([\d~]+)$/;

/**
 * What a resource name is: `{ kind, collection, resource_name, customer, name, mirror, mirrorTable,
 * row, rowTable, launch, account }`, from the mirror and a launch's rows (either may be missing).
 * Throws when the module knows neither.
 */
async function findObject(db, resourceName) {
  const rn = String(resourceName ?? "").trim();
  const m = RESOURCE.exec(rn);
  if (!m || !KINDS[m[2]]) throw new Error(`Not the resource name of a campaign, budget, ad group, ad or keyword: ${JSON.stringify(resourceName ?? null)}`);
  const [, customer, collection] = m;
  const k = KINDS[collection];
  let mirror = null;
  let mirrorTable = null;
  for (const t of k.mirror) {
    mirror = await db[t].where({ resource_name: rn }).first();
    if (mirror) {
      mirrorTable = t;
      break;
    }
  }
  const field = collection === "campaignBudgets" ? "budget_resource" : "resource_name";
  const row = k.launch ? await db[k.launch].where({ [field]: rn }).first() : await db.ga_launches.where({ budget_resource: rn }).first();
  if (!mirror && !row) throw new Error(`The module does not know ${rn}: it is not in the mirror or a launch`);
  const rowTable = row ? k.launch || "ga_launches" : null;
  const launch = !row ? null : rowTable === "ga_launches" ? row : await db.ga_launches.where({ id: row.launch }).first();
  const account = await db.ga_accounts.where({ customer_id: customer }).first();
  const name = mirror?.name || mirror?.text || row?.name || row?.text || rn;
  return { kind: k.kind, collection, resource_name: rn, customer, name, mirror, mirrorTable, row, rowTable, launch, account };
}

/**
 * The campaign an object spends from, with its budget and dates: `{ resource_name, name, budget,
 * daily_budget_micros, shared, start_date, end_date, bidding, mirror, launch }`. Throws when the
 * module does not know it.
 */
async function campaignOf(db, o) {
  let rn = null;
  if (o.collection === "campaigns") rn = o.resource_name;
  else if (o.collection === "campaignBudgets") {
    const c = (await db.ga_campaigns.where({ budget_resource: o.resource_name }).limit(2).rows())[0];
    rn = c?.resource_name || o.launch?.resource_name || null;
  } else rn = o.mirror?.campaign_resource || o.launch?.resource_name || null;
  if (!rn) throw new Error(`The module does not know the campaign of the ${o.kind} ${o.name} yet: wait for the mirror to read it`);
  const mirror = await db.ga_campaigns.where({ resource_name: rn }).first();
  const launch = await db.ga_launches.where({ resource_name: rn }).first();
  const budgetRn = mirror?.budget_resource || launch?.budget_resource || null;
  const budget = budgetRn ? await db.ga_budgets.where({ resource_name: budgetRn }).first() : null;
  const daily = budget && has(budget, "amount_micros") && (budget.period || "DAILY") === "DAILY" ? Number(budget.amount_micros) : has(launch, "daily_budget_micros") ? Number(launch.daily_budget_micros) : null;
  if (daily === null) throw new Error(`The module does not know the daily budget of the campaign ${mirror?.name || launch?.name || rn} yet: wait for the mirror to read it`);
  return {
    resource_name: rn,
    name: mirror?.name || launch?.name || rn,
    budget: budgetRn,
    daily_budget_micros: daily,
    shared: !!budget?.shared,
    start_date: mirror?.start_date || launch?.start_date || null,
    end_date: mirror ? mirror.end_date || null : launch?.end_date || null,
    bidding: mirror?.bidding_strategy_type || launch?.bidding || null,
    mirror,
    launch,
  };
}

/** The client's limits for a campaign that is to run as `c` (its budget and dates): what is wrong, as messages. */
async function limitProblems(db, account, c, now) {
  if (!account) return ["The module does not know its Google Ads account"];
  const client = has(account, "client") ? await db.ga_clients.where({ id: account.client }).first() : null;
  if (!client) return [`The account ${account.name || account.customer_id} has no client, so there are no limits to check it against`];
  let today;
  try {
    today = gaql.todayIn(account.time_zone || "UTC", now);
  } catch {
    today = gaql.todayIn("UTC", now);
  }
  if (!account.currency && ["daily_budget_limit_micros", "monthly_spend_limit_micros"].some((k) => has(client, k))) return ["The account's currency is not known yet"];
  const model = {
    launch: { id: null, name: c.name, daily_budget_micros: c.daily_budget_micros, start_date: c.start_date, end_date: c.end_date },
    client,
    account,
    today,
    spentThisMonth: await launches.spentThisMonth(db, client, account, today),
  };
  return launches.errorsIn(launches.limitsOf(model)).map((p) => p.message);
}

/** A connection for an account, whose writes are logged as `who`'s. */
async function connectionFor(db, settings, account, who, extra = {}) {
  if (!account) throw new Error("The module does not know its Google Ads account");
  if (account.reachable === false) throw new Error(`No connection reaches the account ${account.name || account.customer_id} any more`);
  const conn = has(account, "connection") ? await db.ga_connections.where({ id: account.connection }).first() : null;
  if (!conn || !conn.enabled || !conn.credentials) throw new Error(`No enabled connection reaches the account ${account.name || account.customer_id}`);
  return gads.connection(settings, conn.credentials, { ...extra, changes: changeLog(db, { who, now: extra.now }) });
}

/** Send one change to Google, logged as `who`'s, with what it was before and after. Answers Google's outcome. */
async function send(db, settings, account, op, { object, before, after }, who, extra) {
  const cfg = await connectionFor(db, settings, account, who, extra);
  const out = await gads.mutate(account.customer_id, "googleAds", [op], cfg, { login: account.login_customer_id || null, object, who, before, after });
  return out.operations[0];
}

/**
 * The launch a change touched: its rows now say what runs, so its version is the published one again
 * (unless something else of it waits for an approval). The campaign's own settings are as made.
 */
async function settle(db, settings, launchId, now) {
  const launch = await db.ga_launches.where({ id: launchId }).first();
  if (!launch) return;
  const pending = has(launch, "approved_version") && launch.approved_version !== launch.published_version;
  const campaign_version = launches.campaignVersionOf(await launches.load(db, settings, launch, now));
  await db.ga_launches.where({ id: launch.id }).update({ campaign_version });
  const reviewed = await launches.reviewLaunch(db, settings, { ...launch, campaign_version }, now);
  const change = {};
  if (!pending) {
    change.published_version = reviewed.version;
    if (has(launch, "approved_version")) change.approved_version = reviewed.version;
  }
  if (Object.keys(change).length) await db.ga_launches.where({ id: launch.id }).update(change);
}

/** An update of one object's fields at Google: `{ <operation>: { update, updateMask } }`. */
const update = (o, fields, mask) => ({ [OPERATION[o.collection]]: { update: { resourceName: o.resource_name, ...fields }, updateMask: mask } });

/** Pause a campaign, ad group, ad or keyword. */
async function pause(db, configuration, resourceName, who, extra = {}) {
  const o = await findObject(db, resourceName);
  if (!KINDS[o.collection].status) throw new Error(`A ${o.kind} is not paused: remove it, or pause what it belongs to`);
  const before = { status: o.mirror?.status ?? null };
  await send(db, settingsOf(configuration), o.account, update(o, { status: "PAUSED" }, "status"), { object: o.resource_name, before, after: { status: "PAUSED" } }, who, extra);
  if (o.mirror) await db[o.mirrorTable].where({ id: o.mirror.id }).update({ status: "PAUSED" });
  return { resource_name: o.resource_name, kind: o.kind, status: "PAUSED" };
}

/** Resume a campaign, ad group, ad or keyword: its campaign's budget is checked against the client's limits first. */
async function resume(db, configuration, resourceName, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, resourceName);
  if (!KINDS[o.collection].status) throw new Error(`A ${o.kind} is not paused or resumed`);
  const c = await campaignOf(db, o);
  const problems = await limitProblems(db, o.account, c, now);
  if (problems.length) throw new Error(`The ${o.kind} ${o.name} was not resumed: ${problems.join("; ")}`);
  const before = { status: o.mirror?.status ?? null };
  await send(db, settingsOf(configuration), o.account, update(o, { status: "ENABLED" }, "status"), { object: o.resource_name, before, after: { status: "ENABLED" } }, who, extra);
  if (o.mirror) await db[o.mirrorTable].where({ id: o.mirror.id }).update({ status: "ENABLED" });
  return { resource_name: o.resource_name, kind: o.kind, status: "ENABLED" };
}

/** Change a campaign's daily budget (`amount_micros`), given the campaign or its budget, unless it is over the client's limits. */
async function setBudget(db, configuration, resourceName, amountMicros, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, resourceName);
  if (!["campaigns", "campaignBudgets"].includes(o.collection)) throw new Error("A budget is a campaign's: give the campaign, or its budget");
  const value = Number(amountMicros);
  if (!Number.isInteger(value) || value <= 0) throw new Error("A budget is a whole number of micros, more than nothing");
  if (value % 10000 !== 0) throw new Error("A budget is whole hundredths of the currency (micros ending in 0000)");
  const c = await campaignOf(db, o);
  if (!c.budget) throw new Error(`The module does not know the budget of the campaign ${c.name} yet: wait for the mirror to read it`);
  if (c.shared) throw new Error(`The campaign ${c.name} shares its budget with other campaigns: change it in Google Ads, where all of them are seen`);
  const problems = await limitProblems(db, o.account, { ...c, daily_budget_micros: value }, now);
  if (problems.length) throw new Error(`The budget was not changed: ${problems.join("; ")}`);
  const budget = { collection: "campaignBudgets", resource_name: c.budget };
  await send(db, settingsOf(configuration), o.account, update(budget, { amountMicros: String(value) }, "amountMicros"), {
    object: c.budget, before: { amount_micros: c.daily_budget_micros }, after: { amount_micros: value },
  }, who, extra);
  await db.ga_budgets.where({ resource_name: c.budget }).update({ amount_micros: value });
  if (c.launch) {
    await db.ga_launches.where({ id: c.launch.id }).update({ daily_budget_micros: value });
    await settle(db, settingsOf(configuration), c.launch.id, now);
  }
  return { resource_name: c.resource_name, budget: c.budget, amount_micros: value, before: c.daily_budget_micros };
}

/** Set a campaign's last day (`YYYY-MM-DD`, the account's), unless it then could spend more in a month than the client's limit. */
async function setEnd(db, configuration, resourceName, endDate, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, resourceName);
  if (o.collection !== "campaigns") throw new Error("An end is a campaign's: give the campaign");
  const day = String(endDate ?? "").trim();
  if (!launches.validDay(day)) throw new Error(`The end is a day, YYYY-MM-DD, not ${JSON.stringify(endDate ?? null)}`);
  let today;
  try {
    today = gaql.todayIn(o.account?.time_zone || "UTC", now);
  } catch {
    today = gaql.todayIn("UTC", now);
  }
  if (day < today) throw new Error("The end is in the past: pause it instead");
  const c = await campaignOf(db, o);
  if (c.start_date && day < c.start_date) throw new Error(`The campaign starts on ${c.start_date}, after that end`);
  const problems = await limitProblems(db, o.account, { ...c, end_date: day }, now);
  if (problems.length) throw new Error(`The end was not set: ${problems.join("; ")}`);
  await send(db, settingsOf(configuration), o.account, update(o, { endDateTime: `${day} 23:59:59` }, "endDateTime"), { object: o.resource_name, before: { end_date: c.end_date }, after: { end_date: day } }, who, extra);
  if (c.mirror) await db.ga_campaigns.where({ id: c.mirror.id }).update({ end_date: day });
  if (c.launch) {
    await db.ga_launches.where({ id: c.launch.id }).update({ end_date: day });
    await settle(db, settingsOf(configuration), c.launch.id, now);
  }
  return { resource_name: o.resource_name, end_date: day, before: c.end_date };
}

/** Where a campaign's own target of each bidding is: the field Google takes and its update mask. */
const TARGETS = {
  MAXIMIZE_CONVERSIONS: { kind: "target_cpa_micros", field: "maximizeConversions", key: "targetCpaMicros", mask: "maximizeConversions.targetCpaMicros" },
  TARGET_CPA: { kind: "target_cpa_micros", field: "targetCpa", key: "targetCpaMicros", mask: "targetCpa.targetCpaMicros" },
  MAXIMIZE_CONVERSION_VALUE: { kind: "target_roas", field: "maximizeConversionValue", key: "targetRoas", mask: "maximizeConversionValue.targetRoas" },
  TARGET_ROAS: { kind: "target_roas", field: "targetRoas", key: "targetRoas", mask: "targetRoas.targetRoas" },
};

/**
 * Change a campaign's own target: `{ target_cpa_micros }` for one that bids on conversions, or
 * `{ target_roas }` (like 4 for 400%) for one that bids on their value. Answers a warning when the
 * target is past the client's. A portfolio strategy's target is the strategy's, changed in Google Ads.
 */
async function setTarget(db, configuration, resourceName, { target_cpa_micros, target_roas }, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, resourceName);
  if (o.collection !== "campaigns") throw new Error("A target is a campaign's: give the campaign");
  const c = await campaignOf(db, o);
  if (c.mirror && has(c.mirror, "bidding_strategy_resource")) throw new Error(`The campaign ${c.name} bids with a portfolio strategy, whose target is the strategy's: change it in Google Ads`);
  const t = TARGETS[c.bidding];
  if (!t) throw new Error(`The campaign ${c.name} bids with ${c.bidding || "a bidding the module does not know"}, which has no target to set`);
  const given = has({ v: target_cpa_micros }, "v") ? "target_cpa_micros" : has({ v: target_roas }, "v") ? "target_roas" : null;
  if (given !== t.kind) throw new Error(t.kind === "target_cpa_micros" ? `The campaign ${c.name} bids on conversions: give target_cpa_micros` : `The campaign ${c.name} bids on conversion value: give target_roas`);
  const value = Number(given === "target_cpa_micros" ? target_cpa_micros : target_roas);
  if (given === "target_cpa_micros" && !(Number.isInteger(value) && value > 0)) throw new Error("A target cost per conversion is a whole number of micros, more than nothing");
  if (given === "target_roas" && !(value > 0)) throw new Error("A target return on ad spend is more than nothing, like 4 for 400%");
  const problems = await limitProblems(db, o.account, c, now);
  if (problems.length) throw new Error(`The target was not changed: ${problems.join("; ")}`);
  const before = c.mirror ? c.mirror[given] ?? null : c.launch?.[given] ?? null;
  await send(db, settingsOf(configuration), o.account, update(o, { [t.field]: { [t.key]: given === "target_cpa_micros" ? String(value) : value } }, t.mask), {
    object: o.resource_name, before: { [given]: before }, after: { [given]: value },
  }, who, extra);
  if (c.mirror) await db.ga_campaigns.where({ id: c.mirror.id }).update({ [given]: value });
  if (c.launch) {
    await db.ga_launches.where({ id: c.launch.id }).update({ [given]: value });
    await settle(db, settingsOf(configuration), c.launch.id, now);
  }
  const client = has(o.account, "client") ? await db.ga_clients.where({ id: o.account.client }).first() : null;
  let warning = null;
  if (client && given === "target_cpa_micros" && has(client, "target_cpa_micros") && value > Number(client.target_cpa_micros)) warning = `The target cost per conversion is over ${client.name}'s target of ${launches.money(client.target_cpa_micros, client.currency)}`;
  if (client && given === "target_roas" && has(client, "target_roas") && value < Number(client.target_roas)) warning = `The target return on ad spend is under ${client.name}'s target of ${client.target_roas}`;
  return { resource_name: o.resource_name, [given]: value, before, warning };
}

/**
 * Add a keyword to an ad group, or a negative to an ad group or a campaign: `{ parent, text,
 * match_type, negative }`, or `{ search_term, ... }` for the words of a row of ga_search_terms, added
 * to its ad group (a negative may go to its campaign with `level: "campaign"`). A keyword (not a
 * negative) is checked against the client's limits, and against other clients' brand terms (a
 * warning). Added to the launch the ad group is of, when it is one.
 */
async function addKeyword(db, configuration, args, who, extra = {}, now = Date.now()) {
  const negative = !!args.negative;
  let parent = args.parent ? String(args.parent).trim() : null;
  let text = args.text;
  if (has(args, "search_term")) {
    const term = await db.ga_search_terms.where({ id: Number(args.search_term) }).first();
    if (!term) throw new Error(`There is no search term ${args.search_term}`);
    text = term.search_term;
    const group = has(term, "ad_group") ? await db.ga_ad_groups.where({ id: term.ad_group }).first() : null;
    const campaign = has(term, "campaign") ? await db.ga_campaigns.where({ id: term.campaign }).first() : null;
    parent = negative && args.level === "campaign" ? campaign?.resource_name || null : group?.resource_name || null;
    if (!parent) throw new Error("The mirror does not have the search term's ad group (or campaign) yet");
  }
  text = String(text ?? "").trim();
  const match = String(args.match_type || (negative ? "EXACT" : "PHRASE")).toUpperCase();
  if (!launches.MATCH_TYPES.includes(match)) throw new Error(`The match type is EXACT, PHRASE or BROAD, not ${JSON.stringify(args.match_type)}`);
  const problems = launches.keywordTextProblems(text);
  if (problems.length) throw new Error(problems.join("; "));
  const o = await findObject(db, parent);
  if (!["adGroups", "campaigns"].includes(o.collection)) throw new Error("A keyword goes to an ad group, and a negative to an ad group or a campaign");
  if (o.collection === "campaigns" && !negative) throw new Error("Only a negative is a whole campaign's: give an ad group for a keyword");
  const c = await campaignOf(db, o);
  const warnings = [];
  if (!negative) {
    const limits = await limitProblems(db, o.account, c, now);
    if (limits.length) throw new Error(`The keyword was not added: ${limits.join("; ")}`);
    const client = has(o.account, "client") ? await db.ga_clients.where({ id: o.account.client }).first() : null;
    const others = (await launches.allRows(db.ga_clients, {})).filter((x) => (!client || x.id !== client.id) && x.brand_terms);
    for (const hit of launches.brandClashes(text, others)) warnings.push(`"${text}" matches ${hit.client.name}'s brand term "${hit.term}": two of the agency's clients would bid against each other`);
  }
  const keyword = { text, matchType: match };
  const op =
    o.collection === "campaigns"
      ? { campaignCriterionOperation: { create: { campaign: o.resource_name, negative: true, keyword } } }
      : { adGroupCriterionOperation: { create: { adGroup: o.resource_name, status: "ENABLED", keyword, ...(negative ? { negative: true } : {}) } } };
  const out = await send(db, settingsOf(configuration), o.account, op, { object: o.resource_name, before: null, after: { keyword: text, match_type: match, negative } }, who, extra);
  const rn = out.resource_name;
  // The launch the ad group or campaign is of, if any: its row of keywords says what runs.
  const launch = o.collection === "campaigns" ? o.launch : o.row ? await db.ga_launches.where({ id: o.row.launch }).first() : null;
  if (launch) {
    await db.ga_launch_keywords.insert({ launch: launch.id, group: o.collection === "campaigns" ? null : o.row.id, text, match_type: match, negative, resource_name: rn });
    await settle(db, settingsOf(configuration), launch.id, now);
  }
  return { resource_name: rn, parent: o.resource_name, text, match_type: match, negative, warnings };
}

/** Remove a keyword or negative at Google. Its launch's row goes too; the change log keeps what it was. */
async function removeKeyword(db, configuration, resourceName, who, extra = {}, now = Date.now()) {
  const o = await findObject(db, resourceName);
  if (!["adGroupCriteria", "campaignCriteria"].includes(o.collection)) throw new Error("Give a keyword's or negative's resource name");
  const was = { keyword: o.mirror?.text ?? o.row?.text ?? null, match_type: o.mirror?.match_type ?? o.row?.match_type ?? null };
  await send(db, settingsOf(configuration), o.account, { [OPERATION[o.collection]]: { remove: o.resource_name } }, { object: o.resource_name, before: was, after: null }, who, extra);
  if (o.mirror) await db[o.mirrorTable].where({ id: o.mirror.id }).update({ status: "REMOVED" });
  if (o.row) {
    await db.ga_launch_keywords.where({ id: o.row.id }).delete();
    await settle(db, settingsOf(configuration), o.row.launch, now);
  }
  return { resource_name: o.resource_name, removed: true, ...was };
}

module.exports = { KINDS, findObject, campaignOf, limitProblems, settle, pause, resume, setBudget, setEnd, setTarget, addKeyword, removeKeyword };
