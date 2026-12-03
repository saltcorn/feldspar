// **What each regime does** (TODO-web-analytics WA2.4): from the visitor's regime, the choice they
// made (the `vc_consent` cookie), Global Privacy Control and Do Not Track, what the module may do
// for this beacon.
//
// - `opt_in` (ask first): before a choice, counting follows `before_consent` — cookieless (a
//   daily-salted hash, never linked across days) or not at all — and nothing else: no cookie, no
//   click id, nothing sent. Analytics consent allows the visitor cookie; advertising consent
//   allows storing click ids and `fbp` and sending conversions.
// - `opt_out` (offer a way out): counted and identified by cookie from the first page, click ids
//   stored, conversions sent. "Your privacy choices" and Global Privacy Control opt the visitor
//   out of advertising; analytics continues.
// - `none`: everything, and no banner.
//
// In every regime a choice the visitor made is honoured: a site's own consent manager may call
// `consent()` anywhere. Do Not Track, where a setting says it is honoured, counts as a refusal of
// both until the visitor chooses otherwise (in `opt_in`: not counted at all before a choice).
//
// Advertising needs to know who the visitor is (a click id is kept for the visitor who clicked),
// so advertising consent alone also allows the visitor cookie.

"use strict";

/** The module's consent cookie (WA1.7a: named with the module's `vc_` prefix). */
const CONSENT_COOKIE = "vc_consent";

/** How long a choice is kept by default, in days (about six months). */
const DEFAULT_CONSENT_DAYS = 182;

/** A choice as the cookie holds it: `a1d0` is analytics yes, advertising no. */
function consentValue({ analytics, advertising }) {
  return `a${analytics ? 1 : 0}d${advertising ? 1 : 0}`;
}

/** The choice a cookie value holds, or null for none (or one this module did not write). */
function parseConsent(value) {
  const m = /^a([01])d([01])$/.exec(typeof value === "string" ? value : "");
  return m ? { analytics: m[1] === "1", advertising: m[2] === "1" } : null;
}

/** Whether a header says yes (`Sec-GPC: 1`, `DNT: 1`). */
const signal = (headers, name) => String((headers || {})[name] || "").trim() === "1";

/**
 * What the module may do for one beacon.
 *
 * `regime` is the visitor's; `consent` the choice they made (or null); `headers` the request's,
 * for `Sec-GPC` and `DNT`; `configuration` the module's settings.
 *
 * Answers `{ count, identify, advertising, banner, gpc, dnt }`:
 * - `count`: `"cookie"` (the visitor's id), `"cookieless"` (a daily-salted hash) or `"none"`;
 * - `identify`: whether the visitor cookie may be set and read;
 * - `advertising`: whether click ids and `fbp` may be stored and conversions sent;
 * - `banner`: `"full"` (ask: `opt_in` without a choice), `"link"` ("Your privacy choices":
 *   `opt_out`) or null;
 * - `gpc` and `dnt`: whether those signals were present and honoured.
 */
function permissions({ regime, consent, headers, configuration }) {
  const settings = configuration || {};
  const gpc = signal(headers, "sec-gpc");
  const dntSent = signal(headers, "dnt");
  const dnt = dntSent && settings[`dnt_${regime}`] === true;
  const beforeConsent = settings.before_consent === "none" ? "none" : "cookieless";
  let analytics;
  let advertising;
  let banner = null;
  if (regime === "opt_in") {
    banner = consent ? null : "full";
    analytics = consent ? consent.analytics : false;
    advertising = consent ? consent.advertising : false;
  } else if (regime === "opt_out") {
    banner = "link";
    analytics = consent ? consent.analytics : !dnt;
    // GPC is an opt-out of advertising that no earlier choice overrides: the signal is the
    // browser's, sent on every request, and the law says it is to be honoured as sent.
    advertising = !gpc && (consent ? consent.advertising : !dnt);
  } else {
    analytics = consent ? consent.analytics : !dnt;
    advertising = consent ? consent.advertising : !dnt;
  }
  const identify = analytics || advertising;
  let count;
  if (identify) count = "cookie";
  // In opt_in, Do Not Track honoured means not even cookieless counting before a choice.
  else if (regime === "opt_in" && !consent) count = dnt ? "none" : beforeConsent;
  else count = "cookieless";
  return { count, identify, advertising, banner, gpc: gpc && regime === "opt_out", dnt };
}

/** The settings form's fields for consent (WA2.4). */
const CONSENT_FIELDS = [
  {
    name: "before_consent",
    label: "Before an opt_in visitor chooses",
    type: "String",
    required: true,
    default: "cookieless",
    attributes: { options: ["cookieless", "none"] },
    sublabel:
      "cookieless: counted with a daily hash that sets nothing and is never linked across days; " +
      "none: not counted until they accept analytics",
  },
  {
    name: "consent_days",
    label: "Keep a choice for (days)",
    type: "Integer",
    required: true,
    default: DEFAULT_CONSENT_DAYS,
    attributes: { min: 1, max: 395 },
  },
  {
    name: "dnt_opt_in",
    label: "Honour Do Not Track in opt_in regions",
    type: "Bool",
    default: false,
    sublabel: "Not counted at all, even cookieless, until the visitor chooses",
  },
  {
    name: "dnt_opt_out",
    label: "Honour Do Not Track in opt_out regions",
    type: "Bool",
    default: false,
    sublabel: "Global Privacy Control is always honoured there",
  },
  { name: "dnt_none", label: "Honour Do Not Track elsewhere", type: "Bool", default: false },
];

module.exports = {
  CONSENT_COOKIE,
  DEFAULT_CONSENT_DAYS,
  CONSENT_FIELDS,
  consentValue,
  parseConsent,
  permissions,
};
