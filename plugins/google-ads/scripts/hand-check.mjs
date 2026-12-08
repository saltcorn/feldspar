// A hand check of the API client against real Google: read-only, and one change checked with
// `validateOnly`, which Google checks fully and does not make. Run by the person who holds the key,
// on their own machine; nothing it prints is secret.
//
//   node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]
//
// It lists the accounts the key reaches, walks them as the health service does (managers' client
// accounts too), reads the account (name, currency, time zone, auto-tagging) and its billing as the
// health service reads an account with a client, and its campaigns' last 7 days, and checks a paused
// campaign budget with validateOnly. Then it mirrors the account into a database in memory, as the
// service sync does, and reads its results of the last 7 days as the service insights does, with
// its first conversion action kept as a column. Nothing is written anywhere.

import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const gads = require("../gads.js");
const gaql = require("../gaql.js");
const { settingsOf } = require("../settings.js");
const health = require("../connections.js");
const sync = require("../sync.js");
const insights = require("../insights.js");
const { MIRROR_TABLES, PERFORMANCE_TABLES, tablesFor } = require("../tables.js");
const { fakeDb } = await import("../test/fake-db.mjs");

const [, , keyPath, customerArg, managerArg] = process.argv;
if (!keyPath || !customerArg) {
  console.error("usage: node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]");
  process.exit(2);
}

const cfg = gads.connection(settingsOf({ login_customer_id: managerArg || "", access_level: "explorer" }), readFileSync(keyPath, "utf8"), {
  log: (line) => console.log(`  ${line}`),
});
const customer = gads.customerOf(customerArg);

const step = async (what, fn) => {
  console.log(`\n${what}`);
  try {
    const out = await fn();
    console.log(JSON.stringify(out, null, 2));
  } catch (e) {
    console.log(`FAILED: ${e.message}`);
  }
};

await step("Accounts the key reaches directly", () => gads.accessibleCustomers(cfg));
let reachedThrough = null;
await step("Discovery, as the health service lists accounts", async () => {
  const found = await health.discover(cfg);
  reachedThrough = found.accounts.get(customer)?.login_customer_id ?? null;
  return { accounts: [...found.accounts.values()], notes: found.notes, complete: found.complete };
});
await step("The account's settings and billing, as the health service reads an account with a client", async () => {
  const { columns, read_problem } = await health.readAccount(cfg, { customer_id: customer, login_customer_id: reachedThrough, name: null });
  return { ...columns, read_problem };
});
let timeZone = "UTC";
await step("The account", async () => {
  const [row] = await gads.searchStream(customer, gaql.query({ select: gaql.fieldsOf("customer"), from: "customer", limit: 1 }), cfg);
  timeZone = row.customer.time_zone || "UTC";
  return row.customer;
});
await step("Campaigns, the last 7 days in the account's time zone", async () => {
  const days = gaql.lastDays(7, timeZone);
  const rows = await gads.searchStream(
    customer,
    gaql.query({ select: ["campaign.id", "campaign.name", "campaign.status", ...gaql.METRICS], from: "campaign", between: days, limit: 20 }),
    cfg,
  );
  return { days, rows };
});
await step("A paused budget, checked with validateOnly (nothing is made)", () =>
  gads.mutate(customer, "campaignBudgets", [{ create: { name: `Feldspar hand check ${Date.now()}`, amountMicros: "1000000", deliveryMethod: "STANDARD", explicitlyShared: false } }], cfg, {
    validate_only: true,
  }),
);
const keyText = readFileSync(keyPath, "utf8");
// A column for one conversion action, named once the mirror has the account's actions.
const db = fakeDb([], tablesFor({ conversion_columns: "check = any" }));
const context = {
  configuration: { login_customer_id: managerArg || "", access_level: "explorer" },
  log: (line) => console.log(`  ${line}`),
  extra: { log: (line) => console.log(`  ${line}`) },
  jobs: new Map(),
  waits: new Map(),
  reads_per_turn: 100,
};
context.log.error = context.log;
const mirrorStep = (what, at) =>
  step(what, async () => {
    if (!db.data.ga_accounts.length) {
      const client = await db.ga_clients.insert({ name: "hand check" });
      const conn = await db.ga_connections.insert({ name: "hand check", credentials: keyText, google_user: JSON.parse(keyText).client_email });
      await db.ga_accounts.insert({ customer_id: customer, client: client.id, connection: conn.id, status: "ENABLED", time_zone: timeZone, reachable: true, login_customer_id: reachedThrough });
    }
    await sync.sweep(db, context, at);
    const a = db.data.ga_accounts[0];
    const rows = Object.fromEntries(MIRROR_TABLES.map((t) => [t, db.data[t].length]));
    const { mirror_full_at, mirrored_at, mirror_changes_to, history_to, mirror_problem, auto_applied_recommendations } = a;
    return { rows, account: { mirror_full_at, mirrored_at, mirror_changes_to, history_to, mirror_problem, auto_applied_recommendations } };
  });
await mirrorStep("The mirror, a whole read as the service sync does it (in memory)", Date.now());
await mirrorStep("The mirror, a changes read an hour on (change_status, then the history)", Date.now() + 61 * 60 * 1000);
await step("Changes made outside, as kept in ga_changes (the last five)", async () =>
  db.data.ga_changes.slice(-5).map(({ resource_type, operation, client_type, changed_fields, changed_at }) => ({ resource_type, operation, client_type, changed_fields, changed_at })),
);
await step("Results of the last 7 days, as the service insights reads them (in memory), the first conversion action as a column", async () => {
  const action = db.data.ga_conversion_actions[0];
  const configuration = { ...context.configuration, conversion_window_days: 7, backfill_months: 0, conversion_columns: action ? `check = ${action.name}` : "" };
  await insights.sweep(db, { ...context, configuration, jobs: new Map(), waits: new Map() }, Date.now() + 62 * 60 * 1000);
  const a = db.data.ga_accounts[0];
  const rows = Object.fromEntries(PERFORMANCE_TABLES.map((t) => [t, db.data[t].length]));
  const { results_window_at, results_recent_at, results_backfill_to, results_problem } = a;
  return { conversion_action: action ? action.name : null, rows, account: { results_window_at, results_recent_at, results_backfill_to, results_problem } };
});
await step("Ads Google disapproved or limited, in words", async () => db.data.ga_ads.filter((a) => a.refused_because).map((a) => ({ ad: a.google_id, refused_because: a.refused_because })));
console.log(`\nOperations counted: ${cfg.quota ? cfg.quota.used() : require("../quota.js").shared.used()}`);
