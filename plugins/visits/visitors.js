// **The server asks, the server tells** (TODO-web-analytics WA9.1, WA9.3, WA9.4): the module's
// `visitors` export.
//
// A page that runs an A/B test is made on the server, before any beacon. So the server asks here
// whether its visitor may be counted and identified (`check`), and tells here what the page says
// the visitor did (`event`: Astro's `goal()` and `<Goal>`). Both follow the rules the beacons
// follow: regions, the consent cookie, Global Privacy Control, crawlers, excluded paths and
// addresses. An application without the page script `v` is none of this module's business.

"use strict";

const { PAGE_SCRIPT, storeEvent } = require("./collect.js");
const { CONSENT_COOKIE, parseConsent, permissions } = require("./consent.js");
const { excluded } = require("./exclusions.js");
const { cookielessIdentity } = require("./identity.js");
const { visitorRegime } = require("./regions.js");
const { timeoutOf } = require("./sessions.js");

/** The answer for somebody who is not counted. */
const NO = Object.freeze({ count: false, identify: false });

/** The visitor's last page view, or null. */
async function lastPageview(db, where) {
  return db.vc_pageviews.where(where).orderBy("created_at", "desc").first();
}

/**
 * The visitor's situation: `{ where, allowed }`, or null for a request that is not counted.
 *
 * The browser's time zone comes with a beacon, so on a visitor's first page only the server knows
 * where they are; if it does not, they are a visitor nobody can locate (`unknown_region`). After
 * that, their last page view says where they were.
 */
async function situation(req, ctx) {
  const settings = ctx.configuration || {};
  const headers = req.headers || {};
  if (req.crawler || !String(headers["user-agent"] || "").trim()) return null;
  if (excluded(settings, { path: req.path, ip: req.ip })) return null;
  let place = { country: req.country, region: req.region };
  if (!place.country && !place.region && req.visitor) {
    const last = await lastPageview(ctx.db, { visitor: req.visitor });
    if (last) place = { country: last.country, region: last.region };
  }
  const where = visitorRegime(settings, place);
  const consent = parseConsent((req.cookies || {})[CONSENT_COOKIE]);
  const allowed = permissions({ regime: where.regime, consent, headers, configuration: settings });
  return { where, allowed };
}

/** Whether the request is for an application that has switched the page script on. */
const ours = (req) => Boolean(req.app && (req.app.scripts || []).includes(PAGE_SCRIPT));

/** May this visitor be counted, and identified? Null for an application that counts nobody. */
async function check(req, ctx) {
  if (!ours(req)) return null;
  const found = await situation(req, ctx);
  if (!found) return NO;
  return { count: found.allowed.count !== "none", identify: found.allowed.identify };
}

/** What a page announced: recorded as `track()` is, on the visitor's last page view in the
 * application if their session still lasts. `now` is for tests. */
async function event(req, ctx, now = Date.now()) {
  if (!ours(req)) return;
  const found = await situation(req, ctx);
  if (!found || found.allowed.count === "none") return;
  const settings = ctx.configuration || {};
  const { where, allowed } = found;
  const visitor = allowed.identify ? req.visitor : null;
  const since = new Date(now - timeoutOf(settings)).toISOString();
  let on = null;
  if (visitor) {
    on = await lastPageview(ctx.db, { site: req.app.name, visitor, created_at: { gte: since } });
  } else if (!allowed.identify && settings.fingerprinting !== "extended") {
    // `extended` also hashes what only the browser's script knows.
    const identity = await cookielessIdentity(ctx.db, { ip: req.ip, headers: req.headers }, "basic", now);
    on = await lastPageview(ctx.db, { site: req.app.name, identity, created_at: { gte: since } });
  }
  const { name, props, browser } = req.event || {};
  const said = props && typeof props === "object" && !Array.isArray(props) ? props : {};
  await storeEvent(
    req,
    ctx,
    {
      site: req.app.name,
      visitor,
      session: on ? on.session : null,
      page_id: on ? on.page_id : null,
      path: req.path,
      regime: (on && on.regime) || where.regime,
    },
    { name, props: said, value: said.value, currency: said.currency, via: browser ? "browser" : "server" },
    now,
  );
}

module.exports = { check, event };
