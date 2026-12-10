// **Demand Gen launches** (TODO-google-ads GA10.2): picture and video ads on YouTube, Discover and
// Gmail (and, unless the launch says otherwise, Google's Display Network and Maps), from the same media
// library and copy as Display and Performance Max. `launches.js` reviews and sends a launch; it asks
// this file about a Demand Gen one.
//
// - **Two kinds of ad**, told apart by whether the ad has videos:
//   - a **picture ad** (v26 `DemandGenMultiAssetAdInfo`): 1 to 5 headlines, 1 to 5 descriptions of up
//     to 90 characters, the business name (up to 25), 1 to 5 square logos, and up to 20 pictures,
//     landscape (1.91:1) or square at least, portrait (4:5) and tall (9:16) besides;
//   - a **video ad** (`DemandGenVideoResponsiveAdInfo`): 1 to 5 YouTube videos of 5 seconds or more,
//     headlines, long headlines (up to 90) and descriptions (up to 90), the business name, a square
//     logo, and a call to action of Google's list.
//   A picture ad's call to action is a text Google knows ("Order now" is refused); every Demand Gen
//   ad has a name, which Google requires of a video ad.
//   Headlines are up to 40 characters: the Help Center's Demand Gen specifications (answers 17140672
//   and 17141078, read 10 December 2026) say 40, where the v26 reference of the picture ad says 30.
//   Those pages ask for 3 headlines, long headlines and descriptions at least, which is a warning:
//   the API takes one. Videos under 10 seconds do not show in YouTube's in-stream places, also a
//   warning.
// - **Where it shows** is the launch's `channels`, which v26 sets per ad group
//   (`demand_gen_ad_group_settings.channel_controls`): empty is every channel Google has.
// - **Targeting.** A new Demand Gen campaign has v26's upgraded targeting, so its locations and
//   languages are criteria of each ad group, not the campaign; the launch's are sent on every ad group.
//   Audiences are the ad group's segments and custom segments, made into one `Audience` per ad group
//   (the API guide's Demand Gen audience targeting: `audience_setting.use_audience_grouped` and an
//   ad group criterion naming the audience). Topics and placements are Display's.
// - The budget is the campaign's own (Demand Gen cannot share one), and Google has a smallest daily
//   budget (5 US dollars or the like, by currency), which its check says.

"use strict";

const { textsOf } = require("./display.js");
const pmax = require("./pmax.js");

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

/** Google's limits on Demand Gen ads (v26 reference, and the Help Center's specifications). */
const DG = {
  picture: {
    headlines: { what: "headline", min: 1, max: 5, width: 40 },
    descriptions: { what: "description", min: 1, max: 5, width: 90 },
    pictures: 20,
    logos: { min: 1, max: 5 },
  },
  video: {
    headlines: { what: "headline", min: 1, max: null, width: 40 },
    long_headlines: { what: "long headline", min: 1, max: null, width: 90 },
    descriptions: { what: "description", min: 1, max: null, width: 90 },
    videos: { min: 1, max: 5, seconds: 5, in_stream: 10 },
  },
  /** How many of each text the Help Center asks for. */
  asked: 3,
  business_name: 25,
};
const PICTURE_SHAPES = ["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE", "PORTRAIT_MARKETING_IMAGE", "TALL_PORTRAIT_MARKETING_IMAGE"];
const LOGO_SHAPES = ["LOGO"];
/** Each shape's field in `DemandGenMultiAssetAdInfo`. */
const AD_FIELD = { MARKETING_IMAGE: "marketingImages", SQUARE_MARKETING_IMAGE: "squareMarketingImages", PORTRAIT_MARKETING_IMAGE: "portraitMarketingImages", TALL_PORTRAIT_MARKETING_IMAGE: "tallPortraitMarketingImages", LOGO: "logoImages" };
/** The channels a Demand Gen ad group may be limited to (v26 `DemandGenSelectedChannels`). */
const CHANNELS = { youtube_in_feed: "youtubeInFeed", youtube_in_stream: "youtubeInStream", youtube_shorts: "youtubeShorts", discover: "discover", gmail: "gmail", display: "display", maps: "maps" };
const TARGET_KINDS = ["segment", "custom_segment"];

/**
 * The calls to action a picture ad takes, as text. Google refused "Order now"
 * (`adError.INVALID_CALL_TO_ACTION_TEXT`) and documents no list; these are Performance Max's, in
 * the words Google shows them in (*unchecked* but for Shop now, which the hand check sends).
 */
const PICTURE_CALLS_TO_ACTION = ["Apply now", "Book now", "Contact us", "Download", "Get quote", "Learn more", "Shop now", "Sign up", "Subscribe"];
/** A picture ad's call to action as Google's text, or null when it is none of them. */
function callToActionTextOf(ad) {
  const key = (s) => String(s).trim().toLowerCase().replace(/[\s_-]+/g, " ");
  return PICTURE_CALLS_TO_ACTION.find((t) => key(t) === key(ad.call_to_action)) || null;
}

/** An ad's name at Google: Demand Gen video ads need one (`fieldError.REQUIRED` on `ad.name`), so every Demand Gen ad has one. */
const nameOf = (ad, launch) => (has(ad, "name") ? String(ad.name).trim() : `${launch.name}, ad ${ad.id}`).slice(0, 255);

/** Whether an ad is a video ad: one with videos. */
const isVideo = (ad) => ids(ad.videos).length > 0;

//
// The review (GA10.2)
//

/** Texts the Help Center asks 3 of: fewer is a warning. */
function fewProblems(texts, what, field, A) {
  if (texts.length && texts.length < DG.asked) A("warning", field, `Google asks for ${DG.asked} ${what}s or more, so it has more to combine; it has ${texts.length}`);
}

/** What is wrong with a Demand Gen ad, a picture ad or a video ad. */
function adProblems(ad, model, A, widthOf) {
  const video = isVideo(ad);
  const kind = video ? "A Demand Gen video ad" : "A Demand Gen picture ad";
  const r = video ? DG.video : DG.picture;
  const headlines = textsOf(ad.headlines);
  const descriptions = textsOf(ad.descriptions);
  pmax.textProblems(headlines, r.headlines, "headlines", A, widthOf, kind);
  pmax.textProblems(descriptions, r.descriptions, "descriptions", A, widthOf, kind);
  fewProblems(headlines, "headline", "headlines", A);
  fewProblems(descriptions, "description", "descriptions", A);
  if (!has(ad, "business_name")) A("error", "business_name", `${kind} needs the business name`);
  else if (widthOf(String(ad.business_name).trim()) > DG.business_name) A("error", "business_name", `The business name is at most ${DG.business_name} characters; "${ad.business_name}" is ${widthOf(String(ad.business_name).trim())}`);
  if (has(ad, "main_color") || has(ad, "accent_color")) A("warning", has(ad, "main_color") ? "main_color" : "accent_color", "Colours are for Display ads: a Demand Gen ad has none, and they are not sent");

  if (video) {
    const long = pmax.longHeadlinesOf(ad);
    const longField = pmax.longHeadlineField(ad);
    pmax.textProblems(long, r.long_headlines, longField, A, widthOf, kind);
    fewProblems(long, "long headline", longField, A);
    const n = ids(ad.videos).length;
    if (n > r.videos.max) A("error", "videos", `${kind} has at most ${r.videos.max} videos; it has ${n}`);
    pmax.videoProblems(ad, model, A, { max: null, seconds: r.videos.seconds, serves: r.videos.in_stream, serves_where: "in YouTube's in-stream places" });
    if (ids(ad.pictures).length) A("error", "pictures", "A video ad takes no pictures: make a picture ad of them, beside it in the ad group");
    pmax.mediaProblems({ ...ad, pictures: [] }, model, A, PICTURE_SHAPES, LOGO_SHAPES);
    if (!pmax.placed(ad, model.media, [], LOGO_SHAPES).LOGO.length) A("error", "logos", `${kind} needs a square logo`);
    pmax.callToActionProblems(ad, A);
    pmax.pathProblems(ad, A, widthOf, "A breadcrumb");
  } else {
    if (pmax.longHeadlinesOf(ad).length) A("warning", pmax.longHeadlineField(ad), "A picture ad has no long headline: it is not sent. Long headlines are for video ads");
    if (has(ad, "path1") || has(ad, "path2")) A("warning", has(ad, "path1") ? "path1" : "path2", "A picture ad has no display path: it is not sent");
    pmax.mediaProblems(ad, model, A, PICTURE_SHAPES, LOGO_SHAPES);
    const shapes = pmax.placed(ad, model.media, PICTURE_SHAPES, LOGO_SHAPES);
    const pictures = PICTURE_SHAPES.reduce((n, s) => n + shapes[s].length, 0);
    if (!shapes.MARKETING_IMAGE.length && !shapes.SQUARE_MARKETING_IMAGE.length) A("error", "pictures", `${kind} needs a landscape (1.91:1) or a square picture`);
    if (pictures > r.pictures) A("error", "pictures", `${kind} has at most ${r.pictures} pictures; it has ${pictures}`);
    if (shapes.LOGO.length < r.logos.min) A("error", "logos", `${kind} needs a square logo`);
    if (shapes.LOGO.length > r.logos.max) A("error", "logos", `${kind} has at most ${r.logos.max} logos; it has ${shapes.LOGO.length}`);
    if (has(ad, "call_to_action") && !callToActionTextOf(ad)) A("error", "call_to_action", `A picture ad's call to action is one of ${PICTURE_CALLS_TO_ACTION.join(", ")}; or leave it empty for Google's choice`);
  }
}

/** The launch's channels, checked: `{ channels, problems }`; empty is every channel. */
function channelsOf(launch) {
  const channels = [];
  const problems = [];
  for (const c of list(launch.channels)) {
    const v = String(c).trim().toLowerCase();
    if (!CHANNELS[v]) problems.push(`${JSON.stringify(c)} is not a channel: ${join(Object.keys(CHANNELS), "or")}`);
    else if (!channels.includes(v)) channels.push(v);
  }
  return { channels, problems };
}

/** What is wrong with a Demand Gen launch's own settings and targeting. */
function launchProblems(model, err, warn, at, groupIds, display) {
  const { channels, problems } = channelsOf(model.launch);
  for (const p of problems) err("channels", p);
  if (channels.length && !channels.some((c) => c.startsWith("youtube")) && model.ads.some(isVideo)) warn("channels", "The launch has video ads but no YouTube channel, where video ads show most");
  const seen = new Set();
  for (const t of model.targets) {
    const T = at("ga_launch_targets", t);
    if (!has(t, "group")) T("error", "group", "Targeting belongs to one of the launch's ad groups");
    else if (!groupIds.has(t.group)) T("error", "group", "The ad group is not one of the launch's");
    if (!TARGET_KINDS.includes(t.kind)) {
      T("error", "kind", "A Demand Gen ad group is targeted by audience segments and custom segments: topics and placements are for Display launches");
      continue;
    }
    if (t.negative) T("error", "negative", "Exclusions are not made here for Demand Gen: leave the row out");
    const key = pmax.segmentProblems(t, T, display);
    const k = `${t.group}|${t.kind}|${key}`;
    if (key && seen.has(k)) T("warning", t.kind === "segment" ? "google_id" : "name", "The same targeting is there twice");
    seen.add(k);
  }
  for (const g of model.groups) {
    if (!model.targets.some((t) => t.group === g.id && !t.negative)) {
      at("ga_launch_groups", g)("warning", null, "No audience: Google shows the ads to anyone in the campaign's locations it expects to respond");
    }
  }
}

//
// What is sent (GA10.2)
//

/** The campaign's own Demand Gen fields: upgraded targeting, so locations and languages are the ad groups'. */
const campaignFields = () => ({ demandGenCampaignSettings: { upgradedTargeting: true } });

/** An ad group's channel controls. */
function channelControlsOf(launch) {
  const { channels } = channelsOf(launch);
  if (!channels.length) return { channelStrategy: "ALL_CHANNELS" };
  return { selectedChannels: Object.fromEntries(Object.entries(CHANNELS).map(([k, f]) => [f, channels.includes(k)])) };
}

/** A Demand Gen ad's body: a picture ad or a video ad. `o` is what `operationsOf` shares. */
function adOf(ad, model, url, o) {
  const texts = (value) => textsOf(value).map((t) => ({ text: t.text }));
  const shapes = pmax.placed(ad, model.media, isVideo(ad) ? [] : PICTURE_SHAPES, LOGO_SHAPES);
  const images = (shape) => shapes[shape].map((id) => o.uploads.get(id)).filter(Boolean).map((asset) => ({ asset }));
  if (!isVideo(ad)) {
    const body = { headlines: texts(ad.headlines), descriptions: texts(ad.descriptions), businessName: String(ad.business_name).trim() };
    for (const [shape, field] of Object.entries(AD_FIELD)) if (images(shape).length) body[field] = images(shape);
    if (has(ad, "call_to_action")) body.callToActionText = callToActionTextOf(ad);
    return { name: nameOf(ad, model.launch), finalUrls: [url], demandGenMultiAssetAd: body };
  }
  const body = {
    headlines: texts(ad.headlines),
    longHeadlines: pmax.longHeadlinesOf(ad).map((t) => ({ text: t.text })),
    descriptions: texts(ad.descriptions),
    videos: ids(ad.videos).map((id) => o.video(ad, id)).filter(Boolean).map((asset) => ({ asset })),
    logoImages: images("LOGO"),
    businessName: { text: String(ad.business_name).trim() },
  };
  if (has(ad, "call_to_action")) {
    const asset = o.temp("assets");
    o.add(ad, "ga_launch_ads", { assetOperation: { create: { resourceName: asset, callToActionAsset: { callToAction: pmax.callToActionOf(ad) } } } });
    body.callToActions = [{ asset }];
  }
  if (has(ad, "path1")) body.breadcrumb1 = ad.path1;
  if (has(ad, "path2")) body.breadcrumb2 = ad.path2;
  return { name: nameOf(ad, model.launch), finalUrls: [url], demandGenVideoResponsiveAd: body };
}

/**
 * The operations that make the ad groups, their locations, languages and audiences, and their ads.
 * `o` is what `operationsOf` shares: `{ temp, add, campaign, customer, uploads, video(ad, id), customAudiences, left }`.
 */
function groupOperations(model, reviewed, o) {
  const { launch, groups, ads } = model;
  for (const g of groups) {
    const group = o.temp("adGroups");
    o.add(g, "ga_launch_groups", {
      adGroupOperation: {
        create: {
          resourceName: group, campaign: o.campaign, name: g.name, status: "PAUSED",
          audienceSetting: { useAudienceGrouped: true },
          demandGenAdGroupSettings: { channelControls: channelControlsOf(launch) },
        },
      },
    });
    const criterion = (row, table, body) => o.add(row, table, { adGroupCriterionOperation: { create: { adGroup: group, status: "ENABLED", ...body } } });
    for (const id of list(launch.locations)) criterion(launch, "ga_launches", { location: { geoTargetConstant: `geoTargetConstants/${Number(id)}` } });
    for (const id of list(launch.excluded_locations)) criterion(launch, "ga_launches", { negative: true, location: { geoTargetConstant: `geoTargetConstants/${Number(id)}` } });
    for (const id of list(launch.languages)) criterion(launch, "ga_launches", { language: { languageConstant: `languageConstants/${Number(id)}` } });
    // One audience of the ad group's segments.
    const mine = (model.targets || []).filter((t) => t.group === g.id && !t.negative && TARGET_KINDS.includes(t.kind));
    for (const t of mine.filter((t) => t.kind === "custom_segment" && !o.customAudiences.has(t.id))) o.left.push(t);
    const segments = pmax.segmentsOf(mine, o.customer, o.customAudiences);
    if (segments.length) {
      const audience = o.temp("audiences");
      o.add(mine[0], "ga_launch_targets", {
        audienceOperation: {
          create: { resourceName: audience, name: `${launch.name} / ${g.name} (launch ${launch.id})`.slice(0, 255), description: `Made for the launch ${launch.name}`, dimensions: [{ audienceSegments: { segments } }] },
        },
      });
      criterion(mine[0], "ga_launch_targets", { audience: { audience } });
    }
    for (const ad of ads.filter((a) => a.group === g.id)) {
      const body = adOf(ad, model, reviewed.urls.get(`ga_launch_ads:${ad.id}`), o);
      o.add(ad, "ga_launch_ads", { adGroupAdOperation: { create: { adGroup: group, status: "PAUSED", ad: body } } });
    }
  }
}

module.exports = {
  DG,
  PICTURE_SHAPES,
  LOGO_SHAPES,
  CHANNELS,
  PICTURE_CALLS_TO_ACTION,
  TARGET_KINDS,
  isVideo,
  adProblems,
  channelsOf,
  launchProblems,
  campaignFields,
  channelControlsOf,
  adOf,
  groupOperations,
};
