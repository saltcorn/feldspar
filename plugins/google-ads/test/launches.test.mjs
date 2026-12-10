// Launches (GA8.8): a valid Search launch and the operations that would make it, each with fields of
// the pinned version; Google's character limits; each of the client's limits and the other checks
// before anything is sent; a keyword that is another client's brand; a brief holding a launch; and
// Check with Google, against the fake Google, with Google's objections and a policy finding written
// on the rows they concern from a recorded validateOnly answer.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const launches = require("../launches.js");
const tracking = require("../tracking.js");
const { settingsOf, API_VERSION } = require("../settings.js");

const NOW = Date.parse("2026-12-09T10:00:00Z");
const TODAY = "2026-12-09";
const M = 1e6;
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });
const BRIEFS = { name: "mk_briefs", fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }] };
const SETTINGS = settingsOf({ access_level: "standard", visits_actions: "purchase" });

/** A client with limits, its account, another client with brand terms, and a valid Search launch. */
async function setup({ db = fakeDb([BRIEFS]) } = {}) {
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", daily_budget_limit_micros: 50 * M, monthly_spend_limit_micros: 1000 * M, brand_terms: "Roadrunner Bakery" });
  const rival = await db.ga_clients.insert({ name: "Acme", currency: "GBP", brand_terms: "Acme\nWile E. Coyote" });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const account = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP",
    time_zone: "Europe/London", reachable: true, auto_tagging: true,
  });
  await db.ga_conversion_actions.insert({
    account: account.id, customer_id: CUSTOMER, resource_name: `customers/${CUSTOMER}/conversionActions/81`, google_id: "81",
    name: "purchase", type: "UPLOAD_CLICKS", status: "ENABLED", category: "PURCHASE", primary_for_goal: true,
  });
  const brief = await db.mk_briefs.insert({ title: "Winter bread", status: "published", live_url: "https://bakery.example/winter" });
  const list = await db.ga_negative_lists.insert({ name: "Jobs", client: null, keywords: 'jobs\n"bakery jobs"\n[careers]' });
  const launch = await db.ga_launches.insert({
    name: "Winter bread", client: client.id, account: account.id, type: "search", goal: "sales", daily_budget_micros: 20 * M,
    bidding: "MAXIMIZE_CONVERSIONS", target_cpa_micros: 8 * M, locations: [2826], excluded_locations: [1006886], languages: [1000],
    start_date: "2026-12-14", end_date: "2027-01-31", ad_schedule: [{ day: "MONDAY", from: 9, to: 17 }], eu_political_ads: false,
    negative_lists: [list.id],
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Sourdough" });
  const ad = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, name: "Sourdough 1",
    headlines: [{ text: "Fresh Sourdough Daily", pin: 1 }, "Baked Every Morning", "Order Online Today", "Free Local Delivery"],
    descriptions: ["Slow-fermented loaves from our ovens to your table.", "Order by 8pm for delivery tomorrow morning."],
    path1: "bread", path2: "sourdough", brief: String(brief.id),
  });
  const kw = async (more) => await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, ...more });
  const keywords = [
    await kw({ text: "sourdough bread", match_type: "PHRASE" }),
    await kw({ text: "buy sourdough", match_type: "EXACT" }),
    await kw({ text: "free", match_type: "BROAD", negative: true }),
    await db.ga_launch_keywords.insert({ launch: launch.id, group: null, text: "recipe", match_type: "PHRASE", negative: true }),
  ];
  const as = async (more) => await db.ga_launch_assets.insert({ launch: launch.id, ...more });
  const assets = [
    await as({ kind: "sitelink", text: "Our Bread", description1: "Sourdough, rye and spelt", description2: "Baked fresh every day", brief: String(brief.id) }),
    await as({ kind: "sitelink", text: "Delivery", final_url: "https://bakery.example/delivery" }),
    await as({ kind: "callout", text: "Free Delivery" }),
    await as({ kind: "callout", text: "Organic Flour" }),
    await as({ kind: "structured_snippet", header: "Types", snippet_values: ["Sourdough", "Rye", "Spelt"] }),
    await as({ kind: "business_name", text: "Roadrunner Bakery" }),
  ];
  return { db, client, rival, conn, account, brief, list, launch, group, ad, keywords, assets };
}

const reviewOf = async (db, launch) => {
  const row = await db.ga_launches.where({ id: launch.id }).first();
  const model = await launches.load(db, SETTINGS, row, NOW);
  return { model, result: launches.review(model) };
};
const errors = (result) => launches.errorsIn(result.problems).map((p) => `${p.table}.${p.field}: ${p.message}`);
const messages = (result, severity) => result.problems.filter((p) => p.severity === severity).map((p) => p.message);

test("a valid Search launch: no errors, and the operations that make it, all paused, with Visits' suffix", async () => {
  const { db, launch, group, ad, keywords, assets, list } = await setup();
  const { model, result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result), []);
  assert.deepEqual(messages(result, "warning"), ["A headline is pinned: Google has fewer ways to combine the ad, which lowers its ad strength"]);
  assert.equal(result.held, null);
  assert.equal(result.suffix, tracking.suffixFor("SEARCH"));
  assert.equal(result.urls.get(`ga_launch_ads:${ad.id}`), "https://bakery.example/winter", "the brief's live page");

  const { operations, about } = launches.operationsOf(model, result);
  const kinds = operations.map((op) => Object.keys(op)[0].replace(/Operation$/, ""));
  assert.deepEqual(kinds, [
    "campaignBudget", "campaign",
    "campaignCriterion", "campaignCriterion", "campaignCriterion", "campaignCriterion", // a location, an excluded one, a language, the hours
    "campaignCriterion", // the campaign's negative
    "sharedSet", "sharedCriterion", "sharedCriterion", "sharedCriterion", "campaignSharedSet",
    "adGroup",
    "adGroupCriterion", "adGroupCriterion", "adGroupCriterion",
    "adGroupAd",
    "asset", "campaignAsset", "asset", "campaignAsset", "asset", "campaignAsset", "asset", "campaignAsset", "asset", "campaignAsset", "asset", "campaignAsset",
  ]);
  const c = `customers/${CUSTOMER}`;
  assert.deepEqual(operations[0].campaignBudgetOperation.create, {
    resourceName: `${c}/campaignBudgets/-1`, name: `Winter bread (launch ${launch.id})`, amountMicros: "20000000", deliveryMethod: "STANDARD", period: "DAILY", explicitlyShared: false,
  });
  assert.deepEqual(operations[1].campaignOperation.create, {
    resourceName: `${c}/campaigns/-2`,
    name: "Winter bread",
    status: "PAUSED",
    advertisingChannelType: "SEARCH",
    campaignBudget: `${c}/campaignBudgets/-1`,
    networkSettings: { targetGoogleSearch: true, targetSearchNetwork: false, targetContentNetwork: false, targetPartnerSearchNetwork: false },
    geoTargetTypeSetting: { positiveGeoTargetType: "PRESENCE", negativeGeoTargetType: "PRESENCE" },
    maximizeConversions: { targetCpaMicros: "8000000" },
    finalUrlSuffix: tracking.SUFFIX,
    containsEuPoliticalAdvertising: "DOES_NOT_CONTAIN_EU_POLITICAL_ADVERTISING",
    startDateTime: "2026-12-14 00:00:00",
    endDateTime: "2027-01-31 23:59:59",
  });
  assert.deepEqual(operations.slice(2, 7).map((o) => o.campaignCriterionOperation.create), [
    { campaign: `${c}/campaigns/-2`, location: { geoTargetConstant: "geoTargetConstants/2826" } },
    { campaign: `${c}/campaigns/-2`, negative: true, location: { geoTargetConstant: "geoTargetConstants/1006886" } },
    { campaign: `${c}/campaigns/-2`, language: { languageConstant: "languageConstants/1000" } },
    { campaign: `${c}/campaigns/-2`, adSchedule: { dayOfWeek: "MONDAY", startHour: 9, startMinute: "ZERO", endHour: 17, endMinute: "ZERO" } },
    { campaign: `${c}/campaigns/-2`, negative: true, keyword: { text: "recipe", matchType: "PHRASE" } },
  ]);
  // The agency's negative list, made in the account as a shared list, Google's notation read.
  assert.deepEqual(operations[7].sharedSetOperation.create, { resourceName: `${c}/sharedSets/-3`, name: "Jobs", type: "NEGATIVE_KEYWORDS" });
  assert.deepEqual(operations.slice(8, 11).map((o) => o.sharedCriterionOperation.create.keyword), [
    { text: "jobs", matchType: "BROAD" },
    { text: "bakery jobs", matchType: "PHRASE" },
    { text: "careers", matchType: "EXACT" },
  ]);
  assert.equal(operations[12].adGroupOperation.create.status, "PAUSED");
  assert.equal(operations[12].adGroupOperation.create.cpcBidMicros, undefined, "no bid but with manual bidding");
  assert.deepEqual(operations[15].adGroupCriterionOperation.create, { adGroup: `${c}/adGroups/-4`, status: "ENABLED", keyword: { text: "free", matchType: "BROAD" }, negative: true });
  assert.deepEqual(operations[16].adGroupAdOperation.create, {
    adGroup: `${c}/adGroups/-4`,
    status: "PAUSED",
    ad: {
      finalUrls: ["https://bakery.example/winter"],
      responsiveSearchAd: {
        headlines: [{ text: "Fresh Sourdough Daily", pinnedField: "HEADLINE_1" }, { text: "Baked Every Morning" }, { text: "Order Online Today" }, { text: "Free Local Delivery" }],
        descriptions: [{ text: "Slow-fermented loaves from our ovens to your table." }, { text: "Order by 8pm for delivery tomorrow morning." }],
        path1: "bread",
        path2: "sourdough",
      },
    },
  });
  assert.deepEqual(operations[17].assetOperation.create, {
    resourceName: `${c}/assets/-5`, sitelinkAsset: { linkText: "Our Bread", description1: "Sourdough, rye and spelt", description2: "Baked fresh every day" }, finalUrls: ["https://bakery.example/winter"],
  });
  assert.deepEqual(operations[18].campaignAssetOperation.create, { campaign: `${c}/campaigns/-2`, asset: `${c}/assets/-5`, fieldType: "SITELINK" });
  assert.deepEqual(operations[25].assetOperation.create.structuredSnippetAsset, { header: "Types", values: ["Sourdough", "Rye", "Spelt"] });
  assert.deepEqual(operations[28].campaignAssetOperation.create.fieldType, "BUSINESS_NAME");

  // Each operation knows its row, for Google's objections.
  assert.deepEqual(about[12], { table: "ga_launch_groups", id: group.id });
  assert.deepEqual(about[16], { table: "ga_launch_ads", id: ad.id });
  assert.deepEqual(about[6], { table: "ga_launch_keywords", id: keywords[3].id });
  assert.deepEqual(about[18], { table: "ga_launch_assets", id: assets[0].id });
  assert.deepEqual(about[7], { table: "ga_launches", id: launch.id }, `the list ${list.name} is the launch's`);

  // The account's own list of the same name is used as it is.
  const again = launches.operationsOf(model, result, { sharedSets: new Map([["Jobs", `${c}/sharedSets/77`]]) }).operations;
  assert.ok(!again.some((o) => o.sharedSetOperation || o.sharedCriterionOperation));
  assert.deepEqual(again.find((o) => o.campaignSharedSetOperation).campaignSharedSetOperation.create.sharedSet, `${c}/sharedSets/77`);

  // Other bidding.
  const bid = (more) => launches.operationsOf({ ...model, launch: { ...model.launch, ...more } }, result).operations[1].campaignOperation.create;
  assert.deepEqual(bid({ bidding: "MAXIMIZE_CONVERSION_VALUE", target_cpa_micros: null, target_roas: 4 }).maximizeConversionValue, { targetRoas: 4 });
  assert.deepEqual(bid({ bidding: "MAXIMIZE_CLICKS", target_cpa_micros: null, max_cpc_micros: 2 * M }).targetSpend, { cpcBidCeilingMicros: "2000000" });
  const manual = launches.operationsOf({ ...model, launch: { ...model.launch, bidding: "MANUAL_CPC", target_cpa_micros: null, max_cpc_micros: 1500000 } }, result).operations;
  assert.deepEqual(manual[1].campaignOperation.create.manualCpc, { enhancedCpcEnabled: false });
  assert.equal(manual.find((o) => o.adGroupOperation).adGroupOperation.create.cpcBidMicros, "1500000");
  assert.equal(bid({ eu_political_ads: true }).containsEuPoliticalAdvertising, "CONTAINS_EU_POLITICAL_ADVERTISING");
  assert.equal(bid({ search_partners: true, location_presence: "presence_or_interest" }).networkSettings.targetSearchNetwork, true);
});

test("the operations name only fields of the pinned version", async () => {
  const { db, launch } = await setup();
  const { model, result } = await reviewOf(db, launch);
  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8")).fields;
  const snake = (s) => s.replace(/[A-Z]/g, (ch) => `_${ch.toLowerCase()}`);
  const walk = (prefix, body, out) => {
    for (const [k, v] of Object.entries(body)) {
      const path = `${prefix}.${snake(k)}`;
      out.push(path);
      if (v && typeof v === "object" && !Array.isArray(v) && path.split(".").length < 4) walk(path, v, out);
    }
    return out;
  };
  const uploads = new Map();
  const { operations } = launches.operationsOf(model, result, { uploads });
  const paths = new Set();
  for (const op of operations) {
    const [key, body] = Object.entries(op)[0];
    for (const p of walk(snake(key.replace(/Operation$/, "")), body.create, [])) paths.add(p);
  }
  for (const p of paths) assert.ok(recorded[p], p);
  assert.ok(paths.has("campaign.contains_eu_political_advertising"));
  assert.ok(paths.has("ad_group_ad.ad.responsive_search_ad.headlines"));
});

test("Google's character limits: headlines, descriptions, paths, pins, wide characters and keywords", async () => {
  assert.equal(launches.widthOf("Sourdough"), 9);
  assert.equal(launches.widthOf("パン屋"), 6, "a Japanese character counts as two");
  assert.equal(launches.widthOf("빵집 bread"), 10);
  const { db, launch, group, ad } = await setup();
  await db.ga_launch_ads.where({ id: ad.id }).update({
    headlines: ["Fresh Sourdough Delivered To Your Door", "毎朝焼きたての天然酵母パンをお届けします", "Fresh Sourdough Delivered To Your Door"],
    descriptions: ["Good bread."],
    path1: "a-very-long-path-part",
    path2: null,
  });
  const second = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, final_url: "https://bakery.example/?utm_source=x",
    headlines: [{ text: "One", pin: 1 }, { text: "Two", pin: 1 }, { text: "Three", pin: 1 }, { text: "Four", pin: 4 }],
    descriptions: ["Fine bread for all.", "Ordered by eight."],
    path2: "rye",
  });
  const third = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, final_url: "https://bakery.example/",
    headlines: [{ text: "One", pin: 1 }, { text: "Two", pin: 1 }, { text: "Three", pin: 1 }],
    descriptions: [{ text: "Fine bread for all.", pin: 1 }, { text: "Ordered by eight.", pin: 1 }],
  });
  await db.ga_launch_ads.insert({ launch: launch.id, group: group.id, final_url: "https://bakery.example/", headlines: ["A", "B", "C"], descriptions: ["D d", "E e"] });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "bread, rolls & cakes!", match_type: "BROAD" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "one two three four five six seven eight nine ten eleven", match_type: "EXACT" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "[sourdough]", match_type: "EXACT" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: null, text: "loaves", match_type: "PHRASE" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "loaves", match_type: "FUZZY" });
  const { result } = await reviewOf(db, launch);
  const e = errors(result);
  const has = (re) => assert.ok(e.some((x) => re.test(x)), `${re}\n${e.join("\n")}`);
  has(/ga_launch_groups\.null: An ad group has at most 3 responsive search ads/);
  has(/ga_launch_ads\.headlines: "Fresh Sourdough Delivered To Your Door" is 38 characters as Google counts them: a headline has at most 30/);
  has(/ga_launch_ads\.headlines: "毎朝焼きたての天然酵母パンをお届けします" is 40 characters/);
  has(/ga_launch_ads\.headlines: "Fresh Sourdough Delivered To Your Door" is there twice/);
  has(/ga_launch_ads\.descriptions: A responsive search ad needs at least 2 descriptions; it has 1/);
  has(/ga_launch_ads\.path1: A path is at most 15 characters; "a-very-long-path-part" is 21/);
  has(/ga_launch_ads\.path2: Path 2 needs path 1/);
  has(/ga_launch_ads\.headlines: A headline is pinned to position 1, 2 or 3/);
  has(/ga_launch_ads\.final_url: Take utm_source out of the final URL/);
  has(/ga_launch_ads\.headlines: Not every position can be filled: headline position 2 has no pinned headline/);
  has(/ga_launch_keywords\.text: Google takes none of "," and "!" in a keyword/);
  has(/ga_launch_keywords\.text: A keyword is at most 10 words/);
  has(/ga_launch_keywords\.text: Give the match type in its column/);
  has(/ga_launch_keywords\.group: A keyword belongs to an ad group; only a negative can be the whole campaign's/);
  has(/ga_launch_keywords\.match_type: The match type is EXACT, PHRASE or BROAD/);
  // Each problem names its row.
  assert.ok(result.problems.some((p) => p.table === "ga_launch_ads" && p.id === second.id && p.field === "path2"));
  assert.ok(!result.problems.some((p) => p.id === third.id && p.field === "descriptions" && p.severity === "error"), "two descriptions pinned to 1 fill position 1; position 2 may stay empty");
  // Assets.
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Free delivery on every order over ten" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "structured_snippet", header: "Breads", snippet_values: ["Rye"] });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "sitelink", text: "Cakes", description1: "Only one line" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "banner" });
  const after = errors((await reviewOf(db, launch)).result);
  for (const re of [/A callout is at most 25 characters/, /The header is one of Google's: Amenities, Brands/, /A structured snippet has 3 to 10 values; it has 1/, /A sitelink has both lines or neither/, /A sitelink needs a final URL/, /The kind is one of sitelink/]) {
    assert.ok(after.some((x) => re.test(x)), `${re}`);
  }
});

test("the client's limits and the other checks before anything is sent", async () => {
  const { db, client, account, launch } = await setup();
  const errs = async (more, clientMore, accountMore) => {
    await db.ga_launches.where({ id: launch.id }).update(more);
    if (clientMore) await db.ga_clients.where({ id: client.id }).update(clientMore);
    if (accountMore) await db.ga_accounts.where({ id: account.id }).update(accountMore);
    return errors((await reviewOf(db, launch)).result);
  };
  const base = await db.ga_launches.where({ id: launch.id }).first();
  const reset = async () => {
    await db.ga_launches.where({ id: launch.id }).update(Object.fromEntries(Object.entries(base).filter(([k]) => k !== "id")));
    await db.ga_clients.where({ id: client.id }).update({ currency: "GBP", daily_budget_limit_micros: 50 * M, monthly_spend_limit_micros: 1000 * M });
    await db.ga_accounts.where({ id: account.id }).update({ currency: "GBP", auto_tagging: true, status: "ENABLED" });
  };

  // The daily limit.
  assert.deepEqual(await errs({ daily_budget_micros: 60 * M }), [
    "ga_launches.daily_budget_micros: The daily budget of 60.00 GBP is over Bakery's limit of 50.00 GBP",
    "ga_launches.daily_budget_micros: In December 2026 the campaign could spend up to 1,080.00 GBP: over Bakery's monthly limit of 1,000.00 GBP",
    "ga_launches.daily_budget_micros: In January 2027 the campaign could spend up to 1,824.00 GBP: over Bakery's monthly limit of 1,000.00 GBP",
  ]);
  await reset();
  // The monthly limit: 18 days of December at 20, and what was spent this month; January is 30.4 days at most.
  assert.deepEqual(launches.spendByMonth(base, TODAY), [{ month: "2026-12", most: 360 * M }, { month: "2027-01", most: 608 * M }]);
  assert.deepEqual(launches.spendByMonth({ daily_budget_micros: 10 * M }, TODAY), [{ month: "2026-12", most: 230 * M }, { month: "2027-01", most: 304 * M }], "no end: this month and the next");
  await db.ga_campaign_days.insert({ account: account.id, client: client.id, day: "2026-12-02", row_key: "a", cost_micros: 500 * M, currency: "GBP" });
  await db.ga_campaign_days.insert({ account: account.id, client: client.id, day: "2026-11-30", row_key: "b", cost_micros: 900 * M, currency: "GBP" });
  assert.deepEqual(await errs({ daily_budget_micros: 40 * M }), [
    "ga_launches.daily_budget_micros: In December 2026 the campaign could spend up to 720.00 GBP, and 500.00 GBP has been spent already: over Bakery's monthly limit of 1,000.00 GBP",
    "ga_launches.daily_budget_micros: In January 2027 the campaign could spend up to 1,216.00 GBP: over Bakery's monthly limit of 1,000.00 GBP",
  ]);
  await reset();
  // The currency.
  assert.deepEqual(await errs({}, null, { currency: "EUR" }), [
    "ga_launches.account: Bakery's limits are in GBP, and the account spends EUR: the limits cannot be applied, so nothing may be launched from it",
  ]);
  await reset();
  assert.deepEqual(await errs({}, { currency: null }), ["ga_launches.client: Bakery's limits have no currency: give the client one"]);
  await reset();
  // The schedule.
  assert.deepEqual(await errs({ start_date: "2026-12-08" }), ["ga_launches.start_date: The launch starts in the past: give a later start, or none to start when it is turned on"]);
  assert.deepEqual(await errs({ start_date: "2026-12-20", end_date: "2026-12-19" }), ["ga_launches.end_date: The launch ends before it starts"]);
  assert.deepEqual(await errs({ start_date: "2026-12-32", end_date: null }), ["ga_launches.start_date: The start is a day, YYYY-MM-DD"]);
  await reset();
  // Conversion bidding with no conversion action to bid on.
  await db.ga_conversion_actions.where({ name: "purchase" }).update({ primary_for_goal: false });
  assert.deepEqual(await errs({}), ["ga_launches.bidding: It bids on conversions, but the account has no enabled primary conversion action to bid on: make one primary, or bid for clicks"]);
  assert.deepEqual(await errs({ bidding: "MAXIMIZE_CLICKS", target_cpa_micros: null }), [], "bidding for clicks needs none");
  await db.ga_conversion_actions.where({ name: "purchase" }).update({ primary_for_goal: true });
  await reset();
  // Visits' tagging, the kind of campaign, Google's question, and an account that cannot run it.
  assert.deepEqual(await errs({}, null, { auto_tagging: false }), [
    "ga_launches.account: The account's auto-tagging is off, so Visits could not send its conversions: turn it on (Google ads tracking fixes)",
  ]);
  await reset();
  assert.deepEqual(await errs({ type: "app" }), ["ga_launches.type: App campaigns are not launched here: every ad sends people to a landing page"]);
  assert.deepEqual(await errs({ type: "video" }), ["ga_launches.type: Video launches come in a later version of the module: search, display, performance_max or demand_gen for now"]);
  await reset();
  assert.deepEqual(await errs({ eu_political_ads: null }), ["ga_launches.eu_political_ads: Say whether it is political advertising aimed at the European Union: Google asks it of every new campaign"]);
  await reset();
  assert.deepEqual(await errs({ bidding: "MAXIMIZE_CONVERSION_VALUE" }), ["ga_launches.target_cpa_micros: A target cost per conversion goes with MAXIMIZE_CONVERSIONS"]);
  assert.deepEqual(await errs({ bidding: "MANUAL_CPC", target_cpa_micros: null }), ["ga_launch_groups.max_cpc_micros: With MANUAL_CPC, the ad group needs a bid, or the launch a highest cost per click"]);
  await reset();
  assert.deepEqual(await errs({ daily_budget_micros: 20005000, locations: [] }), [
    "ga_launches.daily_budget_micros: A budget is whole hundredths of the currency (micros ending in 0000)",
    "ga_launches.locations: The campaign needs locations: Google's geo target constant ids, like [2826] for the United Kingdom",
  ]);
  await reset();
  // A sales campaign bidding for clicks is a warning, not an error.
  await db.ga_launches.where({ id: launch.id }).update({ bidding: "MAXIMIZE_CLICKS", target_cpa_micros: null });
  assert.match(messages((await reviewOf(db, launch)).result, "warning").join("\n"), /A sales campaign that bids for clicks/);
});

test("a keyword with another client's brand is a warning; one's own brand, a negative or a common word is not", async () => {
  const { db, launch, group } = await setup();
  const kw = async (text, more = {}) => await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text, match_type: "PHRASE", ...more });
  const acme = await kw("acme sourdough");
  await kw("wile e coyote bread");
  await kw("roadrunner bakery sourdough");
  await kw("acme", { negative: true });
  await kw("acmes bread");
  const { result } = await reviewOf(db, launch);
  const clashes = result.problems.filter((p) => /brand term/.test(p.message));
  assert.deepEqual(clashes.map((p) => [p.severity, p.table, p.message]), [
    ["warning", "ga_launch_keywords", `"acme sourdough" matches Acme's brand term "Acme": two of the agency's clients would bid against each other`],
    ["warning", "ga_launch_keywords", `"wile e coyote bread" matches Acme's brand term "Wile E. Coyote": two of the agency's clients would bid against each other`],
  ]);
  assert.equal(clashes[0].id, acme.id);
  assert.deepEqual(errors(result), [], "a warning does not stop the launch");
  assert.deepEqual(launches.brandClashes("bakery", [{ name: "Bakery", brand_terms: "Roadrunner Bakery" }]), [], "a common word that is only part of a term");
});

test("a brief not published holds the launch; published, its live page is the final URL", async () => {
  const { db, launch, brief, ad } = await setup();
  await db.mk_briefs.where({ id: brief.id }).update({ status: "building", live_url: null });
  let { result } = await reviewOf(db, launch);
  assert.equal(result.held, 'The landing page of the brief "Winter bread" is not published yet (building)');
  assert.deepEqual(errors(result), []);
  await db.mk_briefs.where({ id: brief.id }).update({ status: "retired" });
  ({ result } = await reviewOf(db, launch));
  assert.ok(errors(result).includes('ga_launch_ads.brief: The brief "Winter bread" is retired: choose another'));
  await db.ga_launch_ads.where({ id: ad.id }).update({ brief: null, final_url: null });
  await db.mk_briefs.where({ id: brief.id }).update({ status: "published", live_url: "https://bakery.example/winter" });
  ({ result } = await reviewOf(db, launch));
  assert.ok(errors(result).includes("ga_launch_ads.final_url: The ad needs a final URL, or a brief to take it from"));
});

//
// The service, against the fake Google
//

/** A recorded validateOnly answer: a policy finding on the ad, a policy violation on a keyword, and a field error on the budget. */
const OBJECTIONS = (adOp, keywordOp) =>
  failure(400, "INVALID_ARGUMENT", [
    {
      errorCode: { policyFindingError: "POLICY_FINDING" },
      message: "The resource has been disapproved since the policy summary includes policy topics of type PROHIBITED.",
      location: { fieldPathElements: [{ fieldName: "mutate_operations", index: adOp }, { fieldName: "ad_group_ad_operation" }, { fieldName: "create" }, { fieldName: "ad" }] },
      details: { policyFindingDetails: { policyTopicEntries: [{ topic: "DESTINATION_NOT_WORKING", type: "PROHIBITED" }] } },
    },
    {
      errorCode: { policyViolationError: "POLICY_ERROR" },
      message: "A policy was violated. See PolicyViolationDetails for more detail.",
      location: { fieldPathElements: [{ fieldName: "mutate_operations", index: keywordOp }, { fieldName: "ad_group_criterion_operation" }, { fieldName: "create" }, { fieldName: "keyword" }, { fieldName: "text" }] },
      details: { policyViolationDetails: { externalPolicyName: "Unapproved substances", key: { policyName: "unapproved_substances", violatingText: "sourdough starter" }, isExemptible: false } },
    },
    {
      errorCode: { campaignBudgetError: "NON_MULTIPLE_OF_MINIMUM_CURRENCY_UNIT" },
      message: "The budget amount must be a multiple of the minimum currency unit.",
      location: { fieldPathElements: [{ fieldName: "mutate_operations", index: 0 }, { fieldName: "campaign_budget_operation" }, { fieldName: "create" }, { fieldName: "amount_micros" }] },
    },
  ]);

async function service(t, answer) {
  const state = { mutates: [] };
  const g = await fakeGoogleAds(t, {
    routes: [[(req) => req.path.endsWith("googleAds:mutate"), (req) => (state.mutates.push(req.body), answer(req.body))]],
  });
  const db = fakeDb([BRIEFS]);
  const s = await setup({ db });
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = launches.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", visits_actions: "purchase" }, log, extra);
  const pass = (now = NOW) => launches.pass(db, context, now);
  const row = async (table, id) => await db[table].where({ id }).first();
  return { ...s, g, state, context, pass, row };
}

test("the service reviews a draft: its problems, Visits' suffix, its final URLs and version; a change takes an approval back", async (t) => {
  const { db, launch, ad, pass, row, context, state } = await service(t, () => ({}));
  await pass();
  let l = await row("ga_launches", launch.id);
  assert.equal(l.final_url_suffix, tracking.SUFFIX);
  assert.deepEqual(l.problems.map((p) => p.severity), ["warning"]);
  assert.match(l.version, /^[0-9a-f]{32}$/);
  assert.equal((await row("ga_launch_ads", ad.id)).final_url, "https://bakery.example/winter");
  assert.equal(state.mutates.length, 0, "a review calls nothing");

  // An approval (GA11) of this version; a change to an ad takes it back.
  await db.ga_launches.where({ id: launch.id }).update({ status: "approved", approved_by: 1, approved_version: l.version });
  await db.ga_launch_ads.where({ id: ad.id }).update({ path2: "rye" });
  assert.equal(launches.heard(context, "ga_launch_ads", { row: { ...ad, path2: "rye" } }), true);
  await pass(NOW + 1000);
  l = await row("ga_launches", launch.id);
  assert.deepEqual([l.status, l.approved_by, l.approved_version], ["draft", null, null]);
});

test("Check with Google: validateOnly, Google's objections and policy findings on the rows they concern", async (t) => {
  let answer = () => ({});
  const { db, launch, ad, keywords, account, pass, row, state } = await service(t, (body) => answer(body));
  // A logo of the library: the check waits for it to reach the account.
  const logo = await db.ga_media.insert({ name: "Logo", kind: "logo", checks: { errors: [], shapes: { LOGO: null, LANDSCAPE_LOGO: "Google wants 4:1" }, fits: ["LOGO"] } });
  const logoAsset = await db.ga_launch_assets.insert({ launch: launch.id, kind: "logo", media: logo.id });
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true });
  await pass();
  assert.equal((await row("ga_launches", launch.id)).check_result, "Waiting for a picture to reach the account");
  assert.equal(state.mutates.length, 0);
  const upload = await db.ga_media_uploads.where({ media: logo.id, account: account.id }).first();
  assert.equal(upload.status, "wanted", "its upload asked for");
  await db.ga_media_uploads.where({ id: upload.id }).update({ status: "ready", asset_resource: `customers/${CUSTOMER}/assets/555` });

  // Google objects: a policy finding on the ad, a policy violation on a keyword, the budget.
  answer = (body) => {
    const ops = body.mutateOperations;
    const adOp = ops.findIndex((o) => o.adGroupAdOperation);
    const kwOp = ops.findIndex((o) => o.adGroupCriterionOperation && o.adGroupCriterionOperation.create.keyword.text === "sourdough bread");
    return OBJECTIONS(adOp, kwOp);
  };
  await pass(NOW + 60000);
  assert.equal(state.mutates.length, 1);
  const sent = state.mutates[0];
  assert.equal(sent.validateOnly, true);
  assert.deepEqual(sent.mutateOperations.at(-1), { campaignAssetOperation: { create: { campaign: `customers/${CUSTOMER}/campaigns/-2`, asset: `customers/${CUSTOMER}/assets/555`, fieldType: "BUSINESS_LOGO" } } });
  assert.equal(db.data.ga_changes.length, 0, "a check is not a change");

  const l = await row("ga_launches", launch.id);
  assert.equal(l.check_requested, false);
  assert.equal(l.checked_at, new Date(NOW + 60000).toISOString());
  assert.equal(l.check_result, "Google objected to 3 things, 2 of them policy findings: see Google's objections on the launch and its parts");
  assert.deepEqual(l.google_problems, [
    { message: "The budget amount must be a multiple of the minimum currency unit.", code: "campaignBudgetError.NON_MULTIPLE_OF_MINIMUM_CURRENCY_UNIT", field: "mutate_operations[0].campaign_budget_operation.create.amount_micros" },
  ]);
  assert.deepEqual((await row("ga_launch_ads", ad.id)).google_problems, [
    {
      message: "The resource has been disapproved since the policy summary includes policy topics of type PROHIBITED. Policy: DESTINATION_NOT_WORKING (PROHIBITED)",
      code: "policyFindingError.POLICY_FINDING",
      field: `mutate_operations[${sent.mutateOperations.findIndex((o) => o.adGroupAdOperation)}].ad_group_ad_operation.create.ad`,
      policy: { topics: [{ topic: "DESTINATION_NOT_WORKING", type: "PROHIBITED" }] },
    },
  ]);
  const kw = (await row("ga_launch_keywords", keywords[0].id)).google_problems;
  assert.equal(kw.length, 1);
  assert.equal(kw[0].message, "A policy was violated. See PolicyViolationDetails for more detail. Policy: Unapproved substances");
  assert.deepEqual(kw[0].policy, { name: "Unapproved substances", text: "sourdough starter", exemptible: false });
  assert.deepEqual((await row("ga_launch_keywords", keywords[1].id)).google_problems, []);
  assert.deepEqual((await row("ga_launch_assets", logoAsset.id)).google_problems, []);

  // Fixed: Google finds nothing, and the objections go.
  answer = () => ({});
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true });
  await pass(NOW + 120000);
  assert.match((await row("ga_launches", launch.id)).check_result, /^Google found nothing to object to in \d+ operations \(the module has a warning\)$/);
  assert.deepEqual((await row("ga_launch_ads", ad.id)).google_problems, []);
  assert.deepEqual((await row("ga_launches", launch.id)).google_problems, []);

  // The module's own errors: nothing is sent.
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true, daily_budget_micros: 90 * M });
  await pass(NOW + 180000);
  assert.equal(state.mutates.length, 2);
  assert.match((await row("ga_launches", launch.id)).check_result, /^Not sent to Google: the module found 3 problems to fix first/);
});
