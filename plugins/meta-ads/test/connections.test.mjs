// Connections, discovery and health (MA2.5) against the fake Graph server: what a token reaches
// becomes rows without a client; a token without ads_management, an expired token and a disabled
// account are each written to their row and raised as an alert; a person's token is renewed.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGraph, APP_ID, TOKEN } from "./fake-graph.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const { checkConnection, sweep, start } = require("../connections.js");

const NOW = Date.parse("2027-03-10T12:00:00Z");
const S = NOW / 1000;
const DAY = 86400;
const ALL_SCOPES = ["ads_management", "ads_read", "business_management", "pages_show_list", "pages_read_engagement"];
const log = Object.assign(() => {}, { error: () => {} });

const systemUser = (more = {}) => ({
  data: { app_id: APP_ID, type: "SYSTEM_USER", application: "Agency", is_valid: true, expires_at: 0, data_access_expires_at: S + 80 * DAY, scopes: ALL_SCOPES, user_id: "61550000000001", ...more },
});

const account = (id, more = {}) => ({ id: `act_${id}`, account_id: id, name: `Account ${id}`, account_status: 1, disable_reason: 0, currency: "EUR", timezone_name: "Europe/Copenhagen", amount_spent: "123456", spend_cap: "0", ...more });

/** An agency's business with one client: the routes for what the token reaches. */
function reach({ debug = systemUser(), accounts = [account("111")], clientAccounts = [account("222", { business: { id: "900", name: "Client Ltd" } })] } = {}) {
  return [
    ["/debug_token", debug],
    ["/me/adaccounts", { data: accounts }],
    ["/me/accounts", { data: [{ id: "301", name: "Agency page", tasks: ["ADVERTISE", "ANALYZE", "CREATE_CONTENT"], instagram_business_account: { id: "1784", username: "agency" } }] }],
    ["/me/businesses", { data: [{ id: "800", name: "Agency" }] }],
    ["/800/owned_ad_accounts", { data: accounts.map((a) => ({ ...a, business: { id: "800", name: "Agency" } })) }],
    ["/800/client_ad_accounts", { data: clientAccounts }],
    ["/800/owned_pages", { data: [{ id: "301", name: "Agency page" }] }],
    ["/800/client_pages", { data: [{ id: "302", name: "Client page", instagram_business_account: { id: "1785", username: "client" } }] }],
    ["/act_111/adspixels", { data: [{ id: "4001", name: "Agency dataset" }] }],
    ["/act_222/adspixels", { data: [{ id: "4002", name: "Client dataset" }] }],
    ["/adspixels", { data: [] }],
    ["/instagram_accounts", { data: [] }],
    ["/me?", { id: "61550000000001", name: "Ads system user" }],
  ];
}

async function setup(t, routes, conn = {}) {
  const g = await fakeGraph(t, { routes });
  const db = fakeDb();
  const row = await db.ma_connections.insert({ name: "agency", token: TOKEN, ...conn });
  const extra = { limiter: new Limiter(), sleep: async () => {} };
  const check = async (now = NOW) => checkConnection(db, (await db.ma_connections.where({ id: row.id }).first()), g.settings(), now, extra);
  return { g, db, id: row.id, check, extra };
}

const open = (db) => db.data.ma_alerts.filter((a) => !a.resolved_at && !a.dismissed);

test("discovery lists the ad accounts, pages, Instagram accounts and datasets a token reaches, without a client", async (t) => {
  const { db, check } = await setup(t, reach());
  const out = await check();
  assert.equal(out.ok, true);

  const conn = db.data.ma_connections[0];
  assert.equal(conn.kind, "system user");
  assert.equal(conn.meta_user_name, "Ads system user");
  assert.equal(conn.expires_at, null);
  assert.equal(conn.problem, null);
  assert.equal(conn.discover, false);
  assert.equal(conn.discovered_at, new Date(NOW).toISOString());

  const accounts = Object.fromEntries(db.data.ma_accounts.map((a) => [a.meta_id, a]));
  assert.deepEqual(Object.keys(accounts).sort(), ["111", "222"]);
  assert.deepEqual(
    [accounts["111"].name, accounts["111"].currency, accounts["111"].timezone, accounts["111"].status, accounts["111"].amount_spent, accounts["111"].spend_cap, accounts["111"].business_id],
    ["Account 111", "EUR", "Europe/Copenhagen", "active", 123456, null, "800"],
  );
  assert.equal(accounts["222"].business_name, "Client Ltd");
  for (const a of db.data.ma_accounts) assert.deepEqual([a.client, a.connection, a.reachable], [null, 1, true]);

  const assets = Object.fromEntries(db.data.ma_assets.map((a) => [`${a.kind}:${a.meta_id}`, a]));
  assert.deepEqual(Object.keys(assets).sort(), ["dataset:4001", "dataset:4002", "instagram:1784", "instagram:1785", "page:301", "page:302"]);
  // A page the token's user acts for may have its posts read; a client's page seen only through
  // the business may not.
  assert.equal(assets["page:301"].reads_posts, true);
  assert.equal(assets["page:301"].business_id, "800");
  assert.equal(assets["page:302"].reads_posts, false);
  assert.equal(assets["instagram:1785"].page_id, "302");
  assert.equal(assets["dataset:4002"].name, "Client dataset");
  for (const a of db.data.ma_assets) assert.equal(a.client, null);
  assert.deepEqual(open(db), []);
});

test("a second pass keeps the clients an admin gave, and marks what is no longer reached", async (t) => {
  const { g, db, check } = await setup(t, reach());
  await check();
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR" });
  await db.ma_accounts.where({ meta_id: "222" }).update({ client: client.id });
  await db.ma_assets.where({ kind: "page", meta_id: "302" }).update({ client: client.id });

  // The client takes back its account; the page goes with it.
  const routes = reach({ clientAccounts: [] }).map(([m, r]) => (m === "/800/client_pages" ? [m, { data: [] }] : [m, r]));
  g.serve(routes);
  await check(NOW + DAY * 1000);
  const gone = db.data.ma_accounts.find((a) => a.meta_id === "222");
  assert.deepEqual([gone.reachable, gone.client], [false, client.id]);
  assert.match(gone.problem, /no longer reaches it/);
  assert.equal(db.data.ma_assets.find((a) => a.meta_id === "302").reachable, false);
  // The Instagram account was listed only through that page, the dataset through that account.
  assert.equal(db.data.ma_assets.find((a) => a.meta_id === "1785").reachable, false);
  assert.equal(db.data.ma_assets.find((a) => a.meta_id === "4002").reachable, false);
  assert.equal(db.data.ma_accounts.find((a) => a.meta_id === "111").reachable, true);
  const alerts = open(db).filter((a) => a.kind === "unreachable");
  assert.deepEqual(alerts.map((a) => a.object).sort(), ["act_222", "dataset:4002", "instagram:1785", "page:302"]);
  assert.equal(alerts.find((a) => a.object === "act_222").client, client.id);

  // Raised once, however often it is seen; ended when it is back.
  await check(NOW + 2 * DAY * 1000);
  assert.equal(open(db).filter((a) => a.kind === "unreachable").length, 4);
  g.serve(reach());
  await check(NOW + 3 * DAY * 1000);
  assert.equal(db.data.ma_accounts.find((a) => a.meta_id === "222").reachable, true);
  assert.deepEqual(open(db), []);
  assert.equal(db.data.ma_accounts.find((a) => a.meta_id === "222").client, client.id);
});

test("a list Meta refuses is noted, and does not make what was in it look gone", async (t) => {
  const { g, db, check } = await setup(t, reach());
  await check();
  const refused = { error: { code: 200, message: "Requires business_management permission to manage the object", type: "OAuthException" } };
  g.serve([["/800/client_ad_accounts", refused], ...reach()]);
  await check(NOW + DAY * 1000);
  assert.equal(db.data.ma_accounts.find((a) => a.meta_id === "222").reachable, true);
  const conn = db.data.ma_connections[0];
  assert.match(conn.problem, /could not list the business's client_ad_accounts: Requires business_management/);
  assert.deepEqual(open(db).map((a) => a.kind), ["lists_refused"]);
});

test("a token without ads_management is written down and raised, and still lists what it reads", async (t) => {
  const scopes = ["ads_read", "business_management", "pages_show_list", "pages_read_engagement"];
  const { db, check } = await setup(t, reach({ debug: systemUser({ scopes }) }));
  const out = await check();
  assert.equal(out.ok, true);
  const conn = db.data.ma_connections[0];
  assert.deepEqual(conn.scopes, scopes);
  assert.match(conn.problem, /lacks ads_management \(to create, change and pause ads\): it can read ads but not create or change them/);
  const [alert] = open(db);
  assert.deepEqual([alert.kind, alert.object, alert.connection], ["token_scopes", "agency", 1]);
  assert.equal(db.data.ma_accounts.length, 2);

  // ads_management alone covers reading.
  const fine = await fakeGraph(t, { routes: reach({ debug: systemUser({ scopes: ["ads_management", "business_management", "pages_show_list", "pages_read_engagement"] }) }) });
  await checkConnection(db, db.data.ma_connections[0], fine.settings(), NOW + 1000, { limiter: new Limiter(), sleep: async () => {} });
  assert.equal(db.data.ma_connections[0].problem, null);
  assert.deepEqual(open(db), []);
});

test("an expired token is written down and raised, and nothing else is asked of Meta", async (t) => {
  const expired = { data: { app_id: APP_ID, type: "USER", is_valid: false, expires_at: S - DAY, scopes: [], error: { code: 190, subcode: 463, message: `Error validating access token: Session has expired. Token ${TOKEN}` } } };
  const { g, db, check } = await setup(t, reach({ debug: expired }));
  const out = await check();
  assert.equal(out.ok, false);
  const conn = db.data.ma_connections[0];
  assert.match(conn.problem, /Meta no longer accepts the token: Error validating access token: Session has expired/);
  assert.ok(!conn.problem.includes(TOKEN), "the token is not in the problem");
  assert.equal(conn.kind, "user");
  assert.deepEqual(g.calls.map((c) => c.path), ["/v27.0/debug_token"]);
  assert.deepEqual(open(db).map((a) => a.kind), ["token_invalid"]);
  for (const a of db.data.ma_alerts) assert.ok(!a.message.includes(TOKEN));

  // A token Meta refuses outright on a call (code 190) is the same.
  g.serve([["/debug_token", systemUser()], ["/me?", { error: { code: 190, message: "Error validating access token: The session has been invalidated", type: "OAuthException" } }]]);
  await check(NOW + 1000);
  assert.match(db.data.ma_connections[0].problem, /Meta refused the token: .*invalidated/);
});

test("a token or its data access about to end is raised before it does", async (t) => {
  const { db, check } = await setup(t, reach({ debug: systemUser({ expires_at: S + 3 * DAY, data_access_expires_at: S + 10 * DAY }) }));
  await check();
  const kinds = open(db).map((a) => a.kind).sort();
  assert.deepEqual(kinds, ["data_access_ending", "token_ending"]);
  assert.match(db.data.ma_connections[0].problem, /the token ends on 2027-03-13/);
  assert.match(db.data.ma_connections[0].problem, /data access ends on 2027-03-20/);
});

test("a disabled account and one whose payment failed are written down and raised, for the account's client", async (t) => {
  const accounts = [account("111", { account_status: 2, disable_reason: 1 }), account("333", { account_status: 9 })];
  const { g, db, check } = await setup(t, reach({ accounts, clientAccounts: [] }));
  await check();
  const byId = Object.fromEntries(db.data.ma_accounts.map((a) => [a.meta_id, a]));
  assert.deepEqual([byId["111"].status, byId["111"].status_code, byId["111"].disable_reason], ["disabled", 2, "ads integrity policy"]);
  assert.equal(byId["111"].problem, "the account is disabled (ads integrity policy)");
  assert.equal(byId["333"].status, "in grace period");
  assert.match(byId["333"].problem, /a payment has failed/);
  const alerts = open(db).filter((a) => a.kind === "account_status");
  assert.deepEqual(alerts.map((a) => a.object).sort(), ["act_111", "act_333"]);
  assert.equal(alerts.find((a) => a.object === "act_111").account, byId["111"].id);

  // Active again: the alert ends, the problem goes.
  const client = await db.ma_clients.insert({ name: "Agency" });
  await db.ma_accounts.where({ meta_id: "111" }).update({ client: client.id });
  g.serve(reach({ accounts: [account("111"), account("333", { account_status: 9 })], clientAccounts: [] }));
  await check(NOW + DAY * 1000);
  assert.equal(db.data.ma_accounts.find((a) => a.meta_id === "111").problem, null);
  assert.deepEqual(open(db).filter((a) => a.kind === "account_status").map((a) => a.object), ["act_333"]);
  assert.ok(db.data.ma_alerts.find((a) => a.object === "act_111").resolved_at);
});

test("a person's short-lived token is exchanged for a long-lived one; a system user's is left as it is", async (t) => {
  let token = TOKEN;
  const debug = () => (token === TOKEN ? systemUser({ type: "USER", expires_at: S + 3600 }) : systemUser({ type: "USER", expires_at: S + 60 * DAY }));
  const routes = [["/debug_token", () => debug()], ["/oauth/access_token", () => ((token = "EAAlonglivedtoken"), { access_token: token, token_type: "bearer", expires_in: 60 * DAY })], ...reach().slice(1)];
  const { g, db, check } = await setup(t, routes);
  await check();
  const conn = db.data.ma_connections[0];
  assert.equal(conn.token, "EAAlonglivedtoken");
  assert.equal(conn.kind, "user");
  assert.equal(conn.expires_at, new Date(NOW + 60 * DAY * 1000).toISOString());
  assert.equal(conn.problem, null);
  // Discovery used the new token.
  assert.equal(g.calls.find((c) => c.path === "/v27.0/me/adaccounts").auth, "Bearer EAAlonglivedtoken");
  assert.equal(db.data.ma_accounts.length, 2);

  // A system user token is never exchanged.
  const s = await setup(t, reach());
  await s.check();
  assert.ok(!s.g.calls.some((c) => c.path.includes("/oauth/access_token")));
});

test("the service checks a new connection, and leaves a checked one alone until the next day", async (t) => {
  const { g, db, id, extra } = await setup(t, reach());
  const context = { configuration: { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: "app-secret-for-tests" }, log, extra, seen: new Map() };
  await sweep(db, context, NOW);
  assert.ok(db.data.ma_connections[0].checked_at);
  const asked = g.calls.length;
  await sweep(db, context, NOW + 3600 * 1000);
  assert.equal(g.calls.length, asked);
  // "Look again" ticked by an admin.
  await db.ma_connections.where({ id }).update({ discover: true });
  await sweep(db, context, NOW + 7200 * 1000);
  assert.ok(g.calls.length > asked);
  assert.equal(db.data.ma_connections[0].discover, false);
  // A changed token is checked at once.
  const before = g.calls.length;
  await db.ma_connections.where({ id }).update({ token: "EAAanothertoken" });
  await sweep(db, context, NOW + 7300 * 1000);
  assert.ok(g.calls.length > before);
  // A disabled connection is left alone.
  await db.ma_connections.where({ id }).update({ enabled: false, discover: true });
  const after = g.calls.length;
  await sweep(db, context, NOW + 7400 * 1000);
  assert.equal(g.calls.length, after);
});

test("Meta unreachable is tried again later, and the connection says so once", async (t) => {
  const { g, db, extra } = await setup(t, [["/debug_token", { destroy: true }]]);
  const errors = [];
  const context = { configuration: { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: "app-secret-for-tests" }, log: Object.assign(() => {}, { error: (l) => errors.push(l) }), extra, seen: new Map() };
  await sweep(db, context, NOW);
  assert.match(db.data.ma_connections[0].problem, /could not check it: Meta: no answer/);
  assert.equal(errors.length, 1);
  const asked = g.calls.length;
  await sweep(db, context, NOW + 60 * 1000);
  assert.equal(g.calls.length, asked, "not asked again within the retry time");
  assert.deepEqual(open(db), []);
});

test("the service starts, reacts to a new connection and stops", async (t) => {
  const g = await fakeGraph(t, { routes: reach() });
  const db = fakeDb();
  let listener = null;
  const ctx = {
    db,
    configuration: { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: "app-secret-for-tests" },
    log,
    onTableChange: async (table, cb) => {
      assert.equal(table, "ma_connections");
      listener = cb;
    },
  };
  const stop = await start(ctx, { limiter: new Limiter(), sleep: async () => {} });
  t.after(stop);
  await new Promise((r) => setTimeout(r, 50));
  const row = await db.ma_connections.insert({ name: "agency", token: TOKEN });
  listener({ table: "ma_connections", op: "insert", row, own: false });
  for (let i = 0; i < 100 && !db.data.ma_accounts.length; i++) await new Promise((r) => setTimeout(r, 50));
  assert.equal(db.data.ma_accounts.length, 2);
  await stop();
});
