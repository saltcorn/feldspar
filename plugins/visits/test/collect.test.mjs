// The `collect` webhook (TODO-web-analytics WA2.5), with what each regime stores (WA2.4) and the
// sessions and sources it decides (WA2.6), over an in-memory db.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { collect, MAX_BODY } = require("../collect.js");
const { CRAWLER } = require("../crawlers.js");
const plugin = require("../index.js");

const SHOP = { name: "shop", id: "1", url: "https://shop.example.com", scripts: ["v"] };
const UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const NEW = "a".repeat(32);
const T0 = Date.parse("2026-12-02T12:00:00Z");
const minutes = (n) => T0 + n * 60000;

/** A request as the server hands it to the webhook. */
function request(body, { app = SHOP, headers = {}, visitor = null, cookies = {}, country = null, region = null, ip = "203.0.113.5" } = {}) {
  const raw = Buffer.from(typeof body === "string" ? body : JSON.stringify(body));
  return {
    method: "POST",
    headers: { origin: "https://shop.example.com", "user-agent": UA, ...headers },
    query: {},
    rest: "",
    app,
    ip,
    hosts: ["shop.example.com", "admin.example.com", "www.example.com"],
    country,
    region,
    visitor,
    newVisitor: visitor ? null : NEW,
    cookies,
    rawBody: raw,
    text: () => raw.toString("utf8"),
    json: () => JSON.parse(raw.toString("utf8")),
  };
}

const settings = (extra = {}) => ({ regions: "", unknown_region: "opt_in", ...extra });

let pageCount = 0;
const pageview = (url, extra = {}) => ({
  kind: "pageview",
  id: `pv-${String(++pageCount).padStart(6, "0")}`,
  url,
  referrer: "",
  title: "A page",
  // A time zone in a "none" country: a test about a regime says where the visitor is.
  tz: "Asia/Tokyo",
  width: 1280,
  ...extra,
});

const LANDING = "https://shop.example.com/offer?utm_source=google&utm_medium=cpc&utm_campaign=spring&gclid=Cj0KCQabc&fbclid=IwAR2xyz";

test("the crawler list is the Astro module's", () => {
  const astro = readFileSync(new URL("../../astro/files/server.mjs", import.meta.url), "utf8");
  const theirs = /const CRAWLER =\s*\n?\s*(\/.*\/i);/.exec(astro);
  assert.ok(theirs, "the Astro module still has its CRAWLER");
  assert.equal(CRAWLER.toString(), theirs[1]);
});

test("refused beacons answer 204 and store nothing", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings({ exclude_paths: "/admin/*", exclude_ips: "10.0.0.0/8\n2001:db8::/32" }) };
  const pv = pageview("https://shop.example.com/");
  const cases = [
    ["the admin host", request(pv, { app: null })],
    ["another origin", request(pv, { headers: { origin: "https://evil.example.net" } })],
    ["no origin", request(pv, { headers: { origin: undefined } })],
    ["too big", request({ ...pv, title: "x".repeat(MAX_BODY) })],
    ["script off", request(pv, { app: { ...SHOP, scripts: [] } })],
    ["a crawler", request(pv, { headers: { "user-agent": "Mozilla/5.0 (compatible; Googlebot/2.1)" } })],
    ["no user agent", request(pv, { headers: { "user-agent": "" } })],
    ["not JSON", request("{nope")],
    ["a list", request([pv])],
    ["an unknown kind", request({ ...pv, kind: "nonsense" })],
    ["a page on another host", request({ ...pv, url: "https://other.example.org/" })],
    ["an excluded path", request({ ...pv, url: "https://shop.example.com/admin/users" })],
    ["an excluded address", request(pv, { ip: "10.1.2.3" })],
    ["an excluded IPv6 address", request(pv, { ip: "2001:db8::1" })],
    ["a bad page id", request({ ...pv, id: "../x" })],
  ];
  for (const [what, req] of cases) {
    const answer = await collect(req, ctx, T0);
    assert.equal(answer.status, 204, what);
    assert.equal(answer.body, undefined, what);
    assert.equal(answer.visitor, undefined, what);
  }
  for (const [name, rows] of Object.entries(db.data)) assert.equal(rows.length, 0, `${name} is empty`);
});

test("none: counted by cookie from the first page, with the campaign, the click ids and the first source", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const answer = await collect(
    request(pageview(LANDING, { referrer: "https://www.google.com/" }), { country: "BR" }),
    ctx,
    T0,
  );
  assert.equal(answer.status, 200);
  assert.equal(answer.visitor, "keep", "the visitor cookie is set");
  assert.equal(answer.body.regime, "none");
  assert.equal(answer.body.banner, null);
  assert.match(answer.body.session, /^[0-9a-f]{32}$/);
  const [row] = db.data.vc_pageviews;
  assert.equal(row.visitor, NEW, "stored under the id the cookie will hold");
  assert.match(row.identity, /^[0-9a-f]{32}$/);
  assert.notEqual(row.identity, NEW);
  assert.equal(row.site, "shop");
  assert.equal(row.path, "/offer");
  assert.equal(row.utm_campaign, "spring");
  assert.equal(row.click_platform, "google");
  assert.equal(row.referrer_host, "www.google.com");
  assert.equal(row.country, "BR");
  assert.equal(row.regime, "none");
  assert.equal(row.entry, true);
  assert.equal(row.screen_width, 1280);
  const clicks = db.data.vc_clicks.map((c) => [c.kind, c.click_id, c.fbc]);
  assert.deepEqual(clicks, [
    ["gclid", "Cj0KCQabc", null],
    ["fbclid", "IwAR2xyz", `fb.1.${T0}.IwAR2xyz`],
  ]);
  const [visitor] = db.data.vc_visitors;
  assert.equal(visitor.visitor, NEW);
  assert.match(visitor.fbp, /^fb\.1\.\d+\.\d{10}$/);
  assert.equal(visitor.first_source.source, "google");
  assert.equal(visitor.first_source.campaign, "spring");
  assert.equal(visitor.first_source.landing_path, "/offer");

  // The next page, with the cookie: the same session, not an entry; the first source stays.
  const next = await collect(
    request(pageview("https://shop.example.com/cart", { referrer: "https://shop.example.com/offer" }), { visitor: NEW }),
    ctx,
    minutes(5),
  );
  assert.equal(next.body.session, answer.body.session);
  const second = db.data.vc_pageviews[1];
  assert.equal(second.entry, false);
  assert.equal(second.referrer_host, null, "an internal referrer is not a source");
  assert.equal(db.data.vc_visitors.length, 1);
  assert.equal(db.data.vc_visitors[0].first_source.campaign, "spring");
  assert.equal(db.data.vc_visitors[0].last_seen, new Date(minutes(5)).toISOString());
  assert.equal(db.data.vc_clicks.length, 2, "a click id is kept once");

  // Half an hour later: a new session.
  const later = await collect(request(pageview("https://shop.example.com/"), { visitor: NEW }), ctx, minutes(40));
  assert.notEqual(later.body.session, answer.body.session);
  assert.equal(db.data.vc_pageviews[2].entry, true);
});

test("a page view sent twice is stored once, and engagement and events land on it", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const pv = pageview("https://shop.example.com/");
  const first = await collect(request(pv, { visitor: NEW }), ctx, T0);
  const again = await collect(request(pv, { visitor: NEW }), ctx, minutes(1));
  assert.equal(db.data.vc_pageviews.length, 1);
  assert.equal(again.body.session, first.body.session);

  assert.equal((await collect(request({ kind: "leave", id: pv.id, engaged_ms: 4200, scroll: 55 }), ctx, T0)).status, 204);
  await collect(request({ kind: "leave", id: pv.id, engaged_ms: 900, scroll: 140 }), ctx, T0);
  assert.equal(db.data.vc_pageviews[0].engaged_ms, 4200, "the largest said so far");
  assert.equal(db.data.vc_pageviews[0].scroll_pct, 100);
  // Another application cannot touch it.
  await collect(
    request({ kind: "leave", id: pv.id, engaged_ms: 99999 }, { app: { ...SHOP, name: "blog", url: "https://blog.example.com" }, headers: { origin: "https://blog.example.com" } }),
    ctx,
    T0,
  );
  assert.equal(db.data.vc_pageviews[0].engaged_ms, 4200);

  const ev = { kind: "event", page: pv.id, name: "add_to_cart", props: { sku: "A1" }, value: 19.5, currency: "eur" };
  assert.equal((await collect(request(ev), ctx, minutes(2))).status, 204);
  const [event] = db.data.vc_events;
  assert.equal(event.name, "add_to_cart");
  assert.equal(event.session, first.body.session);
  assert.equal(event.visitor, NEW);
  assert.equal(event.pageview, pv.id);
  assert.equal(event.value, 19.5);
  assert.equal(event.currency, "EUR");
  assert.deepEqual(event.props, { sku: "A1" });
  // An event on no stored page view, or with a name that is not one, is dropped.
  await collect(request({ ...ev, page: "pv-unknown1" }), ctx, T0);
  await collect(request({ ...ev, name: "<script>" }), ctx, T0);
  assert.equal(db.data.vc_events.length, 1);
});

test("opt_in: cookieless before a choice, no click id; accepting stores the held landing page's", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const where = { country: "DE" };
  const answer = await collect(request(pageview(LANDING), where), ctx, T0);
  assert.equal(answer.status, 200);
  assert.equal(answer.visitor, undefined, "no cookie before a choice");
  assert.equal(answer.cookies, undefined);
  assert.equal(answer.body.regime, "opt_in");
  assert.equal(answer.body.banner, "full");
  assert.equal(answer.body.advertising, false);
  const [row] = db.data.vc_pageviews;
  assert.equal(row.visitor, null);
  assert.match(row.identity, /^[0-9a-f]{32}$/);
  assert.equal(row.utm_campaign, "spring", "the campaign is analytics, kept cookieless");
  assert.equal(row.click_platform, "google", "which platform, not the click id");
  assert.equal(db.data.vc_clicks.length, 0);
  assert.equal(db.data.vc_visitors.length, 0);
  assert.equal(db.data.vc_salts.length, 1, "the day's salt");
  assert.match(db.data.vc_salts[0].day, /^\d{4}-\d{2}-\d{2}$/);

  // Cookieless, the same address and browser on the same day is one session.
  const second = await collect(request(pageview("https://shop.example.com/about"), where), ctx, minutes(3));
  assert.equal(second.body.session, answer.body.session);
  // Another address is another visitor.
  const other = await collect(request(pageview("https://shop.example.com/"), { ...where, ip: "198.51.100.7" }), ctx, minutes(3));
  assert.notEqual(other.body.session, answer.body.session);

  // Accept all: recorded, the cookie set, and the landing page's click ids stored now.
  const accepted = await collect(
    request(
      { kind: "consent", analytics: true, advertising: true, method: "banner", url: LANDING, referrer: "https://www.google.com/" },
      where,
    ),
    ctx,
    minutes(4),
  );
  assert.equal(accepted.status, 200);
  assert.equal(accepted.visitor, "keep");
  assert.deepEqual(accepted.cookies, { vc_consent: { value: "a1d1", max_age: 182 * 86400 } });
  assert.equal(accepted.body.banner, null);
  const [record] = db.data.vc_consents;
  assert.deepEqual(
    [record.visitor, record.analytics, record.advertising, record.regime, record.region, record.method],
    [NEW, true, true, "opt_in", "DE", "banner"],
  );
  assert.deepEqual(db.data.vc_clicks.map((c) => c.kind), ["gclid", "fbclid"]);
  assert.equal(db.data.vc_visitors[0].first_source.campaign, "spring");
  assert.match(db.data.vc_visitors[0].fbp, /^fb\.1\./);

  // With the cookies the next page is counted by the visitor id.
  const after = await collect(
    request(pageview("https://shop.example.com/cart"), { ...where, visitor: NEW, cookies: { vc_consent: "a1d1" } }),
    ctx,
    minutes(5),
  );
  assert.equal(after.visitor, "keep");
  assert.equal(after.body.banner, null);
  assert.equal(db.data.vc_pageviews.at(-1).visitor, NEW);
});

test("opt_in: analytics only keeps no click id; refusing both forgets the cookie", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const where = { country: "FR", visitor: NEW };
  const analytics = await collect(request({ kind: "consent", analytics: true, advertising: false, url: LANDING }, where), ctx, T0);
  assert.equal(analytics.cookies.vc_consent.value, "a1d0");
  assert.equal(db.data.vc_clicks.length, 0);
  assert.equal(db.data.vc_visitors[0].fbp, null, "no Meta browser id without advertising");
  const refused = await collect(request({ kind: "consent", analytics: false, advertising: false, method: "api" }, where), ctx, T0);
  assert.equal(refused.visitor, "forget");
  assert.equal(refused.cookies.vc_consent.value, "a0d0");
  assert.equal(db.data.vc_consents[1].method, "api");
  assert.equal(db.data.vc_consents[1].visitor, NEW, "the record says who refused");
  // A consent beacon that is not a choice is nothing.
  assert.equal((await collect(request({ kind: "consent", analytics: "yes" }, where), ctx, T0)).status, 204);
});

test("opt_in with before_consent none: nothing stored until a choice", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings({ before_consent: "none" }) };
  const answer = await collect(request(pageview(LANDING), { country: "IT" }), ctx, T0);
  assert.equal(answer.status, 200);
  assert.equal(answer.body.banner, "full");
  assert.equal(answer.body.session, null);
  assert.equal(db.data.vc_pageviews.length, 0);
  assert.equal(db.data.vc_salts.length, 0);
});

test("opt_out: Global Privacy Control is an opt-out of advertising, recorded once", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const where = { country: "US", region: "US-CA", headers: { "sec-gpc": "1" } };
  const answer = await collect(request(pageview(LANDING), where), ctx, T0);
  assert.equal(answer.body.regime, "opt_out");
  assert.equal(answer.body.banner, "link");
  assert.equal(answer.body.advertising, false);
  assert.equal(answer.visitor, "keep", "analytics continues");
  assert.deepEqual(answer.cookies, { vc_consent: { value: "a1d0", max_age: 182 * 86400 } });
  assert.equal(db.data.vc_pageviews[0].visitor, NEW);
  assert.equal(db.data.vc_clicks.length, 0, "no click id with GPC");
  assert.equal(db.data.vc_visitors[0].fbp, null);
  assert.deepEqual(
    db.data.vc_consents.map((c) => [c.method, c.analytics, c.advertising, c.regime, c.region]),
    [["gpc", true, false, "opt_out", "US-CA"]],
  );
  // With the cookie it set, the next page records nothing more.
  await collect(request(pageview("https://shop.example.com/b"), { ...where, visitor: NEW, cookies: { vc_consent: "a1d0" } }), ctx, minutes(1));
  assert.equal(db.data.vc_consents.length, 1);

  // Without GPC, an opt_out visitor's click ids are kept from the first page.
  const plain = fakeDb();
  await collect(request(pageview(LANDING), { country: "US", region: "US-TX" }), { db: plain, configuration: settings() }, T0);
  assert.equal(plain.data.vc_clicks.length, 2);
  assert.equal(plain.data.vc_pageviews[0].regime, "opt_out");
});

test("the region: the server's, else the browser's time zone, else the unknown-region setting", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const regime = async (where, tz) =>
    (await collect(request(pageview("https://shop.example.com/", { tz }), where), ctx, T0)).body.regime;
  assert.equal(await regime({ country: "JP" }, "Europe/Berlin"), "none", "the server's country wins");
  assert.equal(await regime({}, "Europe/Paris"), "opt_in");
  assert.equal(await regime({}, "America/Los_Angeles"), "opt_out", "a US time zone: the strictest US rule");
  assert.equal(await regime({}, "Asia/Tokyo"), "none");
  assert.equal(await regime({}, "Mars/Olympus"), "opt_in", "nobody knows: the setting");
  const none = { db: fakeDb(), configuration: settings({ unknown_region: "none" }) };
  assert.equal((await collect(request(pageview("https://shop.example.com/", { tz: null })), none, T0)).body.regime, "none");
});

test("a cross-domain link carries the session to a host the cookie does not reach", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const first = await collect(request(pageview("https://shop.example.com/"), { visitor: NEW }), ctx, T0);
  const brand = { name: "brand", id: "2", url: "https://brand.example.org", scripts: ["v"] };
  const other = "b".repeat(32);
  const linked = await collect(
    request(pageview(`https://brand.example.org/?_vs=${first.body.session}`), {
      app: brand,
      headers: { origin: "https://brand.example.org" },
      visitor: other,
    }),
    ctx,
    minutes(2),
  );
  assert.equal(linked.body.session, first.body.session);
  assert.equal(db.data.vc_pageviews[1].entry, false);
  assert.equal(db.data.vc_pageviews[1].site, "brand");
});

test("cookieless counting rotates daily, and a visit across midnight stays one session", async () => {
  const db = fakeDb();
  const ctx = { db, configuration: settings() };
  const where = { country: "NL" };
  const late = Date.parse("2026-12-02T23:55:00Z");
  const a = await collect(request(pageview("https://shop.example.com/"), where), ctx, late);
  const b = await collect(request(pageview("https://shop.example.com/x"), where), ctx, late + 10 * 60000);
  assert.equal(b.body.session, a.body.session);
  assert.notEqual(db.data.vc_pageviews[0].identity, db.data.vc_pageviews[1].identity, "a new day, a new hash");
  assert.equal(db.data.vc_salts.length, 2);
});

test("the settings' problems reach the card, through onLoad", async () => {
  await plugin.onLoad(settings());
  await assert.rejects(plugin.onLoad(settings({ exclude_ips: "10.0.0.0/33\nhello" })), /not an IP address or a CIDR block/);
  assert.deepEqual(Object.keys(plugin.webhooks), ["e"]);
  assert.equal(plugin.webhooks.e.visitor, true);
  assert.deepEqual(plugin.webhooks.e.cookies, ["vc_consent"]);
});

test("the answer names the instance's other hosts only for a visitor who may be identified", async () => {
  const db = fakeDb();
  const none = await collect(request(pageview("https://shop.example.com/")), { db, configuration: settings() }, T0);
  assert.deepEqual(none.body.hosts, ["admin.example.com", "www.example.com"]);
  // opt_in before a choice: cookieless, so no host to carry the session to.
  const asked = await collect(
    request(pageview("https://shop.example.com/", { tz: "Europe/Berlin" })),
    { db, configuration: settings() },
    T0,
  );
  assert.equal(asked.body.regime, "opt_in");
  assert.equal(asked.body.hosts, undefined);
});

test("a page view stores the browser, OS and device", async () => {
  const db = fakeDb();
  await collect(
    request(pageview("https://shop.example.com/"), {
      headers: {
        "user-agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1",
      },
    }),
    { db, configuration: settings() },
    T0,
  );
  const [row] = db.data.vc_pageviews;
  assert.deepEqual([row.browser, row.os, row.device], ["Safari", "iOS", "mobile"]);
});
