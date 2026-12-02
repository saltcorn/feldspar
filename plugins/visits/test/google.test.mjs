// Google's Data Manager API (TODO-web-analytics WA5), against a fake endpoint that checks what it is
// sent: the signed token request, the event's shape, a rejected request, results that come later,
// adjustments, rate limits, what the admin must fix, and test conversions.

import { test } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import crypto from "node:crypto";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { deliver, checkAccepted, checkWait, reportHealth, sendTests, UNAVAILABLE_MS, CHECK_FIRST_MS, backoff } = require("../delivery.js");
const { recordConversion } = require("../conversions.js");
const { retractConversion } = require("../retract.js");
const { pageHtml } = require("../page.js");

const DAY = 86400000;
const MINUTE = 60000;
const NOW = Date.parse("2026-12-02T12:00:00Z");
const iso = (ms) => new Date(ms).toISOString();
const sha = (t) => crypto.createHash("sha256").update(t).digest("hex");
const V = "v".repeat(32);

const keys = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
const privateKey = keys.privateKey.export({ type: "pkcs8", format: "pem" });
const credentials = JSON.stringify({ type: "service_account", client_email: "ads@p.iam.gserviceaccount.com", private_key: privateKey, private_key_id: "kid1" });

/** Whether a token request is signed as Google asks. */
function signedOk(form) {
  const [head, claims, signature] = String(form.get("assertion")).split(".");
  const of = (part) => JSON.parse(Buffer.from(part, "base64url").toString());
  const c = of(claims);
  return (
    form.get("grant_type") === "urn:ietf:params:oauth:grant-type:jwt-bearer" &&
    of(head).alg === "RS256" &&
    of(head).kid === "kid1" &&
    c.iss === "ads@p.iam.gserviceaccount.com" &&
    c.scope === "https://www.googleapis.com/auth/datamanager" &&
    c.aud === "https://oauth2.googleapis.com/token" &&
    c.exp - c.iat === 3600 &&
    crypto.createVerify("RSA-SHA256").update(`${head}.${claims}`).verify(keys.publicKey, Buffer.from(signature, "base64url"))
  );
}

/** A fake Google. `ingest(body, n)`, `status(requestId, n)` and `token(n)` answer `{ status, body, headers }`, or
 * nothing for the usual answer. */
async function google(t, { ingest = () => null, status = () => null, token = () => null } = {}) {
  const out = { tokens: 0, calls: [], checks: [] };
  const server = http.createServer((req, res) => {
    let text = "";
    req.on("data", (c) => (text += c));
    req.on("end", () => {
      const url = new URL(req.url, "http://x");
      let answer;
      if (req.method === "POST" && url.pathname === "/token") {
        out.tokens += 1;
        answer = token(out.tokens);
        if (!answer) answer = signedOk(new URLSearchParams(text)) ? { status: 200, body: { access_token: `token${out.tokens}`, expires_in: 3600 } } : { status: 400, body: { error: "invalid_grant" } };
      } else if (req.method === "POST" && url.pathname === "/v1/events:ingest") {
        const body = JSON.parse(text);
        out.calls.push({ authorization: req.headers.authorization, body });
        answer = ingest(body, out.calls.length) || { status: 200, body: { requestId: `req-${out.calls.length}` } };
      } else if (req.method === "GET" && url.pathname === "/v1/requestStatus:retrieve") {
        out.checks.push(url.searchParams.get("requestId"));
        answer = status(out.checks.at(-1), out.checks.length) || result("SUCCESS");
      } else answer = { status: 404, body: "" };
      res.writeHead(answer.status, { "content-type": "application/json", ...(answer.headers || {}) });
      res.end(typeof answer.body === "string" ? answer.body : JSON.stringify(answer.body));
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  out.url = `http://127.0.0.1:${server.address().port}`;
  return out;
}

/** Google's answer about a request. */
const result = (requestStatus, errorCounts, more = {}) => ({
  status: 200,
  body: { requestStatusPerDestination: [{ requestStatus, ...(errorCounts ? { errorInfo: { errorCounts } } : {}), ...more }] },
});

/** A refusal naming `fields`. */
const refusal = (...fields) => ({
  status: 400,
  body: { error: { code: 400, status: "INVALID_ARGUMENT", message: "There was a problem with the request.", details: [{ "@type": "type.googleapis.com/google.rpc.BadRequest", fieldViolations: fields.map((field) => ({ field, description: "It is malformed.", reason: "INVALID" })) }] } },
});

async function setup(url, more = {}) {
  const db = fakeDb();
  const destination = await db.vc_destinations.insert({ name: "Google", platform: "google", enabled: true, settings: { customer_id: "123-456-7890", login_customer_id: "999-888-7777" }, credentials, base_url: url, ...more });
  await db.vc_mappings.insert({ event: "purchase", destination: destination.id, platform_event: "555", send_value: true });
  await db.vc_visitors.insert({ visitor: V, last_seen: iso(NOW - 2 * DAY), last_ip: "198.51.100.7", last_user_agent: "UA/1" });
  await db.vc_pageviews.insert({ page_id: "pv-1", visitor: V, session: "s1", site: "shop", path: "/", regime: "opt_out", entry: true, created_at: iso(NOW - 2 * DAY) });
  await click(db, "gclid", "Cj0KCase", NOW - 2 * DAY);
  return { db, destination };
}

const click = (db, kind, id, at) => db.vc_clicks.insert({ visitor: V, platform: "google", kind, click_id: id, created_at: iso(at) });

const purchase = (db, order, more = {}) => recordConversion(db, {}, { name: "purchase", value: 20, currency: "EUR", order_ref: order, visitor: V, now: NOW - 1000, ...more });

const rowOf = (db, order, kind = "conversion") => {
  const c = db.data.vc_conversions.find((x) => x.order_ref === String(order));
  return db.data.vc_deliveries.find((d) => d.conversion === c.id && d.kind === kind);
};

test("a conversion is sent as Google asks, with a signed token that is kept, and is accepted, not yet sent", async (t) => {
  const api = await google(t);
  const { db } = await setup(api.url);
  await purchase(db, "o-1", { value: 49.9, email: "Jane.Doe+Shop@Gmail.com", phone: "+44 7700 900123" });
  const done = await deliver(db, { now: NOW });
  assert.deepEqual([done.accepted, done.sent], [1, 0]);
  assert.equal(api.calls[0].authorization, "Bearer token1");
  assert.deepEqual(api.calls[0].body, {
    destinations: [{ operatingAccount: { accountType: "GOOGLE_ADS", accountId: "1234567890" }, loginAccount: { accountType: "GOOGLE_ADS", accountId: "9998887777" }, productDestinationId: "555" }],
    events: [
      {
        transactionId: "o-1",
        eventTimestamp: iso(NOW - 1000),
        eventSource: "WEB",
        adIdentifiers: { gclid: "Cj0KCase" },
        conversionValue: 49.9,
        currency: "EUR",
        userData: { userIdentifiers: [{ emailAddress: sha("janedoe@gmail.com") }, { phoneNumber: sha("+447700900123") }] },
        consent: { adUserData: "CONSENT_GRANTED", adPersonalization: "CONSENT_GRANTED" },
      },
    ],
    encoding: "HEX",
  });
  const d = rowOf(db, "o-1");
  assert.deepEqual([d.status, d.request_id, d.request_index, d.next_check, d.next_attempt], ["accepted", "req-1", 0, iso(NOW + 30 * MINUTE), null]);
  assert.deepEqual(d.response.matched, ["click", "email", "phone"]);
  assert.ok(db.data.vc_conversions[0].hashed, "kept until the result is known");
  // Accepted: not sent again. The other click ids; no order, no value.
  await click(db, "wbraid", "wb", NOW - DAY);
  await db.vc_mappings.where({ event: "purchase" }).update({ send_value: false });
  const none = await purchase(db, null);
  await click(db, "gbraid", "gb", NOW - DAY + 1);
  await purchase(db, "o-3");
  await deliver(db, { now: NOW });
  assert.equal(api.tokens, 1, "one token for both");
  const [a, b] = api.calls[1].body.events;
  assert.deepEqual([a.transactionId, a.adIdentifiers, a.conversionValue, a.userData], [`vc-${none.conversion}`, { wbraid: "wb" }, undefined, undefined]);
  assert.deepEqual(b.adIdentifiers, { gbraid: "gb" });
});

test("the result: checked after 30 minutes and then less often, each event its own, and matching data cleared only then", async (t) => {
  let state = result("PROCESSING");
  const api = await google(t, { status: () => state });
  const { db } = await setup(api.url);
  for (const o of ["a", "b", "c", "d"]) await purchase(db, o, { email: `${o}@b.co` });
  await deliver(db, { now: NOW });
  assert.deepEqual((await checkAccepted(db, { now: NOW + 29 * MINUTE })).destinations, []);
  const first = await checkAccepted(db, { now: NOW + 30 * MINUTE });
  assert.equal(first.waiting, 4);
  assert.deepEqual(api.checks, ["req-1"], "one call for the whole request");
  assert.equal(rowOf(db, "a").next_check, iso(NOW + 30 * MINUTE + checkWait(30 * MINUTE)));
  assert.equal(checkWait(30 * MINUTE), 39 * MINUTE);
  assert.equal(checkWait(10 * 60 * MINUTE), 60 * MINUTE);
  assert.ok(db.data.vc_conversions.every((c) => c.hashed));

  state = result("PARTIAL_SUCCESS", [
    { reason: "PROCESSING_ERROR_REASON_CLICK_NOT_FOUND", recordCount: "1", recordIndices: [1] },
    { reason: "PROCESSING_ERROR_REASON_DUPLICATE_TRANSACTION_ID", recordCount: "1", recordIndices: [2] },
  ], { warningInfo: { warningCounts: [{ reason: "PROCESSING_WARNING_REASON_X", recordIndices: [3] }] } });
  const done = await checkAccepted(db, { now: NOW + 2 * 3600000 });
  assert.deepEqual([done.sent, done.failed, done.cleared], [3, 1, 4]);
  assert.deepEqual([rowOf(db, "b").status, rowOf(db, "b").last_error], ["failed", "Google: CLICK_NOT_FOUND"]);
  assert.equal(rowOf(db, "c").response.duplicate, true, "Google has it already");
  assert.deepEqual(rowOf(db, "d").response.warnings, ["X"]);
  assert.equal(rowOf(db, "a").status, "sent");
  assert.ok(db.data.vc_conversions.every((c) => c.hashed === null));

  // All of it failed.
  const { db: db2 } = await setup(api.url);
  await purchase(db2, "a");
  await deliver(db2, { now: NOW });
  state = result("FAILED", [{ reason: "PROCESSING_ERROR_REASON_EXPIRED_CLICK", recordCount: "1" }]);
  await checkAccepted(db2, { now: NOW + CHECK_FIRST_MS });
  assert.deepEqual([rowOf(db2, "a").status, rowOf(db2, "a").last_error], ["failed", "Google: EXPIRED_CLICK"]);
});

test("with no result after 24 hours it is sent, unconfirmed, and then not adjusted", async (t) => {
  const api = await google(t, { status: () => ({ status: 503, body: "" }) });
  const { db } = await setup(api.url);
  await purchase(db, "a");
  await purchase(db, "b");
  await deliver(db, { now: NOW });
  await retractConversion(db, { order_ref: "a", now: NOW + 1000 });
  await checkAccepted(db, { now: NOW + 23 * 3600000 });
  assert.deepEqual([rowOf(db, "a").status, rowOf(db, "a").last_error], ["accepted", "Google: status 503"]);
  await checkAccepted(db, { now: NOW + DAY + 3600000 });
  assert.deepEqual([rowOf(db, "a").status, rowOf(db, "a").response.unconfirmed], ["sent", true]);
  await deliver(db, { now: NOW + DAY + 3600000 });
  assert.match(rowOf(db, "a", "retraction").last_error, /never confirmed/);
  assert.equal(rowOf(db, "a", "retraction").status, "skipped");
  assert.deepEqual((await retractConversion(db, { order_ref: "b", now: NOW + 2 * DAY })).unadjustable, ["Google"]);
  assert.equal(api.calls.length, 1);
});

test("an adjustment waits until the conversion is confirmed; a retraction sends 0", async (t) => {
  const api = await google(t);
  const { db } = await setup(api.url);
  await purchase(db, "a", { email: "a@b.co" });
  await purchase(db, "b");
  await deliver(db, { now: NOW });
  assert.equal((await retractConversion(db, { order_ref: "a", value: 12.5, now: NOW + 1000 })).adjustments, 1);
  assert.equal((await retractConversion(db, { order_ref: "b", now: NOW + 1000 })).adjustments, 1);
  await deliver(db, { now: NOW + 2000 });
  assert.equal(api.calls.length, 1);
  const waiting = rowOf(db, "a", "restatement");
  assert.deepEqual([waiting.status, waiting.attempts, waiting.next_attempt], ["pending", 0, iso(NOW + CHECK_FIRST_MS)]);
  await checkAccepted(db, { now: NOW + CHECK_FIRST_MS });
  await deliver(db, { now: NOW + CHECK_FIRST_MS });
  const [a, b] = api.calls[1].body.events;
  assert.deepEqual([a.transactionId, a.conversionValue, a.currency, a.adIdentifiers, a.userData], ["a", 12.5, "EUR", { gclid: "Cj0KCase" }, undefined]);
  assert.deepEqual([b.transactionId, b.conversionValue, b.currency], ["b", 0, "EUR"]);
  assert.equal(api.calls[1].body.destinations[0].productDestinationId, "555");
  assert.equal(rowOf(db, "a", "restatement").status, "accepted");

  // Restated again while Google works on the first: after it. An old answer does not settle the new one.
  await retractConversion(db, { order_ref: "a", value: 5, now: NOW + CHECK_FIRST_MS + 1000 });
  const again = rowOf(db, "a", "restatement");
  assert.deepEqual([again.status, again.request_id, again.next_attempt], ["pending", null, iso(NOW + 2 * CHECK_FIRST_MS)]);
  // And a retraction of it waits for what is accepted: b's is. A refusal since stops both.
  await db.vc_consents.insert({ visitor: V, analytics: true, advertising: false, regime: "opt_out", created_at: iso(NOW) });
  await deliver(db, { now: NOW + 2 * CHECK_FIRST_MS });
  assert.equal(rowOf(db, "a", "restatement").status, "skipped");
  assert.equal(api.calls.length, 2);

  // A conversion Google refused has nothing to adjust.
  const bad = await google(t, { status: () => result("FAILED", [{ reason: "PROCESSING_ERROR_REASON_INVALID_GCLID" }]) });
  const { db: db2 } = await setup(bad.url);
  await purchase(db2, "a");
  await deliver(db2, { now: NOW });
  await retractConversion(db2, { order_ref: "a", now: NOW });
  await checkAccepted(db2, { now: NOW + CHECK_FIRST_MS });
  await deliver(db2, { now: NOW + CHECK_FIRST_MS });
  assert.match(rowOf(db2, "a", "retraction").last_error, /does not have the conversion/);
});

test("a rejected request: the events Google names fail, the rest are sent again with their new places", async (t) => {
  const api = await google(t, { ingest: (body, n) => (n === 1 ? refusal("events.events[1].ad_identifiers", "events.events[3].currency") : null) });
  const { db } = await setup(api.url);
  for (const o of ["a", "b", "c", "d", "e"]) await purchase(db, o);
  const done = await deliver(db, { now: NOW });
  assert.deepEqual([done.accepted, done.failed], [3, 2]);
  assert.match(rowOf(db, "b").last_error, /It is malformed\. INVALID \(events\.events\[1\]\.ad_identifiers\)/);
  assert.deepEqual(["a", "c", "e"].map((o) => rowOf(db, o).request_index), [0, 1, 2]);
  assert.equal(api.calls.length, 2);

  // Naming none: halved until the bad one is found.
  const vague = await google(t, { ingest: (body) => (body.events.some((e) => e.transactionId === "c") ? refusal() : null) });
  const { db: db2 } = await setup(vague.url);
  for (const o of ["a", "b", "c", "d", "e"]) await purchase(db2, o);
  assert.deepEqual([await deliver(db2, { now: NOW })].map((x) => [x.accepted, x.failed]), [[4, 1]]);
  assert.equal(rowOf(db2, "c").status, "failed");
});

test("each conversion action is its own request; one Google will not have is a problem to fix", async (t) => {
  const api = await google(t, { ingest: (body) => (body.destinations[0].productDestinationId === "777" ? refusal("destinations[0].product_destination_id") : null) });
  const { db, destination } = await setup(api.url);
  await db.vc_mappings.insert({ event: "lead", destination: destination.id, platform_event: "777", send_value: true });
  await purchase(db, "a");
  await purchase(db, "l", { name: "lead" });
  await deliver(db, { now: NOW });
  assert.equal(rowOf(db, "a").status, "accepted");
  assert.deepEqual([rowOf(db, "l").status, rowOf(db, "l").attempts, rowOf(db, "l").next_attempt], ["pending", 0, iso(NOW + UNAVAILABLE_MS)]);
  assert.match(db.data.vc_destinations[0].problem, /conversion action 777 of account 1234567890 was refused/);
  await db.vc_mappings.where({ event: "lead" }).update({ platform_event: "Purchase" });
  await deliver(db, { now: NOW + UNAVAILABLE_MS });
  assert.match(db.data.vc_destinations[0].problem, /mapping of lead must give/);
});

test("rate limits, an outage, and a token that stops working", async (t) => {
  const limited = (quota) => ({ status: 429, body: { error: { code: 429, status: "RESOURCE_EXHAUSTED", message: "Quota", details: [{ metadata: { quota_limit: quota } }] } } });
  const answers = [limited("IngestionMutateRequestsPerMinutePerProject"), limited("IngestionMutateRequestsPerDayPerProject"), { status: 503, body: "<html>" }, { status: 401, body: { error: { status: "UNAUTHENTICATED", message: "no" } } }, null];
  const api = await google(t, { ingest: (body, n) => answers[n - 1] });
  const { db } = await setup(api.url);
  await purchase(db, "a");
  await deliver(db, { now: NOW });
  assert.deepEqual([rowOf(db, "a").attempts, rowOf(db, "a").next_attempt], [0, iso(NOW + MINUTE)]);
  await deliver(db, { now: NOW + MINUTE });
  assert.deepEqual([rowOf(db, "a").attempts, rowOf(db, "a").next_attempt], [0, iso(NOW + 61 * MINUTE)]);
  await deliver(db, { now: NOW + 61 * MINUTE });
  assert.deepEqual([rowOf(db, "a").attempts, rowOf(db, "a").next_attempt], [1, iso(NOW + 61 * MINUTE + backoff(1))]);
  await deliver(db, { now: NOW + 70 * MINUTE });
  assert.equal(rowOf(db, "a").status, "accepted", "once more, with a new token");
  assert.deepEqual([api.tokens, api.calls.at(-1).authorization], [2, "Bearer token2"]);
});

test("what the admin must fix is said on the destination, and shows no key", async (t) => {
  const api = await google(t, { ingest: () => ({ status: 403, body: { error: { status: "PERMISSION_DENIED", message: "The caller does not have permission" } } }) });
  const broken = await google(t, { token: () => ({ status: 400, body: { error: "invalid_grant", error_description: "Invalid JWT Signature." } }) });
  for (const [url, change, says] of [
    [api.url, {}, /Standard or Admin access.*does not have permission/],
    [broken.url, {}, /key was deleted or is wrong.*Invalid JWT Signature/],
    [api.url, { settings: {} }, /no customer_id/],
    [api.url, { settings: { customer_id: "abc" } }, /account's number/],
    [api.url, { settings: { customer_id: 1234567890, login_customer_id: "x" } }, /login_customer_id/],
    [api.url, { credentials: "a token" }, /not a service account key/],
    [api.url, { credentials: JSON.stringify({ client_email: "a@b", private_key: "-----BEGIN PRIVATE KEY-----\nSECRET" }) }, /cannot be read/],
  ]) {
    const { db } = await setup(url, change);
    await purchase(db, "a");
    await deliver(db, { now: NOW });
    assert.match(db.data.vc_destinations[0].problem, says);
    assert.doesNotMatch(db.data.vc_destinations[0].problem, /SECRET|BEGIN/);
    assert.deepEqual([rowOf(db, "a").status, rowOf(db, "a").attempts], ["pending", 0]);
  }
  // And when checking.
  const gone = await google(t, { status: () => ({ status: 403, body: { error: { message: "removed" } } }) });
  const { db } = await setup(gone.url);
  await purchase(db, "a");
  await deliver(db, { now: NOW });
  await checkAccepted(db, { now: NOW + CHECK_FIRST_MS });
  assert.match(db.data.vc_destinations[0].problem, /removed/);
  assert.equal(rowOf(db, "a").status, "accepted");
});

test("a test conversion is only checked by Google (validateOnly), for a mapped conversion action", async (t) => {
  const api = await google(t);
  const { db, destination } = await setup(api.url, { send_test: true });
  await sendTests(db, { now: NOW });
  assert.equal(api.calls[0].body.validateOnly, true);
  assert.equal(api.calls[0].body.destinations[0].productDestinationId, "555");
  assert.match(db.data.vc_destinations[0].test_result, /conversion action 555 and would take it/);
  await db.vc_mappings.where({ event: "purchase" }).delete();
  await db.vc_destinations.where({ id: destination.id }).update({ send_test: true });
  await sendTests(db, { now: NOW });
  assert.match(db.data.vc_destinations[0].test_result, /failed: add a mapping/);
});

test("health and the page: waiting for a result, unconfirmed, what events carried, and the setup steps", async (t) => {
  const api = await google(t, { status: (id) => (id === "req-1" ? result("PROCESSING") : null) });
  const { db } = await setup(api.url);
  await purchase(db, "a", { email: "a@b.co" });
  await deliver(db, { now: NOW });
  await checkAccepted(db, { now: NOW + DAY });
  await purchase(db, "b", { now: NOW + DAY });
  await deliver(db, { now: NOW + DAY });
  await reportHealth(db, { now: NOW + DAY });
  const [row] = db.data.vc_destinations;
  assert.deepEqual([row.health.sent, row.health.accepted, row.health.unconfirmed], [1, 1, 1]);
  assert.deepEqual(row.health.inputs.map((i) => [i.key, i.share]), [["click", 100], ["email", 50], ["phone", 0]]);
  const html = pageHtml([row]);
  assert.match(html, /1 sent, 1 waiting for a result, 0 waiting/);
  assert.match(html, /1 were never confirmed/);
  assert.match(html, /<details><summary>How to set it up/);
  assert.match(html, /still counts it/);
  assert.doesNotMatch(html, /PRIVATE KEY/);
  assert.match(pageHtml([{ name: "G", platform: "google", enabled: true }]), /<details open>/);
});
