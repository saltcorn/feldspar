// **Sources** (TODO-web-analytics WA2.6): what a landing URL and a referrer say about where a visit
// came from.
//
// A session's source is its entry page view's, in order:
// 1. its `utm_*` parameters, when it has any;
// 2. else a click id: `gclid`/`gbraid`/`wbraid` → google / cpc, `msclkid` → bing / cpc,
//    `ttclid` → tiktok / paid, `li_fat_id` → linkedin / paid, `fbclid` → facebook with the medium
//    unknown (Meta adds it to organic links too);
// 3. else the referrer, unless it is one of the instance's own hosts (all applications are one
//    property): a search engine is `organic`, a social network `social`, anything else `referral`;
// 4. else `(direct)` / `(none)`.

"use strict";

const { CLICK_IDS, clickIdsOf } = require("./clicks.js");
const { lines } = require("./exclusions.js");

const UTM = ["utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_id"];

/** The URL parameter a cross-domain link carries the session in (WA2.6, WA2.8). */
const LINK_PARAM = "_vs";

/** The extra parameters kept by default: Google's and Meta's ValueTrack and URL parameters. */
const DEFAULT_PARAMS = ["campaignid", "adgroupid", "creative", "keyword", "matchtype", "network", "campaign_id", "adset_id", "ad_id", "placement"].join("\n");

/** Text cut to `n` characters, or null for nothing. */
function cap(value, n) {
  if (value === undefined || value === null) return null;
  const text = String(value).trim();
  return text ? text.slice(0, n) : null;
}

/** A URL, or null. */
function parseUrl(text, base) {
  if (typeof text !== "string" || !text || text.length > 4096) return null;
  try {
    return new URL(text, base);
  } catch (_) {
    return null;
  }
}

/** A host without its port, lower-cased. */
const hostname = (host) => String(host || "").toLowerCase().replace(/:\d+$/, "").replace(/^\[|\]$/g, "");

/** The parameter names the settings keep, beyond `utm_*`. */
function keptParams(configuration) {
  const text = configuration && typeof configuration.keep_params === "string" ? configuration.keep_params : DEFAULT_PARAMS;
  return lines(text.replace(/,/g, "\n")).filter((p) => /^[A-Za-z0-9_.-]{1,64}$/.test(p));
}

/** What a landing URL says: its path, `utm_*`, click ids, the kept parameters and a linked session. */
function landingOf(url, keep = []) {
  const q = url.searchParams;
  const utm = {};
  for (const name of UTM) utm[name] = cap(q.get(name), 256);
  const params = {};
  for (const name of keep) {
    const value = cap(q.get(name), 256);
    if (value !== null) params[name] = value;
  }
  const clicks = clickIdsOf(q);
  const linked = q.get(LINK_PARAM);
  return {
    path: cap(url.pathname, 1024) || "/",
    utm,
    clicks,
    click_platform: clicks.length ? clicks[0].platform : null,
    params: Object.keys(params).length ? params : null,
    linked: linked && /^[0-9a-f]{32}$/.test(linked) ? linked : null,
  };
}

/** A referrer as `{ host, path, internal }`, or null when there is none. */
function referrerOf(text, hosts = []) {
  const url = parseUrl(text);
  if (!url || !/^https?:$/.test(url.protocol)) return null;
  const host = hostname(url.host);
  const internal = hosts.some((h) => hostname(h) === host);
  return { host, path: cap(url.pathname, 1024), internal };
}

/** Search engines and social networks, by a part of their host. */
const SEARCH = [
  [/(^|\.)google\.[a-z.]+$/, "google"],
  [/(^|\.)bing\.com$/, "bing"],
  [/(^|\.)duckduckgo\.com$/, "duckduckgo"],
  [/(^|\.)search\.yahoo\.com$|(^|\.)yahoo\.[a-z.]+$/, "yahoo"],
  [/(^|\.)ecosia\.org$/, "ecosia"],
  [/(^|\.)baidu\.com$/, "baidu"],
  [/(^|\.)yandex\.[a-z.]+$/, "yandex"],
  [/(^|\.)search\.brave\.com$/, "brave"],
  [/(^|\.)qwant\.com$/, "qwant"],
];
const SOCIAL = [
  [/(^|\.)facebook\.com$|(^|\.)fb\.me$/, "facebook"],
  [/(^|\.)instagram\.com$/, "instagram"],
  [/(^|\.)t\.co$|(^|\.)twitter\.com$|(^|\.)x\.com$/, "x"],
  [/(^|\.)linkedin\.com$|(^|\.)lnkd\.in$/, "linkedin"],
  [/(^|\.)reddit\.com$/, "reddit"],
  [/(^|\.)youtube\.com$|(^|\.)youtu\.be$/, "youtube"],
  [/(^|\.)tiktok\.com$/, "tiktok"],
  [/(^|\.)pinterest\.[a-z.]+$/, "pinterest"],
  [/(^|\.)threads\.net$/, "threads"],
  [/(^|\.)bsky\.app$/, "bluesky"],
  [/(^|\.)mastodon\.social$/, "mastodon"],
];

/** The source / medium a click id platform implies. */
function clickSource(platform) {
  const entry = Object.values(CLICK_IDS).find((c) => c.platform === platform);
  return entry ? { source: entry.source, medium: entry.medium } : null;
}

/**
 * Where a page view says its visit came from: `{ source, medium, campaign, term, content, id, via }`,
 * `via` being `utm`, `click`, `referrer` or `direct`. Takes a `vc_pageviews` row (or the same
 * fields): its `utm_*`, `click_platform` and `referrer_host`.
 */
function sourceOf(row) {
  const r = row || {};
  if (UTM.some((name) => r[name])) {
    return {
      source: r.utm_source || null,
      medium: r.utm_medium || null,
      campaign: r.utm_campaign || null,
      term: r.utm_term || null,
      content: r.utm_content || null,
      id: r.utm_id || null,
      via: "utm",
    };
  }
  const none = { campaign: null, term: null, content: null, id: null };
  const clicked = r.click_platform ? clickSource(r.click_platform) : null;
  if (clicked) return { ...clicked, ...none, via: "click" };
  if (r.referrer_host) {
    const host = r.referrer_host;
    const search = SEARCH.find(([re]) => re.test(host));
    if (search) return { source: search[1], medium: "organic", ...none, via: "referrer" };
    const social = SOCIAL.find(([re]) => re.test(host));
    if (social) return { source: social[1], medium: "social", ...none, via: "referrer" };
    return { source: host.replace(/^www\./, ""), medium: "referral", ...none, via: "referrer" };
  }
  return { source: "(direct)", medium: "(none)", ...none, via: "direct" };
}

/** A visitor's first source, as `vc_visitors.first_source` keeps it: the page view's source, its
 * landing path and referrer, its `utm_*` and the click ids' kinds (not their values: those are
 * `vc_clicks`', and only with advertising allowed). */
function firstSourceOf(row, clicks = []) {
  const utm = {};
  for (const name of UTM) if (row[name]) utm[name] = row[name];
  return {
    ...sourceOf(row),
    landing_path: row.path || null,
    referrer_host: row.referrer_host || null,
    referrer_path: row.referrer_path || null,
    utm,
    clicks: clicks.map((c) => ({ platform: c.platform, kind: c.kind })),
    params: row.params || null,
  };
}

module.exports = {
  UTM,
  LINK_PARAM,
  DEFAULT_PARAMS,
  cap,
  parseUrl,
  hostname,
  keptParams,
  landingOf,
  referrerOf,
  sourceOf,
  firstSourceOf,
};
