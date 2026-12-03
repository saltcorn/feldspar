// What each regime does (TODO-web-analytics WA2.4).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { consentValue, parseConsent, permissions } = require("../consent.js");

const allow = (regime, consent = null, headers = {}, configuration = {}) =>
  permissions({ regime, consent, headers, configuration });

test("a choice round-trips through the cookie, and anything else is no choice", () => {
  for (const analytics of [true, false]) {
    for (const advertising of [true, false]) {
      assert.deepEqual(parseConsent(consentValue({ analytics, advertising })), { analytics, advertising });
    }
  }
  assert.equal(consentValue({ analytics: true, advertising: false }), "a1d0");
  for (const junk of [undefined, null, "", "yes", "a1d1x", "a2d0"]) assert.equal(parseConsent(junk), null);
});

test("opt_in: before a choice, cookieless counting (or none) and nothing else; then what was accepted", () => {
  assert.deepEqual(allow("opt_in"), {
    count: "cookieless",
    identify: false,
    advertising: false,
    banner: "full",
    gpc: false,
    dnt: false,
  });
  assert.equal(allow("opt_in", null, {}, { before_consent: "none" }).count, "none");
  const analytics = allow("opt_in", { analytics: true, advertising: false });
  assert.equal(analytics.count, "cookie");
  assert.equal(analytics.advertising, false);
  assert.equal(analytics.banner, null, "a visitor who chose is not asked again");
  // Advertising alone needs to know who clicked: the cookie, for that.
  const ads = allow("opt_in", { analytics: false, advertising: true });
  assert.equal(ads.identify, true);
  assert.equal(ads.advertising, true);
  const neither = allow("opt_in", { analytics: false, advertising: false });
  assert.equal(neither.count, "cookieless");
  assert.equal(neither.identify, false);
  // Honoured DNT: not even cookieless before a choice; a choice still wins.
  assert.equal(allow("opt_in", null, { dnt: "1" }, { dnt_opt_in: true }).count, "none");
  assert.equal(allow("opt_in", null, { dnt: "1" }).count, "cookieless", "not honoured by default");
  assert.equal(allow("opt_in", { analytics: true, advertising: true }, { dnt: "1" }, { dnt_opt_in: true }).advertising, true);
});

test("opt_out: everything from the first page, GPC and the visitor's opt-out stop advertising only", () => {
  const first = allow("opt_out");
  assert.equal(first.count, "cookie");
  assert.equal(first.advertising, true);
  assert.equal(first.banner, "link");
  const gpc = allow("opt_out", null, { "sec-gpc": "1" });
  assert.equal(gpc.gpc, true);
  assert.equal(gpc.advertising, false);
  assert.equal(gpc.count, "cookie", "analytics continues");
  // GPC outranks an earlier yes: the signal is sent on every request.
  assert.equal(allow("opt_out", { analytics: true, advertising: true }, { "sec-gpc": "1" }).advertising, false);
  const optedOut = allow("opt_out", { analytics: true, advertising: false });
  assert.equal(optedOut.advertising, false);
  assert.equal(optedOut.identify, true);
  // DNT, where honoured, is a refusal of both until a choice.
  const dnt = allow("opt_out", null, { dnt: "1" }, { dnt_opt_out: true });
  assert.equal(dnt.count, "cookieless");
  assert.equal(dnt.advertising, false);
});

test("none: everything, no banner, and a choice made through consent() still holds", () => {
  const all = allow("none");
  assert.deepEqual([all.count, all.identify, all.advertising, all.banner], ["cookie", true, true, null]);
  assert.equal(allow("none", null, { "sec-gpc": "1" }).advertising, true, "GPC is an opt_out region's");
  assert.equal(allow("none", { analytics: true, advertising: false }).advertising, false);
  assert.equal(allow("none", null, { dnt: "1" }, { dnt_none: true }).identify, false);
});
