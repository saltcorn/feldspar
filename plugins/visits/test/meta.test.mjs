// Meta's Conversions API (TODO-web-analytics WA4), against a fake Graph endpoint that checks what it
// is sent: the event's shape, batches halved around a bad event, what the admin must fix, rate
// limits, Limited Data Use, test conversions, funnel events, and the destination's health and page.

import { test } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import crypto from "node:crypto";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { deliver, reportHealth, sendTests, start, UNAVAILABLE_MS, backoff } = require("../delivery.js");
const { recordConversion, recordFunnel, isBrowserConversion } = require("../conversions.js");
const { API_VERSION, MAX_CALLS } = require("../meta.js");
const { collect } = require("../collect.js");
const { sweep } = require("../retention.js");
const { destinationsPage } = require("../page.js");

const DAY = 86400000;
const NOW = Date.parse("2026-12-02T12:00:00Z");
const iso = (ms) => new Date(ms).toISOString();
const sha = (t) => crypto.createHash("sha256").update(t).digest("hex");
const V = "v".repeat(32);

/** A fake Graph endpoint. `answer(body, call)` gives `{ status, body, headers }`, or nothing for
 * Meta's usual answer. A request that is not shaped as Meta asks is a 404. */
async function graph(t, answer = () => null) {
  const calls = [];
  const server = http.createServer((req, res) => {
    let text = "";
    req.on("data", (c) => (text += c));
    req.on("end", () => {
      const ok = req.method === "POST" && req.url === `/${API_VERSION}/123456789012345/events` && req.headers["content-type"] === "application/json";
      const body = ok ? JSON.parse(text) : null;
      calls.push({ url: req.url, authorization: req.headers.authorization, body });
      const given = ok ? answer(body, calls.length) : { status: 404, body: { error: { code: 2500, message: "Unknown path" } } };
      const out = given || { status: 200, body: { events_received: body.data.length, messages: [], fbtrace_id: "trace" } };
      res.writeHead(out.status, { "content-type": "application/json", ...(out.headers || {}) });
      res.end(typeof out.body === "string" ? out.body : JSON.stringify(out.body));
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { calls, url: `http://127.0.0.1:${server.address().port}`, events: () => calls.flatMap((c) => c.body.data) };
}

async function setup(url, more = {}) {
  const db = fakeDb();
  const meta = await db.vc_destinations.insert({
    name: "Meta",
    platform: "meta",
    enabled: true,
    settings: { dataset_id: "123456789012345", test_event_code: "TEST1" },
    credentials: "EAAtoken",
    base_url: url,
    ...more,
  });
  await db.vc_mappings.insert({ event: "purchase", destination: meta.id, platform_event: "Purchase", send_value: true });
  await db.vc_visitors.insert({
    visitor: V,
    fbp: "fb.1.1.2222222222",
    last_seen: iso(NOW - 2 * DAY),
    last_ip: "198.51.100.7",
    last_user_agent: "UA/1",
    last_url: "https://shop.example.com/offer",
  });
  await db.vc_pageviews.insert({ page_id: "pv-1", visitor: V, session: "s1", site: "shop", path: "/offer", regime: "opt_out", entry: true, created_at: iso(NOW - 2 * DAY) });
  await db.vc_clicks.insert({ visitor: V, platform: "meta", kind: "fbclid", click_id: "IwAR2xYz", fbc: "fb.1.1700000000000.IwAR2xYz", created_at: iso(NOW - 2 * DAY) });
  return { db, meta };
}

/** `n` conversions of the visitor, through the real queue. */
async function purchases(db, n, at = NOW - 1000, first = 1) {
  for (let i = 0; i < n; i++) await recordConversion(db, {}, { name: "purchase", value: 20, currency: "EUR", order_ref: first + i, visitor: V, now: at });
}

test("an event is as Meta asks: hashed and unhashed user data, the page, the order, and no test code", async (t) => {
  const api = await graph(t);
  const { db } = await setup(api.url);
  const recorded = await recordConversion(db, {}, { name: "purchase", value: 49.9, currency: "eur", order_ref: 9, email: " Jane.Doe@Gmail.com", phone: "+44 7700 900123", visitor: V, now: NOW - 1500 });
  assert.equal((await deliver(db, { now: NOW })).sent, 1);
  assert.equal(api.calls[0].authorization, "Bearer EAAtoken");
  assert.deepEqual(api.calls[0].body, {
    data: [
      {
        event_name: "Purchase",
        event_time: Math.floor((NOW - 1500) / 1000),
        event_id: String(recorded.conversion),
        action_source: "website",
        event_source_url: "https://shop.example.com/offer",
        user_data: {
          client_user_agent: "UA/1",
          client_ip_address: "198.51.100.7",
          fbc: "fb.1.1700000000000.IwAR2xYz",
          fbp: "fb.1.1.2222222222",
          em: [sha("jane.doe@gmail.com")],
          ph: [sha("447700900123")],
        },
        custom_data: { value: 49.9, currency: "EUR", order_id: "9" },
      },
    ],
  });
  const [d] = db.data.vc_deliveries;
  assert.equal(d.status, "sent");
  assert.deepEqual(d.response.matched, ["fbc", "fbp", "ip_ua", "em", "ph"]);
  assert.equal(d.response.fbtrace_id, "trace");
  const c = db.data.vc_conversions[0];
  assert.deepEqual([c.ip, c.user_agent, c.url, c.hashed], [null, null, null, null], "cleared once sent");

  // Without the value, when the mapping says so; credentials as JSON do too.
  await db.vc_mappings.where({ event: "purchase" }).update({ send_value: false });
  await db.vc_destinations.where({ name: "Meta" }).update({ credentials: '{"access_token":"EAAother"}' });
  await purchases(db, 1);
  await deliver(db, { now: NOW });
  assert.equal(api.calls[1].authorization, "Bearer EAAother");
  assert.deepEqual(api.calls[1].body.data[0].custom_data, { order_id: "1" });
});

test("a conversion with no user agent or page is not sent, saying why, and one past 7 days never reaches Meta", async (t) => {
  const api = await graph(t);
  const { db } = await setup(api.url);
  await recordConversion(db, {}, { name: "purchase", order_ref: "a", visitor: V, user_agent: null, now: NOW - 1000 });
  await recordConversion(db, {}, { name: "purchase", order_ref: "b", visitor: V, url: null, now: NOW - 1000 });
  await purchases(db, 1, NOW - 8 * DAY, 50);
  await deliver(db, { now: NOW });
  assert.equal(api.calls.length, 0);
  const errors = db.data.vc_deliveries.map((d) => [d.status, d.last_error]);
  assert.match(errors[0][1], /user agent/);
  assert.match(errors[1][1], /address of the page/);
  assert.match(errors[2][1], /more than 7 days old/);
  assert.ok(errors.every(([s]) => s === "failed"));
});

/** Meta's refusal of a request with events in it that it will not have. */
const refusal = { status: 400, body: { error: { code: 100, message: "Invalid parameter", error_user_msg: "The event is not valid" } } };

test("a refused batch is halved until the bad event is found, and the rest is sent", async (t) => {
  let bad = null;
  const api = await graph(t, (body) => (body.data.some((e) => e.custom_data.order_id === bad) ? refusal : null));
  const { db } = await setup(api.url);
  bad = "37";
  await purchases(db, 100);
  const done = await deliver(db, { now: NOW });
  assert.equal(done.sent, 99);
  assert.equal(done.failed, 1);
  const failed = db.data.vc_deliveries.find((d) => d.status === "failed");
  assert.equal(failed.last_error, "Meta: Invalid parameter The event is not valid (code 100)");
  assert.equal(db.data.vc_conversions.find((c) => c.id === failed.conversion).order_ref, "37");
  assert.ok(api.calls.length <= 15, `${api.calls.length} calls`);
});

test("a batch that is all bad stops after so many calls; what is left waits for a retry", async (t) => {
  const api = await graph(t, () => refusal);
  const { db } = await setup(api.url);
  await purchases(db, 200);
  const done = await deliver(db, { now: NOW });
  assert.equal(api.calls.length, MAX_CALLS);
  assert.ok(done.failed > 0 && done.retried > 0);
  assert.equal(done.failed + done.retried, 200);
});

test("a rate limit or an outage midway keeps what was sent and retries the rest", async (t) => {
  const limit = { status: 400, body: { error: { code: 80004, message: "Too many calls" } }, headers: { "x-business-use-case-usage": JSON.stringify({ 1: [{ estimated_time_to_regain_access: 10 }] }) } };
  const api = await graph(t, (body, n) => (n === 1 ? refusal : n === 3 ? limit : null));
  const { db } = await setup(api.url);
  await purchases(db, 4);
  await deliver(db, { now: NOW });
  const rows = db.data.vc_deliveries;
  assert.deepEqual(rows.map((d) => d.status), ["sent", "sent", "pending", "pending"]);
  assert.deepEqual([rows[2].attempts, rows[2].next_attempt], [0, iso(NOW + 600000)], "no attempt counted");

  // The whole call limited: the header, else five minutes. A 5xx: the back-off.
  const down = await graph(t, (body, n) => (n === 1 ? { status: 429, body: { error: { code: 4, message: "limit" } }, headers: { "retry-after": "120" } } : { status: 503, body: "<html>" }));
  const { db: db2 } = await setup(down.url);
  await purchases(db2, 1);
  await deliver(db2, { now: NOW });
  assert.deepEqual([db2.data.vc_deliveries[0].attempts, db2.data.vc_deliveries[0].next_attempt], [0, iso(NOW + 120000)]);
  await deliver(db2, { now: NOW + 120000 });
  const [d] = db2.data.vc_deliveries;
  assert.deepEqual([d.status, d.attempts, d.next_attempt, d.last_error], ["pending", 1, iso(NOW + 120000 + backoff(1)), "Meta: status 503"]);
});

test("what the admin must fix is shown on the destination, waits without counting attempts, and goes once fixed", async (t) => {
  let expired = true;
  const api = await graph(t, () => (expired ? { status: 400, body: { error: { code: 190, error_subcode: 463, message: "Session has expired" } } } : null));
  const { db, meta } = await setup(api.url);
  await purchases(db, 2);
  await deliver(db, { now: NOW });
  const destination = () => db.data.vc_destinations.find((x) => x.id === meta.id);
  assert.match(destination().problem, /expired, was revoked or is wrong.*Session has expired \(code 190\/463\)/);
  assert.ok(!destination().problem.includes("EAAtoken"));
  assert.ok(db.data.vc_deliveries.every((d) => d.status === "pending" && d.attempts === 0 && d.next_attempt === iso(NOW + UNAVAILABLE_MS)));
  expired = false;
  await deliver(db, { now: NOW + UNAVAILABLE_MS });
  assert.equal(destination().problem, null);
  assert.ok(db.data.vc_deliveries.every((d) => d.status === "sent"));

  // Not set up: nothing is called.
  for (const [change, says] of [
    [{ settings: {} }, /no dataset_id/],
    [{ settings: { dataset_id: 12345678901234567890 } }, /in quotes/],
    [{ settings: { dataset_id: "../me" } }, /digits only/],
    [{ credentials: null }, /no access token/],
  ]) {
    const { db: other } = await setup(api.url, change);
    await purchases(other, 1);
    const before = api.calls.length;
    await deliver(other, { now: NOW });
    assert.match(other.data.vc_destinations[0].problem, says);
    assert.equal(api.calls.length, before);
  }
});

test("a visitor who refuses advertising before it is sent: Limited Data Use in opt_out, skipped in opt_in", async (t) => {
  const api = await graph(t);
  const { db, meta } = await setup(api.url);
  await purchases(db, 1, NOW - 5000);
  await db.vc_consents.insert({ visitor: V, analytics: true, advertising: false, regime: "opt_out", method: "gpc", created_at: iso(NOW - 1000) });
  await deliver(db, { now: NOW });
  const [event] = api.events();
  assert.deepEqual([event.data_processing_options, event.data_processing_options_country, event.data_processing_options_state], [["LDU"], 0, 0]);

  await db.vc_conversions.where({ order_ref: "1" }).update({ consent: { regime: "opt_in", analytics: true, advertising: true } });
  await db.vc_deliveries.where({ destination: meta.id }).update({ status: "pending", next_attempt: iso(NOW) });
  await deliver(db, { now: NOW });
  assert.equal(api.calls.length, 1);
  assert.deepEqual([db.data.vc_deliveries[0].status, db.data.vc_deliveries[0].last_error], ["skipped", "the visitor refused advertising before it was sent"]);
  // A refusal from before the conversion, since taken back, is not one.
  await db.vc_consents.insert({ visitor: V, analytics: true, advertising: true, regime: "opt_out", created_at: iso(NOW) });
  await purchases(db, 1, NOW + 1, 2);
  await deliver(db, { now: NOW + 2 });
  assert.equal(api.events()[1].data_processing_options, undefined);
});

test("a test conversion: ticked on the destination, sent once with the test code, and its result written", async (t) => {
  const api = await graph(t);
  const { db, meta } = await setup(api.url);
  await db.vc_destinations.where({ id: meta.id }).update({ send_test: true });
  await Promise.all([sendTests(db, { now: NOW }), sendTests(db, { now: NOW })]);
  assert.equal(api.calls.length, 1);
  assert.equal(api.calls[0].body.test_event_code, "TEST1");
  assert.equal(db.data.vc_destinations[0].send_test, false);
  assert.match(db.data.vc_destinations[0].test_result, /^2026-12-02T12:00:00.000Z: Meta received 1 test event/);
  assert.equal(db.data.vc_deliveries.length, 0);
  await db.vc_destinations.where({ id: meta.id }).update({ send_test: true, settings: { dataset_id: "123456789012345" } });
  await sendTests(db, { now: NOW });
  assert.match(db.data.vc_destinations[0].test_result, /failed: the settings have no test_event_code/);
});

const ctxOf = (db) => ({ db, configuration: {}, log: { error: (e) => assert.fail(e) } });

/** A beacon from the shop, in a regime with no consent asked, or Berlin's. */
function beacon(body, { tz = "Asia/Tokyo", cookies = {}, headers = {} } = {}) {
  const text = JSON.stringify({ tz, ...body });
  return {
    app: { name: "shop", url: "https://shop.example.com", scripts: ["v"] },
    headers: { origin: "https://shop.example.com", "user-agent": "Mozilla/5.0 Chrome/140", ...headers },
    rawBody: Buffer.from(text),
    text: () => text,
    ip: "203.0.113.9",
    hosts: ["shop.example.com"],
    cookies,
    visitor: "w".repeat(32),
  };
}

test("funnel events: page views by path and events by name, under the same consent, not counted as conversions", async (t) => {
  const api = await graph(t);
  const { db, meta } = await setup(api.url);
  const google = await db.vc_destinations.insert({ name: "G", platform: "google", enabled: true });
  const map = (event, platform_event, applies_to, destination = meta.id) => db.vc_mappings.insert({ event, destination, platform_event, applies_to, send_value: true });
  await map("*", "PageView", "page");
  await map("/products/*", "ViewContent", "page");
  await map("add_to_cart", "AddToCart", "event");
  await map("/products/*", "x", "page", google.id);
  assert.equal(await isBrowserConversion(db, {}, "add_to_cart"), false);

  const url = "https://shop.example.com/products/7?fbclid=IwAR9&email=a@b.co";
  const now = Date.now();
  await collect(beacon({ kind: "pageview", id: "pageview1", url }), ctxOf(db), now);
  await collect(beacon({ kind: "pageview", id: "pageview1", url }), ctxOf(db), now); // sent twice
  await collect(beacon({ kind: "event", page: "pageview1", name: "add_to_cart", value: 5, currency: "EUR" }), ctxOf(db), now);
  const kept = db.data.vc_visitors.find((v) => v.visitor === "w".repeat(32));
  assert.equal(kept.last_url, "https://shop.example.com/products/7", "no parameters");
  assert.deepEqual(db.data.vc_conversions.map((c) => [c.kind, c.name]), [["page", "*"], ["page", "/products/*"], ["event", "add_to_cart"]]);
  assert.ok(db.data.vc_deliveries.every((d) => d.destination === meta.id), "Google takes no funnel events");
  await deliver(db, { now });
  const events = api.events();
  assert.deepEqual(events.map((e) => e.event_name), ["PageView", "ViewContent", "AddToCart"]);
  assert.ok(events.every((e) => e.event_source_url === "https://shop.example.com/products/7" && e.user_data.client_ip_address === "203.0.113.9" && e.user_data.fbp));
  // Stored before its page's funnel events, so the first already has the click.
  assert.match(events[0].user_data.fbc, /^fb\.1\.\d+\.IwAR9$/);
  assert.deepEqual(events[2].custom_data, { value: 5, currency: "EUR" });

  // opt_in, before a choice: nothing.
  await collect(beacon({ kind: "pageview", id: "pageview2", url }, { tz: "Europe/Berlin" }), ctxOf(db), now);
  // opt_out with Global Privacy Control: nothing.
  await collect(beacon({ kind: "pageview", id: "pageview3", url }, { tz: "America/Los_Angeles", headers: { "sec-gpc": "1" } }), ctxOf(db), now);
  assert.equal(db.data.vc_conversions.length, 3);

  // Deleted after 30 days, with their deliveries; a conversion stays.
  await purchases(db, 1, now);
  await sweep(db, {}, now + 31 * DAY);
  assert.deepEqual(db.data.vc_conversions.map((c) => c.name), ["purchase"]);
  assert.equal(db.data.vc_deliveries.length, 1);
  // A disabled destination's funnel events are not kept waiting.
  await db.vc_destinations.where({ id: meta.id }).update({ enabled: false });
  assert.equal(await recordFunnel(db, {}, { kind: "event", name: "add_to_cart", visitor: V, consent: { regime: "none", advertising: true }, now }), 0);
});

test("a conversion's mapping and a funnel mapping of the same name are kept apart", async (t) => {
  const api = await graph(t);
  const { db } = await setup(api.url);
  await purchases(db, 1);
  await db.vc_mappings.where({ event: "purchase" }).update({ applies_to: "event" });
  await deliver(db, { now: NOW });
  assert.equal(db.data.vc_deliveries[0].status, "skipped");
  assert.equal(api.calls.length, 0);
});

test("health: counts, reasons and the shares of what events are matched with, on a page for admins", async (t) => {
  const api = await graph(t, (body) => (body.data.some((e) => e.custom_data.order_id === "3") ? refusal : null));
  const { db, meta } = await setup(api.url, { name: "<Meta>" });
  await purchases(db, 4);
  await deliver(db, { now: NOW });
  await reportHealth(db, { now: NOW });
  const { health } = db.data.vc_destinations.find((x) => x.id === meta.id);
  assert.deepEqual([health.sent, health.failed, health.pending, health.skipped, health.sampled], [3, 1, 0, 0, 3]);
  assert.equal(health.failures[0].count, 1);
  assert.deepEqual(health.inputs.map((i) => [i.key, i.share, Boolean(i.advice)]), [["fbc", 100, false], ["fbp", 100, false], ["ip_ua", 100, false], ["em", 0, true]]);

  const answer = async (user) => {
    const out = { status: 200, body: "" };
    const res = { status: (s) => ((out.status = s), res), type: () => res, set: () => res, send: (b) => (out.body = b) };
    await destinationsPage({ user }, res, async () => db.vc_destinations.rows());
    return out;
  };
  const page = await answer({ role_id: 1 });
  assert.match(page.body, /&lt;Meta&gt;/);
  assert.match(page.body, /3 sent, 0 waiting, 1 failed/);
  assert.match(page.body, /Hashed email<\/td><td>0%/);
  assert.ok(!page.body.includes("EAAtoken"));
  assert.equal((await answer({ role_id: 80 })).status, 403);
  assert.equal((await answer(undefined)).status, 403);
});

test("the service answers a ticked test, and reports health after delivering", async (t) => {
  const api = await graph(t);
  const { db, meta } = await setup(api.url);
  await purchases(db, 1, Date.now() - 1000);
  const listeners = {};
  const stop = await start({
    db,
    log: Object.assign(() => {}, { error: (e) => assert.fail(e), warn: () => {} }),
    onTableChange: async (table, callback) => (listeners[table] = callback),
  });
  assert.equal(db.data.vc_destinations[0].health.sent, 1);
  await db.vc_destinations.where({ id: meta.id }).update({ send_test: true });
  listeners.vc_destinations({ op: "update", row: db.data.vc_destinations[0], own: false });
  for (let i = 0; i < 100 && !db.data.vc_destinations[0].test_result; i++) await new Promise((r) => setTimeout(r, 20));
  assert.match(db.data.vc_destinations[0].test_result, /Meta received 1 test/);
  await stop();
});
