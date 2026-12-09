// The mirror (GA4.6) against the fake Google: a first read fills every table with parents linked
// and Google's policy findings in words; a change read takes only what Google lists as changed (and
// the ads still in review); what Google no longer has is marked gone; changes made outside the
// module are kept with who made them, the module's own are not; Google's quota midway stops a read
// that goes on from where it stopped, after a restart too; a part Google refuses is noted and the
// rest is read.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const sync = require("../sync.js");
const mirror = require("../mirror.js");
const gaql = require("../gaql.js");
const { MIRROR_TABLES } = require("../tables.js");

const NOW = Date.parse("2026-12-08T09:00:00Z");
const MINUTE = 60 * 1000;
const DAY = 24 * 60 * MINUTE;
const log = Object.assign(() => {}, { error: () => {} });

const rn = (collection, id) => `customers/${CUSTOMER}/${collection}/${id}`;
const L1 = rn("labels", "71");
const B1 = rn("campaignBudgets", "11");
const C1 = rn("campaigns", "21");
const C2 = rn("campaigns", "22");
const G1 = rn("adGroups", "31");
const AG1 = rn("assetGroups", "91");
const A1 = rn("adGroupAds", "31~41");
const A2 = rn("adGroupAds", "31~42");
const K1 = rn("adGroupCriteria", "31~51");
const N1 = rn("adGroupCriteria", "31~52");
const S1 = rn("sharedSets", "61");
const AS1 = rn("assets", "101");
const AS2 = rn("assets", "102");

/** One account at Google, in Google's JSON (default values left out, as Google does). */
function account() {
  return {
    label: [{ label: { resourceName: L1, id: "71", name: "Brand", status: "ENABLED" } }],
    conversion_action: [
      {
        conversionAction: {
          resourceName: rn("conversionActions", "81"),
          id: "81",
          name: "purchase",
          type: "UPLOAD_CLICKS",
          status: "ENABLED",
          category: "PURCHASE",
          primaryForGoal: true,
          includeInConversionsMetric: true,
          countingType: "ONE_PER_CLICK",
          clickThroughLookbackWindowDays: "30",
        },
      },
    ],
    campaign_budget: [{ campaignBudget: { resourceName: B1, id: "11", name: "Daily", amountMicros: "20000000", deliveryMethod: "STANDARD", period: "DAILY", referenceCount: "2", status: "ENABLED" } }],
    bidding_strategy: [],
    campaign: [
      {
        campaign: {
          resourceName: C1,
          id: "21",
          name: "Search - Bakery",
          status: "ENABLED",
          primaryStatus: "ELIGIBLE",
          advertisingChannelType: "SEARCH",
          biddingStrategyType: "MAXIMIZE_CONVERSIONS",
          campaignBudget: B1,
          maximizeConversions: { targetCpaMicros: "5000000" },
          networkSettings: { targetGoogleSearch: true, targetSearchNetwork: true },
          startDateTime: "2026-12-01 00:00:00",
          finalUrlSuffix: "utm_source=google&utm_medium=cpc",
          labels: [L1],
        },
      },
      { campaign: { resourceName: C2, id: "22", name: "PMax - Bakery", status: "PAUSED", advertisingChannelType: "PERFORMANCE_MAX", campaignBudget: B1 } },
    ],
    ad_group: [{ adGroup: { resourceName: G1, id: "31", name: "Bread", status: "ENABLED", type: "SEARCH_STANDARD", campaign: C1, cpcBidMicros: "1000000" } }],
    asset_group: [{ assetGroup: { resourceName: AG1, id: "91", name: "All products", campaign: C2, status: "ENABLED", adStrength: "GOOD", finalUrls: ["https://bakery.example/"] } }],
    ad_group_ad: [
      {
        adGroupAd: {
          resourceName: A1,
          adGroup: G1,
          status: "ENABLED",
          adStrength: "EXCELLENT",
          policySummary: { approvalStatus: "APPROVED", reviewStatus: "REVIEWED" },
          ad: {
            id: "41",
            type: "RESPONSIVE_SEARCH_AD",
            finalUrls: ["https://bakery.example/bread"],
            responsiveSearchAd: {
              headlines: [{ text: "Fresh bread daily", pinnedField: "HEADLINE_1", assetPerformanceLabel: "BEST" }, { text: "Baked this morning" }],
              descriptions: [{ text: "Sourdough, rye and more." }],
              path1: "bread",
            },
          },
        },
        campaign: { resourceName: C1 },
      },
      {
        adGroupAd: {
          resourceName: A2,
          adGroup: G1,
          status: "ENABLED",
          policySummary: { reviewStatus: "REVIEW_IN_PROGRESS" },
          ad: { id: "42", type: "RESPONSIVE_SEARCH_AD", finalUrls: ["https://bakery.example/cakes"], responsiveSearchAd: { headlines: [{ text: "Cakes to order" }] } },
        },
        campaign: { resourceName: C1 },
      },
    ],
    ad_group_criterion: [
      {
        adGroupCriterion: {
          resourceName: K1,
          criterionId: "51",
          adGroup: G1,
          type: "KEYWORD",
          status: "ENABLED",
          keyword: { text: "fresh bread", matchType: "PHRASE" },
          approvalStatus: "APPROVED",
          qualityInfo: { qualityScore: 7, creativeQualityScore: "ABOVE_AVERAGE", postClickQualityScore: "AVERAGE", searchPredictedCtr: "BELOW_AVERAGE" },
          positionEstimates: { firstPageCpcMicros: "450000" },
        },
        campaign: { resourceName: C1 },
      },
      { adGroupCriterion: { resourceName: N1, criterionId: "52", adGroup: G1, type: "KEYWORD", status: "ENABLED", negative: true, keyword: { text: "free", matchType: "BROAD" } }, campaign: { resourceName: C1 } },
    ],
    campaign_criterion: [
      { campaignCriterion: { resourceName: rn("campaignCriteria", "21~53"), criterionId: "53", campaign: C1, type: "KEYWORD", status: "ENABLED", negative: true, keyword: { text: "jobs", matchType: "EXACT" } } },
    ],
    shared_set: [{ sharedSet: { resourceName: S1, id: "61", name: "Brand negatives", type: "NEGATIVE_KEYWORDS", status: "ENABLED", memberCount: "1", referenceCount: "1" } }],
    shared_criterion: [{ sharedCriterion: { resourceName: rn("sharedCriteria", "61~54"), criterionId: "54", sharedSet: S1, type: "KEYWORD", keyword: { text: "cheap", matchType: "BROAD" } } }],
    campaign_shared_set: [{ campaignSharedSet: { resourceName: rn("campaignSharedSets", "21~61"), campaign: C1, sharedSet: S1, status: "ENABLED" } }],
    customer_negative_criterion: [
      { customerNegativeCriterion: { resourceName: rn("customerNegativeCriteria", "71"), id: "71", type: "CONTENT_LABEL", contentLabel: { type: "TRAGEDY" } } },
      { customerNegativeCriterion: { resourceName: rn("customerNegativeCriteria", "72"), id: "72", type: "PLACEMENT", placement: { url: "gossip.example" } } },
    ],
    asset: [
      { asset: { resourceName: AS1, id: "101", type: "SITELINK", finalUrls: ["https://bakery.example/hours"], sitelinkAsset: { linkText: "Opening hours" }, policySummary: { approvalStatus: "APPROVED" } } },
      {
        asset: {
          resourceName: AS2,
          id: "102",
          name: "Loaf",
          type: "IMAGE",
          imageAsset: { fileSize: "12345", mimeType: "IMAGE_PNG", fullSize: { url: "https://tpc.googlesyndication.com/x.png", widthPixels: "1200", heightPixels: "628" } },
        },
      },
    ],
    customer_asset: [],
    campaign_asset: [{ campaignAsset: { resourceName: rn("campaignAssets", "21~101~SITELINK"), campaign: C1, asset: AS1, fieldType: "SITELINK", status: "ENABLED" } }],
    ad_group_asset: [],
    asset_group_asset: [{ assetGroupAsset: { resourceName: rn("assetGroupAssets", "91~102~MARKETING_IMAGE"), assetGroup: AG1, asset: AS2, fieldType: "MARKETING_IMAGE", status: "ENABLED" } }],
    ad_group_ad_asset_view: [
      {
        adGroupAdAssetView: { resourceName: rn("adGroupAdAssetViews", "31~41~103~HEADLINE"), adGroupAd: A1, asset: rn("assets", "103"), fieldType: "HEADLINE", pinnedField: "HEADLINE_1", enabled: true, performanceLabel: "BEST" },
      },
    ],
    recommendation: [{ recommendation: { resourceName: rn("recommendations", "r1"), type: "KEYWORD", campaign: C1, impact: { baseMetrics: { clicks: 10 } } } }],
    recommendation_subscription: [
      { recommendationSubscription: { resourceName: rn("recommendationSubscriptions", "KEYWORD"), type: "KEYWORD", status: "ENABLED", createDateTime: "2026-11-01 10:00:00" } },
      { recommendationSubscription: { resourceName: rn("recommendationSubscriptions", "TARGET_CPA_OPT_IN"), type: "TARGET_CPA_OPT_IN", status: "PAUSED" } },
    ],
    custom_conversion_goal: [
      { customConversionGoal: { resourceName: rn("customConversionGoals", "5"), id: "5", name: "Sales", status: "ENABLED", conversionActions: [rn("conversionActions", "81")] } },
    ],
    campaign_conversion_goal: [
      { campaignConversionGoal: { resourceName: rn("campaignConversionGoals", "21~PURCHASE~WEBSITE"), campaign: C1, category: "PURCHASE", origin: "WEBSITE", biddable: true } },
    ],
    conversion_goal_campaign_config: [
      { conversionGoalCampaignConfig: { resourceName: rn("conversionGoalCampaignConfigs", "21"), campaign: C1, goalConfigLevel: "CAMPAIGN", customConversionGoal: rn("customConversionGoals", "5") } },
    ],
    change_status: [],
    change_event: [
      {
        changeEvent: {
          resourceName: rn("changeEvents", "1"),
          changeDateTime: "2026-12-07 15:00:00.123456",
          changeResourceType: "CAMPAIGN",
          changeResourceName: C1,
          resourceChangeOperation: "UPDATE",
          clientType: "GOOGLE_ADS_WEB_CLIENT",
          userEmail: "pat@bakery.example",
          changedFields: "status",
          oldResource: { campaign: { status: "PAUSED" } },
          newResource: { campaign: { status: "ENABLED" } },
          campaign: C1,
        },
      },
      {
        changeEvent: {
          resourceName: rn("changeEvents", "2"),
          changeDateTime: "2026-12-07 16:00:00",
          changeResourceType: "CAMPAIGN_BUDGET",
          changeResourceName: B1,
          resourceChangeOperation: "UPDATE",
          clientType: "GOOGLE_ADS_API",
          userEmail: KEY.client_email,
          changedFields: "amount_micros",
        },
      },
    ],
  };
}

const camel = (s) => s.replace(/_([a-z])/g, (_, c) => c.toUpperCase());

/** The fake's answer to the mirror's searches, from `store`; `refuse[kind]` answers a refusal instead. */
function routes(store, refuse = {}) {
  return [
    [
      (req) => req.path.endsWith("googleAds:searchStream"),
      (req) => {
        const q = req.body.query;
        const kind = /FROM (\w+)/.exec(q)[1];
        if (refuse[kind]) return typeof refuse[kind] === "function" ? refuse[kind](req) : refuse[kind];
        if (!(kind in store)) return failure(400, "INVALID_ARGUMENT", [{ errorCode: { queryError: "PROHIBITED_RESOURCE_TYPE_IN_FROM_CLAUSE" }, message: `fake: no ${kind}` }]);
        let rows = store[kind];
        const key = camel(kind);
        const names = /resource_name IN \(([^)]*)\)/.exec(q);
        if (names) {
          const wanted = new Set(names[1].split(", ").map((s) => s.slice(1, -1)));
          rows = rows.filter((r) => wanted.has(r[key].resourceName));
        }
        const time = { change_status: "lastChangeDateTime", change_event: "changeDateTime" }[kind];
        if (time) {
          const from = new RegExp(`${kind}\\.\\w+ >= '([^']+)'`).exec(q)[1];
          const to = new RegExp(`${kind}\\.\\w+ <= '([^']+)'`).exec(q)[1];
          assert.match(q, / LIMIT 10000$/);
          rows = rows.filter((r) => r[key][time] >= from && r[key][time].slice(0, 19) <= to).sort((a, b) => (a[key][time] < b[key][time] ? -1 : 1)).slice(0, 10000);
        }
        if (kind === "ad_group_criterion") assert.match(q, /ad_group_criterion\.type = 'KEYWORD'/);
        return [{ results: rows, requestId: `r-${kind}` }];
      },
    ],
  ];
}

const config = (g, more = {}) => ({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", ...more });

async function setup(t, { store = account(), refuse = {}, settings = {}, clock } = {}) {
  const g = await fakeGoogleAds(t, { routes: routes(store, refuse), ...(clock ? { now: () => clock.t } : {}) });
  const db = fakeDb();
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP" });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const acct = await db.ga_accounts.insert({
    customer_id: CUSTOMER,
    name: "Bakery Ltd",
    client: client.id,
    connection: conn.id,
    status: "ENABLED",
    currency: "GBP",
    time_zone: "Europe/London",
    reachable: true,
  });
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, ...(clock ? { now: () => clock.t } : {}) };
  const context = (more = {}) => ({ configuration: config(g, settings), log, extra, jobs: new Map(), waits: new Map(), reads_per_turn: 100, ...more });
  return { g, db, store, acct, context };
}

const searched = (g) => g.calls.map((c) => /FROM (\w+)/.exec(c.body.query)[1]);
const row = (db, table, name) => db.data[table].find((r) => r.resource_name === name);
const accountRow = (db) => db.data.ga_accounts[0];

test("a first read fills every table, links each row to its parents and says why an ad is refused", async (t) => {
  const { g, db, context } = await setup(t);
  const ctx = context();
  assert.deepEqual(await sync.sweep(db, ctx, NOW), { more: false });

  // One search a kind, and the change history.
  assert.deepEqual(searched(g), [...mirror.ORDER, "change_event"]);
  const a = accountRow(db);
  assert.equal(a.mirror_full_at, new Date(NOW).toISOString());
  assert.equal(a.mirror_changes_to, "2026-12-08 09:00:00", "the account's clock");
  assert.equal(a.mirror_problem, null);
  assert.equal(a.mirror_job, null);
  assert.deepEqual(a.auto_applied_recommendations, [{ type: "KEYWORD", status: "ENABLED", since: "2026-11-01 10:00:00" }]);

  // Which actions a campaign bids on (GA7.4): its goals and its custom goal, linked.
  const goalCampaign = row(db, "ga_campaigns", C1);
  const goal = row(db, "ga_campaign_goals", rn("campaignConversionGoals", "21~PURCHASE~WEBSITE"));
  assert.deepEqual([goal.campaign, goal.category, goal.origin, goal.biddable], [goalCampaign.id, "PURCHASE", "WEBSITE", true]);
  const custom = row(db, "ga_custom_goals", rn("customConversionGoals", "5"));
  assert.deepEqual([custom.name, custom.status, custom.conversion_actions], ["Sales", "ENABLED", [rn("conversionActions", "81")]]);
  const config = row(db, "ga_goal_configs", rn("conversionGoalCampaignConfigs", "21"));
  assert.deepEqual([config.campaign, config.goal_config_level, config.custom_goal], [goalCampaign.id, "CAMPAIGN", custom.id]);

  const budget = row(db, "ga_budgets", B1);
  assert.deepEqual([budget.amount_micros, budget.currency, budget.campaigns, budget.shared], [20000000, "GBP", 2, false]);
  const campaign = row(db, "ga_campaigns", C1);
  assert.equal(campaign.budget, budget.id);
  assert.equal(campaign.google_id, "21");
  assert.equal(campaign.target_cpa_micros, 5000000);
  assert.deepEqual(campaign.networks, ["google_search", "search_partners"]);
  assert.deepEqual(campaign.labels, [L1]);
  assert.equal(campaign.account, a.id);
  assert.equal(campaign.customer_id, CUSTOMER);
  assert.equal(campaign.at_google, true);
  assert.equal(campaign.data.campaign.name, "Search - Bakery", "the whole row, in GAQL's names");
  assert.equal(row(db, "ga_asset_groups", AG1).campaign, row(db, "ga_campaigns", C2).id);

  const group = row(db, "ga_ad_groups", G1);
  const ad = row(db, "ga_ads", A1);
  assert.deepEqual([ad.ad_group, ad.campaign, ad.google_id, ad.type], [group.id, campaign.id, "41", "RESPONSIVE_SEARCH_AD"]);
  assert.deepEqual(ad.headlines, [
    { text: "Fresh bread daily", pinned: "HEADLINE_1", label: "BEST" },
    { text: "Baked this morning", pinned: null, label: null },
  ]);
  assert.deepEqual(ad.final_urls, ["https://bakery.example/bread"]);
  assert.equal(ad.path1, "bread");
  assert.deepEqual([ad.approval_status, ad.refused_because], ["APPROVED", null]);
  assert.equal(row(db, "ga_ads", A2).review_status, "REVIEW_IN_PROGRESS");

  const keyword = row(db, "ga_keywords", K1);
  assert.deepEqual(
    [keyword.text, keyword.match_type, keyword.quality_score, keyword.ad_relevance, keyword.landing_page_experience, keyword.expected_ctr, keyword.first_page_cpc_micros, keyword.ad_group, keyword.campaign],
    ["fresh bread", "PHRASE", 7, "ABOVE_AVERAGE", "AVERAGE", "BELOW_AVERAGE", 450000, group.id, campaign.id],
  );
  const list = row(db, "ga_shared_sets", S1);
  const negatives = db.data.ga_negatives.map((n) => [n.level, n.text, n.match_type, n.ad_group, n.campaign, n.shared_set]);
  assert.deepEqual(negatives.sort(), [
    ["ad_group", "free", "BROAD", group.id, campaign.id, null],
    ["campaign", "jobs", "EXACT", null, campaign.id, null],
    ["list", "cheap", "BROAD", null, null, list.id],
  ]);
  assert.equal(db.data.ga_keywords.length, 1, "a negative is not a keyword");
  assert.deepEqual(db.data.ga_shared_set_campaigns.map((r) => [r.campaign, r.shared_set]), [[campaign.id, list.id]]);

  const image = row(db, "ga_assets", AS2);
  assert.deepEqual([image.type, image.width, image.height, image.file_size, image.mime_type], ["IMAGE", 1200, 628, 12345, "IMAGE_PNG"]);
  assert.equal(row(db, "ga_assets", AS1).text, "Opening hours");
  const links = Object.fromEntries(db.data.ga_asset_links.map((l) => [l.level, l]));
  assert.deepEqual([links.campaign.campaign, links.campaign.asset, links.campaign.field_type], [campaign.id, row(db, "ga_assets", AS1).id, "SITELINK"]);
  assert.equal(links.asset_group.asset_group, row(db, "ga_asset_groups", AG1).id);
  assert.deepEqual([links.ad.ad, links.ad.performance_label, links.ad.pinned_field], [ad.id, "BEST", "HEADLINE_1"]);
  assert.deepEqual([links.ad.asset, links.ad.asset_resource], [null, rn("assets", "103")], "an asset the mirror does not have keeps its name");

  const action = db.data.ga_conversion_actions[0];
  assert.deepEqual([action.type, action.primary_for_goal, action.click_through_days], ["UPLOAD_CLICKS", true, 30]);
  assert.equal(db.data.ga_labels[0].name, "Brand");
  assert.equal(db.data.ga_recommendations[0].campaign, campaign.id);

  // The change history: what a person did in the web interface, not the module's own.
  assert.equal(db.data.ga_changes.length, 1);
  const change = db.data.ga_changes[0];
  assert.deepEqual(
    [change.origin, change.who, change.client_type, change.object, change.operation, change.changed_fields, change.changed_at],
    ["outside", "pat@bakery.example", "GOOGLE_ADS_WEB_CLIENT", C1, "UPDATE", "status", "2026-12-07T15:00:00.123Z"],
  );
  assert.deepEqual(change.before, { campaign: { status: "PAUSED" } });
  assert.equal(a.history_to, "2026-12-08 09:00:00");
  const historyQuery = g.calls.at(-1).body.query;
  assert.match(historyQuery, /change_event\.change_date_time >= '2026-11-09 09:00:00' AND change_event\.change_date_time <= '2026-12-08 09:00:00'/, "29 days back on the first read");

  // Nothing is due again for a while: no call.
  const calls = g.calls.length;
  await sync.sweep(db, ctx, NOW + 5 * MINUTE);
  assert.equal(g.calls.length, calls);
});

test("a changes read reads again only what Google lists as changed, and the ads still in review", async (t) => {
  const { g, db, store, context } = await setup(t);
  const ctx = context();
  await sync.sweep(db, ctx, NOW);
  const before = g.calls.length;
  const firstCampaign = { ...row(db, "ga_campaigns", C1) };

  // A person renames the campaign and adds an ad; Google disapproves the ad that was in review.
  store.campaign[0].campaign.name = "Search - Bakery (bread)";
  const A3 = rn("adGroupAds", "31~43");
  store.ad_group_ad.push({ adGroupAd: { resourceName: A3, adGroup: G1, status: "PAUSED", ad: { id: "43", type: "RESPONSIVE_SEARCH_AD" } }, campaign: { resourceName: C1 } });
  store.ad_group_ad[1].adGroupAd.policySummary = {
    approvalStatus: "DISAPPROVED",
    reviewStatus: "REVIEWED",
    policyTopicEntries: [
      { topic: "DESTINATION_NOT_WORKING", type: "PROHIBITED", evidences: [{ destinationNotWorking: { expandedUrl: "https://bakery.example/cakes", httpErrorCode: "404", device: "DESKTOP" } }] },
      { topic: "TRADEMARKS_IN_AD_TEXT", type: "LIMITED", evidences: [{ textList: { texts: ["Kitchenaid"] } }] },
      { topic: "COPYRIGHTED_CONTENT", type: "DESCRIPTIVE" },
    ],
  };
  store.change_status.push(
    { changeStatus: { resourceName: rn("changeStatus", "1"), lastChangeDateTime: "2026-12-08 09:05:00", resourceType: "CAMPAIGN", resourceStatus: "CHANGED", campaign: C1 } },
    { changeStatus: { resourceName: rn("changeStatus", "2"), lastChangeDateTime: "2026-12-08 09:06:00", resourceType: "AD_GROUP_AD", resourceStatus: "ADDED", adGroupAd: A3, adGroup: G1, campaign: C1 } },
    // Feeds and bid modifiers are not mirrored.
    { changeStatus: { resourceName: rn("changeStatus", "3"), lastChangeDateTime: "2026-12-08 09:07:00", resourceType: "AD_GROUP_BID_MODIFIER", resourceStatus: "CHANGED", adGroup: G1 } },
  );

  await sync.sweep(db, ctx, NOW + 16 * MINUTE);
  const calls = g.calls.slice(before);
  assert.deepEqual(searched({ calls }), ["change_status", "campaign", "ad_group_ad", "change_event"]);
  assert.match(calls[0].body.query, /change_status\.last_change_date_time >= '2026-12-08 08:50:00' AND change_status\.last_change_date_time <= '2026-12-08 09:16:00'/, "from a little before the last read");
  assert.match(calls[2].body.query, /ad_group_ad\.resource_name IN \('[^)]*31~42[^)]*'\)/, "the ad in review is asked for again");
  assert.match(calls[2].body.query, /31~43/);

  const campaign = row(db, "ga_campaigns", C1);
  assert.equal(campaign.name, "Search - Bakery (bread)");
  assert.equal(campaign.id, firstCampaign.id);
  const added = row(db, "ga_ads", A3);
  assert.deepEqual([added.ad_group, added.campaign, added.status], [row(db, "ga_ad_groups", G1).id, campaign.id, "PAUSED"]);
  const refused = row(db, "ga_ads", A2);
  assert.equal(refused.approval_status, "DISAPPROVED");
  assert.equal(
    refused.refused_because,
    'Disapproved: destination not working (not allowed): https://bakery.example/cakes answered HTTP 404 on desktop; trademarks in ad text (limited): "Kitchenaid"',
  );
  assert.equal(refused.policy_topics.length, 3);
  assert.equal(accountRow(db).mirror_changes_to, "2026-12-08 09:16:00");
  assert.equal(accountRow(db).mirror_full_at, new Date(NOW).toISOString(), "not a whole read");

  // Unchanged: the next changes read asks only for the change list and the history.
  const n = g.calls.length;
  store.change_status.length = 0;
  await sync.sweep(db, ctx, NOW + 32 * MINUTE);
  assert.deepEqual(searched({ calls: g.calls.slice(n) }), ["change_status", "change_event"]);
});

test("what Google no longer has is marked gone, not deleted: by the change list, and by the daily whole read", async (t) => {
  const { db, store, context } = await setup(t);
  const ctx = context();
  await sync.sweep(db, ctx, NOW);

  // A keyword removed (Google no longer gives it), listed as removed.
  store.ad_group_criterion.splice(0, 1);
  store.change_status.push({ changeStatus: { resourceName: rn("changeStatus", "9"), lastChangeDateTime: "2026-12-08 09:10:00", resourceType: "AD_GROUP_CRITERION", resourceStatus: "REMOVED", adGroupCriterion: K1 } });
  // A label deleted, which the change list does not cover.
  store.label.length = 0;
  await sync.sweep(db, ctx, NOW + 16 * MINUTE);
  const keyword = row(db, "ga_keywords", K1);
  assert.deepEqual([keyword.at_google, keyword.gone_at], [false, new Date(NOW + 16 * MINUTE).toISOString()]);
  assert.equal(row(db, "ga_labels", L1).at_google, true, "not seen by a changes read");

  // The next day's whole read sees it.
  await sync.sweep(db, ctx, NOW + DAY);
  assert.equal(row(db, "ga_labels", L1).at_google, false);
  assert.equal(db.data.ga_labels.length, 1, "kept");
  assert.equal(row(db, "ga_keywords", K1).at_google, false);
  for (const table of MIRROR_TABLES.filter((t) => t !== "ga_labels" && t !== "ga_keywords")) {
    for (const r of db.data[table]) assert.equal(r.at_google, true, `${table} ${r.resource_name}`);
  }

  // It comes back: found again.
  store.label.push({ label: { resourceName: L1, id: "71", name: "Brand", status: "ENABLED" } });
  await sync.sweep(db, ctx, NOW + 2 * DAY);
  assert.deepEqual([row(db, "ga_labels", L1).at_google, row(db, "ga_labels", L1).gone_at], [true, null]);
});

test("changes made outside are kept once each, oldest first; a full answer goes on from its last event", async (t) => {
  const { g, db, store, context } = await setup(t);
  const ctx = context();
  await sync.sweep(db, ctx, NOW);
  assert.equal(db.data.ga_changes.length, 1);

  // Google applies a recommendation by itself; the history overlaps the last read, and the first
  // event is listed again.
  store.change_event.push({
    changeEvent: {
      resourceName: rn("changeEvents", "3"),
      changeDateTime: "2026-12-08 09:10:00",
      changeResourceType: "CAMPAIGN_BUDGET",
      changeResourceName: B1,
      resourceChangeOperation: "UPDATE",
      clientType: "GOOGLE_ADS_RECOMMENDATIONS_SUBSCRIPTION",
      changedFields: "amount_micros",
      oldResource: { campaignBudget: { amountMicros: "20000000" } },
      newResource: { campaignBudget: { amountMicros: "30000000" } },
    },
  });
  store.change_event[0].changeEvent.changeDateTime = "2026-12-08 08:55:00";
  await sync.sweep(db, ctx, NOW + 16 * MINUTE);
  assert.equal(db.data.ga_changes.length, 2, "the first not kept twice");
  const auto = db.data.ga_changes.find((c) => c.client_type === "GOOGLE_ADS_RECOMMENDATIONS_SUBSCRIPTION");
  assert.deepEqual([auto.who, auto.origin, auto.after], [null, "outside", { campaign_budget: { amount_micros: 30000000 } }], "in GAQL's names");

  // Ten thousand events: the next read goes on from the last of them, at once.
  const many = Array.from({ length: 10000 }, (_, i) => ({
    changeEvent: {
      resourceName: rn("changeEvents", `m${i}`),
      changeDateTime: `2026-12-08 09:20:${String(i % 60).padStart(2, "0")}`,
      changeResourceType: "AD_GROUP",
      changeResourceName: G1,
      resourceChangeOperation: "UPDATE",
      clientType: "GOOGLE_ADS_SCRIPTS",
    },
  }));
  store.change_event.push(...many, {
    changeEvent: { resourceName: rn("changeEvents", "late"), changeDateTime: "2026-12-08 09:25:00", changeResourceType: "AD_GROUP", changeResourceName: G1, resourceChangeOperation: "REMOVE", clientType: "GOOGLE_ADS_WEB_CLIENT" },
  });
  const n = g.calls.length;
  await sync.sweep(db, ctx, NOW + 32 * MINUTE);
  const reads = g.calls.slice(n).filter((c) => /FROM change_event/.test(c.body.query));
  assert.equal(reads.length, 2);
  assert.match(reads[1].body.query, />= '2026-12-08 09:20:59'/);
  assert.ok(db.data.ga_changes.some((c) => c.event === rn("changeEvents", "late")));
  assert.equal(db.data.ga_changes.length, 2 + 10001);
});

test("Google's quota midway stops a whole read, which goes on from where it stopped, after a restart too", async (t) => {
  const clock = { t: NOW };
  let refusing = true;
  const quota = failure(429, "RESOURCE_EXHAUSTED", [
    { errorCode: { quotaError: "RESOURCE_TEMPORARILY_EXHAUSTED" }, message: "Too many requests.", details: { quotaErrorDetails: { rateScope: "ACCOUNT", retryDelay: "600s" } } },
  ]);
  const { g, db, store, context } = await setup(t, { clock, refuse: { ad_group_ad: () => (refusing ? quota : [{ results: account().ad_group_ad }]) } });
  void store;
  const ctx = context({ reads_per_turn: 4 });
  assert.deepEqual(await sync.sweep(db, ctx, clock.t), { more: true });
  assert.deepEqual(searched(g), ["label", "conversion_action", "campaign_budget", "bidding_strategy"]);
  assert.deepEqual(accountRow(db).mirror_job.reads.slice(0, 2), ["campaign", "ad_group"], "its progress is on the row");

  await sync.sweep(db, ctx, clock.t);
  const a = accountRow(db);
  assert.match(a.mirror_problem, /^waiting to go on: /);
  assert.equal(a.mirror_job.reads[0], "ad_group_ad");
  assert.equal(a.mirror_full_at, null);

  // Waiting: no call until Google's delay has passed.
  const n = g.calls.length;
  clock.t += 5 * MINUTE;
  await sync.sweep(db, ctx, clock.t);
  assert.equal(g.calls.length, n);

  // The worker restarted meanwhile: a new service, which finds the read on the row.
  refusing = false;
  clock.t += 6 * MINUTE;
  const fresh = context({ reads_per_turn: 100 });
  await sync.sweep(db, fresh, clock.t);
  const kinds = searched(g);
  for (const kind of mirror.ORDER) {
    const times = kinds.filter((k) => k === kind).length;
    assert.equal(times, kind === "ad_group_ad" ? 2 : 1, `${kind} searched ${times} times`);
  }
  const done = accountRow(db);
  assert.deepEqual([done.mirror_job, done.mirror_problem, done.mirror_full_at], [null, null, new Date(NOW).toISOString()]);
  assert.equal(db.data.ga_ads.length, 2);
  assert.ok(db.data.ga_ads.every((ad) => ad.campaign !== null && ad.ad_group !== null));
  for (const table of MIRROR_TABLES) for (const r of db.data[table]) assert.equal(r.at_google, true, `${table} not marked gone by a read that began before it`);
});

test("a part Google refuses is noted and the rest is read; its rows are not marked gone", async (t) => {
  const denied = failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "SERVICE_ACCESS_DENIED" }, message: "Not at this access level." }]);
  const refuse = {};
  const { db, context } = await setup(t, { refuse });
  const ctx = context();
  await sync.sweep(db, ctx, NOW);
  assert.equal(db.data.ga_recommendations.length, 1);

  refuse.recommendation = denied;
  refuse.change_event = denied;
  await sync.sweep(db, ctx, NOW + DAY);
  const a = accountRow(db);
  assert.match(a.mirror_problem, /^recommendation could not be read: .*; the change history could not be read: /);
  assert.equal(a.mirror_full_at, new Date(NOW + DAY).toISOString());
  assert.equal(db.data.ga_recommendations[0].at_google, true);

  // A refusal of what everything needs stops the read.
  refuse.campaign = denied;
  await sync.sweep(db, ctx, NOW + 2 * DAY);
  assert.match(accountRow(db).mirror_problem, /^could not read its campaigns: /);
  assert.equal(accountRow(db).mirror_full_at, new Date(NOW + DAY).toISOString());
  assert.equal(accountRow(db).mirror_job, null);
});

test("ten thousand changes make a whole read; only open client accounts with a client are read", async (t) => {
  const { g, db, store, context } = await setup(t);
  const ctx = context();
  // Another account: no client.
  await db.ga_accounts.insert({ customer_id: "4444444444", connection: db.data.ga_connections[0].id, status: "ENABLED", time_zone: "Europe/London", reachable: true });
  await sync.sweep(db, ctx, NOW);
  assert.ok(g.calls.every((c) => c.path.includes(`/customers/${CUSTOMER}/`)));

  for (let i = 0; i < 10000; i++) {
    store.change_status.push({ changeStatus: { resourceName: rn("changeStatus", `c${i}`), lastChangeDateTime: "2026-12-08 09:10:00", resourceType: "CAMPAIGN", resourceStatus: "CHANGED", campaign: C1 } });
  }
  const n = g.calls.length;
  await sync.sweep(db, ctx, NOW + 16 * MINUTE);
  assert.deepEqual(searched({ calls: g.calls.slice(n) }), ["change_status", ...mirror.ORDER, "change_event"]);
  assert.equal(accountRow(db).mirror_full_at, new Date(NOW + 16 * MINUTE).toISOString());
  assert.match(accountRow(db).mirror_problem, /read in full/);
});

test("changes are read hourly at Test or Explorer access, every quarter of an hour above", () => {
  const acct = { mirror_full_at: new Date(NOW).toISOString(), mirrored_at: new Date(NOW).toISOString(), mirror_changes_to: "2026-12-08 09:00:00" };
  assert.equal(sync.due({}, NOW), "full");
  assert.equal(sync.due(acct, NOW + 10 * MINUTE), null);
  assert.equal(sync.due(acct, NOW + 15 * MINUTE), "changes");
  const slow = sync.changesEvery({ access_level: "explorer" });
  assert.equal(sync.due(acct, NOW + 30 * MINUTE, slow), null);
  assert.equal(sync.due(acct, NOW + 60 * MINUTE, slow), "changes");
  assert.equal(sync.due(acct, NOW + DAY, slow), "full");
  assert.equal(sync.changesEvery({ access_level: "basic" }), sync.CHANGES_MS);
});

test("policy findings in words, and times on the account's clock", () => {
  assert.equal(mirror.refusal({ approval_status: "APPROVED", review_status: "REVIEWED" }), null);
  assert.equal(mirror.refusal({ approval_status: "DISAPPROVED" }), "Disapproved, without Google saying why");
  assert.equal(
    mirror.refusal({
      approval_status: "APPROVED_LIMITED",
      policy_topic_entries: [
        { topic: "ALCOHOL", type: "LIMITED", constraints: [{ country_constraint_list: { countries: [{ country_criterion: "geoTargetConstants/2826" }, { country_criterion: "geoTargetConstants/2840" }] } }] },
        { topic: "DESTINATION_MISMATCH", type: "PROHIBITED", evidences: [{ destination_mismatch: { url_types: ["DISPLAY_URL", "FINAL_URL"] } }] },
      ],
    }),
    "Approved, limited: alcohol (limited, in 2 countries); destination mismatch (not allowed): the display url and final url do not go to the same place",
  );
  assert.equal(mirror.keywordRefusal({ approval_status: "DISAPPROVED", disapproval_reasons: ["TRADEMARKS"] }), "Disapproved: trademarks");
  // Summer time in London, and New York in winter.
  assert.equal(gaql.utcOf("2026-07-01 13:00:00", "Europe/London"), "2026-07-01T12:00:00.000Z");
  assert.equal(gaql.utcOf("2026-12-01 13:00:00.5", "America/New_York"), "2026-12-01T18:00:00.500Z");
  assert.equal(gaql.nowIn("Asia/Tokyo", Date.parse("2026-12-08T20:00:00Z")), "2026-12-09 05:00:00");
});

test("every query the mirror makes selects fields of the pinned version", async () => {
  const { readFileSync } = await import("node:fs");
  const { API_VERSION } = require("../settings.js");
  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8")).fields;
  for (const kind of Object.values(mirror.KINDS)) {
    const q = mirror.queryOf(kind, kind.change ? [rn("x", "1")] : null);
    for (const f of gaql.selected(q)) assert.ok(recorded[f], `${kind.name}: ${f}`);
  }
});
