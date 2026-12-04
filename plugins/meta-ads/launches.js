// **Launches** (TODO-meta-ads MA6): a new campaign, its ad sets and its ads, first a draft in the
// module's tables (`ma_launches`, `ma_launch_adsets`, `ma_launch_ads`), checked before a person
// approves it (MA7) and before anything is sent to Meta to run.
//
// Three things happen to a draft, all in the service `launches`:
//
// - **The module's own checks** (MA6.2, MA6.5), whenever a launch, one of its ad sets or one of its
//   ads changes, and every few minutes besides (a brief is another module's row, and may be
//   published meanwhile). `review` is a pure function of the rows: it fills each ad's landing
//   address from its brief (`mk_briefs.live_url`), sets the URL tags of decision 7 (which cannot be
//   removed: they are set again on every review, and publishing uses `URL_TAGS`, never the row),
//   holds the launch at draft while a brief is not published, and lists the problems, errors and
//   warnings, each naming the row and field it is about. The client's limits are checked here: the
//   largest daily budget, the most the launch could spend in each calendar month it runs in (with
//   what the client's accounts have spent this month), the currency, the schedule, and a sales or
//   leads ad set without its dataset. An error stops the launch being approved; nothing here calls
//   Meta.
// - **Check with Meta** (MA6.4), when `check_requested` is ticked. The launch's media is uploaded
//   to the ad account first (an upload spends nothing, and a creative names its pictures by the
//   account's hash). Then the campaign and each ad's creative are sent with `validate_only`, which
//   creates nothing, and each ad set's targeting and goal go to `delivery_estimate`, which refuses
//   what Meta would refuse in the ad set and says how many people it could reach (MA6.3). An ad set
//   or ad cannot itself be sent with `validate_only` before its campaign exists: Meta checks the
//   parent's id. Meta's objections are written to the row they concern (`meta_problems`), and each ad
//   gets Meta's preview in each of its placements (`/generatepreviews`).
// - **Targeting searches** (MA6.3, `targeting.js`).
//
// The same service publishes and turns on what an admin approved (`publish.js`), makes the
// changes to what runs that an admin asked an agent for (MA10.3, `requests.js`), and takes the
// approvals and comments of the client portal (MA11.3, `portal.js`).
//
// What publishing will send (MA7.3) is built here too, by `campaignParams`, `adsetParams` and
// `creativeParams`, so that what Meta checked is what is published; every one of them says `PAUSED`.

"use strict";

const crypto = require("node:crypto");
const graph = require("./graph.js");
const { settingsOf } = require("./settings.js");
const { fitFor, PLACEMENTS } = require("./checks.js");
const { changeLog } = require("./changes.js");
const { requestUpload } = require("./media.js");
const targeting = require("./targeting.js");
const { OBJECTIVES, SPECIAL_AD_CATEGORIES, MAX_TEXTS, MAX_MEDIA, EVENTS } = require("./tables.js");

const MINUTE_MS = 60 * 1000;
const DAY_MS = 24 * 60 * MINUTE_MS;
const iso = (ms) => new Date(ms).toISOString();
const ms = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.getTime() : Date.parse(v));

/** How often every draft is reviewed (a brief may be published meanwhile), and how soon the
 * service goes on when work is left. */
const INTERVAL_MS = 5 * MINUTE_MS;
const SOON_MS = 2000;
/** How long a check that Meta asked to wait is left alone. */
const RETRY_MS = 5 * MINUTE_MS;
const ROWS = 1000;

/**
 * The URL tags every ad carries (decision 7), as `docs/tutorial-visits.md` §4 gives them: Meta
 * fills in the campaign, ad set and ad, so the ad ids Visits counts are the mirror's.
 */
const URL_TAGS = "utm_source=facebook&utm_medium=paid&utm_campaign={{campaign.name}}&utm_id={{campaign.id}}&utm_term={{adset.id}}&utm_content={{ad.id}}";

/** The optimisation goals of each objective, its usual one first. */
const GOALS = {
  OUTCOME_AWARENESS: ["REACH", "IMPRESSIONS", "AD_RECALL_LIFT", "THRUPLAY"],
  OUTCOME_TRAFFIC: ["LANDING_PAGE_VIEWS", "LINK_CLICKS", "REACH", "IMPRESSIONS"],
  OUTCOME_ENGAGEMENT: ["POST_ENGAGEMENT", "THRUPLAY", "LINK_CLICKS", "LANDING_PAGE_VIEWS"],
  OUTCOME_LEADS: ["OFFSITE_CONVERSIONS", "LANDING_PAGE_VIEWS", "LINK_CLICKS"],
  OUTCOME_SALES: ["OFFSITE_CONVERSIONS", "VALUE", "LANDING_PAGE_VIEWS", "LINK_CLICKS"],
  OUTCOME_APP_PROMOTION: ["APP_INSTALLS"],
};

/** The objectives whose ad sets optimise for an event of the client's dataset (decision 8). */
const NEEDS_DATASET = new Set(["OUTCOME_SALES", "OUTCOME_LEADS"]);

/** The events an ad set may optimise for: the history's (`EVENTS`) and Meta's other standard ones. */
const CONVERSION_EVENTS = [
  ...EVENTS.map((e) => e.event),
  "ADD_PAYMENT_INFO", "ADD_TO_WISHLIST", "CONTACT", "CONTENT_VIEW", "CUSTOMIZE_PRODUCT", "DONATE", "FIND_LOCATION",
  "SCHEDULE", "SEARCH", "START_TRIAL", "SUBMIT_APPLICATION", "SUBSCRIBE",
];

const BID_STRATEGIES = ["LOWEST_COST_WITHOUT_CAP", "LOWEST_COST_WITH_BID_CAP", "COST_CAP", "LOWEST_COST_WITH_MIN_ROAS"];
/** The strategies an ad set needs a `bid_amount` for. */
const CAPPED = new Set(["LOWEST_COST_WITH_BID_CAP", "COST_CAP"]);

const CALLS_TO_ACTION = [
  "LEARN_MORE", "SHOP_NOW", "SIGN_UP", "SUBSCRIBE", "CONTACT_US", "APPLY_NOW", "BOOK_TRAVEL", "DOWNLOAD", "GET_OFFER",
  "GET_QUOTE", "ORDER_NOW", "BUY_NOW", "SEE_MORE", "WATCH_MORE", "DONATE_NOW", "NO_BUTTON",
];

/** Where each of the media library's placements (`checks.js`) is, in Meta's targeting. */
const PLACEMENT_POSITIONS = {
  feed: { facebook: ["feed"], instagram: ["stream"] },
  stories: { facebook: ["story"], instagram: ["story"] },
  reels: { facebook: ["facebook_reels"], instagram: ["reels"] },
  right_column: { facebook: ["right_hand_column"] },
  search: { facebook: ["search"], instagram: ["ig_search"] },
};

/** The previews made of an ad in each placement (`ad_format`); Instagram's only with an account. */
const PREVIEW_FORMATS = {
  feed: ["MOBILE_FEED_STANDARD", "DESKTOP_FEED_STANDARD", "INSTAGRAM_STANDARD"],
  stories: ["FACEBOOK_STORY_MOBILE", "INSTAGRAM_STORY"],
  reels: ["FACEBOOK_REELS_MOBILE", "INSTAGRAM_REELS"],
  right_column: ["RIGHT_COLUMN_STANDARD"],
  search: [],
};

/** Lengths past which Meta cuts a text off in most placements: a warning, not an error. */
const LONG = { primary: 125, headline: 40, description: 30 };

/** The currencies Meta counts in whole units (its "offset" 1); every other in hundredths. */
const WHOLE_UNITS = new Set(["CLP", "COP", "CRC", "HUF", "ISK", "IDR", "JPY", "KRW", "PYG", "TWD", "VND"]);
const unitsOf = (currency) => (WHOLE_UNITS.has(String(currency || "").toUpperCase()) ? 1 : 100);
/** An amount in the minor unit, as a person reads it: `1,234.50 EUR`. */
const money = (minor, currency) => {
  const units = unitsOf(currency);
  const n = Number(minor) / units;
  return `${n.toLocaleString("en", { minimumFractionDigits: units === 1 ? 0 : 2, maximumFractionDigits: units === 1 ? 0 : 2 })} ${currency || ""}`.trim();
};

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
const texts = (value) => list(value).map((t) => (typeof t === "string" ? t.trim() : t && typeof t.text === "string" ? t.text.trim() : "")).filter(Boolean);
const said = (e) => (e && e.message) || String(e);

//
// The landing address (MA6.2)
//

/** Whether a brief's page is live: published, with its address. */
const briefLive = (brief) => !!brief && brief.status === "published" && !!brief.live_url;

/**
 * An ad's landing address and whether its brief holds the launch: `{ url, held, error }`. A
 * published brief gives its live address, whatever the row had; a brief on its way holds the
 * launch at draft; a retired or refused one, or one that is not there, is an error.
 */
function landingOf(ad, brief, briefsReadable = true) {
  if (ad.brief === null || ad.brief === undefined || ad.brief === "") return { url: ad.landing_url || null, held: null, error: null };
  if (!briefsReadable) return { url: ad.landing_url || null, held: null, error: "The Marketing module's briefs cannot be read: save this module's settings so it may" };
  if (!brief) return { url: ad.landing_url || null, held: null, error: `There is no brief ${ad.brief}` };
  const name = brief.title ? `"${brief.title}"` : `${ad.brief}`;
  if (briefLive(brief)) return { url: brief.live_url, held: null, error: null };
  if (brief.status === "retired" || brief.status === "refused") return { url: ad.landing_url || null, held: null, error: `The brief ${name} is ${brief.status}: choose another` };
  return { url: ad.landing_url || null, held: `The landing page of the brief ${name} is not published yet (${brief.status || "not sent"})`, error: null };
}

/** What is wrong with a landing address, or null. The URL tags are added to it by Meta. */
function landingProblem(url) {
  let u;
  try {
    u = new URL(url);
  } catch {
    return `The landing address is not an address: ${JSON.stringify(url)}`;
  }
  if (u.protocol !== "https:") return "The landing address must be https://";
  const utm = [...u.searchParams.keys()].filter((k) => k.toLowerCase().startsWith("utm_"));
  if (utm.length) return `Take ${utm.join(", ")} out of the landing address: the module adds the URL tags Visits counts ads by`;
  return null;
}

//
// The module's checks (MA6.5)
//

/** The calendar month of a time, `2027-04`, and the time its next month starts. */
const monthOf = (t) => new Date(t).toISOString().slice(0, 7);
const nextMonth = (t) => {
  const d = new Date(t);
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 1);
};
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const monthName = (m) => `${MONTHS[Number(m.slice(5, 7)) - 1]} ${m.slice(0, 4)}`;

/** The first day of the month `now` is in, in a time zone (the ad account's), as `YYYY-MM-01`. */
function monthStart(now, timezone) {
  let day;
  try {
    day = new Intl.DateTimeFormat("en-CA", { timeZone: timezone || "UTC", year: "numeric", month: "2-digit", day: "2-digit" }).format(new Date(now));
  } catch {
    day = new Date(now).toISOString().slice(0, 10);
  }
  return `${day.slice(0, 7)}-01`;
}

/** The budgets of a launch: its daily budgets added up and its lifetime budgets added up. */
function budgetsOf(launch, adsets) {
  const holders = launch.budget_level === "campaign" ? [launch] : adsets;
  const sum = (k) => holders.reduce((n, h) => n + (Number(h[k]) > 0 ? Number(h[k]) : 0), 0);
  return { daily: sum("daily_budget"), lifetime: sum("lifetime_budget") };
}

/**
 * The most a launch could spend in each calendar month it runs in: its daily budgets for each day
 * of the month it may run (a day begun counts whole), and the whole of its lifetime budgets, which
 * Meta may spend in any one month of the schedule. With no end, the month it starts and the next,
 * which is a whole month. Months are UTC's: a day either side of a month's end is counted in both.
 */
function spendByMonth(launch, adsets, now) {
  const { daily, lifetime } = budgetsOf(launch, adsets);
  const start = Math.max(ms(launch.start_time) ?? now, now);
  const end = ms(launch.end_time);
  const out = [];
  let from = start;
  for (let n = 0; n < 24; n++) {
    const until = nextMonth(from);
    const stop = end === null ? until : Math.min(until, end);
    if (stop <= from) break;
    const days = Math.ceil((stop - from) / DAY_MS);
    out.push({ month: monthOf(from), most: daily * days + lifetime });
    if (end === null ? n >= 1 : stop >= end) break;
    from = until;
  }
  return out;
}

/**
 * Everything the module finds wrong with a launch, from its rows: `{ problems, held, ads }`.
 * `problems` are `{ severity: "error" | "warning", table, id, name, field, message }`; `held` is why
 * the launch cannot leave draft yet; `ads` is each ad's landing address and URL tags as they should
 * be written. `model` is the launch and what it names: `{ launch, client, account, adsets, ads,
 * media (id → ma_media), assets (id → ma_assets), briefs (id → brief, or null), briefsReadable,
 * spentThisMonth (the client's, in the account's currency's minor unit) }`.
 */
function review(model, now) {
  const { launch, client, account, adsets, ads } = model;
  const problems = [];
  const at = (table, row) => (severity, field, message) =>
    problems.push({ severity, table, id: row?.id ?? null, name: row?.name ?? null, field, message });
  const L = at("ma_launches", launch);
  const err = (f, m) => L("error", f, m);

  // The campaign.
  if (!OBJECTIVES.includes(launch.objective)) err("objective", `The objective must be one of Meta's: ${OBJECTIVES.join(", ")}`);
  else if (launch.objective === "OUTCOME_APP_PROMOTION") err("objective", "App promotion is not supported: a launch's ads send people to a landing page");
  const categories = list(launch.special_ad_categories);
  const unknown = categories.filter((c) => !SPECIAL_AD_CATEGORIES.includes(c));
  if (unknown.length) err("special_ad_categories", `Not one of Meta's special ad categories: ${unknown.join(", ")}`);

  // The client and its ad account.
  if (!client) err("client", "The launch has no client");
  if (!account) err("account", "The launch has no ad account");
  else {
    if (client && account.client !== client.id) err("account", `The ad account ${account.name || account.meta_id} is not ${client.name}'s`);
    if (account.reachable === false) err("account", "No connection reaches the ad account any more");
    if (account.status_code !== null && account.status_code !== undefined && Number(account.status_code) !== 1) {
      err("account", `The ad account is ${account.status || `in status ${account.status_code}`}${account.disable_reason ? ` (${account.disable_reason})` : ""}`);
    }
    if (!account.currency) err("account", "The ad account's currency is not known yet: wait for the health service to read it");
  }

  // The budget.
  const level = launch.budget_level;
  const has = (row, k) => row[k] !== null && row[k] !== undefined && row[k] !== "";
  const budgetProblems = (row, add, holderName) => {
    if (has(row, "daily_budget") && has(row, "lifetime_budget")) add("error", "daily_budget", `${holderName} has a daily and a lifetime budget: give it one`);
    else if (!has(row, "daily_budget") && !has(row, "lifetime_budget")) add("error", "daily_budget", `${holderName} needs a daily or a lifetime budget`);
    for (const k of ["daily_budget", "lifetime_budget"]) if (has(row, k) && !(Number.isInteger(Number(row[k])) && Number(row[k]) > 0)) add("error", k, "A budget is a whole number of cents, more than nothing");
    if (has(row, "lifetime_budget") && !launch.end_time) add("error", "end_time", "A lifetime budget needs the launch to have an end");
  };
  const strategyProblems = (row, add) => {
    if (!has(row, "bid_strategy")) return;
    if (!BID_STRATEGIES.includes(row.bid_strategy)) add("error", "bid_strategy", `The bid strategy must be one of ${BID_STRATEGIES.join(", ")}`);
    else if (row.bid_strategy === "LOWEST_COST_WITH_MIN_ROAS") add("error", "bid_strategy", "A minimum return on ad spend is not supported by launches yet");
  };
  if (level === "campaign") {
    budgetProblems(launch, L, "The campaign");
    strategyProblems(launch, L);
  } else if (level === "adset") {
    for (const k of ["daily_budget", "lifetime_budget", "bid_strategy"]) if (has(launch, k)) err(k, "The budget is on the ad sets: leave the campaign's empty, or put the budget on the campaign");
  } else err("budget_level", "The budget is on the campaign or on the ad sets");

  // The schedule.
  const start = ms(launch.start_time);
  const end = ms(launch.end_time);
  // A launch at Meta has started, or starts when it is turned on: its start is Meta's business now.
  if (!model.running && start !== null && start < now) err("start_time", "The launch starts in the past: give a later start, or none to start when it is turned on");
  if (end !== null && end <= now) err("end_time", "The launch ends in the past");
  else if (end !== null && start !== null && end <= start) err("end_time", "The launch ends before it starts");

  // Ad sets.
  if (!adsets.length) err(null, "The launch needs an ad set");
  const goalsOf = GOALS[launch.objective] || [];
  for (const s of adsets) {
    const S = at("ma_launch_adsets", s);
    if (level === "adset") {
      budgetProblems(s, S, `The ad set ${s.name}`);
      strategyProblems(s, S);
    } else if (level === "campaign" && (has(s, "daily_budget") || has(s, "lifetime_budget") || has(s, "bid_strategy"))) {
      S("error", "daily_budget", "The budget is on the campaign: leave the ad set's empty");
    }
    const strategy = level === "campaign" ? launch.bid_strategy : s.bid_strategy;
    if (CAPPED.has(strategy) && !(Number(s.bid_amount) > 0)) S("error", "bid_amount", `${strategy} needs the ad set's bid or cost cap`);
    const geo = json(s.locations);
    const places = geo && typeof geo === "object" ? ["countries", "regions", "cities", "zips", "geo_markets", "custom_locations", "country_groups"].filter((k) => list(geo[k]).length) : [];
    if (!places.length) S("error", "locations", 'The ad set needs locations, like {"countries": ["DK"]}');
    for (const k of ["age_min", "age_max"]) if (has(s, k) && !(Number.isInteger(Number(s[k])) && s[k] >= 18 && s[k] <= 65)) S("error", k, "Ages are from 18 to 65");
    if (has(s, "age_min") && has(s, "age_max") && Number(s.age_min) > Number(s.age_max)) S("error", "age_max", "The ages end before they start");
    const genders = list(s.genders);
    if (genders.some((g) => ![1, 2].includes(Number(g)))) S("error", "genders", "Genders are 1 (men) and 2 (women)");
    if (categories.length) {
      if (genders.length) S("error", "genders", "An ad in a special ad category cannot be shown to one gender only");
      if ((has(s, "age_min") && Number(s.age_min) !== 18) || (has(s, "age_max") && Number(s.age_max) !== 65)) S("error", "age_min", "An ad in a special ad category is shown to every age from 18 to 65");
    }
    const placements = list(s.placements);
    const bad = placements.filter((p) => !PLACEMENTS[p]);
    if (bad.length) S("error", "placements", `Not a placement: ${bad.join(", ")}. They are ${Object.keys(PLACEMENTS).join(", ")}, or none for Advantage+ placements`);
    if (has(s, "optimization_goal") && goalsOf.length && !goalsOf.includes(s.optimization_goal)) S("error", "optimization_goal", `${launch.objective} optimises for ${goalsOf.join(", ")}`);
    if (NEEDS_DATASET.has(launch.objective)) {
      const dataset = has(s, "dataset") ? model.assets.get(s.dataset) : null;
      if (!has(s, "dataset")) S("error", "dataset", `A ${launch.objective === "OUTCOME_SALES" ? "sales" : "leads"} ad set needs the client's dataset, the one Visits sends conversions to`);
      else if (!dataset || dataset.kind !== "dataset") S("error", "dataset", "That is not a dataset");
      else if (client && dataset.client !== client.id) S("error", "dataset", `The dataset ${dataset.name || dataset.meta_id} is not ${client.name}'s`);
      if (!has(s, "conversion_event")) S("error", "conversion_event", "Say which event of the dataset it optimises for, like PURCHASE");
      else if (!CONVERSION_EVENTS.includes(s.conversion_event)) S("error", "conversion_event", `Not one of Meta's standard events: ${s.conversion_event}`);
    }
    if (!ads.some((a) => a.adset === s.id)) S("error", null, "The ad set needs an ad");
  }

  // The client's limits. Once a launch runs at Meta, only its new ad sets are counted here (with
  // what has been spent); a change to what runs is checked by itself (`running.js`).
  if (!["published", "live"].includes(launch.status)) problems.push(...limitsOf(model, now));
  else if (level !== "campaign") problems.push(...limitsOf({ ...model, adsets: adsets.filter((s) => !s.meta_id) }, now));

  // Ads.
  const held = [];
  const out = new Map();
  const byId = new Map(adsets.map((s) => [s.id, s]));
  for (const ad of ads) {
    const A = at("ma_launch_ads", ad);
    const s = byId.get(ad.adset);
    if (!s) A("error", "adset", "The ad set is not one of the launch's");
    // The media.
    const ids = list(ad.media).map(Number);
    const files = ids.map((id) => model.media.get(id));
    if (!ids.length) A("error", "media", "The ad needs a picture or a film from the media library");
    else if (files.some((f) => !f)) A("error", "media", `Not in the media library: ${ids.filter((id, i) => !files[i]).join(", ")}`);
    else {
      const kinds = new Set(files.map((f) => f.kind));
      if (kinds.size > 1) A("error", "media", "An ad has pictures or a film, not both");
      else if (kinds.has("video") && files.length > 1) A("error", "media", "An ad has one film");
      else if (files.length > MAX_MEDIA) A("error", "media", `An ad has at most ${MAX_MEDIA} pictures`);
      for (const f of files) {
        if (client && f.client !== null && f.client !== undefined && f.client !== client.id) A("error", "media", `${f.name} is another client's`);
        const fit = fitFor(f, s ? list(s.placements).filter((p) => PLACEMENTS[p]) : []);
        if (fit.refused) A("error", "media", `${f.name}: ${fit.refused}`);
        else if (fit.warning) A("warning", "media", `${f.name}: ${fit.warning}`);
      }
    }
    // The texts.
    const kinds = { primary_texts: ["primary text", 1, LONG.primary], headlines: ["headline", 1, LONG.headline], descriptions: ["description", 0, LONG.description] };
    for (const [field, [what, least, long]] of Object.entries(kinds)) {
      const t = texts(ad[field]);
      if (t.length < least) A("error", field, `The ad needs a ${what}`);
      if (t.length > MAX_TEXTS) A("error", field, `An ad has at most ${MAX_TEXTS} ${what}s for Meta to combine`);
      const over = t.filter((x) => x.length > long);
      if (over.length) A("warning", field, `${over.length === 1 ? `A ${what} is` : `${over.length} ${what}s are`} longer than ${long} characters, and may be cut off`);
    }
    if (has(ad, "call_to_action") && !CALLS_TO_ACTION.includes(ad.call_to_action)) A("warning", "call_to_action", `${ad.call_to_action} is not a call to action the module knows; Meta may refuse it`);
    // The page and Instagram account.
    const page = has(ad, "page") ? model.assets.get(ad.page) : null;
    if (!has(ad, "page")) A("error", "page", "The ad needs the client's Facebook page to run as");
    else if (!page || page.kind !== "page") A("error", "page", "That is not a Facebook page");
    else if (client && page.client !== client.id) A("error", "page", `The page ${page.name || page.meta_id} is not ${client.name}'s`);
    if (has(ad, "instagram")) {
      const ig = model.assets.get(ad.instagram);
      if (!ig || ig.kind !== "instagram") A("error", "instagram", "That is not an Instagram account");
      else if (client && ig.client !== client.id) A("error", "instagram", `The Instagram account ${ig.name || ig.meta_id} is not ${client.name}'s`);
    }
    // Where it sends people.
    const brief = ad.brief !== null && ad.brief !== undefined && ad.brief !== "" ? model.briefs.get(String(ad.brief)) : null;
    const landing = landingOf(ad, brief, model.briefsReadable !== false);
    if (landing.error) A("error", "brief", landing.error);
    if (landing.held) held.push(landing.held);
    else if (!landing.url) A("error", "landing_url", "The ad needs a landing address, or a brief to take it from");
    if (landing.url) {
      const p = landingProblem(landing.url);
      if (p) A("error", landing.url === ad.landing_url && !brief ? "landing_url" : "brief", p);
    }
    out.set(ad.id, { landing_url: landing.url, url_tags: URL_TAGS });
  }

  // A launch at Meta: what is not there yet waits for an approval (MA7.5).
  if (model.running) {
    const pending = pendingOf(model, out);
    if (pending.count) L("warning", null, `${pending.count === 1 ? "A change is" : `${pending.count} changes are`} not at Meta yet (${pending.what.join(", ")}): approve the launch to publish ${pending.count === 1 ? "it" : "them"}`);
    for (const s of adsets) {
      if (s.meta_id && s.published_version && s.published_version !== adsetVersion(s)) {
        at("ma_launch_adsets", s)("warning", null, "Its targeting or goal changed after it was made at Meta, and is not sent: change its budget and end with the actions, or make a new ad set");
      }
    }
  }

  return { problems, held: held.length ? [...new Set(held)].join("; ") : null, ads: out, version: launchVersion(model, out) };
}

/**
 * The client's limits for a launch (MA6.5): the currency, the largest daily budget (and a lifetime
 * budget a day), and the most it could spend in each month with what is spent this month.
 */
function limitsOf(model, now) {
  const { launch, client, account, adsets } = model;
  const problems = [];
  const at = (table, row) => (severity, field, message) =>
    problems.push({ severity, table, id: row?.id ?? null, name: row?.name ?? null, field, message });
  const L = at("ma_launches", launch);
  const err = (f, m) => L("error", f, m);
  const currency = account?.currency || null;
  if (!client || !currency) return problems;
  const limits = ["daily_budget_limit", "monthly_spend_limit"].filter((k) => client[k] !== null && client[k] !== undefined);
  if (!limits.length) return problems;
  if (!client.currency) {
    err("client", `${client.name}'s limits have no currency: give the client one`);
    return problems;
  }
  if (client.currency.toUpperCase() !== currency.toUpperCase()) {
    err("account", `${client.name}'s limits are in ${client.currency}, and the ad account spends ${currency}: the limits cannot be applied, so nothing may be launched from it`);
    return problems;
  }
  const level = launch.budget_level;
  // A launch with no start starts when it is turned on: now, at the soonest.
  const from = Math.max(ms(launch.start_time) ?? now, now);
  const end = ms(launch.end_time);
  const holders = level === "campaign" ? [[launch, L, "The campaign"]] : adsets.map((s) => [s, at("ma_launch_adsets", s), `The ad set ${s.name}`]);
  if (client.daily_budget_limit !== null && client.daily_budget_limit !== undefined) {
    const limit = Number(client.daily_budget_limit);
    for (const [row, add, holderName] of holders) {
      if (Number(row.daily_budget) > limit) add("error", "daily_budget", `${holderName}'s daily budget of ${money(row.daily_budget, currency)} is over ${client.name}'s limit of ${money(limit, currency)}`);
      if (Number(row.lifetime_budget) > 0 && end !== null && end > from) {
        const perDay = Number(row.lifetime_budget) / Math.max(1, (end - from) / DAY_MS);
        if (perDay > limit) add("error", "lifetime_budget", `${holderName}'s lifetime budget comes to ${money(Math.round(perDay), currency)} a day, over ${client.name}'s daily limit of ${money(limit, currency)}`);
      }
    }
  }
  if (client.monthly_spend_limit !== null && client.monthly_spend_limit !== undefined) {
    const limit = Number(client.monthly_spend_limit);
    const thisMonth = monthOf(now);
    for (const { month, most } of spendByMonth(launch, adsets, now)) {
      const spent = month === thisMonth ? Number(model.spentThisMonth) || 0 : 0;
      if (most + spent > limit) {
        err(level === "campaign" ? "daily_budget" : null,
          `In ${monthName(month)} the launch could spend up to ${money(most, currency)}${spent ? `, and ${money(spent, currency)} has been spent already` : ""}: over ${client.name}'s monthly limit of ${money(limit, currency)}`);
      }
    }
  }
return problems;
}

const errorsIn = (problems) => problems.filter((p) => p.severity === "error");

//
// Fingerprints (MA7.2, MA7.5): what was approved, and what each part was made at Meta as
//

const digest = (v) => crypto.createHash("sha256").update(JSON.stringify(v)).digest("hex").slice(0, 32);
const num = (v) => (v === null || v === undefined || v === "" ? null : Number(v));

/** An ad set's targeting and goal: what cannot be changed once it is at Meta (its budget, bid and
 * end can, with the actions). */
const adsetVersion = (s) =>
  digest({
    locations: json(s.locations) ?? null,
    age_min: num(s.age_min),
    age_max: num(s.age_max),
    genders: list(s.genders).map(Number),
    interests: list(s.interests),
    advantage_audience: s.advantage_audience !== false,
    placements: list(s.placements),
    optimization_goal: s.optimization_goal || null,
    dataset: num(s.dataset),
    conversion_event: s.conversion_event || null,
  });

/** What an ad shows and where it sends people: a change to it, once the ad is at Meta, makes a new
 * ad (Meta does not change a creative). Its name is not part of it. */
const adVersion = (ad, landing_url) =>
  digest({
    adset: num(ad.adset),
    media: list(ad.media).map(Number),
    primary_texts: texts(ad.primary_texts),
    headlines: texts(ad.headlines),
    descriptions: texts(ad.descriptions),
    call_to_action: ad.call_to_action || "LEARN_MORE",
    page: num(ad.page),
    instagram: num(ad.instagram),
    landing_url: landing_url || null,
  });

/** Everything a person approves of a launch. `landing` is each ad's landing address, as reviewed. */
function launchVersion(model, landing) {
  const { launch, adsets, ads } = model;
  return digest({
    launch: {
      name: launch.name,
      client: num(launch.client),
      account: num(launch.account),
      objective: launch.objective,
      special_ad_categories: list(launch.special_ad_categories),
      budget_level: launch.budget_level,
      daily_budget: num(launch.daily_budget),
      lifetime_budget: num(launch.lifetime_budget),
      bid_strategy: launch.bid_strategy || null,
      start_time: ms(launch.start_time),
      end_time: ms(launch.end_time),
    },
    adsets: adsets.map((s) => ({ id: s.id, name: s.name, v: adsetVersion(s), daily_budget: num(s.daily_budget), lifetime_budget: num(s.lifetime_budget), bid_strategy: s.bid_strategy || null, bid_amount: num(s.bid_amount) })),
    ads: ads.map((a) => ({ id: a.id, name: a.name, v: adVersion(a, landing.get(a.id)?.landing_url ?? a.landing_url) })),
  });
}

/** What of a launch at Meta is not there yet: new ad sets, new ads, and ads whose text or media changed. */
function pendingOf(model, landing) {
  const what = [];
  const newSets = model.adsets.filter((s) => !s.meta_id).length;
  const newAds = model.ads.filter((a) => !a.meta_id).length;
  const changed = model.ads.filter((a) => a.meta_id && a.published_version !== adVersion(a, landing.get(a.id)?.landing_url ?? a.landing_url)).length;
  if (newSets) what.push(newSets === 1 ? "a new ad set" : `${newSets} new ad sets`);
  if (newAds) what.push(newAds === 1 ? "a new ad" : `${newAds} new ads`);
  if (changed) what.push(changed === 1 ? "a changed ad" : `${changed} changed ads`);
  return { count: newSets + newAds + changed, what };
}

//
// What is sent to Meta (MA6.4, and MA7.3 publishes the same)
//

/** The campaign of a launch, `POST /act_<id>/campaigns`. Always paused. */
function campaignParams(launch) {
  const p = {
    name: launch.name,
    objective: launch.objective,
    status: "PAUSED",
    buying_type: "AUCTION",
    special_ad_categories: list(launch.special_ad_categories),
  };
  if (launch.budget_level === "campaign") {
    if (launch.daily_budget) p.daily_budget = Number(launch.daily_budget);
    if (launch.lifetime_budget) p.lifetime_budget = Number(launch.lifetime_budget);
    p.bid_strategy = launch.bid_strategy || "LOWEST_COST_WITHOUT_CAP";
  } else {
    // Meta asks, of a campaign whose ad sets have the budgets, whether they may share it.
    p.is_adset_budget_sharing_enabled = false;
  }
  return p;
}

/** Meta's targeting of a launch's ad set. */
function targetingOf(s) {
  const t = { geo_locations: json(s.locations) || {} };
  if (s.age_min !== null && s.age_min !== undefined) t.age_min = Number(s.age_min);
  if (s.age_max !== null && s.age_max !== undefined) t.age_max = Number(s.age_max);
  const genders = list(s.genders).map(Number);
  if (genders.length) t.genders = genders;
  const interests = list(s.interests).filter((i) => i && i.id).map((i) => ({ id: String(i.id), ...(i.name ? { name: i.name } : {}) }));
  if (interests.length) t.flexible_spec = [{ interests }];
  t.targeting_automation = { advantage_audience: s.advantage_audience === false ? 0 : 1 };
  const placements = list(s.placements).filter((p) => PLACEMENT_POSITIONS[p]);
  if (placements.length) {
    const fb = [...new Set(placements.flatMap((p) => PLACEMENT_POSITIONS[p].facebook || []))];
    const ig = [...new Set(placements.flatMap((p) => PLACEMENT_POSITIONS[p].instagram || []))];
    t.publisher_platforms = [...(fb.length ? ["facebook"] : []), ...(ig.length ? ["instagram"] : [])];
    if (fb.length) t.facebook_positions = fb;
    if (ig.length) t.instagram_positions = ig;
  }
  return t;
}

/** The goal an ad set optimises for: its own, or its objective's usual one. */
const goalOf = (launch, s) => s.optimization_goal || (GOALS[launch.objective] || [])[0] || null;

/** What a sales or leads ad set optimises for: the dataset's event. */
function promotedObject(launch, s, assets) {
  if (!NEEDS_DATASET.has(launch.objective)) return null;
  const dataset = assets.get(s.dataset);
  return dataset ? { pixel_id: String(dataset.meta_id), custom_event_type: s.conversion_event } : null;
}

/** A launch's ad set, `POST /act_<id>/adsets`, in the campaign `campaignId`. Always paused. */
function adsetParams(launch, s, campaignId, assets) {
  const p = {
    name: s.name,
    campaign_id: campaignId,
    status: "PAUSED",
    billing_event: "IMPRESSIONS",
    optimization_goal: goalOf(launch, s),
    targeting: targetingOf(s),
  };
  if (["OUTCOME_TRAFFIC", "OUTCOME_SALES", "OUTCOME_LEADS"].includes(launch.objective)) p.destination_type = "WEBSITE";
  const promoted = promotedObject(launch, s, assets);
  if (promoted) p.promoted_object = promoted;
  if (launch.budget_level !== "campaign") {
    if (s.daily_budget) p.daily_budget = Number(s.daily_budget);
    if (s.lifetime_budget) p.lifetime_budget = Number(s.lifetime_budget);
    p.bid_strategy = s.bid_strategy || "LOWEST_COST_WITHOUT_CAP";
  }
  if (s.bid_amount) p.bid_amount = Number(s.bid_amount);
  if (launch.start_time) p.start_time = new Date(ms(launch.start_time)).toISOString();
  if (launch.end_time) p.end_time = new Date(ms(launch.end_time)).toISOString();
  return p;
}

/**
 * An ad's creative, `POST /act_<id>/adcreatives`. `media` are the ad's library rows, each with
 * `upload` (its `ma_media_uploads` row at the account: the image hash or video id, a film's
 * stills). One picture or film and one of each text is a plain link ad; more is an asset feed,
 * for Meta to combine. The URL tags are always `URL_TAGS` (decision 7), whatever the row says.
 */
function creativeParams(ad, { media, page, instagram, landing_url }) {
  const bodies = texts(ad.primary_texts);
  const titles = texts(ad.headlines);
  const descriptions = texts(ad.descriptions);
  const cta = ad.call_to_action || "LEARN_MORE";
  const spec = { page_id: String(page.meta_id) };
  if (instagram) spec.instagram_user_id = String(instagram.meta_id);
  const video = media[0]?.kind === "video";
  const still = (m) => {
    const thumbs = list(m.upload?.thumbnails);
    return (thumbs.find((t) => t.is_preferred) || thumbs[0])?.uri || null;
  };
  const p = { name: ad.name, url_tags: URL_TAGS };
  if (media.length === 1 && bodies.length <= 1 && titles.length <= 1 && descriptions.length <= 1) {
    if (video) {
      spec.video_data = {
        video_id: String(media[0].upload.video_id),
        ...(still(media[0]) ? { image_url: still(media[0]) } : {}),
        ...(bodies[0] ? { message: bodies[0] } : {}),
        ...(titles[0] ? { title: titles[0] } : {}),
        ...(descriptions[0] ? { link_description: descriptions[0] } : {}),
        call_to_action: { type: cta, value: { link: landing_url } },
      };
    } else {
      spec.link_data = {
        link: landing_url,
        image_hash: String(media[0].upload.image_hash),
        ...(bodies[0] ? { message: bodies[0] } : {}),
        ...(titles[0] ? { name: titles[0] } : {}),
        ...(descriptions[0] ? { description: descriptions[0] } : {}),
        call_to_action: { type: cta, value: { link: landing_url } },
      };
    }
    p.object_story_spec = spec;
    return p;
  }
  p.object_story_spec = spec;
  p.asset_feed_spec = {
    ...(video
      ? { videos: media.map((m) => ({ video_id: String(m.upload.video_id), ...(still(m) ? { thumbnail_url: still(m) } : {}) })) }
      : { images: media.map((m) => ({ hash: String(m.upload.image_hash) })) }),
    bodies: bodies.map((text) => ({ text })),
    titles: titles.map((text) => ({ text })),
    ...(descriptions.length ? { descriptions: descriptions.map((text) => ({ text })) } : {}),
    link_urls: [{ website_url: landing_url }],
    call_to_action_types: [cta],
    ad_formats: [video ? "SINGLE_VIDEO" : "SINGLE_IMAGE"],
    optimization_type: "DEGREES_OF_FREEDOM",
  };
  return p;
}

/** The formats to preview an ad in: those of its ad set's placements (all of them for Advantage+). */
function previewFormats(s, withInstagram) {
  const placements = list(s?.placements).filter((p) => PREVIEW_FORMATS[p]);
  const chosen = placements.length ? placements : Object.keys(PREVIEW_FORMATS);
  return chosen.flatMap((placement) => PREVIEW_FORMATS[placement].filter((f) => withInstagram || !f.startsWith("INSTAGRAM")).map((ad_format) => ({ placement, ad_format })));
}

/** What Meta objected to, as kept on a row: its words for a person first, the fields it blames. */
function objection(e) {
  let data = e?.error_data;
  if (typeof data === "string") data = json(data);
  const fields = Array.isArray(data?.blame_field_specs) ? data.blame_field_specs : undefined;
  return {
    message: e?.error_user_msg || said(e),
    ...(e?.error_user_title ? { title: e.error_user_title } : {}),
    ...(e?.code !== undefined ? { code: e.code } : {}),
    ...(e?.error_subcode ? { subcode: e.error_subcode } : {}),
    ...(fields ? { fields } : {}),
    ...(e?.fbtrace_id ? { fbtrace_id: e.fbtrace_id } : {}),
  };
}

/** A failure that passes: tried again later. The token refused is the health service's business. */
const passing = (e) => !!(e?.rate || e?.rate_limited || e?.transient || e?.unanswered || +e?.code === 190 || +e?.code === 102);

//
// Reading a launch
//

/** A launch and everything it names, as `review` takes it. */
async function load(db, settings, launch, now) {
  const client = launch.client !== null ? await db.ma_clients.where({ id: launch.client }).first() : null;
  const account = launch.account !== null ? await db.ma_accounts.where({ id: launch.account }).first() : null;
  const adsets = await db.ma_launch_adsets.where({ launch: launch.id }).orderBy("id").limit(ROWS).rows();
  const ads = await db.ma_launch_ads.where({ launch: launch.id }).orderBy("id").limit(ROWS).rows();
  const mediaIds = [...new Set(ads.flatMap((a) => list(a.media).map(Number)).filter(Number.isFinite))];
  const media = new Map();
  if (mediaIds.length) for (const m of await db.ma_media.where({ id: { in: mediaIds } }).limit(ROWS).rows()) media.set(m.id, m);
  const assetIds = [...new Set([...adsets.map((s) => s.dataset), ...ads.flatMap((a) => [a.page, a.instagram])].filter((v) => v !== null && v !== undefined))];
  const assets = new Map();
  if (assetIds.length) for (const a of await db.ma_assets.where({ id: { in: assetIds } }).limit(ROWS).rows()) assets.set(a.id, a);
  const briefs = new Map();
  const briefTable = db[settings.briefs_table];
  const named = [...new Set(ads.map((a) => a.brief).filter((b) => b !== null && b !== undefined && b !== "").map(String))];
  if (briefTable) {
    for (const id of named) {
      const n = Number(id);
      briefs.set(id, Number.isInteger(n) ? await briefTable.where({ id: n }).first() : null);
    }
  }
  return {
    launch,
    client,
    account,
    adsets,
    ads,
    media,
    assets,
    briefs,
    briefsReadable: !!briefTable || !named.length,
    spentThisMonth: await spentThisMonth(db, client, account, now),
    // Its campaign is at Meta (MA7.3): the schedule and limits were checked when it was made.
    running: !!launch.meta_id,
  };
}

/**
 * What the client's ad accounts in the account's currency have spent this month (from the
 * performance history, MA4), in the currency's minor unit. The month is the ad account's.
 */
async function spentThisMonth(db, client, account, now) {
  if (!client || !account?.currency) return 0;
  const accounts = (await db.ma_accounts.where({ client: client.id }).limit(ROWS).rows()).filter((a) => (a.currency || "").toUpperCase() === account.currency.toUpperCase());
  if (!accounts.length) return 0;
  const spend = await db.ma_insights.where({ account: { in: accounts.map((a) => a.id) }, day: { gte: monthStart(now, account.timezone) } }).sum("spend");
  return Math.round((Number(spend) || 0) * unitsOf(account.currency));
}

/** The order problems are shown in: errors first, then by where they are. */
const RANK = { ma_launches: 0, ma_launch_adsets: 1, ma_launch_ads: 2 };
const sorted = (problems) =>
  [...problems].sort((a, b) => (a.severity === b.severity ? 0 : a.severity === "error" ? -1 : 1) || RANK[a.table] - RANK[b.table] || (a.id ?? 0) - (b.id ?? 0));

const same = (a, b) => JSON.stringify(json(a) ?? null) === JSON.stringify(b ?? null);

/**
 * Review one launch (a draft, or an approved one not yet published): fill its ads' landing
 * addresses and URL tags, and write its problems and why it is held. Answers the review.
 */
async function reviewLaunch(db, settings, launch, now) {
  const model = await load(db, settings, launch, now);
  const result = review(model, now);
  for (const ad of model.ads) {
    const want = result.ads.get(ad.id);
    const change = {};
    if ((ad.landing_url || null) !== want.landing_url) change.landing_url = want.landing_url;
    if (ad.url_tags !== want.url_tags) change.url_tags = want.url_tags;
    if (Object.keys(change).length) await db.ma_launch_ads.where({ id: ad.id }).update(change);
  }
  const problems = sorted(result.problems);
  const change = {};
  if (!same(launch.problems, problems)) change.problems = problems;
  if ((launch.held_because || null) !== result.held) change.held_because = result.held;
  // What the portal shows and an approval there names (MA11.3).
  if ((launch.version || null) !== result.version) change.version = result.version;
  // A change after the approval (MA7.2): back to draft, to be approved again. A launch at Meta
  // keeps its status, and loses the approval of what was not published yet.
  const pendingApproval = launch.approved_version && launch.approved_version !== launch.published_version;
  if (pendingApproval && launch.approved_version !== result.version && ["approved", "published", "live", "failed"].includes(launch.status)) {
    Object.assign(change, UNAPPROVED, { publish_result: "Changed after it was approved: approve it again" });
    if (launch.status === "approved") change.status = "draft";
  }
  if (Object.keys(change).length) await db.ma_launches.where({ id: launch.id }).update(change);
  return { ...result, problems, model };
}

/** A launch's approval, taken back. */
const UNAPPROVED = { approved_by: null, approved_at: null, approved_by_email: null, approved_version: null };

//
// Check with Meta (MA6.4)
//

/** The library's files of a launch at its ad account: asked for when missing, `{ ready, waiting, failed }`. */
async function mediaAtAccount(db, model, now) {
  const ready = new Map();
  let waiting = 0;
  const failed = new Map();
  for (const id of model.media.keys()) {
    const up = await requestUpload(db, id, model.account.id, now);
    if (up.status === "ready") ready.set(id, up);
    else if (up.status === "failed") failed.set(id, up.problem || "Its upload failed");
    else waiting += 1;
  }
  return { ready, waiting, failed };
}

/**
 * Check a launch with Meta: its media at the ad account, then the campaign and each creative with
 * `validate_only`, each ad set's targeting through `delivery_estimate` (with its audience), and
 * each ad's previews. Answers `{ done }`: false while the media is on its way, or Meta asked to wait.
 */
async function checkLaunch(db, settings, launch, cfg, now) {
  const reviewed = await reviewLaunch(db, settings, launch, now);
  const { model } = reviewed;
  const finish = async (check_result, more = {}) => {
    await db.ma_launches.where({ id: launch.id }).update({ check_requested: false, checked_at: iso(now), check_result, ...more });
    return { done: true };
  };
  const errors = errorsIn(reviewed.problems);
  if (errors.length) return await finish(`Not sent to Meta: the module found ${errors.length === 1 ? "a problem" : `${errors.length} problems`} to fix first (see Problems)`);
  if (!cfg) return await finish("Not sent to Meta: no enabled connection reaches the ad account");

  const media = await mediaAtAccount(db, model, now);
  if (media.waiting) {
    const check_result = `Waiting for ${media.waiting === 1 ? "a picture or film" : `${media.waiting} pictures and films`} to reach the ad account`;
    if (launch.check_result !== check_result) await db.ma_launches.where({ id: launch.id }).update({ check_result });
    return { done: false };
  }
  const act = `act_${model.account.meta_id}`;
  const opts = { validate_only: true, account: model.account.meta_id };
  let objections = 0;

  // The campaign, unless it is at Meta already (MA7.3).
  let campaignProblems = [];
  if (!model.running) {
    try {
      await graph.post(`/${act}/campaigns`, campaignParams(launch), cfg, opts);
    } catch (e) {
      if (passing(e)) throw e;
      campaignProblems = [objection(e)];
    }
  }
  objections += campaignProblems.length;

  // The ad sets: their targeting and goal, and their audience.
  const adsetUpdates = [];
  for (const s of model.adsets) {
    const meta_problems = [];
    const update = { meta_problems };
    try {
      const estimate = await targeting.estimate(model.account.meta_id, { targeting: targetingOf(s), optimization_goal: goalOf(launch, s), promoted_object: promotedObject(launch, s, model.assets) }, cfg);
      Object.assign(update, { audience_low: estimate.low, audience_high: estimate.high, estimated_at: iso(now) });
    } catch (e) {
      if (passing(e)) throw e;
      meta_problems.push(objection(e));
    }
    objections += meta_problems.length;
    adsetUpdates.push([s.id, update]);
  }

  // The ads: their creative, and its previews.
  const adUpdates = [];
  const adsets = new Map(model.adsets.map((s) => [s.id, s]));
  for (const ad of model.ads) {
    const meta_problems = [];
    let previews = [];
    const ids = list(ad.media).map(Number);
    const missing = ids.filter((id) => media.failed.has(id));
    const landing_url = reviewed.ads.get(ad.id)?.landing_url;
    if (missing.length) meta_problems.push(...missing.map((id) => ({ message: `${model.media.get(id).name} did not reach the ad account: ${media.failed.get(id)}` })));
    else if (!landing_url) meta_problems.push({ message: "Not checked: it has no landing address yet" });
    else {
      const creative = creativeParams(ad, {
        media: ids.map((id) => ({ ...model.media.get(id), upload: media.ready.get(id) })),
        page: model.assets.get(ad.page),
        instagram: ad.instagram !== null && ad.instagram !== undefined ? model.assets.get(ad.instagram) : null,
        landing_url,
      });
      try {
        await graph.post(`/${act}/adcreatives`, creative, cfg, opts);
      } catch (e) {
        if (passing(e)) throw e;
        meta_problems.push(objection(e));
      }
      if (!meta_problems.length) previews = await previewsOf(act, creative, previewFormats(adsets.get(ad.adset), ad.instagram !== null && ad.instagram !== undefined), cfg);
    }
    objections += meta_problems.length;
    adUpdates.push([ad.id, { meta_problems, previews }]);
  }

  for (const [id, update] of adsetUpdates) await db.ma_launch_adsets.where({ id }).update(update);
  for (const [id, update] of adUpdates) await db.ma_launch_ads.where({ id }).update(update);
  const warnings = reviewed.problems.length;
  return await finish(
    objections
      ? `Meta objected to ${objections === 1 ? "one thing" : `${objections} things`}: see Meta's objections on the launch, its ad sets and its ads`
      : `Meta found nothing to object to${warnings ? ` (the module has ${warnings === 1 ? "a warning" : `${warnings} warnings`})` : ""}`,
    { meta_problems: campaignProblems },
  );
}

/** Meta's preview of a creative in each format: `{ placement, ad_format, body }` or `{ …, problem }`. */
async function previewsOf(act, creative, formats, cfg) {
  const out = [];
  const spec = { object_story_spec: creative.object_story_spec, ...(creative.asset_feed_spec ? { asset_feed_spec: creative.asset_feed_spec } : {}), url_tags: creative.url_tags };
  for (const { placement, ad_format } of formats) {
    try {
      const json = await graph.graphFetch(`/${act}/generatepreviews`, { query: { creative: spec, ad_format } }, cfg);
      out.push({ placement, ad_format, body: json?.data?.[0]?.body || "" });
    } catch (e) {
      if (passing(e)) throw e;
      out.push({ placement, ad_format, problem: objection(e).message });
    }
  }
  return out;
}

//
// The service
//

/** The connections the service may use: one for an ad account (`cfg`), or any (`any`). */
async function reachOf(db, settings, context) {
  const conns = new Map();
  for (const c of await db.ma_connections.where({ enabled: true }).limit(ROWS).rows()) if (c.token) conns.set(c.id, c);
  const connect = (conn) => graph.connection(settings, conn.token, { ...context.extra, changes: changeLog(db, { who: "launches service", now: context.extra.now }) });
  const cfg = (acct) => (acct && acct.reachable !== false && conns.has(acct.connection) ? connect(conns.get(acct.connection)) : null);
  const any = () => (conns.size ? connect(conns.values().next().value) : null);
  return { conns, cfg, any };
}

/** What the service keeps between passes. */
const newContext = (configuration, log, extra) => ({
  configuration,
  log,
  extra: extra || {},
  dirty: new Set(),
  waits: new Map(),
  reviewedAt: null,
  stopped: () => false,
});

/**
 * A change to a table the service watches, by someone else: the launch it belongs to is reviewed
 * at the next pass. Answers whether it gives the service work.
 */
function heard(context, table, change) {
  if (change.own) return false;
  const row = change.row || change.old;
  if (!row) return false;
  if (table === "ma_launches") context.dirty.add(row.id);
  else if (table === "ma_launch_adsets" || table === "ma_launch_ads") {
    if (row.launch !== null && row.launch !== undefined) context.dirty.add(row.launch);
    if (change.old && change.old.launch !== row.launch && change.old.launch !== null) context.dirty.add(change.old.launch);
  }
  return true;
}

/** The statuses a launch is reviewed in: before it is sent to Meta, and while it may get new ads. */
const REVIEWED = ["draft", "approved", "failed", "published", "live"];
/** The statuses of a launch at Meta whose ads' review is watched (MA7.6). */
const AT_META = ["published", "live"];

/** One pass: reviews, checks with Meta, targeting searches, changes asked through an agent. Answers `{ more }`: whether it stopped part way. */
async function pass(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const publish = require("./publish.js");
  // Reviews: the launches that changed, and every one every `INTERVAL_MS`.
  let ids;
  const full = context.reviewedAt === null || now - context.reviewedAt >= INTERVAL_MS;
  if (full) {
    ids = (await db.ma_launches.where({ status: { in: REVIEWED } }).limit(ROWS).rows()).map((l) => l.id);
    context.reviewedAt = now;
  } else ids = [...context.dirty];
  context.dirty.clear();
  const reach = await reachOf(db, settings, context);
  for (const id of ids) {
    if (context.stopped()) return { more: true };
    const launch = await db.ma_launches.where({ id }).first();
    if (!launch || !REVIEWED.includes(launch.status)) continue;
    try {
      await reviewLaunch(db, settings, launch, now);
    } catch (e) {
      context.log.error(`meta-ads: could not review the launch ${launch.name}: ${said(e)}`);
    }
  }
  // Launches at Meta: their ads' review (MA7.6), from the mirror, and their end.
  if (full) {
    for (const launch of await db.ma_launches.where({ status: { in: AT_META } }).limit(ROWS).rows()) {
      if (context.stopped()) return { more: true };
      try {
        const end = ms(launch.end_time);
        if (launch.status === "live" && end !== null && end <= now) await db.ma_launches.where({ id: launch.id }).update({ status: "ended" });
        await publish.watchReview(db, launch, now);
      } catch (e) {
        context.log.error(`meta-ads: could not read Meta's review of the launch ${launch.name}: ${said(e)}`);
      }
    }
  }
  // Approvals and comments from the client portal (MA11.3), before publishing what they approve.
  await require("./portal.js").doReviews(db, settings, context, now);
  if (context.stopped()) return { more: true };
  // Publishing (MA7.3) and turning on (MA7.4).
  const acting = [
    ...(await db.ma_launches.where({ status: { in: ["approved", "publishing", ...AT_META] } }).orderBy("id").limit(ROWS).rows()).filter(publish.toPublish).map((l) => ["publish", l]),
    ...(await db.ma_launches.where({ status: "published", turn_on_at: { lte: iso(now) } }).orderBy("id").limit(ROWS).rows()).map((l) => ["turn on", l]),
  ];
  for (const [what, launch] of acting) {
    if (context.stopped()) return { more: true };
    const key = `${what}:${launch.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const account = launch.account !== null ? await db.ma_accounts.where({ id: launch.account }).first() : null;
    try {
      const { done } = what === "publish" ? await publish.publishLaunch(db, settings, launch, reach.cfg(account), now) : await publish.turnOn(db, settings, launch, reach.cfg(account), now);
      if (done) context.waits.delete(key);
    } catch (e) {
      // Meta asked to wait, gave no answer, or something here failed: tried again later, going on
      // from what is made.
      if (!passing(e)) context.log.error(`meta-ads: could not ${what} the launch ${launch.name}: ${said(e)}`);
      context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
      await db.ma_launches.where({ id: launch.id }).update({ publish_result: `Waiting to go on: ${said(e)}` });
    }
  }
  // Checks with Meta.
  for (const launch of await db.ma_launches.where({ check_requested: true }).limit(ROWS).rows()) {
    if (context.stopped()) return { more: true };
    const key = `check:${launch.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    if (!REVIEWED.includes(launch.status)) {
      await db.ma_launches.where({ id: launch.id }).update({ check_requested: false, check_result: `Not checked: the launch is ${launch.status}` });
      continue;
    }
    const account = launch.account !== null ? await db.ma_accounts.where({ id: launch.account }).first() : null;
    try {
      const { done } = await checkLaunch(db, settings, launch, reach.cfg(account), now);
      // A check waiting for its media goes on at the next pass, a minute later.
      if (done) context.waits.delete(key);
    } catch (e) {
      if (!passing(e)) {
        context.log.error(`meta-ads: could not check the launch ${launch.name} with Meta: ${said(e)}`);
        await db.ma_launches.where({ id: launch.id }).update({ check_requested: false, checked_at: iso(now), check_result: `The check failed: ${said(e)}` });
      } else {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ma_launches.where({ id: launch.id }).update({ check_result: `Waiting to go on: ${said(e)}` });
      }
    }
  }
  // Targeting searches.
  await targeting.searchSome(db, context, reach, now);
  if (context.stopped()) return { more: true };
  // Changes to what runs an admin asked an agent for (MA10.3).
  await require("./requests.js").doSome(db, context, now);
  return { more: false };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `now`). */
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
      ctx.log.error(`meta-ads: launches: ${said(e)}`);
    }
    running = false;
    schedule(more || again ? SOON_MS : MINUTE_MS);
  }
  if (typeof ctx.onTableChange === "function") {
    for (const table of ["ma_launches", "ma_launch_adsets", "ma_launch_ads", "ma_targeting_searches", "ma_requests", "ma_launch_reviews"]) {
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
  URL_TAGS,
  json,
  list,
  passing,
  objection,
  errorsIn,
  limitsOf,
  adsetVersion,
  adVersion,
  launchVersion,
  pendingOf,
  spentThisMonth,
  mediaAtAccount,
  reachOf,
  GOALS,
  CONVERSION_EVENTS,
  CALLS_TO_ACTION,
  PLACEMENT_POSITIONS,
  PREVIEW_FORMATS,
  unitsOf,
  money,
  landingOf,
  landingProblem,
  spendByMonth,
  monthName,
  review,
  campaignParams,
  targetingOf,
  adsetParams,
  creativeParams,
  previewFormats,
  load,
  reviewLaunch,
  checkLaunch,
  newContext,
  heard,
  pass,
  start,
};
