// The service (TODO-web-analytics WA2.9): salts ahead of time and deleted after two days, and
// retention by age, in batches.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { sweep, start, periodsOf, BATCH } = require("../retention.js");
const { secretFor, KEY_DAY } = require("../identity.js");

const NOW = Date.parse("2026-12-02T23:30:00Z");
const daysAgo = (n) => new Date(NOW - n * 86400000).toISOString();

test("the periods: settings within bounds, else the defaults", () => {
  assert.deepEqual(periodsOf({}), { pageviews: 400, clicks: 90, consents: 182 + 365 });
  assert.deepEqual(periodsOf({ retention_days: 30, click_days: 200, consent_days: 30 }), { pageviews: 30, clicks: 90, consents: 395 });
});

test("salts: today's and tomorrow's made ahead, those older than two days deleted, the key kept", async () => {
  const db = fakeDb();
  await secretFor(db, KEY_DAY);
  for (const day of ["2026-11-27", "2026-11-29", "2026-11-30", "2026-12-01"]) await db.vc_salts.insert({ day, salt: "s" });
  const deleted = await sweep(db, {}, NOW);
  assert.equal(deleted.vc_salts, 2);
  assert.deepEqual(db.data.vc_salts.map((r) => r.day).sort(), ["2026-11-30", "2026-12-01", "2026-12-02", "2026-12-03", "key"]);
});

test("page views, events, click ids and consent records are deleted by age, in batches", async () => {
  const db = fakeDb();
  const many = BATCH * 2 + 7;
  for (let i = 0; i < many; i++) {
    await db.vc_pageviews.insert({ page_id: `old-${i}`, created_at: daysAgo(401) });
  }
  await db.vc_pageviews.insert({ page_id: "recent", created_at: daysAgo(399) });
  await db.vc_events.insert({ name: "old", created_at: daysAgo(500) });
  await db.vc_events.insert({ name: "new", created_at: daysAgo(1) });
  await db.vc_clicks.insert({ visitor: "v", platform: "google", kind: "gclid", click_id: "old", created_at: daysAgo(91) });
  await db.vc_clicks.insert({ visitor: "v", platform: "google", kind: "gclid", click_id: "new", created_at: daysAgo(89) });
  await db.vc_consents.insert({ analytics: true, advertising: true, created_at: daysAgo(182 + 366) });
  await db.vc_consents.insert({ analytics: true, advertising: true, created_at: daysAgo(182 + 364) });
  const deleted = await sweep(db, {}, NOW);
  assert.deepEqual(
    { ...deleted, vc_salts: undefined },
    { vc_salts: undefined, vc_pageviews: many, vc_events: 1, vc_clicks: 1, vc_consents: 1, vc_conversions: 0, vc_visitors: 0 },
  );
  assert.deepEqual(db.data.vc_pageviews.map((r) => r.page_id), ["recent"]);
  assert.deepEqual(db.data.vc_events.map((r) => r.name), ["new"]);
  assert.deepEqual(db.data.vc_clicks.map((r) => r.click_id), ["new"]);
  assert.equal(db.data.vc_consents.length, 1);
  // A shorter setting deletes more.
  await sweep(db, { retention_days: 1, click_days: 30 }, NOW);
  assert.equal(db.data.vc_pageviews.length, 0);
  assert.equal(db.data.vc_clicks.length, 0);
});

test("a visitor's kept address and user agent are cleared after the click period without a visit", async () => {
  const db = fakeDb();
  const kept = { last_ip: "203.0.113.5", last_user_agent: "UA" };
  for (let i = 0; i < BATCH + 3; i++) await db.vc_visitors.insert({ visitor: `old-${i}`, last_seen: daysAgo(91), ...kept });
  await db.vc_visitors.insert({ visitor: "recent", last_seen: daysAgo(89), ...kept });
  const swept = await sweep(db, {}, NOW);
  assert.equal(swept.vc_visitors, BATCH + 3);
  assert.equal(db.data.vc_visitors.length, BATCH + 4, "the visitors themselves are kept");
  const withAddress = db.data.vc_visitors.filter((r) => r.last_ip !== null || r.last_user_agent !== null);
  assert.deepEqual(withAddress.map((r) => r.visitor), ["recent"]);
  assert.equal((await sweep(db, {}, NOW)).vc_visitors, 0);
});

test("the service sweeps when it starts and stops when told", async () => {
  const db = fakeDb();
  const lines = [];
  const log = Object.assign((l) => lines.push(l), { error: (l) => lines.push(`error ${l}`) });
  await db.vc_events.insert({ name: "old", created_at: new Date(Date.now() - 1000 * 86400000).toISOString() });
  const stop = await start({ db, configuration: {}, log });
  assert.equal(db.data.vc_events.length, 0);
  assert.ok(db.data.vc_salts.length >= 2, "today's and tomorrow's");
  assert.match(lines[0], /vc_events":1/);
  await stop();
});
