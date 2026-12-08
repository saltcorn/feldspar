// **Tracking and conversion actions** (TODO-google-ads GA7): whether each client account's ads are
// tagged so that Visits can tell their visits apart and send their conversions back, and which
// conversion actions each campaign bids on.
//
// - **Tagging** (GA7.1, decision 10). Auto-tagging must be on: Visits sends conversions to Google by
//   the `gclid`. Every campaign's final URL suffix, its own or else the account's, must be WA7.3's,
//   `SUFFIX`, which gives Visits the campaign, ad and ad group; a Performance Max campaign has no ad
//   or ad group, and adds `assetgroup={assetgroupid}`, which Google fills for Performance Max (its
//   ValueTrack page, checked 8 December 2026: `{campaignid}` and `{assetgroupid}` yes, `{adgroupid}`
//   and `{creative}` no). An ad's or asset group's own suffix replaces the campaign's, so those are
//   checked too. A tracking template must keep the landing page (`{lpurl}`) and must not set `utm_`
//   parameters of its own. Other parameters in a suffix are left alone.
// - **What a campaign bids on** (GA7.4, decision 11). A campaign that bids on conversions counts the
//   account's enabled conversion actions that are primary in a category and origin its goals bid on
//   (`ga_campaign_goals`), and those of its custom goal (`ga_goal_configs`, `ga_custom_goals`), primary
//   or not. Each is said in a sentence with when it last received a conversion; one that received
//   nothing for `RECENT_DAYS` is a problem, as is bidding on conversions with nothing to bid on. The
//   actions Visits sends to (the setting `visits_actions`) must be at the account, imports of
//   conversions from clicks (`UPLOAD_CLICKS`), and primary.
// - **Stages** (GA7.5). A client whose sales go through stages names an action per stage
//   (`ga_clients.conversion_stages`); each campaign is told the furthest stage with `MIN_MONTHLY`
//   conversions in the last 30 days, which is enough for Google's bidding to learn from.
// - **Fixes** (GA7.2). A person asks for auto-tagging or a suffix to be set by adding a row to
//   `ga_tracking_fixes`; it is checked by the module, then by Google (`validateOnly`), then sent
//   through the change log. Nothing else is ever changed: a fix's update names only
//   `auto_tagging_enabled` and `final_url_suffix`. `launchProblems` is for GA8's launches, which
//   cannot be saved without the suffix.
//
// The service `tracking` checks each account the mirror reads once a day and after each whole read
// of it, with two searches (when each action last received a conversion; each campaign's conversions
// by action in the last 30 days), writes what it finds on the rows, and raises an alert per account
// for tagging (`tracking`) and for conversions (`conversions`).

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");
const alerts = require("./alerts.js");
const { changeLog } = require("./changes.js");
const { settingsOf } = require("./settings.js");

const DAY_MS = 86400 * 1000;
const ROWS = 1000;
const INTERVAL_MS = 60 * 1000;
const SOON_MS = 2000;
const RETRY_MS = 15 * 60 * 1000;
const iso = (ms) => new Date(ms).toISOString();
const said = (e) => (e && e.message) || String(e);
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered || e.nothing_done || e.waiting));
const dashed = (id) => (/^\d{10}$/.test(String(id)) ? `${id.slice(0, 3)}-${id.slice(3, 6)}-${id.slice(6)}` : String(id));

/** WA7.3's final URL suffix, parameter by parameter: what Visits reads of a Google ad's click. */
const SUFFIX_PARAMS = Object.freeze([
  ["utm_source", "google"],
  ["utm_medium", "cpc"],
  ["utm_id", "{campaignid}"],
  ["utm_content", "{creative}"],
  ["utm_term", "{adgroupid}"],
]);
/** What a Performance Max campaign adds: Google fills `{assetgroupid}`, and Visits keeps it (`keep_params`). */
const ASSET_GROUP_PARAM = Object.freeze(["assetgroup", "{assetgroupid}"]);
const PMAX = "PERFORMANCE_MAX";
/** Parameters Google leaves empty in Performance Max, so not asked of its suffix. */
const NOT_IN_PMAX = new Set(["utm_content", "utm_term"]);
const SUFFIX = SUFFIX_PARAMS.map(([k, v]) => `${k}=${v}`).join("&");

/** Bidding strategies that bid on conversions. */
const CONVERSION_BIDDING = new Set(["MAXIMIZE_CONVERSIONS", "MAXIMIZE_CONVERSION_VALUE", "TARGET_CPA", "TARGET_ROAS"]);

/** Days without a conversion after which an action a campaign bids on is a problem: Google's "No recent conversions" is a week. */
const RECENT_DAYS = 7;

/**
 * Conversions a month for a stage to be bid on. Google asks for at least 30 conversions in 30 days
 * to judge a target cost per conversion, and for 30 a month for its bidding to meet a target steadily
 * (About Target CPA bidding, answer 6268632, checked 8 December 2026). It is guidance, not a gate:
 * Google lets a campaign bid on fewer.
 */
const MIN_MONTHLY = 30;

//
// Tagging (GA7.1)
//

const join = (items) => (items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`);

/** A suffix's parameters, in order: `[[name, value]]`, names in lower case. */
function paramsOf(suffix) {
  return String(suffix || "")
    .trim()
    .replace(/^[?&]+/, "")
    .split("&")
    .filter(Boolean)
    .map((part) => {
      const at = part.indexOf("=");
      const name = (at < 0 ? part : part.slice(0, at)).trim().toLowerCase();
      const value = at < 0 ? "" : part.slice(at + 1).trim();
      let decoded = value;
      try {
        decoded = decodeURIComponent(value);
      } catch {
        decoded = value;
      }
      return [name, decoded];
    });
}

/** What a campaign of this type must have in its suffix (null: an account's suffix, for any campaign). */
const neededFor = (channel) => (channel === PMAX ? [...SUFFIX_PARAMS.filter(([k]) => !NOT_IN_PMAX.has(k)), ASSET_GROUP_PARAM] : SUFFIX_PARAMS);

/** The suffix Visits needs on a campaign of this type (null: an account's). */
const suffixFor = (channel) => (channel === PMAX ? `${SUFFIX}&${ASSET_GROUP_PARAM.join("=")}` : SUFFIX);

/** What is wrong with a suffix for a campaign of this type, each a phrase; none when it is right. */
function suffixProblems(suffix, channel = null) {
  if (!String(suffix || "").trim()) return [`is empty: Visits needs ${suffixFor(channel)}`];
  const have = new Map();
  for (const [k, v] of paramsOf(suffix)) if (!have.has(k)) have.set(k, v);
  const missing = [];
  const wrong = [];
  for (const [k, v] of neededFor(channel)) {
    if (!have.has(k)) missing.push(`${k}=${v}`);
    else if (have.get(k) !== v) wrong.push(`has ${k}=${have.get(k)} where Visits needs ${k}=${v}`);
  }
  return [...(missing.length ? [`lacks ${join(missing)}`] : []), ...wrong];
}

/** Visits' suffix for a campaign of this type, with the other parameters `existing` had after it. */
function mergedSuffix(existing, channel = null) {
  const ours = paramsOf(suffixFor(channel));
  const names = new Set(ours.map(([k]) => k));
  const rest = String(existing || "")
    .trim()
    .replace(/^[?&]+/, "")
    .split("&")
    .filter((part) => part && !names.has(part.split("=")[0].trim().toLowerCase()));
  return [suffixFor(channel), ...rest].join("&");
}

const LPURL = /\{(lpurl(\+[23])?|unescapedlpurl|escapedlpurl)\}/i;

/** What is wrong with a tracking template, each a phrase; none for none. */
function templateProblems(template) {
  const t = String(template || "").trim();
  if (!t) return [];
  const out = [];
  if (!LPURL.test(t)) out.push("does not contain {lpurl}, so visitors may not land on the final URL with its suffix");
  const own = [...new Set([...t.matchAll(/[?&](utm_[a-z_]+)=/gi)].map((m) => m[1].toLowerCase()))];
  if (own.length) out.push(`sets ${own.join(", ")} of its own, which may replace the suffix's`);
  return out;
}


/** An account's tagging problems: auto-tagging, its own suffix and template. */
function accountTracking(acct) {
  const out = [];
  if (acct.auto_tagging === false) out.push("auto-tagging is off, so Google adds no gclid and Visits cannot send its conversions to Google");
  if (acct.final_url_suffix) {
    const p = suffixProblems(acct.final_url_suffix);
    if (p.length) out.push(`its final URL suffix ${join(p)}`);
  }
  const t = templateProblems(acct.tracking_url_template);
  if (t.length) out.push(`its tracking template ${join(t)}`);
  return out;
}

const SHOWN = 3;
const named = (rows) => {
  const names = rows.slice(0, SHOWN).map((r) => `"${r.name || r.google_id || r.resource_name}"`);
  return rows.length > SHOWN ? `${names.join(", ")} and ${rows.length - SHOWN} more` : join(names);
};

/**
 * A campaign's tagging problems, in words: its suffix (its own, or else the account's), its own
 * tracking template, and the suffixes of its ads or asset groups that have their own.
 */
function campaignTracking(acct, campaign, { ads = [], assetGroups = [] } = {}) {
  const channel = campaign.channel_type;
  const out = [];
  const own = campaign.final_url_suffix;
  const suffix = own || acct.final_url_suffix;
  if (!suffix) out.push(`has no final URL suffix, its own or the account's: Visits needs ${suffixFor(channel)}`);
  else {
    const p = suffixProblems(suffix, channel);
    if (p.length) out.push(`its final URL suffix (${own ? "its own" : "the account's"}) ${join(p)}`);
  }
  const t = templateProblems(campaign.tracking_url_template);
  if (t.length) out.push(`its tracking template ${join(t)}`);
  for (const [rows, what] of [
    [assetGroups, "asset group"],
    [ads, "ad"],
  ]) {
    const live = rows.filter((r) => r.at_google !== false && r.status !== "REMOVED" && r.final_url_suffix);
    const wrong = live.filter((r) => suffixProblems(r.final_url_suffix, channel).length);
    if (wrong.length) {
      const first = suffixProblems(wrong[0].final_url_suffix, channel);
      out.push(`${wrong.length === 1 ? `the ${what} ${named(wrong)} has` : `the ${what}s ${named(wrong)} have`} a final URL suffix of ${wrong.length === 1 ? "its" : "their"} own, which ${join(first)}`);
    }
  }
  return out;
}

/**
 * GA8's check of a launch before it is saved (decision 10): a campaign the module makes carries
 * Visits' suffix itself. `launch` is `{ channel_type, final_url_suffix, tracking_url_template }`.
 */
function launchProblems(launch) {
  const out = [];
  const p = suffixProblems(launch.final_url_suffix, launch.channel_type);
  if (p.length) out.push(`its final URL suffix ${join(p)}`);
  const t = templateProblems(launch.tracking_url_template);
  if (t.length) out.push(`its tracking template ${join(t)}`);
  return out;
}

//
// What campaigns bid on (GA7.4) and the stages (GA7.5)
//

/** The problems of the conversion actions Visits sends to, at one account. */
function visitsActionProblems(actions, names) {
  const out = [];
  const live = actions.filter((a) => a.at_google !== false && a.status !== "REMOVED");
  for (const name of names) {
    const a = live.find((x) => x.name === name);
    if (!a) {
      out.push(`it has no conversion action "${name}", which Visits sends to`);
      continue;
    }
    if (a.status !== "ENABLED") out.push(`"${name}" is ${String(a.status || "not enabled").toLowerCase()}`);
    if (a.type !== "UPLOAD_CLICKS") out.push(`"${name}" is of the kind ${a.type}, not an import of conversions from clicks (UPLOAD_CLICKS), so Visits cannot send to it`);
    if (!a.primary_for_goal) out.push(`"${name}" is secondary, so no campaign bids on it but through a custom goal`);
  }
  return out;
}

/**
 * The conversion actions a campaign bids on: the enabled primary actions of a category and origin its
 * goals bid on (all primary ones when its goals are not read yet), and its custom goal's, primary or
 * not. `goals` are its `ga_campaign_goals`, `config` its `ga_goal_configs` row, `customGoals` by id.
 */
function bidsOn(actions, goals, config, customGoals) {
  const enabled = actions.filter((a) => a.at_google !== false && a.status === "ENABLED");
  const live = goals.filter((g) => g.at_google !== false);
  const biddable = new Set(live.filter((g) => g.biddable).map((g) => `${g.category}/${g.origin}`));
  const out = new Map();
  for (const a of enabled) {
    if (a.primary_for_goal && (!live.length || biddable.has(`${a.category}/${a.origin}`))) out.set(a.resource_name, a);
  }
  const custom = config && config.at_google !== false && config.custom_goal ? customGoals.get(config.custom_goal) : null;
  if (custom && custom.at_google !== false && custom.status === "ENABLED") {
    const names = new Set(custom.conversion_actions || []);
    for (const a of enabled) if (names.has(a.resource_name)) out.set(a.resource_name, a);
  }
  return [...out.values()].sort((x, y) => String(x.name).localeCompare(String(y.name)));
}

/** The last day an action received a conversion (the account's day), or null. */
function lastDay(action) {
  const days = [action.last_conversion_date, action.last_received_at].filter(Boolean).map((d) => String(d).slice(0, 10));
  return days.sort().pop() || null;
}

const daysBetween = (from, to) => Math.round((Date.parse(`${to}T00:00:00Z`) - Date.parse(`${from}T00:00:00Z`)) / DAY_MS);
const ago = (n) => (n <= 0 ? "today" : n === 1 ? "yesterday" : `${n} days ago`);
const figure = (n) => String(Math.round(Number(n || 0) * 10) / 10);
const words = (v) => String(v || "").toLowerCase().replace(/_/g, " ");

/**
 * A campaign's conversions in words, and its problem: `{ note, problem }`. `today` is the account's
 * day; `counts` its conversions in the last 30 days by action name, when read.
 */
function campaignConversions(campaign, bids, today, counts = null) {
  if (!CONVERSION_BIDDING.has(campaign.bidding_strategy_type)) {
    const how = campaign.bidding_strategy_type ? words(campaign.bidding_strategy_type) : "not known yet";
    return { note: `Does not bid on conversions: its bidding is ${how}.`, problem: null };
  }
  if (!bids.length) {
    const problem = "bids on conversions, but on no conversion action: none is enabled and primary in a category its goals bid on";
    return { note: `Bids on conversions, but on no conversion action: none is enabled and primary in a category its goals bid on.`, problem };
  }
  const parts = bids.map((a) => {
    const d = lastDay(a);
    const n = counts && Object.hasOwn(counts, a.name) ? `, ${figure(counts[a.name])} in the last 30 days` : counts ? ", none in the last 30 days" : "";
    return `"${a.name}" (${d ? `last received ${ago(daysBetween(d, today))}` : "never received"}${n})`;
  });
  const stale = bids
    .map((a) => ({ a, d: lastDay(a) }))
    .filter(({ d }) => !d || daysBetween(d, today) > RECENT_DAYS)
    .map(({ a, d }) => (d ? `"${a.name}" has received nothing for ${daysBetween(d, today)} days` : `"${a.name}" has never received a conversion`));
  return { note: `Bids on ${join(parts)}.`, problem: stale.length ? `bids on conversions, but ${join(stale)}` : null };
}

/** The stage names of a client, in order. */
const stagesOf = (client) => [...new Set(String((client && client.conversion_stages) || "").split(/\r?\n/).map((l) => l.trim()).filter(Boolean))];

/**
 * Which stage a campaign should bid on (GA7.5): the furthest with `MIN_MONTHLY` conversions in the
 * last 30 days. `counts` by action name; `bids` what it bids on now. Null without two stages.
 */
function stageSuggestion(stages, counts, bids = []) {
  if (stages.length < 2 || !counts) return null;
  const n = (s) => Number(counts[s] || 0);
  const figures = stages.map((s) => `"${s}" ${figure(n(s))}`).join(", ");
  const now = bids.map((a) => a.name);
  const enough = stages.filter((s) => n(s) >= MIN_MONTHLY);
  let text;
  let pick;
  if (enough.length) {
    pick = enough[enough.length - 1];
    text = `Bid on "${pick}", the furthest stage with ${MIN_MONTHLY} conversions or more in the last 30 days (${figures}), which Google's bidding needs to learn from.`;
  } else {
    pick = stages.reduce((best, s) => (n(s) > n(best) ? s : best), stages[0]);
    text = `No stage had ${MIN_MONTHLY} conversions in the last 30 days (${figures}): bid on "${pick}", which had the most, until a later stage has enough.`;
  }
  if (now.length === 1 && now[0] === pick) return `${text} It does.`;
  if (now.length) return `${text} It bids on ${join(now.map((x) => `"${x}"`))} now.`;
  return text;
}

//
// Reading what Google has (two searches an account)
//

const LAST_RECEIVED = gaql.query({
  select: ["conversion_action.resource_name", "metrics.conversion_last_conversion_date", "metrics.conversion_last_received_request_date_time"],
  from: "conversion_action",
});

/** Each campaign's conversions by action in the last 30 days, the account's days, today included. */
const countsQuery = (timeZone, now) =>
  gaql.query({
    select: ["campaign.resource_name", "segments.conversion_action", "metrics.all_conversions"],
    from: "campaign",
    where: ["metrics.all_conversions > 0"],
    between: gaql.lastDays(30, timeZone, now),
  });

/**
 * A date Google gives for "last received", or null for never: Google answers the epoch, on the
 * account's clock (`1970-01-01 01:00:00` in London; seen in the hand check, 8 December 2026).
 */
const ever = (v) => (v && !/^19[67]\d-/.test(String(v)) ? String(v) : null);

/** Every row of a table that matches, a thousand at a time. */
async function allRows(table, where) {
  const out = [];
  let after = 0;
  for (;;) {
    const rows = await table.where({ ...where, id: { gt: after } }).orderBy("id").limit(ROWS).rows();
    out.push(...rows);
    if (rows.length < ROWS) return out;
    after = rows[rows.length - 1].id;
  }
}

/**
 * Read the conversion figures of an account: when each action last received a conversion (written
 * to its row) and each campaign's conversions by action. Answers `{ counts, problem }`; `counts` is
 * a map of campaign resource name to `{ action name: n }`, null when Google would not give them.
 */
async function readFigures(db, cfg, acct, actions, now) {
  const login = acct.login_customer_id || null;
  const problems = [];
  try {
    const rows = await gads.searchStream(acct.customer_id, LAST_RECEIVED, cfg, { login });
    const byName = new Map(actions.map((a) => [a.resource_name, a]));
    for (const r of rows) {
      const a = byName.get(r.conversion_action.resource_name);
      if (!a) continue;
      const values = {
        last_conversion_date: ever(r.metrics.conversion_last_conversion_date),
        last_received_at: ever(r.metrics.conversion_last_received_request_date_time),
      };
      if (values.last_conversion_date !== a.last_conversion_date || values.last_received_at !== a.last_received_at) {
        await db.ga_conversion_actions.where({ id: a.id }).update(values);
        Object.assign(a, values);
      }
    }
  } catch (e) {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    problems.push(`when each conversion action last received one could not be read: ${said(e)}`);
  }
  let counts = null;
  try {
    const rows = await gads.searchStream(acct.customer_id, countsQuery(acct.time_zone, now), cfg, { login });
    const nameOf = new Map(actions.map((a) => [a.resource_name, a.name]));
    counts = new Map();
    for (const r of rows) {
      const c = r.campaign.resource_name;
      const name = nameOf.get(r.segments.conversion_action) || r.segments.conversion_action;
      const m = counts.get(c) || {};
      m[name] = (m[name] || 0) + Number(r.metrics.all_conversions || 0);
      counts.set(c, m);
    }
  } catch (e) {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    problems.push(`the campaigns' conversions in the last 30 days could not be read: ${said(e)}`);
  }
  return { counts, problem: problems.join("; ") || null };
}

//
// Checking an account
//

const label = (acct) => `Google Ads account ${acct.name ? `${acct.name} (${dashed(acct.customer_id)})` : dashed(acct.customer_id)}`;

/**
 * Check one account: read its conversion figures (when `cfg` is given), write each campaign's
 * tagging and conversions, the account's own, and its two alerts. Answers what was written.
 */
async function checkAccount(db, cfg, acct, settings, now = Date.now()) {
  const account = { account: acct.id, at_google: true };
  const actions = await allRows(db.ga_conversion_actions, { account: acct.id });
  const figures = cfg ? await readFigures(db, cfg, acct, actions, now) : { counts: null, problem: null };
  const campaigns = (await allRows(db.ga_campaigns, account)).filter((c) => c.status !== "REMOVED");
  const goals = await allRows(db.ga_campaign_goals, account);
  const configs = await allRows(db.ga_goal_configs, account);
  const customGoals = new Map((await allRows(db.ga_custom_goals, account)).map((g) => [g.id, g]));
  const groups = await allRows(db.ga_asset_groups, account);
  const ads = (await allRows(db.ga_ads, account)).filter((a) => a.final_url_suffix);
  const client = acct.client ? await db.ga_clients.where({ id: acct.client }).first() : null;
  const stages = stagesOf(client);
  const today = gaql.todayIn(acct.time_zone || "UTC", now);

  const tagging = [];
  const conversion = [];
  for (const c of campaigns) {
    const mine = (rows) => rows.filter((r) => r.campaign === c.id);
    const t = campaignTracking(acct, c, { ads: mine(ads), assetGroups: mine(groups) });
    const bids = bidsOn(actions, mine(goals), mine(configs)[0] || null, customGoals);
    const counts = figures.counts ? figures.counts.get(c.resource_name) || {} : c.conversions_30d || null;
    const conv = campaignConversions(c, bids, today, counts);
    const values = {
      tracking_problem: t.join("; ") || null,
      bids_on: bids.map((a) => a.name),
      conversions_30d: counts,
      conversions_note: conv.note,
      conversion_problem: conv.problem,
      stage_suggestion: stageSuggestion(stages, counts, bids),
    };
    const changed = Object.keys(values).some((k) => JSON.stringify(values[k] ?? null) !== JSON.stringify(c[k] ?? null));
    if (changed) await db.ga_campaigns.where({ id: c.id }).update(values);
    if (c.status === "ENABLED") {
      if (values.tracking_problem) tagging.push(`the campaign "${c.name}" ${t.join(", and ")}`);
      if (values.conversion_problem) conversion.push(`the campaign "${c.name}" ${values.conversion_problem}`);
    }
  }

  const acctTagging = accountTracking(acct);
  const acctConversion = visitsActionProblems(actions, settings.visits_actions || []);
  if (figures.problem) acctConversion.push(figures.problem);
  const values = {
    tracking_problem: acctTagging.join("; ") || null,
    conversion_problem: acctConversion.join("; ") || null,
    tracking_checked_at: iso(now),
  };
  await db.ga_accounts.where({ id: acct.id }).update(values);
  const about = { object: acct.customer_id, client: acct.client, account: acct.id, connection: acct.connection };
  const allTagging = [...acctTagging, ...tagging];
  const allConversion = [...acctConversion, ...conversion];
  await alerts.keep(db, allTagging.length ? `${label(acct)}: ${allTagging.join("; ")}` : null, { ...about, kind: "tracking" }, now);
  await alerts.keep(db, allConversion.length ? `${label(acct)}: ${allConversion.join("; ")}` : null, { ...about, kind: "conversions" }, now);
  return { campaigns: campaigns.length, tagging: allTagging, conversions: allConversion };
}

//
// Fixes a person asks for (GA7.2)
//

/** What a fix would send: `{ operation, object, before, after }`, or `{ refused }`. */
async function planFix(db, fix, acct) {
  const campaign = fix.campaign ? await db.ga_campaigns.where({ id: fix.campaign }).first() : null;
  const group = fix.asset_group ? await db.ga_asset_groups.where({ id: fix.asset_group }).first() : null;
  const groupCampaign = group && group.campaign ? await db.ga_campaigns.where({ id: group.campaign }).first() : null;
  for (const [row, what] of [
    [campaign, "campaign"],
    [group, "asset group"],
  ]) {
    if (fix[what === "campaign" ? "campaign" : "asset_group"] && (!row || row.account !== acct.id)) return { refused: `the ${what} is not one of this account's` };
    if (row && (row.at_google === false || row.status === "REMOVED")) return { refused: `the ${what} is removed` };
  }
  if (campaign && group && group.campaign !== campaign.id) return { refused: "the asset group is not the campaign's" };
  const level = group ? "asset_group" : campaign ? "campaign" : "account";
  if (fix.auto_tagging && level !== "account") return { refused: "auto-tagging is the account's: leave the campaign and asset group empty" };
  if (!fix.auto_tagging && !fix.set_suffix) return { refused: "it asks for nothing: tick auto-tagging or the suffix" };
  const target = group || campaign;
  const channel = level === "account" ? null : (groupCampaign || campaign).channel_type;
  const current = level === "account" ? acct.final_url_suffix : target.final_url_suffix;
  const update = {};
  const mask = [];
  const before = {};
  const after = {};
  if (fix.auto_tagging) {
    update.autoTaggingEnabled = true;
    mask.push("autoTaggingEnabled");
    before.auto_tagging = acct.auto_tagging;
    after.auto_tagging = true;
  }
  if (fix.set_suffix) {
    const suffix = String(fix.final_url_suffix || "").trim() || mergedSuffix(current, channel);
    const p = suffixProblems(suffix, channel);
    if (p.length) return { refused: `the final URL suffix ${join(p)}` };
    update.finalUrlSuffix = suffix;
    mask.push("finalUrlSuffix");
    before.final_url_suffix = current || null;
    after.final_url_suffix = suffix;
  }
  const resourceName = level === "account" ? `customers/${acct.customer_id}` : target.resource_name;
  update.resourceName = resourceName;
  const key = { account: "customerOperation", campaign: "campaignOperation", asset_group: "assetGroupOperation" }[level];
  return { operation: { [key]: { update, updateMask: mask.join(",") } }, object: resourceName, level, target, before, after };
}

/** Write what a fix set to the rows it changed, until the next read sees it. */
async function applied(db, plan, acct) {
  const values = {};
  if ("auto_tagging" in plan.after) values.auto_tagging = true;
  if ("final_url_suffix" in plan.after) values.final_url_suffix = plan.after.final_url_suffix;
  if (plan.level === "account") await db.ga_accounts.where({ id: acct.id }).update(values);
  else if ("final_url_suffix" in values) {
    await db[plan.level === "campaign" ? "ga_campaigns" : "ga_asset_groups"].where({ id: plan.target.id }).update({ final_url_suffix: values.final_url_suffix });
  }
}

/**
 * Carry out one wanted fix: the module's checks, Google's (`validateOnly`), then the write, through
 * the change log. Google's quota or no answer to the check leaves it wanted (thrown); no answer to the
 * write fails it, since it may have been done.
 */
async function fixOne(db, reach, fix, now = Date.now()) {
  const finish = (status, more = {}) => db.ga_tracking_fixes.where({ id: fix.id }).update({ status, done_at: iso(now), ...more });
  const acct = reach.accounts.get(fix.account);
  if (!acct) return await finish("refused", { problem: "the module does not read this account: it needs a client, an enabled connection and to be open" });
  const plan = await planFix(db, fix, acct);
  if (plan.refused) return await finish("refused", { problem: plan.refused });
  const cfg = reach.cfg(acct);
  const login = acct.login_customer_id || null;
  const ops = [plan.operation];
  try {
    await gads.mutate(acct.customer_id, "googleAds", ops, cfg, { validate_only: true, login });
  } catch (e) {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    return await finish("refused", { problem: `Google would not take it: ${said(e)}`, sent: plan.after });
  }
  let out;
  try {
    const who = fix.requested_by ? `user ${fix.requested_by}` : null;
    out = await gads.mutate(acct.customer_id, "googleAds", ops, cfg, { login, object: plan.object, who, before: plan.before, after: plan.after });
  } catch (e) {
    if (e instanceof gads.GoogleAdsError || e.nothing_done) return await finish("refused", { problem: `Google refused it: ${said(e)}`, sent: plan.after });
    return await finish("failed", { problem: `no answer came, so it may have been done: look in Google Ads before asking again (${said(e)})`, sent: plan.after });
  }
  const op = out.operations[0];
  if (!op.ok) return await finish("refused", { problem: `Google refused it: ${op.error}`, sent: plan.after });
  await applied(db, plan, acct);
  // The account is checked again with what was set.
  await db.ga_accounts.where({ id: acct.id }).update({ tracking_checked_at: null });
  return await finish("done", { problem: null, sent: plan.after });
}

//
// The service
//

/** The accounts the service checks and fixes, each with a connection whose writes are logged. */
async function reachOf(db, settings, context) {
  const { conns, accounts } = await require("./sync.js").mirrored(db);
  const cfg = (acct) =>
    gads.connection(settings, conns.get(acct.connection).credentials, { ...context.extra, changes: changeLog(db, { who: "tracking service", now: context.extra.now }) });
  return { accounts: new Map(accounts.map((a) => [a.id, a])), cfg };
}

/** Whether an account is due a check: after each whole read of the mirror, and daily. */
function due(acct, now) {
  if (!acct.mirror_full_at || acct.mirror_job) return false;
  if (!acct.tracking_checked_at) return true;
  const checked = Date.parse(acct.tracking_checked_at);
  return checked < Date.parse(acct.mirror_full_at) || now - checked >= DAY_MS;
}

/** One pass: wanted fixes, then the accounts due. Answers `{ more }`. */
async function pass(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const reach = await reachOf(db, settings, context);
  let more = false;
  for (const fix of await db.ga_tracking_fixes.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows()) {
    if ((context.waits.get(`fix:${fix.id}`) || 0) > now) continue;
    try {
      await fixOne(db, reach, fix, now);
    } catch (e) {
      context.waits.set(`fix:${fix.id}`, Math.max(Number(e && e.retry_at) || 0, now + RETRY_MS));
      const problem = `waiting to try again: ${said(e)}`;
      if (problem !== fix.problem) await db.ga_tracking_fixes.where({ id: fix.id }).update({ problem });
    }
  }
  for (const acct of reach.accounts.values()) {
    if (context.stopped()) return { more: true };
    if ((context.waits.get(acct.id) || 0) > now) continue;
    // A fix written just now cleared the check: read the row again.
    const row = (await db.ga_accounts.where({ id: acct.id }).first()) || acct;
    const isDue = due(row, now);
    if (!isDue && !context.again.has(acct.id)) continue;
    context.again.delete(acct.id);
    try {
      // Checked again between reads (a client's stages changed): from what was read last.
      await checkAccount(db, isDue ? reach.cfg(row) : null, row, settings, now);
    } catch (e) {
      context.waits.set(acct.id, Math.max(Number(e && e.retry_at) || 0, now + RETRY_MS));
      if (!passing(e)) context.log.error(`google-ads: tracking: ${row.customer_id}: ${said(e)}`);
    }
  }
  return { more };
}

const newContext = (configuration, log, extra) => ({ configuration, log, extra: extra || {}, waits: new Map(), again: new Set(), stopped: () => false });

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `quota`, `now`). */
async function start(ctx, extra) {
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = newContext(ctx.configuration, ctx.log, extra);
  context.stopped = () => stopped;
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    let more = false;
    try {
      more = (await pass(ctx.db, context, context.extra.now ? context.extra.now() : Date.now())).more;
    } catch (e) {
      ctx.log.error(`google-ads: tracking: ${said(e)}`);
    }
    running = false;
    schedule(more || again ? SOON_MS : INTERVAL_MS);
  }
  const soon = () => {
    if (running) again = true;
    else schedule(SOON_MS);
  };
  if (typeof ctx.onTableChange === "function") {
    // A fix is seen to at once.
    await ctx.onTableChange("ga_tracking_fixes", (change) => {
      if (!change.own && change.op !== "delete") soon();
    });
    // A client's stages changed: its accounts are checked again (without reading Google twice a day).
    await ctx.onTableChange("ga_clients", async (change) => {
      if (change.own || change.op === "delete" || !change.row) return;
      for (const a of await ctx.db.ga_accounts.where({ client: change.row.id }).limit(ROWS).rows()) context.again.add(a.id);
      soon();
    });
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = {
  SUFFIX,
  SUFFIX_PARAMS,
  ASSET_GROUP_PARAM,
  RECENT_DAYS,
  MIN_MONTHLY,
  CONVERSION_BIDDING,
  paramsOf,
  suffixFor,
  suffixProblems,
  mergedSuffix,
  templateProblems,
  accountTracking,
  campaignTracking,
  launchProblems,
  visitsActionProblems,
  bidsOn,
  campaignConversions,
  stageSuggestion,
  stagesOf,
  readFigures,
  checkAccount,
  planFix,
  fixOne,
  reachOf,
  due,
  pass,
  newContext,
  start,
  LAST_RECEIVED,
  countsQuery,
};
