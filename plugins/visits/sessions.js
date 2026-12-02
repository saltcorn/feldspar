// **Sessions** (TODO-web-analytics WA2.6): which session a page view belongs to.
//
// In order:
// 1. the session the page script holds in memory for the page (the answer to its first beacon);
// 2. the session a cross-domain link carried (`?_vs=`), for a host the visitor cookie does not
//    reach (a custom domain);
// 3. the visitor's last page view, on any application, within the timeout (30 minutes): by visitor
//    id with the cookie, by the day's hash cookieless;
// 4. cookieless only, within the timeout after midnight UTC: the previous day's hash, so a visit
//    that crosses the salt's rotation stays one session;
// 5. else a new session, whose first page view is its `entry`.
//
// 1 and 2 hold only while the session is live: a page view of it within the timeout. A session id
// is 128 random bits, so knowing one is being in it.

"use strict";

const { newId } = require("./identity.js");

/** The session timeout by default, in minutes. */
const DEFAULT_TIMEOUT_MINUTES = 30;

const SESSION = /^[0-9a-f]{32}$/;

/** The timeout the settings say, in milliseconds. */
function timeoutOf(configuration) {
  const minutes = Number(configuration && configuration.session_minutes);
  return (Number.isFinite(minutes) && minutes >= 1 && minutes <= 1440 ? minutes : DEFAULT_TIMEOUT_MINUTES) * 60000;
}

/** Whether `session` had a page view since `since` (ISO). */
async function live(db, session, since) {
  if (typeof session !== "string" || !SESSION.test(session)) return false;
  return Boolean(await db.vc_pageviews.where({ session, created_at: { gte: since } }).first());
}

/** The session of the last page view matching `where` since `since`, or null. */
async function last(db, where, since) {
  const row = await db.vc_pageviews
    .where({ ...where, created_at: { gte: since } })
    .orderBy("created_at", "desc")
    .first();
  return row && row.session ? row.session : null;
}

/**
 * The session of a page view at `now` (ms): `{ session, entry, via }`, `via` being `memory`, `link`,
 * `visitor`, `identity`, `yesterday` or `new`.
 *
 * `memory` is the id the page script holds; `linked` the `_vs` of the landing URL; `visitor` the
 * cookie's id (or null); `identity` the page view's identity; `yesterday` the cookieless identity
 * under the previous day's salt, when the day turned within the timeout.
 */
async function resolveSession(db, { memory, linked, visitor, identity, yesterday, now, timeoutMs }) {
  const since = new Date(now - timeoutMs).toISOString();
  if (await live(db, memory, since)) return { session: memory, entry: false, via: "memory" };
  if (await live(db, linked, since)) return { session: linked, entry: false, via: "link" };
  if (visitor) {
    const session = await last(db, { visitor }, since);
    if (session) return { session, entry: false, via: "visitor" };
  } else if (identity) {
    const session = await last(db, { identity }, since);
    if (session) return { session, entry: false, via: "identity" };
    if (yesterday) {
      const carried = await last(db, { identity: yesterday }, since);
      if (carried) return { session: carried, entry: false, via: "yesterday" };
    }
  }
  return { session: newId(), entry: true, via: "new" };
}

/** Whether the day turned (UTC) within the timeout before `now`. */
function dayJustTurned(now, timeoutMs) {
  const midnight = Date.UTC(new Date(now).getUTCFullYear(), new Date(now).getUTCMonth(), new Date(now).getUTCDate());
  return now - midnight < timeoutMs;
}

module.exports = { DEFAULT_TIMEOUT_MINUTES, timeoutOf, resolveSession, dayJustTurned };
