// The Graph client (MA1.1–MA1.5) against the fake Graph server: where calls go and how they are
// signed, paging, Meta's errors and what is retried, tokens, batches, writes through the change
// log, and the rate limits the usage headers set.

import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { createRequire } from "node:module";
import { fakeGraph, TOKEN, APP_ID, APP_SECRET } from "./fake-graph.mjs";

const require = createRequire(import.meta.url);
const graph = require("../graph.js");
const ratelimit = require("../ratelimit.js");
const { API_VERSION } = require("../settings.js");

const proof = (token) => crypto.createHmac("sha256", APP_SECRET).update(token).digest("hex");

/** A change log as `ma_changes` will be (MA7): what it was given, in order, noted on the fake
 * server's timeline so a test sees it came before the write. */
function changeLog(g) {
  const rows = [];
  return {
    rows,
    async begin(change) {
      g.note(`begin ${change.method} ${change.path}`);
      rows.push({ ...change, state: "sent" });
      return rows.length - 1;
    },
    async end(handle, outcome) {
      g.note(`end ${outcome.ok ? "ok" : outcome.outcome}`);
      Object.assign(rows[handle], { state: outcome.ok ? "done" : outcome.outcome, outcome });
    },
  };
}

test("a read goes under the pinned version, with the token in a header and the call signed", async (t) => {
  const g = await fakeGraph(t, { routes: [["/act_42/campaigns", { data: [{ id: "1" }] }]] });
  const rows = await graph.getCampaigns("42", { limit: 5 }, g.cfg());
  assert.deepEqual(rows, [{ id: "1" }]);
  const [call] = g.calls;
  assert.equal(call.path, `/${API_VERSION}/act_42/campaigns`);
  assert.equal(call.auth, `Bearer ${TOKEN}`);
  assert.equal(call.query.appsecret_proof, proof(TOKEN));
  assert.equal(call.query.limit, "5");
  assert.ok(call.query.fields.split(",").includes("objective"));
  assert.ok(!call.url.includes(TOKEN));
});

test("the API version is the pinned one: v27.0", () => {
  assert.equal(API_VERSION, "v27.0");
});

test("unsigned when the settings say so", async (t) => {
  const g = await fakeGraph(t, { app_secret: null, routes: [["/me", { id: "7", name: "Agency" }]] });
  const cfg = graph.connection(g.settings({ app_secret: "", appsecret_proof: false }), TOKEN, { limiter: new ratelimit.Limiter() });
  assert.deepEqual(await graph.getMe({}, cfg), { id: "7", name: "Agency" });
  assert.equal(g.calls[0].query.appsecret_proof, undefined);
});

test("the fake server notices a call Meta would refuse", async (t) => {
  const g = await fakeGraph(t, { routes: [["/me", { id: "7" }]] });
  await fetch(`${g.url}/me?access_token=${TOKEN}`, { headers: { Authorization: `Bearer ${TOKEN}` } });
  assert.deepEqual(g.problems, [
    "not under v27.0: GET /me",
    "an access token in the request: /me",
    "wrong or missing appsecret_proof: GET /me",
  ]);
  g.problems.length = 0;
});

test("paging follows Meta's next link, without the token Meta writes into it", async (t) => {
  const g = await fakeGraph(t);
  g.serve([
    ["after=p3", { data: [{ id: "5" }] }],
    ["after=p2", { data: [{ id: "3" }, { id: "4" }], paging: { next: `${g.url}/${API_VERSION}/act_9/ads?access_token=${TOKEN}&after=p3` } }],
    ["/act_9/ads", { data: [{ id: "1" }, { id: "2" }], paging: { next: `${g.url}/${API_VERSION}/act_9/ads?access_token=${TOKEN}&after=p2` } }],
  ]);
  const all = await graph.getAds("9", {}, g.cfg());
  assert.deepEqual(
    all.map((r) => r.id),
    ["1", "2", "3", "4", "5"],
  );
  assert.equal(g.calls.length, 3);
  // Each page signed again, with the token in the header only (the fake server checks both).
  assert.ok(g.calls.every((c) => c.auth === `Bearer ${TOKEN}` && c.query.appsecret_proof === proof(TOKEN)));

  g.serve([
    ["after=p3", { data: [{ id: "5" }] }],
    ["after=p2", { data: [{ id: "3" }], paging: { next: `${g.url}/${API_VERSION}/act_9/ads?after=p3` } }],
    ["/act_9/ads", { data: [{ id: "1" }], paging: { next: `${g.url}/${API_VERSION}/act_9/ads?after=p2` } }],
  ]);
  const two = await graph.getAllPages("/act_9/ads", {}, g.cfg(), { max_pages: 2 });
  assert.deepEqual(
    two.map((r) => r.id),
    ["1", "3"],
  );
});

test("a next link to another host is not followed, and the token is not sent there", async (t) => {
  const g = await fakeGraph(t, { routes: [["/act_9/ads", { data: [{ id: "1" }], paging: { next: "https://evil.example/v27.0/act_9/ads?after=x" } }]] });
  await assert.rejects(graph.getAds("9", {}, g.cfg()), /refused to send a call to https:\/\/evil\.example/);
});

test("Meta's error is kept on the thrown error, with what Meta says to a person first", async (t) => {
  const g = await fakeGraph(t, {
    routes: [
      [
        "/act_9/campaigns",
        {
          status: 400,
          body: {
            error: {
              message: "Invalid parameter",
              type: "OAuthException",
              code: 100,
              error_subcode: 1885183,
              error_user_title: "Ads creative post was created by an app that is in development mode",
              error_user_msg: "It must be in public to create this ad.",
              fbtrace_id: "AbCdEf123",
              error_data: { blame_field_specs: [["creative"]] },
            },
          },
        },
      ],
    ],
  });
  const e = await graph.getCampaigns("9", {}, g.cfg()).catch((e) => e);
  assert.ok(e instanceof graph.MetaError);
  assert.equal(
    e.message,
    "Ads creative post was created by an app that is in development mode: It must be in public to create this ad. (Invalid parameter) [Meta error code 100, subcode 1885183, fbtrace_id AbCdEf123]",
  );
  assert.equal(e.code, 100);
  assert.equal(e.error_subcode, 1885183);
  assert.equal(e.error_user_title, "Ads creative post was created by an app that is in development mode");
  assert.equal(e.error_user_msg, "It must be in public to create this ad.");
  assert.equal(e.fbtrace_id, "AbCdEf123");
  assert.equal(e.status, 400);
  assert.deepEqual(e.error_data, { blame_field_specs: [["creative"]] });
  assert.equal(e.transient, false);
  // Not transient: asked once.
  assert.equal(g.calls.length, 1);
});

test("no token and no app secret in an error, even when Meta repeats them", async (t) => {
  const g = await fakeGraph(t, {
    routes: [["/me", { error: { code: 190, message: `Error validating access token ${TOKEN} for app ${APP_ID} with secret ${APP_SECRET}`, error_user_msg: `Token ${TOKEN} has expired` } }]],
  });
  const e = await graph.getMe({}, g.cfg()).catch((e) => e);
  assert.equal(e.code, 190);
  for (const text of [e.message, e.error_user_msg, JSON.stringify(e), e.stack]) {
    assert.ok(!text.includes(TOKEN), text);
    assert.ok(!text.includes(APP_SECRET), text);
  }
  assert.match(e.message, /\[hidden\]/);
});

test("transient errors are retried with backoff, and the rest are not", async (t) => {
  const g = await fakeGraph(t);
  let n = 0;
  g.serve([["/me", () => (++n < 3 ? { error: { code: 2, message: "Service temporarily unavailable", is_transient: true } } : { id: "7" })]]);
  const cfg = g.cfg(TOKEN, { retry_base_ms: 1000 });
  assert.deepEqual(await graph.getMe({}, cfg), { id: "7" });
  assert.equal(g.calls.length, 3);
  assert.deepEqual(g.sleeps, [1000, 2000]);

  // Given up after max_retries.
  g.serve([["/me", { error: { code: 1, message: "An unknown error occurred" } }]]);
  g.sleeps.length = 0;
  const e = await graph.getMe({}, g.cfg(TOKEN, { max_retries: 2 })).catch((e) => e);
  assert.equal(e.code, 1);
  assert.equal(e.transient, true);
  assert.equal(g.calls.length, 3);

  for (const code of [10, 100, 190, 200, 368]) {
    g.serve([["/me", { error: { code, message: "no" } }]]);
    await assert.rejects(graph.getMe({}, g.cfg()), (e) => e.code === code);
    assert.equal(g.calls.length, 1, `code ${code} asked once`);
  }
});

test("a read is retried after a 5xx that is not JSON, and after a dropped connection", async (t) => {
  const g = await fakeGraph(t);
  let n = 0;
  g.serve([["/me", () => (++n === 1 ? { status: 502, body: "<html>Bad gateway</html>" } : n === 2 ? { destroy: true } : { id: "7" })]]);
  assert.deepEqual(await graph.getMe({}, g.cfg()), { id: "7" });
  assert.equal(g.calls.length, 3);

  g.serve([["/me", { destroy: true }]]);
  const e = await graph.getMe({}, g.cfg(TOKEN, { max_retries: 1 })).catch((e) => e);
  assert.equal(e.unanswered, true);
  assert.match(e.message, /^Meta: no answer to GET \/me/);
  assert.ok(!e.message.includes(TOKEN));
});

test("a long-lived token is asked for with the app's id and secret, and no bearer token", async (t) => {
  const g = await fakeGraph(t, { routes: [["/oauth/access_token", { access_token: "EAAlonglived", token_type: "bearer", expires_in: 5183944 }]] });
  const out = await graph.exchangeLongLivedToken(g.cfg("EAAshort"));
  assert.deepEqual(out, { access_token: "EAAlonglived", token_type: "bearer", expires_in: 5183944 });
  const [call] = g.calls;
  assert.equal(call.auth, undefined);
  assert.deepEqual(
    { ...call.query },
    { grant_type: "fb_exchange_token", client_id: APP_ID, client_secret: APP_SECRET, fb_exchange_token: "EAAshort" },
  );
  // Without the app, nothing is sent.
  const bare = graph.connection(g.settings({ app_id: "", app_secret: "" }), "EAAshort", { limiter: new ratelimit.Limiter() });
  await assert.rejects(graph.exchangeLongLivedToken(bare), /needs the app id and app secret/);
  assert.equal(g.calls.length, 1);
});

test("debug_token is asked with the app's token in the header, and its errors hide both tokens", async (t) => {
  const data = { app_id: APP_ID, type: "SYSTEM_USER", is_valid: true, expires_at: 0, data_access_expires_at: 1798761600, scopes: ["ads_management", "ads_read"] };
  const g = await fakeGraph(t, { routes: [["/debug_token", { data }]] });
  assert.deepEqual(await graph.debugToken(g.cfg()), data);
  const [call] = g.calls;
  assert.equal(call.auth, `Bearer ${APP_ID}|${APP_SECRET}`);
  assert.equal(call.query.input_token, TOKEN);
  assert.equal(call.query.appsecret_proof, undefined);

  g.serve([["/debug_token", { error: { code: 100, message: `Invalid input_token EAAother and ${APP_ID}|${APP_SECRET}` } }]]);
  const e = await graph.debugToken(g.cfg(), "EAAother").catch((e) => e);
  assert.ok(!e.message.includes("EAAother") && !e.message.includes(APP_SECRET), e.message);
});

test("a batch reads many objects in calls of 50, each answer's error kept apart", async (t) => {
  const g = await fakeGraph(t);
  let flaky = 0;
  g.serve([
    ["/v27.0/13?", { error: { code: 100, error_subcode: 33, message: "Object with ID '13' does not exist" } }],
    ["/v27.0/77?", () => (++flaky === 1 ? null : { id: "77", name: "late" })],
    [(req) => req.in_batch, (req) => ({ id: req.path.split("/").pop(), name: `n${req.path.split("/").pop()}` })],
  ]);
  const ids = Array.from({ length: 120 }, (_, i) => String(i + 1));
  const out = await graph.getObjects(ids, { fields: ["id", "name"] }, g.cfg());
  const outer = g.calls.filter((c) => !c.in_batch);
  // 50 + 50 + 20, and once more for the one Meta gave no answer to.
  assert.deepEqual(
    outer.map((c) => JSON.parse(c.form.batch).length),
    [50, 50, 20, 1],
  );
  assert.ok(outer.every((c) => c.method === "POST" && c.path === `/${API_VERSION}/` && c.form.include_headers === "false"));
  assert.equal(JSON.parse(outer[0].form.batch)[0].relative_url, "1?fields=id%2Cname");
  assert.deepEqual(out["1"], { ok: true, body: { id: "1", name: "n1" } });
  assert.deepEqual(out["77"], { ok: true, body: { id: "77", name: "late" } });
  assert.equal(out["13"].ok, false);
  assert.equal(out["13"].error.code, 100);
  assert.match(out["13"].error.message, /does not exist/);
  assert.equal(Object.values(out).filter((a) => a.ok).length, 119);
});

test("a batch holds reads only", async (t) => {
  const g = await fakeGraph(t);
  await assert.rejects(graph.batch([{ method: "POST", path: "/act_9/campaigns" }], g.cfg()), /reads only/);
  assert.equal(g.calls.length, 0);
});

test("a write is refused before Meta is called when there is no change log", async (t) => {
  const g = await fakeGraph(t, { routes: [["/act_9/campaigns", { id: "555" }]] });
  await assert.rejects(graph.post("/act_9/campaigns", { name: "x", status: "PAUSED" }, g.cfg()), /must go through the change log/);
  await assert.rejects(graph.del("/555", g.cfg()), /must go through the change log/);
  assert.equal(g.calls.length, 0);
});

test("a write is logged before it is sent and completed after", async (t) => {
  const g = await fakeGraph(t, { routes: [["/act_9/campaigns", { id: "555" }]] });
  const log = changeLog(g);
  const params = { name: "Spring", objective: "OUTCOME_SALES", status: "PAUSED", special_ad_categories: [], access_token: "EAAsneaky" };
  const out = await graph.post("/act_9/campaigns", params, g.cfg(TOKEN, { changes: log }), { object: "launch 3", who: "admin@agency" });
  assert.deepEqual(out, { id: "555" });
  assert.deepEqual(g.events, ["begin POST /act_9/campaigns", `POST /${API_VERSION}/act_9/campaigns`, "end ok"]);
  const [row] = log.rows;
  assert.deepEqual(row.params, { name: "Spring", objective: "OUTCOME_SALES", status: "PAUSED", special_ad_categories: [] });
  assert.equal(row.account, "act_9");
  assert.equal(row.object, "launch 3");
  assert.equal(row.who, "admin@agency");
  assert.deepEqual(row.outcome, { ok: true, response: { id: "555" } });
  assert.ok(!JSON.stringify(log.rows).includes(TOKEN) && !JSON.stringify(log.rows).includes("EAAsneaky"));
  // Sent as a form, signed, with a list as JSON; the stray token never sent.
  const [call] = g.calls;
  assert.equal(call.form.special_ad_categories, "[]");
  assert.equal(call.form.appsecret_proof, proof(TOKEN));
  assert.equal(call.form.access_token, undefined);

  g.serve([["/555", { success: true }]]);
  assert.deepEqual(await graph.del("/555", g.cfg(TOKEN, { changes: log }), { account: "9" }), { success: true });
  assert.equal(g.calls[0].method, "DELETE");
  assert.equal(log.rows[1].state, "done");
});

test("a write Meta refuses is logged as refused, and one with no answer as unknown, never sent twice", async (t) => {
  const g = await fakeGraph(t, { routes: [["/act_9/campaigns", { error: { code: 100, message: "Invalid parameter", error_user_msg: "The budget is too low" } }]] });
  const log = changeLog(g);
  const cfg = g.cfg(TOKEN, { changes: log });
  await assert.rejects(graph.post("/act_9/campaigns", { daily_budget: 1 }, cfg), /The budget is too low/);
  assert.equal(log.rows[0].state, "refused");
  assert.equal(log.rows[0].outcome.error.error_user_msg, "The budget is too low");

  // Code 2 on a write may have been done: not retried.
  g.serve([["/act_9/campaigns", { error: { code: 2, message: "Service temporarily unavailable" } }]]);
  await assert.rejects(graph.post("/act_9/campaigns", { name: "x" }, cfg));
  assert.equal(g.calls.length, 1);

  g.serve([["/act_9/campaigns", { destroy: true }]]);
  await assert.rejects(graph.post("/act_9/campaigns", { name: "x" }, cfg), /no answer/);
  assert.equal(g.calls.length, 1);
  assert.equal(log.rows[2].state, "unknown");
});

test("a write Meta refuses for its rate is sent again, since nothing was done", async (t) => {
  const g = await fakeGraph(t);
  let n = 0;
  g.serve([["/act_9/campaigns", () => (++n === 1 ? { error: { code: 17, message: "User request limit reached" } } : { id: "556" })]]);
  const log = changeLog(g);
  const limiter = new ratelimit.Limiter({ block_ms: 30 * 1000 });
  assert.deepEqual(await graph.post("/act_9/campaigns", { name: "x" }, g.cfg(TOKEN, { changes: log, limiter, now: () => Date.parse("2026-12-03T10:00:00Z") })), { id: "556" });
  assert.equal(g.calls.length, 2);
  assert.equal(log.rows.length, 1);
  // It waited for the account to open again.
  assert.ok(g.sleeps.includes(30 * 1000), JSON.stringify(g.sleeps));
});

test("validate_only asks Meta to check a write, which logs nothing and needs no log", async (t) => {
  const g = await fakeGraph(t, { routes: [["/act_9/adsets", { success: true }]] });
  const out = await graph.post("/act_9/adsets", { name: "x", status: "PAUSED" }, g.cfg(), { validate_only: true });
  assert.deepEqual(out, { success: true });
  assert.equal(g.calls[0].form.execution_options, '["validate_only"]');
});

test("an account Meta says is throttled is not called until it opens; another account is", async (t) => {
  const g = await fakeGraph(t);
  const usage = JSON.stringify({ 42: [{ type: "ads_management", call_count: 98, total_cputime: 40, total_time: 40, estimated_time_to_regain_access: 5 }] });
  g.serve([
    ["/act_42/campaigns", { status: 200, body: { data: [] }, headers: { "x-business-use-case-usage": usage } }],
    ["/act_43/campaigns", { data: [{ id: "x" }] }],
  ]);
  let clock = Date.parse("2026-12-03T10:00:00Z");
  const cfg = g.cfg(TOKEN, { now: () => clock });
  await graph.getCampaigns("42", {}, cfg);
  const e = await graph.getCampaigns("42", {}, cfg).catch((e) => e);
  assert.equal(e.rate_limited, true);
  assert.equal(e.retry_at, clock + 5 * 60 * 1000);
  assert.match(e.message, /ad account act_42 is near Meta's rate limit/);
  assert.equal(g.calls.length, 1);
  assert.deepEqual(await graph.getCampaigns("43", {}, cfg), [{ id: "x" }]);
  // Five minutes on, it is called again.
  clock += 5 * 60 * 1000;
  await graph.getCampaigns("42", {}, cfg);
  assert.equal(g.calls.filter((c) => c.path.endsWith("act_42/campaigns")).length, 2);
});

test("calls on an account near its limit are spaced out, across connections on the worker", async (t) => {
  const g = await fakeGraph(t);
  g.serve([["/act_42/ads", { status: 200, body: { data: [] }, headers: { "x-ad-account-usage": JSON.stringify({ acc_id_util_pct: 85, reset_time_duration: 120 }) } }]]);
  ratelimit.shared.reset();
  t.after(() => ratelimit.shared.reset());
  const clock = Date.parse("2026-12-03T10:00:00Z");
  // Two connections (two tokens) with no limiter of their own share the worker's.
  const a = g.cfg("EAAfirst", { limiter: undefined, now: () => clock });
  const b = g.cfg("EAAsecond", { limiter: undefined, now: () => clock });
  await graph.getAds("42", {}, a);
  await graph.getAds("42", {}, b);
  // 85% is halfway from 75% to 95%: half of the ten second pace.
  assert.deepEqual(g.sleeps, [5000]);
});
