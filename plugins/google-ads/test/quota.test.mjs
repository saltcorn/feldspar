// The quota (GA2.4): operations over a sliding 24 hours against the access level's limit, slowing
// before it, and the blocks Google's refusals set.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { Quota, RateLimited, DAY_MS, shared } = require("../quota.js");
const gads = require("../gads.js");

const HOUR = 60 * 60 * 1000;

/** A clock and a sleep that moves it. */
function clock(start = Date.parse("2026-12-07T00:00:00Z")) {
  const c = { t: start, slept: [] };
  c.now = () => c.t;
  c.sleep = async (ms) => {
    c.slept.push(ms);
    c.t += ms;
  };
  return c;
}

test("operations are counted over a sliding 24 hours", async () => {
  const q = new Quota();
  const c = clock();
  await q.before({ operations: 3, limit: 100, now: c.now, sleep: c.sleep });
  c.t += 12 * HOUR;
  await q.before({ operations: 4, limit: 100, now: c.now, sleep: c.sleep });
  assert.equal(q.used(c.t), 7);
  c.t += 12 * HOUR;
  assert.equal(q.used(c.t), 4, "the first call has aged out");
  // A further page is no operation, and is not counted.
  await q.before({ operations: 0, limit: 100, now: c.now, sleep: c.sleep });
  assert.equal(q.used(c.t), 4);
});

test("past the limit a call waits for old operations to age out, or says when to come back", async () => {
  const q = new Quota();
  const c = clock();
  await q.before({ operations: 6, limit: 10, now: c.now, sleep: c.sleep, max_wait_ms: Infinity });
  c.t += 2 * HOUR;
  await q.before({ operations: 4, limit: 10, now: c.now, sleep: c.sleep, max_wait_ms: Infinity });
  // 10 of 10 used: the next needs the first 6 gone, 22 hours from now.
  const start = c.t;
  await assert.rejects(q.before({ operations: 1, limit: 10, now: c.now, sleep: c.sleep }), (e) => {
    assert.ok(e instanceof RateLimited);
    assert.equal(e.scope, "project");
    assert.equal(e.retry_at, start - 2 * HOUR + DAY_MS);
    assert.match(e.message, /the Google Cloud project has used its 10 operations of the last 24 hours/);
    return true;
  });
  // More than the limit at once never fits, and is not waited for.
  await assert.rejects(q.before({ operations: 11, limit: 10, now: c.now, sleep: c.sleep, max_wait_ms: Infinity }), /more than the 10 a day.*split it/);
  // A caller that may wait, waits it out.
  await q.before({ operations: 1, limit: 10, now: c.now, sleep: c.sleep, max_wait_ms: Infinity });
  assert.equal(c.slept.at(-1), 22 * HOUR);
  // Standard access has no limit.
  const free = new Quota();
  await free.before({ operations: 1e6, limit: Infinity, now: c.now, sleep: c.sleep });
});

test("from 80% of the limit calls are spaced, up to ten seconds apart at it", async () => {
  const q = new Quota();
  const c = clock();
  await q.before({ operations: 79, limit: 100, now: c.now, sleep: c.sleep });
  await q.before({ operations: 1, limit: 100, now: c.now, sleep: c.sleep });
  assert.deepEqual(c.slept, [], "at 80%, not yet");
  await q.before({ operations: 9, limit: 100, now: c.now, sleep: c.sleep });
  // 89 of 100: (0.89 - 0.8) / 0.2 of ten seconds after the last call.
  assert.deepEqual(c.slept, [4500]);
  await q.before({ operations: 11, limit: 100, now: c.now, sleep: c.sleep });
  assert.deepEqual(c.slept, [4500, 10000]);
});

test("Google's refusal closes the project, or one account, for its delay or a backoff", async () => {
  const q = new Quota({ random: () => 1 });
  const c = clock();
  q.refused("project", 30000, c.t);
  await q.before({ customer: "1234567890", now: c.now, sleep: c.sleep });
  assert.deepEqual(c.slept, [30000]);
  // An account's block holds that account only.
  q.refused("1234567890", 5 * 60 * 1000, c.t);
  await assert.rejects(q.before({ customer: "1234567890", now: c.now, sleep: c.sleep }), (e) => e.scope === "1234567890" && /Google Ads account 1234567890/.test(e.message));
  await q.before({ customer: "2222222222", now: c.now, sleep: c.sleep });
  // No delay: a minute, doubling with each refusal in a row, up to an hour; an answer ends the run.
  const b = new Quota({ random: () => 1 });
  assert.equal(b.refused("project", 0, 0), 60000);
  assert.equal(b.refused("project", 0, 0), 120000);
  for (let i = 0; i < 10; i++) b.refused("project", 0, 0);
  assert.equal(b.refused("project", 0, 0), HOUR);
  b.answered(null);
  assert.equal(b.refused("project", 0, 10 * HOUR), 10 * HOUR + 60000);
});

test("the connection's quota is the worker's shared one unless a test gives its own", () => {
  const cfg = gads.connection({ api_base_url: "https://googleads.googleapis.com", token_url: "https://oauth2.googleapis.com/token", daily_operations: 2880 }, { refresh_token: "x" });
  assert.equal(cfg.quota, undefined);
  assert.ok(shared instanceof Quota);
});
