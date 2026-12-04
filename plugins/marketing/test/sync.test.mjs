// The service against a fake property: sending, refusals, an offline property, results replaced.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { sweep } = require("../sync.js");
const { originOf } = require("../link.js");

const NOW = Date.parse("2027-03-10T12:00:00Z");
const APP = "6f0c9a52-0000-4000-8000-000000000001";
const log = Object.assign(() => {}, { error: () => {} });

/** A property: what it was asked, and what it answers. */
function property(answers = {}) {
  const asked = [];
  const fetch = async (url, init) => {
    const path = url.replace("https://admin.example.com/_feldspar/marketing/v1", "");
    asked.push({ call: `${init.method} ${path}`, body: init.body ? JSON.parse(init.body) : null, init });
    const key = `${init.method} ${path.split("?")[0]}`;
    const answer = answers[key] || { "GET /status": [200, { permissions: ["briefs", "status", "results"], applications: [{ id: APP, name: "Shop" }] }], "GET /briefs": [200, { briefs: [] }], "GET /results": [200, { covered: null }] }[key] || [200, { status: "received" }];
    if (answer instanceof Error) throw answer;
    const [status, body] = typeof answer === "function" ? answer(path) : answer;
    return new Response(JSON.stringify(body), { status });
  };
  return { asked, fetch, answers };
}

async function setup(fake) {
  const db = fakeDb();
  const row = await db.mk_properties.insert({ name: "Shop", address: "https://admin.example.com/", token: "fsmk_secret" });
  const context = { configuration: {}, log, options: { fetch: fake.fetch }, seen: new Map() };
  return { db, id: row.id, context };
}

const brief = (id, more = {}) => ({ property: id, application: "Shop", title: "Spring", text: "A page.", path: "/spring", ads: ["120210000000000001"], send: true, ...more });

test("a ticked brief is sent once, and its status read", async () => {
  const fake = property();
  const { db, id, context } = await setup(fake);
  const row = await db.mk_briefs.insert(brief(id));
  fake.answers["GET /briefs"] = [200, { briefs: [{ id: `brief-${row.id}`, status: "published", live_url: "https://shop.example.com/spring", preview_url: "javascript:alert(1)" }] }];
  await sweep(db, context, NOW);
  const put = fake.asked.find((a) => a.call === `PUT /briefs/brief-${row.id}`);
  assert.equal(put.body.application, APP);
  assert.deepEqual(put.body.ads, ["120210000000000001"]);
  assert.equal(put.init.headers.authorization, "Bearer fsmk_secret");
  assert.equal(put.init.redirect, "error");
  const now = db.data.mk_briefs[0];
  assert.deepEqual([now.send, now.status, now.live_url, now.preview_url], [false, "published", "https://shop.example.com/spring", null]);
  // Nothing is due: nothing is asked.
  const asked = fake.asked.length;
  await sweep(db, context, NOW + 1000);
  assert.equal(fake.asked.length, asked);
});

test("a brief the property refuses says why and is not sent again", async () => {
  const fake = property();
  const { db, id, context } = await setup(fake);
  const a = await db.mk_briefs.insert(brief(id));
  await db.mk_briefs.insert(brief(id, { application: "Unknown" }));
  fake.answers[`PUT /briefs/brief-${a.id}`] = [400, { error: "`path` is a path" }];
  await sweep(db, context, NOW);
  assert.deepEqual(db.data.mk_briefs.map((b) => b.send), [false, false]);
  assert.match(db.data.mk_briefs[0].problem, /`path`/);
  assert.match(db.data.mk_briefs[1].problem, /Unknown.*Shop/);
});

test("an offline property keeps its briefs waiting and is tried again", async () => {
  const fake = property({ "GET /status": new TypeError("fetch failed") });
  const { db, id, context } = await setup(fake);
  await db.mk_briefs.insert(brief(id));
  await sweep(db, context, NOW);
  assert.match(db.data.mk_properties[0].problem, /could not be reached/);
  assert.equal(db.data.mk_briefs[0].send, true);
  await sweep(db, context, NOW + 60000);
  assert.equal(fake.asked.length, 1, "left alone for five minutes");
  delete fake.answers["GET /status"];
  await sweep(db, context, NOW + 6 * 60000);
  assert.equal(db.data.mk_properties[0].problem, null);
  assert.equal(db.data.mk_briefs[0].send, false);
});

test("a revoked token is the property's problem, and a permission that is not there is not used", async () => {
  const fake = property({ "GET /status": [401, { error: "this marketing link was revoked" }] });
  const { db, id, context } = await setup(fake);
  await db.mk_briefs.insert(brief(id));
  await sweep(db, context, NOW);
  assert.match(db.data.mk_properties[0].problem, /revoked/);
  fake.answers["GET /status"] = [200, { permissions: ["status"], applications: [] }];
  await sweep(db, context, NOW + 6 * 60000);
  assert.ok(!fake.asked.some((a) => a.call.startsWith("PUT") || a.call.startsWith("GET /results")));
});

test("results replace those of the same days, and only those", async () => {
  const fake = property();
  const { db, id, context } = await setup(fake);
  const kept = { property: id, day: "2026-12-01", visits: 1 };
  await db.mk_results.insert(kept);
  const day = { day: "2027-03-01", application: "Shop", landing_page: "/spring", platform: "meta", ad: "1", merged: false, visitors: 12, visits: 14, conversions: 3 };
  let revenue = { GBP: 20.5, USD: 5 };
  fake.answers["GET /results"] = (path) => {
    const { from, to } = Object.fromEntries(new URL(`https://x${path}`).searchParams);
    return [200, { covered: { from, to }, tests_from: from, traffic: day.day >= from && day.day <= to ? [{ ...day, revenue }] : [], tests: [] }];
  };
  await sweep(db, context, NOW);
  const rows = () => db.data.mk_results.filter((r) => r.day === day.day).map((r) => [r.currency, r.revenue, r.visits]);
  assert.deepEqual(rows(), [["GBP", 20.5, 14], ["USD", 5, 0]]);
  assert.deepEqual(fake.asked.filter((a) => a.call.startsWith("GET /results")).map((a) => a.call), [
    "GET /results?from=2027-02-07&to=2027-03-09",
    "GET /results?from=2027-02-03&to=2027-02-06",
  ]);
  // A refund.
  revenue = { GBP: 0 };
  await sweep(db, context, NOW + 7 * 3600 * 1000);
  assert.deepEqual(rows(), [["GBP", 0, 14]]);
  assert.ok(db.data.mk_results.some((r) => r.day === kept.day), "days out of range stay");
});

const FEATURES = ["brief:page", "brief:variant", "publish_at", "results:by_conversion", "results:params"];
const newer = (more = {}) => [200, { permissions: ["briefs", "status", "results"], applications: [{ id: APP, name: "Shop" }], features: FEATURES, report_params: ["assetgroup"], ...more }];
const VARIANT = { kind: "variant", path: "/", experiment: "hero", variants: JSON.stringify([{ name: "speed", text: "Fast." }]) };
const AT = "2027-03-20T09:00:00.000Z";

test("a variant brief or a time to publish is sent only to a property that lists it", async () => {
  // As 0.1.7 answers: no features.
  const fake = property();
  const { db, id, context } = await setup(fake);
  const plain = await db.mk_briefs.insert(brief(id));
  await db.mk_briefs.insert(brief(id, VARIANT));
  await db.mk_briefs.insert(brief(id, { publish_at: new Date(AT) }));
  await db.mk_briefs.insert(brief(id, { kind: "email" }));
  await sweep(db, context, NOW);
  const puts = fake.asked.filter((a) => a.call.startsWith("PUT"));
  assert.deepEqual(puts.map((a) => a.call), [`PUT /briefs/brief-${plain.id}`]);
  assert.ok(!("kind" in puts[0].body) && !("publish_at" in puts[0].body), "a page is sent as before");
  const problems = db.data.mk_briefs.map((b) => b.problem);
  assert.equal(problems[0], null);
  assert.match(problems[1], /variant briefs: it runs an older Feldspar/);
  assert.match(problems[2], /a time to publish at/);
  assert.match(problems[3], /"email" is not a kind of brief/);
  assert.deepEqual(db.data.mk_briefs.map((b) => b.send), [false, false, false, false]);
  assert.deepEqual(db.data.mk_properties[0].features, []);

  // The property is upgraded: they are sent when ticked again.
  fake.answers["GET /status"] = newer();
  for (const row of db.data.mk_briefs.slice(1, 3)) row.send = true;
  context.seen.clear();
  await sweep(db, context, NOW + 1000);
  const sent = fake.asked.filter((a) => a.call.startsWith("PUT")).slice(1).map((a) => a.body);
  assert.deepEqual([sent[0].kind, sent[0].experiment, sent[0].variants], ["variant", "hero", [{ name: "speed", text: "Fast." }]]);
  assert.equal(sent[1].publish_at, AT);
  assert.deepEqual(db.data.mk_briefs.slice(1, 3).map((b) => b.problem), [null, null]);
  assert.deepEqual(db.data.mk_properties[0].features, FEATURES);
});

test("a scheduled brief says when", async () => {
  const fake = property({ "GET /status": newer() });
  const { db, id, context } = await setup(fake);
  const row = await db.mk_briefs.insert(brief(id, { send: false }));
  fake.answers["GET /briefs"] = [200, { briefs: [{ id: `brief-${row.id}`, status: "scheduled", scheduled_for: AT }] }];
  await sweep(db, context, NOW);
  assert.deepEqual([db.data.mk_briefs[0].status, db.data.mk_briefs[0].scheduled_for], ["scheduled", AT]);
});

test("stages are stored, and URL parameters fetched only where the property reports some", async () => {
  const stages = { lead: { conversions: 3, revenue: {} }, won: { conversions: 1, revenue: { GBP: 900 } } };
  const traffic = { day: "2027-03-01", application: "Shop", landing_page: "/", platform: "google", ad: "1", merged: false, visitors: 30, visits: 31, conversions: 4, revenue: { GBP: 900, USD: 10 }, by_conversion: stages };
  const answer = (path) => {
    const { from, to, by } = Object.fromEntries(new URL(`https://x${path}`).searchParams);
    const rows = traffic.day >= from && traffic.day <= to ? [by === "params" ? { ...traffic, params: { assetgroup: "ag-1" } } : traffic] : [];
    return [200, { covered: { from, to }, tests_from: to, traffic: rows, tests: [] }];
  };

  const fake = property({ "GET /status": newer(), "GET /results": answer });
  const { db, context } = await setup(fake);
  await sweep(db, context, NOW);
  const results = db.data.mk_results.filter((r) => r.day === traffic.day);
  assert.deepEqual(results.map((r) => [r.currency, r.conversions, r.by_conversion]), [["GBP", 4, stages], ["USD", 0, null]]);
  const params = db.data.mk_param_results;
  assert.deepEqual(params.map((r) => [r.currency, r.visits, r.params]), [["GBP", 31, { assetgroup: "ag-1" }], ["USD", 0, { assetgroup: "ag-1" }]]);
  assert.deepEqual(params[0].by_conversion, stages);
  assert.ok(fake.asked.some((a) => a.call.endsWith("&by=params")));

  // A property that names no parameters, or an older one, is not asked.
  for (const status of [newer({ report_params: [] }), [200, { permissions: ["results"], applications: [] }]]) {
    const older = property({ "GET /status": status, "GET /results": answer });
    const { db, context } = await setup(older);
    await sweep(db, context, NOW);
    assert.ok(!older.asked.some((a) => a.call.includes("by=params")));
    assert.equal(db.data.mk_param_results.length, 0);
    assert.equal(db.data.mk_results.length, 2);
  }
});

test("the token is never sent in the open", () => {
  assert.equal(originOf("https://a.example/x?y"), "https://a.example");
  assert.equal(originOf("http://127.0.0.1:3000"), "http://127.0.0.1:3000");
  for (const bad of ["http://a.example", "ftp://a.example", "a.example", ""]) assert.throws(() => originOf(bad));
});
