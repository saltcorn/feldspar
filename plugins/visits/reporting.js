// **What reports read** (TODO-web-analytics WA6): plain columns on the module's rows.
//
// A dataset of the Analytics UI cannot look inside a JSON field, nor turn a time into its day. So what
// a report groups by is written as fields of its own, when the row is made:
// - `day`, the UTC day, on page views, events, conversions, consent choices and deliveries;
// - on a page view that says where its visit came from: its source, and the ad's platform, campaign,
//   ad group and ad;
// - on a conversion: the same for its last ad click (`last_*`) and its visitor's first source
//   (`first_*`), the application landed on, and why it is or is not tied to an ad (`attribution`);
// - on a delivery that was sent: what it could be matched with (`with_*`).
//
// Rows from before these fields are filled in by `fill`, which the retention service runs.

"use strict";

const { dayOf: dayOfMs } = require("./identity.js");
const { sourceOf } = require("./sources.js");

/** Rows read per call by `fill`. */
const FILL_BATCH = 200;

/** The UTC day of a time: `2026-12-02`. */
const dayOf = (time) => dayOfMs(new Date(time).getTime());

/** The ad platform each `utm_source` is. */
const PLATFORM_OF = {
  google: "google",
  adwords: "google",
  facebook: "meta",
  fb: "meta",
  instagram: "meta",
  ig: "meta",
  meta: "meta",
  bing: "microsoft",
  microsoft: "microsoft",
  tiktok: "tiktok",
  linkedin: "linkedin",
};

/** A medium that was paid for. */
const PAID = /^(cpc|ppc|cpm|cpv|cpa|display|retargeting|paid.*)$/i;

/** The ad platform of a source and a medium, if it was paid for, or null. */
function platformOf(source, medium) {
  if (!PAID.test(String(medium || "").trim())) return null;
  return PLATFORM_OF[String(source || "").trim().toLowerCase()] || null;
}

/** A JSON field's value, parsed when it is text. */
function object(value) {
  if (typeof value !== "string") return value || {};
  try {
    return JSON.parse(value) || {};
  } catch (_) {
    return {};
  }
}

/** The first of `values` that says something, as text. */
function firstOf(...values) {
  for (const v of values) if (v !== undefined && v !== null && String(v).trim() !== "") return String(v).trim();
  return null;
}

/** An ad platform's id, as the recommended URLs put one in utm_term and utm_content; a search
 * keyword or an ad's name is not one. */
const idOnly = (value) => (/^\d{5,}$/.test(String(value || "").trim()) ? String(value).trim() : null);

/** The ad's ids, from the platforms' own URL parameters, else from `utm_*` as the tutorial tags them. */
function adIdsOf(utm, params) {
  const p = object(params);
  return {
    campaign_id: firstOf(p.campaignid, p.campaign_id, utm.utm_id),
    adgroup_id: firstOf(p.adgroupid, p.adset_id, idOnly(utm.utm_term)),
    ad_id: firstOf(p.creative, p.ad_id, idOnly(utm.utm_content)),
  };
}

const NOWHERE = { platform: null, source: null, medium: null, campaign: null, campaign_id: null, adgroup_id: null, ad_id: null };

/** Where a page view says its visit came from. Nothing, for a page within a visit: that is the entry
 * page's to say. */
function originOfPageview(row) {
  const said = sourceOf(row);
  if (said.via === "direct" && !row.entry) return { ...NOWHERE };
  return {
    platform: row.click_platform || platformOf(said.source, said.medium),
    source: said.source || "(not set)",
    medium: said.medium || "(not set)",
    campaign: said.campaign,
    ...adIdsOf(row, row.params),
  };
}

/** The same for a stored source (`firstSourceOf`): a visitor's first, or a session's. */
function originOfSource(stored) {
  if (!stored) return { ...NOWHERE };
  const said = object(stored);
  const clicked = Array.isArray(said.clicks) && said.clicks[0] ? said.clicks[0].platform : null;
  return {
    platform: clicked || platformOf(said.source, said.medium),
    source: said.source || "(not set)",
    medium: said.medium || "(not set)",
    campaign: said.campaign || null,
    ...adIdsOf(object(said.utm), said.params),
  };
}

/** The report fields of a page view. */
const pageviewFields = (row) => ({ day: dayOf(row.created_at), ...originOfPageview(row) });

const prefixed = (prefix, origin) => Object.fromEntries(Object.entries(origin).map(([k, v]) => [`${prefix}_${k}`, v]));

/**
 * The report fields of a conversion. `clicks` is the last ad click of each platform; the latest of
 * them is the last click, and its campaign is that of the page it landed on. With no click to tie it
 * to, the last source is the session's.
 */
async function conversionFields(db, conversion) {
  const stored = object(conversion.source);
  const consent = object(conversion.consent);
  const clicks = Object.entries(object(stored.clicks)).sort((a, b) => Date.parse(b[1].at) - Date.parse(a[1].at));
  const session = originOfSource(stored.session);
  const first = originOfSource(stored.first);
  let last = session;
  let landing = null;
  if (clicks.length) {
    const [platform] = clicks[0];
    landing = conversion.visitor
      ? await db.vc_pageviews
          .where({ visitor: conversion.visitor, click_platform: platform, created_at: { lte: new Date(conversion.created_at).toISOString() } })
          .orderBy("created_at", "desc")
          .first()
      : null;
    if (landing) {
      last = originOfPageview(landing);
    } else {
      // The click was kept when the visitor accepted, after the page view was stored without them.
      const known = [session, first].find((o) => o.platform === platform);
      last = known || { ...NOWHERE, platform, source: platform, medium: "(not set)" };
    }
    // Of one URL with two platforms' click ids, the one this click is.
    last = { ...last, platform };
  }
  if (!landing && conversion.session) {
    landing = await db.vc_pageviews.where({ session: conversion.session }).orderBy("created_at").first();
  }
  const advertising = Boolean(consent.advertising);
  let attribution = "other";
  if (clicks.length) attribution = "ad_click";
  else if (!conversion.visitor && !conversion.session) attribution = "no_visitor";
  else if (!advertising) attribution = "no_consent";
  return {
    day: dayOf(conversion.created_at),
    ...prefixed("last", last),
    ...prefixed("first", first),
    landing_site: landing ? landing.site : null,
    regime: consent.regime || null,
    attribution,
  };
}

/** The report fields of a delivery's `response.matched`: 1 or 0 for each thing it could be matched
 * with, null for what its platform does not take. */
function matchedFields(response) {
  const matched = object(response).matched;
  if (!Array.isArray(matched)) return {};
  const google = matched.includes("click");
  const has = (...keys) => (keys.some((k) => matched.includes(k)) ? 1 : 0);
  return {
    with_click: has("fbc", "click"),
    with_browser_id: google ? null : has("fbp"),
    with_address: google ? null : has("ip_ua"),
    with_email: has("em", "email"),
    with_phone: has("ph", "phone"),
  };
}

/** Fill in the rows of `table` matching `where`, oldest first, until there are none or `stopped`. A row
 * is seen once, whether or not there was anything to write. Answers how many were written. */
async function fillTable(table, where, fieldsOf, stopped) {
  let total = 0;
  let after = null;
  while (!stopped()) {
    const rows = await table.where(after === null ? where : { ...where, id: { gt: after } }).orderBy("id").limit(FILL_BATCH).rows();
    if (!rows.length) break;
    for (const row of rows) {
      if (stopped()) break;
      const fields = await fieldsOf(row);
      if (!Object.keys(fields).length) continue;
      await table.where({ id: row.id }).update(fields);
      total += 1;
    }
    after = rows[rows.length - 1].id;
    if (rows.length < FILL_BATCH) break;
  }
  return total;
}

/** Fill in every row from before the report fields: how many, by table. */
async function fill(db, stopped = () => false) {
  const missing = { day: { is_null: true }, created_at: { is_null: false } };
  const justDay = async (row) => ({ day: dayOf(row.created_at) });
  return {
    vc_pageviews: await fillTable(db.vc_pageviews, missing, async (row) => pageviewFields(row), stopped),
    vc_events: await fillTable(db.vc_events, missing, justDay, stopped),
    vc_consents: await fillTable(db.vc_consents, missing, justDay, stopped),
    vc_conversions: await fillTable(db.vc_conversions, { ...missing, kind: { is_null: true } }, (row) => conversionFields(db, row), stopped),
    vc_deliveries: await fillTable(
      db.vc_deliveries,
      missing,
      async (row) => ({ day: dayOf(row.created_at), ...matchedFields(row.response) }),
      stopped,
    ),
  };
}

module.exports = { dayOf, platformOf, originOfPageview, originOfSource, pageviewFields, conversionFields, matchedFields, fill };
