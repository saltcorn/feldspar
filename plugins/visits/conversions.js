// **Conversions** (TODO-web-analytics WA3.1–WA3.4): an order, a lead, a sign-up — recorded once,
// attributed to the visit and the ad clicks that led to it, and queued for each ad platform the
// visitor's consent allows.
//
// Most conversions are rows an application writes, so the main path is the server's: the
// **Record conversion** action (`actions.js`) run by a trigger on that table. It knows the
// visitor from, in order, its own argument, the row's visitor field (a field with default
// `=visitor()`), the visitor of the request that wrote the row (WA1.10), or the visitor last seen
// with the user (WA3.3). A page's `track("purchase", …)` is the browser path (WA3.4), and an
// Astro page's `goal("purchase", …)` the page's own (WA9.4), through the same `recordConversion`.
//
// What a conversion keeps:
// - **source**: the last ad click of each platform within that platform's click window (only with
//   advertising allowed: a click id is advertising data), the source of the session's entry page,
//   and the visitor's first source;
// - **consent**: the regime and the two choices it was recorded under. On the server path nothing
//   says what the visitor's cookie holds, so it is the regime of their last page view and their
//   last choice (`vc_consents`) within the consent period — the record the webhook keeps of each
//   choice, Global Privacy Control included;
// - **matching data** — the address, the user agent, the page and the hashed email and phone — only while a
//   delivery is pending: none is kept for a conversion that goes nowhere. On the server path there
//   is no request whose address to copy (an action's argument carries the visitor, not the
//   request), so it is the visitor's last page view's, which `vc_visitors` keeps for that reason
//   alone, with advertising allowed (WA2.9 clears it after the click period).
//
// A repeated `order_ref` of the same name is the same conversion and is ignored: a trigger that
// runs twice, a browser and a server recording one order.

"use strict";

const crypto = require("node:crypto");
const { DEFAULT_CONSENT_DAYS, permissions } = require("./consent.js");
const { pathPattern } = require("./exclusions.js");
const { visitorRegime } = require("./regions.js");
const { conversionFields, dayOf } = require("./reporting.js");
const { firstSourceOf } = require("./sources.js");

/**
 * The platforms a destination may be, and what each allows:
 * - `window`: the longest time from an ad click to a conversion the platform attributes, in days;
 * - `needsClick`: whether it can take a conversion only with one of its own click ids;
 * - `batch`: the most conversions one call to its API may carry;
 * - `deadline`: how late a conversion may still be sent: `days` after the conversion (`event`)
 *   or after the ad click it is attributed to (`click`). Past it a delivery is `failed`;
 * - `adjusts`: whether a conversion already sent can be retracted or restated (WA5.5);
 * - `funnel`: whether it takes funnel events (WA4.4): page views and steps before a conversion.
 *
 * Meta's and Google's are their documented limits; the secondary platforms' are provisional,
 * until their adapters are built against their APIs.
 */
const PLATFORMS = {
  // Meta's longest click-through window is 7 days; it matches without fbc too (address, user
  // agent, hashed email), so a conversion with no Meta click is still worth sending. The
  // Conversions API refuses an event whose time is more than 7 days ago, and takes 1000 a call.
  // It has no retraction.
  meta: { window: 7, needsClick: false, batch: 1000, deadline: { from: "event", days: 7 }, adjusts: false, funnel: true },
  // Google's longest conversion window is 90 days; a conversion names a gclid, gbraid or wbraid, is
  // refused once that click is older than the conversion action's window, and a call carries up to
  // 2000. An adjustment is the conversion sent again with a new value (0 for a retraction).
  google: { window: 90, needsClick: true, batch: 2000, deadline: { from: "click", days: 90 }, adjusts: true },
  microsoft: { window: 90, needsClick: true, batch: 1000, deadline: { from: "click", days: 90 }, adjusts: true },
  tiktok: { window: 28, needsClick: false, batch: 1000, deadline: { from: "event", days: 7 }, adjusts: false },
  linkedin: { window: 90, needsClick: false, batch: 1000, deadline: { from: "event", days: 90 }, adjusts: false },
};

/** A conversion's name: what a trigger, a mapping and `track()` call it. */
const CONVERSION_NAME = /^[\p{L}\p{N}_ .:/-]{1,64}$/u;

/** The default currency of a conversion with a value and none of its own. */
const DEFAULT_CURRENCY = "USD";

const DAY_MS = 86400 * 1000;

const sha256 = (text) => crypto.createHash("sha256").update(text, "utf8").digest("hex");

/** An email as the platforms hash it: trimmed and lower-cased; or null for no email. */
function normalEmail(text) {
  if (typeof text !== "string") return null;
  const email = text.trim().toLowerCase();
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email) ? email : null;
}

/** Google's email: as Meta's, and without what Gmail ignores in a Gmail address's name: its dots, and
 * a `+` and what follows (`jane.doe+shop@gmail.com` is `janedoe@gmail.com`). */
function googleEmail(email) {
  const at = email.lastIndexOf("@");
  const domain = email.slice(at + 1);
  if (domain !== "gmail.com" && domain !== "googlemail.com") return email;
  return `${email.slice(0, at).replace(/\+.*$/, "").replace(/\./g, "")}@${domain}`;
}

/**
 * A phone number in E.164 (`+447700900123`), or null. A number written with `+` or `00` names its
 * country; one without is taken to be national when the settings give a calling code (a leading
 * trunk `0` dropped), and otherwise to include its country code already.
 */
function normalPhone(text, callingCode) {
  if (typeof text !== "string" && typeof text !== "number") return null;
  const raw = String(text).trim();
  let digits = raw.replace(/[^\d]/g, "");
  if (!digits) return null;
  if (raw.startsWith("+")) {
    // Named already.
  } else if (digits.startsWith("00")) {
    digits = digits.slice(2);
  } else {
    const code = String(callingCode || "").replace(/[^\d]/g, "");
    if (code) digits = code + digits.replace(/^0+/, "");
  }
  return digits.length >= 7 && digits.length <= 15 ? `+${digits}` : null;
}

/**
 * The identifiers a conversion is matched with, hashed as each platform asks, or null if there are
 * none: `{ meta: { em, ph, external_id }, google: { email, phone } }`. Meta's phone is digits only,
 * Google's is E.164 with its `+`; Google's Gmail address is `googleEmail`'s.
 */
function hashIdentifiers({ email, phone, externalId }, settings) {
  const meta = {};
  const google = {};
  const em = normalEmail(email);
  if (em) {
    meta.em = sha256(em);
    google.email = sha256(googleEmail(em));
  }
  const ph = normalPhone(phone, settings && settings.calling_code);
  if (ph) {
    meta.ph = sha256(ph.slice(1));
    google.phone = sha256(ph);
  }
  if (externalId) meta.external_id = sha256(String(externalId));
  if (!Object.keys(meta).length) return null;
  const out = { meta };
  if (Object.keys(google).length) out.google = google;
  return out;
}

/** A value, as a number of the currency's major unit, or null. */
function valueOf(value) {
  if (value === undefined || value === null || value === "") return null;
  const n = typeof value === "number" ? value : Number(String(value).trim());
  return Number.isFinite(n) && n >= 0 ? Math.round(n * 1e6) / 1e6 : null;
}

/** Currencies with no minor unit (500 JPY is `500`), and with three decimals (1.500 KWD is
 * `1500`): ISO 4217's, as the payments module counts them. */
const ZERO_DECIMAL = new Set(["BIF", "CLP", "DJF", "GNF", "ISK", "JPY", "KMF", "KRW", "PYG", "RWF", "UGX", "UYI", "VND", "VUV", "XAF", "XOF", "XPF"]);
const THREE_DECIMAL = new Set(["BHD", "IQD", "JOD", "KWD", "LYD", "OMR", "TND"]);

/** A value given in the currency's smallest unit (cents: `1999`) in its major unit (`19.99`). */
function fromMinorUnits(value, currency) {
  const n = valueOf(value);
  if (n === null) return null;
  const code = currencyOf(currency) || "";
  const decimals = ZERO_DECIMAL.has(code) ? 0 : THREE_DECIMAL.has(code) ? 3 : 2;
  return Math.round(n) / 10 ** decimals;
}

/** A currency code, or null. */
function currencyOf(text) {
  const code = typeof text === "string" ? text.trim().toUpperCase() : "";
  return /^[A-Z]{3}$/.test(code) ? code : null;
}

/** What an order is called: text, at most 200 characters, or null. */
function orderRefOf(ref) {
  if (ref === undefined || ref === null) return null;
  const text = (typeof ref === "number" || typeof ref === "bigint" ? String(ref) : typeof ref === "string" ? ref : "").trim();
  return text && text.length <= 200 ? text : null;
}

/** A visitor id, as the server makes them, or null. */
function visitorIdOf(value) {
  return typeof value === "string" && /^[A-Za-z0-9_-]{8,128}$/.test(value) ? value : null;
}

/** A user's id — a UUID, as `users.id` is — from an id or a user object, or null. */
function userIdOf(user) {
  const id = user && typeof user === "object" ? user.id : user;
  if (typeof id !== "string") return null;
  const text = id.trim().toLowerCase();
  return /^[0-9a-f]{8}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{12}$/.test(text) ? text : null;
}

/** The days a consent choice is kept, as the settings say. */
function consentDays(settings) {
  const n = Number(settings && settings.consent_days);
  return Number.isInteger(n) && n >= 1 && n <= 395 ? n : DEFAULT_CONSENT_DAYS;
}

/** The analytics and advertising a regime and a choice allow: `{ regime, analytics, advertising }`. */
function consentUnder(regime, choice, headers, settings) {
  const allowed = permissions({ regime, consent: choice, headers: headers || {}, configuration: settings });
  return {
    regime,
    analytics: choice ? choice.analytics : allowed.identify,
    advertising: allowed.advertising,
  };
}

/**
 * The consent a visitor's conversion is recorded under, when no request says it: the regime of
 * their last page view (else of a visitor nobody can locate) and their last choice within the
 * consent period.
 */
async function storedConsent(db, settings, visitor, lastPageview, now) {
  const regime = (lastPageview && lastPageview.regime) || visitorRegime(settings, {}).regime;
  let choice = null;
  if (visitor) {
    const since = new Date(now - consentDays(settings) * DAY_MS).toISOString();
    const row = await db.vc_consents
      .where({ visitor, created_at: { gte: since } })
      .orderBy("created_at", "desc")
      .first();
    if (row) choice = { analytics: Boolean(row.analytics), advertising: Boolean(row.advertising) };
  }
  return consentUnder(regime, choice, {}, settings);
}

/** The last click of each platform within its window before `now`: `{ google: {…}, meta: {…} }`. */
async function attributedClicks(db, visitor, now) {
  const longest = Math.max(...Object.values(PLATFORMS).map((p) => p.window));
  const rows = await db.vc_clicks
    .where({ visitor, created_at: { gte: new Date(now - longest * DAY_MS).toISOString(), lte: new Date(now).toISOString() } })
    .orderBy("created_at", "desc")
    .limit(100)
    .rows();
  const clicks = {};
  for (const row of rows) {
    const platform = PLATFORMS[row.platform];
    if (!platform || clicks[row.platform]) continue;
    if (Date.parse(row.created_at) < now - platform.window * DAY_MS) continue;
    clicks[row.platform] = {
      kind: row.kind,
      click_id: row.click_id,
      ...(row.fbc ? { fbc: row.fbc } : {}),
      at: new Date(row.created_at).toISOString(),
      landing_path: row.landing_path || null,
    };
  }
  return clicks;
}

/** The visitor's last page view, or null. */
async function lastPageviewOf(db, visitor) {
  if (!visitor) return null;
  return db.vc_pageviews.where({ visitor }).orderBy("created_at", "desc").first();
}

/** The source of a session's entry page, or null. */
async function sessionSource(db, session) {
  if (!session) return null;
  const entry =
    (await db.vc_pageviews.where({ session, entry: true }).orderBy("created_at").first()) ||
    (await db.vc_pageviews.where({ session }).orderBy("created_at").first());
  return entry ? firstSourceOf(entry) : null;
}

/** The visitor last seen with a user (WA3.3), or null. */
async function visitorOfUser(db, userId) {
  if (!userId) return null;
  const row = await db.vc_visitors.where({ user_id: userId }).orderBy("last_seen", "desc").first();
  return row ? row.visitor : null;
}

/**
 * **Linking visitors to users** (WA3.3): the module has seen a signed-in user and a visitor
 * together, so a conversion recorded later for the user alone (a trial that converts in 14 days,
 * a renewal) finds the visitor's clicks. Only a visitor the module identifies has a row: one the
 * cookie may not identify is not linked to anybody. Answers whether the visitor's row names the
 * user now.
 */
async function linkVisitor(db, visitor, user) {
  const id = visitorIdOf(visitor);
  const userId = userIdOf(user);
  if (!id || !userId) return false;
  const row = await db.vc_visitors.where({ visitor: id }).first();
  if (!row) return false;
  if (row.user_id !== userId) await db.vc_visitors.where({ id: row.id }).update({ user_id: userId });
  return true;
}

/** A user's email: the user object's, else the users table's, which a module may not be allowed
 * to read; that is no email, then. */
async function emailOfUser(db, user) {
  if (user && typeof user === "object" && typeof user.email === "string") return user.email;
  const id = userIdOf(user);
  if (!id) return null;
  try {
    const row = await db.users.where({ id }).first();
    return row && typeof row.email === "string" ? row.email : null;
  } catch (_) {
    return null;
  }
}

/** Insert a conversion, or answer the one its name and order already have. */
async function insertConversion(db, row) {
  if (row.order_ref !== null) {
    const existing = await db.vc_conversions.where({ name: row.name, order_ref: row.order_ref }).first();
    if (existing) return { row: existing, inserted: false };
  }
  try {
    return { row: await db.vc_conversions.insert(row), inserted: true };
  } catch (e) {
    if (row.order_ref !== null) {
      const raced = await db.vc_conversions.where({ name: row.name, order_ref: row.order_ref }).first();
      if (raced) return { row: raced, inserted: false };
    }
    throw e;
  }
}

/** What a conversion's row is, and what a mapping is for: `conversion`, or a funnel event (WA4.4),
 * `event` or `page`. A row with none is a conversion. */
const kindOf = (conversion) => conversion.kind || "conversion";
const mappingKind = (mapping) => (mapping.applies_to || "").trim() || "conversion";

/**
 * The deliveries a conversion is queued for: one per enabled destination a mapping of its name
 * names, if advertising is allowed. A destination whose platform needs one of its own click ids
 * and has none is `skipped`, with the reason, so the delivery report says why it was not sent.
 */
async function queueDeliveries(db, conversion, clicks, now) {
  const kind = kindOf(conversion);
  const mappings = (await db.vc_mappings.where({ event: conversion.name }).rows()).filter((m) => mappingKind(m) === kind);
  if (!mappings.length) return [];
  const at = new Date(now).toISOString();
  const queued = [];
  for (const mapping of mappings) {
    const destination = await db.vc_destinations.where({ id: mapping.destination }).first();
    if (!destination || !destination.enabled) continue;
    const platform = PLATFORMS[destination.platform];
    if (!platform || (kind !== "conversion" && !platform.funnel)) continue;
    const skip = platform.needsClick && !clicks[destination.platform] ? `no ${destination.platform} ad click within ${platform.window} days` : null;
    const row = {
      conversion: conversion.id,
      destination: destination.id,
      kind: "conversion",
      status: skip ? "skipped" : "pending",
      attempts: 0,
      next_attempt: skip ? null : at,
      last_error: skip,
      created_at: at,
      day: dayOf(now),
    };
    try {
      queued.push(await db.vc_deliveries.insert(row));
    } catch (_) {
      // Queued already: a conversion is delivered to a destination once.
    }
  }
  return queued;
}

/**
 * Record a conversion. `input`:
 * - `name` (required), `value`, `currency`, `order_ref`, `email`, `phone`;
 * - `user`: an id or a user object; `visitor`: the visitor id, if known;
 * - `via`: `server` or `browser`;
 * - the browser path also gives `session`, `site`, `consent` (`{ regime, analytics, advertising }`
 *   from the request), `ip`, `user_agent` and `url`; the server path finds them.
 * - `now`, for tests.
 *
 * Answers `{ conversion, duplicate, visitor, attributed, deliveries }`: the row's id, whether it
 * was a repeat of an order already recorded, whether a visitor was found, the platforms with an
 * attributed click, and how many deliveries are pending.
 */
async function recordConversion(db, settings, input) {
  const s = settings || {};
  const now = input.now === undefined ? Date.now() : input.now;
  const name = typeof input.name === "string" ? input.name.trim() : "";
  if (!CONVERSION_NAME.test(name)) throw new Error(`a conversion's name is letters, digits and _ .:/-, at most 64: not ${JSON.stringify(input.name)}`);
  const value = valueOf(input.value);
  const currency = currencyOf(input.currency) || (value !== null ? currencyOf(s.default_currency) || DEFAULT_CURRENCY : null);
  const orderRef = orderRefOf(input.order_ref);
  const userId = userIdOf(input.user);
  const via = input.via === "browser" ? "browser" : "server";

  if (orderRef !== null) {
    const existing = await db.vc_conversions.where({ name, order_ref: orderRef }).first();
    if (existing) return { conversion: existing.id, duplicate: true, visitor: Boolean(existing.visitor), attributed: [], deliveries: 0 };
  }

  // The visitor: given, else the one last seen with the user. A visitor given beside a user is
  // linked to them (WA3.3).
  let visitor = visitorIdOf(input.visitor);
  if (visitor && userId) await linkVisitor(db, visitor, userId);
  if (!visitor) visitor = await visitorOfUser(db, userId);
  const known = visitor ? await db.vc_visitors.where({ visitor }).first() : null;

  const last = await lastPageviewOf(db, visitor);
  const consent = input.consent || (await storedConsent(db, s, visitor, last, now));
  const session = input.session || (last ? last.session : null);
  const clicks = consent.advertising && visitor ? await attributedClicks(db, visitor, now) : {};
  const fbp = consent.advertising && known && known.fbp ? known.fbp : null;
  const source = {
    clicks,
    session: await sessionSource(db, session),
    first: known ? known.first_source || null : null,
    ...(fbp ? { fbp } : {}),
  };

  let email = typeof input.email === "string" && input.email.trim() ? input.email : null;
  if (!email && userId) email = await emailOfUser(db, input.user);
  const matching = (given, kept) => (consent.advertising ? (input[given] !== undefined ? input[given] : known ? known[kept] : null) || null : null);
  const row = {
    name,
    value,
    currency,
    order_ref: orderRef,
    visitor,
    session,
    user_id: userId,
    site: input.site || (last ? last.site : null),
    via,
    source,
    consent: { regime: consent.regime, analytics: Boolean(consent.analytics), advertising: Boolean(consent.advertising) },
    // The matching data, stored with the row: the delivery service may claim a delivery the moment
    // it is queued, and what it would find missing then is missing for good.
    ip: matching("ip", "last_ip"),
    user_agent: matching("user_agent", "last_user_agent"),
    url: matching("url", "last_url"),
    hashed: consent.advertising ? hashIdentifiers({ email, phone: input.phone, externalId: userId ? `user:${userId}` : null }, s) : null,
    created_at: new Date(now).toISOString(),
  };
  Object.assign(row, await conversionFields(db, row));
  const stored = await insertConversion(db, row);
  if (!stored.inserted) {
    return { conversion: stored.row.id, duplicate: true, visitor: Boolean(stored.row.visitor), attributed: [], deliveries: 0 };
  }
  const conversion = stored.row;
  const queued = consent.advertising ? await queueDeliveries(db, conversion, clicks, now) : [];
  const pending = queued.filter((d) => d.status === "pending").length;
  // Nothing to send: nothing of it is kept.
  if (!pending && consent.advertising) await clearMatching(db, [conversion.id]);
  return { conversion: conversion.id, duplicate: false, visitor: Boolean(visitor), attributed: Object.keys(clicks), deliveries: pending };
}

/** A path pattern: as the excluded paths', `*` matching anything. */
const pathMatches = (pattern, path) => typeof path === "string" && pathPattern(String(pattern).trim()).test(path);

/**
 * **Funnel events** (WA4.4): a page view or a tracked event that a mapping sends to a platform,
 * so a campaign can optimise on it while conversions are few. Sent through the same outbox under
 * the same consent, as a `vc_conversions` row with a `kind`, so it is not counted as a conversion.
 * One row per mapping that matches: a page may be both a PageView and a ViewContent.
 *
 * `input`: `kind` (`page` or `event`), `path` and `name`, `visitor`, `session`, `site`, `consent`,
 * `url`, `ip`, `user_agent`, `value`, `currency`, `now`. Answers how many rows were queued.
 */
async function recordFunnel(db, settings, input) {
  if (!input.consent.advertising || !input.visitor) return 0;
  const mappings = (await db.vc_mappings.where({ applies_to: input.kind }).rows()).filter((m) =>
    input.kind === "page" ? pathMatches(m.event, input.path) : m.event === input.name,
  );
  if (!mappings.length) return 0;
  const destinations = await db.vc_destinations.where({ id: { in: [...new Set(mappings.map((m) => m.destination))] } }).rows();
  const open = new Set(destinations.filter((d) => d.enabled && PLATFORMS[d.platform] && PLATFORMS[d.platform].funnel).map((d) => d.id));
  const names = [...new Set(mappings.filter((m) => open.has(m.destination)).map((m) => m.event))];
  if (!names.length) return 0;
  const known = await db.vc_visitors.where({ visitor: input.visitor }).first();
  const clicks = await attributedClicks(db, input.visitor, input.now);
  const { regime, analytics, advertising } = input.consent;
  const value = valueOf(input.value);
  for (const name of names) {
    const row = await db.vc_conversions.insert({
      kind: input.kind,
      name,
      value,
      currency: value === null ? null : currencyOf(input.currency) || currencyOf((settings || {}).default_currency) || DEFAULT_CURRENCY,
      order_ref: null,
      visitor: input.visitor,
      session: input.session,
      site: input.site,
      via: "browser",
      source: { clicks, ...(known && known.fbp ? { fbp: known.fbp } : {}) },
      consent: { regime, analytics: Boolean(analytics), advertising: Boolean(advertising) },
      ip: input.ip || null,
      user_agent: input.user_agent || null,
      url: input.url || null,
      hashed: known && known.user_id ? hashIdentifiers({ externalId: `user:${known.user_id}` }, settings) : null,
      created_at: new Date(input.now).toISOString(),
    });
    await queueDeliveries(db, row, clicks, input.now);
  }
  return names.length;
}

/** The fields of a conversion kept only to be sent. */
const MATCHING = ["ip", "user_agent", "url", "hashed"];

/**
 * The matching data of each conversion whose deliveries are all final, cleared: the address, the
 * user agent, the page and the hashed identifiers were kept only to be sent. An adjustment is sent by the
 * order and the click alone, so only a conversion's own deliveries count. One the platform has accepted
 * and not yet confirmed (WA5.4) is not final. Answers how many were cleared.
 */
async function clearMatching(db, conversionIds) {
  let cleared = 0;
  for (const id of new Set(conversionIds)) {
    const pending = await db.vc_deliveries.where({ conversion: id, kind: "conversion", status: { in: ["pending", "accepted"] } }).count();
    if (pending) continue;
    const row = await db.vc_conversions.where({ id }).first();
    if (!row || (MATCHING.every((f) => row[f] === null))) continue;
    await db.vc_conversions.where({ id }).update(Object.fromEntries(MATCHING.map((f) => [f, null])));
    cleared += 1;
  }
  return cleared;
}

/** The event names a page's `track()` records as a conversion beyond the mapped ones (WA3.4). */
function browserConversionNames(settings) {
  const text = settings && typeof settings.browser_conversions === "string" ? settings.browser_conversions : "purchase";
  return new Set(
    text
      .split(/[\s,]+/)
      .map((t) => t.trim())
      .filter((t) => CONVERSION_NAME.test(t)),
  );
}

/** Whether a tracked event is a conversion: named in the settings, or mapped to a destination. */
async function isBrowserConversion(db, settings, name) {
  if (browserConversionNames(settings).has(name)) return true;
  return (await db.vc_mappings.where({ event: name }).rows()).some((m) => mappingKind(m) === "conversion");
}

/** The settings form's fields for conversions (WA3). */
const CONVERSION_FIELDS = [
  {
    name: "visitor_field",
    label: "Visitor field",
    type: "String",
    default: "visitor",
    sublabel:
      "The field of a converting row that holds its visitor (a field with default =visitor()), " +
      "read by Record conversion when its own Visitor setting is empty",
  },
  {
    name: "default_currency",
    label: "Default currency",
    type: "String",
    default: DEFAULT_CURRENCY,
    sublabel: "Of a conversion with a value and no currency of its own: an ISO 4217 code",
  },
  {
    name: "calling_code",
    label: "Default calling code",
    type: "String",
    sublabel:
      "The country calling code of a phone number written without one (44 for 07700 900123), so " +
      "it can be matched; empty takes such a number to include it already",
  },
  {
    name: "browser_conversions",
    label: "Conversions from pages",
    type: "String",
    default: "purchase",
    sublabel:
      "The track() names a page records as a conversion, beside every mapped one, separated by " +
      "spaces. Recording from the server (Record conversion) cannot be blocked or forged; prefer it " +
      "for anything that writes a row",
  },
];

module.exports = {
  PLATFORMS,
  fromMinorUnits,
  clearMatching,
  orderRefOf,
  valueOf,
  currencyOf,
  CONVERSION_NAME,
  CONVERSION_FIELDS,
  normalEmail,
  googleEmail,
  normalPhone,
  hashIdentifiers,
  consentUnder,
  storedConsent,
  attributedClicks,
  linkVisitor,
  recordConversion,
  recordFunnel,
  kindOf,
  mappingKind,
  isBrowserConversion,
  visitorIdOf,
  userIdOf,
};
