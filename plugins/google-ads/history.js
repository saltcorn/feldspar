// **Google's change history** (TODO-google-ads GA4.3): the changes `change_event` lists for an
// account, kept in `ga_changes` when this module did not make them — in the Google Ads web
// interface, by Google's auto-applied recommendations, by a script, a rule or another tool — with
// who made them as Google says.
//
// Google keeps 30 days of it and leaves out Google Ads Editor's changes; a change takes up to three
// minutes to appear, so each read starts a little before the last one ended, and an event already
// kept is not kept twice. A query gives at most 10,000 events, oldest first: when it is full, the
// next read goes on from the last one.
//
// A change made with the connection's own service account through the API is the module's own (its
// writes have their own record), and is not kept here.

"use strict";

const gaql = require("./gaql.js");
const gads = require("./gads.js");
const { chunks } = require("./mirror.js");

const MINUTE_MS = 60 * 1000;
const DAY_MS = 24 * 60 * MINUTE_MS;
const LIMIT = 10000;
/** How far back a first read goes: Google keeps 30 days, and the window must fall within them. */
const REACH_MS = 29 * DAY_MS;
const OVERLAP_MS = 10 * MINUTE_MS;
const ROWS = 1000;

const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));

const historyQuery = (from, to) =>
  gaql.query({
    select: gaql.fieldsOf("change_event"),
    from: "change_event",
    where: [`change_event.change_date_time >= ${gaql.quote(from)}`, `change_event.change_date_time <= ${gaql.quote(to)}`],
    orderBy: "change_event.change_date_time",
    limit: LIMIT,
  });

/** The window of the next read, on the account's clock: from the last read (less the overlap), at most 29 days back. */
function windowOf(acct, now) {
  const to = gaql.nowIn(acct.time_zone, now);
  const floor = gaql.shiftWall(to, -REACH_MS);
  const from = acct.history_to ? gaql.shiftWall(acct.history_to, -OVERLAP_MS) : floor;
  return { from: from < floor ? floor : from, to };
}

/** Whether an event is the module's own: the connection's service account, through the API. */
const own = (e, conn) => e.client_type === "GOOGLE_ADS_API" && !!conn.google_user && e.user_email === conn.google_user;

/**
 * Read the account's change history since the last read and keep what this module did not make.
 * Writes how far it read to the account's row. Answers `{ read, new, own, more }`, `more` when
 * Google gave as many as it gives and there is more to read.
 */
async function readHistory(db, cfg, acct, conn, now = Date.now()) {
  const { from, to } = windowOf(acct, now);
  const rows = await gads.searchStream(acct.customer_id, historyQuery(from, to), cfg, { login: acct.login_customer_id || null });
  const events = rows.map((r) => r.change_event || {}).filter((e) => e.resource_name);
  const have = new Set();
  for (const part of chunks(events.map((e) => e.resource_name))) {
    for (const row of await db.ga_changes.where({ event: { in: part } }).limit(ROWS).rows()) have.add(row.event);
  }
  const counts = { read: events.length, new: 0, own: 0, more: rows.length >= LIMIT };
  for (const e of events) {
    if (own(e, conn)) {
      counts.own += 1;
      continue;
    }
    if (have.has(e.resource_name)) continue;
    have.add(e.resource_name);
    await db.ga_changes.insert({
      account: acct.id,
      customer_id: acct.customer_id,
      origin: "outside",
      object: str(e.change_resource_name),
      resource_type: str(e.change_resource_type),
      operation: str(e.resource_change_operation),
      who: str(e.user_email),
      client_type: str(e.client_type),
      changed_fields: str(e.changed_fields),
      before: e.old_resource || null,
      after: e.new_resource || null,
      campaign_resource: str(e.campaign),
      ad_group_resource: str(e.ad_group),
      event: e.resource_name,
      changed_at: gaql.utcOf(e.change_date_time, acct.time_zone),
    });
    counts.new += 1;
  }
  // A full answer goes on from its last event exactly (the overlap is added back, so that a busy ten
  // minutes cannot be read over and over); otherwise from the end of the window.
  const last = events.length ? String(events[events.length - 1].change_date_time).slice(0, 19) : null;
  const history_to = counts.more && last ? gaql.shiftWall(last, OVERLAP_MS) : to;
  await db.ga_accounts.where({ id: acct.id }).update({ history_to });
  acct.history_to = history_to;
  return counts;
}

module.exports = { readHistory, windowOf, historyQuery, own, LIMIT };
