// Results next to spend (GA12.4): the results by day and the Marketing module's results joined on
// the ad and the day, and on the asset group and the day; an ad with no visits, visits from an ad the
// mirror does not have, two currencies; `ga_daily` has every common column; weeks and months with
// the cost per conversion and return on ad spend by both counts; which days are built again; and the
// landing pages.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const daily = require("../daily.js");
const insights = require("../insights.js");
const { tables } = require("../tables.js");
const { settingsOf } = require("../settings.js");

// Wednesday 10 March 2027. The 8th is a Monday.
const T0 = Date.parse("2027-03-10T06:00:00Z");
const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;
const M = 1e6;
const C = "customers/1234567890";

const fields = (list) =>
  list.map((f) => {
    const [name, type = "text"] = f.split(":");
    return { name, type };
  });
/** The Marketing module's tables, as it declares them (the part read here). */
const PROPERTIES = { name: "mk_properties", fields: fields(["name"]) };
const BRIEFS = { name: "mk_briefs", fields: fields(["property:int", "application", "title", "path", "status", "live_url", "ads:json", "ends_on:date"]) };
const ORIGIN = ["property:int", "day:date", "application", "landing_page", "platform", "campaign", "campaign_id", "ad_set", "ad", "merged:bool", "visits:int", "visitors:int", "conversions:int", "revenue:float", "currency"];
const RESULTS = { name: "mk_results", fields: fields(ORIGIN) };
const PARAM_RESULTS = { name: "mk_param_results", fields: fields([...ORIGIN, "params:json"]) };
/** A fresh context: `sweep` keeps when it last looked at the landing pages on it. */
const ctx = () => ({ configuration: {} });

/** A row of Visits' results from a Google ad. */
const visit = (ad, day, more = {}) => ({
  property: 1, day, application: "shop", landing_page: "/spring", platform: "google", campaign: null, campaign_id: "601", ad_set: "701", ad,
  merged: false, visits: 10, visitors: 9, conversions: 1, revenue: 50, currency: "GBP", ...more,
});

/** A client with a GBP account: a Search campaign (an ad group, two ads) and a Performance Max one (an asset group). */
async function setup(db = fakeDb([PROPERTIES, BRIEFS, RESULTS, PARAM_RESULTS])) {
  const client = await db.ga_clients.insert({ name: "Bakery" });
  const account = await db.ga_accounts.insert({ customer_id: "1234567890", client: client.id, currency: "GBP", time_zone: "Europe/London", status: "ENABLED" });
  const at = (kind, id, more) => ({ account: account.id, customer_id: "1234567890", resource_name: `${C}/${kind}/${id}`, google_id: String(id), ...more });
  const search = await db.ga_campaigns.insert(at("campaigns", 601, { name: "Bread search", channel_type: "SEARCH", status: "ENABLED" }));
  const pmax = await db.ga_campaigns.insert(at("campaigns", 602, { name: "Bread everywhere", channel_type: "PERFORMANCE_MAX", status: "ENABLED" }));
  const group = await db.ga_ad_groups.insert(at("adGroups", 701, { name: "Sourdough", campaign: search.id }));
  const ad = await db.ga_ads.insert(at("adGroupAds", "701~9001", { google_id: "9001", name: "Sourdough ad", ad_group: group.id, campaign: search.id, status: "ENABLED", primary_status: "ELIGIBLE", final_urls: ["https://www.example.com/spring?x=1"] }));
  const quiet = await db.ga_ads.insert(at("adGroupAds", "701~9002", { google_id: "9002", name: "Rye ad", ad_group: group.id, campaign: search.id, status: "ENABLED", primary_status: "ELIGIBLE", final_urls: ["https://www.example.com/rye"] }));
  const assetGroup = await db.ga_asset_groups.insert(at("assetGroups", 5001, { name: "Bread lovers", campaign: pmax.id, status: "ENABLED", primary_status: "ELIGIBLE", final_urls: ["https://www.example.com/bread"] }));
  const property = await db.mk_properties.insert({ name: "Shop site" });
  return { db, property, client, account, search, pmax, group, ad, quiet, assetGroup };
}

/** A row of the results by day, as the service insights writes one. */
function insight(s, day, more) {
  const base = { account: s.account.id, client: s.client.id, customer_id: "1234567890", day, time_zone: "Europe/London", currency: "GBP" };
  const row = { ...base, level: "ad", campaign: s.search.id, ad_group: s.group.id, ad: s.ad.id, campaign_id: "601", group_id: "701", ad_id: "9001", impressions: 100, clicks: 10, cost_micros: 20 * M, conversions: 2, conversions_value: 80, all_conversions: 3, all_conversions_value: 90, interactions: 10, video_views: 0, ...more };
  row.row_key = `1234567890|${day}|${row.level}|${row.level === "ad" ? `${row.group_id}~${row.ad_id}` : row.group_id}|${row.network ?? ""}`;
  return s.db.ga_insights.insert(row);
}

test("ga_daily has every column the ads modules' daily tables share, and Google's own", () => {
  const names = tables.find((t) => t.name === "ga_daily").fields.map((f) => f.name);
  const common = [
    "platform", "client", "account", "account_currency", "account_time_zone",
    "campaign_id", "campaign_name", "group_id", "group_name", "ad_id", "ad_name",
    "day", "spend", "impressions", "clicks", "link_clicks",
    "platform_conversions", "platform_conversion_value",
    "visits", "conversions", "revenue", "revenue_other",
    "in_mirror", "landing_page", "brief",
  ];
  assert.deepEqual(names.slice(0, common.length), common);
  for (const own of ["level", "network", "networks", "cost_micros", "video_views", "visitors"]) assert.ok(names.includes(own), own);
});

test("an ad's day: Google's networks added together, Visits' results joined on the ad, an ad with no visits, an ad the mirror lacks, two currencies", async () => {
  const s = await setup();
  const context = ctx();
  const day = "2027-03-09";
  await insight(s, day, { network: "SEARCH" });
  await insight(s, day, { network: "SEARCH_PARTNERS", impressions: 20, clicks: 2, cost_micros: 3 * M, conversions: 0, conversions_value: 0 });
  await insight(s, day, { network: "SEARCH", ad: s.quiet.id, ad_id: "9002", cost_micros: 5 * M, impressions: 40, clicks: 1, conversions: 0, conversions_value: 0 });
  await s.db.mk_results.insert(visit("9001", day));
  await s.db.mk_results.insert(visit("9001", day, { visits: 4, visitors: 4, conversions: 1, revenue: 30, currency: "USD", landing_page: "/spring" }));
  await s.db.mk_results.insert(visit("9555", day, { campaign: "Old campaign", campaign_id: "699", ad_set: "799", revenue: 0 }));
  // Not counted: a Meta ad, a merged group, and a Google row with no ad (Performance Max's, in mk_results).
  await s.db.mk_results.insert(visit("9001", day, { platform: "meta" }));
  await s.db.mk_results.insert(visit(null, day, { merged: true, landing_page: "other" }));
  await s.db.mk_results.insert(visit(null, day, { campaign_id: "602", ad_set: null }));

  await daily.sweep(s.db, context, T0);
  const rows = await s.db.ga_daily.where({ day }).orderBy("row_key").rows();
  assert.equal(rows.length, 3);
  const [ad, quiet, unknown] = ["9001", "9002", "9555"].map((id) => rows.find((r) => r.ad_id === id));

  assert.equal(ad.platform, "google");
  assert.equal(ad.client, s.client.id);
  assert.equal(ad.account, s.account.id);
  assert.equal(ad.account_currency, "GBP");
  assert.equal(ad.account_time_zone, "Europe/London");
  assert.deepEqual([ad.campaign_id, ad.campaign_name, ad.group_id, ad.group_name, ad.ad_id, ad.ad_name], ["601", "Bread search", "701", "Sourdough", "9001", "Sourdough ad"]);
  assert.equal(ad.spend, 23);
  assert.equal(ad.cost_micros, 23 * M);
  assert.deepEqual([ad.impressions, ad.clicks, ad.link_clicks], [120, 12, 12]);
  assert.deepEqual([ad.platform_conversions, ad.platform_conversion_value], [2, 80]);
  assert.equal(ad.network, null, "two networks");
  assert.deepEqual(ad.networks, { SEARCH: { cost_micros: 20 * M, impressions: 100, clicks: 10 }, SEARCH_PARTNERS: { cost_micros: 3 * M, impressions: 20, clicks: 2 } });
  assert.deepEqual([ad.visits, ad.visitors, ad.conversions], [14, 13, 2]);
  assert.equal(ad.revenue, 50, "GBP only");
  assert.deepEqual(ad.revenue_other, { USD: 30 });
  assert.equal(ad.in_mirror, true);
  assert.equal(ad.landing_page, "https://www.example.com/spring", "its final URL, without its query");
  assert.deepEqual([ad.level, ad.channel_type, ad.campaign, ad.ad_group, ad.ad], ["ad", "SEARCH", s.search.id, s.group.id, s.ad.id]);

  assert.equal(quiet.network, "SEARCH");
  assert.equal(quiet.spend, 5);
  assert.deepEqual([quiet.visits, quiet.conversions, quiet.revenue, quiet.revenue_other], [0, 0, 0, null], "no visits: none counted, not unknown");

  assert.equal(unknown.in_mirror, false);
  assert.equal(unknown.spend, null, "not known: no spend, not none");
  assert.equal(unknown.impressions, null);
  assert.deepEqual([unknown.campaign_id, unknown.campaign_name, unknown.group_id], ["699", "Old campaign", "799"]);
  assert.equal(unknown.visits, 10);
  assert.equal(unknown.account, null);

  // The week and the month: Visits' count and Google's side by side, at each level.
  const week = await s.db.ga_periods.where({ period: "week", starts: "2027-03-08" }).rows();
  const campaign = week.find((r) => r.level === "campaign" && r.google_id === "601");
  assert.equal(campaign.spend, 28);
  assert.equal(campaign.conversions, 2);
  assert.equal(campaign.cost_per_conversion, 14);
  assert.equal(campaign.platform_conversions, 2);
  assert.equal(campaign.platform_cost_per_conversion, 14);
  assert.equal(campaign.roas, 1.79);
  assert.equal(campaign.platform_roas, 2.86);
  assert.deepEqual(campaign.revenue_other, { USD: 30 });
  const client = week.find((r) => r.level === "client" && r.client === s.client.id);
  assert.equal(client.name, "Bakery");
  assert.equal(client.spend, 28);
  const group = week.find((r) => r.level === "group" && r.google_id === "701");
  assert.equal(group.kind, "ad_group");
  assert.equal(group.name, "Sourdough");
  assert.ok(week.find((r) => r.level === "ad" && r.google_id === "9002"));
  assert.ok(await s.db.ga_periods.where({ period: "month", starts: "2027-03-01", level: "campaign" }).first());
});

test("an asset group's day: joined on the asset group id Visits keeps as a URL parameter", async () => {
  const s = await setup();
  const context = ctx();
  const day = "2027-03-09";
  await insight(s, day, { level: "asset_group", network: null, campaign: s.pmax.id, ad_group: null, ad: null, asset_group: s.assetGroup.id, campaign_id: "602", group_id: "5001", ad_id: null, cost_micros: 12.5 * M });
  await s.db.mk_param_results.insert(visit(null, day, { campaign_id: "602", ad_set: null, params: { assetgroup: "5001" }, visits: 30, visitors: 25, conversions: 3, revenue: 120 }));
  // Its visits are in mk_results too, with no ad: not counted twice.
  await s.db.mk_results.insert(visit(null, day, { campaign_id: "602", ad_set: null, visits: 30, conversions: 3, revenue: 120 }));
  // A Search ad's row of the results by parameter has no asset group: left out.
  await s.db.mk_param_results.insert(visit("9001", day, { params: {} }));

  await daily.sweep(s.db, context, T0);
  const rows = await s.db.ga_daily.where({ day }).rows();
  assert.equal(rows.length, 1);
  const [r] = rows;
  assert.deepEqual([r.level, r.campaign_id, r.campaign_name, r.group_id, r.group_name, r.ad_id], ["asset_group", "602", "Bread everywhere", "5001", "Bread lovers", null]);
  assert.equal(r.spend, 12.5);
  assert.deepEqual([r.visits, r.conversions, r.revenue], [30, 3, 120]);
  assert.equal(r.channel_type, "PERFORMANCE_MAX");
  assert.equal(r.asset_group, s.assetGroup.id);
  assert.equal(r.in_mirror, true);
  const group = await s.db.ga_periods.where({ period: "week", level: "group", google_id: "5001" }).first();
  assert.equal(group.kind, "asset_group");
  assert.equal(group.cost_per_conversion, 4.17);
  assert.equal(await s.db.ga_periods.where({ period: "week", level: "ad" }).count(), 0, "an asset group has no ad");
});

test("two accounts in two currencies: a client's week has a row for each, never added together", async () => {
  const s = await setup();
  const context = ctx();
  const usd = await s.db.ga_accounts.insert({ customer_id: "2222222222", client: s.client.id, currency: "USD", time_zone: "America/New_York", status: "ENABLED" });
  const day = "2027-03-09";
  await insight(s, day, { network: "SEARCH" });
  await s.db.ga_insights.insert({
    account: usd.id, client: s.client.id, customer_id: "2222222222", day, time_zone: "America/New_York", currency: "USD", level: "ad", network: "CONTENT",
    campaign_id: "801", group_id: "901", ad_id: "9901", cost_micros: 7 * M, impressions: 1000, clicks: 3, row_key: "2222222222|x",
  });
  await daily.sweep(s.db, context, T0);
  const clients = await s.db.ga_periods.where({ period: "week", level: "client" }).orderBy("currency").rows();
  assert.deepEqual(clients.map((r) => [r.currency, r.spend]), [["GBP", 20], ["USD", 7]]);
  const usdRow = await s.db.ga_daily.where({ ad_id: "9901" }).first();
  assert.deepEqual([usdRow.account_currency, usdRow.account_time_zone, usdRow.in_mirror, usdRow.spend], ["USD", "America/New_York", false, 7]);
});

test("which days are built again: the results by day written, Visits' results fetched again or only deleted, an ad the mirror learns of", async () => {
  const s = await setup();
  await insight(s, "2027-03-07", { network: "SEARCH" });
  await insight(s, "2027-03-09", { network: "SEARCH" });
  await s.db.mk_results.insert(visit("9001", "2027-03-09"));
  const context = ctx();

  // The first time, every day of the results, the 8th too (with nothing on it).
  await daily.sweep(s.db, context, T0);
  assert.deepEqual((await s.db.ga_daily_days.orderBy("day").rows()).map((d) => [d.day, d.dirty, d.built_rows]), [["2027-03-07", false, 1], ["2027-03-08", false, 0], ["2027-03-09", false, 1]]);
  const built = (day) => s.db.ga_daily_days.where({ day }).first();
  const before = (await built("2027-03-07")).built_at;

  // The service insights writes the 7th again, with a figure changed: only the 7th is built again.
  const report = insights.REPORTS.ads;
  const old = await s.db.ga_insights.where({ day: "2027-03-07" }).first();
  const { id, read_at, ...row } = old;
  await insights.writeRange(s.db, s.account, report, [{ ...row, cost_micros: 40 * M }], "2027-03-07", "2027-03-07", T0 + HOUR);
  assert.equal((await built("2027-03-07")).dirty, true);
  assert.equal((await built("2027-03-09")).dirty, false);
  await daily.sweep(s.db, context, T0 + HOUR);
  assert.equal((await s.db.ga_daily.where({ day: "2027-03-07" }).first()).spend, 40);
  assert.notEqual((await built("2027-03-07")).built_at, before);

  // The Marketing module fetches the 9th again: its rows deleted and new ones inserted.
  await s.db.mk_results.where({ day: "2027-03-09" }).delete();
  await s.db.mk_results.insert(visit("9001", "2027-03-09", { visits: 25 }));
  await daily.sweep(s.db, context, T0 + 2 * HOUR);
  assert.equal((await s.db.ga_daily.where({ day: "2027-03-09" }).first()).visits, 25);

  // Results only deleted: found by counting, daily.
  await s.db.mk_results.where({ day: "2027-03-09" }).delete();
  await daily.sweep(s.db, context, T0 + 3 * HOUR);
  assert.equal((await s.db.ga_daily.where({ day: "2027-03-09" }).first()).visits, 25, "not counted again yet");
  await daily.sweep(s.db, context, T0 + 25 * HOUR);
  assert.equal((await s.db.ga_daily.where({ day: "2027-03-09" }).first()).visits, 0);

  // Visits names an ad the mirror does not have; the mirror reads it later, and the hour's recheck builds its day again.
  await s.db.mk_results.insert(visit("9003", "2027-03-08"));
  await daily.sweep(s.db, context, T0 + 26 * HOUR);
  assert.equal((await s.db.ga_daily.where({ ad_id: "9003" }).first()).in_mirror, false);
  await s.db.ga_ads.insert({ account: s.account.id, customer_id: "1234567890", resource_name: `${C}/adGroupAds/701~9003`, google_id: "9003", name: "New ad", ad_group: s.group.id, campaign: s.search.id });
  await daily.sweep(s.db, context, T0 + 26.5 * HOUR);
  assert.equal((await s.db.ga_daily.where({ ad_id: "9003" }).first()).in_mirror, false, "not before the hour");
  await daily.sweep(s.db, context, T0 + 28 * HOUR);
  const known = await s.db.ga_daily.where({ ad_id: "9003" }).first();
  assert.deepEqual([known.in_mirror, known.ad_name, known.spend, known.client], [true, "New ad", 0, s.client.id]);

  // A day with no results table to read: Visits' figures are unknown, not none.
  await daily.buildDay(s.db, [], "2027-03-09", T0 + 30 * HOUR);
  assert.equal((await s.db.ga_daily.where({ day: "2027-03-09" }).first()).visits, null);
});

test("landing pages: the brief each ad and asset group sends to, found by its launch, its ad ids or its address, and a problem when it runs to a page not live", async () => {
  const s = await setup();
  const context = ctx();
  const db = s.db;
  const live = await db.mk_briefs.insert({ property: s.property.id, application: "shop", title: "Spring", path: "/spring", status: "published", live_url: "https://www.example.com/spring" });
  const unpublished = await db.mk_briefs.insert({ property: s.property.id, application: "shop", title: "Bread", path: "/bread", status: "building", live_url: null });
  const over = await db.mk_briefs.insert({ property: s.property.id, application: "shop", title: "Rye", path: "/rye", status: "published", live_url: "https://www.example.com/rye", ads: ["9002"], ends_on: "2027-03-01" });
  // The Performance Max asset group was made by a launch whose asset group's ad names the unpublished brief.
  const launch = await db.ga_launches.insert({ name: "Bread everywhere", type: "performance_max", client: s.client.id, account: s.account.id, status: "live" });
  const g = await db.ga_launch_groups.insert({ launch: launch.id, name: "Bread lovers", resource_name: `${C}/assetGroups/5001` });
  await db.ga_launch_ads.insert({ launch: launch.id, group: g.id, brief: String(unpublished.id) });
  await daily.sweep(s.db, context, T0);
  const pages = new Map((await db.ga_landing_pages.rows()).map((p) => [p.object_key, p]));
  assert.equal(pages.size, 3);

  const ad = pages.get("ad:9001");
  assert.deepEqual([ad.brief, ad.found_by, ad.brief_status, ad.property_name, ad.problem], [live.id, "address", "published", "Shop site", null]);
  assert.deepEqual([ad.campaign_id, ad.group_id, ad.address], ["601", "701", "https://www.example.com/spring"]);
  const rye = pages.get("ad:9002");
  assert.deepEqual([rye.brief, rye.found_by], [over.id, "brief"]);
  assert.match(rye.problem, /last day \(2027-03-01\) has passed, and the ad runs/);
  const group = pages.get("asset_group:5001");
  assert.deepEqual([group.brief, group.found_by, group.brief_status], [unpublished.id, "launch", "building"]);
  assert.match(group.problem, /is not published yet, and the asset group runs/);

  // Paused, it is no problem; removed, it is no longer listed.
  await db.ga_ads.where({ id: s.quiet.id }).update({ status: "PAUSED", primary_status: "PAUSED" });
  await db.ga_asset_groups.where({ id: s.assetGroup.id }).update({ status: "REMOVED" });
  await daily.landingPages(db, settingsOf({}), T0 + HOUR);
  assert.equal((await db.ga_landing_pages.where({ object_key: "ad:9002" }).first()).problem, null);
  assert.equal(await db.ga_landing_pages.where({ object_key: "asset_group:5001" }).first(), null);

  // The day's row takes its landing page and brief from here.
  await insight(s, "2027-03-09", { network: "SEARCH" });
  await daily.sweep(s.db, context, T0 + 2 * HOUR);
  const row = await db.ga_daily.where({ ad_id: "9001" }).first();
  assert.deepEqual([row.landing_page, row.brief], ["https://www.example.com/spring", live.id]);
});
