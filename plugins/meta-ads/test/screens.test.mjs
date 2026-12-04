// The agency's screen and its routes (TODO-meta-ads MA11.1), and writing the client portal into an
// application (MA11.3), over the in-memory tables and a fake `apps`.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { setup } from "./launch-fixture.mjs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const agents = require("../agents.js");
const portalProject = require("../portal-project.js");

const ADMIN = { id: 1, email: "anna@agency.example", role_id: 1 };
const STAFF = { id: 2, email: "bob@agency.example", role_id: 40 };

/** The instance's users, as the admin's `db` reads them. */
const USERS = { name: "users", fields: [{ name: "email", type: "text" }, { name: "role", type: "int" }] };

/** A fake application's project and builds, as `req.feldspar.apps` speaks. */
function fakeApps() {
  const files = new Map();
  const builds = [];
  const apps = [
    { id: "a1", name: "Client portal", subdomain: "clients", framework: { name: "react" } },
    { id: "a2", name: "Shop", subdomain: "shop", framework: "none" },
  ];
  return {
    files,
    builds,
    list: async () => apps,
    get: async (ref) => apps.find((a) => a.id === ref || a.subdomain === ref) ?? null,
    read: async (_app, path) => (files.has(path) ? files.get(path) : null),
    write: async (_app, path, text) => void files.set(path, String(text)),
    build: async (app) => (builds.push(app), { state: "running" }),
    waitBuild: async () => ({ state: "succeeded", log: "built" }),
  };
}

/** The fixture, with the routes called as `user`. */
async function screen(t) {
  const s = await setup(t);
  agents.configure(s.configuration);
  t.after(() => agents.configure({}));
  const db = s.db;
  // The fixture's db has the module's tables; the admin's also reads the users.
  const { fakeDb } = await import("./fake-db.mjs");
  const users = fakeDb([USERS]).users;
  db.users = users;
  const apps = fakeApps();
  const call = async (method, url, { body = {}, query = {}, user = ADMIN } = {}) => {
    const route = plugin.routes.find((r) => r.method === method && match(r.url, url));
    assert.ok(route, `${method} ${url}`);
    const params = match(route.url, url);
    let status = 200;
    let sent;
    const headers = {};
    const res = {
      status(code) {
        status = code;
        return res;
      },
      set(k, v) {
        headers[k] = v;
        return res;
      },
      json(v) {
        sent = v;
        return res;
      },
      send(v) {
        sent = v;
        return res;
      },
    };
    await route.callback({ user, params, query, body, feldspar: { db, apps } }, res);
    return { status, body: sent, headers };
  };
  return { ...s, call, users, apps };
}

/** The params of `url` for a route's pattern, or null. */
function match(pattern, url) {
  const p = pattern.split("/");
  const u = url.split("/");
  if (p.length !== u.length) return null;
  const params = {};
  for (let i = 0; i < p.length; i++) {
    if (p[i].startsWith(":")) params[p[i].slice(1)] = u[i];
    else if (p[i] !== u[i]) return null;
  }
  return params;
}

test("the screen is the admin's, opened from the card, and its script mounts", async (t) => {
  assert.deepEqual(plugin.admin_screens, [{ name: "agency", label: "Meta ads", script: "/screen.js", scope: "admin" }]);
  const s = await screen(t);
  const script = await s.call("get", "/screen.js", { user: null });
  assert.equal(script.status, 200);
  assert.match(script.headers["content-type"], /javascript/);
  const loaded = await import(`data:text/javascript;base64,${Buffer.from(script.body).toString("base64")}`);
  assert.equal(typeof loaded.mount, "function");
  // Text from outside is never written as HTML.
  assert.doesNotMatch(script.body, /innerHTML|insertAdjacentHTML|outerHTML/);
  // Every other route is an admin's.
  for (const user of [STAFF, null]) {
    const r = await s.call("get", "/state", { user });
    assert.equal(r.status, 403);
  }
});

test("clients: their limits, what the connections found given a client, and a look again", async (t) => {
  const s = await screen(t);
  const state = (await s.call("get", "/state")).body;
  assert.deepEqual(state.clients.map((c) => c.name), ["Client Ltd", "Other Ltd"]);
  assert.ok(state.connections.every((c) => !("token" in c)), "no token, ever");
  const made = await s.call("post", "/clients", { body: { name: "New Co", currency: "EUR", daily_budget_limit: 5000, client_approves: true } });
  assert.equal(made.status, 200);
  assert.equal(made.body.client.client_approves, true);
  const bad = await s.call("post", "/clients", { body: { id: made.body.client.id, status: "x" } });
  assert.equal(bad.status, 400);
  assert.match(bad.body.error, /status is not something this screen sets/);
  const found = await s.db.ma_accounts.insert({ meta_id: "999", name: "Found", connection: s.conn.id, reachable: true });
  const given = await s.call("post", "/assign", { body: { kind: "account", id: found.id, client: made.body.client.id } });
  assert.equal(given.body.account.client, made.body.client.id);
  const again = await s.call("post", `/connections/${s.conn.id}/look-again`);
  assert.equal(again.status, 200);
  assert.equal((await s.get("ma_connections", s.conn.id)).discover, true);
});

test("a client's people are users below admin, added by email, who may or may not approve", async (t) => {
  const s = await screen(t);
  await s.users.insert({ email: "cleo@client.example", role: 80 });
  await s.users.insert({ email: "anna@agency.example", role: 1 });
  const added = await s.call("post", `/clients/${s.client.id}/people`, { body: { email: "cleo@client.example", may_approve: true } });
  assert.equal(added.status, 200, added.body.error);
  assert.deepEqual([added.body.person.email, added.body.person.may_approve, added.body.person.client], ["cleo@client.example", true, s.client.id]);
  const admin = await s.call("post", `/clients/${s.client.id}/people`, { body: { email: "anna@agency.example" } });
  assert.match(admin.body.error, /is an admin/);
  const nobody = await s.call("post", `/clients/${s.client.id}/people`, { body: { email: "who@nowhere.example" } });
  assert.equal(nobody.status, 404);
  const changed = await s.call("post", `/people/${added.body.person.id}`, { body: { may_approve: false } });
  assert.equal(changed.body.person.may_approve, false);
  await s.call("post", `/people/${added.body.person.id}`, { body: { remove: true } });
  assert.equal(await s.db.ma_client_users.where({}).count(), 0);
});

test("the launch builder saves as a person, approves as the admin and asks Meta to check", async (t) => {
  const s = await screen(t);
  // A new launch and its parts.
  const made = await s.call("post", "/launch/launch", { body: { client: s.client.id, name: "Summer", objective: "OUTCOME_TRAFFIC" } });
  assert.equal(made.status, 200, made.body.error);
  const id = made.body.launch.id;
  assert.equal(made.body.launch.status, "draft");
  const set = await s.call("post", "/launch/adset", { body: { launch: id, name: "DK", locations: { countries: ["DK"] }, daily_budget: 2000 } });
  assert.equal(set.status, 200, set.body.error);
  const ad = await s.call("post", "/launch/ad", { body: { launch: id, adset: set.body.adset, name: "One", media: [s.square.id], headlines: ["Hi"], page: s.page.id } });
  assert.equal(ad.status, 200, ad.body.error);
  const refused = await s.call("post", "/launch/launch", { body: { launch: id, status: "approved" } });
  assert.match(refused.body.error, /status is not something the launch builder sets/);
  const full = (await s.call("get", `/launches/${id}`)).body;
  assert.deepEqual([full.adsets.length, full.ads.length], [1, 1]);
  assert.ok(full.assets.length && full.media.length && full.briefs.length);
  // Check with Meta is a tick the service answers.
  await s.call("post", `/launches/${id}/check`);
  assert.equal((await s.get("ma_launches", id)).check_requested, true);
  // The fixture's launch is valid: approved by the admin, as themselves.
  await s.run();
  const approved = await s.call("post", `/launches/${s.launch.id}/approve`);
  assert.equal(approved.status, 200, approved.body.error);
  const launch = await s.get("ma_launches", s.launch.id);
  assert.deepEqual([launch.status, launch.approved_by, launch.approved_by_email], ["approved", ADMIN.id, ADMIN.email]);
  // A person may change an approved launch, which the service sends back to draft.
  const edited = await s.call("post", "/launch/launch", { body: { launch: s.launch.id, notes: "Check the dates" } });
  assert.equal(edited.status, 200, edited.body.error);
  // Not its campaign once it is at Meta, but its ad sets and ads still.
  await s.db.ma_launches.where({ id: s.launch.id }).update({ status: "published", meta_id: "120200000000000001" });
  const campaign = await s.call("post", "/launch/launch", { body: { launch: s.launch.id, daily_budget: 9000 } });
  assert.match(campaign.body.error, /its campaign is at Meta/);
  const newSet = await s.call("post", "/launch/adset", { body: { launch: s.launch.id, name: "Sweden", locations: { countries: ["SE"] }, daily_budget: 2000 } });
  assert.equal(newSet.status, 200, newSet.body.error);
  // Something Meta has is paused there, not removed here.
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ meta_id: "120200000000000009" });
  const gone = await s.call("post", "/launch/remove", { body: { launch: s.launch.id, ad: s.ad.id } });
  assert.match(gone.body.error, /is at Meta .*pause it there/);
  // A comment of the agency's beside the portal's.
  const said = await s.call("post", `/launches/${s.launch.id}/comment`, { body: { text: "Dates are fixed" } });
  assert.deepEqual([said.body.review.kind, said.body.review.status, said.body.review.by_email], ["comment", "done", ADMIN.email]);
  // Nothing here called Meta.
  assert.equal(s.g.calls.length, 0);
});

test("media: a file uploaded to the library's folder becomes a row; one in use is kept", async (t) => {
  const s = await screen(t);
  const out = await s.call("post", "/media", { body: { client: s.client.id, file: "../secrets/x.jpg" } });
  assert.match(out.body.error, /in the folder media/);
  const made = await s.call("post", "/media", { body: { client: s.client.id, name: "Beach.jpg", file: "media/1700000000-Beach.jpg" } });
  assert.equal(made.status, 200, made.body.error);
  assert.deepEqual([made.body.media.source, made.body.media.client, made.body.media.checked_file], ["upload", s.client.id, null]);
  const listed = (await s.call("get", "/media", { query: { client: String(s.client.id) } })).body;
  assert.equal(listed.store, "meta-ads-media");
  assert.ok(listed.media.some((m) => m.id === made.body.media.id));
  const used = await s.call("post", `/media/${s.square.id}/remove`);
  assert.match(used.body.error, /take it out of them first/);
  const removed = await s.call("post", `/media/${made.body.media.id}/remove`);
  assert.equal(removed.status, 200);
});

test("alerts are dismissed by the admin, and the change log is listed", async (t) => {
  const s = await screen(t);
  const a = await s.db.ma_alerts.insert({ client: s.client.id, kind: "pacing", object: "client 1", message: "Spending fast", raised_at: new Date().toISOString() });
  assert.equal((await s.call("get", "/alerts")).body.alerts.length, 1);
  await s.call("post", `/alerts/${a.id}/dismiss`);
  assert.equal((await s.call("get", "/alerts")).body.alerts.length, 0);
  assert.equal((await s.call("get", "/alerts", { query: { all: "1" } })).body.alerts.length, 1);
  assert.deepEqual((await s.call("get", "/changes")).body.changes, []);
});

test("the portal is written into a React application and built, keeping a file the agency changed", async (t) => {
  const s = await screen(t);
  const status = (await s.call("get", "/portal")).body;
  assert.deepEqual(status.apps.map((a) => a.id), ["a1"], "React applications only");
  assert.equal(status.csp, "meta-ads:previews");
  assert.ok(status.tables.includes("ma_launch_reviews"));
  const notReact = await s.call("post", "/portal", { body: { app: "a2" } });
  assert.match(notReact.body.error, /not a React application/);
  // The scaffold's routes are replaced the first time.
  s.apps.files.set("src/routes.tsx", "// the scaffold's\n");
  const first = (await s.call("post", "/portal", { body: { app: "a1", build: true } })).body;
  assert.deepEqual(first.written.sort(), Object.keys(portalProject.PORTAL_FILES).sort());
  assert.deepEqual(first.kept, []);
  assert.equal(first.build.state, "succeeded");
  assert.deepEqual(s.apps.builds, ["a1"]);
  for (const [path, text] of Object.entries(portalProject.PORTAL_FILES)) assert.equal(s.apps.files.get(path), text);
  // The pages read the tables the application is given, through the generated hooks.
  for (const table of portalProject.PORTAL_TABLES.filter((t) => t !== "ma_launch_reviews")) {
    const hook = `useMa${table.slice(3).replace(/(^|_)([a-z])/g, (_m, _u, c) => c.toUpperCase())}`;
    assert.ok(Object.values(portalProject.PORTAL_FILES).some((text) => text.includes(hook)), hook);
  }
  assert.ok(portalProject.PORTAL_FILES["src/portal/Launches.tsx"].includes("useCreateMaLaunchReviews"));
  // A file the agency changed is kept, and named; written over only when asked.
  s.apps.files.set("src/portal/Ads.tsx", "// ours now\n");
  const second = (await s.call("post", "/portal", { body: { app: "a1" } })).body;
  assert.deepEqual(second.kept, ["src/portal/Ads.tsx"]);
  assert.equal(s.apps.files.get("src/portal/Ads.tsx"), "// ours now\n");
  assert.equal(second.build, null);
  const third = (await s.call("post", "/portal", { body: { app: "a1", overwrite: true } })).body;
  assert.deepEqual(third.kept, []);
  assert.equal(s.apps.files.get("src/portal/Ads.tsx"), portalProject.PORTAL_FILES["src/portal/Ads.tsx"]);
});

test("the portal's previews are a content-security suggestion of Meta's hosts only", () => {
  assert.deepEqual(plugin.csp, {
    previews: {
      description: plugin.csp.previews.description,
      sources: { "frame-src": ["https://www.facebook.com"], "img-src": ["https://*.fbcdn.net"] },
    },
  });
  // The portal shows only frames of www.facebook.com, whatever a preview's body says.
  const data = portalProject.PORTAL_FILES["src/portal/data.tsx"];
  assert.match(data, /src\.startsWith\("https:\/\/www\.facebook\.com\/"\)/);
  assert.doesNotMatch(Object.values(portalProject.PORTAL_FILES).join("\n"), /dangerouslySetInnerHTML/);
});
