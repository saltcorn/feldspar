// **Drafts an agent writes** (TODO-google-ads GA15.2): a launch, its ad groups (asset groups for
// Performance Max), ads, keywords and negatives, assets and targeting, saved as the run's caller, and
// only while the launch is a draft. Decision 12: an agent drafts and never publishes.
//
// What an agent may set is a list per table (`AGENT_FIELDS`): the campaign's settings and the copy.
// What is a person's, or the module's and Google's, is refused by name: the status, an approval,
// Check with Google (which uploads pictures to the account), a policy exemption (decision 5: a
// person's reason, never an agent's), turning on, and what Google answered or made. A field the table
// does not have is refused too, so a mistyped name is not lost silently.
//
// What a row names is checked to be the launch's client's: the account, the media library's pictures,
// logos and videos (the client's or the agency's own), and the negative keyword lists. Everything
// else (Google's limits, the client's spending limits, briefs, brand terms) is `review`'s, whose
// problems each save answers with; the service launches writes them on the rows within seconds.
//
// The agency's launch builder (GA16.1) saves through the same functions as a person (`PERSON`), as
// Meta ads' MA11.1: the same fields, and the same refusals of what is done with a button (approving,
// Check with Google, an exemption, turning on). A person also changes an approved or failed launch
// (the service takes the approval back), and adds to a launch at Google: new ad groups, ads and
// keywords, approved and made paused like the first ones, and a changed ad, which becomes a new
// ad. Its campaign's own settings are changed with the actions then, and what Google has is paused
// there rather than removed here.

"use strict";

const { tables } = require("./tables.js");

const ROWS = 1000;
const has = (v) => v !== null && v !== undefined && v !== "";

/** Who saves: an agent's tool (drafts only), or a person in the launch builder. */
const AGENT = "agent";
const PERSON = "person";
const WHO = { [AGENT]: "an agent", [PERSON]: "the launch builder" };
const join = (items, word = "and") => (items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} ${word} ${items[items.length - 1]}`);

/** The fields of each draft table an agent sets. The keys that say which row (`launch`, `id`) are not among them. */
const AGENT_FIELDS = {
  ga_launches: [
    "name", "client", "account", "type", "goal", "daily_budget_micros", "bidding", "target_cpa_micros", "target_roas", "max_cpc_micros",
    "search_partners", "display_expansion", "locations", "excluded_locations", "location_presence", "languages", "start_date", "end_date",
    "ad_schedule", "eu_political_ads", "negative_lists", "optimized_targeting", "final_url_expansion", "channels", "notes",
  ],
  ga_launch_groups: ["name", "max_cpc_micros", "notes"],
  ga_launch_ads: [
    "group", "name", "headlines", "descriptions", "path1", "path2", "brief", "final_url", "long_headline", "long_headlines", "business_name",
    "call_to_action", "pictures", "logos", "videos", "main_color", "accent_color", "notes",
  ],
  ga_launch_keywords: ["group", "text", "match_type", "negative", "max_cpc_micros"],
  ga_launch_assets: ["group", "kind", "text", "description1", "description2", "final_url", "brief", "header", "snippet_values", "media"],
  ga_launch_targets: ["group", "kind", "google_id", "url", "name", "members", "negative"],
};

/** Why a field an agent may not set is someone else's. */
const WHOSE = {
  status: "a person approves a launch, and the module publishes it",
  approved_by: "a person approves a launch, as themselves",
  approved_by_email: "a person approves a launch, as themselves",
  approved_at: "a person approves a launch, as themselves",
  approved_version: "a person approves a launch, as themselves",
  check_requested: "a person asks Google to check a launch, which uploads its pictures to the account",
  exemption: "a person asks for a policy exemption, with the reason they give",
  turn_on_at: "a person turns a launch on",
  turn_on_by: "a person turns a launch on",
  turn_on_by_email: "a person turns a launch on",
};

/** The columns of each table, from its declaration. */
const COLUMNS = Object.fromEntries(tables.filter((t) => AGENT_FIELDS[t.name]).map((t) => [t.name, new Set(t.fields.map((f) => f.name))]));
const KIND = { ga_launches: "launch", ga_launch_groups: "ad group", ga_launch_ads: "ad", ga_launch_keywords: "keyword", ga_launch_assets: "asset", ga_launch_targets: "target" };

/**
 * The values of `args` an agent may write to `table`: refused by name when one is a person's or the
 * module's, or not a field of the table. `keys` are the arguments that say which row, left out.
 * An empty string is written as nothing.
 */
function valuesOf(table, args, keys, by = AGENT) {
  const out = {};
  for (const [k, v] of Object.entries(args || {})) {
    if (keys.includes(k) || v === undefined) continue;
    if (AGENT_FIELDS[table].includes(k)) {
      out[k] = v === "" ? null : v;
      continue;
    }
    if (WHOSE[k]) throw new Error(`${k} is not something ${WHO[by]} sets: ${WHOSE[k]}`);
    if (COLUMNS[table].has(k)) throw new Error(`${k} is not something ${WHO[by]} sets: the module and Google write it`);
    const kind = KIND[table];
    throw new Error(`${/^[aeiou]/.test(kind) ? "An" : "A"} ${kind} has no field ${k}: its fields are ${join(AGENT_FIELDS[table], "and")}`);
  }
  return out;
}

const idOf = (v, what) => {
  const n = Number(v);
  if (!has(v) || !Number.isInteger(n) || n <= 0) throw new Error(`Say which ${what}, by its id`);
  return n;
};

/** A client by its id or name (any case). */
async function clientOf(db, x) {
  if (!has(x)) throw new Error("Say which client, by its id or name");
  const n = Number(x);
  let client = Number.isInteger(n) && String(x).trim() === String(n) ? await db.ga_clients.where({ id: n }).first() : null;
  if (!client) {
    const all = await db.ga_clients.orderBy("name").limit(ROWS).rows();
    client = all.find((c) => c.name.toLowerCase() === String(x).trim().toLowerCase()) || null;
    if (!client) throw new Error(`There is no client ${JSON.stringify(String(x))}. The clients are: ${all.map((c) => c.name).join(", ") || "none yet"}`);
  }
  return client;
}

/** A client's own Google Ads accounts (not managers). */
async function accountsOf(db, clientId) {
  return (await db.ga_accounts.where({ client: clientId }).orderBy("name").limit(ROWS).rows()).filter((a) => !a.is_manager);
}

/** A launch by its id. */
async function launchOf(db, id) {
  const launch = await db.ga_launches.where({ id: idOf(id, "launch") }).first();
  if (!launch) throw new Error(`There is no launch ${id}`);
  return launch;
}

/** A launch an agent may change: a draft. */
async function draftOf(db, id) {
  const launch = await launchOf(db, id);
  if (launch.status !== "draft") throw new Error(`The launch ${launch.name} is ${launch.status}: an agent changes only drafts`);
  return launch;
}

/**
 * A launch `by` may change: an agent, a draft (`draftOf`); a person, one not being made at Google
 * and not ended. Its campaign's own settings (`campaign`) only until it is at Google, but its notes.
 */
async function editableOf(db, id, by, campaign = null) {
  if (by !== PERSON) return await draftOf(db, id);
  const launch = await launchOf(db, id);
  if (launch.status === "publishing") throw new Error(`The launch ${launch.name} is being made at Google: change it once that is done`);
  if (launch.status === "ended") throw new Error(`The launch ${launch.name} has ended: make a new one`);
  const atGoogle = ["published", "live"].includes(launch.status);
  if (atGoogle && campaign && Object.keys(campaign).some((k) => k !== "notes")) {
    throw new Error(`The launch ${launch.name}'s campaign is at Google: change its budget, end and targets with the actions (Pause, Set budget, Set end, Set target)`);
  }
  return launch;
}

/** A part of a launch that Google has, which is not changed or removed here; an ad is changed (it becomes a new one). */
function notMade(row, what, changing = false) {
  if (!has(row.resource_name)) return;
  if (changing && what === "ad") return;
  throw new Error(`The ${what} ${row.name || row.text || row.id} is at Google: pause or remove it there, with the actions`);
}

/** The client's account: the one given (its id or customer id), or its only one. */
async function accountFor(db, client, given) {
  const accounts = await accountsOf(db, client.id);
  if (!has(given)) {
    if (accounts.length === 1) return accounts[0];
    throw new Error(
      accounts.length
        ? `${client.name} has ${accounts.length} accounts: say which (${accounts.map((a) => `${a.id} ${a.customer_id}`).join(", ")})`
        : `${client.name} has no Google Ads account yet: an admin gives it one in Google Ads accounts`,
    );
  }
  const g = String(given).replace(/-/g, "").trim();
  const found = accounts.find((a) => String(a.id) === g || a.customer_id === g);
  if (!found) throw new Error(`The account ${given} is not one of ${client.name}'s`);
  return found;
}

/** Ids of a list, as whole numbers, or an error naming what they are. */
const idsOf = (v, what) => {
  if (v === null || v === undefined) return [];
  if (!Array.isArray(v)) throw new Error(`${what} is a list of ids`);
  return v.map((x) => {
    const n = Number(x);
    if (!Number.isInteger(n)) throw new Error(`${what} is a list of ids, not ${JSON.stringify(x)}`);
    return n;
  });
};

/** Rows of `table` by id that are the client's or the agency's own (no client): an error names any other. */
async function ownRows(db, table, ids, client, what) {
  if (!ids.length) return;
  const rows = await db[table].where({ id: { in: ids } }).limit(ROWS).rows();
  const found = new Map(rows.map((r) => [r.id, r]));
  for (const id of ids) {
    const r = found.get(id);
    if (!r) throw new Error(`There is no ${what} ${id}`);
    if (has(r.client) && r.client !== client.id) throw new Error(`The ${what} ${id} is another client's, not ${client.name}'s`);
  }
}

/** The launch's client, for checking what a row names. */
async function clientOfLaunch(db, launch) {
  if (!has(launch.client)) throw new Error(`The launch ${launch.name} has no client yet: save the launch with its client first`);
  return await clientOf(db, launch.client);
}

/** A group of the launch, by id. */
async function groupOf(db, launch, id) {
  const group = await db.ga_launch_groups.where({ id: idOf(id, "ad group") }).first();
  if (!group || group.launch !== launch.id) throw new Error(`The ad group ${id} is not one of the launch ${launch.name}'s`);
  return group;
}

/** A row of a launch's table, by id. */
async function partOf(db, table, launch, id) {
  const row = await db[table].where({ id: idOf(id, KIND[table]) }).first();
  if (!row || row.launch !== launch.id) throw new Error(`The ${KIND[table]} ${id} is not one of the launch ${launch.name}'s`);
  return row;
}

/** Make a draft launch, or change one: `{ launch, ...fields }`. Answers `{ launch }`, the row as saved. */
async function saveLaunch(db, args, by = AGENT) {
  const values = valuesOf("ga_launches", args, ["launch"], by);
  const existing = has(args.launch) ? await editableOf(db, args.launch, by, values) : null;
  if (!existing && !has(values.name)) throw new Error("A new launch needs a name: the campaign's name at Google");
  const clientGiven = has(values.client) ? await clientOf(db, values.client) : null;
  if (!existing && !clientGiven) throw new Error("A new launch needs its client");
  const client = clientGiven || (await clientOfLaunch(db, existing));
  if (clientGiven) values.client = client.id;
  // The account: given, or the client's only one for a new launch or a new client; checked to be the client's.
  if (has(values.account) || !existing || (clientGiven && existing.client !== client.id)) values.account = (await accountFor(db, client, values.account)).id;
  await ownRows(db, "ga_negative_lists", idsOf(values.negative_lists, "negative_lists"), client, "negative keyword list");
  if (existing) {
    if (Object.keys(values).length) await db.ga_launches.where({ id: existing.id }).update(values);
    return { launch: await db.ga_launches.where({ id: existing.id }).first() };
  }
  const { id } = await db.ga_launches.insert({ type: "search", ...values, status: "draft" });
  return { launch: await db.ga_launches.where({ id }).first() };
}

/** Add an ad group (or asset group) to a draft, or change one: `{ launch, group, ...fields }`. */
async function saveGroup(db, args, by = AGENT) {
  const launch = await editableOf(db, args.launch, by);
  const values = valuesOf("ga_launch_groups", args, ["launch", "group"], by);
  if (has(args.group)) {
    const group = await groupOf(db, launch, args.group);
    notMade(group, "ad group");
    if (Object.keys(values).length) await db.ga_launch_groups.where({ id: group.id }).update(values);
    return { launch, group: group.id };
  }
  if (!has(values.name)) throw new Error("A new ad group needs a name");
  const { id } = await db.ga_launch_groups.insert({ ...values, launch: launch.id });
  return { launch, group: id };
}

/** Add an ad (or an asset group's assets) to a draft, or change one: `{ launch, ad, ...fields }`. */
async function saveAd(db, args, by = AGENT) {
  const launch = await editableOf(db, args.launch, by);
  const values = valuesOf("ga_launch_ads", args, ["launch", "ad"], by);
  const client = await clientOfLaunch(db, launch);
  if (has(values.group)) values.group = (await groupOf(db, launch, values.group)).id;
  await ownRows(db, "ga_media", [...idsOf(values.pictures, "pictures"), ...idsOf(values.logos, "logos")], client, "picture or logo");
  await ownRows(db, "ga_videos", idsOf(values.videos, "videos"), client, "video");
  if (has(values.brief)) values.brief = String(values.brief);
  if (has(args.ad)) {
    const ad = await partOf(db, "ga_launch_ads", launch, args.ad);
    notMade(ad, "ad", true);
    if (has(ad.resource_name) && has(values.group) && values.group !== ad.group) throw new Error("The ad is at Google in its ad group: make a new ad in the other one");
    if (Object.keys(values).length) await db.ga_launch_ads.where({ id: ad.id }).update(values);
    return { launch, ad: ad.id };
  }
  if (!has(values.group)) throw new Error("A new ad goes in one of the launch's ad groups: say which");
  const { id } = await db.ga_launch_ads.insert({ ...values, launch: launch.id });
  return { launch, ad: id };
}

/**
 * Add keywords and negatives to a draft (`{ launch, group, keywords: [{ text, match_type, negative,
 * max_cpc_micros }] }`; no group for a negative of the whole campaign), or change one (`{ launch,
 * keyword, ...fields }`). Answers the ids.
 */
async function saveKeywords(db, args, by = AGENT) {
  const launch = await editableOf(db, args.launch, by);
  if (has(args.keyword)) {
    const values = valuesOf("ga_launch_keywords", args, ["launch", "keyword"], by);
    const row = await partOf(db, "ga_launch_keywords", launch, args.keyword);
    notMade(row, "keyword");
    if (has(values.group)) values.group = (await groupOf(db, launch, values.group)).id;
    if (has(values.match_type)) values.match_type = String(values.match_type).toUpperCase();
    if (Object.keys(values).length) await db.ga_launch_keywords.where({ id: row.id }).update(values);
    return { launch, keywords: [row.id] };
  }
  const { keywords, ...rest } = args;
  if (!Array.isArray(keywords) || !keywords.length) throw new Error("Give keywords: a list of { text, match_type, negative }");
  if (keywords.length > 200) throw new Error("At most 200 keywords at once");
  const shared = valuesOf("ga_launch_keywords", rest, ["launch"], by);
  const group = has(shared.group) ? (await groupOf(db, launch, shared.group)).id : null;
  const rows = keywords.map((k) => {
    const values = valuesOf("ga_launch_keywords", typeof k === "string" ? { text: k } : k, [], by);
    if (has(values.group)) throw new Error("Give the ad group once, beside the keywords");
    if (!has(values.text)) throw new Error("A keyword needs its text");
    const negative = values.negative === true;
    if (!negative && group === null) throw new Error(`"${values.text}" is a keyword: it goes in an ad group. Only a negative is the whole campaign's`);
    return { ...values, launch: launch.id, group, negative, match_type: String(values.match_type || (negative ? "EXACT" : "PHRASE")).toUpperCase() };
  });
  const ids = [];
  for (const row of rows) ids.push((await db.ga_launch_keywords.insert(row)).id);
  return { launch, keywords: ids };
}

/** Add an asset (sitelink, callout, structured snippet, picture, logo or business name) to a draft, or change one: `{ launch, asset, ...fields }`. */
async function saveAsset(db, args, by = AGENT) {
  const launch = await editableOf(db, args.launch, by);
  const values = valuesOf("ga_launch_assets", args, ["launch", "asset"], by);
  const client = await clientOfLaunch(db, launch);
  if (has(values.group)) values.group = (await groupOf(db, launch, values.group)).id;
  if (has(values.media)) {
    values.media = idOf(values.media, "picture or logo");
    await ownRows(db, "ga_media", [values.media], client, "picture or logo");
  }
  if (has(values.brief)) values.brief = String(values.brief);
  if (has(args.asset)) {
    const row = await partOf(db, "ga_launch_assets", launch, args.asset);
    notMade(row, "asset");
    if (Object.keys(values).length) await db.ga_launch_assets.where({ id: row.id }).update(values);
    return { launch, asset: row.id };
  }
  if (!has(values.kind)) throw new Error("A new asset needs its kind");
  const { id } = await db.ga_launch_assets.insert({ ...values, launch: launch.id });
  return { launch, asset: id };
}

/** Add who an ad group reaches (a segment, custom segment, topic, placement or search theme) to a draft, or change one: `{ launch, target, ...fields }`. */
async function saveTarget(db, args, by = AGENT) {
  const launch = await editableOf(db, args.launch, by);
  const values = valuesOf("ga_launch_targets", args, ["launch", "target"], by);
  if (has(values.group)) values.group = (await groupOf(db, launch, values.group)).id;
  if (has(values.google_id)) values.google_id = String(values.google_id);
  if (has(args.target)) {
    const row = await partOf(db, "ga_launch_targets", launch, args.target);
    notMade(row, "target");
    if (Object.keys(values).length) await db.ga_launch_targets.where({ id: row.id }).update(values);
    return { launch, target: row.id };
  }
  if (!has(values.kind)) throw new Error("A new target needs its kind");
  if (!has(values.group)) throw new Error("Targeting is an ad group's: say which");
  const { id } = await db.ga_launch_targets.insert({ ...values, launch: launch.id });
  return { launch, target: id };
}

/** Remove part of a draft: an ad group (with its ads, keywords, assets and targeting), an ad, a keyword, an asset or a target. */
async function remove(db, args, by = AGENT) {
  const launch = await editableOf(db, args.launch, by);
  const which = ["group", "ad", "keyword", "asset", "target"].filter((k) => has(args[k]));
  if (which.length !== 1) throw new Error("Say one thing to remove: group, ad, keyword, asset or target, by its id");
  const [k] = which;
  if (k === "group") {
    const group = await groupOf(db, launch, args.group);
    notMade(group, "ad group");
    for (const t of ["ga_launch_ads", "ga_launch_keywords", "ga_launch_assets", "ga_launch_targets"]) {
      for (const r of await db[t].where({ group: group.id }).limit(ROWS).rows()) notMade(r, KIND[t]);
    }
    for (const t of ["ga_launch_ads", "ga_launch_keywords", "ga_launch_assets", "ga_launch_targets"]) await db[t].where({ group: group.id }).delete();
    await db.ga_launch_groups.where({ id: group.id }).delete();
    return { launch, removed: { group: group.id } };
  }
  const table = { ad: "ga_launch_ads", keyword: "ga_launch_keywords", asset: "ga_launch_assets", target: "ga_launch_targets" }[k];
  const row = await partOf(db, table, launch, args[k]);
  notMade(row, KIND[table]);
  await db[table].where({ id: row.id }).delete();
  return { launch, removed: { [k]: row.id } };
}

module.exports = { AGENT, PERSON, AGENT_FIELDS, WHOSE, valuesOf, editableOf, clientOf, accountsOf, launchOf, draftOf, saveLaunch, saveGroup, saveAd, saveKeywords, saveAsset, saveTarget, remove };
