// Regions and regimes (TODO-web-analytics WA2.3): the rules, a visitor's location, and the
// regime it gives.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const regions = require("../regions.js");
const { parseRules, regimeFor, locate, visitorRegime, timeZoneCountry, DEFAULT_RULES, EEA, US_PRIVACY_STATES } = regions;

const defaults = parseRules("").rules;
const regime = (where, rules = defaults, unknown) => regimeFor(locate(where), rules, unknown);

test("the defaults: the EEA, the UK and Switzerland opt in, the US privacy states opt out, the rest none", () => {
  assert.deepEqual(parseRules(DEFAULT_RULES).issues, []);
  assert.equal(EEA.length, 27 + 7 + 3);
  for (const country of ["DE", "FR", "IE", "NO", "IS", "LI", "GB", "CH", "RE"]) {
    assert.equal(regime({ country }).regime, "opt_in", country);
  }
  assert.deepEqual(regime({ country: "US", region: "US-CA" }), { regime: "opt_out", matched: "US-CA" });
  assert.deepEqual(regime({ country: "US", region: "US-AL" }), { regime: "none", matched: "*" });
  assert.deepEqual(regime({ country: "BR" }), { regime: "none", matched: "*" });
  for (const state of US_PRIVACY_STATES) assert.equal(regime({ region: state }).regime, "opt_out", state);
});

test("a region is matched first, then its country, then *", () => {
  const { rules, issues } = parseRules("* = none\nCA = opt_out\nCA-QC = opt_in");
  assert.deepEqual(issues, []);
  assert.deepEqual(regime({ country: "CA", region: "CA-QC" }, rules), { regime: "opt_in", matched: "CA-QC" });
  assert.deepEqual(regime({ country: "CA", region: "CA-ON" }, rules), { regime: "opt_out", matched: "CA" });
  assert.deepEqual(regime({ country: "MX", region: "MX-CMX" }, rules), { regime: "none", matched: "*" });
});

test("a country whose regions differ, with the region unknown, gets the strictest of them", () => {
  assert.deepEqual(regime({ country: "US" }), { regime: "opt_out", matched: "US-*" });
  // Unless the country's own rule is stricter still.
  const { rules } = parseRules(DEFAULT_RULES + "\nUS = opt_in");
  assert.deepEqual(regime({ country: "US" }, rules), { regime: "opt_in", matched: "US" });
  assert.deepEqual(regime({ country: "US", region: "US-CA" }, rules), { regime: "opt_out", matched: "US-CA" });
});

test("a visitor nobody locates is under the unknown-region setting, opt_in by default", () => {
  assert.deepEqual(regime({}), { regime: "opt_in", matched: "unknown" });
  assert.deepEqual(regime({ timeZone: "UTC" }, defaults, "none"), { regime: "none", matched: "unknown" });
  assert.deepEqual(regime({}, defaults, "nonsense"), { regime: "opt_in", matched: "unknown" });
  // Rules without * say nothing of a country they do not name either.
  const { rules } = parseRules("DE = opt_in");
  assert.deepEqual(regime({ country: "BR" }, rules, "opt_out"), { regime: "opt_out", matched: "unknown" });
});

test("a single * rule makes the whole instance one regime", () => {
  const { rules } = parseRules("* = opt_in");
  for (const where of [{ country: "US", region: "US-CA" }, { country: "US" }, { country: "BR" }, { country: "DE" }]) {
    assert.equal(regime(where, rules).regime, "opt_in", JSON.stringify(where));
  }
});

test("a later line wins, and comments, commas and case are allowed", () => {
  const { rules, issues } = parseRules("# ours\n@eea, gb = opt_in  # Europe\nde = NONE\n\n@US_PRIVACY_STATES = opt_out");
  assert.deepEqual(issues, []);
  assert.equal(rules.get("DE"), "none");
  assert.equal(rules.get("FR"), "opt_in");
  assert.equal(rules.get("GB"), "opt_in");
  assert.equal(rules.get("US-TX"), "opt_out");
  assert.equal(rules.has("*"), false);
});

test("a line with a problem is left out whole, and said", () => {
  const { rules, issues } = parseRules("DE FRANCE = opt_in\nGB = maybe\nCH opt_in\n@asia = none\n= none\n* = none");
  assert.deepEqual([...rules], [["*", "none"]]);
  assert.equal(issues.length, 5);
  assert.match(issues[0], /^line 1 \("DE FRANCE = opt_in"\) names "FRANCE", which is not a country/);
  assert.match(issues[1], /^line 2 .* names the regime "maybe"; it is one of opt_in, opt_out, none$/);
  assert.match(issues[2], /^line 3 .* has no "="/);
  assert.match(issues[3], /^line 4 .* names the group @asia; the groups are @eu, @eea, @us_privacy_states$/);
  assert.match(issues[4], /^line 5 .* names no region$/);
});

test("the location is the server's when it has one, else the time zone's country", () => {
  assert.deepEqual(locate({ country: "de", region: null, timeZone: "America/New_York" }), { country: "DE", region: null, source: "server" });
  assert.deepEqual(locate({ country: "US", region: "US-CA" }), { country: "US", region: "US-CA", source: "server" });
  // A region alone names its country; a region of another country is not believed.
  assert.deepEqual(locate({ region: "US-TX" }), { country: "US", region: "US-TX", source: "server" });
  assert.deepEqual(locate({ country: "GB", region: "US-TX" }), { country: "GB", region: null, source: "server" });
  // The time zone gives a country and never a region.
  assert.deepEqual(locate({ timeZone: "America/Los_Angeles" }), { country: "US", region: null, source: "timezone" });
  assert.deepEqual(locate({ country: "XYZ", timeZone: "Europe/Berlin" }), { country: "DE", region: null, source: "timezone" });
  assert.deepEqual(locate({ timeZone: "Mars/Olympus" }), { country: null, region: null, source: null });
  assert.deepEqual(locate(), { country: null, region: null, source: null });
});

test("time zones, including the old names browsers still report", () => {
  assert.equal(timeZoneCountry("Europe/Berlin"), "DE");
  assert.equal(timeZoneCountry("Europe/Vaduz"), "LI");
  assert.equal(timeZoneCountry("Asia/Calcutta"), "IN");
  assert.equal(timeZoneCountry("Europe/Kiev"), "UA");
  assert.equal(timeZoneCountry("US/Pacific"), "US");
  assert.equal(timeZoneCountry("UTC"), null);
  assert.equal(timeZoneCountry("toString"), null);
  assert.equal(timeZoneCountry(undefined), null);
});

test("a visitor's regime from the module's settings", () => {
  assert.deepEqual(visitorRegime({}, { country: "FR" }), { country: "FR", region: null, source: "server", regime: "opt_in", matched: "FR" });
  assert.deepEqual(visitorRegime({ regions: "* = none" }, { timeZone: "Europe/Paris" }).regime, "none");
  assert.deepEqual(visitorRegime({ unknown_region: "none" }, {}).regime, "none");
  // A US visitor located only by time zone: the strictest of the states.
  assert.deepEqual(visitorRegime({}, { timeZone: "America/Chicago" }), {
    country: "US", region: null, source: "timezone", regime: "opt_out", matched: "US-*",
  });
});

test("the module's load says when the rules have a problem", async () => {
  const plugin = require("../index.js");
  await plugin.onLoad({});
  await plugin.onLoad({ regions: "* = opt_in" });
  await assert.rejects(plugin.onLoad({ regions: "* = sometimes" }), /the Regions and regimes setting: line 1 .* names the regime "sometimes"/);
  const fields = plugin.configuration_workflow().steps[0].form.fields;
  assert.deepEqual(fields.map((f) => f.name), ["regions", "unknown_region"]);
  assert.equal(fields[0].default, DEFAULT_RULES);
});
