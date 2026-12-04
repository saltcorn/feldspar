// **The agency's screens** (TODO-meta-ads MA11.1): one admin screen, *Meta ads*, opened from the
// module's card, and the routes it calls.
//
// The screen (`screen.js`) is a script the admin imports and mounts in its own page (§15.1l); it
// is served by the route `/screen.js`. Every other route answers JSON to an admin and 403 to anyone
// else, and reads and writes the tables as that admin (`req.feldspar.db`), so a change made here
// is the admin's, as one made in Data → Tables would be. What happens next is the services': a
// launch saved is reviewed by the launches service, Check with Meta is a tick it answers, a picture
// added is checked by the media service, an approval is the action's own code (`publish.approve`).
// Nothing here calls Meta, and no token is read: the tables an admin's request reads keep them
// hidden.
//
// - Clients: their limits and whether they approve in the portal, their ad accounts, pages,
//   Instagram accounts and datasets, what the connections found without a client, and the client's
//   people (`ma_client_users`, MA11.2).
// - Media: the library, with upload. The screen sends the file to the admin's own upload route
//   (`/upload/meta-ads-media/media/…`), and `POST /media` adds its row.
// - Launches: the builder, with its problems, Meta's objections and previews, Check with Meta,
//   Approve, Turn on, and the portal's approvals and comments.
// - Alerts and the change log.
// - The portal (MA11.3): writing the client portal's project into an application, and building it.

"use strict";

const { settingsOf } = require("./settings.js");
const drafts = require("./drafts.js");
const publish = require("./publish.js");
const { MEDIA_STORE, MEDIA_FOLDER } = require("./tables.js");

const ADMIN_ROLE = 1;
const ROWS = 1000;
const SHOWN = 200;
const has = (v) => v !== null && v !== undefined && v !== "";

/** The configuration the module was loaded with: `onLoad`'s, kept by `agents.js`. */
const settings = () => settingsOf(require("./agents.js").configuration());

/** A refusal the screen shows as it is: 400, or 404 for what is not there. */
class Refused extends Error {
  constructor(message, status = 400) {
    super(message);
    this.status = status;
  }
}

/** The fields of a client the screen writes. */
const CLIENT_FIELDS = ["name", "contact", "currency", "monthly_spend_limit", "daily_budget_limit", "target_cost_per_result", "notes", "client_approves"];

const intOf = (v, what) => {
  const n = Number(v);
  if (!Number.isInteger(n)) throw new Refused(`${what} is not a number: ${JSON.stringify(v)}`);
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

//
// What the screen reads
//

/** Clients, connections and what they found: the clients tab. */
async function state(db) {
  const [clients, connections, accounts, assets, people] = await Promise.all([
    db.ma_clients.orderBy("name").limit(ROWS).rows(),
    db.ma_connections.orderBy("name").limit(ROWS).rows(),
    db.ma_accounts.orderBy("name").limit(ROWS).rows(),
    db.ma_assets.orderBy("name").limit(ROWS).rows(),
    db.ma_client_users.orderBy("id").limit(ROWS).rows(),
  ]);
  return {
    clients,
    // Never the token, though the admin's read hides it already.
    connections: connections.map(({ token: _token, ...c }) => c),
    accounts,
    assets,
    people,
  };
}

async function media(db, query) {
  const where = has(query.client) ? { client: intOf(query.client, "client") } : {};
  const rows = await db.ma_media.where(where).orderBy("id", "desc").limit(SHOWN).rows();
  const uploads = rows.length ? await db.ma_media_uploads.where({ media: { in: rows.map((r) => r.id) } }).limit(ROWS).rows() : [];
  return { store: MEDIA_STORE, folder: MEDIA_FOLDER, media: rows.map((m) => ({ ...m, uploads: uploads.filter((u) => u.media === m.id) })) };
}

async function launchList(db, query) {
  const where = has(query.client) ? { client: intOf(query.client, "client") } : {};
  return { launches: await db.ma_launches.where(where).orderBy("id", "desc").limit(SHOWN).rows() };
}

/** A launch with its parts, the portal's reviews, and what it can be made of. */
async function launchFull(db, id) {
  const launch = await db.ma_launches.where({ id: intOf(id, "launch") }).first();
  if (!launch) throw new Refused(`There is no launch ${id}`, 404);
  const [adsets, ads, reviews, accounts, assets, library] = await Promise.all([
    db.ma_launch_adsets.where({ launch: launch.id }).orderBy("id").limit(ROWS).rows(),
    db.ma_launch_ads.where({ launch: launch.id }).orderBy("id").limit(ROWS).rows(),
    db.ma_launch_reviews.where({ launch: launch.id }).orderBy("id", "desc").limit(SHOWN).rows(),
    db.ma_accounts.where({ client: launch.client }).orderBy("name").limit(ROWS).rows(),
    db.ma_assets.where({ client: launch.client }).orderBy("name").limit(ROWS).rows(),
    db.ma_media.where({ client: launch.client }).orderBy("id", "desc").limit(SHOWN).rows(),
  ]);
  let briefs = [];
  try {
    const table = db[settings().briefs_table];
    if (table) briefs = (await table.orderBy("id", "desc").limit(SHOWN).rows()).map((b) => ({ id: b.id, title: b.title, status: b.status, live_url: b.live_url }));
  } catch (_) {
    // The Marketing module's briefs are not readable here: the ad's brief is typed by id.
  }
  return {
    launch,
    adsets,
    ads,
    reviews,
    accounts,
    assets,
    media: library.map((m) => ({ id: m.id, name: m.name, kind: m.kind, ratio: m.ratio, problem: m.problem })),
    briefs,
  };
}

async function alertList(db, query) {
  const all = query.all === "1" || query.all === "true";
  const rows = await db.ma_alerts.orderBy("id", "desc").limit(ROWS).rows();
  return { alerts: rows.filter((a) => all || (!has(a.resolved_at) && a.dismissed !== true)).slice(0, SHOWN) };
}

async function changeList(db, query) {
  const where = {};
  if (has(query.object)) where.object = String(query.object);
  const rows = await db.ma_changes.where(where).orderBy("id", "desc").limit(SHOWN).rows();
  return { changes: rows };
}

//
// What the screen changes
//

async function saveClient(db, body) {
  const { id, ...rest } = body || {};
  const values = only(rest, CLIENT_FIELDS);
  for (const k of ["monthly_spend_limit", "daily_budget_limit", "target_cost_per_result"]) if (has(values[k])) values[k] = intOf(values[k], k);
  if ("client_approves" in values) values.client_approves = values.client_approves === true;
  if (has(id)) {
    const found = await db.ma_clients.where({ id: intOf(id, "client") }).first();
    if (!found) throw new Refused(`There is no client ${id}`, 404);
    await db.ma_clients.where({ id: found.id }).update(values);
    return { client: await db.ma_clients.where({ id: found.id }).first() };
  }
  if (!has(values.name)) throw new Refused("A new client needs a name");
  return { client: await db.ma_clients.insert(values) };
}

/** Give an ad account, page, Instagram account or dataset its client (or none). */
async function assign(db, body) {
  const table = { account: "ma_accounts", asset: "ma_assets" }[body?.kind];
  if (!table) throw new Refused("Say whether it is an account or an asset");
  const id = intOf(body.id, body.kind);
  const client = has(body.client) ? intOf(body.client, "client") : null;
  if (client !== null && !(await db.ma_clients.where({ id: client }).first())) throw new Refused(`There is no client ${client}`, 404);
  const row = await db[table].where({ id }).first();
  if (!row) throw new Refused(`There is no ${body.kind} ${id}`, 404);
  await db[table].where({ id }).update({ client });
  return { [body.kind]: await db[table].where({ id }).first() };
}

/** Have the health service list what a connection reaches again. */
async function lookAgain(db, id) {
  const conn = await db.ma_connections.where({ id: intOf(id, "connection") }).first();
  if (!conn) throw new Refused(`There is no connection ${id}`, 404);
  await db.ma_connections.where({ id: conn.id }).update({ discover: true });
  return { connection: conn.id, discover: true };
}

/** Add one of the instance's users to a client's people, by email. */
async function addPerson(db, clientId, body) {
  const client = await db.ma_clients.where({ id: intOf(clientId, "client") }).first();
  if (!client) throw new Refused(`There is no client ${clientId}`, 404);
  const email = String(body?.email ?? "").trim();
  if (!email) throw new Refused("Say the person's email: they need a user of this instance");
  const user = (await db.users.where({ email }).first()) || (await db.users.where({ email: email.toLowerCase() }).first());
  if (!user) throw new Refused(`No user has the email ${email}: make one in Users first, with a role below admin`, 404);
  // The users table's column is `role`; v1's name, `role_id`, is the route caller's.
  if (Number(user.role ?? user.role_id) === ADMIN_ROLE) throw new Refused(`${email} is an admin, who reads everything already: a client's people are users below admin`);
  const known = await db.ma_client_users.where({ member: user.id, client: client.id }).first();
  const values = { email: user.email, may_approve: body.may_approve === true, notes: has(body.notes) ? String(body.notes) : null };
  if (known) {
    await db.ma_client_users.where({ id: known.id }).update(values);
    return { person: await db.ma_client_users.where({ id: known.id }).first() };
  }
  return { person: await db.ma_client_users.insert({ member: user.id, client: client.id, ...values }) };
}

async function changePerson(db, id, body) {
  const person = await db.ma_client_users.where({ id: intOf(id, "person") }).first();
  if (!person) throw new Refused(`There is no client user ${id}`, 404);
  if (body?.remove === true) {
    await db.ma_client_users.where({ id: person.id }).delete();
    return { removed: person.id };
  }
  const values = only(body, ["may_approve", "notes"]);
  if ("may_approve" in values) values.may_approve = values.may_approve === true;
  await db.ma_client_users.where({ id: person.id }).update(values);
  return { person: await db.ma_client_users.where({ id: person.id }).first() };
}

/** A file the screen uploaded to the library's store, as a row the media service checks. */
async function addMedia(db, body) {
  const values = only(body, ["client", "name", "file", "notes"]);
  if (!has(values.file)) throw new Refused("Upload the file first: its path in the store");
  const file = String(values.file);
  if (!file.startsWith(`${MEDIA_FOLDER}/`) || file.includes("..")) throw new Refused(`The file is in the folder ${MEDIA_FOLDER} of the store ${MEDIA_STORE}`);
  if (has(values.client) && !(await db.ma_clients.where({ id: intOf(values.client, "client") }).first())) throw new Refused(`There is no client ${values.client}`, 404);
  return {
    media: await db.ma_media.insert({
      file,
      name: has(values.name) ? String(values.name) : file.slice(MEDIA_FOLDER.length + 1),
      client: has(values.client) ? intOf(values.client, "client") : null,
      source: "upload",
      notes: values.notes ?? null,
    }),
  };
}

async function removeMedia(db, id) {
  const m = await db.ma_media.where({ id: intOf(id, "media") }).first();
  if (!m) throw new Refused(`There is no file ${id}`, 404);
  const used = (await db.ma_launch_ads.limit(ROWS).rows()).filter((a) => Array.isArray(a.media) && a.media.map(Number).includes(m.id));
  if (used.length) throw new Refused(`${m.name} is in ${used.length} ad${used.length === 1 ? "" : "s"} of launches: take it out of them first`);
  if (await db.ma_media_uploads.where({ media: m.id }).count()) await db.ma_media_uploads.where({ media: m.id }).delete();
  await db.ma_media.where({ id: m.id }).delete();
  return { removed: m.id };
}

/** A launch's part saved by the builder, as a person (`drafts.PERSON`). */
async function saveLaunchPart(db, part, body) {
  const by = drafts.PERSON;
  try {
    if (part === "launch") return await drafts.saveLaunch(db, body, by);
    if (part === "adset") return await drafts.saveAdset(db, body, by);
    if (part === "ad") return await drafts.saveAd(db, body, by);
    if (part === "remove") return await drafts.remove(db, body, by);
  } catch (e) {
    throw new Refused(e.message);
  }
  throw new Refused(`Not a part of a launch: ${part}`, 404);
}

async function check(db, id) {
  const launch = await db.ma_launches.where({ id: intOf(id, "launch") }).first();
  if (!launch) throw new Refused(`There is no launch ${id}`, 404);
  await db.ma_launches.where({ id: launch.id }).update({ check_requested: true });
  return { launch: launch.id, check_requested: true };
}

async function targeting(db, body) {
  const kind = body?.kind || "interest";
  if (!["interest", "location"].includes(kind)) throw new Refused("The kind is interest or location");
  if (!has(body?.q)) throw new Refused("Say what to look for");
  const account = has(body.account) ? intOf(body.account, "account") : null;
  return { search: await db.ma_targeting_searches.insert({ kind, q: String(body.q).trim(), account, status: "wanted" }) };
}

async function search(db, id) {
  const row = await db.ma_targeting_searches.where({ id: intOf(id, "search") }).first();
  if (!row) throw new Refused(`There is no search ${id}`, 404);
  return { search: row };
}

async function dismiss(db, id, user) {
  const alert = await db.ma_alerts.where({ id: intOf(id, "alert") }).first();
  if (!alert) throw new Refused(`There is no alert ${id}`, 404);
  await db.ma_alerts.where({ id: alert.id }).update({ dismissed: true, seen_by: user.id });
  return { alert: alert.id, dismissed: true };
}

/** A comment of the agency's on a launch, beside the portal's. */
async function comment(db, id, body, user) {
  const launch = await db.ma_launches.where({ id: intOf(id, "launch") }).first();
  if (!launch) throw new Refused(`There is no launch ${id}`, 404);
  if (!has(body?.text)) throw new Refused("Say something");
  return {
    review: await db.ma_launch_reviews.insert({
      launch: launch.id, kind: "comment", text: String(body.text), by: user.id, by_email: user.email ?? null, at: new Date().toISOString(), status: "done",
    }),
  };
}

//
// The routes
//

/** The routes, each `[method, url, handler(db, req, user)]`. */
const HANDLERS = [
  ["get", "/state", (db) => state(db)],
  ["post", "/clients", (db, req) => saveClient(db, req.body)],
  ["post", "/assign", (db, req) => assign(db, req.body)],
  ["post", "/connections/:id/look-again", (db, req) => lookAgain(db, req.params.id)],
  ["post", "/clients/:id/people", (db, req) => addPerson(db, req.params.id, req.body)],
  ["post", "/people/:id", (db, req) => changePerson(db, req.params.id, req.body)],
  ["get", "/media", (db, req) => media(db, req.query || {})],
  ["post", "/media", (db, req) => addMedia(db, req.body)],
  ["post", "/media/:id/remove", (db, req) => removeMedia(db, req.params.id)],
  ["get", "/launches", (db, req) => launchList(db, req.query || {})],
  ["get", "/launches/:id", (db, req) => launchFull(db, req.params.id)],
  ["post", "/launch/:part", (db, req) => saveLaunchPart(db, req.params.part, req.body)],
  ["post", "/launches/:id/check", (db, req) => check(db, req.params.id)],
  ["post", "/launches/:id/approve", (db, req, user) => publish.approve(db, settings(), intOf(req.params.id, "launch"), user)],
  ["post", "/launches/:id/turn-on", (db, req, user) => publish.requestTurnOn(db, intOf(req.params.id, "launch"), user, has(req.body?.at) ? req.body.at : null)],
  ["post", "/launches/:id/comment", (db, req, user) => comment(db, req.params.id, req.body, user)],
  ["post", "/targeting", (db, req) => targeting(db, req.body)],
  ["get", "/targeting/:id", (db, req) => search(db, req.params.id)],
  ["get", "/alerts", (db, req) => alertList(db, req.query || {})],
  ["post", "/alerts/:id/dismiss", (db, req, user) => dismiss(db, req.params.id, user)],
  ["get", "/changes", (db, req) => changeList(db, req.query || {})],
  ["get", "/portal", (db, req) => require("./portal-project.js").status(req.feldspar.apps, req.query || {})],
  ["post", "/portal", (db, req) => require("./portal-project.js").write(req.feldspar.apps, req.body || {})],
];

/** Run `handler` for an admin and answer what it answers, or `{ error }`. */
async function respond(req, res, handler) {
  try {
    if (!req.user || Number(req.user.role_id) !== ADMIN_ROLE) return res.status(403).json({ error: "The Meta ads screens are an admin's" });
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

const admin_screens = [{ name: "agency", label: "Meta ads", script: "/screen.js", scope: "admin" }];

module.exports = { routes, admin_screens, HANDLERS, Refused };
