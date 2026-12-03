// The mirror (MA3.5) against the fake Graph server: a first read, a change, a deletion, and an
// account that hits its rate limit midway, with the review state of a refused ad (MA3.3), the
// media of creatives (MA3.4) and accounts taking turns (MA3.2).
//
// The fake account is `meta`: campaigns, ad sets, ads, creatives and posts as Meta would give
// them. Its edges filter by `effective_status` and `updated_time` and page by `limit`, as Meta's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGraph, APP_ID, APP_SECRET, TOKEN } from "./fake-graph.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const { sweep, start, refusal, due, CHANGES_MS } = require("../sync.js");

const T0 = Date.parse("2027-03-10T12:00:00Z");
const MIN = 60 * 1000;
const DAY = 24 * 60 * MIN;
const log = Object.assign(() => {}, { error: () => {} });
const metaTime = (ms) => new Date(ms).toISOString().replace(/\.\d{3}Z$/, "+0000");

/** A Meta to read from: objects by kind, and what the fake server answers with them. */
function fakeMeta() {
  const meta = { campaign: [], adset: [], ad: [], creative: {}, post: {}, page: {}, headers: null };
  meta.reply = (g) => (req) => {
    if (req.url.endsWith("#batch")) return {};
    if (meta.headers) {
      const out = meta.headers(req);
      if (out) return out;
    }
    const list = /^\/v27\.0\/(act_(\d+)|\d+)\/(campaigns|adsets|ads)$/.exec(req.path);
    if (list) {
      const kind = { campaigns: "campaign", adsets: "adset", ads: "ad" }[list[3]];
      let rows = meta[kind].filter((o) => (list[2] ? o.account_id === list[2] : o.campaign_id === list[1] || o.adset_id === list[1]));
      const statuses = req.query.effective_status ? JSON.parse(req.query.effective_status) : ["ACTIVE", "PAUSED"];
      rows = rows.filter((o) => statuses.includes(o.effective_status));
      for (const f of req.query.filtering ? JSON.parse(req.query.filtering) : []) {
        assert.deepEqual([f.field, f.operator], ["updated_time", "GREATER_THAN"]);
        rows = rows.filter((o) => Date.parse(o.updated_time) / 1000 > f.value);
      }
      const after = Number(req.query.after || 0);
      const limit = Number(req.query.limit || 25);
      const page = { data: rows.slice(after, after + limit).map((o) => ({ ...o })) };
      if (after + limit < rows.length) {
        const q = new URLSearchParams({ ...req.query, after: String(after + limit), access_token: TOKEN });
        page.paging = { cursors: {}, next: `${g.url}${req.path}?${q}` };
      }
      return page;
    }
    const one = /^\/v27\.0\/([\d_]+)$/.exec(req.path);
    if (one) {
      const id = one[1];
      const found = meta.ad.find((o) => o.id === id) || meta.creative[id] || meta.post[id] || meta.page[id];
      if (found) return { ...found };
    }
    return { error: { code: 100, error_subcode: 33, message: `Unsupported get request. Object with ID '${req.path}' does not exist`, type: "GraphMethodException" } };
  };
  return meta;
}

const campaign = (id, more = {}) => ({
  id, account_id: "111", name: `Campaign ${id}`, status: "ACTIVE", effective_status: "ACTIVE", objective: "OUTCOME_SALES",
  buying_type: "AUCTION", bid_strategy: "LOWEST_COST_WITHOUT_CAP", daily_budget: "5000", special_ad_categories: [],
  created_time: metaTime(T0 - 30 * DAY), updated_time: metaTime(T0 - 10 * DAY), ...more,
});
const adset = (id, campaign_id, more = {}) => ({
  id, account_id: "111", campaign_id, name: `Ad set ${id}`, status: "ACTIVE", effective_status: "ACTIVE",
  optimization_goal: "OFFSITE_CONVERSIONS", billing_event: "IMPRESSIONS", lifetime_budget: "0",
  promoted_object: { pixel_id: "4002", custom_event_type: "PURCHASE" }, learning_stage_info: { status: "LEARNING" },
  start_time: metaTime(T0 - 20 * DAY), created_time: metaTime(T0 - 20 * DAY), updated_time: metaTime(T0 - 10 * DAY), ...more,
});
const ad = (id, campaign_id, adset_id, creative_id, more = {}) => ({
  id, account_id: "111", campaign_id, adset_id, name: `Ad ${id}`, status: "ACTIVE", effective_status: "ACTIVE",
  creative: { id: creative_id }, created_time: metaTime(T0 - 20 * DAY), updated_time: metaTime(T0 - 10 * DAY), ...more,
});

const TAGS = "utm_source=facebook&utm_medium=paid&utm_campaign={{campaign.id}}&utm_content={{ad.id}}";

/** A client's account: two campaigns (one archived), three ad sets, five ads of four creatives. */
function account111(meta) {
  meta.campaign.push(campaign("601"), campaign("602", { status: "ARCHIVED", effective_status: "ARCHIVED", daily_budget: undefined, lifetime_budget: "100000" }));
  meta.adset.push(adset("701", "601"), adset("702", "601", { daily_budget: "2500" }), adset("703", "602", { effective_status: "CAMPAIGN_PAUSED" }));
  meta.ad.push(
    ad("801", "601", "701", "901"),
    ad("802", "601", "701", "902", { effective_status: "PENDING_REVIEW" }),
    ad("803", "601", "702", "903", {
      effective_status: "DISAPPROVED",
      ad_review_feedback: { global: { "Unacceptable business practices": "Ads must not promote deceptive offers." }, placement_specific: { instagram_shop: { "Shopping policy": "Not allowed in shops." } } },
      issues_info: [{ error_code: 1, error_summary: "Ad rejected", error_message: "This ad was rejected", level: "AD" }],
    }),
    ad("804", "602", "703", "904", { status: "DELETED", effective_status: "DELETED" }),
    ad("805", "601", "702", "901"),
  );
  meta.creative["901"] = {
    id: "901", account_id: "111", name: "Spring sale", object_type: "SHARE", url_tags: TAGS, call_to_action_type: "SHOP_NOW",
    thumbnail_url: "https://scontent.xx.fbcdn.net/t.jpg",
    object_story_spec: { page_id: "302", instagram_user_id: "1785", link_data: { link: "https://shop.example/spring", message: "Spring is here", name: "20% off", image_hash: "abc123" } },
  };
  meta.creative["902"] = {
    id: "902", account_id: "111", name: "Film", object_type: "VIDEO", url_tags: TAGS,
    object_story_spec: { page_id: "302", video_data: { video_id: "5001", image_url: "https://scontent.xx.fbcdn.net/v.jpg", title: "Watch", message: "See it move", call_to_action: { type: "LEARN_MORE", value: { link: "https://shop.example/film" } } } },
  };
  meta.creative["903"] = {
    id: "903", account_id: "111", name: "Carousel", object_type: "SHARE", url_tags: TAGS,
    object_story_spec: { page_id: "302", link_data: { link: "https://shop.example/c", message: "Three things", child_attachments: [{ name: "One", image_hash: "h1", link: "https://shop.example/1" }, { name: "Two", image_hash: "h2", link: "https://shop.example/2" }] } },
  };
  // A boosted post: nothing on the creative but the post, read with a token for the page.
  meta.creative["904"] = { id: "904", account_id: "111", name: "Boost", object_type: "STATUS", effective_object_story_id: "302_77" };
  meta.page["302"] = { id: "302", access_token: "EAApagetokenfortests" };
  meta.post["302_77"] = { permalink_url: "https://www.facebook.com/302/posts/77", full_picture: "https://scontent.xx.fbcdn.net/p.jpg", attachments: { data: [{ media_type: "photo", media: { image: { src: "https://scontent.xx.fbcdn.net/p.jpg" } } }] } };
}

/** A fake Meta, a database with a client's account on a connection, and a sweep at a time. */
async function setup(t, { accounts = [["111", "EUR"]] } = {}) {
  const meta = fakeMeta();
  const g = await fakeGraph(t);
  g.serve([[() => true, meta.reply(g)]]);
  const db = fakeDb();
  const conn = await db.ma_connections.insert({ name: "agency", token: TOKEN });
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR" });
  for (const [meta_id, currency] of accounts) {
    await db.ma_accounts.insert({ meta_id, name: `Account ${meta_id}`, client: client.id, connection: conn.id, currency, timezone: "Europe/Copenhagen", reachable: true });
  }
  let clock = T0;
  const context = {
    configuration: { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: APP_SECRET },
    log,
    extra: { limiter: new Limiter(), sleep: async () => {}, now: () => clock },
    jobs: new Map(),
    waits: new Map(),
  };
  const run = async (at) => {
    clock = at;
    return await sweep(db, context, at);
  };
  return { meta, g, db, context, run, client, conn };
}

const by = (rows, key = "meta_id") => Object.fromEntries(rows.map((r) => [r[key], r]));
const listCalls = (g, kind) => g.calls.filter((c) => c.path.endsWith(`/${kind}`));

test("a first read mirrors every campaign, ad set, ad and creative, archived and deleted ones too", async (t) => {
  const { meta, g, db, run } = await setup(t);
  account111(meta);
  const out = await run(T0);
  assert.equal(out.more, false);

  const acct = db.data.ma_accounts[0];
  assert.equal(acct.mirrored_at, new Date(T0).toISOString());
  assert.equal(acct.mirror_full_at, new Date(T0).toISOString());
  assert.equal(acct.mirror_problem, null);

  // Every status was asked for, and the first read is a whole one.
  for (const kind of ["campaigns", "adsets", "ads"]) {
    const [call] = listCalls(g, kind);
    assert.equal(call.path, `/v27.0/act_111/${kind}`);
    assert.ok(JSON.parse(call.query.effective_status).includes("ARCHIVED"));
    assert.ok(JSON.parse(call.query.effective_status).includes("DELETED"));
    assert.equal(call.query.filtering, undefined);
  }

  const campaigns = by(db.data.ma_campaigns);
  assert.deepEqual(Object.keys(campaigns).sort(), ["601", "602"]);
  const c = campaigns["601"];
  assert.deepEqual(
    [c.account, c.name, c.status, c.effective_status, c.objective, c.bid_strategy, c.daily_budget, c.lifetime_budget, c.currency, c.at_meta],
    [acct.id, "Campaign 601", "ACTIVE", "ACTIVE", "OUTCOME_SALES", "LOWEST_COST_WITHOUT_CAP", 5000, null, "EUR", true],
  );
  assert.equal(c.updated_time, new Date(T0 - 10 * DAY).toISOString());
  assert.equal(c.data.objective, "OUTCOME_SALES");
  assert.deepEqual([campaigns["602"].status, campaigns["602"].lifetime_budget, campaigns["602"].daily_budget], ["ARCHIVED", 100000, null]);

  const adsets = by(db.data.ma_adsets);
  assert.deepEqual(Object.keys(adsets).sort(), ["701", "702", "703"]);
  assert.deepEqual(
    [adsets["701"].campaign, adsets["701"].campaign_meta_id, adsets["701"].optimization_goal, adsets["701"].dataset_id, adsets["701"].conversion_event, adsets["701"].learning_stage, adsets["701"].lifetime_budget],
    [c.id, "601", "OFFSITE_CONVERSIONS", "4002", "PURCHASE", "LEARNING", null],
  );
  assert.equal(adsets["702"].daily_budget, 2500);
  assert.equal(adsets["703"].effective_status, "CAMPAIGN_PAUSED");

  const ads = by(db.data.ma_ads);
  assert.deepEqual(Object.keys(ads).sort(), ["801", "802", "803", "804", "805"]);
  const creatives = by(db.data.ma_creatives);
  assert.deepEqual(
    [ads["801"].campaign, ads["801"].adset, ads["801"].creative, ads["801"].creative_meta_id],
    [c.id, adsets["701"].id, creatives["901"].id, "901"],
  );
  assert.equal(ads["805"].creative, creatives["901"].id, "two ads of one creative share its row");
  assert.equal(ads["804"].status, "DELETED");
  assert.equal(ads["804"].at_meta, true, "a deleted object Meta still lists is still at Meta");
  assert.equal(ads["801"].refused_because, null);

  // MA3.3: a refused ad says why, everywhere and per placement.
  assert.equal(ads["803"].effective_status, "DISAPPROVED");
  assert.equal(ads["803"].refused_because, "Unacceptable business practices: Ads must not promote deceptive offers.; Shopping policy: Not allowed in shops. (on instagram shop)");
  assert.equal(ads["803"].issues, "Ad rejected");
  assert.deepEqual(Object.keys(ads["803"].review_feedback), ["global", "placement_specific"]);

  // MA3.4: each creative's words, link and media.
  const link = creatives["901"];
  assert.deepEqual(
    [link.headline, link.body, link.link_url, link.url_tags, link.call_to_action, link.page_id, link.instagram_id, link.media_kind, link.carousel, link.media_error],
    ["20% off", "Spring is here", "https://shop.example/spring", TAGS, "SHOP_NOW", "302", "1785", "image", false, null],
  );
  assert.deepEqual([creatives["902"].media_kind, creatives["902"].link_url, creatives["902"].call_to_action], ["video", "https://shop.example/film", "LEARN_MORE"]);
  assert.deepEqual([creatives["903"].carousel, creatives["903"].headlines], [true, ["One", "Two"]]);
  const media = (id) => db.data.ma_creative_media.filter((m) => m.creative === creatives[id].id).sort((a, b) => a.position - b.position);
  assert.deepEqual(media("901").map((m) => [m.kind, m.image_hash, m.account]), [["image", "abc123", acct.id]]);
  assert.deepEqual(media("902").map((m) => [m.kind, m.video_id, m.thumbnail_url]), [["video", "5001", "https://scontent.xx.fbcdn.net/v.jpg"]]);
  assert.deepEqual(media("903").map((m) => [m.position, m.image_hash]), [[0, "h1"], [1, "h2"]]);
  // The boosted post's picture, read with the page's token.
  assert.deepEqual([creatives["904"].story_id, creatives["904"].media_kind, creatives["904"].media_error], ["302_77", "image", null]);
  assert.deepEqual(media("904").map((m) => m.url), ["https://scontent.xx.fbcdn.net/p.jpg"]);
  assert.equal(g.calls.find((c) => c.path === "/v27.0/302_77").auth, "Bearer EAApagetokenfortests");
  // Creatives are read in batches, once each.
  assert.equal(g.calls.filter((c) => c.path === "/v27.0/901").length, 1);
  assert.ok(g.calls.find((c) => c.path === "/v27.0/901").in_batch);
});

test("a changes read takes what changed since the last read, and what a parent or a review changed without changing it", async (t) => {
  const { meta, g, db, run } = await setup(t);
  account111(meta);
  await run(T0);
  const before = by(db.data.ma_ads);
  assert.deepEqual(due(db.data.ma_accounts[0], T0 + 5 * MIN), null, "not due again yet");

  const T1 = T0 + 20 * MIN;
  // Renamed at Meta: updated_time moves.
  Object.assign(meta.ad.find((a) => a.id === "801"), { name: "Ad 801, renamed", updated_time: metaTime(T0 + 10 * MIN) });
  // A campaign paused: its own updated_time moves, its children's effective status changes without theirs.
  Object.assign(meta.campaign.find((c) => c.id === "601"), { status: "PAUSED", effective_status: "PAUSED", updated_time: metaTime(T0 + 12 * MIN) });
  for (const a of meta.adset.filter((x) => x.campaign_id === "601")) a.effective_status = "CAMPAIGN_PAUSED";
  for (const a of meta.ad.filter((x) => x.campaign_id === "601" && x.effective_status === "ACTIVE")) a.effective_status = "CAMPAIGN_PAUSED";
  // The review of 802 ends in a refusal, which does not move updated_time either.
  Object.assign(meta.ad.find((a) => a.id === "802"), { effective_status: "DISAPPROVED", ad_review_feedback: { global: { "Personal attributes": "Ads must not imply personal attributes." } } });
  // A new ad, with a new creative.
  meta.ad.push(ad("806", "601", "701", "905", { created_time: metaTime(T0 + 15 * MIN), updated_time: metaTime(T0 + 15 * MIN), effective_status: "CAMPAIGN_PAUSED" }));
  meta.creative["905"] = { id: "905", account_id: "111", object_type: "SHARE", object_story_spec: { link_data: { link: "https://shop.example/new", name: "New", image_hash: "n1" } } };

  g.calls.length = 0;
  await run(T1);
  const acct = db.data.ma_accounts[0];
  assert.equal(acct.mirrored_at, new Date(T1).toISOString());
  assert.equal(acct.mirror_full_at, new Date(T0).toISOString(), "a changes read is not a whole read");

  // Changes since the last read, less five minutes for the clocks.
  for (const kind of ["campaigns", "adsets", "ads"]) {
    const call = listCalls(g, kind).find((c) => c.path === `/v27.0/act_111/${kind}`);
    assert.deepEqual(JSON.parse(call.query.filtering), [{ field: "updated_time", operator: "GREATER_THAN", value: (T0 - 5 * MIN) / 1000 }]);
  }
  // The paused campaign's children read again, through it.
  assert.ok(g.calls.some((c) => c.path === "/v27.0/601/adsets"));
  assert.ok(g.calls.some((c) => c.path === "/v27.0/601/ads"));
  // The ad in review read again by id.
  assert.ok(g.calls.some((c) => c.path === "/v27.0/802" && c.in_batch));

  const ads = by(db.data.ma_ads);
  assert.equal(ads["801"].name, "Ad 801, renamed");
  assert.equal(ads["801"].effective_status, "CAMPAIGN_PAUSED");
  assert.equal(by(db.data.ma_campaigns)["601"].status, "PAUSED");
  assert.equal(by(db.data.ma_adsets)["701"].effective_status, "CAMPAIGN_PAUSED");
  assert.equal(ads["802"].effective_status, "DISAPPROVED");
  assert.equal(ads["802"].refused_because, "Personal attributes: Ads must not imply personal attributes.");
  assert.equal(ads["806"].creative, by(db.data.ma_creatives)["905"].id);
  // What did not change is the same row, only read again.
  assert.equal(ads["804"].id, before["804"].id);
  assert.equal(ads["804"].updated_time, before["804"].updated_time);
  assert.equal(db.data.ma_ads.length, 6);
  // A creative already mirrored is not read again.
  assert.ok(!g.calls.some((c) => c.path === "/v27.0/901"));
});

test("a deletion: a deleted ad keeps its row with Meta's status, and one Meta no longer lists is marked gone by the daily whole read", async (t) => {
  const { meta, db, run } = await setup(t);
  account111(meta);
  await run(T0);

  // Deleted in Ads Manager: Meta still lists it, as DELETED.
  Object.assign(meta.ad.find((a) => a.id === "805"), { status: "DELETED", effective_status: "DELETED", updated_time: metaTime(T0 + 10 * MIN) });
  // Gone from Meta altogether (deleted long ago and purged), with its ad set.
  meta.ad = meta.ad.filter((a) => a.id !== "804");
  meta.adset = meta.adset.filter((a) => a.id !== "703");
  await run(T0 + 20 * MIN);
  let ads = by(db.data.ma_ads);
  assert.deepEqual([ads["805"].status, ads["805"].at_meta], ["DELETED", true]);
  assert.equal(ads["804"].at_meta, true, "a changes read does not judge what is gone");

  const T2 = T0 + DAY;
  await run(T2);
  const acct = db.data.ma_accounts[0];
  assert.equal(acct.mirror_full_at, new Date(T2).toISOString());
  ads = by(db.data.ma_ads);
  assert.deepEqual([ads["804"].at_meta, ads["804"].gone_at], [false, new Date(T2).toISOString()]);
  assert.equal(ads["804"].status, "DELETED", "the row is kept as it was last read");
  assert.equal(by(db.data.ma_adsets)["703"].at_meta, false);
  for (const id of ["801", "802", "803", "805"]) assert.equal(ads[id].at_meta, true, id);
  assert.ok(db.data.ma_campaigns.every((c) => c.at_meta));
  assert.ok(db.data.ma_creatives.every((c) => c.at_meta), "creatives are kept");

  // Back at Meta: back in the mirror.
  meta.adset.push(adset("703", "602", { effective_status: "CAMPAIGN_PAUSED", updated_time: metaTime(T2 + 10 * MIN) }));
  await run(T2 + 20 * MIN);
  assert.deepEqual([by(db.data.ma_adsets)["703"].at_meta, by(db.data.ma_adsets)["703"].gone_at], [true, null]);
});

test("an account that hits its rate limit midway keeps what it read, lets the others go on, and goes on from where it stopped", async (t) => {
  const { meta, g, db, run, context } = await setup(t, { accounts: [["111", "EUR"], ["222", "USD"]] });
  meta.campaign.push(campaign("601"), campaign("611", { account_id: "222" }));
  meta.adset.push(adset("701", "601"), adset("711", "611", { account_id: "222" }));
  meta.creative["901"] = { id: "901", account_id: "111", object_type: "SHARE", object_story_spec: { link_data: { link: "https://shop.example", image_hash: "abc" } } };
  for (let i = 0; i < 250; i++) meta.ad.push(ad(String(10000 + i), "601", "701", "901"));
  meta.ad.push(ad("811", "611", "711", "901", { account_id: "222" }));

  // The second page of 111's ads comes with Meta saying the account is spent for half an hour.
  meta.headers = (req) => {
    if (req.path === "/v27.0/act_111/ads" && req.query.after === "100") {
      meta.headers = null;
      const body = meta.reply(g)(req);
      return { status: 200, body, headers: { "x-business-use-case-usage": JSON.stringify({ 111: [{ type: "ads_management", call_count: 100, total_cputime: 20, total_time: 20, estimated_time_to_regain_access: 30 }] }) } };
    }
    return null;
  };
  const out = await run(T0);
  const accounts = by(db.data.ma_accounts);
  // The read is kept to go on with, but nothing can go on now: no quick pass.
  assert.equal(out.more, false);
  assert.ok(context.jobs.has(accounts["111"].id));
  // 111 kept its first two pages, and says why it stopped; nothing is marked done.
  assert.equal(db.data.ma_ads.filter((a) => a.account === accounts["111"].id).length, 200);
  assert.match(accounts["111"].mirror_problem, /waiting to go on: ad account act_111 is near Meta's rate limit; try again after 2027-03-10T12:30:00/);
  assert.equal(accounts["111"].mirrored_at, null);
  // 222 was read in full in the same pass, and its money is in its own currency.
  assert.equal(accounts["222"].mirrored_at, new Date(T0).toISOString());
  assert.equal(db.data.ma_campaigns.find((c) => c.meta_id === "611").currency, "USD");

  // Before Meta's time is up, 111 is left alone.
  g.calls.length = 0;
  await run(T0 + 10 * MIN);
  assert.ok(!g.calls.some((c) => c.path.includes("act_111")));

  // After it, the read goes on at the third page, not from the start, and finishes.
  await run(T0 + 31 * MIN);
  const asked = g.calls.filter((c) => c.path === "/v27.0/act_111/ads").map((c) => c.query.after);
  assert.deepEqual(asked, ["200"]);
  assert.ok(!g.calls.some((c) => c.path === "/v27.0/act_111/campaigns"));
  const after = by(db.data.ma_accounts);
  assert.equal(db.data.ma_ads.filter((a) => a.account === after["111"].id).length, 250);
  assert.deepEqual([after["111"].mirror_full_at, after["111"].mirror_problem], [new Date(T0).toISOString(), null]);
  // The rows read before the wait are not taken for gone.
  assert.ok(db.data.ma_ads.every((a) => a.at_meta));
  assert.equal(context.jobs.size, 0);
});

test("accounts take turns: a large account's read is done in pieces while a small one is read whole", async (t) => {
  const { meta, g, db, run, context } = await setup(t, { accounts: [["111", "EUR"], ["222", "EUR"]] });
  for (let i = 0; i < 450; i++) meta.campaign.push(campaign(String(50000 + i)));
  meta.campaign.push(campaign("611", { account_id: "222" }));
  context.pages_per_turn = 2;
  const accounts = () => by(db.data.ma_accounts);

  assert.equal((await run(T0)).more, true);
  assert.equal(db.data.ma_campaigns.filter((c) => c.account === accounts()["111"].id).length, 200);
  // 222 took three pages (campaigns, ad sets, ads) in two turns: not done after one pass either.
  assert.equal(accounts()["222"].mirrored_at, null);
  assert.equal((await run(T0 + 1000)).more, true);
  assert.equal(accounts()["222"].mirrored_at, new Date(T0).toISOString(), "the small account finished first");
  assert.equal(accounts()["111"].mirrored_at, null);
  for (let i = 0; i < 5 && (await run(T0 + 2000 + i)).more; i++);
  assert.equal(db.data.ma_campaigns.filter((c) => c.account === accounts()["111"].id).length, 450);
  assert.equal(accounts()["111"].mirror_full_at, new Date(T0).toISOString());
  assert.equal(listCalls(g, "campaigns").filter((c) => c.path === "/v27.0/act_111/campaigns").length, 5);
});

test("only accounts with a client, reached by an enabled connection, are mirrored", async (t) => {
  const { meta, g, db, run, conn } = await setup(t, { accounts: [["111", "EUR"]] });
  account111(meta);
  await db.ma_accounts.insert({ meta_id: "333", name: "No client", connection: conn.id, reachable: true });
  const other = await db.ma_connections.insert({ name: "off", token: "EAAothertoken", enabled: false });
  await db.ma_accounts.insert({ meta_id: "444", client: db.data.ma_clients[0].id, connection: other.id, reachable: true });
  await db.ma_accounts.insert({ meta_id: "555", client: db.data.ma_clients[0].id, connection: conn.id, reachable: false });
  await run(T0);
  for (const id of ["333", "444", "555"]) assert.ok(!g.calls.some((c) => c.path.includes(`act_${id}`)), id);
  assert.ok(db.data.ma_campaigns.length > 0);
});

test("a token Meta refuses stops the read, says so on the account, and is tried again later", async (t) => {
  const { g, db, run } = await setup(t);
  g.serve([[() => true, { error: { code: 190, message: `Error validating access token: The session has been invalidated ${TOKEN}`, type: "OAuthException" } }]]);
  await run(T0);
  const acct = db.data.ma_accounts[0];
  assert.match(acct.mirror_problem, /could not read its campaigns and ads: Error validating access token/);
  assert.ok(!acct.mirror_problem.includes(TOKEN));
  const asked = g.calls.length;
  await run(T0 + 5 * MIN);
  assert.equal(g.calls.length, asked, "left alone for a while");
});

test("a creative's pictures and films are linked to the media library's files the account has (MA5.1)", async (t) => {
  const { meta, db, run } = await setup(t);
  account111(meta);
  const acct = db.data.ma_accounts[0];
  // The library has creative 901's picture and 902's film at this account, and 903's first card's
  // picture at another account only.
  const picture = await db.ma_media.insert({ name: "spring.jpg" });
  const film = await db.ma_media.insert({ name: "film.mp4" });
  const card = await db.ma_media.insert({ name: "one.jpg" });
  await db.ma_media_uploads.insert({ media: picture.id, account: acct.id, status: "ready", image_hash: "abc123" });
  await db.ma_media_uploads.insert({ media: film.id, account: acct.id, status: "processing", video_id: "5001" });
  await db.ma_media_uploads.insert({ media: card.id, account: acct.id + 1000, status: "ready", image_hash: "h1" });
  await run(T0);
  const linked = Object.fromEntries(db.data.ma_creative_media.map((m) => [m.image_hash || m.video_id || m.url, m.media]));
  assert.deepEqual(linked, { abc123: picture.id, 5001: film.id, h1: null, h2: null, "https://scontent.xx.fbcdn.net/p.jpg": null });
});

test("refusal reads Meta's review feedback", () => {
  assert.equal(refusal({ effective_status: "ACTIVE" }), null);
  assert.equal(refusal({ effective_status: "DISAPPROVED" }), "Meta refused it without saying why");
  assert.equal(refusal({ ad_review_feedback: { global: { "Low quality": "" } } }), "Low quality");
  assert.equal(refusal({ ad_review_feedback: { placement_specific: { facebook_marketplace: { Policy: "No." } } } }), "Policy: No. (on facebook marketplace)");
});

test("the service starts, reads an account once it is given a client, and stops", async (t) => {
  const meta = fakeMeta();
  const g = await fakeGraph(t);
  g.serve([[() => true, meta.reply(g)]]);
  account111(meta);
  const db = fakeDb();
  const conn = await db.ma_connections.insert({ name: "agency", token: TOKEN });
  const acct = await db.ma_accounts.insert({ meta_id: "111", connection: conn.id, currency: "EUR", reachable: true });
  let listener = null;
  const ctx = {
    db,
    configuration: { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: APP_SECRET },
    log,
    onTableChange: async (table, cb) => {
      assert.equal(table, "ma_accounts");
      listener = cb;
    },
  };
  const stop = await start(ctx, { limiter: new Limiter(), sleep: async () => {} });
  t.after(stop);
  await new Promise((r) => setTimeout(r, 50));
  assert.equal(db.data.ma_campaigns.length, 0);
  const client = await db.ma_clients.insert({ name: "Client Ltd" });
  await db.ma_accounts.where({ id: acct.id }).update({ client: client.id });
  listener({ table: "ma_accounts", op: "update", row: { ...acct, client: client.id }, own: false });
  for (let i = 0; i < 100 && !db.data.ma_accounts[0].mirrored_at; i++) await new Promise((r) => setTimeout(r, 50));
  assert.equal(db.data.ma_campaigns.length, 2);
  assert.equal(db.data.ma_ads.length, 5);
  await stop();
});

test("an account is due for its changes every quarter of an hour and a whole read daily", () => {
  const at = (ms) => new Date(ms).toISOString();
  assert.equal(due({ mirrored_at: null, mirror_full_at: null }, T0), "full");
  assert.equal(due({ mirrored_at: at(T0), mirror_full_at: at(T0) }, T0 + CHANGES_MS - 1), null);
  assert.equal(due({ mirrored_at: at(T0), mirror_full_at: at(T0) }, T0 + CHANGES_MS), "changes");
  assert.equal(due({ mirrored_at: at(T0 + DAY - MIN), mirror_full_at: at(T0) }, T0 + DAY), "full");
});
