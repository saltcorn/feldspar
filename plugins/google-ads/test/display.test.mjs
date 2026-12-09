// Display launches (GA9.5): a valid Display launch and the operations that would make it, with
// fields of the pinned version; a picture of the wrong shape and Google's other limits on a
// responsive display ad; targeting and optimised targeting; a launch to an account without the
// client's exclusions, and Apply; the sketch; Check with Google with a custom segment; and a
// targeting search, against the fake Google.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const launches = require("../launches.js");
const display = require("../display.js");
const targeting = require("../targeting.js");
const tracking = require("../tracking.js");
const { settingsOf, API_VERSION } = require("../settings.js");

const NOW = Date.parse("2026-12-09T10:00:00Z");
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

/** A client with brand safety settings, its account excluding part of them, and a valid Display launch. */
async function setup({ db = fakeDb([BRIEFS]) } = {}) {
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
  const safety = await db.ga_brand_safety.insert({ client: client.id, excluded_content: ["TRAGEDY", "SEXUALLY_SUGGESTIVE"], excluded_placements: "gossip.example\nhttps://www.rumours.example/" });
  for (const [i, e] of [{ type: "CONTENT_LABEL", content_label: "TRAGEDY" }, { type: "CONTENT_LABEL", content_label: "SEXUALLY_SUGGESTIVE" }, { type: "PLACEMENT", placement: "gossip.example" }, { type: "PLACEMENT", placement: "www.rumours.example" }].entries()) {
    await db.ga_account_exclusions.insert({ account: account.id, customer_id: CUSTOMER, resource_name: `${C}/customerNegativeCriteria/${70 + i}`, at_google: true, ...e });
  }
  const brief = await db.mk_briefs.insert({ title: "Winter bread", status: "published", live_url: "https://bakery.example/winter" });
  const landscape = await db.ga_media.insert({ name: "Loaves", kind: "picture", client: client.id, checks: checked("picture", ["MARKETING_IMAGE"]) });
  const square = await db.ga_media.insert({ name: "Loaf", kind: "picture", client: client.id, checks: checked("picture", ["SQUARE_MARKETING_IMAGE"]) });
  const logo = await db.ga_media.insert({ name: "Logo", kind: "logo", client: null, checks: checked("logo", ["LOGO"]) });
  const video = await db.ga_videos.insert({ youtube_id: "dQw4w9WgXcQ", title: "The bakery", client: client.id, checked_at: "2026-12-08T10:00:00Z" });
  const launch = await db.ga_launches.insert({
    name: "Winter bread banners", client: client.id, account: account.id, type: "display", goal: "sales", daily_budget_micros: 10 * M,
    bidding: "MAXIMIZE_CONVERSIONS", locations: [2826], languages: [1000], eu_political_ads: false, optimized_targeting: false,
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Bread lovers" });
  const ad = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, name: "Winter banner",
    headlines: ["Fresh Sourdough Daily", "Baked Every Morning"],
    long_headline: "Slow-fermented sourdough, baked every morning and delivered to your door",
    descriptions: ["Order by 8pm for delivery tomorrow morning."],
    business_name: "Roadrunner Bakery", call_to_action: "Order now",
    pictures: [landscape.id, square.id], logos: [logo.id], videos: [video.id], brief: String(brief.id),
  });
  const target = async (more) => await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, ...more });
  const targets = [
    await target({ kind: "segment", google_id: "80101", name: "Food & Dining/Cooking Enthusiasts" }),
    await target({ kind: "topic", google_id: "45", name: "Food & Drink" }),
    await target({ kind: "placement", url: "https://www.breadnews.example/" }),
    await target({ kind: "placement", url: "crumbs.example", negative: true }),
    await target({ kind: "custom_segment", name: "Sourdough bakers", members: [{ type: "KEYWORD", value: "sourdough starter" }, { type: "URL", value: "bread.example" }] }),
  ];
  return { db, client, conn, account, safety, brief, landscape, square, logo, video, launch, group, ad, targets };
}

const reviewOf = async (db, launch) => {
  const row = await db.ga_launches.where({ id: launch.id }).first();
  const model = await launches.load(db, SETTINGS, row, NOW);
  return { model, result: launches.review(model) };
};
const errors = (result) => launches.errorsIn(result.problems).map((p) => `${p.table}.${p.field}: ${p.message}`);
const warnings = (result) => result.problems.filter((p) => p.severity === "warning").map((p) => `${p.table}.${p.field}: ${p.message}`);

test("a valid Display launch: no problems, and the operations that make it, paused, with its targeting", async () => {
  const { db, launch, ad, targets, landscape, square, logo } = await setup();
  const { model, result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result), []);
  assert.deepEqual(warnings(result), []);
  assert.equal(result.suffix, tracking.suffixFor("DISPLAY"));

  const uploads = new Map([[landscape.id, `${C}/assets/501`], [square.id, `${C}/assets/502`], [logo.id, `${C}/assets/503`]]);
  const { operations, about, left } = launches.operationsOf(model, result, { uploads });
  const kinds = operations.map((op) => Object.keys(op)[0].replace(/Operation$/, ""));
  assert.deepEqual(kinds, [
    "campaignBudget", "campaign", "campaignCriterion", "campaignCriterion", // a location, a language
    "adGroup", "adGroupCriterion", "adGroupCriterion", "adGroupCriterion", "adGroupCriterion", // a segment, a topic, a site and an excluded one
    "asset", "adGroupAd", // the video, then the ad
  ]);
  const campaign = operations[1].campaignOperation.create;
  assert.equal(campaign.advertisingChannelType, "DISPLAY");
  assert.equal(campaign.status, "PAUSED");
  assert.deepEqual(campaign.networkSettings, { targetGoogleSearch: false, targetSearchNetwork: false, targetContentNetwork: true, targetPartnerSearchNetwork: false });
  assert.equal(campaign.finalUrlSuffix, tracking.SUFFIX);
  assert.deepEqual(operations[4].adGroupOperation.create, { resourceName: `${C}/adGroups/-3`, campaign: `${C}/campaigns/-2`, name: "Bread lovers", status: "PAUSED", type: "DISPLAY_STANDARD", optimizedTargetingEnabled: false });
  assert.deepEqual(operations.slice(5, 9).map((o) => o.adGroupCriterionOperation.create), [
    { adGroup: `${C}/adGroups/-3`, status: "ENABLED", userInterest: { userInterestCategory: `${C}/userInterests/80101` } },
    { adGroup: `${C}/adGroups/-3`, status: "ENABLED", topic: { topicConstant: "topicConstants/45" } },
    { adGroup: `${C}/adGroups/-3`, status: "ENABLED", placement: { url: "www.breadnews.example" } },
    { adGroup: `${C}/adGroups/-3`, status: "ENABLED", negative: true, placement: { url: "crumbs.example" } },
  ]);
  assert.deepEqual(left.map((t) => t.id), [targets[4].id], "the custom segment waits for its custom audience");
  assert.deepEqual(operations[9].assetOperation.create, { resourceName: `${C}/assets/-4`, youtubeVideoAsset: { youtubeVideoId: "dQw4w9WgXcQ" } });
  assert.deepEqual(operations[10].adGroupAdOperation.create, {
    adGroup: `${C}/adGroups/-3`,
    status: "PAUSED",
    ad: {
      finalUrls: ["https://bakery.example/winter"],
      responsiveDisplayAd: {
        headlines: [{ text: "Fresh Sourdough Daily" }, { text: "Baked Every Morning" }],
        longHeadline: { text: "Slow-fermented sourdough, baked every morning and delivered to your door" },
        descriptions: [{ text: "Order by 8pm for delivery tomorrow morning." }],
        businessName: "Roadrunner Bakery",
        marketingImages: [{ asset: `${C}/assets/501` }],
        squareMarketingImages: [{ asset: `${C}/assets/502` }],
        squareLogoImages: [{ asset: `${C}/assets/503` }],
        youtubeVideos: [{ asset: `${C}/assets/-4` }],
        callToActionText: "Order now",
      },
    },
  });
  assert.deepEqual(about.slice(9).map((a) => a.table), ["ga_launch_ads", "ga_launch_ads"]);

  // A video the account has already is used, not made again; a custom segment at the account is linked.
  const again = launches.operationsOf(model, result, { uploads, videoAssets: new Map([["dQw4w9WgXcQ", `${C}/assets/900`]]), customAudiences: new Map([[targets[4].id, `${C}/customAudiences/77`]]) });
  assert.equal(again.operations.filter((o) => o.assetOperation).length, 0);
  assert.equal(again.operations.at(-1).adGroupAdOperation.create.ad.responsiveDisplayAd.youtubeVideos[0].asset, `${C}/assets/900`);
  assert.deepEqual(again.operations.find((o) => o.adGroupCriterionOperation?.create.customAudience).adGroupCriterionOperation.create.customAudience, { customAudience: `${C}/customAudiences/77` });
  assert.deepEqual(again.left, []);

  // Every field the operations and the custom audience name is a field of the pinned version.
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
  const paths = new Set();
  for (const op of again.operations) {
    const [key, body] = Object.entries(op)[0];
    for (const p of walk(snake(key.replace(/Operation$/, "")), body.create, [])) paths.add(p);
  }
  for (const p of walk("custom_audience", display.customAudienceOf(targets[4], launch).create, [])) paths.add(p);
  for (const p of walk("customer_negative_criterion", display.exclusionOperations({ labels: ["TRAGEDY"], sites: ["a.example"] })[0].customerNegativeCriterionOperation.create, [])) paths.add(p);
  for (const p of paths) assert.ok(recorded[p], p);
  for (const p of ["ad_group.optimized_targeting_enabled", "ad_group_ad.ad.responsive_display_ad.long_headline", "ad_group_criterion.user_interest.user_interest_category", "custom_audience.members"]) assert.ok(paths.has(p), p);
});

test("a picture of the wrong shape, and Google's other limits on a responsive display ad", async () => {
  const { db, launch, ad, square, landscape, logo } = await setup();
  const set = async (values) => {
    await db.ga_launch_ads.where({ id: ad.id }).update(values);
    const { result } = await reviewOf(db, launch);
    await db.ga_launch_ads.where({ id: ad.id }).update(Object.fromEntries(Object.keys(values).map((k) => [k, ad[k] ?? null])));
    return errors(result).filter((e) => e.startsWith("ga_launch_ads"));
  };
  // A tall picture fits neither shape a display ad takes: refused, and the ad lacks its landscape one.
  const tall = await db.ga_media.insert({ name: "Tall loaf", kind: "picture", checks: checked("picture", ["TALL_PORTRAIT_MARKETING_IMAGE"]) });
  assert.deepEqual(await set({ pictures: [tall.id, square.id] }), [
    "ga_launch_ads.pictures: Tall loaf: It fits none of the shapes the ad needs: Google wants another shape for MARKETING_IMAGE; Google wants another shape for SQUARE_MARKETING_IMAGE",
    "ga_launch_ads.pictures: A responsive display ad needs a landscape picture (1.91:1)",
  ]);
  assert.deepEqual(await set({ pictures: [landscape.id] }), ["ga_launch_ads.pictures: A responsive display ad needs a square picture"]);
  assert.deepEqual(await set({ pictures: [landscape.id, square.id, logo.id] }), ["ga_launch_ads.pictures: Logo is a logo, not a picture"]);
  assert.deepEqual(await set({ pictures: [landscape.id, square.id, 999] }), ["ga_launch_ads.pictures: There is no file 999 in the media library"]);
  const other = await db.ga_clients.insert({ name: "Acme" });
  const theirs = await db.ga_media.insert({ name: "Anvil", kind: "picture", client: other.id, checks: checked("picture", ["SQUARE_MARKETING_IMAGE"]) });
  assert.deepEqual(await set({ pictures: [landscape.id, theirs.id] }), ["ga_launch_ads.pictures: Anvil is another client's"]);
  assert.deepEqual(await set({ pictures: Array(16).fill(landscape.id).map((v, i) => (i === 15 ? square.id : v)) }), [
    "ga_launch_ads.pictures: A responsive display ad has at most 15 pictures; it has 16",
    "ga_launch_ads.pictures: A picture is there twice",
  ]);

  // Texts: counts, widths (a wide character counts two), pins, the long headline and business name.
  assert.deepEqual(await set({ headlines: [] }), ["ga_launch_ads.headlines: A responsive display ad needs a headline"]);
  assert.deepEqual(await set({ headlines: ["a", "b", "c", "d", "e", "f"] }), ["ga_launch_ads.headlines: A responsive display ad has at most 5 headlines; it has 6"]);
  assert.deepEqual(await set({ headlines: ["焼きたてのパン焼きたてのパン焼きたて"] }), ["ga_launch_ads.headlines: \"焼きたてのパン焼きたてのパン焼きたて\" is 36 characters as Google counts them: a headline has at most 30"]);
  assert.deepEqual(await set({ headlines: [{ text: "Fresh Sourdough", pin: 1 }] }), ["ga_launch_ads.headlines: A display ad's texts are not pinned: Google places them for each shape"]);
  assert.deepEqual(await set({ long_headline: null, business_name: "Roadrunner Bakery of the Desert" }), [
    "ga_launch_ads.business_name: The business name is at most 25 characters; \"Roadrunner Bakery of the Desert\" is 31",
    "ga_launch_ads.long_headline: A responsive display ad needs a long headline",
  ]);
  assert.deepEqual(await set({ main_color: "#1a73e8" }), ["ga_launch_ads.accent_color: Give the main and the accent colour together, or neither"]);
  assert.deepEqual(await set({ main_color: "blue", accent_color: "#ffffff" }), ["ga_launch_ads.main_color: A colour is written like #1a73e8, not \"blue\""]);
  const nope = await db.ga_videos.insert({ youtube_id: "nope", problem: "\"nope\" is neither a YouTube video's id nor its address", checked_at: "2026-12-08T10:00:00Z" });
  assert.deepEqual(await set({ videos: [nope.id] }), ["ga_launch_ads.videos: The video nope: \"nope\" is neither a YouTube video's id nor its address"]);

  // No logo is Google's to fill: a warning.
  await db.ga_launch_ads.where({ id: ad.id }).update({ logos: [] });
  const { result } = await reviewOf(db, launch);
  assert.deepEqual(warnings(result), ["ga_launch_ads.logos: No logo: Google shows the ad without one where a logo would go"]);
});

test("targeting: each kind checked, Search parts refused, and who it reaches said plainly", async () => {
  const { db, launch, group, targets } = await setup();
  const t = async (more) => await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, ...more });
  await t({ kind: "segment", google_id: "cooking" });
  await t({ kind: "placement", url: "not a site" });
  await t({ kind: "custom_segment", members: [{ type: "APP", value: "com.example" }, { type: "KEYWORD", value: "one two three four five six seven eight nine ten eleven" }] });
  await t({ kind: "audience" });
  await t({ kind: "topic", google_id: "45" });
  await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "sourdough", match_type: "PHRASE" });
  await db.ga_launches.where({ id: launch.id }).update({ search_partners: true });
  const { result } = await reviewOf(db, launch);
  assert.deepEqual(errors(result), [
    "ga_launches.search_partners: Search partners are for Search launches: a Display launch shows on the Display Network",
    "ga_launch_targets.google_id: A segment is Google's id, a number: find it with a targeting search",
    "ga_launch_targets.url: A placement is a site's address, like news.example: not \"not a site\"",
    "ga_launch_targets.name: A custom segment needs a name: it is made at Google under it",
    "ga_launch_targets.members: A member is a KEYWORD or a URL, not {\"type\":\"APP\",\"value\":\"com.example\"}",
    "ga_launch_targets.members: \"one two three four five six seven eight nine ten eleven\" is too long: a custom segment's words are at most 80 characters and 10 words",
    "ga_launch_targets.kind: The kind is segment, custom_segment, topic or placement",
    "ga_launch_keywords.text: A Display launch has no keywords here: it is targeted by audiences, topics and placements",
  ]);
  assert.deepEqual(warnings(result), ["ga_launch_targets.google_id: The same targeting is there twice"]);

  // No targeting: said plainly, with optimised targeting off and on.
  await db.ga_launch_keywords.where({}).delete();
  await db.ga_launch_targets.where({}).delete();
  await db.ga_launches.where({ id: launch.id }).update({ search_partners: false });
  let r = (await reviewOf(db, launch)).result;
  assert.deepEqual(warnings(r), ["ga_launch_groups.null: No audiences, topics or placements: the ads show across the whole Display Network to anyone in the campaign's locations"]);
  await db.ga_launches.where({ id: launch.id }).update({ optimized_targeting: true });
  r = (await reviewOf(db, launch)).result;
  assert.deepEqual(warnings(r), [
    "ga_launches.optimized_targeting: Optimised targeting is on: Google shows the ads to people beyond the audiences chosen, where it expects them to convert",
    "ga_launch_groups.null: No audiences, topics or placements: Google finds the people itself, anywhere on the Display Network in the campaign's locations",
  ]);
  const { model, result: ok } = await reviewOf(db, launch);
  assert.equal(launches.operationsOf(model, ok).operations.find((o) => o.adGroupOperation).adGroupOperation.create.optimizedTargetingEnabled, true);

  // A Search launch takes no targeting rows and no optimised targeting.
  await t({ kind: "topic", google_id: "45" });
  await db.ga_launches.where({ id: launch.id }).update({ type: "search" });
  const search = errors((await reviewOf(db, launch)).result);
  assert.ok(search.includes("ga_launches.optimized_targeting: Optimised targeting is for Display launches"));
  assert.ok(search.includes("ga_launch_targets.kind: Audiences, topics and placements are for Display launches: a Search launch is targeted by its keywords"));
  assert.equal(targets.length, 5);
});

test("brand safety: a launch to an account without the client's exclusions is a warning, and Apply adds them", async (t) => {
  const state = { mutates: [] };
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        (req) => req.path.endsWith("googleAds:mutate"),
        (req) => {
          state.mutates.push(req.body);
          if (req.body.validateOnly) return {};
          return { mutateOperationResponses: req.body.mutateOperations.map((_, i) => ({ customerNegativeCriterionResult: { resourceName: `${C}/customerNegativeCriteria/${90 + i}` } })) };
        },
      ],
    ],
  });
  const db = fakeDb([BRIEFS]);
  const s = await setup({ db });
  const { launch, safety, account } = s;
  // The account has lost two of them.
  await db.ga_account_exclusions.where({ content_label: "SEXUALLY_SUGGESTIVE" }).update({ at_google: false });
  await db.ga_account_exclusions.where({ placement: "www.rumours.example" }).delete();
  let { result } = await reviewOf(db, launch);
  assert.deepEqual(warnings(result), ["ga_launches.account: The account does not exclude sexually suggestive and www.rumours.example, as Bakery's brand safety settings say: tick Apply on them"]);
  assert.deepEqual(errors(result), [], "a warning, not an error: the agency decides");

  // Apply: checked with Google, then sent through the change log, and written into the mirror.
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = launches.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard" }, log, extra);
  await db.ga_brand_safety.where({ id: safety.id }).update({ apply_requested: true, requested_by: 1 });
  await launches.pass(db, context, NOW);
  assert.deepEqual(state.mutates.map((m) => !!m.validateOnly), [true, false]);
  assert.deepEqual(state.mutates[1].mutateOperations, [
    { customerNegativeCriterionOperation: { create: { contentLabel: { type: "SEXUALLY_SUGGESTIVE" } } } },
    { customerNegativeCriterionOperation: { create: { placement: { url: "www.rumours.example" } } } },
  ]);
  const row = await db.ga_brand_safety.where({ id: safety.id }).first();
  assert.equal(row.apply_requested, false);
  assert.equal(row.apply_result, "Bakery ads: added 2 of 2");
  assert.equal(db.data.ga_changes.length, 2, "each operation of the write is in the change log");
  assert.equal(db.data.ga_changes[0].who, "user 1");
  assert.ok(await db.ga_account_exclusions.where({ account: account.id, resource_name: `${C}/customerNegativeCriteria/90`, content_label: "SEXUALLY_SUGGESTIVE" }).first());
  ({ result } = await reviewOf(db, launch));
  assert.deepEqual(warnings(result), []);

  // Nothing missing: nothing sent. Settings Google would not know: refused before Google, and kept on the row.
  await db.ga_brand_safety.where({ id: safety.id }).update({ apply_requested: true });
  await launches.pass(db, context, NOW + 1000);
  assert.equal(state.mutates.length, 2);
  assert.equal((await db.ga_brand_safety.where({ id: safety.id }).first()).apply_result, "Bakery ads: has them all");
  await db.ga_brand_safety.where({ id: safety.id }).update({ excluded_content: ["GORE"], apply_requested: true });
  await launches.pass(db, context, NOW + 2000);
  const bad = await db.ga_brand_safety.where({ id: safety.id }).first();
  assert.match(bad.apply_result, /^Not applied: "GORE" is not one of Google's content labels/);
  assert.equal(bad.problems.length, 1);

  // A client without settings: a warning on every Display launch.
  await db.ga_brand_safety.where({ id: safety.id }).delete();
  ({ result } = await reviewOf(db, launch));
  assert.deepEqual(warnings(result), ["ga_launches.client: Bakery has no brand safety settings, so nothing keeps the ads from sensitive content Google allows: add them in Google ads brand safety"]);
});

test("the sketch: the parts at each shape, labelled as the module's and not Google's", async () => {
  const { db, launch, ad, landscape, square, logo } = await setup();
  const { result } = await reviewOf(db, launch);
  const sketch = result.sketches.get(ad.id);
  assert.equal(sketch.note, display.SKETCH_NOTE);
  assert.match(sketch.note, /not Google's rendering/);
  assert.deepEqual(sketch.counts, { headlines: 2, descriptions: 1, landscape_pictures: 1, square_pictures: 1, logos: 1, videos: 1 });
  const [banner, squareBanner, native, text] = sketch.formats;
  assert.deepEqual([banner.picture.media, banner.picture.shape, banner.logo.media, banner.headline], [landscape.id, "1.91:1", logo.id, "Fresh Sourdough Daily"]);
  assert.deepEqual([squareBanner.picture.media, squareBanner.headline], [square.id, "Slow-fermented sourdough, baked every morning and delivered to your door"]);
  assert.equal(native.picture.media, landscape.id);
  assert.deepEqual([text.picture, text.logo, text.call_to_action, text.colours], [null, null, "Order now", "(Google's choice)"]);
});

test("Check with Google: the Display launch validated, and its custom segment checked on its own", async (t) => {
  const state = { mutates: [], audiences: [] };
  let audienceAnswer = () => ({});
  const g = await fakeGoogleAds(t, {
    routes: [
      [(req) => req.path.endsWith("googleAds:mutate"), (req) => (state.mutates.push(req.body), {})],
      [(req) => req.path.endsWith("customAudiences:mutate"), (req) => (state.audiences.push(req.body), audienceAnswer(req.body))],
    ],
  });
  const db = fakeDb([BRIEFS]);
  const { launch, account, ad, targets, landscape, square, logo, video } = await setup({ db });
  for (const [m, n] of [[landscape, 501], [square, 502], [logo, 503]]) {
    await db.ga_media_uploads.insert({ media: m.id, account: account.id, status: "ready", asset_resource: `${C}/assets/${n}` });
  }
  // The account has the video already (the mirror's asset).
  await db.ga_assets.insert({ account: account.id, customer_id: CUSTOMER, resource_name: `${C}/assets/900`, youtube_video_id: "dQw4w9WgXcQ", at_google: true });
  audienceAnswer = () =>
    failure(400, "INVALID_ARGUMENT", [
      {
        errorCode: { customAudienceError: "NAME_ALREADY_USED" },
        message: "New name in the custom audience operation is already used.",
        location: { fieldPathElements: [{ fieldName: "operations", index: 0 }, { fieldName: "create" }, { fieldName: "name" }] },
      },
    ]);
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = launches.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", visits_actions: "purchase" }, log, extra);
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true });
  await launches.pass(db, context, NOW);

  assert.equal(state.mutates.length, 1);
  assert.equal(state.mutates[0].validateOnly, true);
  assert.equal(state.mutates[0].mutateOperations.filter((o) => o.assetOperation).length, 0, "the account's video asset is used");
  assert.deepEqual(state.audiences, [
    {
      operations: [
        {
          create: {
            name: "Sourdough bakers",
            description: "Made for the launch Winter bread banners",
            type: "AUTO",
            members: [{ memberType: "KEYWORD", keyword: "sourdough starter" }, { memberType: "URL", url: "https://bread.example" }],
          },
        },
      ],
      validateOnly: true,
    },
  ]);
  const l = await db.ga_launches.where({ id: launch.id }).first();
  assert.equal(l.check_result, "Google objected to one thing: see Google's objections on the launch and its parts; a custom segment was checked on its own, and is linked to its ad group when published");
  assert.deepEqual((await db.ga_launch_targets.where({ id: targets[4].id }).first()).google_problems, [
    { message: "New name in the custom audience operation is already used.", code: "customAudienceError.NAME_ALREADY_USED", field: "operations[0].create.name" },
  ]);
  assert.deepEqual((await db.ga_launch_targets.where({ id: targets[0].id }).first()).google_problems, []);
  assert.equal(db.data.ga_changes.length, 0, "a check is not a change");
  // The review wrote the sketch on the ad.
  assert.equal((await db.ga_launch_ads.where({ id: ad.id }).first()).sketch.note, display.SKETCH_NOTE);
  assert.ok(video);
});

test("a targeting search: Google's segments and topics read once and searched in the module, and an account's placements", async (t) => {
  const queries = [];
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        (req) => req.path.endsWith("googleAds:search"),
        (req) => {
          const q = req.body.query;
          queries.push(q);
          if (q.includes("FROM user_interest")) {
            return {
              results: [
                { userInterest: { resourceName: `${C}/userInterests/80101`, userInterestId: "80101", name: "Food & Dining/Cooking Enthusiasts", taxonomyType: "AFFINITY" } },
                { userInterest: { resourceName: `${C}/userInterests/80432`, userInterestId: "80432", name: "Baking Supplies", taxonomyType: "IN_MARKET" } },
                { userInterest: { resourceName: `${C}/userInterests/80500`, userInterestId: "80500", name: "Sports Fans", taxonomyType: "AFFINITY" } },
              ],
            };
          }
          if (q.includes("FROM topic_constant")) {
            return { results: [{ topicConstant: { resourceName: "topicConstants/45", id: "45", path: ["", "Food & Drink"] } }, { topicConstant: { resourceName: "topicConstants/122", id: "122", path: ["", "Food & Drink", "Cooking & Recipes", "Baked Goods"] } }] };
          }
          if (q.includes("FROM group_placement_view")) {
            return {
              results: [
                { groupPlacementView: { placement: "breadnews.example", placementType: "WEBSITE", displayName: "Bread News", targetUrl: "breadnews.example" }, metrics: { impressions: "120" } },
                { groupPlacementView: { placement: "games.example", placementType: "WEBSITE", displayName: "Games", targetUrl: "games.example" }, metrics: { impressions: "900" } },
              ],
            };
          }
          return failure(400, "INVALID_ARGUMENT", [{ errorCode: { queryError: "UNEXPECTED" }, message: q }]);
        },
      ],
    ],
  });
  const db = fakeDb([BRIEFS]);
  const { account } = await setup({ db });
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = launches.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", visits_actions: "purchase" }, log, extra);
  const ask = async (kind, query) => (await db.ga_targeting_searches.insert({ account: account.id, kind, query })).id;
  const a = await ask("segment", "bak");
  const b = await ask("segment", "cooking food");
  const c = await ask("topic", "baked");
  const d = await ask("placement", "bread");
  const e = await ask("placement", "https://www.flour.example/blog");
  const f = await ask("audience", "x");
  await launches.pass(db, context, NOW);
  const row = async (id) => await db.ga_targeting_searches.where({ id }).first();
  assert.deepEqual((await row(a)).results, [{ google_id: "80432", name: "Baking Supplies", kind: "in_market" }]);
  assert.deepEqual((await row(b)).results, [{ google_id: "80101", name: "Food & Dining/Cooking Enthusiasts", kind: "affinity" }]);
  assert.deepEqual((await row(c)).results, [{ google_id: "122", name: "Food & Drink / Cooking & Recipes / Baked Goods" }]);
  assert.deepEqual((await row(d)).results, [{ url: "breadnews.example", name: "Bread News", type: "WEBSITE", impressions: 120 }]);
  assert.deepEqual((await row(e)).results, [{ url: "www.flour.example/blog", name: "www.flour.example/blog", type: "WEBSITE", impressions: null, typed: true }]);
  assert.equal((await row(f)).status, "failed");
  for (const id of [a, b, c, d, e]) assert.equal((await row(id)).status, "done");
  // Segments and topics were read once for the five searches; placements once each.
  assert.equal(queries.filter((q) => q.includes("FROM user_interest")).length, 1);
  assert.equal(queries.filter((q) => q.includes("FROM topic_constant")).length, 1);
  assert.equal(queries.filter((q) => q.includes("FROM group_placement_view")).length, 2);
  assert.match(queries.find((q) => q.includes("FROM group_placement_view")), /segments\.date BETWEEN '2026-11-10' AND '2026-12-09'/);
  assert.ok(targeting.matches("Food & Dining/Cooking Enthusiasts", "cook"));
});
