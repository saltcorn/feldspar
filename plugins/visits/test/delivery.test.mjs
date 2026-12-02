// The delivery service and Retract conversion (TODO-web-analytics WA3.5), over an in-memory db
// and fake adapters that record what they are handed: batching per destination within each
// platform's limit, claiming, back-off, rate limits, the platforms' deadlines, destinations that
// cannot be sent to yet, matching data cleared once all is final, and retractions and
// restatements queued as adjustments where the platform takes them.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { CLAIM_LIMIT, MAX_ATTEMPTS, UNAVAILABLE_MS, backoff, deliver, start } = require("../delivery.js");
const { recordConversion } = require("../conversions.js");
const { retractConversion } = require("../retract.js");
const { actionsFor } = require("../actions.js");

const DAY = 86400000;
const NOW = Date.parse("2026-06-15T12:00:00Z");
const iso = (ms) => new Date(ms).toISOString();

/** A fake adapter: records each call; answers each item with `answer(item)` (default sent). */
function adapter({ batch, answer = () => ({ status: "sent", response: { ok: true } }), fail, adjust = true } = {}) {
  const calls = [];
  const a = {
    calls,
    send: async (call) => {
      calls.push({ kind: "send", ...call });
      if (fail) throw fail();
      return call.items.map(answer);
    },
  };
  if (batch) a.batch = batch;
  if (adjust) {
    a.adjust = async (call) => {
      calls.push({ kind: "adjust", ...call });
      return call.items.map(() => ({ status: "sent" }));
    };
  }
  return a;
}

/** A db with a Meta and a Google destination, `purchase` mapped to both. */
async function destinations() {
  const db = fakeDb();
  const meta = await db.vc_destinations.insert({ name: "meta", platform: "meta", enabled: true, credentials: '{"token":"t"}' });
  const google = await db.vc_destinations.insert({ name: "google", platform: "google", enabled: true, settings: { customer_id: "1" } });
  await db.vc_mappings.insert({ event: "purchase", destination: meta.id, platform_event: "Purchase", send_value: true });
  await db.vc_mappings.insert({ event: "purchase", destination: google.id, platform_event: "123", send_value: true });
  return { db, meta, google };
}

/** `n` conversions made at `at` with a Google click at `clickAt`, each queued for `to`, with
 * matching data kept, inserted as Record conversion leaves them. */
async function seed(db, { n = 1, at = NOW - 3600000, clickAt = at - DAY, to = [], name = "purchase", first = 1 } = {}) {
  const ids = [];
  for (let i = 0; i < n; i++) {
    const c = await db.vc_conversions.insert({
      name,
      value: 10,
      currency: "EUR",
      order_ref: `o-${first + i}`,
      via: "server",
      source: { clicks: { google: { kind: "gclid", click_id: `g${i}`, at: iso(clickAt) } } },
      consent: { regime: "none", analytics: true, advertising: true },
      ip: "203.0.113.5",
      user_agent: "UA",
      hashed: { meta: { em: "x" } },
      created_at: iso(at),
    });
    for (const d of to) {
      await db.vc_deliveries.insert({ conversion: c.id, destination: d.id, kind: "conversion", status: "pending", attempts: 0, next_attempt: iso(at), created_at: iso(at) });
    }
    ids.push(c.id);
  }
  return ids;
}

const deliveriesTo = (db, destination) => db.data.vc_deliveries.filter((d) => d.destination === destination.id);

test("each destination's deliveries are sent in batches within its platform's limit, and marked sent", async () => {
  const { db, meta, google } = await destinations();
  await seed(db, { n: 2100, to: [google] });
  await seed(db, { n: 1100, to: [meta], first: 5000 });
  const adapters = { meta: adapter(), google: adapter() };
  const done = await deliver(db, { now: NOW, adapters });
  // Google takes 2000 a call, Meta 1000; a sweep claims a thousand at a time, up to four times.
  assert.deepEqual(
    adapters.google.calls.map((c) => c.items.length),
    [2000, 100],
  );
  assert.deepEqual(adapters.meta.calls.map((c) => c.items.length), [1000, 100]);
  assert.equal(done.sent, 3200);
  assert.equal(done.full, false);
  const sent = db.data.vc_deliveries.filter((d) => d.status === "sent");
  assert.equal(sent.length, 3200);
  assert.ok(sent.every((d) => d.sent_at === iso(NOW) && d.attempts === 1 && d.response.ok && d.next_attempt === null));
  // Each item carries its conversion and mapping, and the destination its parsed credentials.
  const call = adapters.meta.calls[0];
  assert.deepEqual(call.destination.credentials, { token: "t" });
  assert.equal(call.items[0].mapping.platform_event, "Purchase");
  assert.equal(call.items[0].conversion.name, "purchase");
  // An adapter's own smaller batch is kept to.
  const { db: db2, meta: meta2 } = await destinations();
  await seed(db2, { n: 7, to: [meta2] });
  const small = { meta: adapter({ batch: 3 }) };
  await deliver(db2, { now: NOW, adapters: small });
  assert.deepEqual(small.meta.calls.map((c) => c.items.length), [3, 3, 1]);
});

test("two sweeps at once send each delivery once: only the rows a sweep's conditional update claims are its", async () => {
  const { db, meta } = await destinations();
  await seed(db, { n: 5, to: [meta] });
  const adapters = { meta: adapter() };
  const [a, b] = await Promise.all([deliver(db, { now: NOW, adapters }), deliver(db, { now: NOW, adapters })]);
  assert.equal(a.sent + b.sent, 5);
  assert.equal(adapters.meta.calls.reduce((n, c) => n + c.items.length, 0), 5);
  // A claim holds a row for the lease: a sweep that died leaves it to the next one after.
  const { db: db2, meta: meta2 } = await destinations();
  await seed(db2, { n: 1, to: [meta2] });
  await db2.vc_deliveries.where({ status: "pending" }).update({ next_attempt: iso(NOW + 60000) });
  assert.equal((await deliver(db2, { now: NOW, adapters })).sent, 0);
});

test("an error is retried with a doubling back-off; a rate limit puts the destination off without counting an attempt", async () => {
  const { db, meta, google } = await destinations();
  await seed(db, { n: 2, to: [meta] });
  const broken = { meta: adapter({ fail: () => new Error("503 from the platform") }) };
  await deliver(db, { now: NOW, adapters: broken });
  let rows = deliveriesTo(db, meta);
  assert.ok(rows.every((d) => d.status === "pending" && d.attempts === 1 && d.last_error === "503 from the platform"));
  assert.equal(rows[0].next_attempt, iso(NOW + backoff(1)));
  assert.equal(backoff(1), 60000);
  assert.equal(backoff(2), 120000);
  assert.equal(backoff(30), 6 * 3600000, "at most six hours");
  // Not yet due: nothing is tried.
  await deliver(db, { now: NOW + 30000, adapters: broken });
  assert.equal(broken.meta.calls.length, 1);
  await deliver(db, { now: NOW + 61000, adapters: broken });
  rows = deliveriesTo(db, meta);
  assert.ok(rows.every((d) => d.attempts === 2 && d.next_attempt === iso(NOW + 61000 + backoff(2))));

  // Google rate-limits: every batch of the destination waits the time it asked for.
  await seed(db, { n: 3, to: [google], first: 100 });
  const limited = Object.assign(new Error("RESOURCE_EXHAUSTED"), { retryAfter: 300 });
  const slow = { google: adapter({ batch: 1, fail: () => limited }) };
  await deliver(db, { now: NOW, adapters: slow });
  assert.equal(slow.google.calls.length, 1, "the other batches are not tried");
  rows = deliveriesTo(db, google);
  assert.ok(rows.every((d) => d.attempts === 0 && d.next_attempt === iso(NOW + 300000) && d.last_error.includes("asked to wait 300s")));
});

test("each item's own answer: sent, refused for good, or retried; and a delivery given up after the last attempt", async () => {
  const { db, meta } = await destinations();
  await seed(db, { n: 3, to: [meta] });
  const answers = [{ status: "sent", response: { events_received: 1 } }, { status: "failed", error: "Invalid parameter" }, { status: "retry", error: "try later" }];
  let i = 0;
  await deliver(db, { now: NOW, adapters: { meta: adapter({ answer: () => answers[i++] }) } });
  const rows = deliveriesTo(db, meta);
  assert.deepEqual(
    rows.map((d) => [d.status, d.last_error]),
    [
      ["sent", null],
      ["failed", "Invalid parameter"],
      ["pending", "try later"],
    ],
  );
  assert.deepEqual(rows[0].response, { events_received: 1 });
  // The last attempt fails it for good.
  await db.vc_deliveries.where({ id: rows[2].id }).update({ attempts: MAX_ATTEMPTS - 1, next_attempt: iso(NOW) });
  await deliver(db, { now: NOW, adapters: { meta: adapter({ answer: () => ({ status: "retry", error: "still down" }) }) } });
  const last = db.data.vc_deliveries.find((d) => d.id === rows[2].id);
  assert.equal(last.status, "failed");
  assert.match(last.last_error, /gave up after 20 attempts: still down/);
});

test("a delivery past its platform's deadline fails with the reason: Meta 7 days from the conversion, Google from the click", async () => {
  const { db, meta, google } = await destinations();
  // Converted 8 days ago, its Google click 30 days before that.
  await seed(db, { n: 1, at: NOW - 8 * DAY, clickAt: NOW - 38 * DAY, to: [meta, google] });
  // Converted today from a click 91 days ago (attributed when it was 89 days old).
  await seed(db, { n: 1, at: NOW - 2 * DAY, clickAt: NOW - 91 * DAY, to: [google], first: 10 });
  const adapters = { meta: adapter(), google: adapter() };
  await deliver(db, { now: NOW, adapters });
  const [late, sentToGoogle] = [deliveriesTo(db, meta)[0], deliveriesTo(db, google)[0]];
  assert.equal(late.status, "failed");
  assert.equal(late.last_error, "past meta's deadline: the conversion is more than 7 days old");
  assert.equal(sentToGoogle.status, "sent", "a Google click 38 days old is within 90");
  const old = deliveriesTo(db, google)[1];
  assert.equal(old.status, "failed");
  assert.equal(old.last_error, "past google's deadline: its google ad click is more than 90 days old");
  assert.equal(adapters.meta.calls.length, 0);

  // A conversion action's shorter window, as the destination's setting.
  const { db: db2, google: g2 } = await destinations();
  await db2.vc_destinations.where({ id: g2.id }).update({ settings: { click_window_days: 30 } });
  await seed(db2, { n: 1, clickAt: NOW - 31 * DAY, to: [g2] });
  await deliver(db2, { now: NOW, adapters });
  assert.match(deliveriesTo(db2, g2)[0].last_error, /more than 30 days old/);

  // A retry that would land past the deadline fails now.
  const { db: db3, meta: m3 } = await destinations();
  await seed(db3, { n: 1, at: NOW - 7 * DAY + 30000, to: [m3] });
  await deliver(db3, { now: NOW, adapters: { meta: adapter({ fail: () => new Error("timeout") }) } });
  const d3 = deliveriesTo(db3, m3)[0];
  assert.equal(d3.status, "failed");
  assert.match(d3.last_error, /^timeout; a later attempt would be past the deadline/);
});

test("a disabled destination, or a platform with no adapter yet, waits an hour, saying so; an unmapped one is skipped", async () => {
  const { db, meta, google } = await destinations();
  await seed(db, { n: 1, to: [meta, google] });
  await db.vc_destinations.where({ id: meta.id }).update({ enabled: false });
  await deliver(db, { now: NOW, adapters: {} });
  const [m] = deliveriesTo(db, meta);
  const [g] = deliveriesTo(db, google);
  assert.deepEqual([m.status, m.attempts, m.next_attempt, m.last_error], ["pending", 0, iso(NOW + UNAVAILABLE_MS), "the destination meta is disabled"]);
  assert.deepEqual([g.status, g.last_error], ["pending", "this module cannot send to google yet"]);
  // The module's own adapters, as they are today: none, so the service never calls out.
  await deliver(db, { now: NOW + UNAVAILABLE_MS });
  assert.equal(deliveriesTo(db, google)[0].status, "pending");

  await db.vc_mappings.where({ destination: google.id }).delete();
  await deliver(db, { now: NOW + 2 * UNAVAILABLE_MS, adapters: { google: adapter() } });
  assert.deepEqual([deliveriesTo(db, google)[0].status, deliveriesTo(db, google)[0].last_error], ["skipped", "purchase is no longer mapped to google"]);
});

test("a conversion's matching data is cleared once its deliveries are all final, and kept while one is pending", async () => {
  const { db, meta, google } = await destinations();
  const [id] = await seed(db, { n: 1, to: [meta, google] });
  const conversion = () => db.data.vc_conversions.find((c) => c.id === id);
  // Meta sends; Google is down.
  await deliver(db, { now: NOW, adapters: { meta: adapter(), google: adapter({ fail: () => new Error("down") }) } });
  assert.equal(conversion().ip, "203.0.113.5", "kept: Google is still to be sent");
  assert.ok(conversion().hashed);
  const done = await deliver(db, { now: NOW + DAY, adapters: { google: adapter({ answer: () => ({ status: "failed", error: "refused" }) }) } });
  assert.equal(done.cleared, 1);
  assert.deepEqual([conversion().ip, conversion().user_agent, conversion().hashed], [null, null, null]);
  // What it is attributed to stays, for reporting.
  assert.equal(conversion().source.clicks.google.click_id, "g0");
});

test("Record conversion through the real queue, then the service: sent, and its matching data gone", async () => {
  const { db } = await destinations();
  await db.vc_visitors.insert({ visitor: "v".repeat(32), first_seen: iso(NOW - DAY), last_seen: iso(NOW - DAY), last_ip: "198.51.100.7", last_user_agent: "UA" });
  await db.vc_pageviews.insert({ page_id: "pv-1", visitor: "v".repeat(32), session: "s1", site: "shop", regime: "none", entry: true, created_at: iso(NOW - DAY) });
  await db.vc_clicks.insert({ visitor: "v".repeat(32), platform: "google", kind: "gclid", click_id: "Cj0", created_at: iso(NOW - DAY) });
  const recorded = await recordConversion(db, {}, { name: "purchase", value: 20, order_ref: 9, email: "a@b.co", visitor: "v".repeat(32), now: NOW });
  assert.equal(recorded.deliveries, 2);
  assert.ok(db.data.vc_conversions[0].hashed);
  const adapters = { meta: adapter(), google: adapter() };
  assert.equal((await deliver(db, { now: NOW, adapters })).sent, 2);
  assert.equal(adapters.google.calls[0].items[0].conversion.source.clicks.google.click_id, "Cj0");
  assert.equal(db.data.vc_conversions[0].hashed, null);
  assert.equal(db.data.vc_conversions[0].ip, null);
});

test("retracting an order: what was not sent is skipped, Google is sent a retraction, Meta cannot be", async () => {
  const { db, meta, google } = await destinations();
  const [sentOne] = await seed(db, { n: 1, to: [meta, google] });
  await deliver(db, { now: NOW, adapters: { meta: adapter(), google: adapter() } });
  const [pendingOne] = await seed(db, { n: 1, to: [meta, google], first: 2 });

  const sent = await retractConversion(db, { order_ref: "o-1", now: NOW + 1000 });
  assert.deepEqual(sent, { retracted: 1, restated: 0, adjustments: 1, unadjustable: ["meta"] });
  const retraction = db.data.vc_deliveries.find((d) => d.kind === "retraction");
  assert.deepEqual([retraction.conversion, retraction.destination, retraction.status], [sentOne, google.id, "pending"]);
  assert.ok(db.data.vc_conversions.find((c) => c.id === sentOne).retracted_at);
  // Retracted twice: nothing more.
  assert.equal((await retractConversion(db, { order_ref: "o-1", now: NOW + 2000 })).retracted, 0);

  const unsent = await retractConversion(db, { order_ref: "o-2", name: "purchase", now: NOW + 1000 });
  assert.deepEqual(unsent, { retracted: 1, restated: 0, adjustments: 0, unadjustable: [] });
  const dropped = db.data.vc_deliveries.filter((d) => d.conversion === pendingOne);
  assert.ok(dropped.every((d) => d.status === "skipped" && d.last_error === "retracted before it was sent"));
  assert.equal(db.data.vc_conversions.find((c) => c.id === pendingOne).hashed, null, "nothing left to send");

  // The service sends the retraction through the adapter's adjust.
  const adapters = { google: adapter() };
  await deliver(db, { now: NOW + 5000, adapters });
  assert.deepEqual(adapters.google.calls.map((c) => [c.kind, c.items.length, c.items[0].delivery.kind]), [["adjust", 1, "retraction"]]);
  assert.equal(db.data.vc_deliveries.find((d) => d.kind === "retraction").status, "sent");
  // A platform that adjusts, with an adapter that cannot: failed, saying so.
  const { db: db2, google: g2 } = await destinations();
  await seed(db2, { n: 1, to: [g2] });
  await deliver(db2, { now: NOW, adapters: { google: adapter() } });
  await retractConversion(db2, { order_ref: "o-1", now: NOW });
  await deliver(db2, { now: NOW + 1, adapters: { google: adapter({ adjust: false }) } });
  assert.equal(db2.data.vc_deliveries.find((d) => d.kind === "retraction").last_error, "google conversions cannot be retracted");
});

test("a partial refund restates the value: sent with it if still pending, an adjustment if sent; the latest one wins", async () => {
  const { db, meta, google } = await destinations();
  await seed(db, { n: 1, to: [google] });
  await deliver(db, { now: NOW, adapters: { google: adapter() } });
  await seed(db, { n: 1, to: [meta], first: 2 });

  assert.deepEqual(await retractConversion(db, { order_ref: "o-1", value: 6, now: NOW }), { retracted: 0, restated: 1, adjustments: 1, unadjustable: [] });
  await retractConversion(db, { order_ref: "o-1", value: "4.5", now: NOW });
  const restatements = db.data.vc_deliveries.filter((d) => d.kind === "restatement");
  assert.equal(restatements.length, 1, "one row, queued again");
  assert.deepEqual(restatements[0].adjustment, { value: 4.5, currency: "EUR" });

  await retractConversion(db, { order_ref: "o-2", value: 7, now: NOW });
  const adapters = { meta: adapter(), google: adapter() };
  await deliver(db, { now: NOW + 1000, adapters });
  assert.equal(adapters.meta.calls[0].items[0].conversion.value, 7, "the pending one is sent restated");
  assert.equal(adapters.google.calls[0].kind, "adjust");
  assert.deepEqual(adapters.google.calls[0].items[0].delivery.adjustment, { value: 4.5, currency: "EUR" });

  // A retraction overtakes a restatement not yet sent.
  await retractConversion(db, { order_ref: "o-1", value: 3, now: NOW + 2000 });
  await retractConversion(db, { order_ref: "o-1", now: NOW + 3000 });
  assert.equal(db.data.vc_deliveries.find((d) => d.kind === "restatement").status, "skipped");
  assert.equal(db.data.vc_deliveries.find((d) => d.kind === "retraction").status, "pending");
  await assert.rejects(retractConversion(db, { now: NOW }), /say which order/);
});

test("the actions: a payment's amount in cents, recorded and retracted by the provider's reference", async () => {
  const { db } = await destinations();
  const actions = actionsFor({});
  const row = { id: 3, kind: "payment", provider_ref: "pi_123", amount: 1150, currency: "EUR", email: "ann@example.com", visitor: null };
  const config = { name: "purchase", value: "amount", currency: "currency", order_ref: "provider_ref", email: "email", minor_units: true };
  const run = (action, configuration, r = row) => actions[action].run({ db, row: r, configuration, user: null, visitor: null, payload: null });
  await run("record_conversion", config);
  assert.deepEqual([db.data.vc_conversions[0].value, db.data.vc_conversions[0].order_ref], [11.5, "pi_123"]);
  await run("record_conversion", config, { ...row, id: 4, provider_ref: "pi_yen", amount: 500, currency: "JPY" });
  assert.equal(db.data.vc_conversions[1].value, 500, "a currency with no minor unit");
  // A partial refund: 1150 → 650 cents.
  await run("retract_conversion", { order_ref: "provider_ref", value: "amount", minor_units: true }, { ...row, amount: 650 });
  assert.equal(db.data.vc_conversions[0].restated_value, 6.5);
  const out = await run("retract_conversion", { order_ref: "provider_ref" });
  assert.equal(out.retracted, 1);
  assert.ok(db.data.vc_conversions[0].retracted_at);
});

test("the service sweeps when it starts, and soon after a delivery is queued", async () => {
  const { db, meta } = await destinations();
  await seed(db, { n: 1, to: [meta], at: Date.now() - 1000 });
  let listener = null;
  const lines = [];
  const ctx = {
    db,
    log: Object.assign((l) => lines.push(l), { error: (l) => lines.push(l), warn: (l) => lines.push(l) }),
    onTableChange: async (table, callback) => {
      assert.equal(table, "vc_deliveries");
      listener = callback;
    },
  };
  const adapters = { meta: adapter() };
  const stop = await start(ctx, { adapters });
  assert.equal(adapters.meta.calls.length, 1);
  assert.match(lines[0], /delivered \{"sent":1,"failed":0,"retried":0\}/);
  await seed(db, { n: 1, to: [meta], at: Date.now() - 1000, first: 2 });
  listener({ op: "insert", row: db.data.vc_deliveries.at(-1), own: true });
  await new Promise((r) => setTimeout(r, 2300));
  assert.equal(adapters.meta.calls.length, 2);
  await stop();
  assert.ok(CLAIM_LIMIT >= 1000);
});
