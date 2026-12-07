// A hand check of the API client against real Google: read-only, and one change checked with
// `validateOnly`, which Google checks fully and does not make. Run by the person who holds the key,
// on their own machine; nothing it prints is secret.
//
//   node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]
//
// It lists the accounts the key reaches, walks them as the health service does (managers' client
// accounts too), reads the account (name, currency, time zone, auto-tagging) and its billing as the
// health service reads an account with a client, and its campaigns' last 7 days, and checks a paused
// campaign budget with validateOnly. Nothing is written anywhere.

import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const gads = require("../gads.js");
const gaql = require("../gaql.js");
const { settingsOf } = require("../settings.js");
const health = require("../connections.js");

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
console.log(`\nOperations counted: ${cfg.quota ? cfg.quota.used() : require("../quota.js").shared.used()}`);
