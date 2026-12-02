// **The service** `retention` (TODO-web-analytics WA2.9): what the module does in the background,
// once an hour and when it starts.
//
// - **Salts**: today's and tomorrow's are made ahead of need, so the first beacons after midnight
//   UTC do not race to make one; those older than two days are deleted, which is what makes a
//   cookieless identity impossible to link to a later one. The permanent key (day `key`) is never
//   deleted: `"key" < "2026-…"` is false, so no cut-off date matches it.
// - **Retention**, by `created_at`: page views and events after `retention_days` (400); click ids
//   after `click_days` (90, Google's longest click window); consent records after the consent
//   period and a year more (what a regulator may ask to see); a visitor's last address and user
//   agent (WA3.2) after the click period without a visit; funnel events (WA4.4) after 30 days.
//
// Deletes go in batches of `BATCH` rows, oldest first, so a first run on a large table neither
// holds a long transaction nor goes over the row cap of one call; a sweep stops after
// `MAX_BATCHES` per table and the next hour carries on.

"use strict";

const { DEFAULT_CONSENT_DAYS } = require("./consent.js");
const { CLICK_RETENTION_DAYS } = require("./clicks.js");
const { dayOf, secretFor } = require("./identity.js");
const { fill } = require("./reporting.js");

/** Rows deleted per call. */
const BATCH = 500;

/** Batches per table per sweep. */
const MAX_BATCHES = 100;

/** How often the service sweeps. */
const INTERVAL_MS = 3600 * 1000;

/** How long page views and events are kept by default, in days. */
const DEFAULT_RETENTION_DAYS = 400;

/** How long funnel events (WA4.4) are kept, in days. */
const FUNNEL_DAYS = 30;

const DAY_MS = 86400 * 1000;

/** A whole number of days a setting gives, within bounds, else the default. */
function days(value, fallback, min, max) {
  const n = Number(value);
  return Number.isInteger(n) && n >= min && n <= max ? n : fallback;
}

/** The periods the settings say, in days. */
function periodsOf(configuration) {
  const c = configuration || {};
  const consent = days(c.consent_days, DEFAULT_CONSENT_DAYS, 1, 395);
  return {
    pageviews: days(c.retention_days, DEFAULT_RETENTION_DAYS, 1, 3650),
    clicks: days(c.click_days, CLICK_RETENTION_DAYS, 1, CLICK_RETENTION_DAYS),
    consents: consent + 365,
  };
}

/** Delete the rows of `table` matching `where`, in batches: how many were deleted. */
async function deleteInBatches(table, where) {
  let total = 0;
  for (let i = 0; i < MAX_BATCHES; i++) {
    const { deleted } = await table.where(where).orderBy("id").limit(BATCH).delete();
    total += deleted || 0;
    if (!deleted || deleted < BATCH) break;
  }
  return total;
}

/** Clear `fields` on the rows of `table` matching `where` (which must stop matching a row once it
 * is cleared), in batches: how many were cleared. */
async function clearInBatches(table, where, fields) {
  const cleared = Object.fromEntries(fields.map((f) => [f, null]));
  let total = 0;
  for (let i = 0; i < MAX_BATCHES; i++) {
    const ids = (await table.where(where).orderBy("id").limit(BATCH).rows()).map((r) => r.id);
    if (!ids.length) break;
    await table.where({ id: { in: ids } }).update(cleared);
    total += ids.length;
    if (ids.length < BATCH) break;
  }
  return total;
}

/** Funnel events (WA4.4) past their time, in batches, each after its deliveries. They were sent or
 * given up within Meta's 7 days; 30 covers the 28 the destination's health is about. */
async function deleteFunnel(db, now) {
  const where = { kind: { in: ["page", "event"] }, created_at: { lt: new Date(now - FUNNEL_DAYS * DAY_MS).toISOString() } };
  let total = 0;
  for (let i = 0; i < MAX_BATCHES; i++) {
    const ids = (await db.vc_conversions.where(where).orderBy("id").limit(BATCH).rows()).map((r) => r.id);
    if (!ids.length) break;
    // A batch of events may have more deliveries than one call may delete.
    await deleteInBatches(db.vc_deliveries, { conversion: { in: ids } });
    await db.vc_conversions.where({ id: { in: ids } }).delete();
    total += ids.length;
    if (ids.length < BATCH) break;
  }
  return { vc_conversions: total };
}

/** One sweep at `now` (ms): answers what it deleted, by table, and how many visitors' kept
 * addresses it cleared (`vc_visitors`): an address is kept for a conversion attributed to a
 * click, so no longer than a click id is. */
async function sweep(db, configuration, now = Date.now()) {
  await secretFor(db, dayOf(now));
  await secretFor(db, dayOf(now + DAY_MS));
  const periods = periodsOf(configuration);
  const before = (n) => ({ created_at: { lt: new Date(now - n * DAY_MS).toISOString() } });
  return {
    vc_salts: await deleteInBatches(db.vc_salts, { day: { lt: dayOf(now - 2 * DAY_MS) } }),
    vc_pageviews: await deleteInBatches(db.vc_pageviews, before(periods.pageviews)),
    vc_events: await deleteInBatches(db.vc_events, before(periods.pageviews)),
    vc_clicks: await deleteInBatches(db.vc_clicks, before(periods.clicks)),
    vc_consents: await deleteInBatches(db.vc_consents, before(periods.consents)),
    ...(await deleteFunnel(db, now)),
    vc_visitors: await clearInBatches(
      db.vc_visitors,
      { last_seen: { lt: new Date(now - periods.clicks * DAY_MS).toISOString() }, last_ip: { is_null: false } },
      ["last_ip", "last_user_agent", "last_url"],
    ),
  };
}

/** The service's `start`: a sweep now and every hour, until it is stopped. */
async function start(ctx) {
  let timer = null;
  let stopped = false;
  const run = async () => {
    timer = null;
    try {
      const deleted = await sweep(ctx.db, ctx.configuration);
      const total = Object.values(deleted).reduce((a, b) => a + b, 0);
      if (total) ctx.log(`visits: retention deleted ${JSON.stringify(deleted)}`);
    } catch (e) {
      ctx.log.error(`visits: retention: ${(e && e.stack) || e}`);
    }
    if (!stopped) timer = setTimeout(run, INTERVAL_MS);
  };
  await run();
  // Rows from before the fields reports read: in the background, since there may be many.
  fill(ctx.db, () => stopped).then(
    (filled) => {
      if (Object.values(filled).some((n) => n)) ctx.log(`visits: filled in the report fields of ${JSON.stringify(filled)}`);
    },
    (e) => ctx.log.error(`visits: filling in the report fields: ${(e && e.stack) || e}`),
  );
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

/** The settings form's fields for retention (WA2.9, WA2.11). */
const RETENTION_FIELDS = [
  {
    name: "retention_days",
    label: "Keep page views and events for (days)",
    type: "Integer",
    required: true,
    default: DEFAULT_RETENTION_DAYS,
    attributes: { min: 1, max: 3650 },
  },
  {
    name: "click_days",
    label: "Keep ad click ids for (days)",
    type: "Integer",
    required: true,
    default: CLICK_RETENTION_DAYS,
    attributes: { min: 1, max: CLICK_RETENTION_DAYS },
    sublabel: "A conversion is attributed only to a click still kept; Google's longest window is 90 days",
  },
];

module.exports = { BATCH, DEFAULT_RETENTION_DAYS, periodsOf, sweep, start, RETENTION_FIELDS };
