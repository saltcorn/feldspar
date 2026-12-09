// **Display launches** (TODO-google-ads GA9): what is particular to a launch of responsive display
// ads, the banners Google makes from pictures, logos and text on the Google Display Network's sites
// and apps. `launches.js` reviews and sends a launch; it asks this file about a Display one:
//
// - **The ad** (GA9.1), from the v26 reference of `ResponsiveDisplayAdInfo` (read 9 December 2026):
//   1 to 5 headlines of up to 30 characters, a long headline of up to 90, 1 to 5 descriptions of up
//   to 90, the business name (up to 25), an optional call to action (up to 30), at least one
//   landscape (1.91:1) and one square picture and at most 15 together, at most 5 logos (square or
//   4:1), at most 5 YouTube videos, and a main and an accent colour together or neither. The pictures
//   and logos are the media library's (GA6), and each goes where its shape says: a picture that fits
//   neither shape is refused.
// - **Targeting** (GA9.2), per ad group (`ga_launch_targets`): Google's audience segments (affinity
//   and in-market, `user_interest`), custom segments (words and sites; Google makes them with their
//   own service, `customAudiences`, not with `googleAds:mutate`), topics and placements. Optimised
//   targeting (`ad_group.optimized_targeting_enabled`) is the launch's, off unless a person turns it
//   on, and said plainly either way.
// - **Brand safety** (GA9.3): a client's content labels and sites to exclude (`ga_brand_safety`),
//   compared with the account's own exclusions as the mirror has them (`ga_account_exclusions`). A
//   launch to an account without them is a warning, not an error: the agency decides.
// - **The sketch** (GA9.4): the v26 `GenerateShareablePreviews` makes previews of Performance Max
//   asset groups and some YouTube ads only; a responsive display ad is `UNSUPPORTED_AD_TYPE`. So the
//   module sketches which parts go into each shape, and says it is a sketch.

"use strict";

const { fitFor, SHAPES } = require("./checks.js");

/** Google's limits on a responsive display ad (v26 reference). */
const RDA = {
  headlines: { what: "headline", min: 1, max: 5, width: 30 },
  descriptions: { what: "description", min: 1, max: 5, width: 90 },
  long_headline: 90,
  business_name: 25,
  call_to_action: 30,
  pictures: 15,
  logos: 5,
  videos: 5,
};
const PICTURE_SHAPES = ["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE"];
const LOGO_SHAPES = ["LOGO", "LANDSCAPE_LOGO"];
/** Each shape's field in `ResponsiveDisplayAdInfo`. */
const AD_FIELD = { MARKETING_IMAGE: "marketingImages", SQUARE_MARKETING_IMAGE: "squareMarketingImages", LOGO: "squareLogoImages", LANDSCAPE_LOGO: "logoImages" };

const TARGET_KINDS = ["segment", "custom_segment", "topic", "placement"];
const MEMBER_TYPES = ["KEYWORD", "URL"];
/** A custom segment's keyword, as Google limits it (`CustomAudienceMember.keyword`). */
const MEMBER_KEYWORD = { chars: 80, words: 10 };

/** The content labels an account may exclude (v26 `ContentLabelType`). */
const CONTENT_LABELS = [
  "SEXUALLY_SUGGESTIVE", "BELOW_THE_FOLD", "PARKED_DOMAIN", "JUVENILE", "PROFANITY", "TRAGEDY", "VIDEO", "VIDEO_RATING_DV_G", "VIDEO_RATING_DV_PG",
  "VIDEO_RATING_DV_T", "VIDEO_RATING_DV_MA", "VIDEO_NOT_YET_RATED", "EMBEDDED_VIDEO", "LIVE_STREAMING_VIDEO", "SOCIAL_ISSUES",
  "BRAND_SUITABILITY_CONTENT_FOR_FAMILIES", "BRAND_SUITABILITY_GAMES_FIGHTING", "BRAND_SUITABILITY_GAMES_MATURE", "BRAND_SUITABILITY_HEALTH_SENSITIVE",
  "BRAND_SUITABILITY_HEALTH_SOURCE_UNDETERMINED", "BRAND_SUITABILITY_NEWS_RECENT", "BRAND_SUITABILITY_NEWS_SENSITIVE",
  "BRAND_SUITABILITY_NEWS_SOURCE_NOT_FEATURED", "BRAND_SUITABILITY_POLITICS", "BRAND_SUITABILITY_RELIGION",
];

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

/** An ad's headlines or descriptions: `[{ text, pin }]`, a text alone being unpinned. */
const textsOf = (value) =>
  list(value)
    .map((t) => (typeof t === "string" ? { text: t.trim(), pin: null } : t && typeof t.text === "string" ? { text: t.text.trim(), pin: t.pin ?? null } : null))
    .filter((t) => t && t.text);

//
// Sites
//

/** A site as Google takes a placement or an exclusion: its host and path, lower case, without the scheme or a trailing slash. Null when it is not one. */
function siteOf(value) {
  const s = String(value || "").trim();
  if (!s || /\s/.test(s)) return null;
  let u;
  try {
    u = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(s) ? s : `https://${s}`);
  } catch {
    return null;
  }
  if (!["http:", "https:"].includes(u.protocol) || !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/i.test(u.hostname)) return null;
  const path = u.pathname.replace(/\/+$/, "");
  return `${u.hostname.toLowerCase()}${path}`;
}
const sitesOf = (text) => String(text || "").split(/\r?\n/).map((l) => l.trim()).filter(Boolean);

//
// The ad (GA9.1)
//

/**
 * The pictures and logos of an ad, each in the shape it fits: `{ MARKETING_IMAGE: [media ids], … }`.
 * A file that fits none of the ad's shapes is left out (the review says why).
 */
function shapesOf(ad, media) {
  const out = { MARKETING_IMAGE: [], SQUARE_MARKETING_IMAGE: [], LOGO: [], LANDSCAPE_LOGO: [] };
  for (const [field, shapes] of [["pictures", PICTURE_SHAPES], ["logos", LOGO_SHAPES]]) {
    for (const id of ids(ad[field])) {
      const m = media.get(id);
      if (!m) continue;
      const fit = fitFor(m, shapes);
      if (fit.ok && !out[fit.fits[0]].includes(id)) out[fit.fits[0]].push(id);
    }
  }
  return out;
}

/**
 * What is wrong with a responsive display ad. `A(severity, field, message)` writes a problem on the
 * ad's row; `widthOf` is the launch's count of characters as Google counts them.
 */
function adProblems(ad, model, A, widthOf) {
  for (const field of ["headlines", "descriptions"]) {
    const r = RDA[field];
    const t = textsOf(ad[field]);
    if (t.length < r.min) A("error", field, `A responsive display ad needs ${r.min === 1 ? `a ${r.what}` : `at least ${r.min} ${r.what}s`}`);
    if (t.length > r.max) A("error", field, `A responsive display ad has at most ${r.max} ${r.what}s; it has ${t.length}`);
    for (const x of t) if (widthOf(x.text) > r.width) A("error", field, `"${x.text}" is ${widthOf(x.text)} characters as Google counts them: a ${r.what} has at most ${r.width}`);
    const seen = new Set();
    for (const x of t) {
      if (seen.has(x.text.toLowerCase())) A("error", field, `"${x.text}" is there twice: Google wants each ${r.what} once`);
      seen.add(x.text.toLowerCase());
    }
    if (t.some((x) => x.pin !== null)) A("error", field, "A display ad's texts are not pinned: Google places them for each shape");
  }
  for (const [field, what] of [["long_headline", "The long headline"], ["business_name", "The business name"], ["call_to_action", "A call to action"]]) {
    if (has(ad, field) && widthOf(String(ad[field]).trim()) > RDA[field]) A("error", field, `${what} is at most ${RDA[field]} characters; "${ad[field]}" is ${widthOf(String(ad[field]).trim())}`);
  }
  if (!has(ad, "long_headline")) A("error", "long_headline", "A responsive display ad needs a long headline");
  if (!has(ad, "business_name")) A("error", "business_name", "A responsive display ad needs the business name");
  if (has(ad, "path1") || has(ad, "path2")) A("warning", has(ad, "path1") ? "path1" : "path2", "Display ads have no display path: it is not sent");

  // Pictures and logos of the media library, each in a shape the ad takes.
  const client = model.client;
  for (const [field, shapes, kind] of [["pictures", PICTURE_SHAPES, "picture"], ["logos", LOGO_SHAPES, "logo"]]) {
    const chosen = ids(ad[field]);
    if (chosen.length > RDA[field]) A("error", field, `A responsive display ad has at most ${RDA[field]} ${field}; it has ${chosen.length}`);
    if (new Set(chosen).size < chosen.length) A("error", field, `A ${kind} is there twice`);
    for (const id of chosen) {
      const m = model.media.get(id);
      if (!Number.isInteger(id) || !m) {
        A("error", field, `There is no file ${JSON.stringify(id)} in the media library`);
        continue;
      }
      if (client && has(m, "client") && m.client !== client.id) A("error", field, `${m.name} is another client's`);
      if (m.kind !== kind) A("error", field, `${m.name} is a ${m.kind}, not a ${kind}`);
      else {
        const fit = fitFor(m, shapes);
        if (fit.refused) A("error", field, `${m.name}: ${fit.refused}`);
      }
    }
  }
  const shapes = shapesOf(ad, model.media);
  if (!shapes.MARKETING_IMAGE.length) A("error", "pictures", "A responsive display ad needs a landscape picture (1.91:1)");
  if (!shapes.SQUARE_MARKETING_IMAGE.length) A("error", "pictures", "A responsive display ad needs a square picture");
  if (!ids(ad.logos).length) A("warning", "logos", "No logo: Google shows the ad without one where a logo would go");

  // YouTube videos of the library.
  const videos = ids(ad.videos);
  if (videos.length > RDA.videos) A("error", "videos", `A responsive display ad has at most ${RDA.videos} videos; it has ${videos.length}`);
  for (const id of videos) {
    const v = model.videos.get(id);
    if (!v) A("error", "videos", `There is no video ${JSON.stringify(id)} in the media library`);
    else if (v.problem) A("error", "videos", `The video ${v.title || v.youtube_id}: ${v.problem}`);
    else if (!v.checked_at) A("error", "videos", `The video ${v.title || v.youtube_id} has not been checked yet`);
    else if (client && has(v, "client") && v.client !== client.id) A("error", "videos", `The video ${v.title || v.youtube_id} is another client's`);
  }

  // Colours: both or neither.
  const colour = (k) => has(ad, k) && !/^#[0-9a-f]{6}$/i.test(String(ad[k]).trim());
  for (const k of ["main_color", "accent_color"]) if (colour(k)) A("error", k, `A colour is written like #1a73e8, not ${JSON.stringify(ad[k])}`);
  if (has(ad, "main_color") !== has(ad, "accent_color")) A("error", has(ad, "main_color") ? "accent_color" : "main_color", "Give the main and the accent colour together, or neither");
}

//
// Targeting (GA9.2)
//

/** What is wrong with a launch's targeting rows. `at(table, row)` makes a row's problem writer. */
function targetProblems(model, at, groupIds) {
  const seen = new Set();
  for (const t of model.targets) {
    const T = at("ga_launch_targets", t);
    if (!has(t, "group")) T("error", "group", "Targeting belongs to one of the launch's ad groups");
    else if (!groupIds.has(t.group)) T("error", "group", "The ad group is not one of the launch's");
    if (!TARGET_KINDS.includes(t.kind)) {
      T("error", "kind", `The kind is ${join(TARGET_KINDS, "or")}`);
      continue;
    }
    let key = null;
    if (t.kind === "segment" || t.kind === "topic") {
      if (!/^[1-9][0-9]*$/.test(String(t.google_id ?? "").trim())) T("error", "google_id", `A ${t.kind} is Google's id, a number: find it with a targeting search`);
      else key = String(t.google_id).trim();
    } else if (t.kind === "placement") {
      const site = siteOf(t.url);
      if (!site) T("error", "url", `A placement is a site's address, like news.example: not ${JSON.stringify(t.url ?? "")}`);
      else key = site;
    } else {
      if (!has(t, "name")) T("error", "name", "A custom segment needs a name: it is made at Google under it");
      const members = list(t.members);
      if (!members.length) T("error", "members", 'A custom segment needs words or sites: [{"type": "KEYWORD", "value": "…"}]');
      for (const m of members) {
        const type = String(m?.type || "").toUpperCase();
        const value = String(m?.value ?? "").trim();
        if (!MEMBER_TYPES.includes(type)) T("error", "members", `A member is a KEYWORD or a URL, not ${JSON.stringify(m)}`);
        else if (!value) T("error", "members", `A ${type.toLowerCase()} member is empty`);
        else if (type === "KEYWORD" && (value.length > MEMBER_KEYWORD.chars || value.split(/\s+/).length > MEMBER_KEYWORD.words)) {
          T("error", "members", `"${value}" is too long: a custom segment's words are at most ${MEMBER_KEYWORD.chars} characters and ${MEMBER_KEYWORD.words} words`);
        } else if (type === "URL" && !siteOf(value)) T("error", "members", `"${value}" is not a site's address`);
      }
      key = String(t.name || "").trim().toLowerCase();
    }
    if (key !== null) {
      const k = `${t.group}|${t.kind}|${t.negative ? 1 : 0}|${key}`;
      if (seen.has(k)) T("warning", t.kind === "placement" ? "url" : t.kind === "custom_segment" ? "name" : "google_id", "The same targeting is there twice");
      seen.add(k);
    }
  }
}

/** The warnings about who a Display launch reaches: optimised targeting, and an ad group targeting no one in particular. */
function reachProblems(model, warn, at) {
  const { launch, groups, targets } = model;
  if (launch.optimized_targeting) {
    warn("optimized_targeting", "Optimised targeting is on: Google shows the ads to people beyond the audiences chosen, where it expects them to convert");
  }
  for (const g of groups) {
    if (targets.some((t) => t.group === g.id && !t.negative)) continue;
    at("ga_launch_groups", g)(
      "warning",
      null,
      launch.optimized_targeting
        ? "No audiences, topics or placements: Google finds the people itself, anywhere on the Display Network in the campaign's locations"
        : "No audiences, topics or placements: the ads show across the whole Display Network to anyone in the campaign's locations",
    );
  }
}

//
// Brand safety (GA9.3)
//

/** What a client's brand safety settings say to exclude: `{ labels, sites, problems }`. */
function safetyOf(row) {
  const problems = [];
  const labels = [];
  for (const l of list(row?.excluded_content)) {
    const v = String(l).trim().toUpperCase();
    if (!CONTENT_LABELS.includes(v)) problems.push(`${JSON.stringify(l)} is not one of Google's content labels (${CONTENT_LABELS.slice(0, 6).join(", ")}, …)`);
    else if (!labels.includes(v)) labels.push(v);
  }
  const sites = [];
  for (const line of sitesOf(row?.excluded_placements)) {
    const s = siteOf(line);
    if (!s) problems.push(`${JSON.stringify(line)} is not a site's address`);
    else if (!sites.includes(s)) sites.push(s);
  }
  return { labels, sites, problems };
}

/** What an account lacks of a client's brand safety settings, from its exclusions as the mirror has them: `{ labels, sites }`. */
function missingAt(safety, exclusions) {
  const have = exclusions.filter((e) => e.at_google !== false);
  const labels = new Set(have.map((e) => e.content_label).filter(Boolean));
  const sites = new Set(have.map((e) => siteOf(e.placement)).filter(Boolean));
  return { labels: safety.labels.filter((l) => !labels.has(l)), sites: safety.sites.filter((s) => !sites.has(s)) };
}

/** The brand safety warnings of a launch to an account (Display, Performance Max, Demand Gen). */
function safetyProblems(model, warn) {
  const { client, account } = model;
  if (!client || !account) return;
  if (!model.safety) {
    warn("client", `${client.name} has no brand safety settings, so nothing keeps the ads from sensitive content Google allows: add them in Google ads brand safety`);
    return;
  }
  const safety = safetyOf(model.safety);
  if (!safety.labels.length && !safety.sites.length) {
    warn("client", `${client.name}'s brand safety settings exclude nothing`);
    return;
  }
  const missing = missingAt(safety, model.exclusions || []);
  const what = [...missing.labels.map((l) => l.toLowerCase().replace(/_/g, " ")), ...missing.sites];
  if (what.length) {
    warn("account", `The account does not exclude ${join(what.slice(0, 5))}${what.length > 5 ? ` and ${what.length - 5} more` : ""}, as ${client.name}'s brand safety settings say: tick Apply on them`);
  }
}

/** The operations that add what an account lacks: account-level exclusions, one each. */
function exclusionOperations(missing) {
  return [
    ...missing.labels.map((type) => ({ customerNegativeCriterionOperation: { create: { contentLabel: { type } } } })),
    ...missing.sites.map((url) => ({ customerNegativeCriterionOperation: { create: { placement: { url } } } })),
  ];
}

//
// What is sent (GA9.1, GA9.2)
//

/** A targeting row as an ad group criterion's body, or null for a custom segment not yet at the account. */
function criterionOf(t, customer, customAudiences) {
  if (t.kind === "segment") return { userInterest: { userInterestCategory: `customers/${customer}/userInterests/${String(t.google_id).trim()}` } };
  if (t.kind === "topic") return { topic: { topicConstant: `topicConstants/${String(t.google_id).trim()}` } };
  if (t.kind === "placement") return { placement: { url: siteOf(t.url) } };
  const rn = customAudiences.get(t.id);
  return rn ? { customAudience: { customAudience: rn } } : null;
}

/** A custom segment as Google's `CustomAudience`, for `customAudiences:mutate`. */
function customAudienceOf(t, launch) {
  return {
    create: {
      name: String(t.name).trim(),
      description: `Made for the launch ${launch.name}`,
      type: "AUTO",
      members: list(t.members).map((m) => {
        const type = String(m.type).toUpperCase();
        const value = String(m.value).trim();
        return type === "URL" ? { memberType: "URL", url: /^https?:\/\//i.test(value) ? value : `https://${value}` } : { memberType: "KEYWORD", keyword: value };
      }),
    },
  };
}

/** A responsive display ad's body. `uploads` maps a media id to its image asset; `video` a ga_videos id to its video asset. */
function adOf(ad, model, url, uploads, video) {
  const texts = (field) => textsOf(ad[field]).map((t) => ({ text: t.text }));
  const shapes = shapesOf(ad, model.media);
  const rda = {
    headlines: texts("headlines"),
    longHeadline: { text: String(ad.long_headline).trim() },
    descriptions: texts("descriptions"),
    businessName: String(ad.business_name).trim(),
  };
  for (const [shape, field] of Object.entries(AD_FIELD)) {
    const assets = shapes[shape].map((id) => uploads.get(id)).filter(Boolean);
    if (assets.length) rda[field] = assets.map((asset) => ({ asset }));
  }
  const videos = ids(ad.videos).map((id) => video.get(id)).filter(Boolean);
  if (videos.length) rda.youtubeVideos = videos.map((asset) => ({ asset }));
  if (has(ad, "call_to_action")) rda.callToActionText = String(ad.call_to_action).trim();
  if (has(ad, "main_color") && has(ad, "accent_color")) Object.assign(rda, { mainColor: String(ad.main_color).trim(), accentColor: String(ad.accent_color).trim() });
  return { finalUrls: [url], responsiveDisplayAd: rda };
}

/** The media library ids a Display launch's ads use (pictures and logos), for uploading to the account. */
const mediaOf = (ads) => [...new Set(ads.flatMap((a) => [...ids(a.pictures), ...ids(a.logos)]).filter(Number.isInteger))];

//
// The sketch (GA9.4)
//

const SKETCH_NOTE =
  "A sketch of which parts go into each shape, made by the module: not Google's rendering. Google picks, crops and combines the parts itself for each site, and gives no preview of a responsive display ad before it runs.";

/** The parts of a responsive display ad at each shape Google makes, as the module sketches them. */
function sketchOf(ad, model) {
  const shapes = shapesOf(ad, model.media);
  const file = (id) => (id === undefined ? null : { media: id, name: model.media.get(id)?.name ?? null, shape: null });
  const pic = (shape) => {
    const f = file(shapes[shape][0]);
    return f ? { ...f, shape: SHAPES[shape].ratio_name } : null;
  };
  const texts = (field) => textsOf(ad[field]).map((t) => t.text);
  const [headline = null] = texts("headlines");
  const [description = null] = texts("descriptions");
  const square = pic("LOGO");
  const wide = pic("LANDSCAPE_LOGO");
  const parts = {
    business_name: ad.business_name || null,
    call_to_action: ad.call_to_action || "(Google's choice)",
    colours: ad.main_color && ad.accent_color ? { main: ad.main_color, accent: ad.accent_color } : "(Google's choice)",
  };
  return {
    note: SKETCH_NOTE,
    counts: {
      headlines: texts("headlines").length,
      descriptions: texts("descriptions").length,
      landscape_pictures: shapes.MARKETING_IMAGE.length,
      square_pictures: shapes.SQUARE_MARKETING_IMAGE.length,
      logos: shapes.LOGO.length + shapes.LANDSCAPE_LOGO.length,
      videos: ids(ad.videos).length,
    },
    formats: [
      { format: "Landscape banner (like 300 × 157 or 728 × 90)", picture: pic("MARKETING_IMAGE"), logo: wide || square, headline, description, ...parts },
      { format: "Square or tall banner (like 300 × 250 or 300 × 600)", picture: pic("SQUARE_MARKETING_IMAGE"), logo: square || wide, headline: ad.long_headline || headline, description, ...parts },
      { format: "Native (in a site's own style)", picture: pic("MARKETING_IMAGE") || pic("SQUARE_MARKETING_IMAGE"), logo: square, headline: ad.long_headline || headline, description, ...parts },
      { format: "Text only", picture: null, logo: null, headline, description, ...parts },
    ],
  };
}

module.exports = {
  textsOf,
  RDA,
  PICTURE_SHAPES,
  LOGO_SHAPES,
  TARGET_KINDS,
  CONTENT_LABELS,
  SKETCH_NOTE,
  siteOf,
  shapesOf,
  adProblems,
  targetProblems,
  reachProblems,
  safetyOf,
  missingAt,
  safetyProblems,
  exclusionOperations,
  criterionOf,
  customAudienceOf,
  adOf,
  mediaOf,
  sketchOf,
};
