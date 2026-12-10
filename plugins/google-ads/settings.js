// The module's settings (TODO-google-ads GA1.2): where the Google Ads API and Google's OAuth token
// endpoint are, which API version every call uses, the Cloud project's access level, the agency's
// manager account, the OAuth client of the sign-in fallback, the roles that may approve spending,
// and the Marketing module's tables it reads.
//
// The two addresses are settings so that the tests can point them at a fake Google; an admin leaves
// them alone. The OAuth client secret is a password field, so the server keeps it secret: redacted
// whenever the settings are shown, and never in a log or an error of this module's. A service
// account's key is not a setting: it belongs to a connection, a row of a later version's table.

"use strict";

// The one place the Google Ads API version is pinned (decision 14). v26 was released on 14 October
// 2026 and is to be sunset in November 2027 (GA0.5; Google may sunset it any day of that month).
// GA2.6 checks again and moves to v27 if it is out. Google keeps a version about twelve months.
const API_VERSION = "v26";

// When each version Google has announced ends, as its deprecation schedule gives it: the first day
// of the month it is sunset in, the earliest Google may turn it off. The guidance service warns
// three months before (decision 14). A version not listed has no warning; add the next one here
// when it is pinned.
const API_SUNSETS = Object.freeze({ v26: "2027-11-01" });

/** The access levels of a Cloud project, with their operations a day against production accounts (GA0.1). */
const ACCESS_LEVELS = Object.freeze({
  test: 15000, // test accounts only
  explorer: 2880,
  basic: 15000,
  standard: Infinity,
});

const DEFAULTS = Object.freeze({
  api_base_url: "https://googleads.googleapis.com",
  token_url: "https://oauth2.googleapis.com/token",
  api_version: API_VERSION,
  access_level: "explorer",
  login_customer_id: "",
  oauth_client_id: "",
  oauth_client_secret: "",
  approver_roles: "",
  conversion_columns: "",
  visits_actions: "",
  conversion_window_days: 30,
  backfill_months: 13,
  results_table: "mk_results",
  param_results_table: "mk_param_results",
  briefs_table: "mk_briefs",
  properties_table: "mk_properties",
  alert_trigger: "",
  alert_email: "",
});

/** Google's longest conversion window (a conversion action's click-through window is 1 to 90 days). */
const MAX_WINDOW_DAYS = 90;
/** How far back Google gives results by day (`segments.date`): 37 months. */
const MAX_BACKFILL_MONTHS = 37;
/** Conversion actions kept as columns of their own, at most. */
const MAX_CONVERSION_COLUMNS = 10;
const COLUMN_KEY = /^[a-z][a-z0-9_]{0,23}$/;

// The settings that name a table of the Marketing module, which `reads` asks for.
const READ_SETTINGS = ["results_table", "param_results_table", "briefs_table", "properties_table"];

const SETTINGS_FIELDS = [
  {
    name: "access_level",
    label: "The Cloud project's access level",
    type: "String",
    default: DEFAULTS.access_level,
    attributes: { options: Object.keys(ACCESS_LEVELS) },
    sublabel:
      "As the Google Ads API page of the agency's Google Cloud project shows it. Explorer allows 2,880 operations a day, Basic 15,000, Standard no limit; test reaches only test accounts. The module keeps under it",
  },
  {
    name: "login_customer_id",
    label: "Manager account's customer id",
    type: "String",
    sublabel:
      "The agency's Google Ads manager account, like 123-456-7890, through which the clients' accounts are reached. Empty when the service account was added to each client's account directly",
  },
  {
    name: "approver_roles",
    label: "Roles that may approve spending",
    type: "String",
    sublabel:
      "Role ids, with commas between, whose users may approve a launch and turn it on, besides admins. Empty: admins only",
  },
  {
    name: "conversion_columns",
    label: "Conversion actions kept as columns",
    type: "String",
    fieldview: "textarea",
    sublabel:
      "One per line, a column name and the conversion action's name in Google Ads with = between, like purchase = Purchase (Visits). Each gets two columns in the results by day, conv_purchase and conv_purchase_value. Name the actions Visits sends conversions to. At most 10",
  },
  {
    name: "visits_actions",
    label: "Conversion actions Visits sends to",
    type: "String",
    fieldview: "textarea",
    sublabel:
      "One action name per line, as in Google Ads. Each must be at every client account, of the kind Visits can send to (an import of conversions from clicks), and primary, and the module says when one is not. Empty: the actions kept as columns above",
  },
  {
    name: "conversion_window_days",
    label: "Days read again for late conversions",
    type: "Integer",
    default: DEFAULTS.conversion_window_days,
    attributes: { min: 1, max: MAX_WINDOW_DAYS },
    sublabel:
      "Google adds a conversion to the day of the click, up to the conversion action's window after it (30 days unless changed, 90 at most), so the results of these last days are read again daily. Make it the longest window of the accounts' actions",
  },
  {
    name: "backfill_months",
    label: "Months of results to fetch for a new account",
    type: "Integer",
    default: DEFAULTS.backfill_months,
    attributes: { min: 0, max: MAX_BACKFILL_MONTHS },
    sublabel: `How far back the results by day of a newly connected account are read, a week at a time. Google keeps daily results for ${MAX_BACKFILL_MONTHS} months; 0 reads only the days read again for late conversions`,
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
    name: "oauth_client_id",
    label: "OAuth client id",
    type: "String",
    sublabel:
      "Only for an agency whose Google organisation forbids service account keys and signs in as a person instead. Empty when a service account is used",
  },
  {
    name: "oauth_client_secret",
    label: "OAuth client secret",
    type: "String",
    fieldview: "password",
    sublabel: "Kept secret. Only with the OAuth client id above",
  },
  {
    name: "api_version",
    label: "Google Ads API version",
    type: "String",
    default: DEFAULTS.api_version,
    sublabel: `Like ${API_VERSION}. Change it only when this module's documentation says a newer one is supported`,
  },
  {
    name: "results_table",
    label: "Marketing results table",
    type: "String",
    default: DEFAULTS.results_table,
    sublabel: "The Marketing module's visits, conversions and revenue by day and ad. Read only",
  },
  {
    name: "param_results_table",
    label: "Marketing results by parameter table",
    type: "String",
    default: DEFAULTS.param_results_table,
    sublabel: "The same totals by other link parameters, such as a Performance Max asset group. Read only",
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
    name: "api_base_url",
    label: "Google Ads API address",
    type: "String",
    default: DEFAULTS.api_base_url,
    sublabel: "For tests only. Leave it as it is",
  },
  {
    name: "token_url",
    label: "Google OAuth token address",
    type: "String",
    default: DEFAULTS.token_url,
    sublabel: "For tests only. Leave it as it is",
  },
];

const configuration_workflow = () => ({
  steps: [{ name: "Google", form: { fields: SETTINGS_FIELDS } }],
});

const text = (value) => (typeof value === "string" ? value.trim() : typeof value === "number" ? String(value) : "");

/**
 * An address as the settings may have it: `https://` anywhere, or `http://` to this machine only
 * (a test's fake Google). No query, fragment or user. `hostOnly` refuses a path too (beyond a
 * trailing slash, which is dropped); the token address keeps its path. Anything else is an error
 * naming the setting; these values are not secret.
 */
function address(name, value, hostOnly) {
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
  if (url.search || url.hash || url.username || url.password) {
    throw new Error(`the setting ${name} must have no query, fragment or user name`);
  }
  if (hostOnly) {
    if (url.pathname !== "/" && url.pathname !== "") {
      throw new Error(`the setting ${name} must be a host only, like https://googleads.googleapis.com`);
    }
    return url.origin;
  }
  return url.origin + url.pathname;
}

/** A customer id as Google shows it (123-456-7890) or as the API takes it (1234567890): the latter. */
function customerId(name, value) {
  const raw = text(value);
  if (!raw) return "";
  const digits = raw.replace(/[-\s]/g, "");
  if (!/^\d{10}$/.test(digits)) {
    throw new Error(`the setting ${name} must be a Google Ads customer id of ten digits, like 123-456-7890`);
  }
  return digits;
}

/** Role ids, with commas or spaces between, as whole numbers above 1 (admins approve anyway). */
function roleIds(value) {
  const raw = text(value);
  if (!raw) return [];
  const ids = raw.split(/[\s,]+/).filter(Boolean).map((part) => {
    if (!/^\d{1,9}$/.test(part)) {
      throw new Error(`the setting approver_roles must be role ids with commas between, not ${JSON.stringify(part)}`);
    }
    return Number(part);
  });
  return [...new Set(ids.filter((id) => id > 1))].sort((a, b) => a - b);
}

/** A whole number setting within bounds; empty is its default. */
function wholeNumber(name, value, min, max) {
  const raw = text(value);
  if (!raw) return DEFAULTS[name];
  if (!/^\d{1,4}$/.test(raw) || Number(raw) < min || Number(raw) > max) {
    throw new Error(`the setting ${name} must be a whole number from ${min} to ${max}, not ${JSON.stringify(raw)}`);
  }
  return Number(raw);
}

/**
 * The conversion actions kept as columns: lines of `key = action name`, as `[{ key, action }]`.
 * The key makes the columns `conv_<key>` and `conv_<key>_value`, so it is lower case letters,
 * digits and underscores.
 */
function conversionColumns(value) {
  const out = [];
  for (const line of text(value).split(/\r?\n/)) {
    if (!line.trim()) continue;
    const at = line.indexOf("=");
    const key = (at < 0 ? "" : line.slice(0, at)).trim().toLowerCase();
    const action = (at < 0 ? "" : line.slice(at + 1)).trim();
    if (!COLUMN_KEY.test(key) || !action) {
      throw new Error(`the setting conversion_columns must have lines like purchase = Purchase (Visits), a column name of letters, digits and underscores; not ${JSON.stringify(line.trim())}`);
    }
    if (out.some((c) => c.key === key)) throw new Error(`the setting conversion_columns names the column ${key} twice`);
    out.push({ key, action });
  }
  if (out.length > MAX_CONVERSION_COLUMNS) throw new Error(`the setting conversion_columns may name at most ${MAX_CONVERSION_COLUMNS} actions`);
  return out;
}

/**
 * The settings with their defaults, checked. Throws, naming the setting, on a value that would
 * send calls somewhere other than meant. The secret is passed through and never echoed.
 */
function settingsOf(configuration) {
  const c = configuration || {};
  const pick = (name) => text(c[name]) || DEFAULTS[name];
  const api_version = pick("api_version");
  if (!/^v\d{1,3}$/.test(api_version)) {
    throw new Error(`the setting api_version must be like ${API_VERSION}, not ${JSON.stringify(api_version)}`);
  }
  const access_level = pick("access_level").toLowerCase();
  if (!Object.hasOwn(ACCESS_LEVELS, access_level)) {
    throw new Error(`the setting access_level must be one of ${Object.keys(ACCESS_LEVELS).join(", ")}, not ${JSON.stringify(access_level)}`);
  }
  const oauth_client_id = text(c.oauth_client_id);
  if (oauth_client_id && !/^[\w.-]+\.apps\.googleusercontent\.com$/.test(oauth_client_id)) {
    throw new Error("the setting oauth_client_id must be an OAuth client id, ending in .apps.googleusercontent.com");
  }
  return {
    api_base_url: address("api_base_url", pick("api_base_url"), true),
    token_url: address("token_url", pick("token_url"), false),
    api_version,
    access_level,
    daily_operations: ACCESS_LEVELS[access_level],
    login_customer_id: customerId("login_customer_id", c.login_customer_id),
    oauth_client_id,
    oauth_client_secret: typeof c.oauth_client_secret === "string" ? c.oauth_client_secret : "",
    approver_roles: roleIds(c.approver_roles),
    conversion_columns: conversionColumns(c.conversion_columns),
    visits_actions: visitsActions(c.visits_actions, c.conversion_columns),
    conversion_window_days: wholeNumber("conversion_window_days", c.conversion_window_days, 1, MAX_WINDOW_DAYS),
    backfill_months: wholeNumber("backfill_months", c.backfill_months, 0, MAX_BACKFILL_MONTHS),
    results_table: pick("results_table"),
    param_results_table: pick("param_results_table"),
    briefs_table: pick("briefs_table"),
    properties_table: pick("properties_table"),
    alert_trigger: text(c.alert_trigger),
    alert_email: text(c.alert_email),
  };
}

/** The conversion actions Visits sends to: a name a line, or else the actions kept as columns. */
function visitsActions(value, columns) {
  const names = [...new Set(text(value).split(/\r?\n/).map((l) => l.trim()).filter(Boolean))];
  if (names.length) return names;
  return [...new Set(conversionColumns(columns).map((c) => c.action))];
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

module.exports = {
  API_VERSION,
  API_SUNSETS,
  ACCESS_LEVELS,
  DEFAULTS,
  MAX_WINDOW_DAYS,
  MAX_BACKFILL_MONTHS,
  SETTINGS_FIELDS,
  configuration_workflow,
  settingsOf,
  conversionColumns,
  visitsActions,
  reads,
};
