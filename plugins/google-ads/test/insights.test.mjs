// Results by day (GA5.6) against the fake Google: a first read fills the four tables linked to the
// mirror, Performance Max by asset group with no ad, the named conversion actions as columns;
// restated conversions replace the old and a day Google no longer gives is deleted; a backfill
// stopped by Google's quota goes on after a restart, a week at a time, with no day missed or read
// twice; two accounts in two currencies keep each its own; what is due when; every field is v26's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const insights = require("../insights.js");
const gaql = require("../gaql.js");
const { tables, tablesFor } = require("../tables.js");
const { settingsOf, conversionColumns, API_VERSION } = require("../settings.js");

const NOW = Date.parse("2026-12-08T09:00:00Z");
const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;
const log = Object.assign(() => {}, { error: () => {} });
const COLUMNS = "purchase = Purchase (Visits)\nlead = Lead (Visits)";

const rn = (customer, collection, id) => `customers/${customer}/${collection}/${id}`;
const camel = (s) => s.replace(/_([a-z])/g, (_, c) => c.toUpperCase());

/** An account's results at Google, in Google's JSON (int64 as strings, zeros left out). */
function results(customer = CUSTOMER) {
  const C1 = rn(customer, "campaigns", "21");
  const C2 = rn(customer, "campaigns", "22");
  const G1 = rn(customer, "adGroups", "31");
  const ad = (date, network, cost, conversions) => ({
    adGroupAd: { resourceName: rn(customer, "adGroupAds", "31~41"), ad: { id: "41" } },
    adGroup: { id: "31", resourceName: G1 },
    campaign: { id: "21", resourceName: C1 },
    segments: { date, adNetworkType: network },
    metrics: { costMicros: String(cost), impressions: "100", clicks: "7", interactions: "7", ...(conversions ? { conversions, conversionsValue: conversions * 20, allConversions: conversions + 1 } : {}) },
  });
  return {
    ad_group_ad: [ad("2026-12-07", "SEARCH", 1500000, 2), ad("2026-12-07", "SEARCH_PARTNERS", 200000, 0), ad("2026-12-08", "SEARCH", 900000, 1), ad("2026-11-20", "SEARCH", 3000000, 1)],
    ad_group_ad_conversions: [
      {
        adGroupAd: { resourceName: rn(customer, "adGroupAds", "31~41"), ad: { id: "41" } },
        adGroup: { id: "31", resourceName: G1 },
        campaign: { id: "21", resourceName: C1 },
        segments: { date: "2026-12-07", adNetworkType: "SEARCH", conversionActionName: "Purchase (Visits)" },
        metrics: { allConversions: 2, allConversionsValue: 40 },
      },
      // A conversion on a day and network the ad had nothing else on.
      {
        adGroupAd: { resourceName: rn(customer, "adGroupAds", "31~41"), ad: { id: "41" } },
        adGroup: { id: "31", resourceName: G1 },
        campaign: { id: "21", resourceName: C1 },
        segments: { date: "2026-12-06", adNetworkType: "SEARCH", conversionActionName: "Lead (Visits)" },
        metrics: { allConversions: 1 },
      },
    ],
    asset_group: [
      {
        assetGroup: { id: "91", resourceName: rn(customer, "assetGroups", "91") },
        campaign: { id: "22", resourceName: C2 },
        segments: { date: "2026-12-07" },
        metrics: { costMicros: "4000000", impressions: "900", clicks: "12", conversions: 3, conversionsValue: 75 },
      },
    ],
    asset_group_conversions: [],
    campaign: [
      {
        campaign: { id: "21", resourceName: C1, advertisingChannelType: "SEARCH" },
        segments: { date: "2026-12-07" },
        metrics: { costMicros: "1700000", impressions: "200", clicks: "14", conversions: 2, searchImpressionShare: 0.42, searchBudgetLostImpressionShare: 0.31, searchRankLostImpressionShare: 0.27 },
      },
      {
        campaign: { id: "22", resourceName: C2, advertisingChannelType: "PERFORMANCE_MAX" },
        segments: { date: "2026-12-07" },
        metrics: { costMicros: "4000000", impressions: "900", clicks: "12", searchImpressionShare: 0.0999, searchRankLostImpressionShare: 0.9001 },
      },
    ],
    keyword_view: [
      {
        adGroupCriterion: { resourceName: rn(customer, "adGroupCriteria", "31~51"), criterionId: "51", keyword: { text: "fresh bread", matchType: "PHRASE" } },
        adGroup: { id: "31", resourceName: G1 },
        campaign: { id: "21", resourceName: C1 },
        segments: { date: "2026-12-07" },
        metrics: { costMicros: "1500000", impressions: "100", clicks: "7", conversions: 2, historicalQualityScore: "6", historicalCreativeQualityScore: "ABOVE_AVERAGE", historicalSearchPredictedCtr: "AVERAGE" },
      },
    ],
    search_term_view: [
      {
        searchTermView: { searchTerm: "sourdough bread near me", status: "NONE" },
        adGroup: { id: "31", resourceName: G1 },
        campaign: { id: "21", resourceName: C1 },
        segments: { date: "2026-12-07", keyword: { adGroupCriterion: rn(customer, "adGroupCriteria", "31~51"), info: { text: "fresh bread", matchType: "PHRASE" } } },
        metrics: { costMicros: "300000", impressions: "20", clicks: "2" },
      },
      {
        searchTermView: { searchTerm: "fresh bread", status: "ADDED" },
        adGroup: { id: "31", resourceName: G1 },
        campaign: { id: "21", resourceName: C1 },
        segments: { date: "2026-12-07", keyword: { adGroupCriterion: rn(customer, "adGroupCriteria", "31~51"), info: { text: "fresh bread", matchType: "PHRASE" } } },
        metrics: { costMicros: "1200000", impressions: "80", clicks: "5", conversions: 2 },
      },
    ],
  };
}

/** The fake's answers from each customer's `store`, by the days asked; `refuse(req, kind)` may answer instead. */
function routes(stores, refuse = () => null) {
  return [
    [
      (req) => req.path.endsWith("googleAds:searchStream"),
      (req) => {
        const q = req.body.query;
        const customer = /customers\/(\d+)\//.exec(req.path)[1];
        const from = /FROM (\w+)/.exec(q)[1];
        const conv = /segments\.conversion_action_name IN/.test(q);
        const kind = conv ? `${from}_conversions` : from;
        const answer = refuse(req, kind);
        if (answer) return answer;
        const [, a, b] = /segments\.date BETWEEN '([\d-]+)' AND '([\d-]+)'/.exec(q);
        const rows = (stores[customer][kind] || []).filter((r) => r.segments.date >= a && r.segments.date <= b);
        return [{ results: rows, requestId: `r-${kind}` }];
      },
    ],
  ];
}

/** An account and its mirror's rows (the campaigns, ad group, ad, asset group and keyword the results link to). */
async function account(db, customer, currency, time_zone = "Europe/London") {
  const client = await db.ga_clients.insert({ name: `Client ${customer}`, currency });
  const conn = (await db.ga_connections.first()) || (await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email }));
  const acct = await db.ga_accounts.insert({
    customer_id: customer,
    name: `Account ${customer}`,
    client: client.id,
    connection: conn.id,
    status: "ENABLED",
    currency,
    time_zone,
    reachable: true,
    mirror_full_at: new Date(NOW - HOUR).toISOString(),
  });
  const m = (table, collection, id, more = {}) => db[table].insert({ account: acct.id, customer_id: customer, resource_name: rn(customer, collection, id), google_id: id, ...more });
  const mirror = {
    c1: await m("ga_campaigns", "campaigns", "21"),
    c2: await m("ga_campaigns", "campaigns", "22"),
    g1: await m("ga_ad_groups", "adGroups", "31"),
    a1: await m("ga_ads", "adGroupAds", "31~41"),
    ag1: await m("ga_asset_groups", "assetGroups", "91"),
    k1: await m("ga_keywords", "adGroupCriteria", "31~51"),
  };
  return { acct, client, mirror };
}

const config = (g, more = {}) => ({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", conversion_columns: COLUMNS, conversion_window_days: 30, backfill_months: 0, ...more });

async function setup(t, { settings = {}, refuse, accounts = [[CUSTOMER, "GBP"]] } = {}) {
  const stores = Object.fromEntries(accounts.map(([c]) => [c, results(c)]));
  const g = await fakeGoogleAds(t, { routes: routes(stores, refuse) });
  const db = fakeDb([], tablesFor(config(g, settings)));
  const made = [];
  for (const [customer, currency] of accounts) made.push(await account(db, customer, currency));
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1 };
  const context = (more = {}) => ({ configuration: config(g, settings), log, extra, jobs: new Map(), waits: new Map(), reads_per_turn: 100, ...more });
  return { g, db, stores, made, context };
}

const ranges = (g) => g.calls.map((c) => {
  const q = c.body.query;
  return `${/FROM (\w+)/.exec(q)[1]}${/conversion_action_name IN/.test(q) ? "+conv" : ""} ${/BETWEEN '([\d-]+)' AND '([\d-]+)'/.exec(q).slice(1).join("..")}`;
});
const day = (v) => String(v).slice(0, 10);
const find = (db, table, test) => db.data[table].filter(test);

test("a first read fills the four tables, linked to the mirror, with the named conversion actions as columns", async (t) => {
  const { g, db, made, context } = await setup(t);
  const [{ acct, client, mirror }] = made;
  assert.deepEqual(await insights.sweep(db, context(), NOW), { more: true });

  // The days late conversions may change, 30 back to today on the account's clock; two searches for ads and asset groups.
  assert.deepEqual(ranges(g), [
    "ad_group_ad 2026-11-09..2026-12-08",
    "ad_group_ad+conv 2026-11-09..2026-12-08",
    "asset_group 2026-11-09..2026-12-08",
    "asset_group+conv 2026-11-09..2026-12-08",
    "campaign 2026-11-09..2026-12-08",
    "keyword_view 2026-11-09..2026-12-08",
    "search_term_view 2026-11-09..2026-12-08",
  ]);
  assert.match(g.calls[1].body.query, /segments\.conversion_action_name IN \('Purchase \(Visits\)', 'Lead \(Visits\)'\)/);

  const ads = find(db, "ga_insights", (r) => r.level === "ad");
  assert.equal(ads.length, 5, "a row per ad, day and network, and one made for a conversion alone");
  const search7 = ads.find((r) => r.day === "2026-12-07" && r.network === "SEARCH");
  assert.deepEqual(
    [search7.account, search7.client, search7.platform, search7.currency, search7.time_zone, search7.campaign, search7.ad_group, search7.ad, search7.asset_group],
    [acct.id, client.id, "google", "GBP", "Europe/London", mirror.c1.id, mirror.g1.id, mirror.a1.id, null],
  );
  assert.deepEqual([search7.campaign_id, search7.group_id, search7.ad_id], ["21", "31", "41"], "the ids the Marketing module's results carry");
  assert.deepEqual(
    [search7.cost_micros, search7.impressions, search7.clicks, search7.interactions, search7.conversions, search7.conversions_value, search7.all_conversions, search7.video_views],
    [1500000, 100, 7, 7, 2, 40, 3, 0],
  );
  assert.deepEqual([search7.conv_purchase, search7.conv_purchase_value, search7.conv_lead, search7.conv_lead_value], [2, 40, 0, 0]);
  const partners = ads.find((r) => r.day === "2026-12-07" && r.network === "SEARCH_PARTNERS");
  assert.deepEqual([partners.cost_micros, partners.conversions, partners.conv_purchase], [200000, 0, 0]);
  const leadOnly = ads.find((r) => r.day === "2026-12-06");
  assert.deepEqual([leadOnly.cost_micros, leadOnly.impressions, leadOnly.conv_lead, leadOnly.ad], [0, 0, 1, mirror.a1.id]);

  // Performance Max: by asset group, no ad, its networks together.
  const [pmax] = find(db, "ga_insights", (r) => r.level === "asset_group");
  assert.deepEqual([pmax.asset_group, pmax.campaign, pmax.ad, pmax.ad_id, pmax.group_id, pmax.network], [mirror.ag1.id, mirror.c2.id, null, null, "91", null]);
  assert.deepEqual([pmax.cost_micros, pmax.conversions, pmax.conversions_value], [4000000, 3, 75]);

  // Campaigns: impression share on Search; Display's is empty where Google gave none.
  const camp = Object.fromEntries(db.data.ga_campaign_days.map((r) => [r.campaign_id, r]));
  assert.deepEqual(
    [camp["21"].search_impression_share, camp["21"].search_budget_lost_impression_share, camp["21"].search_rank_lost_impression_share, camp["21"].display_impression_share, camp["21"].budget_limited],
    [0.42, 0.31, 0.27, null, true],
  );
  assert.deepEqual([camp["22"].search_impression_share, camp["22"].search_budget_lost_impression_share, camp["22"].budget_limited, camp["22"].channel_type], [0.0999, 0, false, "PERFORMANCE_MAX"]);

  // Keywords: the quality score as it was that day; a part Google had nothing for is empty.
  const [kw] = db.data.ga_keyword_days;
  assert.deepEqual(
    [kw.keyword, kw.ad_group, kw.campaign, kw.text, kw.match_type, kw.quality_score, kw.ad_relevance, kw.expected_ctr, kw.landing_page_experience],
    [mirror.k1.id, mirror.g1.id, mirror.c1.id, "fresh bread", "PHRASE", 6, "ABOVE_AVERAGE", "AVERAGE", null],
  );

  // Search terms, with the keyword they matched and whether they are one already.
  const terms = Object.fromEntries(db.data.ga_search_terms.map((r) => [r.search_term, r]));
  assert.deepEqual(Object.keys(terms).sort(), ["fresh bread", "sourdough bread near me"]);
  assert.deepEqual([terms["fresh bread"].status, terms["sourdough bread near me"].status], ["ADDED", "NONE"]);
  assert.deepEqual([terms["sourdough bread near me"].keyword, terms["sourdough bread near me"].keyword_id, terms["sourdough bread near me"].match_type], [mirror.k1.id, "51", "PHRASE"]);

  // The account's row: the window and the recent days read; the backfill would go on from the window's first day.
  const a = db.data.ga_accounts[0];
  assert.deepEqual([a.results_window_at, a.results_recent_at, a.results_backfill_to, a.results_problem], [new Date(NOW).toISOString(), new Date(NOW).toISOString(), "2026-11-09", null]);

  // Nothing is due again until the hour is up, and then only yesterday and today.
  g.calls.length = 0;
  assert.deepEqual(await insights.sweep(db, context(), NOW + 10 * 60 * 1000), { more: false });
  assert.equal(g.calls.length, 0);
  await insights.sweep(db, context(), NOW + HOUR);
  assert.ok(ranges(g).every((r) => r.endsWith(" 2026-12-07..2026-12-08")), ranges(g).join("; "));
  assert.equal(db.data.ga_insights.length, 6, "reading the same days again adds nothing");
});

test("restated conversions replace the old, and a day Google no longer gives is deleted; days outside the read are left", async (t) => {
  const { g, db, stores, context } = await setup(t);
  await insights.sweep(db, context(), NOW);
  const store = stores[CUSTOMER];

  // A day on: Google has added a late conversion to the 7th, and the 20th of November's ad row is gone.
  const search7 = store.ad_group_ad.find((r) => r.segments.date === "2026-12-07" && r.segments.adNetworkType === "SEARCH");
  search7.metrics = { ...search7.metrics, conversions: 3, conversionsValue: 70, allConversions: 4 };
  store.ad_group_ad_conversions[0].metrics = { allConversions: 3, allConversionsValue: 70 };
  store.ad_group_ad = store.ad_group_ad.filter((r) => r.segments.date !== "2026-11-20");
  store.keyword_view[0].metrics.historicalQualityScore = "7";
  const before = db.data.ga_insights.length;
  // A row before the window (from a backfill) is not the window's to delete.
  await db.ga_insights.insert({ account: db.data.ga_accounts[0].id, customer_id: CUSTOMER, day: "2026-10-01", row_key: `${CUSTOMER}|2026-10-01|ad|31~41|SEARCH`, level: "ad", cost_micros: 5, read_at: new Date(NOW - DAY).toISOString() });

  g.calls.length = 0;
  await insights.sweep(db, context(), NOW + DAY);
  assert.ok(ranges(g).every((r) => r.endsWith(" 2026-11-10..2026-12-09")), "the window, a day on");
  const row = db.data.ga_insights.find((r) => r.day === "2026-12-07" && r.network === "SEARCH");
  assert.deepEqual([row.conversions, row.conversions_value, row.all_conversions, row.conv_purchase, row.conv_purchase_value], [3, 70, 4, 3, 70]);
  assert.equal(row.read_at, new Date(NOW + DAY).toISOString());
  assert.equal(db.data.ga_insights.filter((r) => r.day === "2026-11-20").length, 0, "restated to nothing");
  assert.equal(db.data.ga_insights.length, before, "one row gone, the October one kept");
  assert.ok(db.data.ga_insights.some((r) => r.day === "2026-10-01"));
  assert.equal(db.data.ga_keyword_days[0].quality_score, 7);
  assert.equal(db.data.ga_keyword_days.length, 1);
});

test("a backfill a week at a time, stopped by Google's quota and gone on after a restart, misses no day and reads none twice", async (t) => {
  let blocked = true;
  // The second piece's keywords: Google's quota, until the restart.
  const refuse = (req, kind) =>
    blocked && kind === "keyword_view" && /BETWEEN '2026-10-26'/.test(req.body.query)
      ? failure(429, "RESOURCE_EXHAUSTED", [{ errorCode: { quotaError: "RESOURCE_TEMPORARILY_EXHAUSTED" }, message: "Too many requests." }])
      : null;
  const { g, db, context } = await setup(t, { settings: { backfill_months: 2, conversion_columns: "" }, refuse });
  const acct = () => db.data.ga_accounts[0];
  const ctx = context();
  await insights.sweep(db, ctx, NOW); // the window
  assert.equal(acct().results_backfill_to, "2026-11-09");
  await insights.sweep(db, ctx, NOW + 1000); // the first piece
  assert.equal(acct().results_backfill_to, "2026-11-02");
  await insights.sweep(db, ctx, NOW + 2000); // the second: stopped at its keywords
  assert.equal(acct().results_backfill_to, "2026-11-02", "not done, not moved");
  assert.match(acct().results_problem, /^waiting to go on: /);
  const done = db.data.ga_insights.length;

  // A restart: what was in memory is gone, and the piece is read again from the account's row.
  blocked = false;
  const after = context({ extra: { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1 } });
  let n = 0;
  while ((await insights.sweep(db, after, NOW + (3 + n) * 60 * 1000)).more) assert.ok(++n < 20);
  assert.equal(acct().results_backfill_to, "2026-10-09", "two months back, a day to spare");
  assert.equal(acct().results_problem, null);
  assert.equal(db.data.ga_insights.length, done, "the piece read again added nothing twice");

  const pieces = [...new Set(ranges(g).filter((r) => r.startsWith("campaign ")).map((r) => r.split(" ")[1]))];
  assert.deepEqual(pieces, [
    "2026-11-09..2026-12-08",
    "2026-11-02..2026-11-08",
    "2026-10-26..2026-11-01",
    "2026-10-19..2026-10-25",
    "2026-10-12..2026-10-18",
    "2026-10-09..2026-10-11",
  ]);
  // Every day from the floor to today is in exactly one piece.
  const days = new Set();
  for (const p of pieces) {
    const [a, b] = p.split("..");
    for (let d = a; d <= b; d = gaql.shiftDay(d, 1)) {
      assert.ok(!days.has(d), `${d} read twice`);
      days.add(d);
    }
  }
  assert.equal(days.size, (Date.parse("2026-12-08") - Date.parse("2026-10-09")) / DAY + 1);
});

test("two accounts in two currencies: each row has its account's currency and client", async (t) => {
  const OTHER = "1111111111";
  const { db, made, context } = await setup(t, { accounts: [[CUSTOMER, "GBP"], [OTHER, "EUR"]] });
  await insights.sweep(db, context(), NOW);
  for (const table of ["ga_insights", "ga_campaign_days", "ga_keyword_days", "ga_search_terms"]) {
    const rows = db.data[table];
    assert.ok(rows.length >= 2, table);
    for (const r of rows) {
      const m = made.find((x) => x.acct.id === r.account);
      assert.equal(r.currency, m.acct.currency, table);
      assert.equal(r.client, m.client.id, table);
      assert.equal(r.customer_id, m.acct.customer_id, table);
    }
  }
  const cost = (currency) => db.data.ga_insights.filter((r) => r.currency === currency).reduce((n, r) => n + r.cost_micros, 0);
  assert.equal(cost("GBP"), cost("EUR"), "the same results, kept apart");
  assert.equal(new Set(db.data.ga_insights.map((r) => r.row_key)).size, db.data.ga_insights.length, "keys are the account's");
});

test("a report Google refuses is noted and the rest read; an account the mirror has not read whole waits", async (t) => {
  const refuse = (req, kind) => (kind === "search_term_view" ? failure(400, "INVALID_ARGUMENT", [{ errorCode: { queryError: "PROHIBITED_FIELD_COMBINATION_IN_SELECT_CLAUSE" }, message: "fake: no" }]) : null);
  const { g, db, context } = await setup(t, { refuse });
  await db.ga_accounts.where({ id: db.data.ga_accounts[0].id }).update({ mirror_full_at: null });
  await insights.sweep(db, context(), NOW);
  assert.equal(g.calls.length, 0, "not before the mirror has its campaigns");

  await db.ga_accounts.where({ id: db.data.ga_accounts[0].id }).update({ mirror_full_at: new Date(NOW).toISOString() });
  await insights.sweep(db, context(), NOW);
  const a = db.data.ga_accounts[0];
  assert.match(a.results_problem, /^search terms could not be read: /);
  assert.equal(db.data.ga_search_terms.length, 0);
  assert.ok(db.data.ga_insights.length > 0 && db.data.ga_keyword_days.length > 0);
  assert.equal(a.results_window_at, new Date(NOW).toISOString(), "the read is done all the same");
});

test("what is due: the window daily, yesterday and today hourly (three-hourly at Explorer), then the backfill", () => {
  const s = settingsOf({ conversion_window_days: 7, backfill_months: 2 });
  const slow = settingsOf({ conversion_window_days: 7, backfill_months: 2, access_level: "explorer" });
  const fast = settingsOf({ conversion_window_days: 7, backfill_months: 2, access_level: "standard" });
  const acct = { time_zone: "America/Los_Angeles" };
  // 09:00 UTC is 01:00 in Los Angeles: its today is the 8th.
  assert.deepEqual(insights.due(acct, s, NOW), { what: "window", from: "2026-12-02", to: "2026-12-08" });
  const at = (ms) => new Date(ms).toISOString();
  const read = { ...acct, results_window_at: at(NOW), results_recent_at: at(NOW), results_backfill_to: "2026-12-02" };
  assert.deepEqual(insights.due(read, fast, NOW + 5 * 60 * 1000), { what: "backfill", from: "2026-11-25", to: "2026-12-01" });
  assert.deepEqual(insights.due(read, fast, NOW + HOUR), { what: "recent", from: "2026-12-07", to: "2026-12-08" });
  assert.equal(insights.due(read, slow, NOW + HOUR).what, "backfill", "Explorer: not yet");
  assert.equal(insights.due(read, slow, NOW + 3 * HOUR).what, "recent");
  assert.equal(insights.due(read, fast, NOW + DAY).what, "window");
  // The floor: two months back, a day to spare, and the last piece stops there.
  assert.equal(insights.floorOf("2026-12-08", 2), "2026-10-09");
  assert.equal(insights.floorOf("2027-03-31", 1), "2027-03-01", "no 31st of February");
  assert.deepEqual(insights.due({ ...read, results_backfill_to: "2026-10-12" }, fast, NOW + 60000), { what: "backfill", from: "2026-10-09", to: "2026-10-11" });
  assert.equal(insights.due({ ...read, results_backfill_to: "2026-10-09" }, fast, NOW + 60000), null, "done");
  assert.equal(insights.due(read, settingsOf({ backfill_months: 0, access_level: "standard" }), NOW + 60000), null, "no backfill asked for");
});

test("the settings: conversion actions as columns, the window and the backfill checked; the tables get the columns", () => {
  assert.deepEqual(conversionColumns(" purchase = Purchase (Visits) \n\nLead=Lead form"), [
    { key: "purchase", action: "Purchase (Visits)" },
    { key: "lead", action: "Lead form" },
  ]);
  assert.throws(() => conversionColumns("purchase"), /lines like purchase = /);
  assert.throws(() => conversionColumns("buy now = Purchase"), /lines like/);
  assert.throws(() => conversionColumns("a = A\na = B"), /twice/);
  assert.throws(() => settingsOf({ conversion_window_days: 91 }), /conversion_window_days must be a whole number from 1 to 90/);
  assert.throws(() => settingsOf({ backfill_months: 38 }), /backfill_months must be a whole number from 0 to 37/);
  assert.deepEqual([settingsOf({}).conversion_window_days, settingsOf({}).backfill_months, settingsOf({}).conversion_columns], [30, 13, []]);

  const fields = (cfg) => tablesFor(cfg).find((t) => t.name === "ga_insights").fields.map((f) => f.name);
  assert.deepEqual(fields({ conversion_columns: "purchase = P" }).slice(-2), ["conv_purchase", "conv_purchase_value"]);
  assert.equal(tablesFor({ conversion_columns: "not a line" }), tables, "settings that do not parse add nothing and keep the rest");
  assert.equal(tablesFor({}), tables);
});

test("every report reads fields of the pinned version, and names its resource", () => {
  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8"));
  const columns = [{ key: "purchase", action: "Purchase" }];
  for (const name of insights.ORDER) {
    const report = insights.REPORTS[name];
    const queries = [insights.reportQuery(report, "2026-12-01", "2026-12-07")];
    if (report.conversions) queries.push(insights.conversionsQuery(report, "2026-12-01", "2026-12-07", columns));
    for (const q of queries) {
      assert.match(q, new RegExp(`FROM ${report.from} WHERE .*segments\\.date BETWEEN '2026-12-01' AND '2026-12-07'$`));
      for (const f of gaql.selected(q)) assert.ok(recorded.fields[f], `${name}: ${f} is not a field of ${API_VERSION}`);
    }
  }
});
