// Sources and sessions (TODO-web-analytics WA2.6).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { keptParams, landingOf, referrerOf, sourceOf, firstSourceOf } = require("../sources.js");
const { resolveSession, dayJustTurned, timeoutOf } = require("../sessions.js");

const landing = (href, keep) => landingOf(new URL(href), keep);

test("a landing URL's campaign, click ids, kept parameters and linked session", () => {
  const l = landing(
    "https://shop.example.com/p/1?utm_source=google&utm_medium=cpc&utm_campaign=spring&gclid=Cj0KCQ&fbclid=IwAR1&campaignid=42&other=x&_vs=" +
      "0123456789abcdef0123456789abcdef",
    keptParams({}),
  );
  assert.equal(l.path, "/p/1");
  assert.equal(l.utm.utm_source, "google");
  assert.equal(l.utm.utm_term, null);
  assert.deepEqual(l.clicks.map((c) => c.kind), ["gclid", "fbclid"]);
  assert.equal(l.click_platform, "google");
  assert.deepEqual(l.params, { campaignid: "42" }, "only the parameters the settings keep");
  assert.equal(l.linked, "0123456789abcdef0123456789abcdef");
  assert.equal(landing("https://a.example.com/?_vs=nope").linked, null);
  assert.deepEqual(keptParams({ keep_params: "a, b\n# comment\nc d" }), ["a", "b"], "a line is one name");
});

test("a referrer on one of the instance's hosts is internal", () => {
  const hosts = ["shop.example.com", "example.com:8080"];
  assert.deepEqual(referrerOf("https://www.google.com/search?q=x", hosts), {
    host: "www.google.com",
    path: "/search",
    internal: false,
  });
  assert.equal(referrerOf("https://shop.example.com/cart", hosts).internal, true);
  assert.equal(referrerOf("http://EXAMPLE.com:8080/", hosts).internal, true);
  assert.equal(referrerOf("", hosts), null);
  assert.equal(referrerOf("android-app://com.google.android.gm/", hosts), null);
});

test("a session's source: utm first, then a click id, then the referrer, else direct", () => {
  assert.deepEqual(sourceOf({ utm_source: "newsletter", utm_medium: "email", click_platform: "google" }), {
    source: "newsletter",
    medium: "email",
    campaign: null,
    term: null,
    content: null,
    id: null,
    via: "utm",
  });
  const click = (platform) => {
    const s = sourceOf({ click_platform: platform, referrer_host: "www.google.com" });
    return [s.source, s.medium, s.via];
  };
  assert.deepEqual(click("google"), ["google", "cpc", "click"]);
  assert.deepEqual(click("microsoft"), ["bing", "cpc", "click"]);
  assert.deepEqual(click("tiktok"), ["tiktok", "paid", "click"]);
  assert.deepEqual(click("linkedin"), ["linkedin", "paid", "click"]);
  assert.deepEqual(click("meta"), ["facebook", null, "click"], "fbclid is on organic links too");
  const ref = (host) => {
    const s = sourceOf({ referrer_host: host });
    return [s.source, s.medium];
  };
  assert.deepEqual(ref("www.google.co.uk"), ["google", "organic"]);
  assert.deepEqual(ref("duckduckgo.com"), ["duckduckgo", "organic"]);
  assert.deepEqual(ref("l.facebook.com"), ["facebook", "social"]);
  assert.deepEqual(ref("t.co"), ["x", "social"]);
  assert.deepEqual(ref("www.example.org"), ["example.org", "referral"]);
  assert.deepEqual(ref(null), ["(direct)", "(none)"]);
  const first = firstSourceOf({ utm_source: "fb", path: "/lp", params: { ad_id: "7" } }, [{ platform: "meta", kind: "fbclid", click_id: "x" }]);
  assert.equal(first.landing_path, "/lp");
  assert.deepEqual(first.clicks, [{ platform: "meta", kind: "fbclid" }], "the kinds, never the ids");
});

test("sessions: the script's, a linked one, the visitor's last within the timeout, else new", async () => {
  const db = fakeDb();
  const now = Date.parse("2026-12-02T12:00:00Z");
  const timeoutMs = timeoutOf({});
  assert.equal(timeoutMs, 30 * 60000);
  const at = (minutesAgo) => new Date(now - minutesAgo * 60000).toISOString();
  const S1 = "1".repeat(32);
  const S2 = "2".repeat(32);
  await db.vc_pageviews.insert({ page_id: "p-0000001", session: S1, visitor: "v1", identity: "i1", created_at: at(10) });
  await db.vc_pageviews.insert({ page_id: "p-0000002", session: S2, visitor: null, identity: "c1", created_at: at(45) });
  const base = { now, timeoutMs, visitor: null, identity: null };

  assert.deepEqual(await resolveSession(db, { ...base, memory: S1 }), { session: S1, entry: false, via: "memory" });
  // A session nobody saw within the timeout is over, wherever its id comes from.
  assert.equal((await resolveSession(db, { ...base, memory: S2 })).via, "new");
  assert.deepEqual(await resolveSession(db, { ...base, linked: S1 }), { session: S1, entry: false, via: "link" });
  assert.equal((await resolveSession(db, { ...base, memory: "../etc" })).via, "new");
  assert.deepEqual(await resolveSession(db, { ...base, visitor: "v1", identity: "i1" }), {
    session: S1,
    entry: false,
    via: "visitor",
  });
  const fresh = await resolveSession(db, { ...base, visitor: "v2", identity: "i2" });
  assert.equal(fresh.entry, true);
  assert.match(fresh.session, /^[0-9a-f]{32}$/);
  // Cookieless: by the day's hash, and just after midnight by yesterday's too.
  await db.vc_pageviews.insert({ page_id: "p-0000003", session: S2, visitor: null, identity: "c1", created_at: at(5) });
  assert.equal((await resolveSession(db, { ...base, identity: "c1" })).via, "identity");
  assert.deepEqual(await resolveSession(db, { ...base, identity: "c2", yesterday: "c1" }), {
    session: S2,
    entry: false,
    via: "yesterday",
  });
  assert.equal(dayJustTurned(Date.parse("2026-12-02T00:10:00Z"), timeoutMs), true);
  assert.equal(dayJustTurned(Date.parse("2026-12-02T00:40:00Z"), timeoutMs), false);
  assert.equal(timeoutOf({ session_minutes: 5 }), 5 * 60000);
});
