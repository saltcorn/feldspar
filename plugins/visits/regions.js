// **Regions and regimes** (TODO-web-analytics WA2.3).
//
// What the module may do with a visitor depends on the law where the visitor is, so it is
// decided per visitor, from their region, by rules the admin can change:
//
//   @eea GB CH = opt_in
//   @us_privacy_states = opt_out
//   * = none
//
// is the default. One rule per line: codes, then `=`, then a regime. A code is an ISO 3166-2
// region (`US-CA`), an ISO 3166-1 country (`DE`), a group of the module's (`@eea`) or `*`;
// `#` starts a comment. A later line wins for a code an earlier one named, so `DE = none` after
// the defaults takes Germany out. A single `* = opt_in` makes the whole instance one regime.
//
// A visitor's regime is the rule for their region, else for their country, else `*`. When only
// the country is known and the rules name regions of it — a US visitor whose state is unknown —
// the strictest regime any part of that country could have applies, because the visitor may be
// in any of them. With no location at all, the `unknown_region` setting decides (`opt_in`).
//
// The location is the server's (WA1.9: a CDN header or a GeoIP file) when it has one, else the
// country of the time zone the browser reports, which is coarse: it never gives a region.

"use strict";

const { ZONES } = require("./timezones.js");

/** The regimes, strictest first (WA2.4). */
const REGIMES = ["opt_in", "opt_out", "none"];

/** How strict a regime is: lower is stricter. */
const strictness = (regime) => REGIMES.indexOf(regime);

/** The EU's member states, with the ISO codes of the parts of them GeoIP reports apart
 * (Åland, the French outermost regions and Saint-Martin). */
const EU = [
  "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE", "IT",
  "LT", "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
  "AX", "GF", "GP", "MF", "MQ", "RE", "YT",
];

/** The European Economic Area: the EU, Iceland, Liechtenstein and Norway. */
const EEA = [...EU, "IS", "LI", "NO"];

/** The US states with a comprehensive consumer privacy law in force or enacted, as of
 * December 2026. Kept here, in one list, and in docs/tutorial-visits.md: add a state when its
 * law is passed, not when it takes effect, since opting out is harmless before. */
const US_PRIVACY_STATES = [
  "US-CA", "US-CO", "US-CT", "US-DE", "US-IA", "US-IN", "US-KY", "US-MD", "US-MN", "US-MT",
  "US-NE", "US-NH", "US-NJ", "US-OR", "US-RI", "US-TN", "US-TX", "US-UT", "US-VA",
];

/** The groups a rule may name with `@`. */
const GROUPS = { eu: EU, eea: EEA, us_privacy_states: US_PRIVACY_STATES };

/** The rules when the admin has written none. */
const DEFAULT_RULES = ["@eea GB CH = opt_in", "@us_privacy_states = opt_out", "* = none"].join("\n");

/** The regime of a visitor nothing locates, when the settings say none. */
const DEFAULT_UNKNOWN = "opt_in";

const COUNTRY = /^[A-Z]{2}$/;
const REGION = /^([A-Z]{2})-[A-Z0-9]{1,3}$/;

/** Rules text read into `{ rules: Map<code, regime>, issues: [sentence] }`. A line with a
 * problem is left out whole, and said, so a typo cannot half-apply. */
function parseRules(text) {
  const rules = new Map();
  const issues = [];
  const source = text === undefined || text === null || String(text).trim() === "" ? DEFAULT_RULES : String(text);
  source.split(/\r?\n/).forEach((raw, index) => {
    const line = raw.replace(/#.*$/, "").trim();
    if (!line) return;
    const where = `line ${index + 1} ("${raw.trim()}")`;
    const eq = line.indexOf("=");
    if (eq < 0) return issues.push(`${where} has no "=": write the codes, "=", and a regime`);
    const regime = line.slice(eq + 1).trim().toLowerCase();
    if (!REGIMES.includes(regime)) {
      return issues.push(`${where} names the regime "${regime}"; it is one of ${REGIMES.join(", ")}`);
    }
    const codes = line.slice(0, eq).split(/[\s,]+/).filter(Boolean);
    if (!codes.length) return issues.push(`${where} names no region`);
    const expanded = [];
    for (const code of codes) {
      if (code === "*") expanded.push("*");
      else if (code.startsWith("@")) {
        const group = GROUPS[code.slice(1).toLowerCase()];
        if (!group) {
          return issues.push(`${where} names the group ${code}; the groups are ${Object.keys(GROUPS).map((g) => "@" + g).join(", ")}`);
        }
        expanded.push(...group);
      } else {
        const upper = code.toUpperCase();
        if (!COUNTRY.test(upper) && !REGION.test(upper)) {
          return issues.push(`${where} names "${code}", which is not a country (DE), a region (US-CA), a group (@eea) or *`);
        }
        expanded.push(upper);
      }
    }
    for (const code of expanded) rules.set(code, regime);
  });
  return { rules, issues };
}

/** The country of an IANA time zone, or null. */
function timeZoneCountry(zone) {
  return (typeof zone === "string" && Object.prototype.hasOwnProperty.call(ZONES, zone) && ZONES[zone]) || null;
}

/** Where a visitor is: the server's location (`req.country`/`req.region`) when it has one, else
 * the country of the browser's time zone. `{ country, region, source }`, `source` being
 * `server`, `timezone` or null. */
function locate({ country, region, timeZone } = {}) {
  const r = typeof region === "string" && REGION.test(region.toUpperCase()) ? region.toUpperCase() : null;
  const c = typeof country === "string" && COUNTRY.test(country.toUpperCase()) ? country.toUpperCase() : r ? r.slice(0, 2) : null;
  if (c) return { country: c, region: r && r.startsWith(c + "-") ? r : null, source: "server" };
  const zoned = timeZoneCountry(timeZone);
  if (zoned) return { country: zoned, region: null, source: "timezone" };
  return { country: null, region: null, source: null };
}

/** The regime for a location, and the rule that decided it: `{ regime, matched }`, `matched`
 * being the region, the country, `<country>-*` (the strictest of a country's regions), `*` or
 * `unknown`. */
function regimeFor(location, rules, unknown = DEFAULT_UNKNOWN) {
  const { country, region } = location || {};
  if (region && rules.has(region)) return { regime: rules.get(region), matched: region };
  if (!country) {
    return { regime: REGIMES.includes(unknown) ? unknown : DEFAULT_UNKNOWN, matched: "unknown" };
  }
  const fallback = rules.has(country) ? { regime: rules.get(country), matched: country } : rules.has("*") ? { regime: rules.get("*"), matched: "*" } : null;
  if (!region) {
    // The country's regions that a rule names: the visitor may be in any of them.
    let strictest = null;
    for (const [code, regime] of rules) {
      if (code.startsWith(country + "-") && (strictest === null || strictness(regime) < strictness(strictest))) strictest = regime;
    }
    if (strictest !== null && (!fallback || strictness(strictest) < strictness(fallback.regime))) {
      return { regime: strictest, matched: `${country}-*` };
    }
  }
  if (fallback) return fallback;
  // No `*` rule: nothing says anything of this country, which is as good as not knowing it.
  return { regime: REGIMES.includes(unknown) ? unknown : DEFAULT_UNKNOWN, matched: "unknown" };
}

/** The settings' rules, read once per distinct text. */
let cached = { text: undefined, parsed: null };
function rulesOf(configuration) {
  const text = configuration ? configuration.regions : undefined;
  if (cached.parsed === null || cached.text !== text) cached = { text, parsed: parseRules(text) };
  return cached.parsed;
}

/** A visitor's location and regime from the module's settings: what the `collect` webhook asks
 * for each beacon (WA2.5). */
function visitorRegime(configuration, where) {
  const location = locate(where);
  const { rules } = rulesOf(configuration);
  const unknown = configuration && configuration.unknown_region;
  return { ...location, ...regimeFor(location, rules, unknown || DEFAULT_UNKNOWN) };
}

/** The settings form's fields for regions (WA2.11 adds the rest). */
const REGION_FIELDS = [
  {
    name: "regions",
    label: "Regions and regimes",
    type: "String",
    fieldview: "textarea",
    default: DEFAULT_RULES,
    sublabel:
      "One rule per line: codes = regime. A code is a region (US-CA), a country (DE), a group " +
      "(@eea, @eu, @us_privacy_states) or * for everywhere else; a regime is opt_in (ask first), " +
      "opt_out (offer a way out, honour Global Privacy Control) or none. A later line wins. " +
      "Empty means the defaults; \"* = opt_in\" alone makes every visitor opt_in",
  },
  {
    name: "unknown_region",
    label: "Visitors nobody can locate",
    type: "String",
    required: true,
    default: DEFAULT_UNKNOWN,
    attributes: { options: REGIMES },
    sublabel: "The regime of a visitor whose country neither the server nor the browser's time zone says",
  },
];

module.exports = {
  REGIMES,
  EU,
  EEA,
  US_PRIVACY_STATES,
  GROUPS,
  DEFAULT_RULES,
  DEFAULT_UNKNOWN,
  REGION_FIELDS,
  parseRules,
  timeZoneCountry,
  locate,
  regimeFor,
  rulesOf,
  visitorRegime,
};
