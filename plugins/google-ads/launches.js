// **Launches** (TODO-google-ads GA8, GA9, GA10): a new Search campaign, its ad groups, responsive
// search ads, keywords, negatives and assets; a new Display campaign, its ad groups, responsive
// display ads and their targeting; a Performance Max campaign, its asset groups and their signals; or
// a Demand Gen campaign, its ad groups, picture and video ads and their audiences. Each is first a
// draft in the module's tables (`ga_launches`, `ga_launch_groups`, `ga_launch_ads`,
// `ga_launch_keywords`, `ga_launch_assets`, `ga_launch_targets`), checked before a person approves
// it and before anything is made at Google. What is particular to Display is in `display.js`, to
// Performance Max in `pmax.js`, to Demand Gen in `demandgen.js`. Video campaigns come later; app
// campaigns are refused (decision 3).
//
// Two things happen to a draft, both in the service `launches`:
//
// - **The module's own checks**, whenever the launch or one of its parts changes, and every few
//   minutes besides (a brief is another module's row, and may be published meanwhile). `review` is a
//   pure function of the rows. It fills each ad's final URL from its brief (`mk_briefs.live_url`),
//   sets Visits' final URL suffix (decision 10: always set, and publishing uses `suffixFor`, never
//   the row), holds the launch at draft while a brief is not published, and lists the problems,
//   errors and warnings, each naming the row and field it is about:
//   - Google's limits on a responsive search ad: 3 to 15 headlines of up to 30 characters, 2 to 4
//     descriptions of up to 90, paths of up to 15, every pinned position fillable, at most 3 ads in
//     an ad group. A character of Chinese, Japanese or Korean counts as two (Google's Help Center,
//     "About responsive search ads", read 9 December 2026). Pinning is allowed, and warned about.
//   - Keywords of up to 80 characters and 10 words, without the symbols Google refuses; negatives
//     of an ad group, of the campaign, and the agency's lists (`ga_negative_lists`).
//   - A keyword that matches **another client's brand terms** (GA8.5) is a warning: two of the
//     agency's clients should not bid against each other.
//   - The client's limits (GA8.7): the largest daily budget, and the most the campaign could spend
//     in each calendar month it runs in with what the client spent this month; the account's
//     currency; a schedule in the past; conversion bidding with no conversion action to bid on.
//   An error stops the launch being approved; nothing here calls Google.
// - **Check with Google** (GA8.6), when `check_requested` is ticked: the launch's pictures and
//   logos are uploaded to the account first (an upload spends nothing), then every operation that
//   would make the launch is sent in one `googleAds:mutate` with `validateOnly`, which creates
//   nothing. Google's errors and policy findings are written to the row each is about
//   (`google_problems`), matched by the operation they name. Google gives no ad strength before an
//   ad exists (v26: it is only a field of `ad_group_ad` and `asset_group`); it is read from the
//   mirror once the launch is made.
//
// What publishing will send (GA11) is built here, by `operationsOf`, so that what Google checked is
// what is made. The campaign, its ad groups and its ads are made `PAUSED` (decision 5).
//
// The service also answers targeting searches and applies brand safety (`targeting.js`), answers
// keyword searches: ideas, forecasts and reach (`planning.js`), makes the changes to what runs an
// admin asked an agent or the agency's screen for (`requests.js`, GA15.3, GA16.1), and takes the
// client portal's approvals and comments (`portal.js`, GA16.3).

"use strict";

const crypto = require("node:crypto");
const gads = require("./gads.js");
const gaql = require("./gaql.js");
const { settingsOf } = require("./settings.js");
const { fitFor } = require("./checks.js");
const { changeLog } = require("./changes.js");
const tracking = require("./tracking.js");
const display = require("./display.js");
const targeting = require("./targeting.js");
const planning = require("./planning.js");
const pmax = require("./pmax.js");
const demandgen = require("./demandgen.js");

const MINUTE_MS = 60 * 1000;
const ROWS = 1000;
/** How often every draft is reviewed (a brief may be published meanwhile), and how soon the service goes on. */
const INTERVAL_MS = 5 * MINUTE_MS;
const SOON_MS = 2000;
/** How long a check that Google asked to wait is left alone. */
const RETRY_MS = 5 * MINUTE_MS;
const iso = (ms) => new Date(ms).toISOString();
const said = (e) => (e && e.message) || String(e);
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered || e.nothing_done || e.waiting));
const has = (row, k) => row[k] !== null && row[k] !== undefined && row[k] !== "";
const join = (items, word = "and") => (items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} ${word} ${items[items.length - 1]}`);

/** The campaign types a launch may be, and Google's channel of each; Video is a later milestone. */
const TYPES = { search: "SEARCH", display: "DISPLAY", performance_max: "PERFORMANCE_MAX", demand_gen: "DEMAND_GEN" };
const LATER = { video: "Video" };
/** The bidding each type takes besides Search's four: Performance Max bids on conversions only, Demand Gen never by hand. */
const TYPE_BIDDING = {
  performance_max: ["MAXIMIZE_CONVERSIONS", "MAXIMIZE_CONVERSION_VALUE"],
  demand_gen: ["MAXIMIZE_CONVERSIONS", "MAXIMIZE_CONVERSION_VALUE", "MAXIMIZE_CLICKS"],
};
const TYPE_NAME = { search: "Search", display: "Display", performance_max: "Performance Max", demand_gen: "Demand Gen" };
const REFUSED = { app: "App campaigns are not launched here: every ad sends people to a landing page" };

const GOALS = ["sales", "leads", "traffic"];
/** The bidding a launch may have, and what each is at Google. */
const BIDDING = {
  MAXIMIZE_CONVERSIONS: "maximizeConversions",
  MAXIMIZE_CONVERSION_VALUE: "maximizeConversionValue",
  MAXIMIZE_CLICKS: "targetSpend",
  MANUAL_CPC: "manualCpc",
};
const CONVERSION_BIDDING = new Set(["MAXIMIZE_CONVERSIONS", "MAXIMIZE_CONVERSION_VALUE"]);
const MATCH_TYPES = ["EXACT", "PHRASE", "BROAD"];

/** Google's limits on a responsive search ad (v26, and the Help Center, read 9 December 2026). */
const RSA = {
  headlines: { what: "headline", min: 3, max: 15, width: 30, pins: 3 },
  descriptions: { what: "description", min: 2, max: 4, width: 90, pins: 2 },
  path: 15,
};
/** Enabled responsive search ads Google allows in one ad group. */
const ADS_PER_GROUP = 3;
/** A keyword's limits, and the symbols Google refuses in one. */
const KEYWORD = { chars: 80, words: 10, bad: /[!@%^*()={};~`<>?\\|,]/ };

/** Assets: the kinds, and Google's limits on their texts. */
const ASSET_KINDS = ["sitelink", "callout", "structured_snippet", "picture", "logo", "business_name"];
const ASSET_TEXT = { sitelink: 25, description: 35, callout: 25, snippet_value: 25, business_name: 25 };
const SNIPPET_VALUES = { min: 3, max: 10 };
/** Google's structured snippet headers (English; Google takes each language's own). */
const SNIPPET_HEADERS = [
  "Amenities", "Brands", "Courses", "Degree programs", "Destinations", "Featured hotels", "Insurance coverage",
  "Models", "Neighborhoods", "Service catalog", "Shows", "Styles", "Types",
];
/** The media library's shapes a Search picture or logo may be (`checks.js`), and Google's field for each. */
const PICTURE_SHAPES = ["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE"];
const LOGO_SHAPES = ["LOGO"];

const DAYS = ["MONDAY", "TUESDAY", "WEDNESDAY", "THURSDAY", "FRIDAY", "SATURDAY", "SUNDAY"];
/** Google charges a campaign at most its daily budget times this in a calendar month. */
const MONTH_DAYS = 30.4;

//
// Reading the rows
//

/** A JSON field's value, parsed when the database gave it as text (a plain text stays text). */
function json(value) {
  if (typeof value !== "string") return value ?? null;
  try {
    return JSON.parse(value);
  } catch {
    return value;
  }
}
const list = (value) => {
  const v = json(value);
  return Array.isArray(v) ? v : v === null || v === undefined || v === "" ? [] : [v];
};

const { textsOf } = display;

/** Whether a character is double width (Chinese, Japanese, Korean and their punctuation), which Google counts as two. */
function wide(cp) {
  return (
    (cp >= 0x1100 && cp <= 0x115f) || (cp >= 0x2e80 && cp <= 0xa4cf) || (cp >= 0xac00 && cp <= 0xd7a3) || (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe30 && cp <= 0xfe4f) || (cp >= 0xff00 && cp <= 0xff60) || (cp >= 0xffe0 && cp <= 0xffe6) || (cp >= 0x20000 && cp <= 0x3fffd)
  );
}
/** A text's length as Google counts it. */
function widthOf(s) {
  let n = 0;
  for (const ch of String(s)) n += wide(ch.codePointAt(0)) ? 2 : 1;
  return n;
}

/** A text's words, for comparing keywords and brand terms: lower case, letters and digits only. */
const wordsOf = (s) =>
  String(s || "")
    .toLowerCase()
    .normalize("NFKC")
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean);

/** One line of a negative keyword list, as Google writes it: `[exact]`, `"phrase"`, or broad. */
function keywordOf(line) {
  const s = String(line || "").trim();
  if (!s) return null;
  let m = /^\[(.*)\]$/.exec(s);
  if (m) return { text: m[1].trim(), match_type: "EXACT" };
  m = /^"(.*)"$/.exec(s);
  if (m) return { text: m[1].trim(), match_type: "PHRASE" };
  return { text: s, match_type: "BROAD" };
}
const keywordsOfList = (row) => String(row?.keywords || "").split(/\r?\n/).map(keywordOf).filter((k) => k && k.text);

/** A client's brand terms, each as its words. */
const brandTermsOf = (client) =>
  String(client?.brand_terms || "")
    .split(/\r?\n/)
    .map((t) => ({ term: t.trim(), words: wordsOf(t) }))
    .filter((t) => t.words.length);

/** Whether `words` contains `term` as consecutive words. */
function containsWords(words, term) {
  for (let i = 0; i + term.length <= words.length; i++) if (term.every((w, j) => words[i + j] === w)) return true;
  return false;
}

/**
 * The other clients whose brand terms a keyword matches (GA8.5): `[{ client, term }]`. A term
 * matches a keyword that contains its words in order ("acme running shoes" has "acme"). A keyword
 * that is only part of a term ("bakery", of "Roadrunner Bakery") is a common word, and not counted.
 */
function brandClashes(text, others) {
  const words = wordsOf(text);
  if (!words.length) return [];
  const out = [];
  for (const c of others) {
    for (const t of brandTermsOf(c)) {
      if (containsWords(words, t.words)) {
        out.push({ client: c, term: t.term });
        break;
      }
    }
  }
  return out;
}

/** What is wrong with a keyword's text, as messages (GA8.4). */
function keywordTextProblems(text) {
  const out = [];
  if (!text) return ["The keyword is empty"];
  if (text.length > KEYWORD.chars) out.push(`A keyword is at most ${KEYWORD.chars} characters; it is ${text.length}`);
  if (text.split(/\s+/).length > KEYWORD.words) out.push(`A keyword is at most ${KEYWORD.words} words`);
  const bad = text.match(new RegExp(KEYWORD.bad.source, "g"));
  if (bad) out.push(`Google takes none of ${join([...new Set(bad)].map((c) => `"${c}"`))} in a keyword`);
  if (/^["[]|["\]]$/.test(text)) out.push("Give the match type in its column, not with quotes or brackets");
  return out;
}

//
// Days (the account's) and money
//

const DAY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;
function validDay(s) {
  const m = DAY_RE.exec(String(s || ""));
  if (!m) return false;
  const d = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3]));
  return d.toISOString().slice(0, 10) === s;
}
const dayMs = (s) => Date.parse(`${s}T00:00:00Z`);
const addDays = (s, n) => new Date(dayMs(s) + n * 86400000).toISOString().slice(0, 10);
const daysFrom = (a, b) => Math.round((dayMs(b) - dayMs(a)) / 86400000);
const monthEnd = (s) => {
  const d = new Date(dayMs(s));
  return new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 0)).toISOString().slice(0, 10);
};
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const monthName = (m) => `${MONTHS[Number(m.slice(5, 7)) - 1]} ${m.slice(0, 4)}`;

/** An amount in micros as a person reads it: `12.50 GBP`. */
const money = (micros, currency) => `${(Number(micros) / 1e6).toLocaleString("en", { minimumFractionDigits: 2, maximumFractionDigits: 2 })} ${currency || ""}`.trim();

/**
 * The most a launch could spend in each calendar month it runs in, in micros: its daily budget for
 * each day of the month it may run, but never more than Google's monthly charge limit of 30.4 days'
 * worth. With no end, the month it starts and the next. `today` is the account's day.
 */
function spendByMonth(launch, today) {
  const daily = Number(launch.daily_budget_micros) || 0;
  let from = launch.start_date && validDay(launch.start_date) && launch.start_date > today ? launch.start_date : today;
  const end = launch.end_date && validDay(launch.end_date) ? launch.end_date : null;
  const out = [];
  for (let n = 0; n < 24; n++) {
    const last = monthEnd(from);
    const stop = end && end < last ? end : last;
    if (stop < from) break;
    const days = daysFrom(from, stop) + 1;
    out.push({ month: from.slice(0, 7), most: Math.round(daily * Math.min(days, MONTH_DAYS)) });
    if (end ? stop >= end : n >= 1) break;
    from = addDays(last, 1);
  }
  return out;
}

//
// Landing pages
//

/** Whether a brief's page is live: published, with its address. */
const briefLive = (brief) => !!brief && brief.status === "published" && !!brief.live_url;

/**
 * A row's final URL and whether its brief holds the launch: `{ url, held, error }`. A published
 * brief gives its live address, whatever the row had; a brief on its way holds the launch at draft;
 * a retired or refused one, or one that is not there, is an error.
 */
function landingOf(row, brief, briefsReadable = true) {
  if (!has(row, "brief")) return { url: row.final_url || null, held: null, error: null };
  if (!briefsReadable) return { url: row.final_url || null, held: null, error: "The Marketing module's briefs cannot be read: save this module's settings so it may" };
  if (!brief) return { url: row.final_url || null, held: null, error: `There is no brief ${row.brief}` };
  const name = brief.title ? `"${brief.title}"` : `${row.brief}`;
  if (briefLive(brief)) return { url: brief.live_url, held: null, error: null };
  if (brief.status === "retired" || brief.status === "refused") return { url: row.final_url || null, held: null, error: `The brief ${name} is ${brief.status}: choose another` };
  return { url: row.final_url || null, held: `The landing page of the brief ${name} is not published yet (${brief.status || "not sent"})`, error: null };
}

/** What is wrong with a final URL, or null. Visits' parameters come from the campaign's suffix. */
function landingProblem(url) {
  let u;
  try {
    u = new URL(url);
  } catch {
    return `The final URL is not an address: ${JSON.stringify(url)}`;
  }
  if (u.protocol !== "https:" && u.protocol !== "http:") return "The final URL must start with https://";
  const utm = [...u.searchParams.keys()].filter((k) => k.toLowerCase().startsWith("utm_"));
  if (utm.length) return `Take ${utm.join(", ")} out of the final URL: the campaign's suffix adds the parameters Visits counts ads by`;
  return null;
}

//
// The module's checks
//

/** What is wrong with a responsive search ad's texts and paths. `A(severity, field, message)` writes on its row. */
function searchAdProblems(ad, A) {
  const position = (what, n) => `${what === "headline" ? "headline" : "description"} position ${n}`;
  for (const field of ["headlines", "descriptions"]) {
    const r = RSA[field];
    const t = textsOf(ad[field]);
    if (t.length < r.min) A("error", field, `A responsive search ad needs at least ${r.min} ${r.what}s; it has ${t.length}`);
    if (t.length > r.max) A("error", field, `A responsive search ad has at most ${r.max} ${r.what}s; it has ${t.length}`);
    for (const x of t) if (widthOf(x.text) > r.width) A("error", field, `"${x.text}" is ${widthOf(x.text)} characters as Google counts them: a ${r.what} has at most ${r.width}`);
    const seen = new Set();
    for (const x of t) {
      const k = x.text.toLowerCase();
      if (seen.has(k)) A("error", field, `"${x.text}" is there twice: Google wants each ${r.what} once`);
      seen.add(k);
    }
    const pinned = t.filter((x) => x.pin !== null);
    const badPin = pinned.filter((x) => !(Number.isInteger(Number(x.pin)) && Number(x.pin) >= 1 && Number(x.pin) <= r.pins));
    if (badPin.length) A("error", field, `A ${r.what} is pinned to position 1${r.pins === 3 ? ", 2 or 3" : " or 2"}`);
    else if (pinned.length) {
      A("warning", field, `${pinned.length === 1 ? `A ${r.what} is` : `${pinned.length} ${r.what}s are`} pinned: Google has fewer ways to combine the ad, which lowers its ad strength`);
      // Every position must be fillable: by a pinned text, or by an unpinned one of its own.
      const free = t.length - pinned.length;
      const open = [];
      for (let n = 1; n <= r.pins; n++) if (!pinned.some((x) => Number(x.pin) === n)) open.push(n);
      // Google needs headlines 1 and 2 and description 1 at least; positions after are filled when they can be.
      const needed = open.filter((n) => n <= r.pins - 1);
      if (free < needed.length) A("error", field, `Not every position can be filled: ${join(needed.map((n) => position(r.what, n)))} ${needed.length === 1 ? "has" : "have"} no pinned ${r.what} and too few unpinned ones are left`);
    }
  }
  for (const k of ["path1", "path2"]) if (has(ad, k) && widthOf(ad[k]) > RSA.path) A("error", k, `A path is at most ${RSA.path} characters; "${ad[k]}" is ${widthOf(ad[k])}`);
  if (has(ad, "path2") && !has(ad, "path1")) A("error", "path2", "Path 2 needs path 1");
  for (const k of ["path1", "path2"]) if (has(ad, k) && /[\s/]/.test(ad[k])) A("error", k, "A path is one word, without spaces or slashes");
}

/**
 * Everything the module finds wrong with a launch, from its rows: `{ problems, held, urls, suffix,
 * version }`. `problems` are `{ severity: "error" | "warning", table, id, name, field, message }`;
 * `held` is why the launch cannot leave draft yet; `urls` is each ad's and sitelink's final URL as
 * it should be written (`ga_launch_ads:<id>`, `ga_launch_assets:<id>`). `model` is the launch and
 * what it names (`load`).
 */
function review(model) {
  const { launch, client, account, groups, ads, keywords, assets } = model;
  const problems = [];
  const at = (table, row) => (severity, field, message) => problems.push({ severity, table, id: row?.id ?? null, name: row?.name ?? row?.text ?? null, field, message });
  const L = at("ga_launches", launch);
  const err = (f, m) => L("error", f, m);
  const warn = (f, m) => L("warning", f, m);
  const today = model.today;

  // The kind of campaign.
  if (REFUSED[launch.type]) err("type", REFUSED[launch.type]);
  else if (LATER[launch.type]) err("type", `${LATER[launch.type]} launches come in a later version of the module: ${join(Object.keys(TYPES), "or")} for now`);
  else if (!TYPES[launch.type]) err("type", `The type must be ${join(Object.keys(TYPES), "or")}, not ${JSON.stringify(launch.type)}`);
  const isDisplay = launch.type === "display";
  const isPmax = launch.type === "performance_max";
  const isDemandGen = launch.type === "demand_gen";
  const isSearch = !isDisplay && !isPmax && !isDemandGen;
  const typeName = TYPE_NAME[launch.type] || "Search";
  const group = isPmax ? "asset group" : "ad group";
  const channel = TYPES[launch.type] || "SEARCH";

  // The client and its account.
  if (!client) err("client", "The launch has no client");
  if (!account) err("account", "The launch has no Google Ads account");
  else {
    const label = account.name || account.customer_id;
    if (client && account.client !== client.id) err("account", `The account ${label} is not ${client.name}'s`);
    if (account.is_manager) err("account", "A manager account has no campaigns of its own: choose a client account");
    if (account.reachable === false) err("account", "No connection reaches the account any more");
    if (account.status && account.status !== "ENABLED") err("account", `The account is ${account.status}`);
    if (!account.currency || !account.time_zone) err("account", "The account's currency and time zone are not known yet: wait for the health service to read them");
    // Visits' tagging (decision 10): auto-tagging gives the gclid that conversions are sent with.
    if (account.auto_tagging === false) err("account", "The account's auto-tagging is off, so Visits could not send its conversions: turn it on (Google ads tracking fixes)");
    else if (account.auto_tagging === null || account.auto_tagging === undefined) warn("account", "Whether the account's auto-tagging is on is not known yet");
    for (const p of tracking.templateProblems(account.tracking_url_template)) warn("account", `The account's tracking template ${p}`);
  }
  const suffix = tracking.suffixFor(channel);
  for (const p of tracking.launchProblems({ channel_type: channel, final_url_suffix: suffix })) err("final_url_suffix", `The campaign's ${p}`);

  // The goal and bidding.
  if (!has(launch, "goal")) err("goal", `Say what it is for: ${join(GOALS, "or")}`);
  else if (!GOALS.includes(launch.goal)) err("goal", `The goal is one of ${join(GOALS, "or")}`);
  const bidding = launch.bidding;
  if (!has(launch, "bidding")) err("bidding", `Choose the bidding: ${Object.keys(BIDDING).join(", ")}`);
  else if (!BIDDING[bidding]) err("bidding", `The bidding is one of ${Object.keys(BIDDING).join(", ")}`);
  else {
    const conv = CONVERSION_BIDDING.has(bidding);
    if (TYPE_BIDDING[launch.type] && !TYPE_BIDDING[launch.type].includes(bidding)) err("bidding", `A ${typeName} campaign bids with ${join(TYPE_BIDDING[launch.type], "or")}`);
    if (has(launch, "target_cpa_micros") && bidding !== "MAXIMIZE_CONVERSIONS") err("target_cpa_micros", "A target cost per conversion goes with MAXIMIZE_CONVERSIONS");
    if (has(launch, "target_roas") && bidding !== "MAXIMIZE_CONVERSION_VALUE") err("target_roas", "A target return on ad spend goes with MAXIMIZE_CONVERSION_VALUE");
    if (has(launch, "max_cpc_micros") && conv) err("max_cpc_micros", "A highest cost per click goes with MAXIMIZE_CLICKS or MANUAL_CPC");
    if (has(launch, "target_roas") && !(Number(launch.target_roas) > 0)) err("target_roas", "A target return on ad spend is more than nothing, like 4 for 400%");
    if (["sales", "leads"].includes(launch.goal) && !conv) warn("bidding", `A ${launch.goal === "sales" ? "sales" : "leads"} campaign that bids for clicks spends on visits that may not convert: MAXIMIZE_CONVERSIONS or MAXIMIZE_CONVERSION_VALUE bid on what Visits sends`);
    if (launch.goal === "traffic" && conv) warn("bidding", "A traffic campaign that bids on conversions is a sales or leads campaign: say so in its goal");
    if (client && has(launch, "target_cpa_micros") && has(client, "target_cpa_micros") && Number(launch.target_cpa_micros) > Number(client.target_cpa_micros)) {
      warn("target_cpa_micros", `The target cost per conversion is over ${client.name}'s target of ${money(client.target_cpa_micros, client.currency || account?.currency)}`);
    }
    if (client && has(launch, "target_roas") && has(client, "target_roas") && Number(launch.target_roas) < Number(client.target_roas)) {
      warn("target_roas", `The target return on ad spend is under ${client.name}'s target of ${client.target_roas}`);
    }
    // Conversion bidding needs a conversion action to bid on (GA7.4, GA8.7). A new campaign bids on
    // the account's primary actions, in the categories its default goals bid on.
    if (conv && account) {
      const fit = (model.actions || []).filter((a) => a.at_google !== false && a.status === "ENABLED" && a.primary_for_goal);
      if (!fit.length) err("bidding", "It bids on conversions, but the account has no enabled primary conversion action to bid on: make one primary, or bid for clicks");
      else if ((model.visitsActions || []).length && !fit.some((a) => model.visitsActions.includes(a.name))) {
        warn("bidding", `None of the actions Visits sends to is primary in the account, so it would bid on ${join(fit.slice(0, 3).map((a) => `"${a.name}"`))}${fit.length > 3 ? " and others" : ""}, which Visits does not send`);
      }
    }
  }

  // The budget.
  if (!has(launch, "daily_budget_micros")) err("daily_budget_micros", "The campaign needs a daily budget");
  else {
    const b = Number(launch.daily_budget_micros);
    if (!(Number.isInteger(b) && b > 0)) err("daily_budget_micros", "A budget is a whole number of micros, more than nothing");
    else if (b % 10000 !== 0) err("daily_budget_micros", "A budget is whole hundredths of the currency (micros ending in 0000)");
  }
  for (const k of ["target_cpa_micros", "max_cpc_micros"]) if (has(launch, k) && !(Number.isInteger(Number(launch[k])) && Number(launch[k]) > 0)) err(k, "An amount is a whole number of micros, more than nothing");

  // Networks, and who a launch reaches.
  if (isSearch) {
    if (launch.display_expansion) warn("display_expansion", "With display expansion on, the ads show on the Display Network too, where clicks convert differently");
  } else {
    const where = isDisplay ? "shows on the Display Network" : isPmax ? "shows across all of Google's channels" : "shows on YouTube, Discover, Gmail and the Display Network";
    if (launch.search_partners) err("search_partners", `Search partners are for Search launches: a ${typeName} launch ${where}`);
    if (launch.display_expansion) err("display_expansion", `Display expansion is for Search launches: a ${typeName} launch ${where}`);
  }
  if (!isDisplay && launch.optimized_targeting) err("optimized_targeting", "Optimised targeting is for Display launches");
  // Final URL expansion (GA10.1): off unless ticked, so every ad goes to the brief's page.
  if (isPmax && launch.final_url_expansion) warn("final_url_expansion", "Final URL expansion is on: Google may send people to other pages of the site than the brief's, and write ads from them");
  if (!isPmax && launch.final_url_expansion) err("final_url_expansion", "Final URL expansion is for Performance Max launches");
  if (!isDemandGen && list(launch.channels).length) err("channels", "Channels are for Demand Gen launches");

  // Where and when.
  const ids = (k) => list(launch[k]);
  const badIds = (k) => ids(k).filter((v) => !(Number.isInteger(Number(v)) && Number(v) > 0));
  if (!ids("locations").length) err("locations", "The campaign needs locations: Google's geo target constant ids, like [2826] for the United Kingdom");
  for (const k of ["locations", "excluded_locations", "languages"]) if (badIds(k).length) err(k, `Not Google's ids: ${badIds(k).map((v) => JSON.stringify(v)).join(", ")}`);
  const both = ids("locations").map(Number).filter((v) => ids("excluded_locations").map(Number).includes(v));
  if (both.length) err("excluded_locations", `Locations both targeted and excluded: ${both.join(", ")}`);
  if (!ids("languages").length) warn("languages", "No languages: the ads show to people of every language");
  if (!["presence", "presence_or_interest"].includes(launch.location_presence || "presence")) err("location_presence", "Locations mean presence, or presence_or_interest");
  if (has(launch, "start_date") && !validDay(launch.start_date)) err("start_date", "The start is a day, YYYY-MM-DD");
  else if (has(launch, "start_date") && launch.start_date < today && !has(launch, "resource_name")) err("start_date", "The launch starts in the past: give a later start, or none to start when it is turned on");
  if (has(launch, "end_date") && !validDay(launch.end_date)) err("end_date", "The end is a day, YYYY-MM-DD");
  else if (has(launch, "end_date") && launch.end_date < today) err("end_date", "The launch ends in the past");
  else if (has(launch, "end_date") && has(launch, "start_date") && validDay(launch.start_date) && launch.end_date < launch.start_date) err("end_date", "The launch ends before it starts");
  for (const s of list(launch.ad_schedule)) {
    const ok = s && DAYS.includes(String(s.day).toUpperCase()) && Number.isInteger(s.from) && Number.isInteger(s.to) && s.from >= 0 && s.to <= 24 && s.from < s.to;
    if (!ok) err("ad_schedule", `Not a time in the week: ${JSON.stringify(s)}. Give {"day": "MONDAY", "from": 9, "to": 17}, hours from 0 to 24`);
  }
  if (launch.eu_political_ads === null || launch.eu_political_ads === undefined) err("eu_political_ads", "Say whether it is political advertising aimed at the European Union: Google asks it of every new campaign");
  else if (launch.eu_political_ads) warn("eu_political_ads", "Political advertising aimed at the European Union: Google will not show it in the EU");

  // Negative keyword lists.
  if (isDisplay && list(launch.negative_lists).length) err("negative_lists", "Negative keyword lists are for Search launches: exclude a Display launch's audiences, topics and sites in its targeting, and sensitive content in the client's brand safety");
  else if (!isSearch && list(launch.negative_lists).length) err("negative_lists", `Negative keyword lists are for Search launches: keep a ${typeName} launch from sensitive content in the client's brand safety`);
  else for (const id of list(launch.negative_lists)) {
    const l = model.lists.get(Number(id));
    if (!l) err("negative_lists", `There is no negative keyword list ${id}`);
    else if (client && l.client !== null && l.client !== undefined && l.client !== client.id) err("negative_lists", `The negative keyword list "${l.name}" is another client's`);
    else if (!keywordsOfList(l).length) warn("negative_lists", `The negative keyword list "${l.name}" has no keywords`);
  }

  // The client's limits.
  problems.push(...limitsOf(model));

  // Ad groups.
  const held = [];
  const urls = new Map();
  if (!groups.length) err(null, `The launch needs an ${group}`);
  if (isPmax && groups.length > pmax.PMAX.asset_groups) err(null, `A Performance Max campaign has at most ${pmax.PMAX.asset_groups} asset groups; it has ${groups.length}`);
  const groupIds = new Set(groups.map((g) => g.id));
  const names = new Map();
  for (const g of groups) {
    const G = at("ga_launch_groups", g);
    const key = String(g.name || "").trim().toLowerCase();
    if (names.has(key)) G("error", "name", `Another ${group} of the launch is called "${g.name}": Google wants each name once in a campaign`);
    names.set(key, g.id);
    if (has(g, "max_cpc_micros") && bidding !== "MANUAL_CPC") G("warning", "max_cpc_micros", `An ${group}'s bid is used only with MANUAL_CPC`);
    if (bidding === "MANUAL_CPC" && !has(g, "max_cpc_micros") && !has(launch, "max_cpc_micros")) G("error", "max_cpc_micros", "With MANUAL_CPC, the ad group needs a bid, or the launch a highest cost per click");
    const mine = ads.filter((a) => a.group === g.id);
    if (isPmax) {
      if (mine.length !== 1) G("error", null, `An asset group's assets are one row of the launch's ads in it; it has ${mine.length}`);
    } else if (!mine.length) G("error", null, "The ad group needs an ad");
    if (isSearch && mine.length > ADS_PER_GROUP) G("error", null, `An ad group has at most ${ADS_PER_GROUP} responsive search ads`);
    if (isSearch && !keywords.some((k) => k.group === g.id && !k.negative)) G("error", null, "The ad group needs a keyword");
  }

  // Ads.
  for (const ad of ads) {
    const A = at("ga_launch_ads", ad);
    if (!groupIds.has(ad.group)) A("error", "group", `The ad needs one of the launch's ${group}s`);
    if (isDisplay) display.adProblems(ad, model, A, widthOf);
    else if (isPmax) pmax.adProblems(ad, model, A, widthOf);
    else if (isDemandGen) demandgen.adProblems(ad, model, A, widthOf);
    else searchAdProblems(ad, A);
    // Where it sends people.
    const brief = has(ad, "brief") ? model.briefs.get(String(ad.brief)) : null;
    const landing = landingOf(ad, brief, model.briefsReadable !== false);
    if (landing.error) A("error", "brief", landing.error);
    if (landing.held) held.push(landing.held);
    else if (!landing.url) A("error", "final_url", "The ad needs a final URL, or a brief to take it from");
    if (landing.url) {
      const p = landingProblem(landing.url);
      if (p) A("error", has(ad, "brief") ? "brief" : "final_url", p);
    }
    urls.set(`ga_launch_ads:${ad.id}`, landing.url);
  }

  // Targeting and signals, and brand safety (Display, Performance Max, Demand Gen; GA9.3, GA10.3).
  if (isDisplay) {
    display.targetProblems(model, at, groupIds);
    display.reachProblems(model, warn, at);
  } else if (isPmax) pmax.signalProblems(model, at, groupIds, display);
  else if (isDemandGen) demandgen.launchProblems(model, err, warn, at, groupIds, display);
  if (!isSearch) display.safetyProblems(model, warn);
  else for (const t of model.targets || []) at("ga_launch_targets", t)("error", "kind", "Audiences, topics and placements are for Display launches: a Search launch is targeted by its keywords");

  // Keywords and negatives.
  const others = model.otherClients || [];
  const seen = new Set();
  for (const k of keywords) {
    const K = at("ga_launch_keywords", k);
    if (!isSearch) {
      K("error", "text", isDisplay ? "A Display launch has no keywords here: it is targeted by audiences, topics and placements" : isPmax ? "A Performance Max launch has no keywords: give its asset groups search themes instead" : "A Demand Gen launch has no keywords: it is targeted by audiences");
      continue;
    }
    const text = String(k.text || "").trim();
    if (has(k, "group") && !groupIds.has(k.group)) K("error", "group", "The keyword's ad group is not one of the launch's");
    if (!has(k, "group") && !k.negative) K("error", "group", "A keyword belongs to an ad group; only a negative can be the whole campaign's");
    if (!MATCH_TYPES.includes(k.match_type)) K("error", "match_type", `The match type is ${join(MATCH_TYPES, "or")}`);
    for (const m of keywordTextProblems(text)) K("error", "text", m);
    if (has(k, "max_cpc_micros") && bidding !== "MANUAL_CPC") K("warning", "max_cpc_micros", "A keyword's bid is used only with MANUAL_CPC");
    const key = `${k.group ?? "campaign"}|${k.negative ? 1 : 0}|${k.match_type}|${text.toLowerCase()}`;
    if (seen.has(key)) K("warning", "text", "The same keyword is there twice");
    seen.add(key);
    if (!k.negative && text) {
      // GA8.5: two of the agency's clients should not bid against each other.
      for (const c of brandClashes(text, others)) K("warning", "text", `"${text}" matches ${c.client.name}'s brand term "${c.term}": two of the agency's clients would bid against each other`);
      const blockers = keywords.filter((n) => n.negative && (n.group === k.group || !has(n, "group")) && wordsOf(n.text).join(" ") === wordsOf(text).join(" "));
      if (blockers.length) K("warning", "text", `A negative of the same words keeps "${text}" from showing`);
    }
  }

  // Assets.
  const kinds = new Map();
  for (const a of assets) {
    const X = at("ga_launch_assets", a);
    if (isDisplay || isDemandGen) {
      X("error", "kind", `A ${typeName} launch's ads carry their business name, pictures and logos themselves: give them on the ad`);
      continue;
    }
    if (isPmax && !["sitelink", "callout", "structured_snippet"].includes(a.kind)) {
      X("error", "kind", "A Performance Max launch's business name, pictures and logos are its asset groups': give them on the asset group's row of the launch's ads");
      continue;
    }
    if (isPmax && has(a, "group")) X("error", "group", "A Performance Max launch's sitelinks, callouts and snippets are the campaign's: leave the group empty");
    if (has(a, "group") && !groupIds.has(a.group)) X("error", "group", "The asset's ad group is not one of the launch's");
    if (!ASSET_KINDS.includes(a.kind)) {
      X("error", "kind", `The kind is one of ${join(ASSET_KINDS, "or")}`);
      continue;
    }
    kinds.set(a.kind, (kinds.get(a.kind) || 0) + 1);
    const longer = (field, max, what) => {
      if (has(a, field) && widthOf(a[field]) > max) X("error", field, `${what} is at most ${max} characters; "${a[field]}" is ${widthOf(a[field])}`);
    };
    if (["sitelink", "callout", "business_name"].includes(a.kind) && !has(a, "text")) X("error", "text", `A ${a.kind.replace("_", " ")} needs its text`);
    if (a.kind === "sitelink") {
      longer("text", ASSET_TEXT.sitelink, "A sitelink's text");
      longer("description1", ASSET_TEXT.description, "A sitelink's line");
      longer("description2", ASSET_TEXT.description, "A sitelink's line");
      if (has(a, "description1") !== has(a, "description2")) X("error", has(a, "description1") ? "description2" : "description1", "A sitelink has both lines or neither");
      const brief = has(a, "brief") ? model.briefs.get(String(a.brief)) : null;
      const landing = landingOf(a, brief, model.briefsReadable !== false);
      if (landing.error) X("error", "brief", landing.error);
      if (landing.held) held.push(landing.held);
      else if (!landing.url) X("error", "final_url", "A sitelink needs a final URL, or a brief to take it from");
      if (landing.url) {
        const p = landingProblem(landing.url);
        if (p) X("error", has(a, "brief") ? "brief" : "final_url", p);
      }
      urls.set(`ga_launch_assets:${a.id}`, landing.url);
    } else if (a.kind === "callout") longer("text", ASSET_TEXT.callout, "A callout");
    else if (a.kind === "business_name") {
      longer("text", ASSET_TEXT.business_name, "A business name");
      if (has(a, "group")) X("error", "group", "The business name is the campaign's: leave the ad group empty");
    } else if (a.kind === "structured_snippet") {
      if (!SNIPPET_HEADERS.includes(a.header)) X("error", "header", `The header is one of Google's: ${SNIPPET_HEADERS.join(", ")}`);
      const values = list(a.snippet_values).map((v) => String(v).trim()).filter(Boolean);
      if (values.length < SNIPPET_VALUES.min || values.length > SNIPPET_VALUES.max) X("error", "snippet_values", `A structured snippet has ${SNIPPET_VALUES.min} to ${SNIPPET_VALUES.max} values; it has ${values.length}`);
      for (const v of values) if (widthOf(v) > ASSET_TEXT.snippet_value) X("error", "snippet_values", `A value is at most ${ASSET_TEXT.snippet_value} characters; "${v}" is ${widthOf(v)}`);
    } else {
      // A picture or logo of the media library.
      const m = has(a, "media") ? model.media.get(a.media) : null;
      if (!has(a, "media")) X("error", "media", `A ${a.kind} needs a file of the media library`);
      else if (!m) X("error", "media", `There is no file ${a.media} in the media library`);
      else {
        if (m.kind !== a.kind) X("error", "media", `${m.name} is a ${m.kind}, not a ${a.kind}`);
        if (client && m.client !== null && m.client !== undefined && m.client !== client.id) X("error", "media", `${m.name} is another client's`);
        const fit = fitFor(m, a.kind === "logo" ? LOGO_SHAPES : PICTURE_SHAPES);
        if (fit.refused) X("error", "media", `${m.name}: ${fit.refused}`);
        else if (fit.warning) X("warning", "media", `${m.name}: ${fit.warning}`);
      }
      if (a.kind === "logo" && has(a, "group")) X("error", "group", "The logo is the campaign's: leave the ad group empty");
    }
  }
  if (kinds.get("sitelink") === 1) warn(null, "Google shows sitelinks two at least: add another");
  if (kinds.get("callout") === 1) warn(null, "Google shows callouts two at least: add another");
  if ((kinds.get("business_name") || 0) > 1) err(null, "A campaign has one business name");
  if ((kinds.get("logo") || 0) > 1) err(null, "A campaign has one logo");

  // A launch made at Google (GA11): what approving it again does not send.
  if (has(launch, "resource_name")) {
    if (has(launch, "campaign_version") && launch.campaign_version !== campaignVersionOf(model)) {
      warn(null, "The campaign's own settings changed since it was made at Google: approving does not send them. Change its budget, end and targets with the actions (Set budget, Set end, Set target)");
    }
    if (isPmax) {
      for (const ad of ads) {
        if (has(ad, "resource_name") && has(ad, "published_version") && ad.published_version !== adVersionOf(ad, urls)) {
          at("ga_launch_ads", ad)("warning", null, "The asset group's assets changed since it was made at Google: approving does not send them; the asset group runs as it was made");
        }
      }
    }
  }

  const result = { problems, held: held.length ? [...new Set(held)].join("; ") : null, urls, suffix };
  // The sketch of each Display ad at Google's shapes (GA9.4): Google gives no preview of one.
  result.sketches = new Map(isDisplay ? ads.map((a) => [a.id, display.sketchOf(a, model)]) : []);
  result.version = versionOf(model, urls);
  return result;
}

/**
 * The client's limits (GA8.7): the currency, the largest daily budget, and the most the launch
 * could spend in each calendar month with what the client's accounts spent this month.
 */
function limitsOf(model) {
  const { launch, client, account } = model;
  const problems = [];
  const err = (field, message) => problems.push({ severity: "error", table: "ga_launches", id: launch.id ?? null, name: launch.name ?? null, field, message });
  const currency = account?.currency || null;
  if (!client || !currency) return problems;
  const limits = ["daily_budget_limit_micros", "monthly_spend_limit_micros"].filter((k) => has(client, k));
  if (!limits.length) return problems;
  if (!client.currency) {
    err("client", `${client.name}'s limits have no currency: give the client one`);
    return problems;
  }
  if (client.currency.toUpperCase() !== currency.toUpperCase()) {
    err("account", `${client.name}'s limits are in ${client.currency}, and the account spends ${currency}: the limits cannot be applied, so nothing may be launched from it`);
    return problems;
  }
  const daily = Number(launch.daily_budget_micros) || 0;
  if (has(client, "daily_budget_limit_micros") && daily > Number(client.daily_budget_limit_micros)) {
    err("daily_budget_micros", `The daily budget of ${money(daily, currency)} is over ${client.name}'s limit of ${money(client.daily_budget_limit_micros, currency)}`);
  }
  if (has(client, "monthly_spend_limit_micros") && daily > 0) {
    const limit = Number(client.monthly_spend_limit_micros);
    const thisMonth = model.today.slice(0, 7);
    for (const { month, most } of spendByMonth(launch, model.today)) {
      const spent = month === thisMonth ? Number(model.spentThisMonth) || 0 : 0;
      if (most + spent > limit) {
        err("daily_budget_micros", `In ${monthName(month)} the campaign could spend up to ${money(most, currency)}${spent ? `, and ${money(spent, currency)} has been spent already` : ""}: over ${client.name}'s monthly limit of ${money(limit, currency)}`);
      }
    }
  }
  return problems;
}

const errorsIn = (problems) => problems.filter((p) => p.severity === "error");

//
// The version a person approves (GA11)
//

const digest = (v) => crypto.createHash("sha256").update(JSON.stringify(v)).digest("hex").slice(0, 32);
const num = (v) => (v === null || v === undefined || v === "" ? null : Number(v));

/** What an exemption adds to a fingerprint: the policies it exempts, and why. */
const exemptionPart = (row) => {
  const e = exemptionOf(row);
  return e ? [e.reason || null, list(e.keys), list(e.topics)] : null;
};

/** The campaign's own settings, as a fingerprint covers them. */
function launchEntry(model) {
  const L = model.launch;
  return {
      name: L.name, client: num(L.client), account: num(L.account), type: L.type, goal: L.goal || null,
      daily_budget_micros: num(L.daily_budget_micros), bidding: L.bidding || null, target_cpa_micros: num(L.target_cpa_micros),
      target_roas: num(L.target_roas), max_cpc_micros: num(L.max_cpc_micros), search_partners: !!L.search_partners,
      display_expansion: !!L.display_expansion, locations: list(L.locations).map(Number), excluded_locations: list(L.excluded_locations).map(Number),
      location_presence: L.location_presence || "presence", languages: list(L.languages).map(Number), start_date: L.start_date || null,
      end_date: L.end_date || null, ad_schedule: list(L.ad_schedule), eu_political_ads: L.eu_political_ads ?? null,
      negative_lists: list(L.negative_lists).map(Number),
      lists: list(L.negative_lists).map((id) => keywordsOfList(model.lists.get(Number(id)))),
      optimized_targeting: !!L.optimized_targeting, final_url_expansion: !!L.final_url_expansion, channels: list(L.channels),
  };
}

/** An ad, as a fingerprint covers it. `url` is its final URL as reviewed. */
const adEntry = (a, url) => [
  a.id, num(a.group), textsOf(a.headlines), textsOf(a.descriptions), a.path1 || null, a.path2 || null, url ?? null,
  a.long_headline || null, a.business_name || null, a.call_to_action || null, list(a.pictures).map(Number), list(a.logos).map(Number), list(a.videos).map(Number),
  a.main_color || null, a.accent_color || null, textsOf(a.long_headlines), exemptionPart(a),
];

/** A fingerprint of one ad as it would be made: a change to it after it is made makes a new ad (GA11.6). */
const adVersionOf = (ad, urls) => digest(adEntry(ad, urls.get(`ga_launch_ads:${ad.id}`)));

/** A fingerprint of the campaign's own settings: changed after it is made, they are changed with the actions. */
const campaignVersionOf = (model) => digest(launchEntry(model));

/** A fingerprint of everything an approval covers. `urls` are the final URLs as reviewed. */
function versionOf(model, urls) {
  const { groups, ads, keywords, assets } = model;
  return digest({
    launch: launchEntry(model),
    groups: groups.map((g) => [g.id, g.name, num(g.max_cpc_micros)]),
    ads: ads.map((a) => adEntry(a, urls.get(`ga_launch_ads:${a.id}`))),
    keywords: keywords.map((k) => [k.id, num(k.group), k.text, k.match_type, !!k.negative, num(k.max_cpc_micros), exemptionPart(k)]),
    assets: assets.map((a) => [a.id, num(a.group), a.kind, a.text || null, a.description1 || null, a.description2 || null, a.header || null, list(a.snippet_values), num(a.media), urls.get(`ga_launch_assets:${a.id}`) ?? null]),
    targets: (model.targets || []).map((t) => [t.id, num(t.group), t.kind, t.google_id ?? null, t.url || null, t.name || null, list(t.members), !!t.negative]),
  });
}

//
// What is sent to Google (GA8.6, and GA11 publishes the same)
//

/** Google's dates of a launch: the account's day at its start, and the end of its last day. */
const startOf = (day) => `${day} 00:00:00`;
const endOf = (day) => `${day} 23:59:59`;

/** The bidding of a campaign, as Google's field and its value. */
function biddingOf(launch) {
  const field = BIDDING[launch.bidding];
  if (launch.bidding === "MAXIMIZE_CONVERSIONS") return [field, has(launch, "target_cpa_micros") ? { targetCpaMicros: String(launch.target_cpa_micros) } : {}];
  if (launch.bidding === "MAXIMIZE_CONVERSION_VALUE") return [field, has(launch, "target_roas") ? { targetRoas: Number(launch.target_roas) } : {}];
  if (launch.bidding === "MAXIMIZE_CLICKS") return [field, has(launch, "max_cpc_micros") ? { cpcBidCeilingMicros: String(launch.max_cpc_micros) } : {}];
  return [field, {}];
}

/**
 * Every operation that makes a launch, for one `googleAds:mutate`, with temporary resource names
 * (negative ids) linking them: `{ operations, about }`, `about[i]` being the row operation `i` is
 * of (`{ table, id }`), so that Google's errors can be written where they belong.
 *
 * `uploads` maps a media library id to its image asset at the account (`ga_media_uploads.asset_resource`).
 * `sharedSets` maps a negative list's name to the account's shared list of that name, when the
 * account has one (the mirror's): it is used as it is, and otherwise made from the module's list.
 * `videoAssets` maps a YouTube id to the account's video asset of it (the mirror's), made when there
 * is none. `customAudiences` maps a custom segment's targeting row to its custom audience at the
 * account: Google makes those with another service, so one without is left out, and listed in `left`.
 */
function operationsOf(model, reviewed, { uploads = new Map(), sharedSets = new Map(), videoAssets = new Map(), customAudiences = new Map() } = {}) {
  const { launch, account, groups, ads, keywords, assets } = model;
  const isDisplay = launch.type === "display";
  const isPmax = launch.type === "performance_max";
  const isDemandGen = launch.type === "demand_gen";
  const left = [];
  const cid = account.customer_id;
  let n = 0;
  const temp = (collection) => `customers/${cid}/${collection}/${-++n}`;
  const operations = [];
  const about = [];
  const add = (row, table, op) => {
    operations.push(exempted(row, op));
    about.push({ table, id: row?.id ?? null });
  };
  const L = (op) => add(launch, "ga_launches", op);

  const budget = temp("campaignBudgets");
  L({
    campaignBudgetOperation: {
      create: { resourceName: budget, name: `${launch.name} (launch ${launch.id})`, amountMicros: String(launch.daily_budget_micros), deliveryMethod: "STANDARD", period: "DAILY", explicitlyShared: false },
    },
  });
  const campaign = temp("campaigns");
  const [bidField, bidValue] = biddingOf(launch);
  const c = {
    resourceName: campaign,
    name: launch.name,
    status: "PAUSED",
    advertisingChannelType: TYPES[launch.type],
    campaignBudget: budget,
    geoTargetTypeSetting: { positiveGeoTargetType: launch.location_presence === "presence_or_interest" ? "PRESENCE_OR_INTEREST" : "PRESENCE", negativeGeoTargetType: "PRESENCE" },
    [bidField]: bidValue,
    finalUrlSuffix: reviewed.suffix,
    containsEuPoliticalAdvertising: launch.eu_political_ads ? "CONTAINS_EU_POLITICAL_ADVERTISING" : "DOES_NOT_CONTAIN_EU_POLITICAL_ADVERTISING",
  };
  // Search and Display say where they show; Performance Max and Demand Gen have fields of their own.
  if (isDisplay) c.networkSettings = { targetGoogleSearch: false, targetSearchNetwork: false, targetContentNetwork: true, targetPartnerSearchNetwork: false };
  else if (isPmax) Object.assign(c, pmax.campaignFields(launch));
  else if (isDemandGen) Object.assign(c, demandgen.campaignFields(launch));
  else c.networkSettings = { targetGoogleSearch: true, targetSearchNetwork: !!launch.search_partners, targetContentNetwork: !!launch.display_expansion, targetPartnerSearchNetwork: false };
  if (launch.bidding === "MANUAL_CPC") c.manualCpc = { enhancedCpcEnabled: false };
  if (launch.start_date) c.startDateTime = startOf(launch.start_date);
  if (launch.end_date) c.endDateTime = endOf(launch.end_date);
  L({ campaignOperation: { create: c } });

  // Where and when. A Demand Gen campaign's locations and languages are its ad groups' (upgraded targeting).
  const criterion = (body) => L({ campaignCriterionOperation: { create: { campaign, ...body } } });
  if (!isDemandGen) {
    for (const id of list(launch.locations)) criterion({ location: { geoTargetConstant: `geoTargetConstants/${Number(id)}` } });
    for (const id of list(launch.excluded_locations)) criterion({ negative: true, location: { geoTargetConstant: `geoTargetConstants/${Number(id)}` } });
    for (const id of list(launch.languages)) criterion({ language: { languageConstant: `languageConstants/${Number(id)}` } });
  }
  for (const s of list(launch.ad_schedule)) {
    criterion({ adSchedule: { dayOfWeek: String(s.day).toUpperCase(), startHour: s.from, startMinute: "ZERO", endHour: s.to, endMinute: "ZERO" } });
  }
  // The campaign's own negatives.
  for (const k of keywords.filter((k) => k.negative && !has(k, "group"))) {
    add(k, "ga_launch_keywords", { campaignCriterionOperation: { create: { campaign, negative: true, keyword: { text: k.text.trim(), matchType: k.match_type } } } });
  }
  // Negative keyword lists: the account's of the same name, or one made from the module's.
  for (const id of list(launch.negative_lists)) {
    const l = model.lists.get(Number(id));
    if (!l) continue;
    let set = sharedSets.get(l.name);
    if (!set) {
      set = temp("sharedSets");
      L({ sharedSetOperation: { create: { resourceName: set, name: l.name, type: "NEGATIVE_KEYWORDS" } } });
      for (const k of keywordsOfList(l)) L({ sharedCriterionOperation: { create: { sharedSet: set, keyword: { text: k.text, matchType: k.match_type } } } });
    }
    L({ campaignSharedSetOperation: { create: { campaign, sharedSet: set } } });
  }

  // Each YouTube video as the account's video asset: the one it has, or one made here, once.
  const videos = new Map(); // ga_videos id → its asset at the account
  const video = (row, id) => {
    const v = model.videos.get(id);
    if (!v) return null;
    if (!videos.has(id)) {
      let asset = videoAssets.get(v.youtube_id);
      if (!asset) {
        asset = temp("assets");
        add(row, "ga_launch_ads", { assetOperation: { create: { resourceName: asset, youtubeVideoAsset: { youtubeVideoId: v.youtube_id } } } });
      }
      videos.set(id, asset);
    }
    return videos.get(id);
  };

  // Performance Max's asset groups, or Demand Gen's ad groups, with all they hold.
  if (isPmax || isDemandGen) {
    const shared = { temp, add, campaign, customer: cid, uploads, video, customAudiences, left };
    (isPmax ? pmax : demandgen).groupOperations(model, reviewed, shared);
  }

  // Ad groups, their keywords and ads.
  const groupName = new Map();
  for (const g of isPmax || isDemandGen ? [] : groups) {
    const rn = temp("adGroups");
    groupName.set(g.id, rn);
    const body = { resourceName: rn, campaign, name: g.name, status: "PAUSED", type: isDisplay ? "DISPLAY_STANDARD" : "SEARCH_STANDARD" };
    if (isDisplay) body.optimizedTargetingEnabled = !!launch.optimized_targeting;
    const bid = has(g, "max_cpc_micros") ? g.max_cpc_micros : launch.bidding === "MANUAL_CPC" ? launch.max_cpc_micros : null;
    if (launch.bidding === "MANUAL_CPC" && bid !== null && bid !== undefined) body.cpcBidMicros = String(bid);
    add(g, "ga_launch_groups", { adGroupOperation: { create: body } });
  }
  for (const k of keywords.filter((k) => has(k, "group") && groupName.has(k.group))) {
    const body = { adGroup: groupName.get(k.group), status: "ENABLED", keyword: { text: k.text.trim(), matchType: k.match_type } };
    if (k.negative) body.negative = true;
    else if (launch.bidding === "MANUAL_CPC" && has(k, "max_cpc_micros")) body.cpcBidMicros = String(k.max_cpc_micros);
    add(k, "ga_launch_keywords", { adGroupCriterionOperation: { create: body } });
  }
  // A Display ad group's targeting.
  for (const t of (model.targets || []).filter((t) => groupName.has(t.group))) {
    const criterion = display.criterionOf(t, cid, customAudiences);
    if (!criterion) {
      left.push(t);
      continue;
    }
    add(t, "ga_launch_targets", { adGroupCriterionOperation: { create: { adGroup: groupName.get(t.group), status: "ENABLED", ...(t.negative ? { negative: true } : {}), ...criterion } } });
  }
  const pinOf = (field, pin) => (pin === null || pin === undefined ? {} : { pinnedField: `${field === "headlines" ? "HEADLINE" : "DESCRIPTION"}_${Number(pin)}` });
  for (const ad of ads.filter((a) => groupName.has(a.group))) {
    const url = reviewed.urls.get(`ga_launch_ads:${ad.id}`);
    if (isDisplay) {
      for (const id of list(ad.videos).map(Number)) video(ad, id);
      add(ad, "ga_launch_ads", { adGroupAdOperation: { create: { adGroup: groupName.get(ad.group), status: "PAUSED", ad: display.adOf(ad, model, url, uploads, videos) } } });
      continue;
    }
    const rsa = {
      headlines: textsOf(ad.headlines).map((t) => ({ text: t.text, ...pinOf("headlines", t.pin) })),
      descriptions: textsOf(ad.descriptions).map((t) => ({ text: t.text, ...pinOf("descriptions", t.pin) })),
    };
    if (has(ad, "path1")) rsa.path1 = ad.path1;
    if (has(ad, "path2")) rsa.path2 = ad.path2;
    add(ad, "ga_launch_ads", { adGroupAdOperation: { create: { adGroup: groupName.get(ad.group), status: "PAUSED", ad: { finalUrls: [url], responsiveSearchAd: rsa } } } });
  }

  // Assets, made and then linked to the campaign or an ad group.
  for (const a of assets) {
    let asset = null;
    let fieldType = null;
    if (a.kind === "sitelink") {
      asset = temp("assets");
      const s = { linkText: a.text };
      if (has(a, "description1")) Object.assign(s, { description1: a.description1, description2: a.description2 });
      add(a, "ga_launch_assets", { assetOperation: { create: { resourceName: asset, sitelinkAsset: s, finalUrls: [reviewed.urls.get(`ga_launch_assets:${a.id}`)] } } });
      fieldType = "SITELINK";
    } else if (a.kind === "callout") {
      asset = temp("assets");
      add(a, "ga_launch_assets", { assetOperation: { create: { resourceName: asset, calloutAsset: { calloutText: a.text } } } });
      fieldType = "CALLOUT";
    } else if (a.kind === "structured_snippet") {
      asset = temp("assets");
      add(a, "ga_launch_assets", { assetOperation: { create: { resourceName: asset, structuredSnippetAsset: { header: a.header, values: list(a.snippet_values).map((v) => String(v).trim()).filter(Boolean) } } } });
      fieldType = "STRUCTURED_SNIPPET";
    } else if (a.kind === "business_name") {
      asset = temp("assets");
      add(a, "ga_launch_assets", { assetOperation: { create: { resourceName: asset, textAsset: { text: a.text } } } });
      fieldType = "BUSINESS_NAME";
    } else if (a.kind === "picture" || a.kind === "logo") {
      asset = uploads.get(a.media) || null;
      fieldType = a.kind === "logo" ? "BUSINESS_LOGO" : "AD_IMAGE";
    }
    if (!asset) continue;
    if (has(a, "group") && groupName.has(a.group)) add(a, "ga_launch_assets", { adGroupAssetOperation: { create: { adGroup: groupName.get(a.group), asset, fieldType } } });
    else add(a, "ga_launch_assets", { campaignAssetOperation: { create: { campaign, asset, fieldType } } });
  }
  // Performance Max: every asset made comes before the first asset group, and so before every
  // link to one (Google's "Structure requests": otherwise the minimums are checked at the first link).
  if (isPmax) {
    const first = operations.findIndex((op) => op.assetGroupOperation);
    if (first >= 0) {
      const order = operations.map((_, i) => i);
      const made = order.filter((i) => i > first && operations[i].assetOperation);
      const rest = order.filter((i) => i >= first && !operations[i].assetOperation);
      const sorted = [...order.slice(0, first), ...made, ...rest];
      return { operations: sorted.map((i) => operations[i]), about: sorted.map((i) => about[i]), left };
    }
  }
  return { operations, about, left };
}

/**
 * A policy exemption a person asked for (GA11.4): `{ reason, keys: [{ policyName, violatingText }],
 * topics: [...], requested_by, requested_by_email, requested_at }`, or null.
 */
function exemptionOf(row) {
  const e = json(row?.exemption);
  return e && typeof e === "object" && !Array.isArray(e) && (list(e.keys).length || list(e.topics).length) ? e : null;
}

/**
 * An ad's or keyword's operation with the exemption asked for it: a keyword's
 * `exemptPolicyViolationKeys`, an ad's `policyValidationParameter` (v26).
 */
function exempted(row, op) {
  const e = exemptionOf(row);
  if (!e) return op;
  const keys = list(e.keys).map((k) => ({ policyName: k.policyName, ...(k.violatingText ? { violatingText: k.violatingText } : {}) }));
  if (op.adGroupCriterionOperation && keys.length) return { adGroupCriterionOperation: { ...op.adGroupCriterionOperation, exemptPolicyViolationKeys: keys } };
  if (op.adGroupAdOperation) {
    const p = {};
    if (list(e.topics).length) p.ignorablePolicyTopics = list(e.topics).map(String);
    if (keys.length) p.exemptPolicyViolationKeys = keys;
    return { adGroupAdOperation: { ...op.adGroupAdOperation, policyValidationParameter: p } };
  }
  return op;
}

/** One of Google's errors as it is kept on a row: its message, code and field, and the policy it found. */
function objection(e) {
  const out = { message: e.message, code: e.code };
  if (e.field) out.field = e.field;
  if (e.trigger) out.trigger = e.trigger;
  const p = e.policy;
  if (p) {
    // A policy finding (an ad): the topics Google found. A policy violation (a keyword): its name,
    // the text it is about, and whether an exemption may be asked for (a person's step, GA11).
    const topics = list(p.policyTopicEntries).map((t) => ({ topic: t.topic, type: t.type }));
    out.policy = topics.length
      ? { topics }
      : {
        name: p.externalPolicyName || p.key?.policyName || null,
        text: p.key?.violatingText || null,
        exemptible: !!p.isExemptible,
        // What an exemption names (GA11.4): the policy's key.
        ...(p.isExemptible && p.key?.policyName ? { key: p.key.policyName } : {}),
        ...(p.externalPolicyDescription ? { description: p.externalPolicyDescription } : {}),
      };
    const names = topics.length ? topics.map((t) => `${t.topic} (${t.type})`) : [out.policy.name].filter(Boolean);
    if (names.length) out.message = `${e.message} Policy: ${names.join(", ")}`;
  }
  return out;
}

//
// Reading a launch
//

async function allRows(table, where) {
  const out = [];
  let after = 0;
  for (;;) {
    const rows = await table.where({ ...where, id: { gt: after } }).orderBy("id").limit(ROWS).rows();
    out.push(...rows);
    if (rows.length < ROWS) return out;
    after = rows[rows.length - 1].id;
  }
}

/**
 * What the client's accounts in the account's currency have spent this month (`ga_campaign_days`,
 * GA5), in micros. The month is the account's.
 */
async function spentThisMonth(db, client, account, today) {
  if (!client || !account?.currency) return 0;
  const accounts = (await db.ga_accounts.where({ client: client.id }).limit(ROWS).rows()).filter((a) => (a.currency || "").toUpperCase() === account.currency.toUpperCase());
  let total = 0;
  for (const a of accounts) total += Number(await db.ga_campaign_days.where({ account: a.id, day: { gte: `${today.slice(0, 7)}-01` } }).sum("cost_micros")) || 0;
  return total;
}

/** A launch and everything it names, as `review` takes it. */
async function load(db, settings, launch, now) {
  const client = has(launch, "client") ? await db.ga_clients.where({ id: launch.client }).first() : null;
  const account = has(launch, "account") ? await db.ga_accounts.where({ id: launch.account }).first() : null;
  const of = { launch: launch.id };
  const groups = await allRows(db.ga_launch_groups, of);
  const ads = await allRows(db.ga_launch_ads, of);
  const keywords = await allRows(db.ga_launch_keywords, of);
  const assets = await allRows(db.ga_launch_assets, of);
  const targets = await allRows(db.ga_launch_targets, of);
  const media = new Map();
  const mediaIds = [...new Set([...assets.map((a) => a.media).filter((v) => v !== null && v !== undefined), ...display.mediaOf(ads)])];
  if (mediaIds.length) for (const m of await db.ga_media.where({ id: { in: mediaIds } }).limit(ROWS).rows()) media.set(m.id, m);
  const videos = new Map();
  const videoIds = [...new Set(ads.flatMap((a) => list(a.videos).map(Number)).filter(Number.isInteger))];
  if (videoIds.length) for (const v of await db.ga_videos.where({ id: { in: videoIds } }).limit(ROWS).rows()) videos.set(v.id, v);
  // Brand safety (GA9.3): the client's settings, and the account's own exclusions as the mirror has them.
  const safety = client ? await db.ga_brand_safety.where({ client: client.id }).first() : null;
  const exclusions = account ? await allRows(db.ga_account_exclusions, { account: account.id }) : [];
  const lists = new Map();
  const listIds = list(launch.negative_lists).map(Number).filter(Number.isInteger);
  if (listIds.length) for (const l of await db.ga_negative_lists.where({ id: { in: listIds } }).limit(ROWS).rows()) lists.set(l.id, l);
  const briefs = new Map();
  const briefTable = db[settings.briefs_table];
  const named = [...new Set([...ads, ...assets].map((r) => r.brief).filter((b) => b !== null && b !== undefined && b !== "").map(String))];
  if (briefTable) {
    for (const id of named) {
      const n = Number(id);
      briefs.set(id, Number.isInteger(n) ? await briefTable.where({ id: n }).first() : null);
    }
  }
  const actions = account ? (await allRows(db.ga_conversion_actions, { account: account.id })) : [];
  const otherClients = (await allRows(db.ga_clients, {})).filter((c) => (!client || c.id !== client.id) && c.brand_terms);
  let today;
  try {
    today = gaql.todayIn(account?.time_zone || "UTC", now);
  } catch {
    today = gaql.todayIn("UTC", now);
  }
  return {
    launch, client, account, groups, ads, keywords, assets, targets, media, videos, safety: safety || null, exclusions, lists, briefs,
    briefsReadable: !!briefTable || !named.length,
    actions,
    visitsActions: settings.visits_actions || [],
    otherClients,
    today,
    spentThisMonth: await spentThisMonth(db, client, account, today),
  };
}

/** The order problems are shown in: errors first, then by where they are. */
const RANK = { ga_launches: 0, ga_launch_groups: 1, ga_launch_ads: 2, ga_launch_targets: 3, ga_launch_keywords: 4, ga_launch_assets: 5 };
const sorted = (problems) =>
  [...problems].sort((a, b) => (a.severity === b.severity ? 0 : a.severity === "error" ? -1 : 1) || RANK[a.table] - RANK[b.table] || (a.id ?? 0) - (b.id ?? 0));

const same = (a, b) => JSON.stringify(json(a) ?? null) === JSON.stringify(b ?? null);

/**
 * The statuses a launch is reviewed in: before it is made at Google, and once made (paused or
 * running), since a new ad group, ad or keyword is approved and made like the first time (GA11).
 */
const REVIEWED = ["draft", "approved", "failed", "published", "live"];
/** The statuses Check with Google is for: before anything is made. */
const CHECKED = ["draft", "approved", "failed"];

/**
 * Review one launch: fill its final URLs and Visits' suffix, and write its problems, why it is held
 * and its version. A change after an approval takes the approval back. Answers the review.
 */
async function reviewLaunch(db, settings, launch, now) {
  const model = await load(db, settings, launch, now);
  const result = review(model);
  for (const [table, rows] of [["ga_launch_ads", model.ads], ["ga_launch_assets", model.assets.filter((a) => a.kind === "sitelink")]]) {
    for (const row of rows) {
      const want = result.urls.get(`${table}:${row.id}`) ?? null;
      if (has(row, "brief") && want && row.final_url !== want) await db[table].where({ id: row.id }).update({ final_url: want });
    }
  }
  for (const ad of model.ads) {
    const sketch = result.sketches.get(ad.id) ?? null;
    if (!same(ad.sketch, sketch)) await db.ga_launch_ads.where({ id: ad.id }).update({ sketch });
  }
  const problems = sorted(result.problems);
  const change = {};
  if (!same(launch.problems, problems)) change.problems = problems;
  if ((launch.held_because || null) !== result.held) change.held_because = result.held;
  if ((launch.version || null) !== result.version) change.version = result.version;
  if (launch.final_url_suffix !== result.suffix) change.final_url_suffix = result.suffix;
  // A change after an approval takes it back: a launch not made yet goes back to draft; one made at
  // Google keeps its status, and what is new waits for another approval.
  const UNAPPROVED = { approved_by: null, approved_by_email: null, approved_at: null, approved_version: null };
  if (launch.status === "approved" && launch.approved_version && launch.approved_version !== result.version) {
    Object.assign(change, { status: "draft", ...UNAPPROVED });
  }
  if (["published", "live"].includes(launch.status) && launch.approved_version && launch.approved_version !== launch.published_version && launch.approved_version !== result.version) {
    Object.assign(change, UNAPPROVED);
  }
  if (Object.keys(change).length) await db.ga_launches.where({ id: launch.id }).update(change);
  return { ...result, problems, model };
}

//
// Check with Google (GA8.6)
//

/** The launch's pictures and logos at its account: asked for when missing, `{ ready, waiting, failed }`. */
async function mediaAtAccount(db, model, now) {
  const { requestUpload } = require("./media.js");
  const ready = new Map();
  const failed = new Map();
  let waiting = 0;
  const wanted = [...model.assets.filter((a) => ["picture", "logo"].includes(a.kind)).map((a) => a.media), ...(model.launch.type !== "search" ? display.mediaOf(model.ads) : [])];
  for (const id of wanted) {
    if (!model.media.has(id) || ready.has(id) || failed.has(id)) continue;
    const up = await requestUpload(db, id, model.account.id, now);
    if (up.status === "ready" && up.asset_resource) ready.set(id, up.asset_resource);
    else if (up.status === "failed") failed.set(id, up.problem || "Its upload failed");
    else waiting += 1;
  }
  return { ready, waiting, failed };
}

/** The account's YouTube video assets, by YouTube id, as the mirror has them. */
async function videoAssetsOf(db, model) {
  const out = new Map();
  const wanted = [...model.videos.values()].map((v) => v.youtube_id).filter(Boolean);
  if (!wanted.length) return out;
  for (const a of await db.ga_assets.where({ account: model.account.id, youtube_video_id: { in: wanted } }).limit(ROWS).rows()) {
    if (a.at_google !== false && !out.has(a.youtube_video_id)) out.set(a.youtube_video_id, a.resource_name);
  }
  return out;
}

/** The account's negative keyword lists, by name, as the mirror has them. */
async function sharedSetsOf(db, account) {
  const out = new Map();
  for (const s of await allRows(db.ga_shared_sets, { account: account.id })) {
    if (s.at_google !== false && s.type === "NEGATIVE_KEYWORDS" && s.status !== "REMOVED") out.set(s.name, s.resource_name);
  }
  return out;
}

/**
 * Check a launch with Google: its pictures at the account, then every operation that would make it
 * with `validateOnly`. Google's objections go on the rows they concern. Answers `{ done }`: false
 * while pictures are on their way.
 */
async function checkLaunch(db, settings, launch, cfg, now) {
  const reviewed = await reviewLaunch(db, settings, launch, now);
  const { model } = reviewed;
  const finish = async (check_result, more = {}) => {
    await db.ga_launches.where({ id: launch.id }).update({ check_requested: false, checked_at: iso(now), check_result, ...more });
    return { done: true };
  };
  const errors = errorsIn(reviewed.problems);
  if (errors.length) return await finish(`Not sent to Google: the module found ${errors.length === 1 ? "a problem" : `${errors.length} problems`} to fix first (see Problems)`);
  if (reviewed.held) return await finish(`Not sent to Google: ${reviewed.held}`);
  if (!cfg) return await finish("Not sent to Google: the module does not read the account (it needs a client, an enabled connection, and to be open)");

  const media = await mediaAtAccount(db, model, now);
  if (media.waiting) {
    const check_result = `Waiting for ${media.waiting === 1 ? "a picture" : `${media.waiting} pictures`} to reach the account`;
    if (launch.check_result !== check_result) await db.ga_launches.where({ id: launch.id }).update({ check_result });
    return { done: false };
  }

  const found = new Map(); // "table:id" → objections
  const put = (table, id, o) => {
    const k = `${table}:${id}`;
    found.set(k, [...(found.get(k) || []), o]);
  };
  let count = 0;
  const didNotReach = (id) => `${model.media.get(id).name} did not reach the account: ${media.failed.get(id)}`;
  for (const a of model.assets) {
    if (media.failed.has(a.media)) {
      put("ga_launch_assets", a.id, { message: didNotReach(a.media) });
      count += 1;
    }
  }
  if (model.launch.type !== "search") {
    for (const ad of model.ads) {
      for (const id of display.mediaOf([ad]).filter((id) => media.failed.has(id))) {
        put("ga_launch_ads", ad.id, { message: didNotReach(id) });
        count += 1;
      }
    }
  }
  /** Google's objections to one request, each on the row its operation is of. */
  const objected = (e, about) => {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    const errs = e.errors && e.errors.length ? e.errors : [{ message: said(e), code: e.codes?.[0] || null }];
    for (const x of errs) {
      const row = x.operation !== null && x.operation !== undefined ? about[x.operation] : null;
      put(row ? row.table : "ga_launches", row ? row.id : launch.id, objection(x));
      count += 1;
    }
  };
  const opts = { validate_only: true, login: model.account.login_customer_id || null };

  const { operations, about, left } = operationsOf(model, reviewed, {
    uploads: media.ready,
    sharedSets: await sharedSetsOf(db, model.account),
    videoAssets: await videoAssetsOf(db, model),
  });
  try {
    await gads.mutate(model.account.customer_id, "googleAds", operations, cfg, opts);
  } catch (e) {
    objected(e, about);
  }
  // Custom segments are made with their own service, so they are checked on their own; their link to
  // the ad group cannot be checked before they exist, and is checked when the launch is published.
  if (left.length) {
    try {
      await gads.mutate(model.account.customer_id, "customAudiences", left.map((t) => display.customAudienceOf(t, model.launch)), cfg, opts);
    } catch (e) {
      objected(e, left.map((t) => ({ table: "ga_launch_targets", id: t.id })));
    }
  }

  // Every row's objections, written fresh (an empty list: Google found nothing).
  const rows = [
    ["ga_launch_groups", model.groups],
    ["ga_launch_ads", model.ads],
    ["ga_launch_targets", model.targets],
    ["ga_launch_keywords", model.keywords],
    ["ga_launch_assets", model.assets],
  ];
  for (const [table, list_] of rows) {
    for (const r of list_) {
      const want = found.get(`${table}:${r.id}`) || [];
      if (!same(r.google_problems, want)) await db[table].where({ id: r.id }).update({ google_problems: want });
    }
  }
  const policy = [...found.values()].flat().filter((o) => o.policy).length;
  const warnings = reviewed.problems.length;
  const sent = operations.length + left.length;
  const segments = left.length ? `; ${left.length === 1 ? "a custom segment was" : `${left.length} custom segments were`} checked on its own, and is linked to its ad group when published` : "";
  return await finish(
    count
      ? `Google objected to ${count === 1 ? "one thing" : `${count} things`}${policy ? `, ${policy === 1 ? "one of them a policy finding" : `${policy} of them policy findings`}` : ""}: see Google's objections on the launch and its parts${segments}`
      : `Google found nothing to object to in ${sent} operations${warnings ? ` (the module has ${warnings === 1 ? "a warning" : `${warnings} warnings`})` : ""}${segments}`,
    { google_problems: found.get(`ga_launches:${launch.id}`) || [] },
  );
}

//
// The service
//

/** The accounts the service may reach: a connection for each account the mirror reads, its writes logged. */
async function reachOf(db, settings, context) {
  const { conns, accounts } = await require("./sync.js").mirrored(db);
  const byId = new Map(accounts.map((a) => [a.id, a]));
  const cfg = (acct) =>
    acct && byId.has(acct.id)
      ? gads.connection(settings, conns.get(acct.connection).credentials, { ...context.extra, changes: changeLog(db, { who: "launches service", now: context.extra.now }) })
      : null;
  return { cfg, accounts: byId };
}

const newContext = (configuration, log, extra) => ({
  configuration, log, extra: extra || {}, dirty: new Set(), waits: new Map(), reviewedAt: null, catalogs: new Map(), planned: new Map(), stopped: () => false,
});

/** The tables the service watches, and the launch a change to each concerns. */
const WATCHED = [
  "ga_launches", "ga_launch_groups", "ga_launch_ads", "ga_launch_keywords", "ga_launch_assets", "ga_launch_targets", "ga_negative_lists",
  "ga_brand_safety", "ga_account_exclusions", "ga_targeting_searches", "ga_keyword_searches", "ga_requests", "ga_launch_reviews",
];
/** Tables whose change may concern any launch: every draft is reviewed again. */
const EVERY_LAUNCH = ["ga_negative_lists", "ga_brand_safety", "ga_account_exclusions"];

/** A change to a watched table by someone else: its launch is reviewed at the next pass. Answers whether it gives the service work. */
function heard(context, table, change) {
  if (change.own) return false;
  const row = change.row || change.old;
  if (!row) return false;
  if (table === "ga_launches") context.dirty.add(row.id);
  else if (EVERY_LAUNCH.includes(table)) context.reviewedAt = null;
  else if (table === "ga_targeting_searches" || table === "ga_keyword_searches" || table === "ga_requests") return row.status === "wanted";
  // The portal's approvals and comments (GA16.3): taken at the next pass.
  else if (table === "ga_launch_reviews") return row.status === "new" || row.status === null || row.status === undefined;
  else {
    if (has(row, "launch")) context.dirty.add(row.launch);
    if (change.old && has(change.old, "launch") && change.old.launch !== row.launch) context.dirty.add(change.old.launch);
  }
  return true;
}

/**
 * One pass: brand safety applied and targeting searches answered (`targeting.js`), keyword searches
 * answered (`planning.js`), the changes an admin asked an agent or the screen for made
 * (`requests.js`), the client portal's approvals and comments taken (`portal.js`), reviews, then
 * checks with Google. Answers `{ more }`: whether it stopped part way.
 */
async function pass(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const reach = await reachOf(db, settings, context);
  await targeting.checkSettings(db);
  // Applied first, so the reviews that follow see what was added.
  if ((await targeting.applyAll(db, context, reach, now)).more) return { more: true };
  if ((await targeting.answerSearches(db, context, reach, now)).more) return { more: true };
  // Keyword ideas, forecasts and reach (GA14, `planning.js`).
  if ((await planning.answerSearches(db, context, settings, reach, now)).more) return { more: true };
  // Changes to what runs an admin asked an agent for (GA15.3): an agent's tool has no credentials.
  await require("./requests.js").doSome(db, context, now);
  if (context.stopped()) return { more: true };
  // The client portal's approvals and comments (GA16.3): an approval reviews the launch itself.
  await require("./portal.js").doReviews(db, settings, context, now);
  if (context.stopped()) return { more: true };
  const full = context.reviewedAt === null || now - context.reviewedAt >= INTERVAL_MS;
  const ids = full ? (await db.ga_launches.where({ status: { in: REVIEWED } }).limit(ROWS).rows()).map((l) => l.id) : [...context.dirty];
  if (full) context.reviewedAt = now;
  context.dirty.clear();
  for (const id of ids) {
    if (context.stopped()) return { more: true };
    const launch = await db.ga_launches.where({ id }).first();
    if (!launch || !REVIEWED.includes(launch.status)) continue;
    try {
      await reviewLaunch(db, settings, launch, now);
    } catch (e) {
      context.log.error(`google-ads: could not review the launch ${launch.name}: ${said(e)}`);
    }
  }
  for (const launch of await db.ga_launches.where({ check_requested: true }).limit(ROWS).rows()) {
    if (context.stopped()) return { more: true };
    const key = `check:${launch.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    if (!CHECKED.includes(launch.status)) {
      await db.ga_launches.where({ id: launch.id }).update({ check_requested: false, check_result: `Not checked: the launch is ${launch.status}` });
      continue;
    }
    if (has(launch, "resource_name")) {
      await db.ga_launches.where({ id: launch.id }).update({ check_requested: false, check_result: "Not checked: part of it is made at Google already; what is left is checked by Google when it is published" });
      continue;
    }
    const account = has(launch, "account") ? await db.ga_accounts.where({ id: launch.account }).first() : null;
    try {
      const { done } = await checkLaunch(db, settings, launch, reach.cfg(account), now);
      if (done) context.waits.delete(key);
    } catch (e) {
      if (!passing(e)) {
        context.log.error(`google-ads: could not check the launch ${launch.name} with Google: ${said(e)}`);
        await db.ga_launches.where({ id: launch.id }).update({ check_requested: false, checked_at: iso(now), check_result: `The check failed: ${said(e)}` });
      } else {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ga_launches.where({ id: launch.id }).update({ check_result: `Waiting to go on: ${said(e)}` });
      }
    }
  }
  // Publishing what was approved, turning on, and launches past their end (GA11, `publish.js`).
  if ((await require("./publish.js").passPublish(db, context, settings, reach, now)).more) return { more: true };
  return { more: false };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `quota`, `now`). */
async function start(ctx, extra) {
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = newContext(ctx.configuration, ctx.log, extra);
  context.stopped = () => stopped;
  const schedule = (wait) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, wait);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    let more = false;
    try {
      more = (await pass(ctx.db, context, context.extra.now ? context.extra.now() : Date.now())).more;
    } catch (e) {
      ctx.log.error(`google-ads: launches: ${said(e)}`);
    }
    running = false;
    // Stopped part way, or changed meanwhile: soon. A check waiting for its pictures goes on at the
    // next pass, a minute later.
    schedule(more || again ? SOON_MS : MINUTE_MS);
  }
  if (typeof ctx.onTableChange === "function") {
    for (const table of WATCHED) {
      await ctx.onTableChange(table, (change) => {
        if (!heard(context, table, change)) return;
        if (running) again = true;
        else schedule(SOON_MS);
      });
    }
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = {
  REVIEWED,
  CHECKED,
  passing,
  said,
  json,
  list,
  money,
  validDay,
  allRows,
  spentThisMonth,
  mediaAtAccount,
  videoAssetsOf,
  sharedSetsOf,
  exemptionOf,
  adVersionOf,
  campaignVersionOf,
  TYPES,
  GOALS,
  BIDDING,
  MATCH_TYPES,
  RSA,
  ADS_PER_GROUP,
  KEYWORD,
  ASSET_KINDS,
  ASSET_TEXT,
  SNIPPET_HEADERS,
  MONTH_DAYS,
  widthOf,
  wordsOf,
  keywordOf,
  keywordTextProblems,
  brandClashes,
  spendByMonth,
  landingOf,
  landingProblem,
  review,
  limitsOf,
  errorsIn,
  sorted,
  versionOf,
  operationsOf,
  objection,
  load,
  reviewLaunch,
  checkLaunch,
  reachOf,
  newContext,
  heard,
  pass,
  start,
};
