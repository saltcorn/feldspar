// Connections, discovery and health (GA3.5) against the fake Google: a two-level manager tree
// becomes rows without a client, reached through the top manager; the accounts given a client are
// read (status, auto-tagging, billing); credentials refused, an access level that does not reach
// real accounts, a suspended account and an account no longer reached are each written to their row
// and raised as an alert, and end when the problem goes.

import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { createRequire } from "node:module";
import { fakeGoogleAds, failure, KEY, CLIENT_ID, CLIENT_SECRET, REFRESH_TOKEN, MANAGER, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const { checkConnection, sweep, billingOf } = require("../connections.js");

const NOW = Date.parse("2026-12-08T09:00:00Z");
const DAY = 86400 * 1000;
const SUB = "5555555555"; // a manager under the agency's manager
const SUSPENDED = "2222222222";
const DEEP = "3333333333"; // a client account under SUB
const log = Object.assign(() => {}, { error: () => {} });

/** A `customer_client` result as Google's JSON has it (default values left out, as Google does). */
const cc = (id, name, more = {}) => ({
  customerClient: { resourceName: `customers/x/customerClients/${id}`, clientCustomer: `customers/${id}`, id, descriptiveName: name, currencyCode: "GBP", timeZone: "Europe/London", status: "ENABLED", ...more },
});

/** The agency's tree: the manager, a client, a suspended client and a manager with a client. */
function tree({ direct = [MANAGER], under = { [MANAGER]: [CUSTOMER, SUSPENDED, SUB], [SUB]: [DEEP] }, customer = {}, billing = {}, refuse = {} } = {}) {
  const accounts = {
    [MANAGER]: cc(MANAGER, "Agency MCC", { manager: true }),
    [CUSTOMER]: cc(CUSTOMER, "Bakery Ltd", { level: "1" }),
    [SUSPENDED]: cc(SUSPENDED, "Old Client", { level: "1", status: "SUSPENDED" }),
    [SUB]: cc(SUB, "Agency North", { level: "1", manager: true }),
    [DEEP]: cc(DEEP, "Florist", { level: "1" }),
  };
  const idOf = (req) => req.path.split("/")[3];
  return [
    ["GET /v26/customers:listAccessibleCustomers", { resourceNames: direct.map((id) => `customers/${id}`) }],
    [
      (req) => req.path.endsWith("googleAds:searchStream") && refuse[idOf(req)],
      (req) => refuse[idOf(req)],
    ],
    [
      (req) => req.path.endsWith("googleAds:searchStream") && /FROM customer_client/.test(req.body.query),
      (req) => {
        const id = idOf(req);
        // The top of its own hierarchy is level 0, which Google leaves out.
        const { level, ...self } = accounts[id].customerClient;
        return [{ results: [{ customerClient: self }, ...(under[id] || []).map((child) => accounts[child])], requestId: "r-cc" }];
      },
    ],
    [
      (req) => req.path.endsWith("googleAds:searchStream") && /FROM customer /.test(req.body.query),
      (req) => {
        const id = idOf(req);
        const { manager, level, clientCustomer, ...c } = accounts[id].customerClient;
        return [{ results: [{ customer: { ...c, autoTaggingEnabled: true, finalUrlSuffix: "utm_source=google", ...customer[id] } }] }];
      },
    ],
    [
      (req) => req.path.endsWith("googleAds:searchStream") && /FROM billing_setup/.test(req.body.query),
      (req) => {
        const id = idOf(req);
        const setups = billing[id] ?? [{ billingSetup: { id: "1", status: "APPROVED", startDateTime: "2026-01-01 00:00:00" } }];
        return [{ results: setups }];
      },
    ],
  ];
}

async function setup(t, routes, { credentials = JSON.stringify(KEY), settings = {}, fake = {} } = {}) {
  const g = await fakeGoogleAds(t, { routes, ...fake });
  const db = fakeDb();
  const row = await db.ga_connections.insert({ name: "agency", credentials });
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1 };
  const check = async (now = NOW) => checkConnection(db, await db.ga_connections.where({ id: row.id }).first(), g.settings(settings), now, extra);
  return { g, db, id: row.id, check, extra };
}

const open = (db) => db.data.ga_alerts.filter((a) => !a.resolved_at && !a.dismissed);
const account = (db, id) => db.data.ga_accounts.find((a) => a.customer_id === id);

test("discovery lists a two-level manager tree, without clients, each reached through the top manager", async (t) => {
  const { g, db, check } = await setup(t, tree());
  const out = await check();
  assert.equal(out.ok, true);
  assert.deepEqual(out.counts, { accounts: 5, new: 5, gone: 0, read: 0 });

  const conn = db.data.ga_connections[0];
  assert.deepEqual([conn.kind, conn.google_user, conn.problem, conn.discover], ["service_account", KEY.client_email, null, false]);
  assert.deepEqual(conn.scopes, ["https://www.googleapis.com/auth/adwords"]);
  assert.equal(conn.discovered_at, new Date(NOW).toISOString());

  const rows = Object.fromEntries(db.data.ga_accounts.map((a) => [a.customer_id, [a.name, a.is_manager, a.login_customer_id, a.manager_customer_id, a.status, a.client]]));
  assert.deepEqual(rows, {
    [MANAGER]: ["Agency MCC", true, null, null, "ENABLED", null],
    [CUSTOMER]: ["Bakery Ltd", false, MANAGER, MANAGER, "ENABLED", null],
    [SUSPENDED]: ["Old Client", false, MANAGER, MANAGER, "SUSPENDED", null],
    [SUB]: ["Agency North", true, MANAGER, MANAGER, "ENABLED", null],
    [DEEP]: ["Florist", false, MANAGER, SUB, "ENABLED", null],
  });
  assert.equal(account(db, CUSTOMER).time_zone, "Europe/London");
  // The manager is read directly; the manager under it through the top one. Nothing else is read
  // of accounts without a client, and nothing is raised for them.
  assert.deepEqual(
    g.calls.map((c) => `${c.method} ${c.path.replace("/v26/", "")} ${c.login ?? "-"}`),
    ["GET customers:listAccessibleCustomers -", `POST customers/${MANAGER}/googleAds:searchStream -`, `POST customers/${SUB}/googleAds:searchStream ${MANAGER}`],
  );
  assert.match(g.calls[1].body.query, /FROM customer_client WHERE customer_client\.level <= 1$/);
  assert.equal(account(db, SUSPENDED).problem, "is suspended by Google, and its ads do not run: Google Ads says why, and how to appeal");
  assert.deepEqual(open(db), []);
});

test("accounts given a client are read, and their problems raised: suspended, no billing, a manager with a client", async (t) => {
  const { g, db, check } = await setup(t, tree({ billing: { [DEEP]: [{ billingSetup: { id: "2", status: "CANCELLED" } }] }, customer: { [DEEP]: { autoTaggingEnabled: false } } }));
  await check();
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", monthly_spend_limit_micros: 500_000_000_000 });
  for (const id of [CUSTOMER, SUSPENDED, DEEP, SUB]) await db.ga_accounts.where({ customer_id: id }).update({ client: client.id });
  g.calls.length = 0;
  const out = await check(NOW + DAY);
  assert.equal(out.counts.read, 2, "the open client accounts only");

  const bakery = account(db, CUSTOMER);
  assert.deepEqual([bakery.auto_tagging, bakery.final_url_suffix, bakery.tracking_url_template, bakery.billing, bakery.problem], [true, "utm_source=google", null, "approved", null]);
  assert.equal(bakery.checked_at, new Date(NOW + DAY).toISOString());
  const florist = account(db, DEEP);
  assert.deepEqual([florist.auto_tagging, florist.billing], [false, "none"]);
  // Read through the top manager.
  const reads = g.calls.filter((c) => /FROM (customer|billing_setup)( |$)/.test(c.body?.query || ""));
  assert.equal(reads.length, 4);
  for (const c of reads) assert.equal(c.login, MANAGER);

  const alerts = Object.fromEntries(open(db).map((a) => [`${a.kind} ${a.object}`, a]));
  assert.deepEqual(Object.keys(alerts).sort(), [`account_status ${SUSPENDED}`, `billing ${DEEP}`, `manager_client ${SUB}`]);
  assert.equal(alerts[`billing ${DEEP}`].message, "Google Ads account Florist (333-333-3333) has no billing set up: its ads cannot run until a payment method is added in Google Ads (Billing)");
  assert.equal(alerts[`billing ${DEEP}`].client, client.id);
  assert.equal(alerts[`account_status ${SUSPENDED}`].account, account(db, SUSPENDED).id);

  // Billing added, the manager's client taken off: those alerts end; the suspension stays, once.
  g.routes(tree());
  await db.ga_accounts.where({ customer_id: SUB }).update({ client: null });
  await check(NOW + 2 * DAY);
  assert.deepEqual(open(db).map((a) => `${a.kind} ${a.object}`), [`account_status ${SUSPENDED}`]);
  assert.equal(db.data.ga_alerts.filter((a) => a.kind === "account_status").length, 1);
});

test("an account no longer reached is marked so and raised; back again, the alert ends", async (t) => {
  const { g, db, check } = await setup(t, tree());
  await check();
  const client = await db.ga_clients.insert({ name: "Florist" });
  await db.ga_accounts.where({ customer_id: DEEP }).update({ client: client.id });

  // The client unlinked its account from the agency's manager.
  g.routes(tree({ under: { [MANAGER]: [CUSTOMER, SUSPENDED, SUB], [SUB]: [] } }));
  const out = await check(NOW + DAY);
  assert.equal(out.counts.gone, 1);
  const gone = account(db, DEEP);
  assert.deepEqual([gone.reachable, gone.client], [false, client.id]);
  assert.match(gone.problem, /^is no longer reached by the connection agency/);
  const [alert] = open(db);
  assert.deepEqual([alert.kind, alert.object, alert.client], ["unreachable", DEEP, client.id]);
  assert.match(alert.message, /^Google Ads account Florist \(333-333-3333\) is no longer reached by the connection agency: /);

  await check(NOW + 2 * DAY);
  assert.equal(db.data.ga_alerts.length, 1, "raised once");
  g.routes(tree());
  await check(NOW + 3 * DAY);
  assert.equal(account(db, DEEP).reachable, true);
  assert.deepEqual(open(db), []);
});

test("a list that could not be read marks nothing as gone", async (t) => {
  const { g, db, check } = await setup(t, tree());
  await check();
  g.routes(tree({ refuse: { [SUB]: failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "USER_PERMISSION_DENIED" }, message: "User doesn't have permission to access customer." }]) } }));
  const out = await check(NOW + DAY);
  assert.equal(out.counts.gone, 0);
  assert.equal(account(db, DEEP).reachable, true);
  const [alert] = open(db);
  assert.equal(alert.kind, "lists_refused");
  assert.match(alert.message, /^Connection agency: could not list account 555-555-5555: User doesn't have permission/);
});

test("an account Google has not enabled, reached directly, is a row with its status", async (t) => {
  const notEnabled = failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "CUSTOMER_NOT_ENABLED" }, message: "The customer account can't be accessed because it is not yet enabled or has been deactivated." }]);
  const { db, check } = await setup(t, tree({ direct: [MANAGER, "4444444444"], refuse: { 4444444444: notEnabled } }));
  await check();
  const row = account(db, "4444444444");
  assert.deepEqual([row.status, row.login_customer_id, row.reachable], ["NOT_ENABLED", null, true]);
  assert.match(row.problem, /is not enabled/);
  assert.deepEqual(open(db), []);
});

test("credentials Google refuses are written and raised, with no secret in them, and no call made", async (t) => {
  // A key Google does not know: the fake checks the signature with its own key's public half.
  const other = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" });
  const wrong = JSON.stringify({ ...KEY, private_key: other });
  const { g, db, check } = await setup(t, tree(), { credentials: wrong });
  const out = await check();
  assert.equal(out.ok, false);
  assert.deepEqual(g.calls, []);
  const conn = db.data.ga_connections[0];
  assert.match(conn.problem, /^the service account cannot sign in: its key was deleted or is wrong/);
  const [alert] = open(db);
  assert.deepEqual([alert.kind, alert.object], ["credentials", `connection:${conn.id}`]);
  // The key is in its own field only.
  const { credentials, ...rest } = conn;
  const written = JSON.stringify([rest, db.data.ga_alerts]);
  for (const line of other.split("\n").filter((l) => l.length >= 16)) assert.ok(!written.includes(line));

  // Not a key at all.
  await db.ga_connections.where({ id: conn.id }).update({ credentials: "{ not json" });
  await check(NOW + DAY);
  assert.match(db.data.ga_connections[0].problem, /not a service account key/);
  assert.equal(open(db).length, 1);

  // A good key: the alert ends.
  await db.ga_connections.where({ id: conn.id }).update({ credentials: JSON.stringify(KEY) });
  await check(NOW + 2 * DAY);
  assert.equal(db.data.ga_connections[0].problem, null);
  assert.deepEqual(open(db), []);
});

test("a person's refresh token: revoked, or without the Google Ads scope", async (t) => {
  const settings = { oauth_client_id: CLIENT_ID, oauth_client_secret: CLIENT_SECRET };
  const { db, check } = await setup(t, tree(), { credentials: "1//revoked-refresh-token", settings });
  await check();
  const problem = db.data.ga_connections[0].problem;
  assert.match(problem, /^the refresh token no longer works/);
  assert.ok(!problem.includes("revoked-refresh-token") && !problem.includes(CLIENT_SECRET));

  await db.ga_connections.where({ id: 1 }).update({ credentials: REFRESH_TOKEN });
  await check(NOW + DAY);
  const conn = db.data.ga_connections[0];
  assert.deepEqual([conn.kind, conn.google_user, conn.problem], ["refresh_token", null, null]);

  const narrow = await setup(t, tree(), { credentials: REFRESH_TOKEN, settings, fake: { refresh_scope: "openid email" } });
  await narrow.check();
  assert.match(narrow.db.data.ga_connections[0].problem, /does not allow Google Ads \(the adwords scope\)/);
  assert.deepEqual(narrow.db.data.ga_accounts, []);
});

test("an access level that does not reach real accounts, reaching nothing, and not reaching the settings' manager", async (t) => {
  const testOnly = failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "CLOUD_PROJECT_NOT_APPROVED_FOR_PRODUCTION" }, message: "The Google Cloud project is not approved for production access." }]);
  const { g, db, check } = await setup(t, [["listAccessibleCustomers", testOnly]]);
  await check();
  let [alert] = open(db);
  assert.equal(alert.kind, "access_level");
  assert.match(alert.message, /apply for Explorer access/);

  g.routes(tree({ direct: [] }));
  await check(NOW + DAY);
  [alert] = open(db);
  assert.equal(alert.kind, "reach");
  assert.match(alert.message, new RegExp(`add the service account ${KEY.client_email} as a user of the agency's manager account`));

  // The service account was added to a client's account, not to the manager the settings name.
  const direct = await setup(t, tree({ direct: [CUSTOMER] }), { settings: { login_customer_id: MANAGER } });
  await direct.check();
  [alert] = open(direct.db);
  assert.equal(alert.kind, "manager");
  assert.match(alert.message, /does not reach the manager account in the module's settings \(987-654-3210\)/);
  assert.equal(account(direct.db, CUSTOMER).login_customer_id, null);
});

test("the service: due connections checked, Google down tried later, changed credentials and new clients at once", async (t) => {
  const { g, db, extra } = await setup(t, tree());
  const context = { configuration: { api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard" }, log, extra, seen: new Map() };
  await sweep(db, context, NOW);
  assert.equal(db.data.ga_accounts.length, 5);
  const listed = g.calls.length;

  // Not due again for a day.
  await sweep(db, context, NOW + 60_000);
  assert.equal(g.calls.length, listed);

  // An account given a client is read at the next pass, without listing again.
  const client = await db.ga_clients.insert({ name: "Bakery" });
  await db.ga_accounts.where({ customer_id: CUSTOMER }).update({ client: client.id });
  await sweep(db, context, NOW + 120_000);
  assert.deepEqual(
    g.calls.slice(listed).map((c) => c.body.query.split(" FROM ")[1].split(" ")[0]),
    ["customer", "billing_setup"],
  );
  assert.equal(account(db, CUSTOMER).billing, "approved");

  // A day on, Google is down: said on the connection, and left alone for a while.
  g.routes([["listAccessibleCustomers", { status: 503, body: "<html>unavailable</html>" }]]);
  await sweep(db, context, NOW + DAY);
  assert.match(db.data.ga_connections[0].problem, /^could not check it: Google Ads: not an answer/);
  const tried = g.calls.length;
  await sweep(db, context, NOW + DAY + 60_000);
  assert.equal(g.calls.length, tried);

  // New credentials are checked at once.
  g.routes(tree());
  await db.ga_connections.where({ id: 1 }).update({ credentials: JSON.stringify({ ...KEY, private_key_id: "fake-key-id" }) + "\n" });
  await sweep(db, context, NOW + DAY + 120_000);
  assert.equal(db.data.ga_connections[0].problem, null);
});

test("billing: an approved set-up that has ended, or one waiting for approval, is not billing", () => {
  const now = Date.parse("2026-12-08T00:00:00Z");
  assert.equal(billingOf([{ status: "APPROVED", end_date_time: "2026-11-30 23:59:59" }], now), "none");
  assert.equal(billingOf([{ status: "APPROVED", end_date_time: "2026-11-30 23:59:59" }, { status: "PENDING", end_date_time: null }], now), "pending");
  assert.equal(billingOf([{ status: "APPROVED", end_date_time: "2027-12-31 23:59:59" }], now), "approved");
  assert.equal(billingOf([], now), "none");
});
