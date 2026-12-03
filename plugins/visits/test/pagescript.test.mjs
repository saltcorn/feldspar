// The page script `v` (TODO-web-analytics WA2.8) on a fake page, its beacons answered by the real
// webhook over a fake db.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";
import { fakePage } from "./fake-page.mjs";

const require = createRequire(import.meta.url);
const { pageScriptSource, extensionsOf } = require("../pagescript.js");
const plugin = require("../index.js");

/** Settings that make every visitor `none` (no consent needed) unless a test says otherwise. */
const NONE = { regions: "* = none", unknown_region: "none" };

const LANDING =
  "https://shop.example.com/offer?utm_source=google&utm_medium=cpc&utm_campaign=spring&gclid=Cj0KCQabc";

function setup(url = LANDING, options = {}) {
  const db = fakeDb();
  const configuration = { ...NONE, ...(options.configuration || {}) };
  const page = fakePage(url, {
    ctx: { db, configuration },
    server: { hosts: ["shop.example.com", "www.example.org", "admin.example.com"], ...(options.server || {}) },
    referrer: options.referrer || "https://www.google.com/",
    jar: options.jar || {},
    webdriver: options.webdriver,
  });
  return { db, page, configuration };
}

test("the served script parses, and is under 6 KiB before minifying", () => {
  const source = pageScriptSource({});
  new Function(source);
  assert.ok(source.length < 6 * 1024, `${source.length} bytes`);
  assert.ok(!/^\s*\/\//m.test(source), "no comment lines are served");
  // A setting is in the text served, so a new setting is a new URL.
  assert.notEqual(pageScriptSource({ track_outbound: false }), source);
  assert.equal(extensionsOf({ download_extensions: ".pdf, ZIP x/y" }), "pdf|zip");
});

test("the module declares v and consent, v needing the shared cookie and a location source", () => {
  const scripts = plugin.page_scripts({});
  assert.deepEqual(Object.keys(scripts), ["v", "consent"]);
  assert.deepEqual(scripts.v.needs, ["shared_visitor_cookie", "visitor_location"]);
  assert.equal(scripts.consent.needs, undefined);
});

test("a page view on load, with its campaign, and the session kept for the SPA's next page", async () => {
  const { db, page } = setup();
  page.run(pageScriptSource({}));
  await page.settle();
  const [first] = db.data.vc_pageviews;
  assert.equal(first.path, "/offer");
  assert.equal(first.utm_campaign, "spring");
  assert.equal(first.click_platform, "google");
  assert.equal(first.referrer_host, "www.google.com");
  assert.equal(first.screen_width, 1440);
  assert.equal(first.browser, "Chrome");
  assert.equal(first.entry, true);
  assert.equal(db.data.vc_clicks.length, 1, "none: the click id is kept");
  assert.equal(page.window.__feldsparVisits.session, first.session);
  assert.equal(page.window.__feldsparVisits.regime, "none");

  // An SPA navigation: a leave for the first page, a page view for the next, in the same session.
  page.scrollTo(1200);
  page.window.history.pushState({}, "", "/cart");
  await page.settle();
  assert.equal(db.data.vc_pageviews.length, 2);
  const second = db.data.vc_pageviews[1];
  assert.equal(second.path, "/cart");
  assert.equal(second.session, first.session);
  assert.equal(second.entry, false);
  assert.equal(second.referrer_host, null, "the previous page is internal");
  assert.equal(db.data.vc_pageviews[0].scroll_pct, 100);
  // A change of the hash alone is no page view; nor is the same address again.
  page.window.history.pushState({}, "", "/cart#reviews");
  page.window.history.replaceState({}, "", "/cart#reviews");
  await page.settle();
  assert.equal(db.data.vc_pageviews.length, 2);
  // Back.
  page.window.history.replaceState({}, "", "/offer");
  page.window.dispatchEvent(new page.window.CustomEvent("popstate"));
  await page.settle();
  assert.equal(db.data.vc_pageviews.length, 3);
});

test("leave says the engaged time, which stops while the page is hidden", async () => {
  const { db, page } = setup("https://shop.example.com/");
  page.run(pageScriptSource({}));
  await page.settle();
  await new Promise((r) => setTimeout(r, 30));
  page.hide();
  await page.settle();
  const leave = page.beacons.find((b) => b.kind === "leave");
  assert.ok(leave.engaged_ms >= 25, JSON.stringify(leave));
  assert.ok(db.data.vc_pageviews[0].engaged_ms >= 25);
  await new Promise((r) => setTimeout(r, 30));
  page.show();
  page.hide();
  await page.settle();
  const leaves = page.beacons.filter((b) => b.kind === "leave");
  assert.ok(leaves[1].engaged_ms - leaves[0].engaged_ms < 25, "hidden time is not engaged time");
});

test("track() events, those sent before the script started included", async () => {
  const { db, page } = setup("https://shop.example.com/");
  // Sent by the page's own code before the deferred script ran.
  page.emit("feldspar:track", { name: "early", props: {} });
  page.run(pageScriptSource({}));
  page.emit("feldspar:track", { name: "purchase", props: { value: 30, currency: "EUR", plan: "pro" } });
  await page.settle();
  const names = db.data.vc_events.map((e) => e.name).sort();
  assert.deepEqual(names, ["early", "purchase"]);
  const purchase = db.data.vc_events.find((e) => e.name === "purchase");
  assert.equal(purchase.value, 30);
  assert.equal(purchase.currency, "EUR");
  assert.equal(purchase.pageview, db.data.vc_pageviews[0].page_id);
});

test("outbound links and downloads, by setting; links to the instance's other hosts carry _vs", async () => {
  const { db, page } = setup("https://shop.example.com/");
  page.run(pageScriptSource({}));
  await page.settle();
  page.link("https://elsewhere.example.net/page?q=1").click();
  page.link("/files/price-list.pdf").click();
  page.link("/export", { download: "" }).click();
  page.link("/about").click();
  const other = page.link("https://www.example.org/blog");
  other.click();
  await page.settle();
  const events = db.data.vc_events.map((e) => [e.name, e.props.url]);
  assert.deepEqual(events, [
    ["outbound", "elsewhere.example.net/page"],
    ["download", "shop.example.com/files/price-list.pdf"],
    ["download", "shop.example.com/export"],
  ]);
  const session = db.data.vc_pageviews[0].session;
  assert.equal(other.href, `https://www.example.org/blog?_vs=${session}`);

  const off = setup("https://shop.example.com/");
  off.page.run(pageScriptSource({ track_outbound: false, track_downloads: false }));
  await off.page.settle();
  off.page.link("https://elsewhere.example.net/").click();
  off.page.link("/a.pdf").click();
  await off.page.settle();
  assert.equal(off.db.data.vc_events.length, 0);
});

test("a landing _vs joins the session and is taken off the address", async () => {
  const shop = setup("https://shop.example.com/");
  shop.page.run(pageScriptSource({}));
  await shop.page.settle();
  const session = shop.db.data.vc_pageviews[0].session;
  // The same instance (db), another host the cookie does not reach (a fresh jar).
  const page = fakePage(`https://www.example.org/blog?_vs=${session}&utm_source=x`, {
    ctx: { db: shop.db, configuration: NONE },
    server: { hosts: ["shop.example.com", "www.example.org"] },
    jar: {},
  });
  page.run(pageScriptSource({}));
  await page.settle();
  const joined = shop.db.data.vc_pageviews[1];
  assert.equal(joined.session, session);
  assert.equal(joined.site, "shop", "the fake page's app");
  assert.equal(page.location.href, "https://www.example.org/blog?utm_source=x");
  assert.equal(shop.db.data.vc_pageviews.length, 2, "taking _vs off is no page view");
});

test("nothing under automation, on a local address, or twice", async () => {
  const automated = setup("https://shop.example.com/", { webdriver: true });
  automated.page.run(pageScriptSource({}));
  await automated.page.settle();
  assert.equal(automated.page.beacons.length, 0);

  const local = setup("http://localhost:4321/");
  local.page.run(pageScriptSource({}));
  await local.page.settle();
  assert.equal(local.page.beacons.length, 0);

  const twice = setup("https://shop.example.com/");
  twice.page.run(pageScriptSource({}));
  twice.page.run(pageScriptSource({}));
  await twice.page.settle();
  assert.equal(twice.page.beacons.filter((b) => b.kind === "pageview").length, 1);
});

test("an opt_in visitor: the landing's click id is held until advertising is accepted", async () => {
  const { db, page } = setup(LANDING, {
    configuration: { regions: "", unknown_region: "opt_in" },
    server: { country: "DE" },
  });
  page.run(pageScriptSource({}));
  await page.settle();
  assert.equal(page.window.__feldsparVisits.banner, "full");
  assert.equal(db.data.vc_clicks.length, 0);
  assert.equal(db.data.vc_pageviews[0].visitor, null, "cookieless before a choice");
  assert.equal(page.jar.visitor, undefined);
  // The SPA moves on; the choice still carries the landing page.
  page.window.history.pushState({}, "", "/products");
  page.emit("feldspar:consent", { analytics: true, advertising: true });
  await page.settle();
  const consent = page.beacons.find((b) => b.kind === "consent");
  assert.equal(consent.url, LANDING);
  assert.equal(consent.method, "api");
  assert.equal(db.data.vc_clicks.length, 1);
  assert.equal(db.data.vc_clicks[0].click_id, "Cj0KCQabc");
  assert.equal(page.jar.vc_consent, "a1d1");
  assert.ok(page.jar.visitor);
  assert.equal(page.window.__feldsparVisits.banner, null);
  assert.deepEqual(page.window.__feldsparVisits.consent, { analytics: true, advertising: true });
  // A category not given is unchanged.
  page.emit("feldspar:consent", { advertising: false });
  await page.settle();
  assert.deepEqual(page.jar.vc_consent, "a1d0");
});
