// **The agency's screen** (TODO-google-ads GA16.1), as Meta ads' MA11.1: one admin screen, *Google
// ads*, opened from the module's card, and the routes it calls.
//
// The screen (`screen.js`) is a script the admin's page imports and mounts (§15.1l), served by the
// route `/screen.js`. Every other route answers JSON to an admin and 403 to anyone else, and reads
// and writes the tables as that admin (`req.feldspar.db`), so a change made here is the admin's, as
// one made in Data → Tables would be. The tables an admin's request reads keep the credentials
// hidden, so **nothing here calls Google**: what Google must do is the services', asked for by a
// row or a tick, as the agents ask (GA15):
//
// - Look again: the service health lists what a connection reaches (`discover`).
// - Tracking fixes: a row of `ga_tracking_fixes`, which the service tracking checks and sends.
// - Media: the file goes to the admin's own upload route (`/upload/google-ads-media/media/…`), then
//   `POST /media` adds its row, which the service media checks; YouTube videos and imports are rows.
// - The launch builder: the parts saved through `drafts.js` as a person; Check with Google is a
//   tick the service launches answers; Approve, Turn on and policy exemptions are the actions' own
//   code (`publish.js`), as the admin; a targeting search is a row the service answers.
// - Search terms: Add (as a keyword of its ad group) and Exclude (as a negative of its ad group or
//   campaign) are rows of `ga_requests` (`requests.ask`, via the screen), made by the service
//   launches within the client's limits and logged as the admin's.
// - Recommendations are shown, never applied (decision 9); alerts are dismissed; the change log
//   shows the module's writes and, marked, the changes Google's history shows were made outside it.
// - The portal (GA16.3): writing the client portal's project into an application, and building it.

"use strict";

const { settingsOf } = require("./settings.js");
const drafts = require("./drafts.js");
const publish = require("./publish.js");
const requests = require("./requests.js");
const launches = require("./launches.js");
const display = require("./display.js");
const pmax = require("./pmax.js");
const demandgen = require("./demandgen.js");
const { youtubeId } = require("./media.js");
const { MEDIA_STORE, MEDIA_FOLDER } = require("./tables.js");

const ROWS = 1000;
const SHOWN = 200;
const DAY_MS = 24 * 60 * 60 * 1000;
const has = (v) => v !== null && v !== undefined && v !== "";
const list = (v) => (Array.isArray(v) ? v : v === null || v === undefined ? [] : [v]);
const dayOf = (v) => (has(v) ? (v instanceof Date ? v.toISOString() : String(v)).slice(0, 10) : null);

/** The configuration the module was loaded with: `onLoad`'s, kept by `agents.js`. */
const settings = () => settingsOf(require("./agents.js").configuration());

/** A refusal the screen shows as it is: 400, or 404 for what is not there. */
class Refused extends Error {
  constructor(message, status = 400) {
    super(message);
    this.status = status;
  }
}

/** The fields of a client the screen writes. Money is in micros, as the table keeps it. */
const CLIENT_FIELDS = [
  "name", "contact", "currency", "monthly_spend_limit_micros", "daily_budget_limit_micros", "target_cpa_micros", "target_roas", "brand_terms", "conversion_stages",
  "notes", "client_approves",
];
const MICROS = ["monthly_spend_limit_micros", "daily_budget_limit_micros", "target_cpa_micros"];

const intOf = (v, what) => {
  const n = Number(v);
  if (!has(v) || !Number.isInteger(n)) throw new Refused(`${what} is not a number: ${JSON.stringify(v ?? null)}`);
  return n;
};

/** Only these: a request's values, refusing any other. */
function only(body, fields) {
  const out = {};
  for (const [k, v] of Object.entries(body || {})) {
    if (!fields.includes(k)) throw new Refused(`${k} is not something this screen sets. It sets: ${fields.join(", ")}`);
    out[k] = v === "" ? null : v;
  }
  return out;
}

const found = async (table, id, what) => {
  const row = await table.where({ id: intOf(id, what) }).first();
  if (!row) throw new Refused(`There is no ${what} ${id}`, 404);
  return row;
};

const clientWhere = (query) => (has(query.client) ? { client: intOf(query.client, "client") } : {});

/** The ids of a client's accounts, or null for every client. */
async function accountIdsOf(db, query) {
  if (!has(query.client)) return null;
  return (await db.ga_accounts.where({ client: intOf(query.client, "client") }).limit(ROWS).rows()).map((a) => a.id);
}

//
// Clients and accounts
//

/** Clients, connections, accounts and the clients' people: the clients tab. */
async function state(db) {
  const [clients, connections, accounts, people] = await Promise.all([
    db.ga_clients.orderBy("name").limit(ROWS).rows(),
    db.ga_connections.orderBy("name").limit(ROWS).rows(),
    db.ga_accounts.orderBy("name").limit(ROWS).rows(),
    db.ga_client_users.orderBy("id").limit(ROWS).rows(),
  ]);
  return {
    clients,
    // Never the credentials, though the admin's read hides them already.
    connections: connections.map(({ credentials: _c, ...c }) => c),
    accounts,
    people,
  };
}

async function saveClient(db, body) {
  const { id, ...rest } = body || {};
  const values = only(rest, CLIENT_FIELDS);
  for (const k of MICROS) if (has(values[k])) values[k] = intOf(values[k], k);
  if (has(values.target_roas)) {
    values.target_roas = Number(values.target_roas);
    if (!Number.isFinite(values.target_roas) || values.target_roas <= 0) throw new Refused("The target return on ad spend is a number, like 4 for 400%");
  }
  if (has(values.currency)) values.currency = String(values.currency).trim().toUpperCase();
  if ("client_approves" in values) values.client_approves = values.client_approves === true;
  if (has(id)) {
    const client = await found(db.ga_clients, id, "client");
    if (Object.keys(values).length) await db.ga_clients.where({ id: client.id }).update(values);
    return { client: await db.ga_clients.where({ id: client.id }).first() };
  }
  if (!has(values.name)) throw new Refused("A new client needs a name");
  return { client: await db.ga_clients.insert(values) };
}

/** Give an account its client (or none), or hide one the agency does not run. A manager gets no client. */
async function assign(db, body) {
  const account = await found(db.ga_accounts, body?.account, "account");
  const values = {};
  if ("client" in (body || {})) {
    const client = has(body.client) ? (await found(db.ga_clients, body.client, "client")).id : null;
    if (client !== null && account.is_manager) throw new Refused(`${account.name || account.customer_id} is a manager account: give a client the accounts under it`);
    values.client = client;
  }
  if ("hidden" in (body || {})) values.hidden = body.hidden === true;
  if (!Object.keys(values).length) throw new Refused("Say the client, or whether to hide it");
  await db.ga_accounts.where({ id: account.id }).update(values);
  return { account: await db.ga_accounts.where({ id: account.id }).first() };
}

/** Have the service health list what a connection reaches again. */
async function lookAgain(db, id) {
  const conn = await found(db.ga_connections, id, "connection");
  await db.ga_connections.where({ id: conn.id }).update({ discover: true });
  return { connection: conn.id, discover: true };
}

/** Add one of the instance's users to a client's people, by email. */
async function addPerson(db, clientId, body) {
  const client = await found(db.ga_clients, clientId, "client");
  const email = String(body?.email ?? "").trim();
  if (!email) throw new Refused("Say the person's email: they need a user of this instance");
  const user = (await db.users.where({ email }).first()) || (await db.users.where({ email: email.toLowerCase() }).first());
  if (!user) throw new Refused(`No user has the email ${email}: make one in Users first, with a role below admin`, 404);
  // The users table's column is `role`; v1's name, `role_id`, is the route caller's.
  if (Number(user.role ?? user.role_id) === publish.ADMIN_ROLE) throw new Refused(`${email} is an admin, who reads everything already: a client's people are users below admin`);
  const known = await db.ga_client_users.where({ member: user.id, client: client.id }).first();
  const values = { email: user.email, may_approve: body.may_approve === true, notes: has(body.notes) ? String(body.notes) : null };
  if (known) {
    await db.ga_client_users.where({ id: known.id }).update(values);
    return { person: await db.ga_client_users.where({ id: known.id }).first() };
  }
  return { person: await db.ga_client_users.insert({ member: user.id, client: client.id, ...values }) };
}

async function changePerson(db, id, body) {
  const person = await found(db.ga_client_users, id, "client user");
  if (body?.remove === true) {
    await db.ga_client_users.where({ id: person.id }).delete();
    return { removed: person.id };
  }
  const values = only(body, ["may_approve", "notes"]);
  if ("may_approve" in values) values.may_approve = values.may_approve === true;
  await db.ga_client_users.where({ id: person.id }).update(values);
  return { person: await db.ga_client_users.where({ id: person.id }).first() };
}

//
// Tracking and conversion actions
//

/** Each account's tagging, its conversion actions, its campaigns' goals, and the fixes asked for. */
async function tracking(db, query) {
  const ids = await accountIdsOf(db, query);
  const accounts = (await db.ga_accounts.orderBy("name").limit(ROWS).rows()).filter((a) => !a.is_manager && has(a.client) && (ids === null || ids.includes(a.id)));
  const of = accounts.map((a) => a.id);
  const rowsOf = async (table, where = {}) => (of.length ? await db[table].where({ account: { in: of }, ...where }).limit(ROWS).rows() : []);
  const [actions, campaigns, fixes] = await Promise.all([
    rowsOf("ga_conversion_actions", { at_google: true }),
    rowsOf("ga_campaigns", { at_google: true }),
    rowsOf("ga_tracking_fixes"),
  ]);
  return {
    accounts: accounts.map((a) => ({
      ...a,
      actions: actions.filter((x) => x.account === a.id).sort((x, y) => String(x.name).localeCompare(String(y.name))),
      campaigns: campaigns
        .filter((c) => c.account === a.id && c.status !== "REMOVED")
        .map((c) => ({ id: c.id, name: c.name, status: c.status, channel_type: c.channel_type, final_url_suffix: c.final_url_suffix, tracking_problem: c.tracking_problem, bids_on: c.bids_on, conversions_30d: c.conversions_30d, conversions_note: c.conversions_note, conversion_problem: c.conversion_problem, stage_suggestion: c.stage_suggestion })),
      fixes: fixes.filter((f) => f.account === a.id).sort((x, y) => y.id - x.id).slice(0, 20),
    })),
  };
}

/** Ask the service tracking to fix an account's or campaign's tagging. */
async function fixTracking(db, body, user) {
  const values = only(body, ["account", "campaign", "auto_tagging", "set_suffix", "final_url_suffix"]);
  const account = await found(db.ga_accounts, values.account, "account");
  const campaign = has(values.campaign) ? await found(db.ga_campaigns, values.campaign, "campaign") : null;
  if (campaign && campaign.account !== account.id) throw new Refused("The campaign is another account's");
  const row = {
    account: account.id,
    campaign: campaign ? campaign.id : null,
    auto_tagging: !campaign && values.auto_tagging === true,
    set_suffix: values.set_suffix !== false,
    final_url_suffix: has(values.final_url_suffix) ? String(values.final_url_suffix) : null,
    status: "wanted",
    requested_by: user.id,
  };
  if (!row.auto_tagging && !row.set_suffix) throw new Refused("Say what to fix: auto-tagging, the final URL suffix, or both");
  return { fix: await db.ga_tracking_fixes.insert(row) };
}

//
// Media
//

async function media(db, query) {
  const where = clientWhere(query);
  const rows = await db.ga_media.where(where).orderBy("id", "desc").limit(SHOWN).rows();
  const uploads = rows.length ? await db.ga_media_uploads.where({ media: { in: rows.map((r) => r.id) } }).limit(ROWS).rows() : [];
  const videos = await db.ga_videos.where(where).orderBy("id", "desc").limit(SHOWN).rows();
  const imports = await db.ga_media_imports.orderBy("id", "desc").limit(20).rows();
  return { store: MEDIA_STORE, folder: MEDIA_FOLDER, media: rows.map((m) => ({ ...m, uploads: uploads.filter((u) => u.media === m.id) })), videos, imports };
}

/** A file the screen uploaded to the library's store, as a row the service media checks. */
async function addMedia(db, body) {
  const values = only(body, ["client", "name", "file", "kind", "notes"]);
  if (!has(values.file)) throw new Refused("Upload the file first: its path in the store");
  const file = String(values.file);
  if (!file.startsWith(`${MEDIA_FOLDER}/`) || file.includes("..")) throw new Refused(`The file is in the folder ${MEDIA_FOLDER} of the store ${MEDIA_STORE}`);
  const kind = values.kind === "logo" ? "logo" : "picture";
  const client = has(values.client) ? (await found(db.ga_clients, values.client, "client")).id : null;
  return {
    media: await db.ga_media.insert({ file, kind, client, name: has(values.name) ? String(values.name) : file.slice(MEDIA_FOLDER.length + 1), source: "upload", notes: values.notes ?? null }),
  };
}

/** Whether a launch's ads or assets use a picture, logo or video. */
async function usedBy(db, key, id) {
  const ads = (await db.ga_launch_ads.limit(ROWS).rows()).filter((a) => list(launches.json(a[key])).map(Number).includes(id));
  const assets = key === "videos" ? [] : await db.ga_launch_assets.where({ media: id }).limit(ROWS).rows();
  return ads.length + assets.length;
}

async function removeMedia(db, id) {
  const m = await found(db.ga_media, id, "file");
  const used = (await usedBy(db, "pictures", m.id)) + (await usedBy(db, "logos", m.id));
  if (used) throw new Refused(`${m.name} is used by ${used} ad${used === 1 ? "" : "s"} or assets of launches: take it out of them first`);
  if (await db.ga_media_uploads.where({ media: m.id }).count()) await db.ga_media_uploads.where({ media: m.id }).delete();
  await db.ga_media.where({ id: m.id }).delete();
  return { removed: m.id };
}

async function addVideo(db, body) {
  const values = only(body, ["client", "youtube_id", "name", "notes"]);
  const id = youtubeId(String(values.youtube_id ?? ""));
  if (!id) throw new Refused("Give the YouTube video's id, or its address");
  const client = has(values.client) ? (await found(db.ga_clients, values.client, "client")).id : null;
  return { video: await db.ga_videos.insert({ youtube_id: id, client, name: has(values.name) ? String(values.name) : id, source: "added", notes: values.notes ?? null }) };
}

async function removeVideo(db, id) {
  const v = await found(db.ga_videos, id, "video");
  const used = await usedBy(db, "videos", v.id);
  if (used) throw new Refused(`${v.name} is used by ${used} ad${used === 1 ? "" : "s"} of launches: take it out of them first`);
  await db.ga_videos.where({ id: v.id }).delete();
  return { removed: v.id };
}

/** Bring an account's pictures and videos, or a brief's pictures, into the library. */
async function importMedia(db, body) {
  const values = only(body, ["account", "brief", "client"]);
  if (has(values.account)) {
    const account = await found(db.ga_accounts, values.account, "account");
    return { import: await db.ga_media_imports.insert({ account: account.id, client: account.client ?? null, status: "wanted" }) };
  }
  if (!has(values.brief) || !has(values.client)) throw new Refused("Say the account, or the brief and its client");
  const client = await found(db.ga_clients, values.client, "client");
  return { import: await db.ga_media_imports.insert({ brief: String(values.brief), client: client.id, status: "wanted" }) };
}

//
// Launches
//

/** Google's limits on each type's texts, for the builder's counts as people type. */
const LIMITS = {
  search: { headlines: launches.RSA.headlines, descriptions: launches.RSA.descriptions, path: launches.RSA.path, asset: launches.ASSET_TEXT },
  display: { headlines: display.RDA.headlines, descriptions: display.RDA.descriptions, long_headline: display.RDA.long_headline, business_name: display.RDA.business_name, call_to_action: display.RDA.call_to_action },
  performance_max: { headlines: pmax.PMAX.headlines, long_headlines: pmax.PMAX.long_headlines, descriptions: pmax.PMAX.descriptions, business_name: pmax.PMAX.business_name, path: pmax.PMAX.path },
  demand_gen: { headlines: demandgen.DG.picture.headlines, long_headlines: demandgen.DG.video.long_headlines, descriptions: demandgen.DG.picture.descriptions, business_name: demandgen.DG.business_name },
};

/** What the builder's choices are, and the words it says them in. */
const CHOICES = {
  types: Object.keys(launches.TYPES),
  goals: launches.GOALS,
  bidding: Object.keys(launches.BIDDING),
  match_types: launches.MATCH_TYPES,
  asset_kinds: launches.ASSET_KINDS,
  snippet_headers: launches.SNIPPET_HEADERS,
  display_targets: display.TARGET_KINDS,
  pmax_signals: pmax.SIGNAL_KINDS,
  demand_gen_targets: demandgen.TARGET_KINDS,
  channels: Object.keys(demandgen.CHANNELS),
  pmax_calls_to_action: pmax.PMAX_CALLS_TO_ACTION,
};

async function launchList(db, query) {
  return { launches: await db.ga_launches.where(clientWhere(query)).orderBy("id", "desc").limit(SHOWN).rows(), choices: CHOICES };
}

/** A launch with its parts, its problems as the module finds them now, the portal's reviews, and what it can be made of. */
async function launchFull(db, id) {
  const launch = await found(db.ga_launches, id, "launch");
  const of = { launch: launch.id };
  const [groups, ads, keywords, assets, targets, reviews] = await Promise.all([
    db.ga_launch_groups.where(of).orderBy("id").limit(ROWS).rows(),
    db.ga_launch_ads.where(of).orderBy("id").limit(ROWS).rows(),
    db.ga_launch_keywords.where(of).orderBy("id").limit(ROWS).rows(),
    db.ga_launch_assets.where(of).orderBy("id").limit(ROWS).rows(),
    db.ga_launch_targets.where(of).orderBy("id").limit(ROWS).rows(),
    db.ga_launch_reviews.where(of).orderBy("id", "desc").limit(SHOWN).rows(),
  ]);
  const client = has(launch.client) ? await db.ga_clients.where({ id: launch.client }).first() : null;
  const mine = (rows) => rows.filter((r) => !has(r.client) || r.client === launch.client);
  const [accounts, library, videos, lists] = await Promise.all([
    has(launch.client) ? drafts.accountsOf(db, launch.client) : [],
    db.ga_media.orderBy("id", "desc").limit(ROWS).rows(),
    db.ga_videos.orderBy("id", "desc").limit(ROWS).rows(),
    db.ga_negative_lists.orderBy("name").limit(ROWS).rows(),
  ]);
  // Reviewed now, as the service would, without writing: it writes the same within seconds.
  let now = { problems: launch.problems, held: launch.held_because, version: launch.version, checked: "as the service launches last checked it" };
  try {
    const reviewed = launches.review(await launches.load(db, settings(), launch, Date.now()));
    now = { problems: launches.sorted(reviewed.problems), held: reviewed.held, version: reviewed.version, checked: "now" };
  } catch (_) {
    // What is stored stands.
  }
  let briefs = [];
  try {
    const table = db[settings().briefs_table];
    if (table) briefs = (await table.orderBy("id", "desc").limit(SHOWN).rows()).map((b) => ({ id: b.id, title: b.title, status: b.status, live_url: b.live_url }));
  } catch (_) {
    // The Marketing module's briefs are not readable here: the ad's brief is typed by id.
  }
  return {
    launch,
    client,
    groups,
    ads,
    keywords,
    assets,
    targets,
    reviews,
    now,
    accounts,
    media: mine(library).map((m) => ({ id: m.id, name: m.name, kind: m.kind, ratio: m.ratio, fits: m.fits, problem: m.problem })),
    videos: mine(videos).map((v) => ({ id: v.id, name: v.name, youtube_id: v.youtube_id, orientation: v.orientation, length: v.length, problem: v.problem })),
    negative_lists: mine(lists).map((l) => ({ id: l.id, name: l.name })),
    briefs,
    limits: LIMITS[launch.type] || LIMITS.search,
    choices: CHOICES,
  };
}

/** A launch's part saved by the builder, as a person (`drafts.PERSON`). */
async function saveLaunchPart(db, part, body) {
  const save = { launch: drafts.saveLaunch, group: drafts.saveGroup, ad: drafts.saveAd, keywords: drafts.saveKeywords, asset: drafts.saveAsset, target: drafts.saveTarget, remove: drafts.remove }[part];
  if (!save) throw new Refused(`Not a part of a launch: ${part}`, 404);
  try {
    const out = await save(db, body || {}, drafts.PERSON);
    // The launch's row as it now is, not as it was before the save.
    return { ...out, launch: await db.ga_launches.where({ id: (out.launch && out.launch.id) || body.launch }).first() };
  } catch (e) {
    if (e instanceof Refused) throw e;
    throw new Refused(e.message);
  }
}

async function check(db, id) {
  const launch = await found(db.ga_launches, id, "launch");
  if (!launches.CHECKED.includes(launch.status)) throw new Refused(`The launch is ${launch.status}: Google checks a launch before it is made`);
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true });
  return { launch: launch.id, check_requested: true };
}

/** A comment of the agency's on a launch, beside the portal's. */
async function comment(db, id, body, user) {
  const launch = await found(db.ga_launches, id, "launch");
  if (!has(String(body?.text ?? "").trim())) throw new Refused("Say something");
  return {
    review: await db.ga_launch_reviews.insert({
      launch: launch.id, kind: "comment", text: String(body.text), by: user.id, by_email: user.email ?? null, at: new Date().toISOString(), status: "done",
    }),
  };
}

const EXEMPT = { ad: "ga_launch_ads", keyword: "ga_launch_keywords" };

async function exemption(db, body, user) {
  const p = body || {};
  return await publish.requestExemption(db, settings(), { table: EXEMPT[p.table] || p.table, id: p.id, reason: p.reason }, user);
}

/** A search of Google's audience segments, topics or placements, for a launch's targeting, which the service launches answers. */
async function targeting(db, body) {
  const values = only(body, ["account", "kind", "query"]);
  const account = await found(db.ga_accounts, values.account, "account");
  if (!has(values.query)) throw new Refused("Say what to look for");
  return { search: await db.ga_targeting_searches.insert({ account: account.id, kind: values.kind || "segment", query: String(values.query).trim(), status: "wanted" }) };
}

//
// Search terms and recommendations
//

/** A client's search terms over the last `days`, added up by words and ad group, most cost first, with the changes asked for them. */
async function searchTerms(db, query) {
  const client = await found(db.ga_clients, query.client, "client");
  const days = Math.min(Math.max(Number(query.days) || 30, 1), 90);
  const from = dayOf(new Date(Date.now() - (days - 1) * DAY_MS));
  const rows = await launches.allRows(db.ga_search_terms, { client: client.id, day: { gte: from } });
  const sums = new Map();
  for (const r of rows) {
    const key = `${r.search_term}\u0000${r.ad_group ?? r.group_id}\u0000${r.currency}`;
    const s = sums.get(key) || { id: r.id, search_term: r.search_term, status: r.status, campaign: r.campaign, ad_group: r.ad_group, keyword: r.keyword_text, match_type: r.match_type, currency: r.currency, cost_micros: 0, impressions: 0, clicks: 0, conversions: 0, conversions_value: 0 };
    s.cost_micros += Number(r.cost_micros) || 0;
    s.impressions += Number(r.impressions) || 0;
    s.clicks += Number(r.clicks) || 0;
    s.conversions += Number(r.conversions) || 0;
    s.conversions_value += Number(r.conversions_value) || 0;
    if (r.id > s.id) Object.assign(s, { id: r.id, status: r.status });
    sums.set(key, s);
  }
  const terms = [...sums.values()].sort((a, b) => b.cost_micros - a.cost_micros || b.clicks - a.clicks).slice(0, SHOWN);
  const named = async (table, ids) => {
    const want = [...new Set(ids.filter(has))];
    return new Map(want.length ? (await db[table].where({ id: { in: want } }).limit(ROWS).rows()).map((r) => [r.id, r.name]) : []);
  };
  const groups = await named("ga_ad_groups", terms.map((t) => t.ad_group));
  const campaigns = await named("ga_campaigns", terms.map((t) => t.campaign));
  // The changes asked for these terms lately, so the screen says what is on its way.
  const asked = await db.ga_requests.where({ asked_at: { gte: new Date(Date.now() - 7 * DAY_MS).toISOString() } }).orderBy("id", "desc").limit(ROWS).rows();
  const rowIds = new Set(rows.map((r) => r.id));
  return {
    client: { id: client.id, name: client.name },
    days,
    from,
    terms: terms.map((t) => ({ ...t, ad_group_name: groups.get(t.ad_group) ?? null, campaign_name: campaigns.get(t.campaign) ?? null })),
    requests: asked.filter((r) => has(r.search_term) && rowIds.has(r.search_term)),
  };
}

async function addTerm(db, body, user, kind) {
  const p = only(body, ["search_term", "match_type", "level"]);
  try {
    return { request: await requests.ask(db, user, kind, p, null, Date.now(), "screen") };
  } catch (e) {
    throw new Refused(e.message);
  }
}

async function request(db, id) {
  return { request: await found(db.ga_requests, id, "request") };
}

async function recommendations(db, query) {
  const ids = await accountIdsOf(db, query);
  const where = { at_google: true, ...(ids === null ? {} : { account: { in: ids } }) };
  const rows = (await db.ga_recommendations.where(where).orderBy("id", "desc").limit(ROWS).rows()).filter((r) => !r.dismissed).slice(0, SHOWN);
  const named = [...new Set(rows.map((r) => r.campaign_resource).filter(has))];
  const campaigns = named.length ? await db.ga_campaigns.where({ resource_name: { in: named } }).limit(ROWS).rows() : [];
  const accounts = (await db.ga_accounts.limit(ROWS).rows()).filter((a) => ids === null || ids.includes(a.id));
  return {
    recommendations: rows.map((r) => ({ ...r, campaign_name: campaigns.find((c) => c.resource_name === r.campaign_resource)?.name ?? null })),
    auto_applied: accounts.filter((a) => list(launches.json(a.auto_applied_recommendations)).length).map((a) => ({ account: a.id, name: a.name, customer_id: a.customer_id, types: launches.json(a.auto_applied_recommendations) })),
  };
}

//
// Alerts and the change log
//

async function alertList(db, query) {
  const all = query.all === "1" || query.all === "true";
  const rows = await db.ga_alerts.where(clientWhere(query)).orderBy("id", "desc").limit(ROWS).rows();
  return { alerts: rows.filter((a) => all || (!has(a.resolved_at) && a.dismissed !== true)).slice(0, SHOWN) };
}

async function dismiss(db, id, user) {
  const alert = await found(db.ga_alerts, id, "alert");
  await db.ga_alerts.where({ id: alert.id }).update({ dismissed: true, seen_by: user.id });
  return { alert: alert.id, dismissed: true };
}

/** The change log, newest first: the module's writes, and those made outside it, which the screen marks. */
async function changeList(db, query) {
  const where = {};
  if (has(query.object)) where.object = String(query.object);
  if (query.origin === "outside" || query.origin === "module") where.origin = query.origin;
  const ids = await accountIdsOf(db, query);
  if (ids !== null) where.account = { in: ids };
  return { changes: await db.ga_changes.where(where).orderBy("changed_at", "desc").limit(SHOWN).rows() };
}

//
// The routes
//

const asRefusal = (run) => async (...args) => {
  try {
    return await run(...args);
  } catch (e) {
    if (e instanceof Refused) throw e;
    throw new Refused(e.message);
  }
};

/** The routes, each `[method, url, handler(db, req, user)]`. */
const HANDLERS = [
  ["get", "/state", (db) => state(db)],
  ["post", "/clients", (db, req) => saveClient(db, req.body)],
  ["post", "/assign", (db, req) => assign(db, req.body)],
  ["post", "/connections/:id/look-again", (db, req) => lookAgain(db, req.params.id)],
  ["post", "/clients/:id/people", (db, req) => addPerson(db, req.params.id, req.body)],
  ["post", "/people/:id", (db, req) => changePerson(db, req.params.id, req.body)],
  ["get", "/tracking", (db, req) => tracking(db, req.query || {})],
  ["post", "/tracking/fix", (db, req, user) => fixTracking(db, req.body, user)],
  ["get", "/media", (db, req) => media(db, req.query || {})],
  ["post", "/media", (db, req) => addMedia(db, req.body)],
  ["post", "/media/:id/remove", (db, req) => removeMedia(db, req.params.id)],
  ["post", "/videos", (db, req) => addVideo(db, req.body)],
  ["post", "/videos/:id/remove", (db, req) => removeVideo(db, req.params.id)],
  ["post", "/media/import", (db, req) => importMedia(db, req.body)],
  ["get", "/launches", (db, req) => launchList(db, req.query || {})],
  ["get", "/launches/:id", (db, req) => launchFull(db, req.params.id)],
  ["post", "/launch/:part", (db, req) => saveLaunchPart(db, req.params.part, req.body)],
  ["post", "/launches/:id/check", (db, req) => check(db, req.params.id)],
  ["post", "/launches/:id/approve", asRefusal((db, req, user) => publish.approve(db, settings(), intOf(req.params.id, "launch"), user))],
  ["post", "/launches/:id/turn-on", asRefusal((db, req, user) => publish.requestTurnOn(db, settings(), intOf(req.params.id, "launch"), user, has(req.body?.at) ? req.body.at : null))],
  ["post", "/launches/:id/comment", (db, req, user) => comment(db, req.params.id, req.body, user)],
  ["post", "/exemption", asRefusal((db, req, user) => exemption(db, req.body, user))],
  ["post", "/targeting", (db, req) => targeting(db, req.body)],
  ["get", "/targeting/:id", async (db, req) => ({ search: await found(db.ga_targeting_searches, req.params.id, "search") })],
  ["get", "/search-terms", (db, req) => searchTerms(db, req.query || {})],
  ["post", "/search-terms/add", (db, req, user) => addTerm(db, req.body, user, "add_keyword")],
  ["post", "/search-terms/exclude", (db, req, user) => addTerm(db, req.body, user, "add_negative")],
  ["get", "/requests/:id", (db, req) => request(db, req.params.id)],
  ["get", "/recommendations", (db, req) => recommendations(db, req.query || {})],
  ["get", "/alerts", (db, req) => alertList(db, req.query || {})],
  ["post", "/alerts/:id/dismiss", (db, req, user) => dismiss(db, req.params.id, user)],
  ["get", "/changes", (db, req) => changeList(db, req.query || {})],
  ["get", "/portal", asRefusal((db, req) => require("./portal-project.js").status(req.feldspar.apps))],
  ["post", "/portal", asRefusal((db, req) => require("./portal-project.js").write(req.feldspar.apps, req.body || {}))],
];

/** Run `handler` for an admin and answer what it answers, or `{ error }`. */
async function respond(req, res, handler) {
  try {
    if (!requests.adminOf(req.user)) return res.status(403).json({ error: "The Google ads screen is an admin's" });
    const body = await handler(req.feldspar.db, req, req.user);
    return res.json(body ?? {});
  } catch (e) {
    const status = e && Number.isInteger(e.status) ? e.status : 400;
    return res.status(status).json({ error: (e && e.message) || String(e) });
  }
}

/** The screen's script, as an ES module: `screen.js`'s function, called once. Not held to admins: it
 * is code, the same for everyone, and every route it calls is. */
function serveScreen(_req, res) {
  const { screen } = require("./screen.js");
  res.set("content-type", "text/javascript; charset=utf-8");
  res.set("cache-control", "no-cache");
  return res.send(`const made = (${screen.toString()})();\nexport const mount = made.mount;\n`);
}

const routes = [
  { method: "get", url: "/screen.js", callback: serveScreen },
  ...HANDLERS.map(([method, url, handler]) => ({ method, url, callback: (req, res) => respond(req, res, handler) })),
];

const admin_screens = [{ name: "agency", label: "Google ads", script: "/screen.js", scope: "admin" }];

module.exports = { routes, admin_screens, HANDLERS, LIMITS, CHOICES, Refused };
