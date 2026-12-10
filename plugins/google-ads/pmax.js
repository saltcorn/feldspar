// **Performance Max launches** (TODO-google-ads GA10.1), without a product feed: what is particular
// to them. `launches.js` reviews and sends a launch; it asks this file about a Performance Max one.
//
// - **Asset groups.** A Performance Max campaign has asset groups where other campaigns have ad
//   groups and ads. In the launch's tables an asset group is a `ga_launch_groups` row, and its
//   assets are the one `ga_launch_ads` row in it: headlines, long headlines, descriptions, the
//   business name, pictures, logos, YouTube videos, a call to action, the paths and the landing
//   page (a brief's, or a final URL).
// - **The counts** are Google's asset requirements for Performance Max (the API guide, read 10
//   December 2026): 3 to 15 headlines of up to 30 characters, 1 to 5 long headlines of up to 90, 2
//   to 5 descriptions of up to 90, the business name (up to 25) and 1 to 5 square logos (since the
//   module turns brand guidelines off, they are the asset group's), 1 to 20 landscape (1.91:1) and
//   1 to 20 square pictures, up to 20 portrait (4:5) pictures and landscape (4:1) logos, up to 15
//   YouTube videos of 10 seconds or more, and a call to action of Google's list, or Google's
//   choice.
// - **Final URL expansion** is off unless the launch ticks it (`final_url_expansion`), so every ad
//   goes to the brief's page: v26 sets it as the campaign's asset automation
//   `FINAL_URL_EXPANSION_TEXT_ASSET_AUTOMATION`, which Performance Max has on by default.
// - **Signals** (`ga_launch_targets` of the asset group): search themes (`search_theme`, up to 50 an
//   asset group, up to 80 characters each; the Help Center's "About search themes", read 10 December
//   2026) and an audience signal made of the asset group's audience segments and custom segments.
//   Google takes an audience signal as an `Audience` (v26 `AudienceService`), so the module makes one
//   of scope `ASSET_GROUP` for each asset group that has segments, in the same request. Signals
//   guide Google; they do not limit who sees the ads, which the launch says.
// - Google wants an asset group and all its assets in the same request, and **only the campaign's
//   status** set (the API guide's "Create a Performance Max campaign"): the campaign is made
//   `PAUSED`, which keeps everything in it from serving, and the asset groups are left as Google
//   makes them.
//
// Demand Gen (`demandgen.js`) uses the shapes, videos and audiences of this file as well.

"use strict";

const { fitFor } = require("./checks.js");
const { textsOf } = require("./display.js");

const has = (row, k) => row[k] !== null && row[k] !== undefined && row[k] !== "";
const join = (items, word = "and") => (items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} ${word} ${items[items.length - 1]}`);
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
const ids = (value) => list(value).map(Number);

/** Google's asset requirements for a Performance Max asset group (v26, with brand guidelines off). */
const PMAX = {
  headlines: { what: "headline", min: 3, max: 15, width: 30 },
  long_headlines: { what: "long headline", min: 1, max: 5, width: 90 },
  descriptions: { what: "description", min: 2, max: 5, width: 90 },
  business_name: 25,
  path: 15,
  /** Pictures and logos by shape: how few and how many. */
  shapes: {
    MARKETING_IMAGE: { min: 1, max: 20 },
    SQUARE_MARKETING_IMAGE: { min: 1, max: 20 },
    PORTRAIT_MARKETING_IMAGE: { min: 0, max: 20 },
    LOGO: { min: 1, max: 5 },
    LANDSCAPE_LOGO: { min: 0, max: 20 },
  },
  videos: { max: 15, seconds: 10 },
  search_themes: { max: 50, chars: 80 },
  asset_groups: 100,
};
const PICTURE_SHAPES = ["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE", "PORTRAIT_MARKETING_IMAGE"];
const LOGO_SHAPES = ["LOGO", "LANDSCAPE_LOGO"];
/** Google's calls to action (v26 `CallToActionType`), which a Demand Gen video ad takes. */
const CALLS_TO_ACTION = [
  "LEARN_MORE", "GET_QUOTE", "APPLY_NOW", "SIGN_UP", "CONTACT_US", "SUBSCRIBE", "DOWNLOAD", "BOOK_NOW", "SHOP_NOW", "BUY_NOW", "DONATE_NOW",
  "ORDER_NOW", "PLAY_NOW", "SEE_MORE", "START_NOW", "VISIT_SITE", "WATCH_NOW",
];
/** The targeting rows a Performance Max asset group takes, as signals. */
/**
 * The calls to action a Performance Max asset group takes (the asset requirements page, read 10
 * December 2026; Google answered ORDER_NOW with `assetLinkError.UNSUPPORTED_CALL_TO_ACTION`).
 */
const PMAX_CALLS_TO_ACTION = ["APPLY_NOW", "BOOK_NOW", "CONTACT_US", "DOWNLOAD", "GET_QUOTE", "LEARN_MORE", "SHOP_NOW", "SIGN_UP", "SUBSCRIBE"];
const SIGNAL_KINDS = ["search_theme", "segment", "custom_segment"];

const shapeLabel = { MARKETING_IMAGE: "landscape picture (1.91:1)", SQUARE_MARKETING_IMAGE: "square picture", PORTRAIT_MARKETING_IMAGE: "portrait picture (4:5)", TALL_PORTRAIT_MARKETING_IMAGE: "tall picture (9:16)", LOGO: "square logo", LANDSCAPE_LOGO: "landscape logo (4:1)" };

//
// Shared with Demand Gen
//

/** The field an ad's long headlines are written in: `long_headline` when it alone has them. */
const longHeadlineField = (ad) => (has(ad, "long_headline") && !textsOf(ad.long_headlines).length ? "long_headline" : "long_headlines");
/** An ad's long headlines: `long_headlines`, or else its one `long_headline`. */
const longHeadlinesOf = (ad) => {
  const many = textsOf(ad.long_headlines);
  return many.length ? many : textsOf(has(ad, "long_headline") ? [ad.long_headline] : []);
};

/**
 * Texts of one kind checked against `r` (`{ what, min, max, width }`): how many, how long (as
 * Google counts characters), each once, and never pinned. `max` may be null when Google gives none.
 */
function textProblems(texts, r, field, A, widthOf, kind) {
  if (texts.length < r.min) A("error", field, `${kind} needs ${r.min === 1 ? `a ${r.what}` : `at least ${r.min} ${r.what}s`}${texts.length ? `; it has ${texts.length}` : ""}`);
  if (r.max !== null && texts.length > r.max) A("error", field, `${kind} has at most ${r.max} ${r.what}s; it has ${texts.length}`);
  for (const x of texts) if (widthOf(x.text) > r.width) A("error", field, `"${x.text}" is ${widthOf(x.text)} characters as Google counts them: a ${r.what} has at most ${r.width}`);
  const seen = new Set();
  for (const x of texts) {
    if (seen.has(x.text.toLowerCase())) A("error", field, `"${x.text}" is there twice: Google wants each ${r.what} once`);
    seen.add(x.text.toLowerCase());
  }
  if (texts.some((x) => x.pin !== null)) A("error", field, `${kind}'s texts are not pinned: Google places them itself`);
}

/**
 * The pictures and logos of an ad, each in the first of the shapes it fits: `{ SHAPE: [media ids] }`.
 * A file that fits none is left out (the review says why).
 */
function placed(ad, media, pictureShapes, logoShapes) {
  const out = Object.fromEntries([...pictureShapes, ...logoShapes].map((s) => [s, []]));
  for (const [field, shapes] of [["pictures", pictureShapes], ["logos", logoShapes]]) {
    if (!shapes.length) continue;
    for (const id of ids(ad[field])) {
      const m = media.get(id);
      if (!m) continue;
      const fit = fitFor(m, shapes);
      if (fit.ok && !out[fit.fits[0]].includes(id)) out[fit.fits[0]].push(id);
    }
  }
  return out;
}

/** Each picture and logo of an ad checked: the library's, the client's, of its kind, and of a shape the ad takes. */
function mediaProblems(ad, model, A, pictureShapes, logoShapes) {
  const client = model.client;
  for (const [field, shapes, kind] of [["pictures", pictureShapes, "picture"], ["logos", logoShapes, "logo"]]) {
    const chosen = ids(ad[field]);
    if (new Set(chosen).size < chosen.length) A("error", field, `A ${kind} is there twice`);
    for (const id of chosen) {
      const m = model.media.get(id);
      if (!Number.isInteger(id) || !m) {
        A("error", field, `There is no file ${JSON.stringify(id)} in the media library`);
        continue;
      }
      if (client && has(m, "client") && m.client !== client.id) A("error", field, `${m.name} is another client's`);
      if (m.kind !== kind) A("error", field, `${m.name} is a ${m.kind}, not a ${kind}`);
      else if (!shapes.length) A("error", field, `This ad takes no ${kind}s`);
      else {
        const fit = fitFor(m, shapes);
        if (fit.refused) A("error", field, `${m.name}: ${fit.refused}`);
      }
    }
  }
}

/** How many of each shape an ad has, against `counts` (`{ SHAPE: { min, max } }`). */
function shapeCountProblems(shapes, counts, A, kind) {
  for (const [shape, c] of Object.entries(counts)) {
    const n = (shapes[shape] || []).length;
    const field = shape.includes("LOGO") ? "logos" : "pictures";
    if (n < c.min) A("error", field, `${kind} needs ${c.min === 1 ? `a ${shapeLabel[shape]}` : `${c.min} ${shapeLabel[shape]}s`}`);
    if (n > c.max) A("error", field, `${kind} has at most ${c.max} of ${shapeLabel[shape]}s; it has ${n}`);
  }
}

/**
 * YouTube videos of the library checked: there, usable, checked, the client's, and long enough.
 * `seconds` is the shortest Google takes; `serves` (optional) the length below which it warns.
 */
function videoProblems(ad, model, A, { max, seconds, serves = null, serves_where = "" }) {
  const client = model.client;
  const chosen = ids(ad.videos);
  if (max !== null && chosen.length > max) A("error", "videos", `It has at most ${max} videos; it has ${chosen.length}`);
  if (new Set(chosen).size < chosen.length) A("error", "videos", "A video is there twice");
  for (const id of chosen) {
    const v = model.videos.get(id);
    const name = v ? v.title || v.name || v.youtube_id : null;
    if (!v) A("error", "videos", `There is no video ${JSON.stringify(id)} in the media library`);
    else if (v.problem) A("error", "videos", `The video ${name}: ${v.problem}`);
    else if (!v.checked_at) A("error", "videos", `The video ${name} has not been checked yet`);
    else if (client && has(v, "client") && v.client !== client.id) A("error", "videos", `The video ${name} is another client's`);
    else if (!has(v, "length")) A("warning", "videos", `The length of the video ${name} is not known: Google takes videos of ${seconds} seconds or more here. Give it on the video`);
    else if (Number(v.length) < seconds) A("error", "videos", `The video ${name} is ${Number(v.length)} seconds: Google takes ${seconds} seconds or more here`);
    else if (serves !== null && Number(v.length) < serves) A("warning", "videos", `The video ${name} is ${Number(v.length)} seconds: under ${serves} it does not show ${serves_where}`);
  }
}

/** A call to action from Google's list, or none (Google's choice). */
function callToActionProblems(ad, A, allowed = CALLS_TO_ACTION) {
  if (!has(ad, "call_to_action")) return;
  const v = String(ad.call_to_action).trim().toUpperCase().replace(/[\s-]+/g, "_");
  if (!allowed.includes(v)) A("error", "call_to_action", `The call to action is one of ${allowed.join(", ")}; or leave it empty for Google's choice`);
}
const callToActionOf = (ad) => String(ad.call_to_action).trim().toUpperCase().replace(/[\s-]+/g, "_");

/** The paths shown after the domain: up to 15 characters, one word each, the second only with the first. */
function pathProblems(ad, A, widthOf, what = "A path") {
  for (const k of ["path1", "path2"]) if (has(ad, k) && widthOf(ad[k]) > PMAX.path) A("error", k, `${what} is at most ${PMAX.path} characters; "${ad[k]}" is ${widthOf(ad[k])}`);
  if (has(ad, "path2") && !has(ad, "path1")) A("error", "path2", "Path 2 needs path 1");
  for (const k of ["path1", "path2"]) if (has(ad, k) && /[\s/]/.test(ad[k])) A("error", k, `${what} is one word, without spaces or slashes`);
}

/** An audience's segments, from targeting rows: Google's segments, and custom segments already at the account. */
function segmentsOf(rows, customer, customAudiences) {
  const out = [];
  for (const t of rows) {
    if (t.kind === "segment") out.push({ userInterest: { userInterestCategory: `customers/${customer}/userInterests/${String(t.google_id).trim()}` } });
    else if (t.kind === "custom_segment" && customAudiences.has(t.id)) out.push({ customAudience: { customAudience: customAudiences.get(t.id) } });
  }
  return out;
}

/** Checks of an audience's segments (shared): a segment is Google's id; a custom segment is checked as Display's are. */
function segmentProblems(t, T, display) {
  if (t.kind === "segment") {
    if (!/^[1-9][0-9]*$/.test(String(t.google_id ?? "").trim())) T("error", "google_id", "A segment is Google's id, a number: find it with a targeting search");
    return String(t.google_id ?? "").trim();
  }
  // A custom segment: Display's checks, which are the same.
  display.targetProblems({ targets: [t] }, () => T, new Set([t.group]));
  return String(t.name || "").trim().toLowerCase();
}

//
// The review (GA10.1)
//

/** What is wrong with a Performance Max asset group's assets (its one `ga_launch_ads` row). */
function adProblems(ad, model, A, widthOf) {
  const kind = "An asset group";
  textProblems(textsOf(ad.headlines), PMAX.headlines, "headlines", A, widthOf, kind);
  textProblems(longHeadlinesOf(ad), PMAX.long_headlines, longHeadlineField(ad), A, widthOf, kind);
  textProblems(textsOf(ad.descriptions), PMAX.descriptions, "descriptions", A, widthOf, kind);
  if (!has(ad, "business_name")) A("error", "business_name", "An asset group needs the business name");
  else if (widthOf(String(ad.business_name).trim()) > PMAX.business_name) A("error", "business_name", `The business name is at most ${PMAX.business_name} characters; "${ad.business_name}" is ${widthOf(String(ad.business_name).trim())}`);
  pathProblems(ad, A, widthOf);
  mediaProblems(ad, model, A, PICTURE_SHAPES, LOGO_SHAPES);
  shapeCountProblems(placed(ad, model.media, PICTURE_SHAPES, LOGO_SHAPES), PMAX.shapes, A, kind);
  videoProblems(ad, model, A, { max: PMAX.videos.max, seconds: PMAX.videos.seconds });
  if (!ids(ad.videos).length) A("warning", "videos", "No video: Google makes one from the pictures and texts for YouTube, which the client may not like");
  callToActionProblems(ad, A, PMAX_CALLS_TO_ACTION);
  if (has(ad, "main_color") || has(ad, "accent_color")) A("warning", has(ad, "main_color") ? "main_color" : "accent_color", "Colours are for Display ads: an asset group has none, and they are not sent");
}

/** What is wrong with a Performance Max launch's signals (`ga_launch_targets`), and what is said about them. */
function signalProblems(model, at, groupIds, display) {
  const seen = new Set();
  for (const t of model.targets) {
    const T = at("ga_launch_targets", t);
    if (!has(t, "group")) T("error", "group", "A signal belongs to one of the launch's asset groups");
    else if (!groupIds.has(t.group)) T("error", "group", "The asset group is not one of the launch's");
    if (!SIGNAL_KINDS.includes(t.kind)) {
      T("error", "kind", `A Performance Max asset group's signals are ${join(SIGNAL_KINDS, "or")}: topics and placements are for Display launches`);
      continue;
    }
    if (t.negative) T("error", "negative", "A signal cannot be negative: Performance Max takes no exclusions here");
    let key;
    if (t.kind === "search_theme") {
      const text = String(t.name || "").trim();
      if (!text) T("error", "name", "A search theme is words, in Name");
      else if (text.length > PMAX.search_themes.chars) T("error", "name", `A search theme is at most ${PMAX.search_themes.chars} characters; it is ${text.length}`);
      key = text.toLowerCase();
    } else key = segmentProblems(t, T, display);
    const k = `${t.group}|${t.kind}|${key}`;
    if (key && seen.has(k)) T("warning", t.kind === "search_theme" ? "name" : "google_id", "The same signal is there twice");
    seen.add(k);
  }
  for (const g of model.groups) {
    const mine = model.targets.filter((t) => t.group === g.id);
    const themes = mine.filter((t) => t.kind === "search_theme").length;
    if (themes > PMAX.search_themes.max) at("ga_launch_groups", g)("error", null, `An asset group has at most ${PMAX.search_themes.max} search themes; it has ${themes}`);
  }
  if (model.targets.some((t) => SIGNAL_KINDS.includes(t.kind) && !t.negative)) {
    at("ga_launches", model.launch)("warning", null, "Signals guide Google: they do not limit who sees the ads, which Performance Max shows to anyone it expects to convert, across Search, Display, YouTube, Discover, Gmail and Maps");
  }
}

//
// What is sent (GA10.1)
//

/** The campaign's own Performance Max fields: brand guidelines off (the business name and logo are the asset group's), and final URL expansion. */
function campaignFields(launch) {
  return {
    brandGuidelinesEnabled: false,
    assetAutomationSettings: [{ assetAutomationType: "FINAL_URL_EXPANSION_TEXT_ASSET_AUTOMATION", assetAutomationStatus: launch.final_url_expansion ? "OPTED_IN" : "OPTED_OUT" }],
  };
}

/**
 * The operations that make the asset groups, their assets and signals. `o` is what `operationsOf`
 * shares: `{ temp, add, campaign, customer, uploads, video(ad, id), customAudiences, left }`.
 */
function groupOperations(model, reviewed, o) {
  const { launch, groups, ads } = model;
  for (const g of groups) {
    const ad = ads.find((a) => a.group === g.id);
    if (!ad) continue;
    const group = o.temp("assetGroups");
    const body = { resourceName: group, campaign: o.campaign, name: g.name, finalUrls: [reviewed.urls.get(`ga_launch_ads:${ad.id}`)] };
    if (has(ad, "path1")) body.path1 = ad.path1;
    if (has(ad, "path2")) body.path2 = ad.path2;
    o.add(g, "ga_launch_groups", { assetGroupOperation: { create: body } });
    // `operationsOf` moves every asset made before the first asset group, as Google's "Structure
    // requests" guide wants: with an asset made after a link, Google checks the asset group's
    // minimums at that link, and finds them short.
    const link = (asset, fieldType) => o.add(ad, "ga_launch_ads", { assetGroupAssetOperation: { create: { assetGroup: group, asset, fieldType } } });
    const text = (value, fieldType) => {
      const asset = o.temp("assets");
      o.add(ad, "ga_launch_ads", { assetOperation: { create: { resourceName: asset, textAsset: { text: value } } } });
      link(asset, fieldType);
    };
    for (const t of textsOf(ad.headlines)) text(t.text, "HEADLINE");
    for (const t of longHeadlinesOf(ad)) text(t.text, "LONG_HEADLINE");
    for (const t of textsOf(ad.descriptions)) text(t.text, "DESCRIPTION");
    text(String(ad.business_name).trim(), "BUSINESS_NAME");
    const shapes = placed(ad, model.media, PICTURE_SHAPES, LOGO_SHAPES);
    for (const [shape, media] of Object.entries(shapes)) for (const id of media) if (o.uploads.get(id)) link(o.uploads.get(id), shape);
    for (const id of ids(ad.videos)) {
      const asset = o.video(ad, id);
      if (asset) link(asset, "YOUTUBE_VIDEO");
    }
    if (has(ad, "call_to_action")) {
      const asset = o.temp("assets");
      o.add(ad, "ga_launch_ads", { assetOperation: { create: { resourceName: asset, callToActionAsset: { callToAction: callToActionOf(ad) } } } });
      link(asset, "CALL_TO_ACTION_SELECTION");
    }
    // Signals: search themes one by one, and one audience of the asset group's segments.
    const mine = (model.targets || []).filter((t) => t.group === g.id && !t.negative);
    for (const t of mine.filter((t) => t.kind === "search_theme")) {
      o.add(t, "ga_launch_targets", { assetGroupSignalOperation: { create: { assetGroup: group, searchTheme: { text: String(t.name).trim() } } } });
    }
    for (const t of mine.filter((t) => t.kind === "custom_segment" && !o.customAudiences.has(t.id))) o.left.push(t);
    const segments = segmentsOf(mine, o.customer, o.customAudiences);
    if (segments.length) {
      const audience = o.temp("audiences");
      const rows = mine.filter((t) => t.kind === "segment" || t.kind === "custom_segment");
      o.add(rows[0], "ga_launch_targets", {
        audienceOperation: { create: { resourceName: audience, scope: "ASSET_GROUP", assetGroup: group, description: `Signal of ${g.name}, made for the launch ${launch.name}`, dimensions: [{ audienceSegments: { segments } }] } },
      });
      o.add(rows[0], "ga_launch_targets", { assetGroupSignalOperation: { create: { assetGroup: group, audience: { audience } } } });
    }
  }
}

module.exports = {
  PMAX,
  PICTURE_SHAPES,
  LOGO_SHAPES,
  CALLS_TO_ACTION,
  PMAX_CALLS_TO_ACTION,
  SIGNAL_KINDS,
  longHeadlinesOf,
  longHeadlineField,
  textProblems,
  placed,
  mediaProblems,
  shapeCountProblems,
  videoProblems,
  callToActionProblems,
  callToActionOf,
  pathProblems,
  segmentsOf,
  segmentProblems,
  adProblems,
  signalProblems,
  campaignFields,
  groupOperations,
};
