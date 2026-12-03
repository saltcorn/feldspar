// **The `collect` webhook** (TODO-web-analytics WA2.5): the page script's beacons, at
// `POST /_feldspar/hooks/visits/e` on each application's own host.
//
// The body is JSON sent as `text/plain` (so `sendBeacon` needs no preflight), at most 4 KiB, one
// beacon per request, its `kind` one of:
//
// - `pageview` `{ id, url, referrer, title, session, tz, width }`: a page was shown (on load, or
//   an SPA navigation). `id` is the page view's, made by the script; `session` the one the script
//   holds from an earlier answer on this page; `tz` the browser's time zone (for the region, when
//   the server has none); `url` the page's address, with its campaign parameters and click ids.
// - `leave` `{ id, engaged_ms, scroll }`: the page was hidden; the engaged time so far and the
//   deepest scroll, in percent.
// - `event` `{ page, name, props, value, currency }`: `track(name, props)`, an outbound link or a
//   download, on the page view `page`.
// - `consent` `{ analytics, advertising, method, url, referrer, page, tz }`: the visitor chose
//   (`method`: `banner`, or `api` for a site's own consent manager calling `consent()`). `url` and
//   `referrer` are the landing page's, which the script holds in memory until it may be stored.
//
// Everything that is refused — no application (the admin host), an `Origin` that is not the
// application's, a body over 4 KiB, an application without the page script switched on, a
// crawler, an excluded path or address, a body that is not a beacon — is answered `204` with
// nothing, as an accepted `leave` or `event` is: a refusal tells a caller nothing. A `pageview`
// or `consent` that is accepted is answered `200` with what the script needs to know:
// `{ session, regime, banner, consent, advertising }`.
//
// For each beacon it decides the regime (regions.js), what the regime and the visitor's choice
// allow (consent.js), the identity (identity.js), the session and the source (sessions.js,
// sources.js), and stores only what is allowed.

"use strict";

const { fbc, fbp } = require("./clicks.js");
const { CONSENT_COOKIE, DEFAULT_CONSENT_DAYS, consentValue, parseConsent, permissions } = require("./consent.js");
const { excluded } = require("./exclusions.js");
const { cookieIdentity, cookielessIdentity } = require("./identity.js");
const { visitorRegime } = require("./regions.js");
const { dayJustTurned, resolveSession, timeoutOf } = require("./sessions.js");
const { dayOf, pageviewFields } = require("./reporting.js");
const { deviceOf } = require("./useragent.js");
const { DEFAULT_DOWNLOADS } = require("./pagescript.js");
const { CONVERSION_NAME, consentUnder, isBrowserConversion, recordConversion, recordFunnel } = require("./conversions.js");
const { DEFAULT_PARAMS, cap, firstSourceOf, hostname, keptParams, landingOf, parseUrl, referrerOf } = require("./sources.js");

/** The webhook's name: its URL is `/_feldspar/hooks/visits/e`. */
const WEBHOOK = "e";

/** The page script an application switches on (WA2.8); a beacon from one that has not is refused. */
const PAGE_SCRIPT = "v";

/** The largest beacon, in bytes. */
const MAX_BODY = 4096;

/** The longest engaged time a `leave` may say: six hours. */
const MAX_ENGAGED_MS = 6 * 3600 * 1000;

/** The answer to anything refused, and to a beacon that needs no answer. */
const NOTHING = Object.freeze({ status: 204 });

/** A page view id, as the page script makes them. */
const PAGE_ID = /^[A-Za-z0-9_-]{8,64}$/;

/** An event's name: what `track()` was called with. */
const EVENT_NAME = /^[\p{L}\p{N}_ .:/-]{1,64}$/u;

/** Whether `origin` is the application's own. */
function sameOrigin(origin, appUrl) {
  const a = parseUrl(origin);
  const b = parseUrl(appUrl);
  return Boolean(a && b && hostname(a.host) === hostname(b.host) && a.port === b.port);
}

/** The regime, the choice and what they allow, for this request. `choice` replaces the cookie's. */
function situation(req, body, configuration, choice) {
  const where = visitorRegime(configuration, { country: req.country, region: req.region, timeZone: body.tz });
  const consent = choice === undefined ? parseConsent((req.cookies || {})[CONSENT_COOKIE]) : choice;
  const allowed = permissions({ regime: where.regime, consent, headers: req.headers, configuration });
  return { where, consent, allowed };
}

/** The answer to an accepted `pageview` or `consent`: JSON the script reads, never cached, with
 * what to do with the visitor cookie and the consent cookie. */
function reply(allowed, payload, cookies, req) {
  // The instance's other hosts, for the script to carry the session to by `_vs` (WA2.8): only for
  // a visitor who may be identified, since joining two hosts' visits is identifying them.
  if (allowed.identify && req && req.app) {
    const own = parseUrl(req.app.url);
    const mine = own ? hostname(own.host) : null;
    payload.hosts = [...new Set((req.hosts || []).map(hostname))].filter((h) => h && h !== mine);
  }
  const answer = { status: 200, headers: { "cache-control": "no-store" }, body: payload };
  if (allowed.identify) answer.visitor = "keep";
  if (cookies && Object.keys(cookies).length) answer.cookies = cookies;
  return answer;
}

/** The visitor id a beacon is counted under when the cookie is allowed: the request's, or the one
 * a `keep` answer sets. */
const visitorOf = (req) => req.visitor || req.newVisitor || null;

/** Insert `row`, or answer the existing one a unique key already holds. */
async function insertOnce(table, key, row) {
  const existing = await table.where(key).first();
  if (existing) return { row: existing, inserted: false };
  try {
    return { row: await table.insert(row), inserted: true };
  } catch (e) {
    const raced = await table.where(key).first();
    if (raced) return { row: raced, inserted: false };
    throw e;
  }
}

/** The visitor's row: made with their first source the first time they are seen, `last_seen`
 * moved on afterwards; `fbp` made once advertising is allowed. With advertising allowed it also
 * keeps the request's address and user agent and the page's address, for a conversion the server records later with
 * no request of its own (WA3.2); without, it keeps neither. */
async function touchVisitor(db, visitor, { now, firstSource, advertising, req, pageUrl }) {
  const at = new Date(now).toISOString();
  const ip = advertising && req && req.ip ? String(req.ip) : null;
  const userAgent = advertising && req ? cap((req.headers || {})["user-agent"], 512) : null;
  const url = advertising && pageUrl ? pageUrl : null;
  const { row, inserted } = await insertOnce(
    db.vc_visitors,
    { visitor },
    {
      visitor,
      first_seen: at,
      last_seen: at,
      first_source: firstSource,
      fbp: advertising ? fbp(now) : null,
      last_ip: ip,
      last_user_agent: userAgent,
      last_url: url,
    },
  );
  if (inserted) return row;
  const changes = { last_seen: at };
  if (!row.first_source && firstSource) changes.first_source = firstSource;
  if (advertising && !row.fbp) changes.fbp = fbp(now);
  if (ip !== row.last_ip) changes.last_ip = ip;
  if (userAgent !== row.last_user_agent) changes.last_user_agent = userAgent;
  if (url !== row.last_url) changes.last_url = url;
  await db.vc_visitors.where({ id: row.id }).update(changes);
  return { ...row, ...changes };
}

/** The ad click ids of a landing page, kept for the visitor (advertising allowed only). */
async function storeClicks(db, visitor, landing, now) {
  for (const click of landing.clicks) {
    await insertOnce(
      db.vc_clicks,
      { visitor, kind: click.kind, click_id: click.click_id },
      {
        visitor,
        platform: click.platform,
        kind: click.kind,
        click_id: click.click_id,
        fbc: click.kind === "fbclid" ? fbc(click.click_id, now) : null,
        landing_path: landing.path,
        created_at: new Date(now).toISOString(),
      },
    );
  }
}

/** The landing page's URL, which must be on the application's host. */
function pageOf(body, app) {
  const url = parseUrl(body.url);
  const own = parseUrl(app.url);
  if (!url || !own || hostname(url.host) !== hostname(own.host) || !/^https?:$/.test(url.protocol)) return null;
  return url;
}

/** A page's address as it is kept for a conversion, and sent to a platform: no parameters, which
 * may hold anything. */
const addressOf = (url, path) => (url ? cap(`${url.origin}${path}`, 2048) : null);

/** A `consent` row's region: the region, or else the country, the regime was decided by. */
const regionOf = (where) => where.region || where.country || null;

/** `pageview`. */
async function pageview(req, ctx, body, now) {
  const db = ctx.db;
  const settings = ctx.configuration || {};
  const app = req.app;
  const id = typeof body.id === "string" && PAGE_ID.test(body.id) ? body.id : null;
  const url = pageOf(body, app);
  if (!id || !url) return NOTHING;
  if (excluded(settings, { path: url.pathname, ip: req.ip })) return NOTHING;
  let { where, consent, allowed } = situation(req, body, settings);
  const cookies = {};
  // Global Privacy Control in an opt_out region is an opt-out of advertising: kept as a choice,
  // recorded once, so the record says when and how the visitor opted out.
  if (allowed.gpc && !(consent && consent.advertising === false)) {
    const choice = { analytics: consent ? consent.analytics : allowed.identify, advertising: false };
    await db.vc_consents.insert({
      visitor: choice.analytics ? visitorOf(req) : req.visitor || null,
      analytics: choice.analytics,
      advertising: false,
      regime: where.regime,
      region: regionOf(where),
      method: "gpc",
      created_at: new Date(now).toISOString(),
      day: dayOf(now),
    });
    cookies[CONSENT_COOKIE] = { value: consentValue(choice), max_age: consentSeconds(settings) };
    ({ where, consent, allowed } = situation(req, body, settings, choice));
  }
  const payload = { session: null, regime: where.regime, banner: allowed.banner, consent, advertising: allowed.advertising };
  if (allowed.count === "none") return reply(allowed, payload, cookies, req);

  const visitor = allowed.identify ? visitorOf(req) : null;
  const fingerprinting = settings.fingerprinting === "extended" ? "extended" : "basic";
  const traits = { ip: req.ip, headers: req.headers, tz: body.tz, width: body.width };
  const identity = visitor ? await cookieIdentity(db, visitor) : await cookielessIdentity(db, traits, fingerprinting, now);
  const timeoutMs = timeoutOf(settings);
  const yesterday =
    !visitor && dayJustTurned(now, timeoutMs) ? await cookielessIdentity(db, traits, fingerprinting, now - 86400000) : null;
  const landing = landingOf(url, keptParams(settings));
  const referrer = referrerOf(body.referrer, req.hosts || []);
  const external = referrer && !referrer.internal ? referrer : null;
  const session = await resolveSession(db, {
    memory: body.session,
    linked: landing.linked,
    visitor,
    identity,
    yesterday,
    now,
    timeoutMs,
  });
  const width = Number(body.width);
  const row = {
    site: app.name,
    visitor,
    identity,
    session: session.session,
    page_id: id,
    path: landing.path,
    title: cap(body.title, 300),
    referrer_host: external ? external.host : null,
    referrer_path: external ? external.path : null,
    ...landing.utm,
    params: landing.params,
    click_platform: landing.click_platform,
    country: where.country || null,
    region: where.region || null,
    regime: where.regime,
    ...deviceOf(req.headers),
    screen_width: Number.isInteger(width) && width > 0 && width < 100000 ? width : null,
    entry: session.entry,
    created_at: new Date(now).toISOString(),
  };
  Object.assign(row, pageviewFields(row));
  const stored = await insertOnce(db.vc_pageviews, { page_id: id }, row);
  // A page view sent twice is one page view, in the session it was first stored in.
  payload.session = stored.row.session;
  if (!stored.inserted) return reply(allowed, payload, cookies, req);
  if (visitor) {
    await touchVisitor(db, visitor, {
      now,
      firstSource: firstSourceOf(row, landing.clicks),
      advertising: allowed.advertising,
      req,
      pageUrl: addressOf(url, landing.path),
    });
    if (allowed.advertising && landing.clicks.length) await storeClicks(db, visitor, landing, now);
    if (allowed.advertising) {
      await funnel(req, ctx, row, now, { kind: "page", consent: { regime: where.regime, analytics: consent ? consent.analytics : allowed.identify, advertising: true } });
    }
  }
  return reply(allowed, payload, cookies, req);
}

/** How long a choice is kept, in seconds. */
function consentSeconds(settings) {
  const days = Number(settings.consent_days);
  return Math.round((Number.isFinite(days) && days >= 1 && days <= 395 ? days : DEFAULT_CONSENT_DAYS) * 86400);
}

/** `consent`. */
async function consentBeacon(req, ctx, body, now) {
  const db = ctx.db;
  const settings = ctx.configuration || {};
  if (typeof body.analytics !== "boolean" || typeof body.advertising !== "boolean") return NOTHING;
  const choice = { analytics: body.analytics, advertising: body.advertising };
  const { where, allowed } = situation(req, body, settings, choice);
  const visitor = allowed.identify ? visitorOf(req) : null;
  await db.vc_consents.insert({
    // Who chose: the visitor id they keep, or the one they had before refusing.
    visitor: visitor || req.visitor || null,
    analytics: choice.analytics,
    advertising: choice.advertising,
    regime: where.regime,
    region: regionOf(where),
    method: body.method === "api" ? "api" : "banner",
    created_at: new Date(now).toISOString(),
    day: dayOf(now),
  });
  // What the landing page carried, held by the script until now: the visitor's first source, and
  // with advertising allowed, the click ids.
  if (visitor) {
    const url = pageOf(body, req.app);
    const landing = url ? landingOf(url, keptParams(settings)) : null;
    const referrer = referrerOf(body.referrer, req.hosts || []);
    const external = referrer && !referrer.internal ? referrer : null;
    const firstSource = landing
      ? firstSourceOf(
          {
            ...landing.utm,
            path: landing.path,
            click_platform: landing.click_platform,
            params: landing.params,
            referrer_host: external ? external.host : null,
            referrer_path: external ? external.path : null,
          },
          landing.clicks,
        )
      : null;
    await touchVisitor(db, visitor, { now, firstSource, advertising: allowed.advertising, req, pageUrl: landing ? addressOf(url, landing.path) : null });
    if (landing && allowed.advertising && landing.clicks.length) await storeClicks(db, visitor, landing, now);
  }
  const answer = reply(
    allowed,
    { session: null, regime: where.regime, banner: allowed.banner, consent: choice, advertising: allowed.advertising },
    { [CONSENT_COOKIE]: { value: consentValue(choice), max_age: consentSeconds(settings) } },
    req,
  );
  // Refusing both forgets the visitor cookie.
  if (!allowed.identify && req.visitor) answer.visitor = "forget";
  return answer;
}

/** The page view a `leave` or an `event` is about: this application's. */
async function pageviewOf(db, app, id) {
  if (typeof id !== "string" || !PAGE_ID.test(id)) return null;
  const row = await db.vc_pageviews.where({ page_id: id }).first();
  return row && row.site === app.name ? row : null;
}

/** `leave`: the engaged time and scroll depth, the largest said so far. */
async function leave(req, ctx, body) {
  const row = await pageviewOf(ctx.db, req.app, body.id);
  if (!row) return NOTHING;
  const engaged = Math.round(Number(body.engaged_ms));
  const scroll = Math.round(Number(body.scroll));
  const changes = {};
  if (Number.isFinite(engaged) && engaged >= 0) {
    const value = Math.min(engaged, MAX_ENGAGED_MS);
    if (value > (row.engaged_ms || 0)) changes.engaged_ms = value;
  }
  if (Number.isFinite(scroll) && scroll >= 0) {
    const value = Math.min(scroll, 100);
    if (value > (row.scroll_pct || 0)) changes.scroll_pct = value;
  }
  if (Object.keys(changes).length) await ctx.db.vc_pageviews.where({ id: row.id }).update(changes);
  return NOTHING;
}

/** `event`: on a stored page view, as its visitor and session. */
async function event(req, ctx, body, now) {
  const row = await pageviewOf(ctx.db, req.app, body.page);
  if (row) await storeEvent(req, ctx, row, { ...body, via: "browser" }, now);
  return NOTHING;
}

/** Store an event that happened on the page view `row` — a beacon's, or what stands for one when
 * the server announced it (WA9.4, `visitors.js`). An event the settings name as a conversion, or
 * that a mapping sends to a platform, is also a conversion (WA3.4), recorded as the server records
 * one, under the regime of its page view and the choice the request carries. `body` is
 * `{ name, props, value, currency, via }`. */
async function storeEvent(req, ctx, row, body, now) {
  const name = typeof body.name === "string" ? body.name.trim() : "";
  if (!EVENT_NAME.test(name)) return;
  let props = null;
  if (body.props && typeof body.props === "object" && !Array.isArray(body.props)) {
    const text = JSON.stringify(body.props);
    if (text.length <= 2048) props = body.props;
  }
  const value = Number(body.value);
  const currency = typeof body.currency === "string" ? body.currency.trim().toUpperCase() : "";
  const stored = await ctx.db.vc_events.insert({
    site: row.site,
    visitor: row.visitor,
    session: row.session,
    pageview: row.page_id,
    name,
    props,
    value: body.value !== undefined && body.value !== null && Number.isFinite(value) ? value : null,
    currency: /^[A-Z]{3}$/.test(currency) ? currency : null,
    path: row.path,
    created_at: new Date(now).toISOString(),
    day: dayOf(now),
  });
  if (CONVERSION_NAME.test(name) && (await isBrowserConversion(ctx.db, ctx.configuration, name))) {
    await eventConversion(req, ctx, row, stored, body.via, now);
  }
  await funnel(req, ctx, row, now, {
    kind: "event",
    name,
    value: stored.value,
    currency: stored.currency,
    consent: consentUnder(
      row.regime || visitorRegime(ctx.configuration || {}, {}).regime,
      parseConsent((req.cookies || {})[CONSENT_COOKIE]),
      req.headers,
      ctx.configuration || {},
    ),
  });
}

/** A page view or an event that a mapping sends to a platform as a funnel event (WA4.4). */
async function funnel(req, ctx, pageviewRow, now, input) {
  try {
    await recordFunnel(ctx.db, ctx.configuration || {}, {
      ...input,
      path: pageviewRow.path,
      visitor: pageviewRow.visitor,
      session: pageviewRow.session,
      site: pageviewRow.site,
      url: addressOf(parseUrl(req.app.url), pageviewRow.path),
      ip: req.ip || null,
      user_agent: cap((req.headers || {})["user-agent"], 512),
      now,
    });
  } catch (e) {
    if (ctx.log && ctx.log.error) ctx.log.error(`visits: a funnel event from ${pageviewRow.site}: ${(e && e.message) || e}`);
  }
}

/** An event recorded as a conversion (WA3.4): `track("purchase", { value, currency,
 * order })`. The order is `order`, `order_ref` or `order_id` of its properties. */
async function eventConversion(req, ctx, pageviewRow, stored, via, now) {
  const settings = ctx.configuration || {};
  const props = stored.props || {};
  const order = [props.order, props.order_ref, props.order_id].find((v) => typeof v === "string" || typeof v === "number");
  const choice = parseConsent((req.cookies || {})[CONSENT_COOKIE]);
  const consent = consentUnder(pageviewRow.regime || visitorRegime(settings, {}).regime, choice, req.headers, settings);
  try {
    await recordConversion(ctx.db, settings, {
      name: stored.name,
      value: stored.value,
      currency: stored.currency,
      order_ref: order,
      email: typeof props.email === "string" ? props.email : undefined,
      phone: typeof props.phone === "string" ? props.phone : undefined,
      // Only a visitor the page view was counted under: one cookieless is nobody's.
      visitor: pageviewRow.visitor,
      session: pageviewRow.session,
      site: pageviewRow.site,
      via,
      consent,
      ip: req.ip || null,
      user_agent: cap((req.headers || {})["user-agent"], 512),
      url: addressOf(parseUrl(req.app.url), pageviewRow.path),
      now,
    });
  } catch (e) {
    // A beacon is answered the same whatever happened; what went wrong is the log's.
    if (ctx.log && ctx.log.error) ctx.log.error(`visits: a conversion from ${pageviewRow.site}: ${(e && e.message) || e}`);
  }
}

/** The webhook's handler. `now` is for tests. */
async function collect(req, ctx, now = Date.now()) {
  const app = req.app;
  if (!app) return NOTHING;
  const headers = req.headers || {};
  if (!sameOrigin(headers.origin, app.url)) return NOTHING;
  if (!req.rawBody || req.rawBody.length > MAX_BODY) return NOTHING;
  if (!(app.scripts || []).includes(PAGE_SCRIPT)) return NOTHING;
  // The server has the one list of crawlers (WA9.3); no user agent at all is not a browser either.
  if (req.crawler || !String(headers["user-agent"] || "").trim()) return NOTHING;
  let body;
  try {
    body = JSON.parse(req.text());
  } catch (_) {
    return NOTHING;
  }
  if (!body || typeof body !== "object" || Array.isArray(body)) return NOTHING;
  const settings = ctx.configuration || {};
  // A choice is the visitor's whatever address they chose from; counting is not.
  if (body.kind !== "consent" && excluded(settings, { ip: req.ip })) return NOTHING;
  switch (body.kind) {
    case "pageview":
      return pageview(req, ctx, body, now);
    case "leave":
      return leave(req, ctx, body);
    case "event":
      return event(req, ctx, body, now);
    case "consent":
      return consentBeacon(req, ctx, body, now);
    default:
      return NOTHING;
  }
}

/** The settings form's fields for collection (WA2.5, WA2.6, WA2.11). */
const COLLECTION_FIELDS = [
  {
    name: "session_minutes",
    label: "Session timeout (minutes)",
    type: "Integer",
    required: true,
    default: 30,
    attributes: { min: 1, max: 1440 },
  },
  {
    name: "fingerprinting",
    label: "Cookieless counting",
    type: "String",
    required: true,
    default: "basic",
    attributes: { options: ["basic", "extended"] },
    sublabel:
      "basic: the address and the browser; extended: also its languages, time zone and screen " +
      "width, which tells apart more visitors behind one address. Only for visitors not identified by the cookie",
  },
  {
    name: "keep_params",
    label: "URL parameters to keep",
    type: "String",
    fieldview: "textarea",
    default: DEFAULT_PARAMS,
    sublabel: "Beyond utm_* and the click ids: one per line, such as the ValueTrack parameters of a Google ad's URL",
  },
  {
    name: "exclude_paths",
    label: "Paths not counted",
    type: "String",
    fieldview: "textarea",
    sublabel: "One per line, * matching anything: /admin/*",
  },
  {
    name: "exclude_ips",
    label: "Addresses not counted",
    type: "String",
    fieldview: "textarea",
    sublabel: "One per line: an IP address or a CIDR block (10.0.0.0/8, 2001:db8::/32)",
  },
  {
    name: "track_outbound",
    label: "Count clicks on links to other sites",
    type: "Bool",
    default: true,
    sublabel: "As the event outbound, with the link's host and path",
  },
  {
    name: "track_downloads",
    label: "Count downloads",
    type: "Bool",
    default: true,
    sublabel: "As the event download: a link with a download attribute, or to a file with one of the extensions below",
  },
  {
    name: "download_extensions",
    label: "Download extensions",
    type: "String",
    default: DEFAULT_DOWNLOADS,
    sublabel: "Separated by spaces",
  },
];

module.exports = { WEBHOOK, PAGE_SCRIPT, MAX_BODY, COLLECTION_FIELDS, collect, storeEvent, sameOrigin };
