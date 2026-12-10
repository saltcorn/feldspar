// Performance Max and Demand Gen launches (GA10.4): a valid launch of each and the operations that
// would make it, with fields of the pinned version; an asset group short of a required asset, and
// Google's other counts; signals; final URL expansion; Demand Gen's picture and video ads, channels
// and audiences; brand safety and the asset group's tagging on both; and Check with Google of a
// Performance Max launch against the fake Google.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fakeGoogleAds, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const launches = require("../launches.js");
const pmax = require("../pmax.js");
const demandgen = require("../demandgen.js");
const tracking = require("../tracking.js");
const { settingsOf, API_VERSION } = require("../settings.js");

const NOW = Date.parse("2026-12-10T10:00:00Z");
const M = 1e6;
const C = `customers/${CUSTOMER}`;
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });
const BRIEFS = { name: "mk_briefs", fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }] };
const SETTINGS = settingsOf({ access_level: "standard", visits_actions: "purchase" });

/** A media library file as the media service leaves it once checked: the shapes it fits. */
const checked = (kind, fits) => {
  const all = kind === "logo" ? ["LOGO", "LANDSCAPE_LOGO"] : ["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE", "PORTRAIT_MARKETING_IMAGE", "TALL_PORTRAIT_MARKETING_IMAGE"];
  return { errors: [], shapes: Object.fromEntries(all.map((s) => [s, fits.includes(s) ? null : `Google wants another shape for ${s}`])), fits };
};

/** A client with brand safety its account has, its media, and a valid launch of `type` with one group and its ad. */
async function setup(type, { db = fakeDb([BRIEFS]) } = {}) {
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", daily_budget_limit_micros: 50 * M });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const account = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP",
    time_zone: "Europe/London", reachable: true, auto_tagging: true,
  });
  await db.ga_conversion_actions.insert({
    account: account.id, customer_id: CUSTOMER, resource_name: `${C}/conversionActions/81`, google_id: "81",
    name: "purchase", type: "UPLOAD_CLICKS", status: "ENABLED", category: "PURCHASE", primary_for_goal: true,
  });
  const safety = await db.ga_brand_safety.insert({ client: client.id, excluded_content: ["TRAGEDY"], excluded_placements: "gossip.example" });
  await db.ga_account_exclusions.insert({ account: account.id, customer_id: CUSTOMER, resource_name: `${C}/customerNegativeCriteria/70`, at_google: true, type: "CONTENT_LABEL", content_label: "TRAGEDY" });
  await db.ga_account_exclusions.insert({ account: account.id, customer_id: CUSTOMER, resource_name: `${C}/customerNegativeCriteria/71`, at_google: true, type: "PLACEMENT", placement: "gossip.example" });
  const brief = await db.mk_briefs.insert({ title: "Winter bread", status: "published", live_url: "https://bakery.example/winter" });
  const media = {
    landscape: await db.ga_media.insert({ name: "Loaves", kind: "picture", client: client.id, checks: checked("picture", ["MARKETING_IMAGE"]) }),
    square: await db.ga_media.insert({ name: "Loaf", kind: "picture", client: client.id, checks: checked("picture", ["SQUARE_MARKETING_IMAGE"]) }),
    portrait: await db.ga_media.insert({ name: "Baker", kind: "picture", client: client.id, checks: checked("picture", ["PORTRAIT_MARKETING_IMAGE"]) }),
    tall: await db.ga_media.insert({ name: "Tall loaf", kind: "picture", client: client.id, checks: checked("picture", ["TALL_PORTRAIT_MARKETING_IMAGE"]) }),
    logo: await db.ga_media.insert({ name: "Logo", kind: "logo", client: null, checks: checked("logo", ["LOGO"]) }),
    wide: await db.ga_media.insert({ name: "Wide logo", kind: "logo", client: null, checks: checked("logo", ["LANDSCAPE_LOGO"]) }),
  };
  const video = await db.ga_videos.insert({ youtube_id: "dQw4w9WgXcQ", title: "The bakery", client: client.id, length: 30, checked_at: "2026-12-08T10:00:00Z" });
  const launch = await db.ga_launches.insert({
    name: "Winter bread everywhere", client: client.id, account: account.id, type, goal: "sales", daily_budget_micros: 10 * M,
    bidding: "MAXIMIZE_CONVERSIONS", locations: [2826], languages: [1000], eu_political_ads: false,
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Bread lovers" });
  const texts = {
    headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Order by 8pm"],
    descriptions: ["Order by 8pm for delivery tomorrow morning.", "Slow-fermented for two days, baked at dawn.", "Free delivery over 20 pounds."],
    business_name: "Roadrunner Bakery", brief: String(brief.id),
  };
  const ad = await db.ga_launch_ads.insert(
    type === "performance_max"
      ? {
        launch: launch.id, group: group.id, name: "Bread lovers' assets", ...texts,
        long_headlines: ["Slow-fermented sourdough, baked every morning and delivered to your door"],
        pictures: [media.landscape.id, media.square.id, media.portrait.id], logos: [media.logo.id, media.wide.id], videos: [video.id],
        call_to_action: "Shop now", path1: "bread", path2: "winter",
      }
      : { launch: launch.id, group: group.id, name: "Winter pictures", ...texts, pictures: [media.landscape.id, media.square.id, media.portrait.id, media.tall.id], logos: [media.logo.id], call_to_action: "Shop now" },
  );
  const target = async (more) => await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, ...more });
  const targets = [
    await target({ kind: "segment", google_id: "80101", name: "Food & Dining/Cooking Enthusiasts" }),
    await target({ kind: "custom_segment", name: "Sourdough bakers", members: [{ type: "KEYWORD", value: "sourdough starter" }] }),
  ];
  if (type === "performance_max") targets.push(await target({ kind: "search_theme", name: "sourdough delivery" }));
  return { db, client, account, safety, brief, media, video, launch, group, ad, targets };
}

const reviewOf = async (db, launch) => {
  const row = await db.ga_launches.where({ id: launch.id }).first();
  const model = await launches.load(db, SETTINGS, row, NOW);
  return { model, result: launches.review(model) };
};
const errors = (result) => launches.errorsIn(result.problems).map((p) => `${p.table}.${p.field}: ${p.message}`);
const warnings = (result) => result.problems.filter((p) => p.severity === "warning").map((p) => `${p.table}.${p.field}: ${p.message}`);

/** Every field the operations name, as GAQL paths, checked against the pinned version's fields. */
function assertFieldsOfVersion(operations) {
  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8")).fields;
  const snake = (s) => s.replace(/[A-Z]/g, (ch) => `_${ch.toLowerCase()}`);
  const walk = (prefix, body, out) => {
    for (const [k, v] of Object.entries(body)) {
      const path = `${prefix}.${snake(k)}`;
      out.push(path);
      const inner = Array.isArray(v) ? v[0] : v;
      if (inner && typeof inner === "object" && path.split(".").length < 4) walk(path, inner, out);
    }
    return out;
  };
  const paths = new Set();
  for (const op of operations) {
    const [key, body] = Object.entries(op)[0];
    for (const p of walk(snake(key.replace(/Operation$/, "")), body.create, [])) paths.add(p);
  }
  for (const p of paths) assert.ok(recorded[p], `${p} is not a field of ${API_VERSION}`);
  return paths;
}

const UPLOADS = (media) => new Map(Object.values(media).map((m, i) => [m.id, `${C}/assets/${501 + i}`]));

test("a valid Performance Max launch: its asset group, assets and signals, the campaign paused, final URL expansion off", async () => {
  const { db, launch, media, targets } = await setup("performance_max");
  const { model, result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result), []);
  assert.deepEqual(warnings(result), ["ga_launches.null: Signals guide Google: they do not limit who sees the ads, which Performance Max shows to anyone it expects to convert, across Search, Display, YouTube, Discover, Gmail and Maps"]);
  // GA10.3: the asset group's tagging.
  assert.equal(result.suffix, tracking.suffixFor("PERFORMANCE_MAX"));
  assert.match(result.suffix, /assetgroup=\{assetgroupid\}/);

  const uploads = UPLOADS(media);
  const { operations, about, left } = launches.operationsOf(model, result, { uploads, customAudiences: new Map([[targets[1].id, `${C}/customAudiences/77`]]) });
  const kinds = operations.map((op) => Object.keys(op)[0].replace(/Operation$/, ""));
  assert.deepEqual(kinds, [
    "campaignBudget", "campaign", "campaignCriterion", "campaignCriterion",
    // Every asset made comes first (Google's "Structure requests"): 3 headlines, a long headline,
    // 3 descriptions, the business name, the video and the call to action.
    ...Array(10).fill("asset"),
    "assetGroup",
    ...Array(8).fill("assetGroupAsset"), // the texts
    ...Array(5).fill("assetGroupAsset"), // landscape, square, portrait, logo, landscape logo
    "assetGroupAsset", "assetGroupAsset", // the video and the call to action
    "assetGroupSignal", // the search theme
    "audience", "assetGroupSignal", // the audience signal
  ]);
  const firstLink = kinds.indexOf("assetGroupAsset");
  assert.ok(kinds.lastIndexOf("asset") < firstLink, "no asset is made after a link");
  assert.deepEqual(left, []);
  const campaign = operations[1].campaignOperation.create;
  assert.equal(campaign.advertisingChannelType, "PERFORMANCE_MAX");
  assert.equal(campaign.status, "PAUSED");
  assert.equal(campaign.networkSettings, undefined);
  assert.equal(campaign.brandGuidelinesEnabled, false);
  assert.deepEqual(campaign.assetAutomationSettings, [{ assetAutomationType: "FINAL_URL_EXPANSION_TEXT_ASSET_AUTOMATION", assetAutomationStatus: "OPTED_OUT" }]);
  assert.equal(campaign.finalUrlSuffix, `${tracking.SUFFIX}&assetgroup={assetgroupid}`);
  assert.deepEqual(campaign.maximizeConversions, {});
  // Only the campaign's status is set (Google's guide).
  assert.deepEqual(operations[14].assetGroupOperation.create, {
    resourceName: `${C}/assetGroups/-3`, campaign: `${C}/campaigns/-2`, name: "Bread lovers", finalUrls: ["https://bakery.example/winter"], path1: "bread", path2: "winter",
  });
  assert.deepEqual(operations[4].assetOperation.create, { resourceName: `${C}/assets/-4`, textAsset: { text: "Fresh Sourdough Daily" } });
  assert.deepEqual(operations[15].assetGroupAssetOperation.create, { assetGroup: `${C}/assetGroups/-3`, asset: `${C}/assets/-4`, fieldType: "HEADLINE" });
  const links = operations.filter((o) => o.assetGroupAssetOperation).map((o) => o.assetGroupAssetOperation.create.fieldType);
  assert.deepEqual(links, [
    "HEADLINE", "HEADLINE", "HEADLINE", "LONG_HEADLINE", "DESCRIPTION", "DESCRIPTION", "DESCRIPTION", "BUSINESS_NAME",
    "MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE", "PORTRAIT_MARKETING_IMAGE", "LOGO", "LANDSCAPE_LOGO", "YOUTUBE_VIDEO", "CALL_TO_ACTION_SELECTION",
  ]);
  assert.equal(operations.find((o) => o.assetGroupAssetOperation?.create.fieldType === "MARKETING_IMAGE").assetGroupAssetOperation.create.asset, uploads.get(media.landscape.id));
  assert.deepEqual(operations.find((o) => o.assetOperation?.create.callToActionAsset).assetOperation.create.callToActionAsset, { callToAction: "SHOP_NOW" });
  assert.deepEqual(operations.find((o) => o.assetGroupSignalOperation?.create.searchTheme).assetGroupSignalOperation.create, { assetGroup: `${C}/assetGroups/-3`, searchTheme: { text: "sourdough delivery" } });
  const audience = operations.find((o) => o.audienceOperation).audienceOperation.create;
  assert.deepEqual(audience.dimensions, [{ audienceSegments: { segments: [{ userInterest: { userInterestCategory: `${C}/userInterests/80101` } }, { customAudience: { customAudience: `${C}/customAudiences/77` } }] } }]);
  assert.equal(audience.scope, "ASSET_GROUP");
  assert.equal(audience.assetGroup, `${C}/assetGroups/-3`);
  assert.deepEqual(operations.at(-1).assetGroupSignalOperation.create, { assetGroup: `${C}/assetGroups/-3`, audience: { audience: audience.resourceName } });
  assert.deepEqual([...new Set(about.slice(4, 14).map((a) => a.table))], ["ga_launch_ads"]);
  assert.deepEqual(about[14], { table: "ga_launch_groups", id: model.groups[0].id }, "Google's objections still go to their rows");
  assert.deepEqual(about.slice(-3).map((a) => a.table), ["ga_launch_targets", "ga_launch_targets", "ga_launch_targets"]);
  const paths = assertFieldsOfVersion(operations);
  for (const p of ["campaign.brand_guidelines_enabled", "campaign.asset_automation_settings.asset_automation_type", "asset_group.final_urls", "asset_group_signal.search_theme.text", "audience.dimensions.audience_segments"]) assert.ok(paths.has(p), p);

  // A custom segment not yet at the account waits for its custom audience; the audience has the rest.
  const again = launches.operationsOf(model, result, { uploads });
  assert.deepEqual(again.left.map((t) => t.id), [targets[1].id]);
  assert.deepEqual(again.operations.find((o) => o.audienceOperation).audienceOperation.create.dimensions[0].audienceSegments.segments, [{ userInterest: { userInterestCategory: `${C}/userInterests/80101` } }]);

  // Final URL expansion, ticked: said, and sent.
  await db.ga_launches.where({ id: launch.id }).update({ final_url_expansion: true });
  const on = await reviewOf(db, launch);
  assert.ok(warnings(on.result).includes("ga_launches.final_url_expansion: Final URL expansion is on: Google may send people to other pages of the site than the brief's, and write ads from them"));
  assert.notEqual(on.result.version, result.version, "an approval covers it");
  assert.equal(launches.operationsOf(on.model, on.result, { uploads }).operations[1].campaignOperation.create.assetAutomationSettings[0].assetAutomationStatus, "OPTED_IN");
});

test("an asset group short of a required asset, and Google's other counts", async () => {
  const { db, launch, ad, media, video, group } = await setup("performance_max");
  const set = async (values) => {
    await db.ga_launch_ads.where({ id: ad.id }).update(values);
    const { result } = await reviewOf(db, launch);
    await db.ga_launch_ads.where({ id: ad.id }).update(Object.fromEntries(Object.keys(values).map((k) => [k, ad[k] ?? null])));
    return errors(result).filter((e) => !e.startsWith("ga_launches"));
  };
  // Short of each required asset.
  assert.deepEqual(await set({ headlines: ["Fresh Sourdough Daily", "Baked Every Morning"] }), ["ga_launch_ads.headlines: An asset group needs at least 3 headlines; it has 2"]);
  assert.deepEqual(await set({ long_headlines: [] }), ["ga_launch_ads.long_headlines: An asset group needs a long headline"]);
  assert.deepEqual(await set({ long_headlines: [], long_headline: "Sourdough, baked every morning" }), [], "the one long headline counts");
  assert.deepEqual(await set({ descriptions: ["Order by 8pm."] }), ["ga_launch_ads.descriptions: An asset group needs at least 2 descriptions; it has 1"]);
  assert.deepEqual(await set({ business_name: null }), ["ga_launch_ads.business_name: An asset group needs the business name"]);
  assert.deepEqual(await set({ pictures: [media.square.id] }), ["ga_launch_ads.pictures: An asset group needs a landscape picture (1.91:1)"]);
  assert.deepEqual(await set({ pictures: [media.landscape.id] }), ["ga_launch_ads.pictures: An asset group needs a square picture"]);
  assert.deepEqual(await set({ logos: [media.wide.id] }), ["ga_launch_ads.logos: An asset group needs a square logo"]);
  // Too many, too long, and what Performance Max does not take.
  assert.deepEqual(await set({ headlines: Array.from({ length: 16 }, (_, i) => `Headline ${i}`) }), ["ga_launch_ads.headlines: An asset group has at most 15 headlines; it has 16"]);
  assert.deepEqual(await set({ long_headlines: ["a", "b", "c", "d", "e", "f"] }), ["ga_launch_ads.long_headlines: An asset group has at most 5 long headlines; it has 6"]);
  assert.deepEqual(await set({ headlines: [{ text: "Fresh", pin: 1 }, "Baked", "Daily"] }), ["ga_launch_ads.headlines: An asset group's texts are not pinned: Google places them itself"]);
  assert.deepEqual(await set({ pictures: [media.landscape.id, media.square.id, media.tall.id] }), [
    "ga_launch_ads.pictures: Tall loaf: It fits none of the shapes the ad needs: Google wants another shape for MARKETING_IMAGE; Google wants another shape for SQUARE_MARKETING_IMAGE; Google wants another shape for PORTRAIT_MARKETING_IMAGE",
  ]);
  assert.deepEqual(await set({ call_to_action: "Order now" }), [`ga_launch_ads.call_to_action: The call to action is one of ${pmax.PMAX_CALLS_TO_ACTION.join(", ")}; or leave it empty for Google's choice`], "Google refuses ORDER_NOW here");
  assert.deepEqual(await set({ path2: "winter bread" }), ["ga_launch_ads.path2: A path is one word, without spaces or slashes"]);
  // Videos: 10 seconds or more, and a length not given is a warning.
  await db.ga_videos.where({ id: video.id }).update({ length: 6 });
  assert.deepEqual(await set({}), ["ga_launch_ads.videos: The video The bakery is 6 seconds: Google takes 10 seconds or more here"]);
  await db.ga_videos.where({ id: video.id }).update({ length: null });
  assert.deepEqual(await set({}), []);
  assert.ok(warnings((await reviewOf(db, launch)).result).includes("ga_launch_ads.videos: The length of the video The bakery is not known: Google takes videos of 10 seconds or more here. Give it on the video"));
  // An asset group's assets are one row: none, or two.
  await db.ga_launch_ads.insert({ launch: launch.id, group: group.id, headlines: ["x"] });
  assert.ok((await set({})).includes("ga_launch_groups.null: An asset group's assets are one row of the launch's ads in it; it has 2"));
});

test("Performance Max: its bidding, signals, and what is Search's or Display's refused", async () => {
  const { db, launch, group } = await setup("performance_max");
  const t = async (more) => await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, ...more });
  await t({ kind: "topic", google_id: "45" });
  await t({ kind: "segment", google_id: "80102", negative: true });
  await t({ kind: "search_theme", name: "x".repeat(81) });
  await t({ kind: "search_theme", name: "sourdough delivery" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "sourdough", match_type: "PHRASE" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "logo" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Free delivery" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Baked at dawn" });
  await db.ga_launches.where({ id: launch.id }).update({ bidding: "MAXIMIZE_CLICKS", search_partners: true, optimized_targeting: true, channels: ["gmail"] });
  const { result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result), [
    "ga_launches.bidding: A Performance Max campaign bids with MAXIMIZE_CONVERSIONS or MAXIMIZE_CONVERSION_VALUE",
    "ga_launches.search_partners: Search partners are for Search launches: a Performance Max launch shows across all of Google's channels",
    "ga_launches.optimized_targeting: Optimised targeting is for Display launches",
    "ga_launches.channels: Channels are for Demand Gen launches",
    "ga_launch_targets.kind: A Performance Max asset group's signals are search_theme, segment or custom_segment: topics and placements are for Display launches",
    "ga_launch_targets.negative: A signal cannot be negative: Performance Max takes no exclusions here",
    "ga_launch_targets.name: A search theme is at most 80 characters; it is 81",
    "ga_launch_keywords.text: A Performance Max launch has no keywords: give its asset groups search themes instead",
    "ga_launch_assets.kind: A Performance Max launch's business name, pictures and logos are its asset groups': give them on the asset group's row of the launch's ads",
  ]);
  assert.ok(warnings(result).includes("ga_launch_targets.name: The same signal is there twice"));
  // Campaign callouts are taken, and sent as the campaign's.
  await db.ga_launch_targets.where({}).delete();
  await db.ga_launch_keywords.where({}).delete();
  await db.ga_launch_assets.where({ kind: "logo" }).delete();
  await db.ga_launches.where({ id: launch.id }).update({ bidding: "MAXIMIZE_CONVERSION_VALUE", search_partners: false, optimized_targeting: false, channels: null });
  const ok = await reviewOf(db, launch);
  assert.deepEqual(errors(ok.result), []);
  const { operations } = launches.operationsOf(ok.model, ok.result, { uploads: new Map() });
  assert.equal(operations.filter((o) => o.campaignAssetOperation?.create.fieldType === "CALLOUT").length, 2);
  const kinds = operations.map((op) => Object.keys(op)[0]);
  assert.ok(kinds.lastIndexOf("assetOperation") < kinds.indexOf("assetGroupOperation"), "the campaign's callouts are made before the asset group too");
  // Fifty-one search themes are too many.
  for (let i = 0; i < 51; i++) await t({ kind: "search_theme", name: `theme ${i}` });
  assert.ok(errors((await reviewOf(db, launch)).result).includes("ga_launch_groups.null: An asset group has at most 50 search themes; it has 51"));
});

test("a valid Demand Gen launch: a picture ad and a video ad, their ad group's locations, channels and audience", async () => {
  const { db, launch, group, media, video, targets } = await setup("demand_gen");
  const videoAd = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, name: "Winter film",
    headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Order by 8pm"],
    long_headlines: ["Slow-fermented sourdough, baked every morning", "Delivered to your door by breakfast", "Two days of fermenting, one bite"],
    descriptions: ["Order by 8pm for delivery tomorrow morning.", "Slow-fermented for two days.", "Free delivery over 20 pounds."],
    business_name: "Roadrunner Bakery", logos: [media.logo.id], videos: [video.id], call_to_action: "SHOP_NOW", path1: "bread", final_url: "https://bakery.example/film",
  });
  await db.ga_launches.where({ id: launch.id }).update({ channels: ["youtube_in_feed", "youtube_shorts", "discover", "gmail"] });
  const { model, result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result), []);
  assert.deepEqual(warnings(result), []);
  assert.equal(result.suffix, tracking.suffixFor("DEMAND_GEN"));

  const uploads = UPLOADS(media);
  const { operations, left } = launches.operationsOf(model, result, { uploads, videoAssets: new Map([["dQw4w9WgXcQ", `${C}/assets/900`]]) });
  const kinds = operations.map((op) => Object.keys(op)[0].replace(/Operation$/, ""));
  assert.deepEqual(kinds, [
    "campaignBudget", "campaign",
    "adGroup", "adGroupCriterion", "adGroupCriterion", // its location and language
    "audience", "adGroupCriterion",
    "adGroupAd", // the picture ad
    "asset", "adGroupAd", // the call to action, then the video ad
  ]);
  assert.deepEqual(left.map((t) => t.id), [targets[1].id], "the custom segment waits for its custom audience");
  const campaign = operations[1].campaignOperation.create;
  assert.equal(campaign.advertisingChannelType, "DEMAND_GEN");
  assert.equal(campaign.status, "PAUSED");
  assert.equal(campaign.networkSettings, undefined);
  assert.deepEqual(campaign.demandGenCampaignSettings, { upgradedTargeting: true });
  assert.equal(operations[0].campaignBudgetOperation.create.explicitlyShared, false);
  assert.deepEqual(operations[2].adGroupOperation.create, {
    resourceName: `${C}/adGroups/-3`, campaign: `${C}/campaigns/-2`, name: "Bread lovers", status: "PAUSED", audienceSetting: { useAudienceGrouped: true },
    demandGenAdGroupSettings: { channelControls: { selectedChannels: { youtubeInFeed: true, youtubeInStream: false, youtubeShorts: true, discover: true, gmail: true, display: false, maps: false } } },
  });
  assert.deepEqual(operations.slice(3, 5).map((o) => o.adGroupCriterionOperation.create), [
    { adGroup: `${C}/adGroups/-3`, status: "ENABLED", location: { geoTargetConstant: "geoTargetConstants/2826" } },
    { adGroup: `${C}/adGroups/-3`, status: "ENABLED", language: { languageConstant: "languageConstants/1000" } },
  ]);
  assert.deepEqual(operations[6].adGroupCriterionOperation.create, { adGroup: `${C}/adGroups/-3`, status: "ENABLED", audience: { audience: `${C}/audiences/-4` } });
  assert.deepEqual(operations[7].adGroupAdOperation.create, {
    adGroup: `${C}/adGroups/-3`,
    status: "PAUSED",
    ad: {
      name: "Winter pictures",
      finalUrls: ["https://bakery.example/winter"],
      demandGenMultiAssetAd: {
        headlines: [{ text: "Fresh Sourdough Daily" }, { text: "Baked Every Morning" }, { text: "Order by 8pm" }],
        descriptions: [{ text: "Order by 8pm for delivery tomorrow morning." }, { text: "Slow-fermented for two days, baked at dawn." }, { text: "Free delivery over 20 pounds." }],
        businessName: "Roadrunner Bakery",
        marketingImages: [{ asset: uploads.get(media.landscape.id) }],
        squareMarketingImages: [{ asset: uploads.get(media.square.id) }],
        portraitMarketingImages: [{ asset: uploads.get(media.portrait.id) }],
        tallPortraitMarketingImages: [{ asset: uploads.get(media.tall.id) }],
        logoImages: [{ asset: uploads.get(media.logo.id) }],
        callToActionText: "Shop now",
      },
    },
  });
  const film = operations[9].adGroupAdOperation.create.ad;
  assert.deepEqual(film.finalUrls, ["https://bakery.example/film"]);
  assert.equal(film.name, "Winter film", "Google requires a video ad's name");
  assert.deepEqual(film.demandGenVideoResponsiveAd.videos, [{ asset: `${C}/assets/900` }], "the account's video asset is used");
  assert.deepEqual(film.demandGenVideoResponsiveAd.businessName, { text: "Roadrunner Bakery" });
  assert.deepEqual(film.demandGenVideoResponsiveAd.logoImages, [{ asset: uploads.get(media.logo.id) }]);
  assert.deepEqual(film.demandGenVideoResponsiveAd.callToActions, [{ asset: operations[8].assetOperation.create.resourceName }]);
  assert.equal(film.demandGenVideoResponsiveAd.longHeadlines.length, 3);
  assert.equal(film.demandGenVideoResponsiveAd.breadcrumb1, "bread");
  const paths = assertFieldsOfVersion(operations);
  for (const p of ["ad_group.demand_gen_ad_group_settings.channel_controls", "ad_group_ad.ad.demand_gen_multi_asset_ad.tall_portrait_marketing_images", "ad_group_ad.ad.demand_gen_video_responsive_ad.long_headlines", "ad_group_criterion.audience.audience"]) {
    assert.ok(paths.has(p), p);
  }
  assert.ok(videoAd);
  // No channels: every channel.
  assert.deepEqual(demandgen.channelControlsOf({ channels: null }), { channelStrategy: "ALL_CHANNELS" });
});

test("Demand Gen: a video ad short of what it needs, a picture ad's limits, channels, bidding and targeting", async () => {
  const { db, launch, group, ad, media, video } = await setup("demand_gen");
  const film = await db.ga_launch_ads.insert({ launch: launch.id, group: group.id, videos: [video.id], headlines: ["Fresh Sourdough Daily"], final_url: "https://bakery.example/film" });
  let { result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result).filter((e) => e.startsWith("ga_launch_ads")), [
    "ga_launch_ads.descriptions: A Demand Gen video ad needs a description",
    "ga_launch_ads.business_name: A Demand Gen video ad needs the business name",
    "ga_launch_ads.long_headlines: A Demand Gen video ad needs a long headline",
    "ga_launch_ads.logos: A Demand Gen video ad needs a square logo",
  ]);
  assert.ok(warnings(result).includes("ga_launch_ads.headlines: Google asks for 3 headlines or more, so it has more to combine; it has 1"));
  await db.ga_launch_ads.where({ id: film.id }).delete();

  const set = async (values) => {
    await db.ga_launch_ads.where({ id: ad.id }).update(values);
    const { result } = await reviewOf(db, launch);
    await db.ga_launch_ads.where({ id: ad.id }).update(Object.fromEntries(Object.keys(values).map((k) => [k, ad[k] ?? null])));
    return errors(result).filter((e) => e.startsWith("ga_launch_ads"));
  };
  assert.deepEqual(await set({ pictures: [media.portrait.id] }), ["ga_launch_ads.pictures: A Demand Gen picture ad needs a landscape (1.91:1) or a square picture"]);
  assert.deepEqual(await set({ pictures: [media.square.id] }), [], "a square picture is enough");
  assert.deepEqual(await set({ logos: [media.wide.id] }), [
    "ga_launch_ads.logos: Wide logo: It fits none of the shapes the ad needs: Google wants another shape for LOGO",
    "ga_launch_ads.logos: A Demand Gen picture ad needs a square logo",
  ]);
  assert.deepEqual(await set({ headlines: ["Sourdough delivered to your door each morning"] }), [
    "ga_launch_ads.headlines: \"Sourdough delivered to your door each morning\" is 45 characters as Google counts them: a headline has at most 40",
  ]);
  assert.deepEqual(await set({ headlines: ["Sourdough to your door each morning"] }), [], "40 characters for Demand Gen, not 30");
  assert.deepEqual(await set({ call_to_action: "Order now" }), [`ga_launch_ads.call_to_action: A picture ad's call to action is one of ${demandgen.PICTURE_CALLS_TO_ACTION.join(", ")}; or leave it empty for Google's choice`]);
  assert.deepEqual(await set({ call_to_action: "SHOP_NOW" }), [], "written either way");
  // A video ad: pictures refused, a short video.
  await db.ga_videos.where({ id: video.id }).update({ length: 3 });
  const short = await set({ videos: [video.id], long_headline: "Slow-fermented sourdough", logos: [media.logo.id] });
  assert.deepEqual(short, [
    "ga_launch_ads.videos: The video The bakery is 3 seconds: Google takes 5 seconds or more here",
    "ga_launch_ads.pictures: A video ad takes no pictures: make a picture ad of them, beside it in the ad group",
  ]);
  await db.ga_videos.where({ id: video.id }).update({ length: 8 });
  await db.ga_launch_ads.where({ id: ad.id }).update({ videos: [video.id], pictures: [], long_headline: "Slow-fermented sourdough" });
  ({ result } = await reviewOf(db, launch));
  assert.ok(warnings(result).includes("ga_launch_ads.videos: The video The bakery is 8 seconds: under 10 it does not show in YouTube's in-stream places"));
  await db.ga_launch_ads.where({ id: ad.id }).update({ videos: null, pictures: ad.pictures, long_headline: null });

  // Channels, bidding, targeting and Search's parts.
  await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, kind: "placement", url: "news.example" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Free delivery" });
  await db.ga_launches.where({ id: launch.id }).update({ channels: ["tv"], bidding: "MANUAL_CPC", final_url_expansion: true, target_cpa_micros: null });
  ({ result } = await reviewOf(db, launch));
  assert.deepEqual(errors(result), [
    "ga_launches.bidding: A Demand Gen campaign bids with MAXIMIZE_CONVERSIONS, MAXIMIZE_CONVERSION_VALUE or MAXIMIZE_CLICKS",
    "ga_launches.final_url_expansion: Final URL expansion is for Performance Max launches",
    "ga_launch_groups.max_cpc_micros: With MANUAL_CPC, the ad group needs a bid, or the launch a highest cost per click",
    "ga_launches.channels: \"tv\" is not a channel: youtube_in_feed, youtube_in_stream, youtube_shorts, discover, gmail, display or maps",
    "ga_launch_targets.kind: A Demand Gen ad group is targeted by audience segments and custom segments: topics and placements are for Display launches",
    "ga_launch_assets.kind: A Demand Gen launch's ads carry their business name, pictures and logos themselves: give them on the ad",
  ]);
});

test("brand safety on Performance Max and Demand Gen launches (GA9.3)", async () => {
  for (const type of ["performance_max", "demand_gen"]) {
    const { db, launch, account } = await setup(type);
    await db.ga_account_exclusions.where({ account: account.id, placement: "gossip.example" }).delete();
    const { result } = await reviewOf(db, launch);
    assert.ok(warnings(result).includes("ga_launches.account: The account does not exclude gossip.example, as Bakery's brand safety settings say: tick Apply on them"), type);
    assert.deepEqual(errors(result), [], `${type}: a warning, not an error`);
  }
});

test("Check with Google: a Performance Max launch validated in one request, its pictures uploaded first", async (t) => {
  const state = { mutates: [] };
  const g = await fakeGoogleAds(t, { routes: [[(req) => req.path.endsWith("googleAds:mutate"), (req) => (state.mutates.push(req.body), {})]] });
  const db = fakeDb([BRIEFS]);
  const { launch, account, media, targets } = await setup("performance_max", { db });
  await db.ga_launch_targets.where({ id: targets[1].id }).delete(); // no custom segment: one request
  for (const [i, m] of Object.values(media).entries()) await db.ga_media_uploads.insert({ media: m.id, account: account.id, status: "ready", asset_resource: `${C}/assets/${501 + i}` });
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = launches.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", visits_actions: "purchase" }, log, extra);
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true });
  await launches.pass(db, context, NOW);
  assert.equal(state.mutates.length, 1);
  assert.equal(state.mutates[0].validateOnly, true);
  const ops = state.mutates[0].mutateOperations;
  assert.equal(ops.filter((o) => o.assetGroupOperation).length, 1);
  assert.equal(ops.filter((o) => o.audienceOperation).length, 1);
  const l = await db.ga_launches.where({ id: launch.id }).first();
  assert.equal(l.check_result, `Google found nothing to object to in ${ops.length} operations (the module has a warning)`);
  assert.equal(db.data.ga_changes.length, 0, "a check is not a change");
});
