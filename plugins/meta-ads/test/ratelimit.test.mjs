// Rate limits (MA1.3): what each of Meta's usage headers does to the limiter, per ad account and
// for the app, and how long a call waits.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { Limiter, RateLimited, accountKey, accountOfPath } = require("../ratelimit.js");

const T = Date.parse("2026-12-03T10:00:00Z");
const h = (o) => Object.fromEntries(Object.entries(o).map(([k, v]) => [k, JSON.stringify(v)]));

test("an ad account is named by its id, with or without act_, and found in a path", () => {
  assert.equal(accountKey("act_123"), "123");
  assert.equal(accountKey(123), "123");
  assert.equal(accountKey(""), null);
  assert.equal(accountOfPath("/act_123/campaigns"), "123");
  assert.equal(accountOfPath("act_123"), "123");
  assert.equal(accountOfPath("https://graph.facebook.com/v27.0/act_9/ads?after=x"), "9");
  assert.equal(accountOfPath("/120000/insights"), null);
});

test("below 75% nothing waits; from 75% to 95% calls are spaced; at 95% the account closes", () => {
  const l = new Limiter();
  l.record("1", h({ "x-ad-account-usage": { acc_id_util_pct: 50 } }), T);
  assert.equal(l.waitFor("1", T).ms, 0);

  l.entry("1").last_call = T;
  l.record("1", h({ "x-ad-account-usage": { acc_id_util_pct: 90 } }), T);
  // (90 - 75) / 20 of ten seconds
  assert.deepEqual(l.waitFor("1", T), { ms: 7500, key: "1" });
  assert.equal(l.waitFor("1", T + 7500).ms, 0);
  // Other accounts are not slowed.
  assert.equal(l.waitFor("2", T).ms, 0);

  l.record("1", h({ "x-ad-account-usage": { acc_id_util_pct: 97, reset_time_duration: 300 } }), T);
  assert.deepEqual(l.waitFor("1", T), { ms: 300 * 1000, key: "1" });
});

test("the business use case header closes each account it names for the time Meta gives", () => {
  const l = new Limiter();
  l.record(null, h({ "x-business-use-case-usage": { "act_5": [{ type: "ads_management", call_count: 30, total_cputime: 12, total_time: 12, estimated_time_to_regain_access: 0 }], 6: [{ type: "ads_insights", call_count: 60, total_cputime: 100, total_time: 99, estimated_time_to_regain_access: 12 }] } }), T);
  assert.equal(l.state("5").usage, 30);
  assert.equal(l.waitFor("5", T).ms, 0);
  assert.deepEqual(l.waitFor("6", T), { ms: 12 * 60 * 1000, key: "6" });
});

test("the app's usage holds back every account", () => {
  const l = new Limiter();
  l.record("1", h({ "x-app-usage": { call_count: 99, total_cputime: 10, total_time: 10 } }), T);
  assert.equal(l.waitFor("2", T).key, "app");
  assert.equal(l.waitFor(null, T).ms, 60 * 1000);
});

test("the insights throttle counts for the account and the app", () => {
  const l = new Limiter();
  l.record("1", h({ "x-fb-ads-insights-throttle": { app_id_util_pct: 80, acc_id_util_pct: 96 } }), T);
  assert.equal(l.state("1").usage, 96);
  assert.equal(l.state("app").usage, 80);
  assert.equal(l.waitFor("1", T).key, "1");
});

test("a refusal for rate closes the account, or the app for code 4", () => {
  const l = new Limiter({ block_ms: 1000 });
  l.refused("1", 17, T);
  assert.deepEqual(l.waitFor("1", T), { ms: 1000, key: "1" });
  assert.equal(l.waitFor("2", T).ms, 0);
  l.refused("1", 4, T);
  assert.equal(l.waitFor("2", T).key, "app");
});

test("usage over an hour old says nothing", () => {
  const l = new Limiter();
  l.entry("1").last_call = T;
  l.record("1", h({ "x-ad-account-usage": { acc_id_util_pct: 90 } }), T);
  assert.equal(l.waitFor("1", T + 61 * 60 * 1000).ms, 0);
});

test("before() waits what it must, and refuses a wait longer than the caller allows", async () => {
  const l = new Limiter();
  const slept = [];
  const sleep = async (ms) => slept.push(ms);
  l.record("1", h({ "x-ad-account-usage": { acc_id_util_pct: 85 } }), T);
  await l.before("1", { now: () => T, sleep });
  await l.before("1", { now: () => T, sleep });
  assert.deepEqual(slept, [5000]);

  l.record("1", h({ "x-ad-account-usage": { acc_id_util_pct: 100, reset_time_duration: 600 } }), T);
  const e = await l.before("1", { now: () => T, sleep, max_wait_ms: 60 * 1000 }).catch((e) => e);
  assert.ok(e instanceof RateLimited);
  assert.equal(e.retry_at, T + 600 * 1000);
  assert.equal(e.message, "ad account act_1 is near Meta's rate limit; try again after 2026-12-03T10:10:00.000Z");
  assert.deepEqual(slept, [5000]);
});

test("headers that are missing or not JSON change nothing", () => {
  const l = new Limiter();
  l.record("1", {}, T);
  l.record("1", { "x-ad-account-usage": "nonsense", "x-app-usage": "" }, T);
  l.record("1", null, T);
  assert.equal(l.waitFor("1", T).ms, 0);
});
