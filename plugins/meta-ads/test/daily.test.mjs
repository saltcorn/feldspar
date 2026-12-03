// Results next to spend (MA8.4): the history and the Marketing module's results joined on the ad
// and the day, an ad with no visits, visits from an ad the mirror does not have, two currencies;
// weeks and months with the cost per conversion and return on ad spend by both counts; which days
// are built again (a revised day of the history, results fetched again, results only deleted, an ad
// the mirror learns of, an account given another client); and the ads' landing pages.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const daily = require("../daily.js");
const insights = require("../insights.js");

// Wednesday 10 March 2027. The 8th is a Monday.
const T0 = Date.parse("2027-03-10T06:00:00Z");
const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;

/** The Marketing module's tables, as it declares them (the part read here). */
const PROPERTIES = { name: "mk_properties", fields: [{ name: "name", type: "text" }] };
const BRIEFS = {
  name: "mk_briefs",
  fields: ["property:int", "application", "title", "path", "status", "live_url", "ads:json", "ends_on:date"].map((f) => {
    const [name, type = "text"] = f.split(":");
    return { name, type };
  }),
};
const RESULTS = {
  name: "mk_results",
  fields: ["property:int", "day:date", "application", "landing_page", "platform", "campaign", "campaign_id", "ad_set", "ad", "merged:bool", "visits:int", "visitors:int", "conversions:int", "revenue:float", "currency"].map((f) => {
    const [name, type = "text"] = f.split(":");
    return { name, type };
  }),
};

/** A row of Visits' results from a Meta ad. */
const visit = (ad, day, more = {}) => ({
  property: 1, day, application: "shop", landing_page: "/landing/spring", platform: "meta", campaign: "Spring", campaign_id: "601", ad_set: "701", ad,
  merged: false, visits: 0, visitors: 0, conversions: 0, revenue: 0, currency: null, ...more,
});

/** A row of the history. */
const spent = (account, ad, campaign, adset, day, more = {}) => ({
  account, ad_meta_id: ad, campaign_meta_id: campaign, adset_meta_id: adset, day, currency: "EUR", timezone: "Europe/Copenhagen",
  spend: 0, impressions: 1000, clicks: 30, link_clicks: 20, purchases: 0, purchase_value: 0, ...more,
});

async function setup({ results = true } = {}) {
  const db = fakeDb(results ? [PROPERTIES, BRIEFS, RESULTS] : [PROPERTIES, BRIEFS]);
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR" });
  const us = await db.ma_clients.insert({ name: "US client", currency: "USD" });
  const eur = await db.ma_accounts.insert({ meta_id: "111", client: client.id, currency: "EUR", timezone: "Europe/Copenhagen" });
  const usd = await db.ma_accounts.insert({ meta_id: "222", client: us.id, currency: "USD", timezone: "America/Los_Angeles" });
  const campaign = await db.ma_campaigns.insert({ meta_id: "601", account: eur.id, name: "Spring" });
  const adset = await db.ma_adsets.insert({ meta_id: "701", account: eur.id, name: "Denmark", campaign: campaign.id, campaign_meta_id: "601" });
  const creative = await db.ma_creatives.insert({ meta_id: "901", account: eur.id, link_url: "https://Shop.example.com/landing/spring/?utm_source=x" });
  const ad = (meta_id, name, more = {}) =>
    db.ma_ads.insert({ meta_id, account: eur.id, name, campaign: campaign.id, adset: adset.id, campaign_meta_id: "601", adset_meta_id: "701", effective_status: "ACTIVE", ...more });
  const a801 = await ad("801", "Ad A", { creative: creative.id });
  const a802 = await ad("802", "Ad B");
  const usCampaign = await db.ma_campaigns.insert({ meta_id: "602", account: usd.id, name: "Fall" });
  const usAdset = await db.ma_adsets.insert({ meta_id: "702", account: usd.id, name: "California", campaign: usCampaign.id, campaign_meta_id: "602" });
  await db.ma_ads.insert({ meta_id: "803", account: usd.id, name: "Ad C", campaign: usCampaign.id, adset: usAdset.id, campaign_meta_id: "602", adset_meta_id: "702", effective_status: "ACTIVE" });

  // What Meta says each ad cost and did.
  await db.ma_insights.insert(spent(eur.id, "801", "601", "701", "2027-03-08", { campaign: campaign.id, adset: adset.id, ad: a801.id, spend: 10, purchases: 2, purchase_value: 50 }));
  await db.ma_insights.insert(spent(eur.id, "801", "601", "701", "2027-03-09", { campaign: campaign.id, adset: adset.id, ad: a801.id, spend: 20 }));
  await db.ma_insights.insert(spent(eur.id, "802", "601", "701", "2027-03-08", { campaign: campaign.id, adset: adset.id, ad: a802.id, spend: 5, leads: 1 }));
  await db.ma_insights.insert(spent(usd.id, "803", "602", "702", "2027-03-08", { spend: 7, currency: "USD", timezone: "America/Los_Angeles" }));

  if (results) {
    // What Visits counted: Ad A's visits on two landing pages, one sale in another currency (its
    // own row, with the counts on the first), an ad the mirror does not have, a group too small
    // to be shown apart, and a Google ad.
    await db.mk_results.insert(visit("801", "2027-03-08", { visits: 30, visitors: 25, conversions: 3, revenue: 90, currency: "EUR" }));
    await db.mk_results.insert(visit("801", "2027-03-08", { revenue: 12, currency: "USD" }));
    await db.mk_results.insert(visit("801", "2027-03-08", { landing_page: "/landing/spring-b", visits: 5, visitors: 5 }));
    await db.mk_results.insert(visit("999", "2027-03-08", { campaign: "Old campaign", campaign_id: "690", ad_set: "790", visits: 4, visitors: 4, conversions: 1, revenue: 20, currency: "EUR" }));
    await db.mk_results.insert(visit("other", "2027-03-08", { platform: "other", campaign: "other", campaign_id: "other", ad_set: "other", merged: true, visits: 50, visitors: 50, conversions: 9, revenue: 300, currency: "EUR" }));
    await db.mk_results.insert(visit("12345678", "2027-03-08", { platform: "google", visits: 7, visitors: 7 }));
    await db.mk_results.insert(visit("801", "2027-03-09", { visits: 10, visitors: 9 }));
  }
  const context = { configuration: {} };
  /** Passes of the service until it has nothing more to do now. */
  const run = async (now = T0) => {
    for (let i = 0; i < 50; i++) if (!(await daily.sweep(db, context, now)).more) return;
    assert.fail("the passes never ended");
  };
  const row = (ad, day) => db.data.ma_daily.find((r) => r.ad_meta_id === ad && r.day === day);
  const period = (period, starts, key) => db.data.ma_periods.find((r) => r.period === period && r.starts === starts && r.group_key === key);
  return { db, client, us, eur, usd, campaign, adset, a801, a802, context, run, row, period };
}

test("spend and Visits' results are joined on the ad and the day", async () => {
  const { db, client, eur, campaign, adset, a801, run, row } = await setup();
  await run();
  const a = row("801", "2027-03-08");
  assert.deepEqual(
    {
      client: a.client, account: a.account, campaign: a.campaign, adset: a.adset, ad: a.ad,
      names: [a.campaign_name, a.adset_name, a.ad_name], currency: a.currency, timezone: a.timezone, spend: a.spend,
      meta: [a.meta_conversions, a.meta_conversion_value], visits: a.visits, visitors: a.visitors, conversions: a.conversions,
      revenue: a.revenue, revenue_other: a.revenue_other, in_mirror: a.in_mirror,
    },
    {
      client: client.id, account: eur.id, campaign: campaign.id, adset: adset.id, ad: a801.id,
      names: ["Spring", "Denmark", "Ad A"], currency: "EUR", timezone: "Europe/Copenhagen", spend: 10,
      // Two landing pages added up; the sale in dollars kept apart, never added to the euros.
      meta: [2, 50], visits: 35, visitors: 30, conversions: 3, revenue: 90, revenue_other: { USD: 12 }, in_mirror: true,
    },
  );
  assert.equal(row("801", "2027-03-09").spend, 20);
  assert.equal(row("801", "2027-03-09").visits, 10);
  // Visits' merged groups and other platforms' ads are not about a Meta ad.
  assert.deepEqual(db.data.ma_daily.map((r) => r.ad_meta_id).sort(), ["801", "801", "802", "803", "999"]);
  assert.equal(db.data.ma_daily_days.every((d) => !d.dirty && !d.periods_dirty), true);
});

test("an ad with no visits, and visits from an ad the mirror does not have", async () => {
  const { db, eur, run, row } = await setup();
  await run();
  const b = row("802", "2027-03-08");
  assert.deepEqual([b.spend, b.meta_conversions, b.visits, b.conversions, b.revenue, b.revenue_other], [5, 1, 0, 0, 0, null]);
  const unknown = row("999", "2027-03-08");
  assert.deepEqual(
    [unknown.in_mirror, unknown.account, unknown.client, unknown.spend, unknown.campaign_meta_id, unknown.adset_meta_id, unknown.campaign_name, unknown.currency, unknown.visits, unknown.revenue],
    [false, null, null, null, "690", "790", "Old campaign", "EUR", 4, 20],
  );

  // The mirror learns of the ad: the next hourly look builds its day again.
  await db.ma_ads.insert({ meta_id: "999", account: eur.id, name: "Ad from before", campaign_meta_id: "690", adset_meta_id: "790" });
  await run(T0 + 10 * 60 * 1000);
  assert.equal(row("999", "2027-03-08").in_mirror, false, "not before the hour");
  await run(T0 + HOUR);
  const known = row("999", "2027-03-08");
  assert.deepEqual([known.in_mirror, known.account, known.ad_name, known.spend], [true, eur.id, "Ad from before", 0]);
});

test("two currencies: each ad in its account's, and nothing added across them", async () => {
  const { us, client, run, row, period } = await setup();
  await run();
  const c = row("803", "2027-03-08");
  assert.deepEqual([c.client, c.currency, c.spend, c.timezone], [us.id, "USD", 7, "America/Los_Angeles"]);
  assert.equal(period("week", "2027-03-08", `client ${us.id} USD`).spend, 7);
  assert.equal(period("week", "2027-03-08", `client ${client.id} EUR`).spend, 35);
  assert.equal(period("week", "2027-03-08", `client ${client.id} USD`), undefined);
});

test("weeks and months: cost per conversion and return on ad spend by Visits' count and Meta's", async () => {
  const { db, client, eur, run, period } = await setup();
  await run();
  const week = period("week", "2027-03-08", `client ${client.id} EUR`);
  assert.deepEqual(
    {
      ends: week.ends, name: week.name, spend: week.spend, visits: week.visits, conversions: week.conversions, revenue: week.revenue, revenue_other: week.revenue_other,
      meta_conversions: week.meta_conversions, meta_conversion_value: week.meta_conversion_value, days: week.days,
      cost_per_conversion: week.cost_per_conversion, roas: week.roas, meta_cost_per_conversion: week.meta_cost_per_conversion, meta_roas: week.meta_roas,
    },
    {
      ends: "2027-03-14", name: "Client Ltd", spend: 35, visits: 45, conversions: 3, revenue: 90, revenue_other: { USD: 12 },
      meta_conversions: 3, meta_conversion_value: 50, days: 2,
      cost_per_conversion: 11.67, roas: 2.57, meta_cost_per_conversion: 11.67, meta_roas: 1.43,
    },
  );
  const month = period("month", "2027-03-01", `client ${client.id} EUR`);
  assert.deepEqual([month.ends, month.spend, month.conversions], ["2027-03-31", 35, 3]);
  // Each level, named as on its latest day.
  const ad = period("week", "2027-03-08", "ad 801 EUR");
  assert.deepEqual([ad.level, ad.meta_id, ad.account, ad.name, ad.spend, ad.visits, ad.cost_per_conversion, ad.meta_cost_per_conversion], ["ad", "801", eur.id, "Ad A", 30, 45, 10, 15]);
  assert.deepEqual([period("week", "2027-03-08", "campaign 601 EUR").spend, period("week", "2027-03-08", "adset 701 EUR").name], [35, "Denmark"]);
  // The ad the mirror does not have: no spend, so no cost and no return.
  const none = period("week", "2027-03-08", "client none EUR");
  assert.deepEqual([none.spend, none.conversions, none.cost_per_conversion, none.roas], [null, 1, null, null]);
  // Nothing is written twice when nothing changed.
  const before = JSON.stringify(db.data.ma_periods.map(({ built_at, ...r }) => r));
  await run(T0 + 2 * HOUR);
  assert.equal(JSON.stringify(db.data.ma_periods.map(({ built_at, ...r }) => r)), before);
});

test("a day is built again when the history revises it, or Visits' results are fetched again or deleted", async () => {
  const { db, eur, run, row, period } = await setup();
  await run();

  // The history reads the 9th again, revised (MA4.2): the writer marks the day.
  const job = { counts: { read: 0, new: 0, changed: 0, removed: 0 } };
  const revised = { ad_id: "801", adset_id: "701", campaign_id: "601", date_start: "2027-03-09", date_stop: "2027-03-09", spend: "40.00", impressions: "1000", clicks: "30", account_currency: "EUR" };
  await insights.writePage(db, eur, { breakdown: null }, [revised], job, T0 + HOUR);
  assert.equal(job.counts.changed, 1);
  assert.equal(db.data.ma_daily_days.find((d) => d.day === "2027-03-09").dirty, true);
  await run(T0 + HOUR);
  assert.equal(row("801", "2027-03-09").spend, 40);
  assert.equal(period("week", "2027-03-08", "ad 801 EUR").spend, 50);
  assert.equal(period("month", "2027-03-01", "campaign 601 EUR").spend, 55);

  // The Marketing module fetches the 8th again (a refund): it deletes the day and inserts it anew.
  const old = db.data.mk_results.filter((r) => r.day === "2027-03-08").map((r) => r.id);
  await db.mk_results.where({ id: { in: old } }).delete();
  await db.mk_results.insert(visit("801", "2027-03-08", { visits: 30, visitors: 25, conversions: 2, revenue: 60, currency: "EUR" }));
  await run(T0 + HOUR + 60000);
  assert.deepEqual([row("801", "2027-03-08").conversions, row("801", "2027-03-08").revenue, row("801", "2027-03-08").revenue_other], [2, 60, null]);
  // Its rows that are no more are gone.
  assert.equal(row("999", "2027-03-08"), undefined);
  assert.equal(period("week", "2027-03-08", "client none EUR"), undefined);

  // The 9th's results are only deleted: no new row says so, the daily count does.
  await db.mk_results.where({ day: "2027-03-09" }).delete();
  await run(T0 + 2 * HOUR);
  assert.equal(row("801", "2027-03-09").visits, 10, "not before the day's count");
  await run(T0 + DAY);
  assert.equal(row("801", "2027-03-09").visits, 0);
});

test("an account given another client: its days are built again", async () => {
  const { db, client, usd, run, row, period } = await setup();
  await run();
  await db.ma_accounts.where({ id: usd.id }).update({ client: client.id });
  await run(T0 + HOUR);
  assert.equal(row("803", "2027-03-08").client, client.id);
  assert.equal(period("week", "2027-03-08", `client ${client.id} USD`).spend, 7);
});

test("without the Marketing module's results, spend alone", async () => {
  const { db, run, row, period, client } = await setup({ results: false });
  await run();
  const a = row("801", "2027-03-08");
  assert.deepEqual([a.spend, a.visits, a.conversions, a.revenue], [10, null, null, null]);
  assert.equal(db.data.ma_daily.length, 4);
  const week = period("week", "2027-03-08", `client ${client.id} EUR`);
  assert.deepEqual([week.spend, week.visits, week.cost_per_conversion, week.meta_cost_per_conversion], [35, null, null, 11.67]);
});

test("landing pages: the brief each ad sends to, and its status on the property", async () => {
  const { db, client, eur, usd, a802, run } = await setup();
  const property = await db.mk_properties.insert({ name: "Shop" });
  const spring = await db.mk_briefs.insert({ property: property.id, application: "shop", title: "Spring sale", path: "/landing/spring", status: "published", live_url: "https://shop.example.com/landing/spring" });
  const old = await db.mk_briefs.insert({ property: property.id, application: "shop", title: "Winter", path: "/landing/winter", status: "retired", live_url: "https://shop.example.com/landing/winter" });
  await db.mk_briefs.insert({ property: property.id, application: "shop", title: "Fall", path: "/fall", status: "published", live_url: "https://shop.example.com/fall", ads: ["803"], ends_on: "2027-03-01" });
  // Ad B was made by a launch for the winter brief.
  const launch = await db.ma_launches.insert({ name: "Winter", client: client.id, account: eur.id, objective: "OUTCOME_SALES" });
  const ladset = await db.ma_launch_adsets.insert({ launch: launch.id, name: "Denmark" });
  await db.ma_launch_ads.insert({ launch: launch.id, adset: ladset.id, name: "Ad B", brief: String(old.id), landing_url: "https://shop.example.com/landing/winter", meta_id: "802" });
  // An archived ad, and one paused, are followed only while Meta may run them.
  await db.ma_ads.insert({ meta_id: "804", account: usd.id, name: "Archived", effective_status: "ARCHIVED" });
  await db.ma_ads.where({ id: a802.id }).update({ effective_status: "ACTIVE" });
  await run();

  const page = (ad) => db.data.ma_landing_pages.find((r) => r.ad_meta_id === ad);
  assert.deepEqual(db.data.ma_landing_pages.map((r) => r.ad_meta_id).sort(), ["801", "802", "803"]);
  const a = page("801");
  assert.deepEqual(
    [a.address, a.brief, a.found_by, a.brief_title, a.property_name, a.application, a.path, a.brief_status, a.live_url, a.problem, a.client],
    ["https://shop.example.com/landing/spring", spring.id, "address", "Spring sale", "Shop", "shop", "/landing/spring", "published", "https://shop.example.com/landing/spring", null, client.id],
  );
  assert.deepEqual([page("802").found_by, page("802").brief_status, page("802").problem], ["launch", "retired", "Its landing page is retired, and the ad runs"]);
  assert.deepEqual([page("803").found_by, page("803").problem], ["brief", "Its landing page's last day (2027-03-01) has passed, and the ad runs"]);

  // Paused, it is no longer a problem; archived, it is no longer followed.
  await db.ma_ads.where({ meta_id: "802" }).update({ effective_status: "PAUSED" });
  await db.ma_ads.where({ meta_id: "803" }).update({ effective_status: "ARCHIVED" });
  await run(T0 + HOUR);
  assert.equal(page("802").problem, null);
  assert.equal(page("803"), undefined);
});

test("the first pass builds every day of the history, newest first, a few at a time", async () => {
  const { db, eur, context } = await setup({ results: false });
  for (let d = 1; d <= 31; d++) await db.ma_insights.insert(spent(eur.id, "802", "601", "701", `2027-01-${String(d).padStart(2, "0")}`));
  const first = await daily.sweep(db, context, T0);
  assert.equal(first.more, true);
  const built = db.data.ma_daily_days.filter((d) => !d.dirty).map((d) => d.day).sort();
  assert.equal(built.length, 20);
  assert.equal(built.at(-1), "2027-03-09", "the newest first");
  // Every day between the first and the last is marked, with or without rows.
  assert.equal(db.data.ma_daily_days.length, (Date.parse("2027-03-09") - Date.parse("2027-01-01")) / DAY + 1);
});
