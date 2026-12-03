// **What an ad says and what it is made of** (TODO-meta-ads MA1.6): v1's ad text and media
// resolution, carried over from `@saltcorn/meta-marketing-api` with its behaviour unchanged —
// placements, ads that boost a page post (read with a token for the page), pictures named by
// image hash, and films whose address only the ad's preview gives out.
//
// What changed: calls go through `graph.js` with a connection rather than v1's configuration; a
// preview page is fetched only from Meta's own host (or the connection's Graph address, in tests),
// never with a token; the ad account is passed (`opts.account_id`), as there is no default one;
// page tokens are cached under a hash of the token, never the token; and v1's `log_requests`
// console lines are the connection's `log`, which is given no secret.

"use strict";

const crypto = require("node:crypto");
const { Buffer } = require("node:buffer");
const { graphFetch, actId, getAdPreview, scrub } = require("./graph.js");

/** A line for the connection's log, if it keeps one, with no secret in it. */
const logLine = (cfg, ...parts) => {
  if (typeof cfg?.log === "function") cfg.log(scrub(parts.join(" "), cfg));
};

/** The hosts a preview page may be fetched from: Meta's, and the connection's own Graph address
 * when that is this machine (a test's fake Graph server). */
const PREVIEW_HOSTS = new Set(["www.facebook.com"]);
const previewAllowed = (src, cfg) => {
  let url;
  try {
    url = new URL(src);
  } catch {
    return false;
  }
  if (url.protocol === "https:" && PREVIEW_HOSTS.has(url.hostname)) return true;
  try {
    const base = new URL(cfg?.graph_base_url);
    return ["localhost", "127.0.0.1", "[::1]"].includes(base.hostname) && url.origin === base.origin;
  } catch {
    return false;
  }
};

// Where the wording of an ad can be found: the headline, and the primary text
// that runs above the image. Meta puts both in a different place depending on
// how the ad was built, and nowhere at all on the creative when the ad
// promotes a post that already exists on the page.
const CREATIVE_TEXT_FIELDS = [
  "id",
  "name",
  "title",
  "body",
  "object_story_spec",
  "asset_feed_spec",
  "effective_object_story_id",
];

// Where the picture or the film of an ad can be found. As with the wording,
// Meta keeps this in a different place depending on how the ad was built.
const CREATIVE_MEDIA_FIELDS = [
  "id",
  "name",
  "account_id",
  "object_type",
  "image_url",
  "image_hash",
  "video_id",
  "thumbnail_url",
  "object_story_spec",
  "asset_feed_spec",
  "effective_object_story_id",
];

/**
 * Pull every headline out of a creative, best first. A carousel has one per
 * card and a dynamic creative can carry several for Meta to choose between,
 * so this returns a list rather than a single string.
 */
const creativeHeadlines = (creative) => {
  const spec = creative?.object_story_spec || {};
  const found = [
    creative?.title,
    spec.link_data?.name,
    spec.video_data?.title,
    spec.template_data?.name,
    ...(spec.link_data?.child_attachments || []).map((c) => c.name),
    ...(creative?.asset_feed_spec?.titles || []).map((t) => t.text),
  ];
  return [...new Set(found.filter((h) => h))];
};

/**
 * Pull every primary text out of a creative, best first. This is the longer
 * wording that runs above the image, which Meta calls the primary text in Ads
 * Manager and the body or the message in its API. As with headlines, a
 * dynamic creative can carry several.
 */
const creativeBodies = (creative) => {
  const spec = creative?.object_story_spec || {};
  const found = [
    creative?.body,
    spec.link_data?.message,
    spec.video_data?.message,
    spec.photo_data?.caption,
    spec.text_data?.message,
    spec.template_data?.message,
    ...(creative?.asset_feed_spec?.bodies || []).map((b) => b.text),
  ];
  return [...new Set(found.filter((b) => b))];
};

// A page post is only shown to a token that carries the page's own
// permissions. A token for the page can be asked for, once per page.
const PAGE_TOKEN_TTL_MS = 15 * 60 * 1000;
const pageTokenCache = new Map();

/**
 * A token for one page, from the token in the settings. Comes back null when
 * the settings token has no say over that page, which is the usual reason an
 * ad that boosts a page post has nothing to show.
 */
const getPageAccessToken = async (pageId, cfg) => {
  if (!pageId) return null;
  const key = `${cfg?.graph_base_url}|${pageId}|${crypto.createHash("sha256").update(cfg?.access_token || "").digest("hex")}`;
  const hit = pageTokenCache.get(key);
  if (hit && Date.now() - hit.at < PAGE_TOKEN_TTL_MS) return hit.token;
  let token = null;
  try {
    const json = await graphFetch(
      `/${pageId}`,
      { query: { fields: "access_token" } },
      cfg,
    );
    token = json?.access_token || null;
  } catch (e) {
    logLine(cfg, `Meta: no token for page ${pageId}`, e.message);
  }
  pageTokenCache.set(key, { token, at: Date.now() });
  return token;
};

/**
 * Which tokens to try when reading the post behind an ad, best first: one
 * for the page that owns it, then the one from the settings.
 */
const postTokens = async (creative, storyId, cfg, opts = {}) => {
  const pageId =
    creative?.object_story_spec?.page_id || `${storyId}`.split("_")[0];
  const pageToken =
    opts.page_token === false ? null : await getPageAccessToken(pageId, cfg);
  return {
    pageId,
    pageToken,
    cfgs: pageToken ? [{ ...cfg, access_token: pageToken }, cfg] : [cfg],
  };
};

/**
 * The wording of the page post an ad promotes: the post's own text, and the
 * headline of the link it carries.
 */
const storyText = async (storyId, cfg) => {
  const json = await graphFetch(
    `/${storyId}`,
    { query: { fields: "message,attachments{title,description}" } },
    cfg,
  );
  const attachment = json?.attachments?.data?.[0] || {};
  return {
    headline: attachment.title || "",
    body: json?.message || attachment.description || "",
  };
};

/**
 * The wording of an ad: { headline, body }, where body is the primary text
 * above the image. Takes an ad id, or an ad that has already been read with
 * its creative, in which case nothing is read again.
 *
 * Ads that promote a post which already exists on the page keep their wording
 * on the post, which needs a second read and a token with access to the page.
 * When that read is not allowed the wording comes back empty rather than
 * throwing.
 */
const getAdText = async (ad, cfg, opts = {}) => {
  let creative = typeof ad === "object" ? ad?.creative : null;
  if (!creative?.object_story_spec && !creative?.title && !creative?.body) {
    const fetched = await graphFetch(
      `/${typeof ad === "object" ? ad?.id : ad}`,
      { query: { fields: `creative{${CREATIVE_TEXT_FIELDS.join(",")}}` } },
      cfg,
    );
    creative = fetched?.creative;
  }
  const text = {
    headline: creativeHeadlines(creative)[0] || "",
    body: creativeBodies(creative)[0] || "",
  };
  if ((!text.headline || !text.body) && creative?.effective_object_story_id) {
    const storyId = creative.effective_object_story_id;
    const { cfgs } = await postTokens(creative, storyId, cfg, opts);
    for (const useCfg of cfgs)
      try {
        const story = await storyText(storyId, useCfg);
        return {
          headline: text.headline || story.headline,
          body: text.body || story.body,
        };
      } catch (e) {
        logLine(cfg, "Meta: could not read the post behind the ad", e.message);
      }
  }
  return text;
};

/** The headline of an ad, as getAdText */
const getAdHeadline = async (ad, cfg) => (await getAdText(ad, cfg)).headline;

/** The primary text of an ad, the wording above the image, as getAdText */
const getAdBody = async (ad, cfg) => (await getAdText(ad, cfg)).body;

//
// Media: the picture or the film an ad is built on
//

// What tells two pieces of media apart. The same picture reached by two
// routes - once by hash and once by address - is the same picture.
const MEDIA_IDS = ["video_id", "image_hash", "url"];

/**
 * Add one piece of media to the list, or, when it is already there under
 * another of its names, fill in what that entry was missing.
 */
const addMedia = (out, m) => {
  if (!m || !MEDIA_IDS.some((k) => m[k])) return;
  const same = out.find(
    (o) => o.kind === m.kind && MEDIA_IDS.some((k) => m[k] && o[k] === m[k]),
  );
  if (!same) {
    out.push(m);
    return;
  }
  Object.entries(m).forEach(([k, v]) => {
    if (v && !same[k]) same[k] = v;
  });
};

/** A carousel card, or a plain link ad, which are shaped the same way */
const linkMedia = (data) =>
  data.video_id
    ? {
        kind: "video",
        video_id: data.video_id,
        thumbnail_url: data.picture || data.image_url,
        image_hash: undefined,
        thumbnail_hash: data.image_hash,
        name: data.name,
        link: data.link,
      }
    : {
        kind: "image",
        url: data.picture || data.image_url,
        image_hash: data.image_hash,
        name: data.name,
        link: data.link,
      };

// Where an ad is mostly seen. A platform on its own means every position on it.
const MAIN_PLACEMENTS = ["facebook:feed", "instagram:stream", "facebook", "instagram"];

// The best rule priority of each piece of media on a creative that picks its
// media by placement, kept here rather than in what the caller gets back
const placementPriority = new WeakMap();

/**
 * Where a placement rule shows its asset, as platform:position, or the
 * platform alone when the rule takes every position on it. A rule that names
 * nothing is the catch-all for whatever the other rules leave over.
 */
const rulePlacements = (spec = {}) => {
  const platforms = spec.publisher_platforms?.length
    ? spec.publisher_platforms
    : Object.keys(spec)
        .filter((k) => k.endsWith("_positions"))
        .map((k) => k.replace(/_positions$/, ""));
  return platforms.flatMap((p) => {
    const positions = spec[`${p}_positions`] || [];
    return positions.length ? positions.map((pos) => `${p}:${pos}`) : [p];
  });
};

/**
 * Which placements the rules of a creative give one of its assets to, found
 * through the labels the rules and the asset share. fallback says the asset
 * is only there for the placements no other rule takes.
 */
const placementInfo = (asset, rules) => {
  const labels = asset?.adlabels || [];
  const used = rules.filter((r) =>
    [r.image_label, r.video_label].some(
      (l) => l && labels.some((a) => (l.id && a.id === l.id) || (l.name && a.name === l.name)),
    ),
  );
  if (!used.length) return {};
  const perRule = used.map((r) => rulePlacements(r.customization_spec));
  return {
    placements: [...new Set(perRule.flat())],
    fallback: perRule.every((p) => !p.length),
    priority: Math.min(...used.map((r) => r.priority ?? Number.MAX_SAFE_INTEGER)),
  };
};

const fileName = (url) => {
  try {
    return new URL(url).pathname.split("/").pop();
  } catch (e) {
    return "";
  }
};

/**
 * Put the media of a creative that picks its media by placement in order of
 * how much of the ad it is: what the feed shows, then the picture the ad is
 * known by, then what other placements show in the order Meta checks its
 * rules, then the catch-all, then anything no rule uses. Every other creative
 * keeps the order its media is shown in.
 */
const rankMedia = (media, creative) => {
  if (!media.some((m) => m.placements)) return media;
  const thumb = fileName(creative?.thumbnail_url);
  const rank = (m) => {
    if (!m.placements) return 4;
    if (m.feed) return 0;
    if (m.fallback) return 3;
    if (thumb && [m.url, m.thumbnail_url].some((u) => u && fileName(u) === thumb))
      return 1;
    return 2;
  };
  const priority = (m) => placementPriority.get(m) ?? Number.MAX_SAFE_INTEGER;
  return media.sort((a, b) => rank(a) - rank(b) || priority(a) - priority(b));
};

/**
 * Every piece of media on a creative, without reading anything further. A
 * video carries its own still as a thumbnail rather than as a picture of its
 * own, so a film never counts as a picture too.
 */
const creativeMedia = (creative) => {
  const spec = creative?.object_story_spec || {};
  const feed = creative?.asset_feed_spec || {};
  const out = [];

  if (spec.video_data)
    addMedia(out, {
      kind: "video",
      video_id: spec.video_data.video_id,
      thumbnail_url: spec.video_data.image_url,
      thumbnail_hash: spec.video_data.image_hash,
      name: spec.video_data.title,
    });
  if (spec.photo_data)
    addMedia(out, {
      kind: "image",
      url: spec.photo_data.url,
      image_hash: spec.photo_data.image_hash,
    });
  [spec.link_data, spec.template_data].forEach((data) => {
    if (!data) return;
    const children = data.child_attachments || [];
    if (children.length) children.forEach((c) => addMedia(out, linkMedia(c)));
    else addMedia(out, linkMedia(data));
  });

  // Flexible and dynamic creatives keep a pool of assets for Meta to choose
  // between, rather than one story. A creative customised by placement has
  // rules saying which asset each placement shows.
  const rules = feed.asset_customization_rules || [];
  const addAsset = (asset, m) => {
    if (rules.length) {
      const { priority, ...info } = placementInfo(asset, rules);
      Object.assign(m, info);
      if (priority !== undefined) placementPriority.set(m, priority);
    }
    addMedia(out, m);
  };
  (feed.videos || []).forEach((v) =>
    addAsset(v, {
      kind: "video",
      video_id: v.video_id,
      thumbnail_url: v.thumbnail_url,
      thumbnail_hash: v.thumbnail_hash,
    }),
  );
  (feed.images || []).forEach((i) =>
    addAsset(i, { kind: "image", url: i.url, image_hash: i.hash }),
  );
  if (rules.length) {
    // The feed shows what a rule for the feed names, and when no rule names
    // the feed, the catch-all
    const inFeed = (m) => m.placements.some((p) => MAIN_PLACEMENTS.includes(p));
    const feedRule = out.some((m) => m.placements && inFeed(m));
    out.forEach((m) => {
      if (m.placements) m.feed = feedRule ? inFeed(m) : !!m.fallback;
    });
  }

  // Last, what the creative says about itself. On many ads this is the same
  // media again, which the key above discards.
  if (creative?.video_id)
    addMedia(out, {
      kind: "video",
      video_id: creative.video_id,
      thumbnail_url: creative.thumbnail_url,
    });
  else if (creative?.image_url || creative?.image_hash)
    addMedia(out, {
      kind: "image",
      url: creative.image_url,
      image_hash: creative.image_hash,
    });

  return rankMedia(out, creative);
};

/**
 * The media on a page post an ad promotes, for ads that carry no creative of
 * their own. An album post holds its pictures one level further down.
 */
const storyMedia = async (storyId, cfg) => {
  const json = await graphFetch(
    `/${storyId}`,
    {
      query: {
        fields:
          "permalink_url,full_picture," +
          "attachments{media_type,media,target,url,subattachments{media_type,media,target}}",
      },
    },
    cfg,
  );
  const out = [];
  let album = false;
  const fromAttachment = (att) => {
    if (!att) return;
    const type = `${att.media_type || ""}`.toLowerCase();
    const still = att.media?.image?.src;
    if (type.includes("video"))
      addMedia(out, {
        kind: "video",
        video_id: att.target?.id,
        thumbnail_url: still,
      });
    else if (still) addMedia(out, { kind: "image", url: still });
  };
  (json?.attachments?.data || []).forEach((att) => {
    const subs = att.subattachments?.data || [];
    if (subs.length > 1) album = true;
    if (subs.length) subs.forEach(fromAttachment);
    else fromAttachment(att);
  });
  // full_picture is whatever the post shows in a feed. For a film that is a
  // still rather than the film, so it is offered as a thumbnail and never as
  // a picture in its own right.
  return {
    media: out,
    album,
    thumbnail_url: json?.full_picture,
    permalink_url: json?.permalink_url,
  };
};

/**
 * The media on the post an ad boosts, tried first with a token for the page
 * that owns the post and then with the token from the settings. Never
 * throws: what went wrong comes back as the reason, to be reported on the ad
 * rather than stopping a run over a whole ad set.
 */
const postMedia = async (creative, cfg, opts = {}) => {
  const storyId = creative?.effective_object_story_id;
  if (!storyId) return { media: [] };
  const { pageId, pageToken, cfgs } = await postTokens(
    creative,
    storyId,
    cfg,
    opts,
  );
  let reason;
  for (const useCfg of cfgs) {
    try {
      const post = await storyMedia(storyId, useCfg);
      if (post.media.length) return { ...post, story_id: storyId };
      reason = `the post ${storyId} behind this ad carries no picture or film`;
    } catch (e) {
      reason = `could not read the post ${storyId} behind this ad: ${e.message}`;
      logLine(cfg, `Meta: ${reason}`);
    }
  }
  if (!pageToken)
    reason = `${reason}. The access token has no say over page ${pageId}: to see what an ad that boosts a page post is made of, use a token that can also read that page, with the pages_read_engagement permission`;
  return { media: [], story_id: storyId, error: reason };
};

/**
 * Turn the ids and hashes collected above into addresses a file can be
 * downloaded from. Videos are read one at a time, pictures all in one go.
 *
 * The address of a video is only given out to a token that owns it, and it is
 * signed and short lived, so download it now rather than storing it. When it
 * cannot be read the entry keeps its id and its thumbnail.
 */
const resolveMediaUrls = async (media, accountId, cfg, opts = {}) => {
  const videos = media.filter((m) => m.kind === "video" && m.video_id);
  const readVideo = (m, useCfg) =>
    graphFetch(
      `/${m.video_id}`,
      {
        query: {
          fields: "id,source,picture,permalink_url,length,created_time",
        },
      },
      useCfg,
    );
  // A film uploaded to the page rather than to the ad account is only given
  // out to a token for that page, looked up once and only when needed
  let pageCfg;
  const forPage = async () => {
    if (pageCfg === undefined) {
      const token =
        opts.pageId && opts.page_token !== false
          ? await getPageAccessToken(opts.pageId, cfg)
          : null;
      pageCfg = token ? { ...cfg, access_token: token } : null;
    }
    return pageCfg;
  };
  for (const m of videos) {
    let v;
    try {
      v = await readVideo(m, cfg);
    } catch (e) {
      const useCfg = await forPage();
      try {
        if (!useCfg) throw e;
        v = await readVideo(m, useCfg);
      } catch (e2) {
        m.error =
          useCfg || !opts.pageId || opts.page_token === false
            ? e2.message
            : `${e.message}. The film may belong to page ${opts.pageId}, which the access token has no say over: a token that can also read that page, with the pages_read_engagement permission, can download it`;
        logLine(cfg, `Meta: could not read video ${m.video_id}`, m.error);
        continue;
      }
    }
    m.url = v?.source || m.url;
    m.thumbnail_url = m.thumbnail_url || v?.picture;
    m.permalink_url = v?.permalink_url;
    if (typeof v?.length === "number") m.length = v.length;
  }

  const needHash = media.filter((m) => !m.url && m.image_hash);
  if (!needHash.length) return media;
  if (!accountId) {
    needHash.forEach((m) => {
      m.error =
        "the address of this picture is held by the ad account, which is not known here: pass the ad account id";
    });
    return media;
  }

  // The picture library only answers about so many at a time
  const hashes = [...new Set(needHash.map((m) => m.image_hash))];
  const byHash = {};
  let reason;
  for (let i = 0; i < hashes.length; i += 50) {
    try {
      const json = await graphFetch(
        `/${actId(accountId)}/adimages`,
        {
          query: {
            // a list of its own, not the comma separated kind Meta takes
            // elsewhere
            hashes: JSON.stringify(hashes.slice(i, i + 50)),
            fields: "hash,url,permalink_url,width,height",
          },
        },
        cfg,
      );
      // Depending on the API version this comes back as a list or as an
      // object keyed by hash
      const images = Array.isArray(json?.data)
        ? json.data
        : Object.values(json?.images || {});
      images.forEach((img) => {
        if (img?.hash) byHash[img.hash] = img;
      });
    } catch (e) {
      reason = `could not read the pictures of ad account ${actId(
        accountId,
      )}: ${e.message}`;
      logLine(cfg, `Meta: ${reason}`);
    }
  }
  needHash.forEach((m) => {
    const img = byHash[m.image_hash];
    if (!img) {
      m.error =
        reason ||
        `the ad account has no picture with the hash ${m.image_hash}. It may belong to another ad account, or to the page rather than to the ad`;
      return;
    }
    m.url = img.url;
    m.permalink_url = img.permalink_url;
    m.width = img.width;
    m.height = img.height;
  });

  return media;
};

// The preview that shows a film in each of its placements
const PREVIEW_FORMATS = {
  "facebook:feed": "MOBILE_FEED_STANDARD",
  "instagram:stream": "INSTAGRAM_STANDARD",
  "facebook:marketplace": "MARKETPLACE_MOBILE",
  "facebook:story": "FACEBOOK_STORY_MOBILE",
  "instagram:story": "INSTAGRAM_STORY",
  "facebook:facebook_reels": "FACEBOOK_REELS_MOBILE",
  "instagram:reels": "INSTAGRAM_REELS",
  facebook: "MOBILE_FEED_STANDARD",
  instagram: "INSTAGRAM_STANDARD",
};

/** The previews worth looking in for one film, best first, at most three */
const previewFormats = (m) =>
  [
    ...new Set([
      ...(m.feed || !m.placements?.length
        ? ["MOBILE_FEED_STANDARD", "INSTAGRAM_STANDARD"]
        : []),
      ...(m.placements || []).map((p) => PREVIEW_FORMATS[p]).filter(Boolean),
    ]),
  ].slice(0, 3);

/** Undo the escaping a preview wraps its addresses in */
const unescapePreview = (html) =>
  html
    .replace(/\\u([0-9a-fA-F]{4})/g, (_, hex) =>
      String.fromCharCode(parseInt(hex, 16)),
    )
    .replace(/\\\//g, "/")
    .replace(/&amp;/g, "&");

/**
 * What the address of a film in a preview says about the file behind it:
 * which film it is, how long, and whether it is a whole file rather than a
 * piece of a stream, and at what size
 */
const previewFile = (url) => {
  let efg = {};
  try {
    const raw = new URL(url).searchParams.get("efg") || "";
    efg = JSON.parse(
      Buffer.from(raw.replace(/ /g, "+"), "base64").toString(),
    );
  } catch (e) {}
  const tag = `${efg.vencode_tag || ""}`;
  return {
    url,
    asset: efg.xpv_asset_id,
    length: efg.duration_s,
    progressive: !tag || tag.includes("progressive"),
    size: +(tag.match(/(\d{3,4})p\b/) || tag.match(/\.(\d{3,4})\./) || [])[1] || 0,
  };
};

/**
 * The page Meta draws one preview of an ad in, and the whole film files it
 * plays. This is the page Ads Manager shows, not a documented part of the
 * API, so it may change without notice.
 */
const previewPage = async (adId, format, cfg) => {
  const body = await getAdPreview(adId, format, cfg);
  const src = body.match(/src="([^"]+)"/)?.[1]?.replace(/&amp;/g, "&");
  if (!src) return { html: "", files: [] };
  // Never with the token, and only from Meta.
  if (!previewAllowed(src, cfg)) throw new Error("the preview is not on www.facebook.com");
  const response = await (cfg?.fetch || fetch)(src, {
    headers: { "User-Agent": "Mozilla/5.0" },
    signal: AbortSignal.timeout(cfg?.timeout_ms || 60 * 1000),
  });
  if (response.status !== 200)
    throw new Error(`the preview answered with status ${response.status}`);
  const html = unescapePreview(await response.text());
  const urls = [
    ...new Set(html.match(/https:\/\/[^"'\s\\<>]+?\.mp4[^"'\s\\<>]*/g) || []),
  ];
  return { html, files: urls.map(previewFile).filter((f) => f.progressive) };
};

/**
 * Films whose address Meta will not give out still play in the ad's preview.
 * Each is looked for in the preview of a placement it is shown in, and only
 * taken from a preview that plays one film, and, when the ad has several,
 * shows this one's still. The largest whole file wins. A catch-all that no
 * one sees is not worth the reads.
 */
const previewVideoUrls = async (media, adId, cfg) => {
  const videos = media.filter((m) => m.kind === "video");
  const missing = videos.filter((m) => !m.url && !(m.fallback && !m.feed));
  const pages = {};
  for (const m of missing) {
    const still = fileName(m.thumbnail_url);
    for (const format of previewFormats(m)) {
      if (!pages[format])
        pages[format] = await previewPage(adId, format, cfg).catch((e) => {
          logLine(cfg, `Meta: could not read the ${format} preview of ad ${adId}`, e.message);
          return { html: "", files: [] };
        });
      const { html, files } = pages[format];
      if (!files.length || new Set(files.map((f) => f.asset)).size > 1) continue;
      if (videos.length > 1 && !(still && html.includes(still))) continue;
      const best = files.reduce((a, b) => (b.size > a.size ? b : a));
      m.url = best.url;
      m.url_from = "preview";
      m.preview_format = format;
      if (typeof m.length !== "number" && typeof best.length === "number")
        m.length = best.length;
      delete m.error;
      break;
    }
  }
  return media;
};

/**
 * Why some of what an ad is made of has no address to download it from,
 * said once rather than once per picture.
 */
const mediaErrors = (media) => {
  // A catch-all that cannot be reached does not matter while what the ad
  // shows can be
  const unseen = (m) => m.fallback && !m.feed;
  const shownReached = media.some((m) => m.url && !unseen(m));
  const stuck = media.filter(
    (m) => m.error && !m.url && !(unseen(m) && shownReached),
  );
  if (!stuck.length) return undefined;
  const reasons = [...new Set(stuck.map((m) => m.error))];
  return `${stuck.length} of ${media.length} could not be reached: ${reasons.join(
    "; ",
  )}`;
};

/** What kind of ad this is, from the media it was built on */
const mediaType = (media) => {
  // The catch-all of a creative customised by placement only fills the
  // placements its other rules leave over, which is not what the ad is,
  // unless one of those is the feed
  const shown = media.filter((m) => !m.fallback || m.feed);
  const pool = shown.length ? shown : media;
  const hasVideo = pool.some((m) => m.kind === "video");
  const hasImage = pool.some((m) => m.kind === "image");
  if (hasVideo && hasImage) return "mixed";
  if (hasVideo) return "video";
  if (hasImage) return "image";
  return "unknown";
};

/**
 * What an ad is made of and where to download it from:
 *
 *   { type, carousel, media: [{ kind, url, thumbnail_url, ... }],
 *     creative_id, object_type, thumbnail_url, from_post, story_id, error }
 *
 * type is image, video, mixed - a dynamic creative offering Meta both - or
 * unknown when nothing could be found. carousel says whether the ad holds
 * more than one card; the cards are the media list, in the order they are
 * shown. thumbnail_url is a picture of the ad as it appears, which is there
 * even when the media itself cannot be reached, and error says why it could
 * not.
 *
 * Takes an ad id, or an ad row that already has its creative. A creative
 * that carries no media is read again in full, since the caller may have
 * asked Meta for only some of the places media can hide, so an ad read with
 * the media fields of its own saves a read here.
 *
 * Options: resolve_urls false skips turning video ids and image hashes into
 * addresses, which saves a read per video when all you want is the type;
 * page_token false stops it asking for a token for the page behind a boosted
 * post or a film; preview_video_urls false stops it looking for the address
 * of a film in the ad's preview when no token is given it.
 */
const getAdMedia = async (ad, cfg, opts = {}) => {
  const adId = typeof ad === "object" ? ad?.id : ad;
  let creative = typeof ad === "object" ? ad?.creative : null;
  let accountId =
    opts.account_id ||
    (typeof ad === "object" ? ad?.account_id : null) ||
    creative?.account_id;
  let media = creativeMedia(creative);

  // Nothing on what we were handed. Ask for every field media can arrive in
  // before giving up on the creative, and for a thumbnail big enough to be
  // worth looking at.
  if (!media.length && adId) {
    const fetched = await graphFetch(
      `/${adId}`,
      {
        query: {
          fields: `account_id,creative{${CREATIVE_MEDIA_FIELDS.join(",")}}`,
          thumbnail_width: opts.thumbnail_width || 1200,
          thumbnail_height: opts.thumbnail_height || 1200,
        },
      },
      cfg,
    );
    creative = fetched?.creative || creative;
    accountId = accountId || fetched?.account_id || creative?.account_id;
    media = creativeMedia(creative);
  }

  // Still nothing: an ad that boosts a post keeps its media on the post
  let post = {};
  if (!media.length) {
    post = await postMedia(creative, cfg, opts);
    media = post.media;
  }

  if (opts.resolve_urls !== false) {
    const urlOpts = {
      pageId:
        creative?.object_story_spec?.page_id ||
        `${creative?.effective_object_story_id || ""}`.split("_")[0],
      page_token: opts.page_token,
    };
    await resolveMediaUrls(media, accountId, cfg, urlOpts);
    // Found something, but none of it can be downloaded: a creative can name
    // pictures the ad account does not hold. The post an ad boosts carries
    // addresses that work, so it is worth asking after all.
    if (
      media.length &&
      !media.some((m) => m.url) &&
      !post.media &&
      creative?.effective_object_story_id
    ) {
      const fallback = await postMedia(creative, cfg, opts);
      await resolveMediaUrls(fallback.media, accountId, cfg, urlOpts);
      if (fallback.media.some((m) => m.url)) {
        post = fallback;
        media = fallback.media;
      }
    }
    // Films no token will give the address of still play in the preview
    if (opts.preview_video_urls !== false && adId)
      await previewVideoUrls(media, adId, cfg);
    // With addresses known, the picture the ad is known by can be told apart
    rankMedia(media, creative);
  }

  const children =
    creative?.object_story_spec?.link_data?.child_attachments ||
    creative?.object_story_spec?.template_data?.child_attachments ||
    [];
  return {
    type: mediaType(media),
    carousel: children.length > 1 || !!post.album,
    media,
    creative_id: creative?.id,
    object_type: creative?.object_type,
    thumbnail_url: creative?.thumbnail_url || post.thumbnail_url,
    from_post: !!post.media?.length,
    story_id: post.story_id,
    permalink_url: post.permalink_url,
    error: post.error || mediaErrors(media),
  };
};

/** Whether an ad is an image, a video, mixed or unknown, as getAdMedia */
const getAdMediaType = async (ad, cfg) =>
  (await getAdMedia(ad, cfg, { resolve_urls: false })).type;

/**
 * The address of the first picture or film in an ad, ready to download, or
 * the empty string when there is none
 */
const getAdMediaUrl = async (ad, cfg) => {
  const { media } = await getAdMedia(ad, cfg);
  return media.find((m) => m.url)?.url || "";
};

module.exports = {
  CREATIVE_TEXT_FIELDS,
  CREATIVE_MEDIA_FIELDS,
  creativeHeadlines,
  creativeBodies,
  storyText,
  getAdText,
  getAdHeadline,
  getAdBody,
  creativeMedia,
  storyMedia,
  postMedia,
  postTokens,
  getPageAccessToken,
  resolveMediaUrls,
  previewVideoUrls,
  mediaErrors,
  mediaType,
  getAdMedia,
  getAdMediaType,
  getAdMediaUrl,
};
