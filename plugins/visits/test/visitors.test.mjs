// What the server asks and tells the module while it makes a page (TODO-web-analytics WA9.1, WA9.3,
// WA9.4).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { check, event } = require("../visitors.js");
const { collect } = require("../collect.js");
const { recordConversion } = require("../conversions.js");

const SITE = { name: "site", id: "1", url: "https://site.example.com", scripts: ["v"] };
const UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const VISITOR = "b".repeat(32);
const T0 = Date.parse("2026-12-02T12:00:00Z");
const settings = (extra = {}) => ({ regions: "", unknown_region: "opt_in", ...extra });

const request = (extra = {}) => ({
  method: "GET",
  path: "/offer",
  app: SITE,
  ip: "203.0.113.5",
  crawler: false,
  hosts: ["site.example.com"],
  country: null,
  region: null,
  visitor: null,
  cookies: {},
  ...extra,
  headers: { "user-agent": UA, ...extra.headers },
});

/** The visitor's page view, as the page script's beacon stores it. */
async function viewed(db, { visitor = VISITOR, tz = "Asia/Tokyo", configuration = settings(), id = "pv-000001", ...extra } = {}) {
  const body = JSON.stringify({ kind: "pageview", id, url: "https://site.example.com/offer", referrer: "", title: "Offer", tz, width: 1280 });
  const answer = await collect(
    { ...request({ visitor, headers: { origin: SITE.url }, ...extra }), method: "POST", rawBody: Buffer.from(body), text: () => body },
    { db, configuration },
    T0,
  );
  assert.equal(answer.status, 200);
}

test("who may be counted and identified, by region, choice and signal", async () => {
  const ctx = { db: fakeDb(), configuration: settings({ exclude_paths: "/admin/*", exclude_ips: "10.0.0.0/8" }) };
  const is = async (what, extra, want) => assert.deepEqual(await check(request(extra), ctx), want, what);
  const yes = { count: true, identify: true };
  const counted = { count: true, identify: false };
  const no = { count: false, identify: false };
  await is("an opt_in country, nothing chosen", { country: "DE" }, counted);
  await is("an opt_in country, analytics accepted", { country: "DE", cookies: { vc_consent: "a1d0" } }, yes);
  await is("an opt_in country, both refused", { country: "DE", cookies: { vc_consent: "a0d0" } }, counted);
  await is("an opt_out region", { country: "US", region: "US-CA" }, yes);
  await is("an opt_out region with Global Privacy Control: not advertising, but counted", { country: "US", region: "US-CA", headers: { "sec-gpc": "1" } }, yes);
  await is("elsewhere", { country: "JP" }, yes);
  await is("elsewhere, both refused", { country: "JP", cookies: { vc_consent: "a0d0" } }, counted);
  await is("a crawler", { country: "JP", crawler: true }, no);
  await is("no user agent", { country: "JP", headers: { "user-agent": "" } }, no);
  await is("an excluded path", { country: "JP", path: "/admin/users" }, no);
  await is("an excluded address", { country: "JP", ip: "10.1.2.3" }, no);
  await is("an application without the page script", { app: { ...SITE, scripts: ["consent"] } }, null);

  const strict = { db: fakeDb(), configuration: settings({ before_consent: "none" }) };
  assert.deepEqual(await check(request({ country: "DE" }), strict), no);
});

test("a first page nobody can locate is unknown_region's; after that, the last page view says", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  assert.deepEqual(await check(request({ visitor: VISITOR }), ctx), { count: true, identify: false });
  assert.deepEqual(await check(request(), { db, configuration: settings({ unknown_region: "none" }) }), { count: true, identify: true });
  await viewed(db);
  assert.deepEqual(await check(request({ visitor: VISITOR }), ctx), { count: true, identify: true });
  // What the server knows is better than what a browser once said.
  assert.deepEqual(await check(request({ visitor: VISITOR, country: "DE" }), ctx), { count: true, identify: false });
});

const announced = (extra = {}, what = {}) => request({ visitor: VISITOR, event: { name: "signup", props: {}, browser: false, ...what }, ...extra });

test("a goal is an event on the visitor's last page view, and a conversion when it is listed", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings({ browser_conversions: "signup" }) };
  await viewed(db);
  await event(announced(), ctx, T0 + 1000);
  assert.equal(db.data.vc_events.length, 1);
  const stored = db.data.vc_events[0];
  assert.deepEqual(
    [stored.name, stored.visitor, stored.pageview, stored.session, stored.path, stored.site],
    ["signup", VISITOR, "pv-000001", db.data.vc_pageviews[0].session, "/offer", "site"],
  );
  assert.equal(db.data.vc_conversions.length, 1);
  assert.deepEqual([db.data.vc_conversions[0].via, db.data.vc_conversions[0].visitor], ["server", VISITOR]);

  // A followed link is the browser's word, and an unlisted name is an event only.
  await event(announced({}, { browser: true }), ctx, T0 + 2000);
  assert.equal(db.data.vc_conversions[1].via, "browser");
  await event(announced({}, { name: "scrolled" }), ctx, T0 + 3000);
  assert.deepEqual([db.data.vc_events.length, db.data.vc_conversions.length], [3, 2]);

  // Past the session, no page view is claimed.
  await event(announced({}, { name: "scrolled" }), ctx, T0 + 3600 * 1000);
  assert.equal(db.data.vc_events[3].session, null);
});

test("a goal with an order is the order's conversion once, whichever came first", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  await viewed(db);
  const props = { value: 30, currency: "EUR", order: 17 };
  await event(announced({}, { name: "purchase", props }), ctx, T0 + 1000);
  await recordConversion(db, ctx.configuration, { name: "purchase", value: 30, currency: "EUR", order_ref: 17, visitor: VISITOR, now: T0 + 2000 });
  assert.equal(db.data.vc_conversions.length, 1);
  assert.deepEqual([db.data.vc_conversions[0].value, db.data.vc_conversions[0].currency, db.data.vc_conversions[0].order_ref], [30, "EUR", "17"]);

  await recordConversion(db, ctx.configuration, { name: "purchase", value: 9, currency: "EUR", order_ref: 18, visitor: VISITOR, now: T0 + 3000 });
  await event(announced({}, { name: "purchase", props: { ...props, order: 18 } }), ctx, T0 + 4000);
  assert.equal(db.data.vc_conversions.length, 2);
});

test("a visitor who may not be identified is nobody's event; one not counted is none", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings({ exclude_paths: "/admin/*" }) };
  // Counted cookieless in Germany, then a goal: the same session, no visitor id.
  await viewed(db, { visitor: null, country: "DE" });
  assert.equal(db.data.vc_pageviews[0].visitor, null);
  await event(announced({ country: "DE" }), ctx, T0 + 1000);
  assert.deepEqual([db.data.vc_events[0].visitor, db.data.vc_events[0].session], [null, db.data.vc_pageviews[0].session]);

  await event(announced({ country: "DE", crawler: true }), ctx, T0);
  await event(announced({ path: "/admin/x" }), ctx, T0);
  await event(announced({ app: { ...SITE, scripts: [] } }), ctx, T0);
  await event(announced({ country: "DE" }), { db, configuration: settings({ before_consent: "none" }) }, T0);
  await event(announced({}, { name: "<bad>" }), ctx, T0);
  assert.equal(db.data.vc_events.length, 1);
});
