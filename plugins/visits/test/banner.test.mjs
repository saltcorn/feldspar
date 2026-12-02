// The consent banner (TODO-web-analytics WA2.10) on a fake page beside `v`, its choices carried by
// `v` to the real webhook over a fake db.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";
import { fakePage } from "./fake-page.mjs";

const require = createRequire(import.meta.url);
const { pageScriptSource } = require("../pagescript.js");
const { bannerSource, textsOf, cssOf } = require("../banner.js");
const plugin = require("../index.js");

const LANDING = "https://shop.example.com/?utm_source=facebook&fbclid=IwAR2xyz";

function open({ country = "DE", region = null, jar = {}, configuration = {}, db = fakeDb(), lang = "en", headers = {} } = {}) {
  const settings = { regions: "", unknown_region: "opt_in", ...configuration };
  const page = fakePage(LANDING, { ctx: { db, configuration: settings }, server: { country, region, headers }, jar, lang });
  page.run(pageScriptSource(settings));
  page.run(bannerSource(settings));
  return { db, page, settings };
}

const buttons = (page) => page.document.body.all().filter((e) => e.tagName === "BUTTON").map((b) => b.textContent);

test("opt_in: the banner asks, Reject all and Accept all side by side, nothing ticked", async () => {
  const { db, page } = open();
  await page.settle();
  assert.deepEqual(buttons(page), ["Reject all", "Accept all", "Save choices"]);
  const [reject, accept] = page.document.body.all().filter((e) => e.tagName === "BUTTON");
  assert.equal(reject.className, accept.className, "equally prominent");
  const boxes = page.document.body.all().filter((e) => e.tagName === "INPUT");
  assert.deepEqual(
    boxes.map((b) => [b.name, b.checked]),
    [
      ["analytics", false],
      ["advertising", false],
    ],
  );
  assert.equal(page.find("div", undefined).getAttribute("data-feldspar-banner"), "");
  assert.equal(page.find("h2").textContent, "Your privacy");
  // A shadow root with a constructed stylesheet: nothing a CSP would refuse.
  const host = page.document.body.children[0];
  assert.equal(host.shadow.adoptedStyleSheets.length, 1);
  assert.match(host.shadow.adoptedStyleSheets[0].text, /position:fixed/);
  assert.equal(db.data.vc_clicks.length, 0);
});

test("opt_in: Accept all records the choice, sets the cookies, keeps the click id and closes", async () => {
  const { db, page } = open();
  await page.settle();
  page.find("button", "Accept all").click();
  await page.settle();
  assert.equal(buttons(page).length, 0, "closed");
  const [choice] = db.data.vc_consents;
  assert.equal(choice.analytics, true);
  assert.equal(choice.advertising, true);
  assert.equal(choice.method, "banner");
  assert.equal(choice.regime, "opt_in");
  assert.equal(choice.region, "DE");
  assert.equal(page.jar.vc_consent, "a1d1");
  assert.ok(page.jar.visitor);
  assert.equal(db.data.vc_clicks.length, 1);
  assert.equal(db.data.vc_clicks[0].kind, "fbclid");
  assert.equal(db.data.vc_visitors[0].first_source.source, "facebook");
});

test("opt_in: Reject all keeps nothing, and the next page does not ask again", async () => {
  const db = fakeDb();
  const first = open({ db });
  await first.page.settle();
  first.page.find("button", "Reject all").click();
  await first.page.settle();
  assert.equal(first.page.jar.vc_consent, "a0d0");
  assert.equal(first.page.jar.visitor, undefined);
  assert.equal(db.data.vc_clicks.length, 0);
  assert.equal(db.data.vc_visitors.length, 0);
  // The same browser, the next page: no banner.
  const next = open({ db, jar: first.page.jar });
  await next.page.settle();
  assert.equal(buttons(next.page).length, 0);
});

test("opt_in: Save choices sends what was ticked", async () => {
  const { db, page } = open();
  await page.settle();
  page.document.body.all().find((e) => e.tagName === "INPUT" && e.name === "analytics").checked = true;
  page.find("button", "Save choices").click();
  await page.settle();
  assert.equal(page.jar.vc_consent, "a1d0");
  assert.equal(db.data.vc_clicks.length, 0, "advertising was not ticked");
  assert.equal(db.data.vc_visitors.length, 1);
});

test("opt_out: a Your privacy choices button, which opens with what is in force ticked", async () => {
  const { db, page } = open({ country: "US", region: "US-CA" });
  await page.settle();
  assert.deepEqual(buttons(page), ["Your privacy choices"]);
  assert.equal(db.data.vc_clicks.length, 1, "opt_out stores the click id from the first page");
  page.find("button", "Your privacy choices").click();
  assert.equal(page.find("h2").textContent, "Your privacy choices");
  const boxes = page.document.body.all().filter((e) => e.tagName === "INPUT");
  assert.deepEqual(boxes.map((b) => b.checked), [true, true]);
  boxes[1].checked = false;
  page.find("button", "Save choices").click();
  await page.settle();
  assert.equal(page.jar.vc_consent, "a1d0");
  assert.equal(db.data.vc_consents[0].regime, "opt_out");
  assert.deepEqual(buttons(page), ["Your privacy choices"], "back to the button");
});

test("opt_out with Global Privacy Control: no click id kept, and the choice is recorded", async () => {
  const { db, page } = open({ country: "US", region: "US-CA", headers: { "sec-gpc": "1" } });
  await page.settle();
  assert.equal(db.data.vc_clicks.length, 0);
  assert.equal(db.data.vc_consents[0].method, "gpc");
  assert.equal(page.jar.vc_consent, "a1d0");
});

test("none: nothing shown until data-feldspar-consent or openConsent() asks", async () => {
  const { page } = open({ country: "JP" });
  await page.settle();
  assert.equal(buttons(page).length, 0);
  const link = page.document.createElement("a");
  link.setAttribute("data-feldspar-consent", "");
  link.setAttribute("href", "#");
  page.document.body.appendChild(link);
  const event = link.click();
  assert.equal(event.defaultPrevented, true);
  assert.ok(buttons(page).includes("Close"));
  page.find("button", "Close").click();
  assert.equal(buttons(page).length, 0);
  page.emit("feldspar:open-consent", {});
  assert.ok(buttons(page).includes("Accept all"));
});

test("the texts in the page's language, and colours that cannot escape the stylesheet", async () => {
  const { page } = open({ lang: "de-DE", configuration: { banner_texts: "de.title = Ihre Privatsphäre\nde.accept_all = Alle akzeptieren" } });
  await page.settle();
  assert.equal(page.find("h2").textContent, "Ihre Privatsphäre");
  assert.ok(buttons(page).includes("Alle akzeptieren"));
  assert.ok(buttons(page).includes("Reject all"), "a text not given is English");
  assert.deepEqual(textsOf("xx\nde.nope = x").issues.length, 2);
  assert.match(cssOf({ banner_accent: "red;}body{display:none" }), /#1f6feb/);
  assert.match(cssOf({ banner_accent: "#ff0000" }), /#ff0000/);
});

test("a malformed banner text is an issue on the card", async () => {
  await assert.rejects(plugin.onLoad({ banner_texts: "title = Hi" }), /banner/);
});
