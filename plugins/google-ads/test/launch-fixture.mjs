// A fixture for the screen's and the portal's tests (GA16.5): two clients with an account each, a
// valid Search launch of the first (one ad group, its ad, keywords and a negative, two callouts), the
// instance's users as an admin's `db` reads them, and the service launches run against a fake Google
// that makes what it is sent.

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGoogleAds, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const launches = require("../launches.js");
const { settingsOf } = require("../settings.js");

export const NOW = Date.parse("2026-12-10T10:00:00Z");
export const M = 1e6;
export const C = `customers/${CUSTOMER}`;
export const OTHER_CUSTOMER = "2223334445";
const BRIEFS = { name: "mk_briefs", fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }] };
/** The instance's users, as the admin's `db` reads them. */
const USERS = { name: "users", fields: [{ name: "email", type: "text" }, { name: "role", type: "int" }] };
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });

const COLLECTION = {
  campaignBudget: "campaignBudgets", campaign: "campaigns", campaignCriterion: "campaignCriteria", adGroup: "adGroups",
  adGroupCriterion: "adGroupCriteria", adGroupAd: "adGroupAds", asset: "assets", campaignAsset: "campaignAssets", adGroupAsset: "adGroupAssets",
};

export async function setup(t) {
  const mutates = [];
  let n = 100;
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:mutate",
        (req) => {
          mutates.push(req.body);
          return {
            mutateOperationResponses: req.body.mutateOperations.map((op) => {
              const key = Object.keys(op)[0];
              const k = key.replace(/Operation$/, "");
              const b = op[key];
              return { [`${k}Result`]: { resourceName: b.update ? b.update.resourceName : b.remove ? b.remove : `${C}/${COLLECTION[k]}/${++n}` } };
            }),
          };
        },
      ],
      ["googleAds:search", { results: [] }],
    ],
  });
  const db = fakeDb([BRIEFS, USERS]);
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", daily_budget_limit_micros: 50 * M, monthly_spend_limit_micros: 1000 * M, target_cpa_micros: 10 * M });
  const other = await db.ga_clients.insert({ name: "Florist", currency: "GBP" });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const account = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP", time_zone: "Europe/London", reachable: true, auto_tagging: true,
  });
  const otherAccount = await db.ga_accounts.insert({
    customer_id: OTHER_CUSTOMER, name: "Florist ads", client: other.id, connection: conn.id, status: "ENABLED", currency: "GBP", time_zone: "Europe/London", reachable: true, auto_tagging: true,
  });
  await db.ga_conversion_actions.insert({
    account: account.id, customer_id: CUSTOMER, resource_name: `${C}/conversionActions/81`, google_id: "81", name: "purchase", type: "UPLOAD_CLICKS", status: "ENABLED", category: "PURCHASE", primary_for_goal: true,
  });
  const brief = await db.mk_briefs.insert({ title: "Winter bread", status: "published", live_url: "https://www.example.com/winter" });
  // No dates: it starts when it is turned on, so the clock the routes read never makes it late.
  const launch = await db.ga_launches.insert({
    name: "Winter bread", client: client.id, account: account.id, type: "search", goal: "sales", daily_budget_micros: 20 * M,
    bidding: "MAXIMIZE_CONVERSIONS", target_cpa_micros: 8 * M, locations: [2826], languages: [1000], eu_political_ads: false,
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Sourdough" });
  const ad = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, name: "Sourdough 1",
    headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Order Online Today"],
    descriptions: ["Slow-fermented loaves from our ovens to your table.", "Order by 8pm for delivery tomorrow morning."],
    brief: String(brief.id),
  });
  const keyword = await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "sourdough bread", match_type: "PHRASE" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "free", match_type: "BROAD", negative: true });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Free Delivery" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Organic Flour" });

  const configuration = { api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", visits_actions: "purchase" };
  const settings = settingsOf(configuration);
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = launches.newContext(configuration, log, extra);
  const run = async (at = NOW) => await launches.pass(db, context, at);
  const get = async (table, id) => await db[table].where({ id }).first();
  return { g, db, mutates, client, other, conn, account, otherAccount, brief, launch, group, ad, keyword, configuration, settings, extra, context, run, get };
}
