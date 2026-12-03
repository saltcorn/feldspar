// The module's settings (TODO-meta-ads MA0.2): where the Graph API is, which version every call
// uses, the agency's Meta app, the Marketing module's tables it reads, and how alerts are emailed.
//
// The base URLs are settings so that the tests can point them at a fake Graph server; an admin
// leaves them alone. The app secret is a password field, so the server keeps it secret: redacted
// whenever the settings are shown, and never in a log or an error of this module's.

"use strict";

// The one place the Graph API version is pinned (decision 11). v27.0 was introduced on 4 November
// 2026 and is the newest (checked for MA1.7, 3 December 2026). Meta keeps a version for at least
// two years, so it ends no earlier than November 2028: move to a newer one before then, and say so
// in the README. The Visits module's Conversions API calls are pinned to the same version.
const API_VERSION = "v27.0";

const DEFAULTS = Object.freeze({
  graph_base_url: "https://graph.facebook.com",
  video_base_url: "https://graph-video.facebook.com",
  api_version: API_VERSION,
  app_id: "",
  app_secret: "",
  appsecret_proof: true,
  backfill_months: 37,
  results_table: "mk_results",
  briefs_table: "mk_briefs",
  properties_table: "mk_properties",
  alert_trigger: "",
  alert_email: "",
});

/** How far back Meta keeps ads' results: the most the history of a new account can be read back. */
const MAX_BACKFILL_MONTHS = 37;

// The settings that name a table of the Marketing module, which `reads` asks for.
const READ_SETTINGS = ["results_table", "briefs_table", "properties_table"];

const SETTINGS_FIELDS = [
  {
    name: "app_id",
    label: "Meta app id",
    type: "String",
    sublabel: "The agency's own Meta app, from developers.facebook.com, with business verification done",
  },
  {
    name: "app_secret",
    label: "Meta app secret",
    type: "String",
    fieldview: "password",
    sublabel: "Kept secret. Used to sign each call (appsecret_proof) and to exchange user tokens",
  },
  {
    name: "appsecret_proof",
    label: "Sign calls with appsecret_proof",
    type: "Bool",
    default: DEFAULTS.appsecret_proof,
    sublabel: "Leave on, and turn on \"Require App Secret\" in the app's settings, so a token is useless without the secret",
  },
  {
    name: "api_version",
    label: "Graph API version",
    type: "String",
    default: DEFAULTS.api_version,
    sublabel: `Like ${API_VERSION}. Change it only when this module's documentation says a newer one is supported`,
  },
  {
    name: "backfill_months",
    label: "History to read for a new ad account (months)",
    type: "Integer",
    default: DEFAULTS.backfill_months,
    sublabel: `How far back an ad account's results are read when it is given a client, up to ${MAX_BACKFILL_MONTHS}, which is as far back as Meta keeps them. 0 reads only the last four weeks`,
  },
  {
    name: "results_table",
    label: "Marketing results table",
    type: "String",
    default: DEFAULTS.results_table,
    sublabel: "The Marketing module's visits, conversions and revenue by day and ad. Read only",
  },
  {
    name: "briefs_table",
    label: "Marketing briefs table",
    type: "String",
    default: DEFAULTS.briefs_table,
    sublabel: "The Marketing module's briefs, whose landing pages ads send people to. Read only",
  },
  {
    name: "properties_table",
    label: "Marketing properties table",
    type: "String",
    default: DEFAULTS.properties_table,
    sublabel: "The Marketing module's properties, the instances the landing pages are on. Read only",
  },
  {
    name: "alert_trigger",
    label: "Trigger that emails alerts",
    type: "String",
    sublabel:
      "The name of a trigger the module runs with each email of new alerts and each client's weekly summary: make one of the send_email action " +
      "with To {{ payload.to }}, Subject {{ payload.subject }}, HTML {{ payload.html }} and Text {{ payload.text }}. Empty sends nothing",
  },
  {
    name: "alert_email",
    label: "Send alerts to",
    type: "String",
    sublabel: "The agency's addresses, with commas between, given to the trigger as payload.to",
  },
  {
    name: "graph_base_url",
    label: "Graph API address",
    type: "String",
    default: DEFAULTS.graph_base_url,
    sublabel: "For tests only. Leave it as it is",
  },
  {
    name: "video_base_url",
    label: "Graph API address for film uploads",
    type: "String",
    default: DEFAULTS.video_base_url,
    sublabel: "For tests only. Leave it as it is",
  },
];

const configuration_workflow = () => ({
  steps: [{ name: "Meta", form: { fields: SETTINGS_FIELDS } }],
});

const text = (value) => (typeof value === "string" ? value.trim() : "");

/**
 * A base URL as the settings may have it: `https://` anywhere, or `http://` to this machine
 * only (a test's fake Graph server). No path, query or fragment beyond a trailing slash, which
 * is dropped. Anything else is an error naming the setting, never its value's secrets: these
 * are not secret.
 */
function baseUrl(name, value) {
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`the setting ${name} is not an address: ${JSON.stringify(value)}`);
  }
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
  if (!(url.protocol === "https:" || (url.protocol === "http:" && local))) {
    throw new Error(`the setting ${name} must be an https:// address (http:// only to this machine, for tests)`);
  }
  if ((url.pathname !== "/" && url.pathname !== "") || url.search || url.hash || url.username || url.password) {
    throw new Error(`the setting ${name} must be a host only, like https://graph.facebook.com`);
  }
  return url.origin;
}

/** The history's depth: a whole number of months up to Meta's 37; the default when not set. */
function months(value) {
  if (value === undefined || value === null || value === "") return DEFAULTS.backfill_months;
  const n = Number(value);
  if (!Number.isInteger(n) || n < 0) throw new Error(`the setting backfill_months must be a whole number of months, not ${JSON.stringify(value)}`);
  return Math.min(n, MAX_BACKFILL_MONTHS);
}

/**
 * The settings with their defaults, checked. Throws, naming the setting, on a value that would
 * send calls somewhere other than meant. The secret is passed through and never echoed.
 */
function settingsOf(configuration) {
  const c = configuration || {};
  const pick = (name) => text(c[name]) || DEFAULTS[name];
  const api_version = pick("api_version");
  if (!/^v\d{1,3}\.\d{1,2}$/.test(api_version)) {
    throw new Error(`the setting api_version must be like ${API_VERSION}, not ${JSON.stringify(api_version)}`);
  }
  const app_id = text(c.app_id);
  if (app_id && !/^\d{1,20}$/.test(app_id)) throw new Error("the setting app_id must be the app's number");
  return {
    graph_base_url: baseUrl("graph_base_url", pick("graph_base_url")),
    video_base_url: baseUrl("video_base_url", pick("video_base_url")),
    api_version,
    app_id,
    app_secret: typeof c.app_secret === "string" ? c.app_secret : "",
    appsecret_proof: c.appsecret_proof === undefined || c.appsecret_proof === null ? DEFAULTS.appsecret_proof : !!c.appsecret_proof && c.appsecret_proof !== "false",
    backfill_months: months(c.backfill_months),
    results_table: pick("results_table"),
    briefs_table: pick("briefs_table"),
    properties_table: pick("properties_table"),
    alert_trigger: text(c.alert_trigger),
    alert_email: text(c.alert_email),
  };
}

/**
 * The tables the module asks to read: the Marketing tables its saved settings name. Only what
 * an admin saved, never the defaults, because the server admits a table only when the saved
 * settings name it; asking for an unsaved default would put an issue on the card.
 */
function reads(configuration) {
  const c = configuration || {};
  const names = READ_SETTINGS.map((name) => text(c[name])).filter(Boolean);
  return [...new Set(names)];
}

module.exports = { API_VERSION, DEFAULTS, MAX_BACKFILL_MONTHS, SETTINGS_FIELDS, configuration_workflow, settingsOf, reads };
