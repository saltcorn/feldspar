// Queries and rows (GA2.2): every field the module reads is one of the pinned version's, queries are
// built and checked, rows come in GAQL's names with Google's int64 strings as numbers, and days are
// the account's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const gaql = require("../gaql.js");
const { API_VERSION } = require("../settings.js");

const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8"));
const allFields = [...Object.keys(gaql.FIELDS).flatMap((r) => gaql.fieldsOf(r)), ...gaql.METRICS, "segments.date"];

test("every field the module reads is a field of the pinned version", () => {
  assert.equal(recorded.version, API_VERSION);
  for (const field of allFields) assert.ok(recorded.fields[field], `${field} is not a field of ${API_VERSION}`);
});

test("the fields whose JSON needs changing are known by their types", () => {
  for (const field of allFields) {
    const type = recorded.fields[field];
    const last = field.split(".").pop();
    const id = last === "id" || last.endsWith("_id");
    if (type === "boolean") assert.ok(gaql.BOOLEAN.has(field), `${field} is a flag`);
    else assert.ok(!gaql.BOOLEAN.has(field), `${field} is not a flag`);
    // An int64 that is not an id must become a number: a metric, micros, or listed.
    if (type === "int64" && !id) assert.ok(field.startsWith("metrics.") || last.endsWith("_micros") || gaql.INT64.has(field), `${field} is an int64`);
    if (gaql.INT64.has(field)) assert.equal(type, "int64", field);
  }
  // Micros are int64 wherever they are.
  for (const field of allFields.filter((f) => f.endsWith("_micros"))) assert.equal(recorded.fields[field], "int64", field);
});

test("a query from the field lists, with the account's days", () => {
  const q = gaql.query({
    select: [...gaql.fieldsOf("ad_group"), ...gaql.METRICS, "segments.date"],
    from: "ad_group",
    where: ["campaign.id = 11", `ad_group.name = ${gaql.quote("Tom's \\ shoes")}`],
    between: { from: "2026-12-01", to: "2026-12-07" },
    orderBy: "segments.date desc",
    limit: 500,
  });
  assert.equal(
    q,
    "SELECT ad_group.id, ad_group.resource_name, ad_group.name, ad_group.status, ad_group.type, ad_group.campaign, ad_group.primary_status, " +
      "ad_group.primary_status_reasons, ad_group.cpc_bid_micros, ad_group.target_cpa_micros, ad_group.target_roas, ad_group.labels, " +
      "metrics.impressions, metrics.clicks, metrics.cost_micros, metrics.conversions, metrics.conversions_value, metrics.all_conversions, segments.date " +
      "FROM ad_group WHERE campaign.id = 11 AND ad_group.name = 'Tom\\'s \\\\ shoes' AND segments.date BETWEEN '2026-12-01' AND '2026-12-07' " +
      "ORDER BY segments.date DESC LIMIT 500",
  );
  assert.deepEqual(gaql.selected(q), [...gaql.fieldsOf("ad_group"), ...gaql.METRICS, "segments.date"]);
  for (const bad of [
    { select: [], from: "campaign" },
    { select: ["campaign.id"], from: "campaign; DROP" },
    { select: ["campaign.id, x"], from: "campaign" },
    { select: ["campaign.id"], from: "campaign", orderBy: "campaign.id; x" },
    { select: ["campaign.id"], from: "campaign", limit: 0 },
    { select: ["campaign.id"], from: "campaign", between: { from: "2026-12-08", to: "2026-12-07" } },
    { select: ["campaign.id"], from: "campaign", between: { from: "2026-02-30", to: "2026-03-01" } },
  ]) {
    assert.throws(() => gaql.query(bad), Error, JSON.stringify(bad));
  }
  assert.throws(() => gaql.fieldsOf("keyword_view"), /no field list/);
});

test("days are the account's: today, and the last days, in its time zone", () => {
  // 02:00 UTC on 7 December is still 6 December in Los Angeles and already the 7th in Kigali.
  const at = Date.parse("2026-12-07T02:00:00Z");
  assert.equal(gaql.todayIn("America/Los_Angeles", at), "2026-12-06");
  assert.equal(gaql.todayIn("Africa/Kigali", at), "2026-12-07");
  assert.deepEqual(gaql.lastDays(7, "America/Los_Angeles", at), { from: "2026-11-30", to: "2026-12-06" });
  assert.deepEqual(gaql.lastDays(1, "Pacific/Auckland", at), { from: "2026-12-07", to: "2026-12-07" });
  // Across a month's end and a clock change, by whole days.
  assert.equal(gaql.shiftDay("2026-03-01", -1), "2026-02-28");
  assert.equal(gaql.shiftDay("2026-10-24", 2), "2026-10-26");
  assert.throws(() => gaql.todayIn("Mars/Olympus", at), /not one this server knows/);
  assert.throws(() => gaql.lastDays(0, "UTC", at), /one day or more/);
});

test("a row in GAQL's names: int64 as numbers, ids as strings, left-out values filled in", () => {
  const fields = [...gaql.fieldsOf("customer"), ...gaql.METRICS];
  const row = gaql.rowOf(
    {
      customer: { resourceName: "customers/1", id: "1234567890", descriptiveName: "Bakery", currencyCode: "EUR", timeZone: "Europe/Copenhagen", autoTaggingEnabled: true },
      metrics: { costMicros: "9007199254740", clicks: "0", conversionsValue: 12.5 },
    },
    fields,
  );
  assert.deepEqual(row.customer, {
    resource_name: "customers/1",
    id: "1234567890",
    descriptive_name: "Bakery",
    currency_code: "EUR",
    time_zone: "Europe/Copenhagen",
    auto_tagging_enabled: true,
    status: null,
    manager: false,
    test_account: false,
    tracking_url_template: null,
    final_url_suffix: null,
  });
  assert.deepEqual(row.metrics, { cost_micros: 9007199254740, clicks: 0, conversions_value: 12.5, impressions: 0, conversions: 0, all_conversions: 0 });
  // Nested and repeated fields, a missing parent made.
  const ad = gaql.rowOf({ adGroupAd: { ad: { id: "55", finalUrls: ["https://shop.example/a"] }, adGroup: "customers/1/adGroups/2" } }, gaql.fieldsOf("ad_group_ad"));
  assert.equal(ad.ad_group_ad.ad.id, "55");
  assert.deepEqual(ad.ad_group_ad.ad.final_urls, ["https://shop.example/a"]);
  assert.equal(ad.ad_group_ad.policy_summary.approval_status, null);
  assert.equal(gaql.valueOf(ad, "ad_group_ad.ad.name"), null);
  const budget = gaql.rowOf({ campaignBudget: { amountMicros: "5000000", id: "9" } }, gaql.fieldsOf("campaign_budget"));
  assert.equal(budget.campaign_budget.amount_micros, 5000000);
  assert.equal(budget.campaign_budget.id, "9");
  // A listed int64 Google left out is its default, 0: the top of a hierarchy is level 0.
  const top = gaql.rowOf({ customerClient: { id: "1234567890", manager: true } }, gaql.fieldsOf("customer_client"));
  assert.deepEqual([top.customer_client.level, top.customer_client.manager, top.customer_client.hidden, top.customer_client.status], [0, true, false, null]);
});
