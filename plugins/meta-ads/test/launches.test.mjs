// Launches (MA6.6), against the fake Graph server and the in-memory tables: a valid launch reviewed
// and checked with Meta (creating nothing), each of the client's limits, a brief that holds the
// launch at draft and then gives its landing address, the URL tags that cannot be removed, Meta's
// objections from recorded `validate_only` answers written to the rows they concern, a check that
// waits for its media to reach the ad account, and targeting searches.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGraph, APP_ID, APP_SECRET } from "./fake-graph.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const { check } = require("../checks.js");
const launches = require("../launches.js");
const { URL_TAGS, review, spendByMonth, campaignParams, adsetParams, creativeParams, targetingOf, newContext, heard, pass, money } = launches;

const T0 = Date.parse("2027-04-10T09:00:00Z");
const DAY = 24 * 60 * 60 * 1000;

/** The Marketing module's briefs, as it declares them (the part read here). */
const BRIEFS = {
  name: "mk_briefs",
  fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }, { name: "images", type: "json" }],
};

/** What the media service writes on a picture of `width` × `height`. */
const picture = (name, width, height, client) => {
  const checks = check({ kind: "image", format: "jpeg", width, height, size: 200000 });
  return { name, file: `media/${name}`, client, kind: "image", format: "jpeg", width, height, size: 200000, checks, fits: checks.fits, checked_file: `media/${name}`, checked_at: new Date(T0).toISOString() };
};

const errors = (problems) => problems.filter((p) => p.severity === "error");
const messages = (problems) => problems.map((p) => p.message);

/**
 * A client with its limits, its ad account, page, Instagram account and dataset, a published brief
 * and an unpublished one, two pictures in the library, and a valid sales launch of one ad set and
 * one ad.
 */
async function setup(t, { routes = [] } = {}) {
  const g = await fakeGraph(t);
  g.serve(routes);
  const db = fakeDb([BRIEFS]);
  const conn = await db.ma_connections.insert({ name: "agency", token: "EAAsystemuserfortests" });
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR", daily_budget_limit: 10000, monthly_spend_limit: 300000 });
  const other = await db.ma_clients.insert({ name: "Other Ltd", currency: "EUR" });
  const acct = await db.ma_accounts.insert({ meta_id: "111", name: "Account 111", client: client.id, connection: conn.id, currency: "EUR", timezone: "Europe/Copenhagen", status: "active", status_code: 1, reachable: true });
  const page = await db.ma_assets.insert({ kind: "page", meta_id: "501", name: "Client page", client: client.id, connection: conn.id });
  const ig = await db.ma_assets.insert({ kind: "instagram", meta_id: "601", name: "client_ig", client: client.id, connection: conn.id });
  const dataset = await db.ma_assets.insert({ kind: "dataset", meta_id: "701", name: "Client dataset", client: client.id, connection: conn.id });
  const otherDataset = await db.ma_assets.insert({ kind: "dataset", meta_id: "702", name: "Other dataset", client: other.id, connection: conn.id });
  const live = await db.mk_briefs.insert({ title: "Spring sale", status: "published", live_url: "https://shop.example.com/landing/spring" });
  const building = await db.mk_briefs.insert({ title: "Summer", status: "building", live_url: null });
  const square = await db.ma_media.insert(picture("square.jpg", 1080, 1080, client.id));
  const tall = await db.ma_media.insert(picture("tall.jpg", 1080, 1920, client.id));
  const launch = await db.ma_launches.insert({
    name: "Spring sale", client: client.id, account: acct.id, objective: "OUTCOME_SALES", budget_level: "adset",
    start_time: new Date(T0 + 2 * DAY).toISOString(), end_time: new Date(T0 + 12 * DAY).toISOString(),
  });
  const adset = await db.ma_launch_adsets.insert({
    launch: launch.id, name: "Denmark 25-54", locations: { countries: ["DK"] }, age_min: 25, age_max: 54,
    interests: [{ id: "6003107902433", name: "Football" }], dataset: dataset.id, conversion_event: "PURCHASE", daily_budget: 5000,
  });
  const ad = await db.ma_launch_ads.insert({
    launch: launch.id, adset: adset.id, name: "Spring 1", media: [square.id], primary_texts: ["Everything 20% off this week"],
    headlines: ["Spring sale"], descriptions: [], call_to_action: "SHOP_NOW", page: page.id, instagram: ig.id, brief: String(live.id),
  });
  const logged = [];
  const log = Object.assign(() => {}, { error: (line) => logged.push(line) });
  t.after(() => assert.deepEqual(logged, [], "nothing was logged as an error"));
  const configuration = { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: APP_SECRET };
  const context = newContext(configuration, log, { limiter: new Limiter(), sleep: async () => {}, now: () => T0 });
  const run = async (at = T0) => await pass(db, context, at);
  const changed = (table, row) => heard(context, table, { table, op: "update", row, own: false });
  /** The launch's pictures, ready at the ad account as the media service leaves them. */
  const uploaded = async () => {
    await db.ma_media_uploads.insert({ media: square.id, account: acct.id, status: "ready", image_hash: "hash-square" });
    await db.ma_media_uploads.insert({ media: tall.id, account: acct.id, status: "ready", image_hash: "hash-tall" });
  };
  const get = async (table, id) => await db[table].where({ id }).first();
  return { g, db, conn, client, other, acct, page, ig, dataset, otherDataset, live, building, square, tall, launch, adset, ad, run, changed, uploaded, get, context };
}

/** Meta, answering everything a check sends as it would a valid launch. */
const VALID = [
  [(r) => r.method === "POST" && r.path === "/v27.0/act_111/campaigns", { success: true }],
  [(r) => r.method === "POST" && r.path === "/v27.0/act_111/adcreatives", { success: true }],
  [(r) => r.path === "/v27.0/act_111/delivery_estimate", { data: [{ estimate_mau_lower_bound: 310000, estimate_mau_upper_bound: 365000, estimate_ready: true }] }],
  [(r) => r.path === "/v27.0/act_111/generatepreviews", (r) => ({ data: [{ body: `<iframe src="https://www.facebook.com/ads/api/preview_iframe.php?f=${r.query.ad_format}"></iframe>` }] })],
];

test("a valid launch: no problems, the brief's landing address, the URL tags", async (t) => {
  const s = await setup(t);
  await s.run();
  const launch = await s.get("ma_launches", s.launch.id);
  assert.deepEqual(errors(launch.problems), [], "a valid launch has no errors");
  // A square picture with Advantage+ placements (all of them): a warning, naming those it misses.
  assert.deepEqual(messages(launch.problems), ["square.jpg: Not shown well in stories, reels: Meta wants 9:16 in stories; this is 1:1; Meta wants 9:16 in reels; this is 1:1"]);
  assert.equal(launch.held_because, null);
  assert.equal(launch.status, "draft");
  const ad = await s.get("ma_launch_ads", s.ad.id);
  assert.equal(ad.landing_url, "https://shop.example.com/landing/spring", "the brief's live address");
  assert.equal(ad.url_tags, URL_TAGS);
  assert.match(URL_TAGS, /utm_source=facebook&utm_medium=paid&.*utm_content=\{\{ad\.id\}\}/);
  assert.equal(s.g.calls.length, 0, "a review calls nothing at Meta");

  // The tags cannot be removed: an edit is put back at the next review, and publishing never reads them.
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ url_tags: "" });
  s.changed("ma_launch_ads", { id: s.ad.id, launch: s.launch.id });
  await s.run(T0 + 1000);
  assert.equal((await s.get("ma_launch_ads", s.ad.id)).url_tags, URL_TAGS);
  const creative = creativeParams({ ...ad, url_tags: "" }, { media: [{ kind: "image", upload: { image_hash: "h" } }], page: s.page, instagram: null, landing_url: ad.landing_url });
  assert.equal(creative.url_tags, URL_TAGS);
});

test("check with Meta: validate_only for the campaign and creative, the audience, previews, and nothing created", async (t) => {
  const s = await setup(t, { routes: VALID });
  await s.uploaded();
  await s.db.ma_launches.where({ id: s.launch.id }).update({ check_requested: true });
  await s.run();

  const launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.check_requested, false);
  assert.equal(launch.check_result, "Meta found nothing to object to (the module has a warning)");
  assert.deepEqual(launch.meta_problems, []);
  assert.equal(launch.checked_at, new Date(T0).toISOString());

  const writes = s.g.calls.filter((c) => c.method === "POST");
  assert.equal(writes.length, 2, "the campaign and the creative");
  for (const w of writes) assert.equal(w.form.execution_options, '["validate_only"]', `${w.path} only checked`);
  const campaign = writes.find((w) => w.path.endsWith("/campaigns")).form;
  assert.equal(campaign.status, "PAUSED");
  assert.equal(campaign.objective, "OUTCOME_SALES");
  assert.equal(campaign.special_ad_categories, "[]");
  assert.equal(campaign.is_adset_budget_sharing_enabled, "false");
  const creative = writes.find((w) => w.path.endsWith("/adcreatives")).form;
  assert.equal(creative.url_tags, URL_TAGS);
  const story = JSON.parse(creative.object_story_spec);
  assert.deepEqual(story, {
    page_id: "501",
    instagram_user_id: "601",
    link_data: {
      link: "https://shop.example.com/landing/spring", image_hash: "hash-square", message: "Everything 20% off this week", name: "Spring sale",
      call_to_action: { type: "SHOP_NOW", value: { link: "https://shop.example.com/landing/spring" } },
    },
  });
  assert.equal(await s.db.ma_changes.count(), 0, "a check is not a change");

  const estimate = s.g.calls.find((c) => c.path.endsWith("/delivery_estimate"));
  assert.equal(estimate.query.optimization_goal, "OFFSITE_CONVERSIONS");
  assert.deepEqual(JSON.parse(estimate.query.promoted_object), { pixel_id: "701", custom_event_type: "PURCHASE" });
  const spec = JSON.parse(estimate.query.targeting_spec);
  assert.deepEqual(spec.geo_locations, { countries: ["DK"] });
  assert.deepEqual(spec.flexible_spec, [{ interests: [{ id: "6003107902433", name: "Football" }] }]);
  assert.deepEqual(spec.targeting_automation, { advantage_audience: 1 });
  assert.equal(spec.publisher_platforms, undefined, "Advantage+ placements name none");
  const adset = await s.get("ma_launch_adsets", s.adset.id);
  assert.equal(adset.audience_low, 310000);
  assert.equal(adset.audience_high, 365000);
  assert.deepEqual(adset.meta_problems, []);

  const ad = await s.get("ma_launch_ads", s.ad.id);
  assert.deepEqual(ad.meta_problems, []);
  // Advantage+ placements: a preview in every placement, Instagram's too (the ad has an account).
  assert.deepEqual(ad.previews.map((p) => p.ad_format), [
    "MOBILE_FEED_STANDARD", "DESKTOP_FEED_STANDARD", "INSTAGRAM_STANDARD", "FACEBOOK_STORY_MOBILE", "INSTAGRAM_STORY", "FACEBOOK_REELS_MOBILE", "INSTAGRAM_REELS", "RIGHT_COLUMN_STANDARD",
  ]);
  assert.match(ad.previews[0].body, /f=MOBILE_FEED_STANDARD/);
  const preview = s.g.calls.find((c) => c.path.endsWith("/generatepreviews"));
  assert.equal(JSON.parse(preview.query.creative).url_tags, URL_TAGS);
});

test("check with Meta waits for the launch's pictures to reach the ad account, and asks for them", async (t) => {
  const s = await setup(t, { routes: VALID });
  await s.db.ma_launches.where({ id: s.launch.id }).update({ check_requested: true });
  await s.run();
  let launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.check_requested, true, "still asked for");
  assert.equal(launch.check_result, "Waiting for a picture or film to reach the ad account");
  const ups = await s.db.ma_media_uploads.where({ account: s.acct.id }).rows();
  assert.deepEqual(ups.map((u) => [u.media, u.status]), [[s.square.id, "wanted"]], "the upload is asked of the media service");
  assert.equal(s.g.calls.length, 0, "nothing sent to Meta yet");

  await s.db.ma_media_uploads.where({ media: s.square.id }).update({ status: "ready", image_hash: "hash-square" });
  await s.run(T0 + 60 * 1000);
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.check_requested, false);
  assert.match(launch.check_result, /^Meta found nothing/);
});

test("a check is not sent while the module finds errors", async (t) => {
  const s = await setup(t, { routes: VALID });
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 20000 });
  await s.db.ma_launches.where({ id: s.launch.id }).update({ check_requested: true });
  await s.run();
  const launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.check_requested, false);
  assert.match(launch.check_result, /^Not sent to Meta: the module found a problem/);
  assert.equal(s.g.calls.length, 0);
});

test("Meta's objections, from recorded validate_only answers, on the rows they concern", async (t) => {
  // As Meta answers: a campaign it refuses, a targeting it refuses, and a creative whose text breaks a policy.
  const s = await setup(t, {
    routes: [
      [(r) => r.method === "POST" && r.path === "/v27.0/act_111/campaigns", {
        error: {
          message: "Invalid parameter", type: "OAuthException", code: 100, error_subcode: 1885183, is_transient: false,
          error_user_title: "Ads creative post was created by an app that is in development mode",
          error_user_msg: "The app must be set to live mode for its ads to be shown publicly.", fbtrace_id: "AbCdEf1",
        },
      }],
      [(r) => r.path === "/v27.0/act_111/delivery_estimate", {
        error: {
          message: "Invalid parameter", type: "OAuthException", code: 100, error_subcode: 1870189,
          error_user_title: "Age max must be at least 65", error_user_msg: "With Advantage+ audience on, the maximum age must be 65.",
          error_data: { blame_field_specs: [["targeting", "age_max"]] }, fbtrace_id: "AbCdEf2",
        },
      }],
      [(r) => r.method === "POST" && r.path === "/v27.0/act_111/adcreatives", {
        error: {
          message: "Invalid parameter", type: "OAuthException", code: 100, error_subcode: 1487390,
          error_user_title: "Text Not Allowed", error_user_msg: "The ad text implies knowledge of personal attributes.", fbtrace_id: "AbCdEf3",
        },
      }],
    ],
  });
  await s.uploaded();
  await s.db.ma_launches.where({ id: s.launch.id }).update({ check_requested: true });
  await s.run();

  const launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.check_result, "Meta objected to 3 things: see Meta's objections on the launch, its ad sets and its ads");
  assert.deepEqual(launch.meta_problems, [{
    message: "The app must be set to live mode for its ads to be shown publicly.", title: "Ads creative post was created by an app that is in development mode",
    code: 100, subcode: 1885183, fbtrace_id: "AbCdEf1",
  }]);
  const adset = await s.get("ma_launch_adsets", s.adset.id);
  assert.equal(adset.meta_problems.length, 1);
  assert.equal(adset.meta_problems[0].message, "With Advantage+ audience on, the maximum age must be 65.");
  assert.deepEqual(adset.meta_problems[0].fields, [["targeting", "age_max"]]);
  assert.equal(adset.audience_low, null, "no estimate for a targeting Meta refuses");
  const ad = await s.get("ma_launch_ads", s.ad.id);
  assert.equal(ad.meta_problems[0].message, "The ad text implies knowledge of personal attributes.");
  assert.deepEqual(ad.previews, [], "no previews of a creative Meta refuses");
  assert.equal(launch.check_requested, false);
});

test("the client's limits: daily budget, lifetime budget a day, the month with what is spent, the currency", async (t) => {
  const s = await setup(t);
  const model = async () => await launches.load(s.db, { briefs_table: "mk_briefs" }, await s.get("ma_launches", s.launch.id), T0);
  const problems = async () => review(await model(), T0).problems;

  // The ad set's daily budget over the client's 100.00 EUR.
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 12000 });
  assert.deepEqual(messages(errors(await problems())), ["The ad set Denmark 25-54's daily budget of 120.00 EUR is over Client Ltd's limit of 100.00 EUR"]);

  // A lifetime budget of 1,500.00 over ten days is 150.00 a day.
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: null, lifetime_budget: 150000 });
  assert.deepEqual(messages(errors(await problems())), ["The ad set Denmark 25-54's lifetime budget comes to 150.00 EUR a day, over Client Ltd's daily limit of 100.00 EUR"]);

  // The month: 90.00 a day from the 12th to the 22nd of April is 900.00 (the last day counts
  // whole); with 2,500.00 spent this month by the client's EUR accounts that is over 3,000.00.
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 9000, lifetime_budget: null });
  assert.deepEqual(errors(await problems()), []);
  const usd = await s.db.ma_accounts.insert({ meta_id: "222", client: s.client.id, currency: "USD", reachable: true });
  for (const [account, day, spend] of [[s.acct.id, "2027-04-02", 1500], [s.acct.id, "2027-04-09", 1000], [s.acct.id, "2027-03-31", 900], [usd.id, "2027-04-03", 5000]]) {
    await s.db.ma_insights.insert({ account, ad_meta_id: `ad-${day}-${account}`, day, spend });
  }
  assert.equal((await model()).spentThisMonth, 250000, "April's EUR spend, in cents; March's and the USD account's not counted");
  assert.deepEqual(messages(errors(await problems())), ["In April 2027 the launch could spend up to 900.00 EUR, and 2,500.00 EUR has been spent already: over Client Ltd's monthly limit of 3,000.00 EUR"]);

  // With no end, the next month is a whole one: 31 days of 100.00 is over 3,000.00 in May.
  await s.db.ma_insights.where({ account: s.acct.id }).delete();
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 10000 });
  await s.db.ma_launches.where({ id: s.launch.id }).update({ end_time: null });
  assert.deepEqual(messages(errors(await problems())), ["In May 2027 the launch could spend up to 3,100.00 EUR: over Client Ltd's monthly limit of 3,000.00 EUR"]);
  await s.db.ma_launches.where({ id: s.launch.id }).update({ end_time: new Date(T0 + 12 * DAY).toISOString() });

  // A campaign budget is checked the same, and the ad sets may then have none.
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: null });
  await s.db.ma_launches.where({ id: s.launch.id }).update({ budget_level: "campaign", daily_budget: 10001 });
  assert.deepEqual(messages(errors(await problems())), ["The campaign's daily budget of 100.01 EUR is over Client Ltd's limit of 100.00 EUR"]);
  await s.db.ma_launches.where({ id: s.launch.id }).update({ daily_budget: 8000 });
  assert.deepEqual(errors(await problems()), []);

  // The account spends in another currency than the client's limits: nothing may be launched from it.
  await s.db.ma_accounts.where({ id: s.acct.id }).update({ currency: "USD" });
  assert.deepEqual(messages(errors(await problems())), ["Client Ltd's limits are in EUR, and the ad account spends USD: the limits cannot be applied, so nothing may be launched from it"]);
});

test("the schedule, the dataset of a sales ad set, and the rest of the module's checks", async (t) => {
  const s = await setup(t);
  const problems = async () => review(await launches.load(s.db, { briefs_table: "mk_briefs" }, await s.get("ma_launches", s.launch.id), T0), T0).problems;
  const only = async (field) => messages(errors(await problems()).filter((p) => p.field === field));

  await s.db.ma_launches.where({ id: s.launch.id }).update({ start_time: new Date(T0 - DAY).toISOString() });
  assert.deepEqual(await only("start_time"), ["The launch starts in the past: give a later start, or none to start when it is turned on"]);
  await s.db.ma_launches.where({ id: s.launch.id }).update({ start_time: null, end_time: new Date(T0 - 1000).toISOString() });
  assert.deepEqual(await only("end_time"), ["The launch ends in the past"]);
  await s.db.ma_launches.where({ id: s.launch.id }).update({ end_time: null });
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: null, lifetime_budget: 50000 });
  assert.deepEqual(await only("end_time"), ["A lifetime budget needs the launch to have an end"]);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 5000, lifetime_budget: null });
  await s.db.ma_launches.where({ id: s.launch.id }).update({ end_time: new Date(T0 + 12 * DAY).toISOString() });

  // A sales ad set with no dataset, another client's, and no event.
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ dataset: null });
  assert.deepEqual(await only("dataset"), ["A sales ad set needs the client's dataset, the one Visits sends conversions to"]);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ dataset: s.otherDataset.id, conversion_event: null });
  assert.deepEqual(await only("dataset"), ["The dataset Other dataset is not Client Ltd's"]);
  assert.deepEqual(await only("conversion_event"), ["Say which event of the dataset it optimises for, like PURCHASE"]);
  // A traffic campaign needs none.
  await s.db.ma_launches.where({ id: s.launch.id }).update({ objective: "OUTCOME_TRAFFIC" });
  assert.deepEqual(errors(await problems()), []);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ optimization_goal: "OFFSITE_CONVERSIONS" });
  assert.deepEqual(await only("optimization_goal"), ["OUTCOME_TRAFFIC optimises for LANDING_PAGE_VIEWS, LINK_CLICKS, REACH, IMPRESSIONS"]);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ optimization_goal: null, dataset: s.dataset.id, conversion_event: "PURCHASE" });
  await s.db.ma_launches.where({ id: s.launch.id }).update({ objective: "OUTCOME_SALES" });

  // Placements the picture does not fit: refused when it fits none, a warning when it misses some.
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ placements: ["stories", "reels"] });
  assert.match((await only("media"))[0], /^square\.jpg: It fits none of the ad's placements: Meta wants 9:16 in stories/);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ placements: ["feed", "stories"] });
  assert.deepEqual(await only("media"), []);
  assert.match((await problems()).find((p) => p.severity === "warning" && p.field === "media").message, /^square\.jpg: Not shown well in stories/);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ placements: null });

  // The ad: another client's page, too many headlines, a picture and a film together, an address with its own tags.
  const film = await s.db.ma_media.insert({ name: "film.mp4", client: s.client.id, kind: "video", checks: check({ kind: "video", format: "mp4", width: 1080, height: 1920, length: 12, size: 1e6 }) });
  const otherPage = await s.db.ma_assets.insert({ kind: "page", meta_id: "502", name: "Other page", client: s.other.id });
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ page: otherPage.id, headlines: ["1", "2", "3", "4", "5", "6"], media: [s.square.id, film.id], brief: null, landing_url: "https://shop.example.com/?utm_source=fb" });
  assert.deepEqual(await only("page"), ["The page Other page is not Client Ltd's"]);
  assert.deepEqual(await only("headlines"), ["An ad has at most 5 headlines for Meta to combine"]);
  assert.deepEqual(await only("media"), ["An ad has pictures or a film, not both"]);
  assert.deepEqual(await only("landing_url"), ["Take utm_source out of the landing address: the module adds the URL tags Visits counts ads by"]);
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ landing_url: "http://shop.example.com/" });
  assert.deepEqual(await only("landing_url"), ["The landing address must be https://"]);

  // An ad set without ads, and a launch without ad sets.
  await s.db.ma_launch_ads.where({ id: s.ad.id }).delete();
  assert.deepEqual(messages(errors(await problems()).filter((p) => p.table === "ma_launch_adsets")), ["The ad set needs an ad"]);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).delete();
  assert.deepEqual(messages(errors(await problems())), ["The launch needs an ad set"]);
});

test("a brief that is not published holds the launch at draft, and gives its address once it is", async (t) => {
  const s = await setup(t);
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ brief: String(s.building.id), landing_url: null });
  s.changed("ma_launch_ads", { id: s.ad.id, launch: s.launch.id });
  await s.run();
  let launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.held_because, 'The landing page of the brief "Summer" is not published yet (building)');
  assert.deepEqual(errors(launch.problems), [], "held is not an error: the launch is only waiting");
  assert.equal((await s.get("ma_launch_ads", s.ad.id)).landing_url, null);

  // Published on the property: the next review (every few minutes) takes its address.
  await s.db.mk_briefs.where({ id: s.building.id }).update({ status: "published", live_url: "https://shop.example.com/landing/summer" });
  await s.run(T0 + 5 * 60 * 1000);
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.held_because, null);
  assert.equal((await s.get("ma_launch_ads", s.ad.id)).landing_url, "https://shop.example.com/landing/summer");

  // Retired: an error, to choose another.
  await s.db.mk_briefs.where({ id: s.building.id }).update({ status: "retired" });
  s.changed("ma_launches", { id: s.launch.id });
  await s.run(T0 + 5 * 60 * 1000 + 1000);
  launch = await s.get("ma_launches", s.launch.id);
  assert.deepEqual(messages(errors(launch.problems)), ['The brief "Summer" is retired: choose another']);
});

test("what would be published: paused, Meta's targeting and positions, several texts as an asset feed", async (t) => {
  const s = await setup(t);
  const launch = await s.get("ma_launches", s.launch.id);
  assert.equal(campaignParams(launch).status, "PAUSED");
  assert.deepEqual(campaignParams({ ...launch, budget_level: "campaign", daily_budget: 8000 }), {
    name: "Spring sale", objective: "OUTCOME_SALES", status: "PAUSED", buying_type: "AUCTION", special_ad_categories: [], daily_budget: 8000, bid_strategy: "LOWEST_COST_WITHOUT_CAP",
  });
  const assets = new Map([[s.dataset.id, s.dataset]]);
  const adset = { ...(await s.get("ma_launch_adsets", s.adset.id)), placements: ["feed", "stories", "right_column"], advantage_audience: false, genders: [2] };
  const p = adsetParams(launch, adset, "120200000000000001", assets);
  assert.equal(p.status, "PAUSED");
  assert.equal(p.campaign_id, "120200000000000001");
  assert.equal(p.destination_type, "WEBSITE");
  assert.equal(p.daily_budget, 5000);
  assert.equal(p.start_time, launch.start_time);
  assert.deepEqual(p.promoted_object, { pixel_id: "701", custom_event_type: "PURCHASE" });
  assert.deepEqual(p.targeting, {
    geo_locations: { countries: ["DK"] }, age_min: 25, age_max: 54, genders: [2],
    flexible_spec: [{ interests: [{ id: "6003107902433", name: "Football" }] }],
    targeting_automation: { advantage_audience: 0 },
    publisher_platforms: ["facebook", "instagram"],
    facebook_positions: ["feed", "story", "right_hand_column"],
    instagram_positions: ["stream", "story"],
  });
  assert.deepEqual(targetingOf({ locations: { countries: ["SE"] } }).targeting_automation, { advantage_audience: 1 });

  const ad = { name: "Spring 2", primary_texts: ["One", "Two"], headlines: ["A", "B", "C"], descriptions: ["d"], call_to_action: null };
  const c = creativeParams(ad, { media: [{ kind: "image", upload: { image_hash: "h1" } }, { kind: "image", upload: { image_hash: "h2" } }], page: s.page, instagram: null, landing_url: "https://x.example/" });
  assert.deepEqual(c.object_story_spec, { page_id: "501" });
  assert.deepEqual(c.asset_feed_spec, {
    images: [{ hash: "h1" }, { hash: "h2" }],
    bodies: [{ text: "One" }, { text: "Two" }],
    titles: [{ text: "A" }, { text: "B" }, { text: "C" }],
    descriptions: [{ text: "d" }],
    link_urls: [{ website_url: "https://x.example/" }],
    call_to_action_types: ["LEARN_MORE"],
    ad_formats: ["SINGLE_IMAGE"],
    optimization_type: "DEGREES_OF_FREEDOM",
  });
  const v = creativeParams({ ...ad, primary_texts: ["One"], headlines: ["A"], descriptions: [] }, {
    media: [{ kind: "video", upload: { video_id: "9001", thumbnails: [{ uri: "https://x.fbcdn.net/a.jpg" }, { uri: "https://x.fbcdn.net/b.jpg", is_preferred: true }] } }],
    page: s.page, instagram: s.ig, landing_url: "https://x.example/",
  });
  assert.deepEqual(v.object_story_spec.video_data, { video_id: "9001", image_url: "https://x.fbcdn.net/b.jpg", message: "One", title: "A", call_to_action: { type: "LEARN_MORE", value: { link: "https://x.example/" } } });
});

test("the months a launch may spend in", () => {
  const launch = { budget_level: "adset", start_time: null, end_time: null };
  // From the 10th of April at 09:00, with no end: 21 days of April (the 10th counted whole), and May whole.
  assert.deepEqual(spendByMonth(launch, [{ daily_budget: 1000 }, { daily_budget: 500 }], T0), [{ month: "2027-04", most: 21 * 1500 }, { month: "2027-05", most: 31 * 1500 }]);
  // A lifetime budget may all be spent in any month of its schedule.
  const end = Date.parse("2027-05-05T00:00:00Z");
  assert.deepEqual(spendByMonth({ ...launch, end_time: new Date(end).toISOString() }, [{ lifetime_budget: 70000 }], T0), [{ month: "2027-04", most: 70000 }, { month: "2027-05", most: 70000 }]);
  assert.equal(money(123456, "EUR"), "1,234.56 EUR");
  assert.equal(money(5000, "JPY"), "5,000 JPY");
});

test("targeting searches: interests and locations, ready for an ad set", async (t) => {
  const s = await setup(t, {
    routes: [
      [(r) => r.path === "/v27.0/search" && r.query.type === "adinterest", {
        data: [{ id: "6003107902433", name: "Association football (Soccer)", audience_size_lower_bound: 1200000, audience_size_upper_bound: 1400000, path: ["Interests", "Sports"], topic: "Sports and outdoors" }],
      }],
      [(r) => r.path === "/v27.0/search" && r.query.type === "adgeolocation", {
        data: [
          { key: "DK", name: "Denmark", type: "country", country_code: "DK", country_name: "Denmark" },
          { key: "1234567", name: "Aarhus", type: "city", country_code: "DK", country_name: "Denmark", region: "Central Denmark" },
        ],
      }],
    ],
  });
  const interest = await s.db.ma_targeting_searches.insert({ kind: "interest", q: "football", account: s.acct.id });
  const place = await s.db.ma_targeting_searches.insert({ kind: "location", q: "Aarhus" });
  const empty = await s.db.ma_targeting_searches.insert({ kind: "location", q: "  " });
  await s.run();
  const i = await s.get("ma_targeting_searches", interest.id);
  assert.equal(i.status, "done");
  assert.deepEqual(i.results, [{ id: "6003107902433", name: "Association football (Soccer)", audience_low: 1200000, audience_high: 1400000, path: ["Interests", "Sports"], topic: "Sports and outdoors" }]);
  const l = await s.get("ma_targeting_searches", place.id);
  assert.deepEqual(l.results.map((r) => r.geo), [{ countries: ["DK"] }, { cities: [{ key: "1234567" }] }]);
  const call = s.g.calls.find((c) => c.query.type === "adgeolocation");
  assert.deepEqual(JSON.parse(call.query.location_types), ["country", "region", "city", "zip"], "a JSON list, as Meta takes it");
  assert.equal((await s.get("ma_targeting_searches", empty.id)).status, "failed");
});

test("a change to an ad set or ad is heard as a change to its launch", () => {
  const context = newContext({}, () => {}, {});
  assert.equal(heard(context, "ma_launch_ads", { row: { id: 4, launch: 7 }, own: false }), true);
  assert.equal(heard(context, "ma_launch_adsets", { row: { id: 5, launch: 8 }, old: { id: 5, launch: 9 }, own: false }), true);
  assert.equal(heard(context, "ma_launches", { row: { id: 3 }, own: true }), false, "the service's own writes are not work");
  assert.deepEqual([...context.dirty].sort(), [7, 8, 9]);
});
