// Help for planning (GA14.3), against the fake Google: an idea search stored per client (and found
// again, updated), a keyword forecast of a Search launch and of keywords given, a reach forecast of a
// Demand Gen launch (and none for Display), and a search refused for lack of access, said plainly:
// by the module at Explorer access without calling Google, and by Google.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const launches = require("../launches.js");
const planning = require("../planning.js");
const { settingsOf } = require("../settings.js");

const NOW = Date.parse("2026-12-09T10:00:00Z");
const M = 1e6;
const C = `customers/${CUSTOMER}`;
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });
const BRIEFS = { name: "mk_briefs", fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }] };

const IDEAS = {
  totalSize: "2",
  results: [
    {
      text: "sourdough bread",
      keywordIdeaMetrics: {
        competition: "MEDIUM", competitionIndex: "41", avgMonthlySearches: "12100", lowTopOfPageBidMicros: "310000", highTopOfPageBidMicros: "1250000",
        monthlySearchVolumes: [{ year: "2026", month: "OCTOBER", monthlySearches: "9900" }, { year: "2026", month: "NOVEMBER", monthlySearches: "14800" }],
      },
      closeVariants: ["sourdough breads"],
    },
    { text: "sourdough starter", keywordIdeaMetrics: { competition: "LOW", competitionIndex: "12", avgMonthlySearches: "6600" } },
    { text: "Sourdough Bread", keywordIdeaMetrics: { avgMonthlySearches: "1" } },
  ],
};

/** A client, its account, and a Search, a Demand Gen and a Display launch. */
async function setup(t, routes, { access_level = "standard" } = {}) {
  const g = await fakeGoogleAds(t, { routes });
  const db = fakeDb([BRIEFS]);
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP" });
  const other = await db.ga_clients.insert({ name: "Florist", currency: "GBP" });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const account = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP", time_zone: "Europe/London", reachable: true,
  });
  const brief = await db.mk_briefs.insert({ title: "Winter bread", status: "published", live_url: "https://www.example.com/winter" });
  const search = await db.ga_launches.insert({
    name: "Winter bread", client: client.id, account: account.id, type: "search", daily_budget_micros: 15 * M, bidding: "MAXIMIZE_CLICKS", max_cpc_micros: 2 * M,
    locations: [2826], languages: [1000],
  });
  const g1 = await db.ga_launch_groups.insert({ launch: search.id, name: "Sourdough" });
  const g2 = await db.ga_launch_groups.insert({ launch: search.id, name: "Rye" });
  await db.ga_launch_keywords.insert({ launch: search.id, group: g1.id, text: "sourdough bread", match_type: "PHRASE" });
  await db.ga_launch_keywords.insert({ launch: search.id, group: g1.id, text: "sourdough loaf", match_type: "EXACT" });
  await db.ga_launch_keywords.insert({ launch: search.id, group: g1.id, text: "free", match_type: "BROAD", negative: true });
  await db.ga_launch_keywords.insert({ launch: search.id, group: g2.id, text: "rye bread", match_type: "BROAD" });
  await db.ga_launch_keywords.insert({ launch: search.id, text: "cheap", match_type: "BROAD", negative: true });
  const demandGen = await db.ga_launches.insert({
    name: "Winter bread videos", client: client.id, account: account.id, type: "demand_gen", daily_budget_micros: 20 * M, bidding: "MAXIMIZE_CONVERSIONS",
    locations: [2826], languages: [1000], start_date: "2026-12-14", end_date: "2026-12-27",
  });
  const dg = await db.ga_launch_groups.insert({ launch: demandGen.id, name: "Bakers" });
  await db.ga_launch_targets.insert({ launch: demandGen.id, group: dg.id, kind: "segment", google_id: "80432", name: "Baking Supplies" });
  await db.ga_launch_targets.insert({ launch: demandGen.id, group: dg.id, kind: "segment", google_id: "80500", name: "Sports Fans", negative: true });
  await db.ga_launch_targets.insert({ launch: demandGen.id, group: dg.id, kind: "custom_segment", name: "Sourdough bakers", members: [{ type: "KEYWORD", value: "starter" }] });
  const display = await db.ga_launches.insert({ name: "Winter banners", client: client.id, account: account.id, type: "display", daily_budget_micros: 10 * M, locations: [2826] });
  const slept = [];
  const extra = { quota: new Quota(), sleep: async (ms) => void slept.push(ms), retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const configuration = { api_base_url: g.base, token_url: `${g.base}/token`, access_level, visits_actions: "purchase" };
  const context = launches.newContext(configuration, log, extra);
  const settings = settingsOf(configuration);
  const answer = async () => planning.answerSearches(db, context, settings, await launches.reachOf(db, settings, context), NOW);
  const ask = async (values) => (await db.ga_keyword_searches.insert(values)).id;
  const row = async (id) => await db.ga_keyword_searches.where({ id }).first();
  const planner = () => g.calls.filter((c) => /:generate/.test(c.path));
  return { g, db, client, other, account, brief, search, demandGen, display, slept, context, answer, ask, row, planner };
}

test("keyword ideas: from seeds and a brief's page, kept per client and market, found again updated, Google called a second apart", async (t) => {
  const s = await setup(t, [[":generateKeywordIdeas", IDEAS]]);
  const a = await s.ask({ client: s.client.id, keywords: "sourdough\nsourdough\nrye bread", brief: String(s.brief.id), locations: [2826], language: 1000 });
  const b = await s.ask({ client: s.client.id, url: "https://www.example.com/bread", locations: [2826], language: [1000] });
  const c = await s.ask({ client: s.client.id, keywords: "sourdough", network: "search_and_partners" });
  assert.deepEqual(await s.answer(), { more: false });

  const [first, second, third] = s.planner();
  assert.equal(first.path, `/v26/${C}:generateKeywordIdeas`);
  assert.deepEqual(first.body, {
    keywordAndUrlSeed: { url: "https://www.example.com/winter", keywords: ["sourdough", "rye bread"] },
    geoTargetConstants: ["geoTargetConstants/2826"],
    language: "languageConstants/1000",
    keywordPlanNetwork: "GOOGLE_SEARCH",
    includeAdultKeywords: false,
    pageSize: planning.IDEAS,
  });
  assert.deepEqual(second.body.urlSeed, { url: "https://www.example.com/bread" });
  assert.deepEqual(third.body.keywordSeed, { keywords: ["sourdough"] });
  assert.deepEqual(third.body.geoTargetConstants, [], "no locations: everywhere");
  assert.equal(third.body.language, undefined, "no language: every language");
  assert.equal(third.body.keywordPlanNetwork, "GOOGLE_SEARCH_AND_PARTNERS");
  // One call a second per customer (Keyword Planner's limit): the clock stands still here, so the
  // third waits for two.
  assert.deepEqual(s.slept, [planning.GAP_MS, 2 * planning.GAP_MS]);

  const one = await s.row(a);
  assert.equal(one.status, "done");
  assert.equal(one.account, s.account.id, "the client's account, written on the row");
  assert.equal(one.results.ideas, 2, "the same words twice are kept once");
  assert.equal(one.results.total, 2);
  assert.deepEqual(one.results.closest[0], { text: "sourdough bread", avg_monthly_searches: 12100, competition: "MEDIUM", low_bid_micros: 310000, high_bid_micros: 1250000 });
  assert.match(one.result, /^2 ideas kept in Google ads keyword ideas$/);

  // Two markets: the first two searches share one (the same locations and language), the third is another.
  const ideas = s.db.data.ga_keyword_ideas;
  assert.equal(ideas.length, 4);
  const bread = ideas.filter((i) => i.text === "sourdough bread");
  assert.deepEqual(bread.map((i) => i.market).sort(), ["locations:2826;language:1000;network:GOOGLE_SEARCH", "locations:all;language:all;network:GOOGLE_SEARCH_AND_PARTNERS"]);
  const uk = bread.find((i) => i.market.startsWith("locations:2826"));
  assert.equal(uk.search, b, "found again by the second search: updated, not added");
  assert.equal(uk.seeds, "https://www.example.com/bread");
  assert.deepEqual(
    { client: uk.client, avg: uk.avg_monthly_searches, competition: uk.competition, index: uk.competition_index, low: uk.low_bid_micros, high: uk.high_bid_micros, currency: uk.currency, language: uk.language, locations: uk.locations },
    { client: s.client.id, avg: 12100, competition: "MEDIUM", index: 41, low: 310000, high: 1250000, currency: "GBP", language: 1000, locations: [2826] },
  );
  assert.deepEqual(uk.monthly_searches, [{ month: "2026-10", searches: 9900 }, { month: "2026-11", searches: 14800 }]);
  assert.deepEqual(uk.close_variants, ["sourdough breads"]);
  assert.equal(ideas.find((i) => i.text === "sourdough starter").competition, "LOW");
  assert.equal((await s.row(c)).status, "done");
  assert.equal(s.db.data.ga_changes.length, 0, "nothing is changed at Google");
});

test("a keyword forecast: of a Search launch's keywords with its bidding, and of keywords given", async (t) => {
  const s = await setup(t, [[":generateKeywordForecastMetrics", { campaignForecastMetrics: { costMicros: "301500000", clicks: 402.6, averageCpcMicros: "748882" } }]]);
  const a = await s.ask({ kind: "forecast", launch: s.search.id });
  const b = await s.ask({ kind: "forecast", client: s.client.id, keywords: "rye bread\nspelt bread", match_type: "exact", bidding: "MANUAL_CPC", daily_budget_micros: 5 * M, max_cpc_micros: 1.2 * M, days: 7, locations: [2826] });
  const c = await s.ask({ kind: "forecast", client: s.client.id, keywords: "rye bread", bidding: "MANUAL_CPC", daily_budget_micros: 5 * M });
  const d = await s.ask({ kind: "forecast", launch: s.demandGen.id });
  await s.answer();

  const [first, second] = s.planner();
  assert.equal(s.planner().length, 2, "refused searches never reach Google");
  assert.equal(first.path, `/v26/${C}:generateKeywordForecastMetrics`);
  assert.deepEqual(first.body, {
    campaign: {
      biddingStrategy: { maximizeClicksBiddingStrategy: { dailyTargetSpendMicros: "15000000", maxCpcBidCeilingMicros: "2000000" } },
      geoTargetConstants: ["geoTargetConstants/2826"],
      languageConstants: ["languageConstants/1000"],
      adGroups: [
        { keywords: [{ text: "sourdough bread", matchType: "PHRASE" }, { text: "sourdough loaf", matchType: "EXACT" }] },
        { keywords: [{ text: "rye bread", matchType: "BROAD" }] },
      ],
    },
    // From tomorrow in the account's time zone, for 30 days.
    forecastPeriod: { startDate: "2026-12-10", endDate: "2027-01-08" },
  });
  assert.deepEqual(second.body.campaign.biddingStrategy, { manualCpcBiddingStrategy: { maxCpcBidMicros: "1200000", dailyBudgetMicros: "5000000" } });
  assert.deepEqual(second.body.campaign.adGroups, [{ keywords: [{ text: "rye bread", matchType: "EXACT" }, { text: "spelt bread", matchType: "EXACT" }] }]);
  assert.deepEqual(second.body.forecastPeriod, { startDate: "2026-12-10", endDate: "2026-12-16" });

  const one = await s.row(a);
  assert.equal(one.status, "done");
  assert.equal(one.client, s.client.id, "the launch's client");
  assert.deepEqual(one.results, {
    from: "2026-12-10", to: "2027-01-08", days: 30, keywords: 3, currency: "GBP",
    cost_micros: 301500000, clicks: 402.6, conversions: null, average_cpc_micros: 748882, average_cpa_micros: null,
  });
  assert.equal(one.result, "From 2026-12-10 to 2027-01-08: 403 clicks for 301.50 GBP, as Google forecasts");
  assert.deepEqual([(await s.row(c)).status, (await s.row(c)).problem], ["failed", "A forecast with MANUAL_CPC needs the highest cost per click"]);
  assert.deepEqual([(await s.row(d)).status, (await s.row(d)).problem], ["failed", "A keyword forecast is for a Search launch, and this one is demand_gen"]);
  assert.equal((await s.row(b)).status, "done");
});

test("a reach forecast of a Demand Gen launch, with its audience's size; none for Display, said plainly", async (t) => {
  const s = await setup(t, [
    [
      ":generateReachForecast",
      {
        reachCurve: {
          reachForecasts: [
            { costMicros: "140000000", forecast: { onTargetReach: "41000", totalReach: "52000", totalImpressions: "160000", onTargetImpressions: "120000", clicks: "800" } },
            { costMicros: "280000000", forecast: { onTargetReach: "69000", totalReach: "88000", totalImpressions: "310000", onTargetImpressions: "230000", clicks: "1500" } },
          ],
        },
        onTargetAudienceMetrics: { youtubeAudienceSize: "2100000", censusAudienceSize: "3400000" },
      },
    ],
  ]);
  const a = await s.ask({ kind: "reach", launch: s.demandGen.id });
  const b = await s.ask({ kind: "reach", launch: s.display.id });
  const c = await s.ask({ kind: "reach", launch: s.demandGen.id, conversion_rate: 0.03 });
  const d = await s.ask({ kind: "reach", launch: s.demandGen.id, conversion_rate: 3 });
  await s.answer();

  const [first, second] = s.planner();
  assert.equal(s.planner().length, 2);
  assert.equal(first.path, `/v26/${C}:generateReachForecast`);
  assert.deepEqual(first.body, {
    // The launch's own days, its daily budget for each.
    campaignDuration: { dateRange: { startDate: "2026-12-14", endDate: "2026-12-27" } },
    currencyCode: "GBP",
    plannedProducts: [{ plannableProductCode: "DEMAND_GEN_MAX_CLICKS", budgetMicros: "280000000" }],
    targeting: { plannableLocationIds: ["2826"], audienceTargeting: { userInterest: [{ userInterestCategory: `${C}/userInterests/80432` }] } },
  });
  // Bidding for conversions, with a conversion rate: Google forecasts conversions.
  assert.deepEqual(second.body.plannedProducts, [{ plannableProductCode: "DEMAND_GEN_MAX_CONVERSIONS", budgetMicros: "280000000", conversionRate: 0.03 }]);

  const one = await s.row(a);
  assert.equal(one.status, "done");
  assert.deepEqual(one.results.audience_size, { youtube: 2100000, census: 3400000 });
  assert.deepEqual(one.results.forecast, { cost_micros: 280000000, on_target_reach: 69000, total_reach: 88000, impressions: 310000, on_target_impressions: 230000, clicks: 1500, conversions: null });
  assert.deepEqual([one.results.days, one.results.segments, one.results.budget_micros, one.results.curve.length], [14, 1, 280000000, 2]);
  assert.equal(one.result, "From 2026-12-14 to 2026-12-27: about 69000 people of the audience reached, of 2100000 on YouTube, as Google forecasts");
  assert.deepEqual([(await s.row(b)).status, (await s.row(b)).problem], ["failed", "Google gives no reach forecast for a Display campaign: its reach planner plans Demand Gen and video campaigns only"]);
  assert.match((await s.row(d)).problem, /^The conversion rate is a fraction between 0 and 1/);
  assert.equal((await s.row(c)).status, "done");
});

test("a search refused for lack of access, said plainly: by the module at Explorer without calling Google, and by Google", async (t) => {
  const explorer = await setup(t, [[":generate", IDEAS]], { access_level: "explorer" });
  const a = await explorer.ask({ client: explorer.client.id, keywords: "sourdough" });
  const b = await explorer.ask({ kind: "reach", launch: explorer.demandGen.id });
  await explorer.answer();
  assert.equal(explorer.g.calls.length, 0, "Google is not called");
  const one = await explorer.row(a);
  assert.equal(one.status, "failed");
  assert.match(one.problem, /^Keyword Planner needs Basic or Standard access, and the module's access level is explorer, which Google refuses it\. Apply for Basic access/);
  assert.match((await explorer.row(b)).problem, /^The reach planner needs Basic or Standard access/);

  // The setting says Basic, but Google refuses the project: Google's words and what to do, not tried again.
  const denied = [{ errorCode: { authorizationError: "SERVICE_ACCESS_DENIED" }, message: "The developer must have the appropriate access level to access this service." }];
  const basic = await setup(t, [[":generateKeywordIdeas", failure(403, "PERMISSION_DENIED", denied)]], { access_level: "basic" });
  const c = await basic.ask({ client: basic.client.id, keywords: "sourdough" });
  await basic.answer();
  assert.equal(basic.planner().length, 1, "not tried again");
  const two = await basic.row(c);
  assert.equal(two.status, "failed");
  assert.match(two.problem, /The developer must have the appropriate access level.*Explorer has no Keyword Planner\): it needs Basic access.*authorizationError\.SERVICE_ACCESS_DENIED/);
  assert.equal(basic.db.data.ga_keyword_ideas.length, 0);

  // What Google answered the hand check at Explorer (the setting saying Basic): a code v26 calls
  // deprecated, said with the same advice and not tried again.
  const notApproved = [{ errorCode: { authorizationError: "DEVELOPER_TOKEN_NOT_APPROVED" }, message: "This method is not allowed for use with explorer access. Please apply for basic or standard access." }];
  const real = await setup(t, [[":generateReachForecast", failure(403, "PERMISSION_DENIED", notApproved)]], { access_level: "basic" });
  const d = await real.ask({ kind: "reach", launch: real.demandGen.id });
  await real.answer();
  assert.equal(real.g.calls.filter((c) => c.path.endsWith(":generateReachForecast")).length, 1, "not tried again");
  const three = await real.row(d);
  assert.equal(three.status, "failed");
  assert.match(three.problem, /not allowed for use with explorer access.*Explorer has no Keyword Planner or reach planner\): it needs Basic access.*authorizationError\.DEVELOPER_TOKEN_NOT_APPROVED/);
});

test("a search Google's quota stops waits and goes on; one that is wrong is refused without calling Google", async (t) => {
  let busy = true;
  const quota = [{ errorCode: { quotaError: "RESOURCE_TEMPORARILY_EXHAUSTED" }, message: "Too many requests.", details: { quotaErrorDetails: { rateScope: "ACCOUNT", rateName: "Keyword Planner", retryDelay: "1s" } } }];
  const s = await setup(t, [[":generateKeywordIdeas", () => (busy ? failure(429, "RESOURCE_EXHAUSTED", quota) : IDEAS)]]);
  const a = await s.ask({ client: s.client.id, keywords: "sourdough" });
  const bad = [
    [{ client: s.client.id }, "Give seed keywords, a landing page or a brief to find ideas from"],
    [{ client: s.client.id, keywords: Array.from({ length: 21 }, (_, i) => `bread ${i}`).join("\n") }, "Give at most 20 seed keywords, not 21"],
    [{ client: s.client.id, keywords: "bread", language: [1000, 1001] }, "Keyword ideas are for one language: give one, or none for every language"],
    [{ client: s.client.id, keywords: "bread", locations: ["UK"] }, 'Locations are Google\'s ids, whole numbers like 2826, not "UK"'],
    [{ client: s.client.id, url: "ftp://www.example.com/" }, "The landing page must start with https://"],
    [{ client: s.client.id, keywords: "bread", launch: s.search.id }, "Ideas come from seed keywords, a landing page or a brief, not a launch: a launch is for a forecast"],
    [{ client: s.other.id, keywords: "bread" }, "The module does not read an account for this search: it needs a client with an account, an enabled connection, and to be open"],
    [{ client: s.other.id, account: s.account.id, keywords: "bread" }, "The account is another client's"],
    [{ kind: "audience", client: s.client.id }, 'A search is for ideas, a forecast or reach, not "audience"'],
  ];
  const ids = [];
  for (const [values] of bad) ids.push(await s.ask(values));
  await s.answer();
  const waiting = await s.row(a);
  assert.equal(waiting.status, "wanted");
  assert.match(waiting.problem, /^Waiting to go on: Too many requests\./);
  for (const [i, [, problem]] of bad.entries()) assert.deepEqual([(await s.row(ids[i])).status, (await s.row(ids[i])).problem], ["failed", problem]);
  const calls = s.planner().length;
  assert.equal(calls, 2, "only the good search reached Google (tried twice)");

  // Not before its wait; then it goes on.
  busy = false;
  await s.answer();
  assert.equal(s.planner().length, calls, "waits five minutes");
  await planning.answerSearches(s.db, s.context, settingsOf({ ...s.context.configuration }), await launches.reachOf(s.db, settingsOf(s.context.configuration), s.context), NOW + 6 * 60 * 1000);
  assert.equal((await s.row(a)).status, "done");
  assert.equal((await s.row(a)).problem, null);
});

test("the service launches answers keyword searches: a new one is heard, and a pass answers it", async (t) => {
  const s = await setup(t, [[":generateKeywordIdeas", IDEAS]]);
  assert.equal(launches.heard(s.context, "ga_keyword_searches", { row: { id: 1, status: "wanted" } }), true);
  assert.equal(launches.heard(s.context, "ga_keyword_searches", { row: { id: 1, status: "done" } }), false);
  assert.equal(launches.heard(s.context, "ga_keyword_searches", { own: true, row: { id: 1, status: "wanted" } }), false);
  const a = await s.ask({ client: s.client.id, keywords: "sourdough" });
  // The launches are drafts with problems: their reviews are written on them, and nothing is logged as an error.
  await launches.pass(s.db, s.context, NOW);
  assert.equal((await s.row(a)).status, "done");
  assert.equal(s.db.data.ga_keyword_ideas.length, 2);
});
