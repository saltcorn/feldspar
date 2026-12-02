// The plain fields reports read (TODO-web-analytics WA6).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { conversionFields, fill, matchedFields, pageviewFields, platformOf } = require("../reporting.js");
const { recordConversion } = require("../conversions.js");

const NOW = Date.parse("2026-12-02T23:30:00Z");
const ago = (minutes) => new Date(NOW - minutes * 60000).toISOString();
const ALLOWED = { regime: "none", analytics: true, advertising: true };

test("a source is an ad platform only when the medium was paid for", () => {
  assert.equal(platformOf("facebook", "paid"), "meta");
  assert.equal(platformOf("Google", "CPC"), "google");
  assert.equal(platformOf("google", "organic"), null);
  assert.equal(platformOf("newsletter", "cpc"), null);
});

test("a page view: its day, source and ad ids", () => {
  const google = pageviewFields({
    created_at: "2026-12-02T23:59:59Z",
    utm_source: "google",
    utm_medium: "cpc",
    utm_campaign: "spring",
    utm_id: "111",
    utm_term: "running shoes",
    utm_content: "1234567",
    params: { adgroupid: "222" },
    click_platform: "google",
    entry: true,
  });
  assert.deepEqual(google, {
    day: "2026-12-02",
    platform: "google",
    source: "google",
    medium: "cpc",
    campaign: "spring",
    campaign_id: "111",
    adgroup_id: "222",
    ad_id: "1234567",
  });
  // A keyword in utm_term is not an ad group.
  assert.equal(pageviewFields({ created_at: NOW, utm_source: "google", utm_medium: "cpc", utm_term: "shoes" }).adgroup_id, null);
  assert.equal(pageviewFields({ created_at: NOW, entry: true }).source, "(direct)");
  // A page within a visit does not say where the visit came from.
  assert.equal(pageviewFields({ created_at: NOW, entry: false }).source, null);
});

test("a conversion: its last click's campaign, its first source, and the application landed on", async () => {
  const db = fakeDb();
  const view = (fields) => db.vc_pageviews.insert({ visitor: "visitor-1", session: "s1", site: "Blog", path: "/", ...fields });
  await view({ page_id: "a", entry: true, created_at: ago(60), utm_source: "facebook", utm_medium: "paid", utm_campaign: "autumn", utm_id: "900", click_platform: "meta" });
  await view({ page_id: "b", entry: true, session: "s2", created_at: ago(30), utm_source: "google", utm_medium: "cpc", utm_campaign: "spring", utm_id: "111", click_platform: "google" });
  await view({ page_id: "c", session: "s2", site: "Shop", created_at: ago(5) });
  await db.vc_visitors.insert({ visitor: "visitor-1", first_source: { source: "facebook", medium: "paid", campaign: "autumn", utm: { utm_id: "900" }, clicks: [{ platform: "meta" }] } });
  for (const [platform, kind, minutes] of [["meta", "fbclid", 60], ["google", "gclid", 30]]) {
    await db.vc_clicks.insert({ visitor: "visitor-1", platform, kind, click_id: kind, created_at: ago(minutes) });
  }
  await recordConversion(db, {}, { name: "purchase", value: 10, visitor: "visitor-1", consent: ALLOWED, now: NOW });
  const [row] = db.data.vc_conversions;
  assert.equal(row.day, "2026-12-02");
  assert.deepEqual([row.last_platform, row.last_campaign, row.last_campaign_id], ["google", "spring", "111"]);
  assert.deepEqual([row.first_platform, row.first_campaign, row.first_campaign_id], ["meta", "autumn", "900"]);
  assert.deepEqual([row.landing_site, row.site], ["Blog", "Shop"]);
  assert.deepEqual([row.attribution, row.regime], ["ad_click", "none"]);
});

test("a click kept on accepting, whose page view was stored without the visitor", async () => {
  const db = fakeDb();
  const first = { source: "google", medium: "cpc", campaign: "spring", utm: { utm_id: "111" }, clicks: [{ platform: "google" }] };
  const fields = await conversionFields(db, {
    visitor: "visitor-1",
    created_at: NOW,
    source: { clicks: { google: { kind: "gclid", click_id: "x", at: ago(5) } }, session: null, first },
    consent: ALLOWED,
  });
  assert.deepEqual([fields.last_platform, fields.last_campaign, fields.last_campaign_id], ["google", "spring", "111"]);
});

test("why a conversion is not tied to an ad", async () => {
  const db = fakeDb();
  const of = async (fields) => (await conversionFields(db, { created_at: NOW, source: {}, consent: ALLOWED, ...fields })).attribution;
  assert.equal(await of({ visitor: "visitor-1" }), "other");
  assert.equal(await of({ session: "s1", consent: { regime: "opt_in", advertising: false } }), "no_consent");
  assert.equal(await of({}), "no_visitor");
});

test("what a delivery was matched with; nothing for what the platform does not take", () => {
  assert.deepEqual(matchedFields({ matched: ["fbc", "em"] }), { with_click: 1, with_browser_id: 0, with_address: 0, with_email: 1, with_phone: 0 });
  assert.deepEqual(matchedFields({ matched: ["click", "phone"] }), { with_click: 1, with_browser_id: null, with_address: null, with_email: 0, with_phone: 1 });
  assert.deepEqual(matchedFields(null), {});
});

test("rows from before the fields are filled in, once, and funnel events are left alone", async () => {
  const db = fakeDb();
  for (let i = 0; i < 450; i++) {
    await db.vc_pageviews.insert({ page_id: `p${i}`, created_at: ago(i), entry: true, utm_source: "google", utm_medium: "cpc", utm_id: "7" });
  }
  await db.vc_events.insert({ name: "e", created_at: ago(1) });
  await db.vc_consents.insert({ analytics: true, created_at: ago(1) });
  const conversion = await db.vc_conversions.insert({ name: "lead", source: JSON.stringify({ clicks: {} }), consent: ALLOWED, created_at: ago(1) });
  await db.vc_conversions.insert({ kind: "page", name: "/x", created_at: ago(1) });
  await db.vc_deliveries.insert({ conversion: conversion.id, destination: 1, kind: "conversion", status: "sent", attempts: 1, response: { matched: ["fbc"] }, created_at: ago(1) });
  assert.deepEqual(await fill(db), { vc_pageviews: 450, vc_events: 1, vc_consents: 1, vc_conversions: 1, vc_deliveries: 1 });
  assert.ok(db.data.vc_pageviews.every((r) => r.day && r.campaign_id === "7" && r.platform === "google"));
  assert.equal(db.data.vc_conversions[0].attribution, "no_visitor");
  assert.equal(db.data.vc_deliveries[0].with_click, 1);
  assert.deepEqual(await fill(db), { vc_pageviews: 0, vc_events: 0, vc_consents: 0, vc_conversions: 0, vc_deliveries: 0 });
  // Stopped at once, it writes nothing.
  db.data.vc_pageviews[0].day = null;
  assert.equal((await fill(db, () => true)).vc_pageviews, 0);
});
