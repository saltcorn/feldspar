// **Writing a launch** (TODO-meta-ads MA10.2, MA11.1): its campaign, ad sets and ads, saved field by
// field, checked against what they may name (the client's ad accounts, pages, Instagram accounts,
// datasets and media), for an agent's draft skill (`agents.js`) and the agency's launch builder
// (`screens.js`) alike.
//
// Only the fields a person writes are saved, and anything else is refused by name: the status, the
// approval, Meta's ids and Check with Meta are the actions' and the services'. Who saves decides
// which launches they may change (`AGENT`, `PERSON`): an agent only a draft; a person also one that
// is approved (a change sends it back to draft) and, for its ad sets and ads, one at Meta, which
// then gets the new ones made paused (MA7.5). The launches service reviews every change.

"use strict";

const { OBJECTIVES, SPECIAL_AD_CATEGORIES, MAX_TEXTS, MAX_MEDIA } = require("./tables.js");
const { PLACEMENTS } = require("./checks.js");

const ROWS = 1000;
const has = (v) => v !== null && v !== undefined && v !== "";
const isoOf = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.toISOString() : String(v));

/** What may be set on each part of a launch; anything else is refused by name. */
const LAUNCH_FIELDS = ["name", "client", "account", "objective", "special_ad_categories", "budget_level", "daily_budget", "lifetime_budget", "bid_strategy", "start_time", "end_time", "notes"];
const ADSET_FIELDS = [
  "name", "locations", "age_min", "age_max", "genders", "interests", "advantage_audience", "placements", "optimization_goal", "dataset",
  "conversion_event", "daily_budget", "lifetime_budget", "bid_strategy", "bid_amount",
];
const AD_FIELDS = ["adset", "name", "media", "primary_texts", "headlines", "descriptions", "call_to_action", "page", "instagram", "brief"];

/** An agent's draft skill: drafts only (decision 10). */
const AGENT = {
  who: "an agent",
  note: "Approving, publishing and turning on are a person's",
  mayChange: (launch) => launch.status === "draft",
  mayAddTo: (launch) => launch.status === "draft",
  refusal: (launch) =>
    `The launch ${launch.name} is ${launch.status}: an agent changes only drafts. Once a launch is approved, or at Meta, a person changes it ` +
    "(or adds a new launch for the agent to draft)",
};

/** An admin at the launch builder: a launch until it is published, and its ad sets and ads after. */
const PERSON = {
  who: "the launch builder",
  note: "Approving and turning on are actions of their own, and changes to what runs are made by Meta id",
  mayChange: (launch) => ["draft", "approved", "failed"].includes(launch.status),
  mayAddTo: (launch) => ["draft", "approved", "failed", "published", "live"].includes(launch.status),
  refusal: (launch) =>
    `The launch ${launch.name} is ${launch.status}: ` +
    (["published", "live"].includes(launch.status)
      ? "its campaign is at Meta, where a budget or an end is changed by Meta id; its ad sets and ads can still be changed and added"
      : "wait until it is published, or has failed"),
};

/** A client, by id or name (any case). Throws naming the clients when there is none. */
async function clientOf(db, ref) {
  if (!has(ref)) throw new Error("Say which client: its id or name");
  const all = await db.ma_clients.orderBy("name").limit(ROWS).rows();
  const want = String(ref).trim().toLowerCase();
  const found = all.find((c) => String(c.id) === want) || all.find((c) => String(c.name).toLowerCase() === want);
  if (!found) throw new Error(`There is no client ${JSON.stringify(ref)}. The clients are: ${all.map((c) => `${c.name} (${c.id})`).join(", ") || "none"}`);
  return found;
}

const accountsOf = async (db, clientId) => await db.ma_accounts.where({ client: clientId }).orderBy("name").limit(ROWS).rows();

async function launchOf(db, id) {
  if (!has(id) || !Number.isInteger(Number(id))) throw new Error("Say which launch, by its id");
  const launch = await db.ma_launches.where({ id: Number(id) }).first();
  if (!launch) throw new Error(`There is no launch ${id}`);
  return launch;
}

/** The ad account of a client, by id or Meta id; its only one when not named. */
async function accountFor(db, client, ref) {
  const accounts = await accountsOf(db, client.id);
  if (!has(ref)) {
    if (accounts.length === 1) return accounts[0];
    throw new Error(
      accounts.length
        ? `${client.name} has ${accounts.length} ad accounts: say which, by id (${accounts.map((a) => a.id).join(", ")})`
        : `${client.name} has no ad account: an admin gives the client one of the ad accounts the connections reach`,
    );
  }
  const want = String(ref).replace(/^act_/, "");
  const found = accounts.find((a) => String(a.id) === want || String(a.meta_id) === want);
  if (!found) throw new Error(`The ad account ${ref} is not ${client.name}'s`);
  return found;
}

/** The values of `fields` in `args`, refusing any other argument but `keys`. */
function valuesOf(args, fields, keys, by) {
  const values = {};
  for (const [k, v] of Object.entries(args || {})) {
    if (keys.includes(k)) continue;
    if (!fields.includes(k)) throw new Error(`${k} is not something ${by.who} sets. It may set: ${fields.join(", ")}. ${by.note}`);
    if (v !== undefined) values[k] = v === "" ? null : v;
  }
  return values;
}

/** A list of at most `max` strings, for texts. */
function textsOf(name, v, max) {
  if (v === null) return [];
  const list = Array.isArray(v) ? v : [v];
  if (list.some((t) => typeof t !== "string")) throw new Error(`${name} is a list of texts`);
  const kept = list.map((t) => t.trim()).filter(Boolean);
  if (kept.length > max) throw new Error(`${name} has ${kept.length} texts: at most ${max}`);
  return kept;
}

/** The launch `id`, which `by` may change (`whole`: its campaign; else its ad sets and ads). */
async function changeable(db, id, by, whole) {
  const launch = await launchOf(db, id);
  if (!(whole ? by.mayChange(launch) : by.mayAddTo(launch))) throw new Error(by.refusal(launch));
  return launch;
}

/** Save a launch's campaign: a new one (no `launch`), or the one `args.launch` names. Answers its row. */
async function saveLaunch(db, args, by) {
  const values = valuesOf(args, LAUNCH_FIELDS, ["launch"], by);
  const existing = has(args.launch) ? await changeable(db, args.launch, by, true) : null;
  if (!existing && !has(values.name)) throw new Error("A new launch needs a name: its campaign's name at Meta");
  if (!existing && !has(values.objective)) throw new Error(`A new launch needs an objective: one of ${OBJECTIVES.filter((o) => o !== "OUTCOME_APP_PROMOTION").join(", ")}`);
  if (has(values.objective) && !OBJECTIVES.includes(values.objective)) throw new Error(`The objective is one of ${OBJECTIVES.join(", ")}`);
  if (values.special_ad_categories !== undefined) {
    const categories = values.special_ad_categories === null ? [] : Array.isArray(values.special_ad_categories) ? values.special_ad_categories : [values.special_ad_categories];
    const unknown = categories.filter((c) => !SPECIAL_AD_CATEGORIES.includes(c));
    if (unknown.length) throw new Error(`Not one of Meta's special ad categories: ${unknown.join(", ")}`);
    values.special_ad_categories = categories;
  }
  if (has(values.budget_level) && !["campaign", "adset"].includes(values.budget_level)) throw new Error("budget_level is campaign or adset");
  const clientRef = has(values.client) ? values.client : existing?.client;
  if (!existing && !has(clientRef)) throw new Error("A new launch needs its client");
  const client = await clientOf(db, clientRef);
  values.client = client.id;
  if ("account" in values || !existing || client.id !== existing.client) {
    values.account = (await accountFor(db, client, values.account ?? (existing && client.id === existing.client ? existing.account : null))).id;
  }
  for (const k of ["start_time", "end_time"]) if (has(values[k])) values[k] = isoOf(values[k]);
  if (existing) {
    await db.ma_launches.where({ id: existing.id }).update(values);
    return { launch: await launchOf(db, existing.id) };
  }
  return { launch: await db.ma_launches.insert({ ...values, status: "draft" }) };
}

/** Save an ad set of `args.launch`: a new one, or `args.adset`. Answers the launch and the ad set's id. */
async function saveAdset(db, args, by) {
  const values = valuesOf(args, ADSET_FIELDS, ["launch", "adset"], by);
  const launch = await changeable(db, args.launch, by, false);
  let existing = null;
  if (has(args.adset)) {
    existing = await db.ma_launch_adsets.where({ id: Number(args.adset), launch: launch.id }).first();
    if (!existing) throw new Error(`The launch ${launch.name} has no ad set ${args.adset}`);
  } else if (!has(values.name)) throw new Error("A new ad set needs a name");
  if (has(values.dataset)) {
    const dataset = await db.ma_assets.where({ id: Number(values.dataset), kind: "dataset" }).first();
    if (!dataset || dataset.client !== launch.client) throw new Error(`The dataset ${values.dataset} is not the launch's client's`);
  }
  if (values.placements !== undefined && values.placements !== null) {
    const unknown = (Array.isArray(values.placements) ? values.placements : [values.placements]).filter((p) => !(p in PLACEMENTS));
    if (unknown.length) throw new Error(`Not a placement: ${unknown.join(", ")}. The placements are ${Object.keys(PLACEMENTS).join(", ")}, or none for Advantage+ placements`);
  }
  let id;
  if (existing) {
    await db.ma_launch_adsets.where({ id: existing.id }).update(values);
    id = existing.id;
  } else id = (await db.ma_launch_adsets.insert({ ...values, launch: launch.id })).id;
  return { launch: await launchOf(db, launch.id), adset: id };
}

/** Save an ad of `args.launch`: a new one, or `args.ad`. Answers the launch and the ad's id. */
async function saveAd(db, args, by) {
  const values = valuesOf(args, AD_FIELDS, ["launch", "ad"], by);
  const launch = await changeable(db, args.launch, by, false);
  let existing = null;
  if (has(args.ad)) {
    existing = await db.ma_launch_ads.where({ id: Number(args.ad), launch: launch.id }).first();
    if (!existing) throw new Error(`The launch ${launch.name} has no ad ${args.ad}`);
  } else {
    if (!has(values.name)) throw new Error("A new ad needs a name");
    if (!has(values.adset)) throw new Error("A new ad needs its ad set: one of the launch's");
  }
  if (has(values.adset)) {
    const adset = await db.ma_launch_adsets.where({ id: Number(values.adset), launch: launch.id }).first();
    if (!adset) throw new Error(`The launch ${launch.name} has no ad set ${values.adset}`);
    values.adset = adset.id;
  }
  for (const [k, max] of [["primary_texts", MAX_TEXTS], ["headlines", MAX_TEXTS], ["descriptions", MAX_TEXTS]]) if (k in values) values[k] = textsOf(k, values[k], max);
  if ("media" in values) {
    const ids = values.media === null ? [] : (Array.isArray(values.media) ? values.media : [values.media]).map(Number);
    if (ids.some((i) => !Number.isInteger(i))) throw new Error("media is a list of the media library's ids");
    if (ids.length > MAX_MEDIA) throw new Error(`At most ${MAX_MEDIA} pictures, or one film`);
    for (const i of ids) {
      const m = await db.ma_media.where({ id: i }).first();
      if (!m) throw new Error(`The media library has no file ${i}`);
      if (has(m.client) && m.client !== launch.client) throw new Error(`The file ${i} is another client's`);
    }
    values.media = ids;
  }
  for (const [k, kind] of [["page", "page"], ["instagram", "instagram"]]) {
    if (!has(values[k])) continue;
    const asset = await db.ma_assets.where({ id: Number(values[k]), kind }).first();
    if (!asset || asset.client !== launch.client) throw new Error(`The ${kind === "page" ? "page" : "Instagram account"} ${values[k]} is not the launch's client's`);
    values[k] = asset.id;
  }
  if (has(values.brief)) values.brief = String(values.brief);
  let id;
  if (existing) {
    await db.ma_launch_ads.where({ id: existing.id }).update(values);
    id = existing.id;
  } else id = (await db.ma_launch_ads.insert({ ...values, launch: launch.id })).id;
  return { launch: await launchOf(db, launch.id), ad: id };
}

/** Remove an ad (`args.ad`) or an ad set with its ads (`args.adset`) from `args.launch`. One Meta has is
 * paused there instead. Answers the launch. */
async function remove(db, args, by) {
  valuesOf(args, [], ["launch", "adset", "ad"], by);
  const launch = await changeable(db, args.launch, by, false);
  if (has(args.ad) === has(args.adset)) throw new Error("Say which ad, or which ad set, to remove");
  const atMeta = (row) => {
    if (has(row.meta_id)) throw new Error(`${row.name} is at Meta (${row.meta_id}): pause it there, by its Meta id`);
  };
  if (has(args.ad)) {
    const ad = await db.ma_launch_ads.where({ id: Number(args.ad), launch: launch.id }).first();
    if (!ad) throw new Error(`The launch ${launch.name} has no ad ${args.ad}`);
    atMeta(ad);
    await db.ma_launch_ads.where({ id: ad.id }).delete();
  } else {
    const adset = await db.ma_launch_adsets.where({ id: Number(args.adset), launch: launch.id }).first();
    if (!adset) throw new Error(`The launch ${launch.name} has no ad set ${args.adset}`);
    atMeta(adset);
    for (const ad of await db.ma_launch_ads.where({ adset: adset.id }).limit(ROWS).rows()) atMeta(ad);
    if (await db.ma_launch_ads.where({ adset: adset.id }).count()) await db.ma_launch_ads.where({ adset: adset.id }).delete();
    await db.ma_launch_adsets.where({ id: adset.id }).delete();
  }
  return { launch: await launchOf(db, launch.id) };
}

module.exports = { AGENT, PERSON, LAUNCH_FIELDS, ADSET_FIELDS, AD_FIELDS, clientOf, accountsOf, accountFor, launchOf, saveLaunch, saveAdset, saveAd, remove };
