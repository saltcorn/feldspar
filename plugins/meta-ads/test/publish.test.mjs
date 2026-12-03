// Approval, publishing and changes (MA7.8), against the fake Graph server and the in-memory tables:
// a launch published in full, paused; a change after approval; a publish that stops part way and
// goes on without making anything twice; turning on, with the limits checked again; a budget change
// over a limit refused; a refused ad; a running ad's new text made a new ad; and nothing ever
// created active.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { T0, DAY, setup } from "./launch-fixture.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const { actionsFor } = require("../actions.js");

const ADMIN = { id: "6f1c2c0e-4a0b-4c55-9d0e-2b8f1d1c0a11", email: "anna@agency.example", role_id: 1 };
const STAFF = { id: "0d9e8f7a-1b2c-4d3e-8f4a-5b6c7d8e9f00", email: "bob@agency.example", role_id: 40 };
const MINUTE = 60 * 1000;
/** Past the wait of a publish Meta asked to wait for, and the review of every launch. */
const LATER = 5 * MINUTE;

const CREATE = /^\/v27\.0\/act_111\/(campaigns|adsets|adcreatives|ads)$/;
const isCreate = (r) => r.method === "POST" && CREATE.test(r.path) && !r.form?.execution_options;
const isStatus = (r) => r.method === "POST" && /^\/v27\.0\/\d+$/.test(r.path);

/**
 * Meta, making what it is sent: each create answers a new id (`1202000000000000<n>`), each change
 * of an object answers success. `overrides` come first.
 */
function meta(overrides = []) {
  let n = 0;
  return [
    ...overrides,
    [isCreate, () => ({ id: `12020000000000000${++n}`.slice(-18) })],
    [isStatus, { success: true }],
  ];
}

const creates = (g) => g.calls.filter(isCreate);
const kindOf = (call) => call.path.split("/").pop();

/** Nothing is made at Meta running: every campaign, ad set and ad is sent paused (decision 4). */
function nothingActive(g) {
  for (const c of creates(g)) if (kindOf(c) !== "adcreatives") assert.equal(c.form.status, "PAUSED", `${c.path} made paused`);
}

/** A launch ready to publish, with the actions as an admin and as a trigger run them. */
async function ready(t, routes = meta()) {
  const s = await setup(t, { routes });
  await s.uploaded();
  const actions = actionsFor(s.configuration, { limiter: new Limiter(), sleep: async () => {}, now: () => T0 });
  const act = async (name, payload, user = ADMIN, trigger = null) => await actions[name].run({ db: s.db, payload, user, trigger, row: null });
  return { ...s, actions, act };
}

test("a launch approved by an admin is published in full, paused, each Meta id kept and each write logged", async (t) => {
  const s = await ready(t);
  await assert.rejects(s.act("meta_ads_approve", { launch: s.launch.id }, STAFF), /Only an admin approves a launch/);
  await assert.rejects(s.act("meta_ads_approve", { launch: s.launch.id }, null, "nightly"), /Only an admin approves a launch/);
  const approved = await s.act("meta_ads_approve", { launch: s.launch.id });
  assert.equal(approved.status, "approved");
  let launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.approved_by, ADMIN.id);
  assert.equal(launch.approved_by_email, ADMIN.email);
  assert.equal(s.g.calls.length, 0, "approving sends nothing to Meta");

  await s.run();
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "published");
  assert.equal(launch.publish_result, "Made at Meta, paused: turn it on to run");
  assert.equal(launch.published_version, launch.approved_version);
  assert.deepEqual(creates(s.g).map(kindOf), ["campaigns", "adsets", "adcreatives", "ads"], "in that order");
  nothingActive(s.g);

  const [campaign, adset, creative, ad] = creates(s.g).map((c) => c.form);
  assert.equal(campaign.objective, "OUTCOME_SALES");
  assert.equal(launch.meta_id, "120200000000000001");
  assert.equal(adset.campaign_id, "120200000000000001");
  const s1 = await s.get("ma_launch_adsets", s.adset.id);
  assert.equal(s1.meta_id, "120200000000000002");
  assert.match(creative.url_tags, /utm_content=\{\{ad\.id\}\}/);
  assert.equal(ad.adset_id, "120200000000000002");
  assert.deepEqual(JSON.parse(ad.creative), { creative_id: "120200000000000003" });
  const a1 = await s.get("ma_launch_ads", s.ad.id);
  assert.equal(a1.creative_meta_id, "120200000000000003");
  assert.equal(a1.meta_id, "120200000000000004");

  const changes = await s.db.ma_changes.orderBy("id").rows();
  assert.deepEqual(changes.map((c) => [c.object, c.status, c.meta_id]), [
    [`launch ${s.launch.id} campaign`, "done", "120200000000000001"],
    [`launch ${s.launch.id} ad set ${s.adset.id}`, "done", "120200000000000002"],
    [changes[2].object, "done", "120200000000000003"],
    [changes[3].object, "done", "120200000000000004"],
  ]);
  for (const c of changes) assert.equal(c.who, "anna@agency.example, who approved the launch");

  // Published: nothing more to approve, and a second pass makes nothing.
  await assert.rejects(s.act("meta_ads_approve", { launch: s.launch.id }), /there is nothing to approve/);
  await s.run(T0 + LATER);
  assert.equal(creates(s.g).length, 4);
});

test("a launch the module finds wrong is not approved, and a change after approval sends it back to draft", async (t) => {
  const s = await ready(t);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 20000 });
  await assert.rejects(s.act("meta_ads_approve", { launch: s.launch.id }), /cannot be approved: The ad set Denmark 25-54's daily budget of 200\.00 EUR is over/);
  await s.db.ma_launch_adsets.where({ id: s.adset.id }).update({ daily_budget: 5000 });
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ brief: String(s.building.id) });
  await assert.rejects(s.act("meta_ads_approve", { launch: s.launch.id }), /cannot be approved yet: The landing page of the brief "Summer" is not published yet/);
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ brief: String(s.live.id) });

  await s.act("meta_ads_approve", { launch: s.launch.id });
  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ headlines: ["Spring sale: 20% off"] });
  s.changed("ma_launch_ads", { id: s.ad.id, launch: s.launch.id });
  await s.run();
  const launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "draft");
  assert.equal(launch.approved_by, null);
  assert.equal(launch.approved_version, null);
  assert.equal(launch.publish_result, "Changed after it was approved: approve it again");
  assert.equal(s.g.calls.length, 0, "nothing sent to Meta");
});

test("a publish that stops after the ad sets goes on without making anything twice", async (t) => {
  // The ad's answer never comes: Meta may have made it. Its ad set lists it, with an older ad of
  // the same name.
  const listed = [(r) => r.method === "GET" && r.path === "/v27.0/120200000000000002/ads", { data: [
    { id: "120200000000000099", name: "Spring 1", created_time: "2027-04-09T08:00:00+0000" },
    { id: "120200000000000004", name: "Spring 1", created_time: "2027-04-10T09:00:01+0000" },
  ] }];
  const s = await ready(t, meta([[(r) => isCreate(r) && kindOf(r) === "ads", { destroy: true }], listed]));
  await s.act("meta_ads_approve", { launch: s.launch.id });
  await s.run();
  let launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "publishing");
  assert.match(launch.publish_result, /^Waiting to go on: Meta: no answer to POST/);
  assert.equal(launch.meta_id, "120200000000000001");
  assert.equal((await s.get("ma_launch_adsets", s.adset.id)).meta_id, "120200000000000002");
  assert.equal((await s.get("ma_launch_ads", s.ad.id)).meta_id, null);
  const unknown = await s.db.ma_changes.where({ status: "unknown" }).rows();
  assert.equal(unknown.length, 1, "the ad's change says it may have been made");

  // Going on: the campaign, ad set and creative are not made again, and the ad Meta made is found
  // (the one of that name made since the write, not an older one).
  s.g.serve(meta([listed]));
  await s.run(T0 + LATER);
  assert.deepEqual(creates(s.g), [], "nothing made twice");
  assert.equal(s.g.calls.filter((c) => c.method === "GET").length, 1, "only the ad, whose answer never came, is looked for");
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "published");
  assert.equal((await s.get("ma_launch_ads", s.ad.id)).meta_id, "120200000000000004");
});

test("a refusal fails the launch on the row Meta objects to; approved again, it goes on from there", async (t) => {
  let refuse = true;
  const s = await ready(t, meta([
    [(r) => isCreate(r) && kindOf(r) === "adsets" && refuse, {
      error: { message: "Invalid parameter", type: "OAuthException", code: 100, error_subcode: 1885272, error_user_title: "Budget too low", error_user_msg: "The daily budget must be at least 1.00 EUR a day.", fbtrace_id: "AbC" },
    }],
  ]));
  await s.act("meta_ads_approve", { launch: s.launch.id });
  await s.run();
  let launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "failed");
  assert.equal(launch.publish_result, "Meta refused it: The daily budget must be at least 1.00 EUR a day. (see Meta's objections)");
  assert.equal(launch.approved_version, null, "approved again once fixed");
  assert.equal(launch.meta_id, "120200000000000001");
  assert.equal((await s.get("ma_launch_adsets", s.adset.id)).meta_problems[0].title, "Budget too low");
  const [alert] = await s.db.ma_alerts.where({ kind: "launch_failed" }).rows();
  assert.match(alert.message, /^The launch Spring sale was not published: The daily budget must be/);
  assert.equal((await s.db.ma_changes.where({ status: "refused" }).rows()).length, 1);

  refuse = false;
  await s.act("meta_ads_approve", { launch: s.launch.id });
  await s.run(T0 + MINUTE);
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "published");
  assert.deepEqual(creates(s.g).map(kindOf), ["campaigns", "adsets", "adsets", "adcreatives", "ads"], "the campaign once");
  assert.deepEqual((await s.get("ma_launch_adsets", s.adset.id)).meta_problems, []);
  assert.notEqual((await s.get("ma_alerts", alert.id)).resolved_at, null, "the alert ends");
  nothingActive(s.g);
});

/** A launch published, its calls forgotten. */
async function published(t, routes) {
  const s = await ready(t, routes);
  await s.act("meta_ads_approve", { launch: s.launch.id });
  await s.run();
  assert.equal((await s.get("ma_launches", s.launch.id)).status, "published");
  s.g.calls.length = 0;
  return s;
}

test("turning on: an admin's, at a time, with the limits checked again; ads, then ad sets, then the campaign", async (t) => {
  const s = await published(t);
  await assert.rejects(s.act("meta_ads_turn_on", { launch: s.launch.id }, STAFF), /Only an admin turns a launch on/);

  // Spent since it was approved: 2,600.00 EUR this month, and the launch could spend 500.00 more.
  await s.db.ma_insights.insert({ account: s.acct.id, ad_meta_id: "old-ad", day: "2027-04-05", spend: 2600 });
  await s.act("meta_ads_turn_on", { launch: s.launch.id });
  await s.run(T0 + MINUTE);
  let launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "published");
  assert.equal(launch.turn_on_at, null);
  assert.match(launch.publish_result, /^Not turned on: In April 2027 the launch could spend up to 500\.00 EUR, and 2,600\.00 EUR has been spent already/);
  assert.equal(s.g.calls.length, 0);
  await s.db.ma_insights.where({ ad_meta_id: "old-ad" }).delete();

  // At a time: not before it.
  const at = new Date(T0 + 60 * MINUTE).toISOString();
  assert.deepEqual(await s.act("meta_ads_turn_on", { launch: s.launch.id, at }), { launch: s.launch.id, turn_on_at: at });
  await s.run(T0 + 2 * MINUTE);
  assert.equal(s.g.calls.length, 0, "not yet");
  await s.run(T0 + 60 * MINUTE);
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "live");
  assert.equal(launch.turned_on_at, at);
  assert.deepEqual(s.g.calls.map((c) => [c.path, c.form.status]), [
    ["/v27.0/120200000000000004", "ACTIVE"],
    ["/v27.0/120200000000000002", "ACTIVE"],
    ["/v27.0/120200000000000001", "ACTIVE"],
  ]);
  const on = await s.db.ma_changes.where({ object: "120200000000000001" }).first();
  assert.deepEqual([on.before, on.after, on.who], [{ status: "PAUSED" }, { status: "ACTIVE" }, "anna@agency.example, who turned the launch on"]);

  // Its end passes: ended.
  await s.run(T0 + 13 * DAY);
  assert.equal((await s.get("ma_launches", s.launch.id)).status, "ended");
});

test("budgets: a change over the client's limits is refused; one within them is logged, with Meta's learning warned of", async (t) => {
  const s = await published(t);
  const adsetId = "120200000000000002";
  await assert.rejects(s.act("meta_ads_set_budget", { meta_id: adsetId, daily_budget: 20000 }), /The budget was not changed: The daily budget of 200\.00 EUR for the ad set Denmark 25-54 is over Client Ltd's limit of 100\.00 EUR/);
  await assert.rejects(s.act("meta_ads_set_budget", { meta_id: adsetId, lifetime_budget: 20000 }), /has a daily budget, and Meta does not change one kind into the other/);
  await assert.rejects(s.act("meta_ads_set_budget", { meta_id: "120200000000000001", daily_budget: 5000 }), /The campaign Spring sale has no budget of its own/);
  assert.equal(s.g.calls.length, 0);
  const before = await s.db.ma_changes.count();

  const done = await s.act("meta_ads_set_budget", { meta_id: adsetId, daily_budget: 9000 }, STAFF);
  assert.equal(done.warning, "A change of 80% is more than 20%: Meta's learning starts again for the ad set");
  assert.deepEqual(s.g.calls.map((c) => [c.path, c.form.daily_budget]), [[`/v27.0/${adsetId}`, "9000"]]);
  const logged = await s.db.ma_changes.where({ object: adsetId }).first();
  assert.deepEqual([logged.before, logged.after, logged.who, logged.status], [{ daily_budget: 5000 }, { daily_budget: 9000 }, "bob@agency.example", "done"]);
  assert.equal(await s.db.ma_changes.count(), before + 1);
  assert.equal((await s.get("ma_launch_adsets", s.adset.id)).daily_budget, 9000, "the launch says what runs");
  const small = await s.act("meta_ads_set_budget", { meta_id: adsetId, daily_budget: 9500 });
  assert.equal(small.warning, null);

  // A month's limit of 1,000.00 EUR: 95.00 a day until the 22nd is more.
  await s.db.ma_clients.where({ id: s.client.id }).update({ monthly_spend_limit: 100000 });
  await assert.rejects(s.act("meta_ads_resume", { meta_id: "120200000000000004" }, null, "pacing"), /The ad Spring 1 was not resumed: In April 2027 it could spend up to 1,140\.00 EUR: over Client Ltd's monthly limit of 1,000\.00 EUR/);
  await s.db.ma_clients.where({ id: s.client.id }).update({ monthly_spend_limit: 300000 });

  // Pause and resume, as a trigger.
  s.g.calls.length = 0;
  await s.act("meta_ads_pause", { meta_id: "120200000000000004" }, null, "pacing");
  await s.act("meta_ads_resume", { meta_id: "120200000000000004" }, null, "pacing");
  assert.deepEqual(s.g.calls.map((c) => [c.path, c.form.status]), [["/v27.0/120200000000000004", "PAUSED"], ["/v27.0/120200000000000004", "ACTIVE"]]);
  const resumed = await s.db.ma_changes.where({ object: "120200000000000004" }).orderBy("id", "desc").first();
  assert.equal(resumed.who, "the trigger pacing");

  // An end: not in the past; in the future, on the ad set.
  await assert.rejects(s.act("meta_ads_set_end", { meta_id: adsetId, end_time: new Date(T0 - DAY).toISOString() }), /The end is in the past/);
  const end = new Date(T0 + 5 * DAY).toISOString();
  assert.deepEqual((await s.act("meta_ads_set_end", { meta_id: "120200000000000001", end_time: end })).adsets, [adsetId]);
  assert.equal(s.g.calls.at(-1).form.end_time, end);
  assert.equal((await s.get("ma_launches", s.launch.id)).end_time, end);
  await assert.rejects(s.act("meta_ads_pause", { meta_id: "999" }), /The module does not know 999/);
});

test("an ad Meta refuses: why, on the launch and its ad, and an alert until it is no longer refused", async (t) => {
  const s = await published(t);
  await s.db.ma_ads.insert({ meta_id: "120200000000000004", account: s.acct.id, name: "Spring 1", effective_status: "DISAPPROVED", refused_because: "Text Not Allowed: The ad text implies knowledge of personal attributes." });
  await s.run(T0 + LATER);
  const ad = await s.get("ma_launch_ads", s.ad.id);
  assert.equal(ad.review_status, "DISAPPROVED");
  assert.equal(ad.refused_because, "Text Not Allowed: The ad text implies knowledge of personal attributes.");
  assert.equal((await s.get("ma_launches", s.launch.id)).refused, "Spring 1: Text Not Allowed: The ad text implies knowledge of personal attributes.");
  const [alert] = await s.db.ma_alerts.where({ kind: "ad_refused" }).rows();
  assert.equal(alert.object, "120200000000000004");
  assert.equal(alert.client, s.client.id);
  assert.equal(alert.message, "Meta refused the ad Spring 1 of the launch Spring sale: Text Not Allowed: The ad text implies knowledge of personal attributes.");

  await s.db.ma_ads.where({ meta_id: "120200000000000004" }).update({ effective_status: "PAUSED", refused_because: null });
  await s.run(T0 + 2 * LATER);
  assert.equal((await s.get("ma_launches", s.launch.id)).refused, null);
  assert.notEqual((await s.get("ma_alerts", alert.id)).resolved_at, null);
});

test("a live launch: a new text makes a new ad in the old one's place, which is paused; a new ad set is made paused", async (t) => {
  const s = await published(t);
  await s.act("meta_ads_turn_on", { launch: s.launch.id });
  await s.run(T0 + MINUTE);
  assert.equal((await s.get("ma_launches", s.launch.id)).status, "live");
  s.g.calls.length = 0;

  await s.db.ma_launch_ads.where({ id: s.ad.id }).update({ primary_texts: ["Everything 25% off this week"] });
  const sweden = await s.db.ma_launch_adsets.insert({ launch: s.launch.id, name: "Sweden", locations: { countries: ["SE"] }, dataset: s.dataset.id, conversion_event: "PURCHASE", daily_budget: 3000 });
  await s.db.ma_launch_ads.insert({
    launch: s.launch.id, adset: sweden.id, name: "Spring SE", media: [s.tall.id], primary_texts: ["Allt 20% billigare"], headlines: ["Vårrea"],
    page: s.page.id, brief: String(s.live.id),
  });
  s.changed("ma_launch_ads", { id: s.ad.id, launch: s.launch.id });
  await s.run(T0 + 2 * MINUTE);
  let launch = await s.get("ma_launches", s.launch.id);
  assert.match(launch.problems.find((p) => p.severity === "warning" && p.table === "ma_launches").message, /^3 changes are not at Meta yet \(a new ad set, a new ad, a changed ad\): approve the launch to publish them$/);
  assert.equal(s.g.calls.length, 0, "not before it is approved");

  await s.act("meta_ads_approve", { launch: s.launch.id });
  await s.run(T0 + 3 * MINUTE);
  launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.status, "live");
  assert.equal(launch.published_version, launch.approved_version);
  assert.deepEqual(creates(s.g).map(kindOf), ["adsets", "adcreatives", "ads", "adcreatives", "ads"]);
  nothingActive(s.g);
  const ad = await s.get("ma_launch_ads", s.ad.id);
  assert.equal(ad.meta_id, "120200000000000007");
  assert.deepEqual(ad.replaced_meta_ids, ["120200000000000004"]);
  assert.deepEqual(s.g.calls.filter(isStatus).map((c) => [c.path, c.form.status]), [
    ["/v27.0/120200000000000007", "ACTIVE"],
    ["/v27.0/120200000000000004", "PAUSED"],
  ], "the new ad on in the old one's place, the old one paused; the new ad set's waits to be resumed");
  assert.equal(launch.publish_result, "Made at Meta, paused: a new ad set, a new ad and a changed ad's new ad; a changed ad's new ad runs in place of the old one, which is paused; resume the new ones to run them");
});
