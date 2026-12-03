// What an ad is made of (MA1.6): v1's media tests (`tests/media.test.js` of
// @saltcorn/meta-marketing-api), moved from jest's mocked node-fetch to node --test against the
// fake Graph server. The cases and what they expect are v1's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGraph } from "./fake-graph.mjs";

const require = createRequire(import.meta.url);
const { getAdMedia, getAdMediaType, getAdText } = require("../creatives.js");

const TOKEN = "USERTOKEN";

/** A fake Graph server answering from `routes` (a function of its address, when they need it),
 * and a connection to it that does not retry. */
async function serve(t, routes) {
  const g = await fakeGraph(t);
  g.serve(typeof routes === "function" ? routes(g.url) : routes);
  return { g, cfg: g.cfg(TOKEN, { max_retries: 0 }), calls: g.calls };
}

/** `actual` has at least the properties of `expected`. */
const like = (actual, expected) => {
  for (const [k, v] of Object.entries(expected)) assert.deepEqual(actual[k], v, k);
};

// An ad that boosts a post already on the page: the creative names the page
// and the post, and carries no media of its own
const boostedAd = {
  id: "120242825926110547",
  name: "Version AI Remake",
  creative: {
    id: "782942930901202",
    object_type: "SHARE",
    object_story_spec: { page_id: "106755536029753", instagram_user_id: "17841401937168196" },
    effective_object_story_id: "106755536029753_1333493868811467",
  },
};

const videoPost = {
  permalink_url: "https://facebook.com/post",
  full_picture: "https://example.com/full.jpg",
  attachments: {
    data: [
      {
        media_type: "video",
        media: { image: { src: "https://example.com/still.jpg" } },
        target: { id: "999" },
      },
    ],
  },
};

test("an ad that boosts a page post: reads the post with a token for the page", async (t) => {
  const { cfg, calls } = await serve(t, [
    ["/120242825926110547", { account_id: "1", creative: { ...boostedAd.creative, thumbnail_url: "https://example.com/thumb.jpg" } }],
    ["/106755536029753?", { access_token: "PAGETOKEN" }],
    ["/106755536029753_1333493868811467", videoPost],
    ["/999", { id: "999", source: "https://video.fb/film.mp4", picture: "https://example.com/still.jpg", length: 15 }],
  ]);
  const res = await getAdMedia(boostedAd, cfg);
  assert.equal(res.type, "video");
  assert.equal(res.from_post, true);
  assert.equal(res.story_id, "106755536029753_1333493868811467");
  assert.equal(res.media.length, 1);
  assert.equal(res.media[0].url, "https://video.fb/film.mp4");
  assert.equal(res.media[0].thumbnail_url, "https://example.com/still.jpg");
  assert.equal(res.error, undefined);
  // the post is read as the page, not as the user
  const post = calls.find((c) => c.url.includes("106755536029753_1333"));
  assert.equal(post.auth, "Bearer PAGETOKEN");
});

test("an ad that boosts a page post: says why when the token has no say over the page", async (t) => {
  const ad = {
    ...boostedAd,
    creative: { ...boostedAd.creative, object_story_spec: { page_id: "222" }, effective_object_story_id: "222_333" },
  };
  const { cfg } = await serve(t, [
    ["/120242825926110547", { account_id: "1", creative: { ...ad.creative, thumbnail_url: "https://example.com/thumb.jpg" } }],
    ["/222?", { error: { code: 190, message: "no page access" } }],
    ["/222_333", { error: { code: 100, message: "Unsupported get request" } }],
  ]);
  const res = await getAdMedia(ad, cfg);
  assert.equal(res.type, "unknown");
  assert.deepEqual(res.media, []);
  // not silence: the reason, and something to look at
  assert.match(res.error, /could not read the post 222_333/);
  assert.match(res.error, /pages_read_engagement/);
  assert.equal(res.thumbnail_url, "https://example.com/thumb.jpg");
  // and never the token
  assert.ok(!res.error.includes(TOKEN));
});

test("reading the ad again: asks for every media field when handed a creative with none", async (t) => {
  const { cfg, calls } = await serve(t, [
    ["/120242825926110547", { account_id: "1", creative: { id: "782942930901202", video_id: "555", thumbnail_url: "https://example.com/t.jpg" } }],
    ["/555", { id: "555", source: "https://video.fb/film.mp4" }],
  ]);
  // the caller asked Meta for a narrow set of fields, so image_hash,
  // video_id and asset_feed_spec were never in the ad we were given
  const res = await getAdMedia(boostedAd, cfg);
  assert.equal(res.type, "video");
  assert.equal(res.media[0].url, "https://video.fb/film.mp4");
  const asked = calls[0].url;
  assert.ok(asked.includes("video_id"));
  assert.ok(asked.includes("asset_feed_spec"));
  assert.ok(asked.includes("image_hash"));
});

test("reading the ad again: not when the creative already has media", async (t) => {
  const { cfg, calls } = await serve(t, [["/act_", { data: [] }]]);
  const ad = {
    id: "1",
    account_id: "9",
    creative: { id: "2", object_story_spec: { link_data: { image_hash: "h", picture: "https://example.com/p.jpg" } } },
  };
  const res = await getAdMedia(ad, cfg, { resolve_urls: false });
  assert.equal(res.type, "image");
  assert.equal(calls.length, 0);
});

test("reading the ad again: works out the type without looking up every address", async (t) => {
  const { cfg, calls } = await serve(t, [["/1?", { account_id: "9", creative: { id: "2", video_id: "555" } }]]);
  assert.equal(await getAdMediaType({ id: "1" }, cfg), "video");
  // one read for the ad, and no read of the video
  assert.equal(calls.length, 1);
});

test("a carousel: a post with several pictures in it is one", async (t) => {
  const { cfg } = await serve(t, [
    ["/1?", { account_id: "9", creative: { id: "2", object_story_spec: { page_id: "444" }, effective_object_story_id: "444_555" } }],
    ["/444?", { access_token: "PAGETOKEN" }],
    [
      "/444_555",
      {
        attachments: {
          data: [
            {
              media_type: "album",
              subattachments: {
                data: [
                  { media_type: "photo", media: { image: { src: "https://example.com/1.jpg" } } },
                  { media_type: "photo", media: { image: { src: "https://example.com/2.jpg" } } },
                ],
              },
            },
          ],
        },
      },
    ],
  ]);
  const res = await getAdMedia({ id: "1" }, cfg);
  assert.equal(res.type, "image");
  assert.equal(res.carousel, true);
  assert.equal(res.media.length, 2);
});

test("a carousel: a dynamic creative offering Meta a choice is not one", async (t) => {
  const { cfg } = await serve(t, [["/act_", { data: [] }]]);
  const ad = {
    id: "1",
    account_id: "9",
    creative: {
      id: "2",
      asset_feed_spec: {
        images: [
          { hash: "h1", url: "https://example.com/1.jpg" },
          { hash: "h2", url: "https://example.com/2.jpg" },
        ],
        videos: [{ video_id: "v1" }],
      },
    },
  };
  const res = await getAdMedia(ad, cfg, { resolve_urls: false });
  assert.equal(res.carousel, false);
  assert.equal(res.type, "mixed");
  assert.equal(res.media.length, 3);
});

// A creative that shows a different asset per placement, with a film left
// over as the catch-all for placements the other rules do not take
const label = (id) => [{ id, name: `placement_asset_${id}` }];
const placementAd = {
  id: "1",
  account_id: "9",
  creative: {
    id: "2",
    object_type: "SHARE",
    thumbnail_url: "https://example.com/v/feed_n.jpg?stp=p64x64",
    asset_feed_spec: {
      optimization_type: "PLACEMENT",
      images: [
        { hash: "feed", adlabels: label("L-feed") },
        { hash: "story", adlabels: label("L-story") },
        { hash: "column", adlabels: label("L-column") },
      ],
      videos: [{ video_id: "777", adlabels: label("L-video") }],
      asset_customization_rules: [
        {
          customization_spec: {
            publisher_platforms: ["facebook", "instagram"],
            facebook_positions: ["story", "facebook_reels"],
            instagram_positions: ["story", "reels"],
          },
          image_label: label("L-story")[0],
          priority: 1,
        },
        {
          customization_spec: {
            publisher_platforms: ["facebook", "instagram"],
            facebook_positions: ["feed", "marketplace"],
            instagram_positions: ["stream"],
          },
          image_label: label("L-feed")[0],
          priority: 2,
        },
        {
          customization_spec: { publisher_platforms: ["facebook"], facebook_positions: ["right_hand_column", "search"] },
          image_label: label("L-column")[0],
          priority: 3,
        },
        { customization_spec: { age_min: 18, age_max: 65 }, video_label: label("L-video")[0], priority: 4 },
      ],
    },
  },
};

test("customised by placement: what the feed shows first, the catch-all last", async (t) => {
  const { cfg } = await serve(t, []);
  const res = await getAdMedia(placementAd, cfg, { resolve_urls: false });
  assert.deepEqual(
    res.media.map((m) => m.image_hash || m.video_id),
    ["feed", "story", "column", "777"],
  );
  assert.ok(res.media[0].placements.includes("facebook:feed"));
  assert.equal(res.media[0].fallback, false);
  assert.equal(res.media[0].feed, true);
  assert.equal(res.media[3].fallback, true);
  assert.equal(res.media[3].feed, false);
});

test("customised by placement: the kind of what it shows, not of its catch-all", async (t) => {
  const { cfg } = await serve(t, []);
  const res = await getAdMedia(placementAd, cfg, { resolve_urls: false });
  assert.equal(res.type, "image");
  assert.equal(res.carousel, false);
});

test("customised by placement: a catch-all that cannot be reached is not reported", async (t) => {
  const { cfg } = await serve(t, [
    ["/777", { error: { code: 10, message: "(#10) Application does not have permission for this action" } }],
    ["/act_9/adimages", { data: ["feed", "story", "column"].map((h) => ({ hash: h, url: `https://example.com/v/${h}_n.jpg` })) }],
  ]);
  const res = await getAdMedia(placementAd, cfg);
  assert.equal(res.media[0].url, "https://example.com/v/feed_n.jpg");
  assert.match(res.media[3].error, /permission/);
  assert.equal(res.error, undefined);
});

test("customised by placement: without a feed rule, the catch-all first, then the picture the ad is known by", async (t) => {
  const { cfg } = await serve(t, []);
  const creative = JSON.parse(JSON.stringify(placementAd.creative));
  const feed = creative.asset_feed_spec;
  feed.images.forEach((i) => (i.url = `https://example.com/v/${i.hash}_n.jpg`));
  feed.asset_customization_rules = feed.asset_customization_rules.filter((r) => r.priority !== 2);
  creative.thumbnail_url = "https://example.com/other/column_n.jpg?stp=p64x64";
  const res = await getAdMedia({ ...placementAd, creative }, cfg, { resolve_urls: false });
  // the catch-all is what the feed shows now that no rule names the feed
  assert.deepEqual(
    res.media.map((m) => m.image_hash || m.video_id),
    ["777", "column", "story", "feed"],
  );
  assert.equal(res.media[0].feed, true);
});

// Two films uploaded to the page: one for stories and reels, and a catch-all
// which, with no rule naming the feed, is what the feed shows
const pageVideoAd = (pageId) => ({
  id: "50",
  account_id: "9",
  creative: {
    id: "51",
    object_type: "SHARE",
    object_story_spec: { page_id: pageId },
    asset_feed_spec: {
      optimization_type: "PLACEMENT",
      videos: [
        { video_id: "801", thumbnail_url: "https://example.com/t/story_n.jpg?stp=s160", adlabels: label("L-story") },
        { video_id: "802", thumbnail_url: "https://example.com/t/feed_n.jpg?stp=s160", adlabels: label("L-rest") },
      ],
      asset_customization_rules: [
        {
          customization_spec: {
            publisher_platforms: ["facebook", "instagram"],
            facebook_positions: ["story"],
            instagram_positions: ["story", "reels"],
          },
          video_label: label("L-story")[0],
          priority: 1,
        },
        { customization_spec: { age_min: 18 }, video_label: label("L-rest")[0], priority: 2 },
      ],
    },
  },
});

const noPermission = { error: { code: 10, message: "(#10) Application does not have permission for this action" } };

// A preview as Meta draws it: the film's still, and its files with escaped
// addresses whose efg says what each file is
const mp4 = (name, asset, tag) => {
  const efg = Buffer.from(JSON.stringify({ vencode_tag: tag, xpv_asset_id: asset, duration_s: 52 })).toString("base64url");
  return `https:\\/\\/video.fbcdn.net\\/v\\/${name}.mp4?efg=${efg}\\u0026oh=sig\\u0026oe=6AA`;
};
const previewHtml = (still, files) =>
  `<html><img src="https://example.com/t/${still}_n.jpg"><script>{"videos":[${files.map((f) => `"${f}"`).join(",")}]}</script></html>`;
// The preview's frame, on the fake server in place of www.facebook.com.
const previewRoute = (base, format, name) => [
  `ad_format=${format}`,
  { data: [{ body: `<iframe src="${base}/ads/api/preview_iframe.php?d=${name}&amp;t=1"></iframe>` }] },
];
const SD = "xpv_progressive.FACEBOOK..C3.360.sve_sd";
const HD = "xpv_progressive.FACEBOOK..C3.720.dash_h264-basic-gen2_720p";

test("films uploaded to the page: the catch-all first when it is what the feed shows", async (t) => {
  const { cfg } = await serve(t, []);
  const res = await getAdMedia(pageVideoAd("4000"), cfg, { resolve_urls: false });
  assert.deepEqual(
    res.media.map((m) => m.video_id),
    ["802", "801"],
  );
  like(res.media[0], { fallback: true, feed: true });
  like(res.media[1], { fallback: false, feed: false });
  assert.equal(res.type, "video");
});

test("films uploaded to the page: read with a token for the page", async (t) => {
  const asPage = (match) => (req) => req.url.includes(match) && req.auth === "Bearer PAGE4242";
  const { cfg, calls } = await serve(t, [
    ["/4242?", { access_token: "PAGE4242" }],
    [asPage("/801?"), { id: "801", source: "https://video.fb/story.mp4" }],
    [asPage("/802?"), { id: "802", source: "https://video.fb/feed.mp4" }],
    ["/80", noPermission],
  ]);
  const res = await getAdMedia(pageVideoAd("4242"), cfg);
  assert.deepEqual(
    res.media.map((m) => m.url),
    ["https://video.fb/feed.mp4", "https://video.fb/story.mp4"],
  );
  assert.equal(res.error, undefined);
  assert.equal(
    calls.some((c) => c.url.includes("/previews")),
    false,
  );
});

test("films uploaded to the page: found in the preview when no token will give them out", async (t) => {
  const { cfg, calls } = await serve(t, (base) => [
    ["/4343?", { error: { code: 190, message: "no page access" } }],
    ["/80", noPermission],
    previewRoute(base, "MOBILE_FEED_STANDARD", "feed"),
    previewRoute(base, "FACEBOOK_STORY_MOBILE", "story"),
    ["preview_iframe.php?d=feed", previewHtml("feed", [mp4("sd", 7, SD), mp4("hd", 7, HD)])],
    ["preview_iframe.php?d=story", previewHtml("story", [mp4("story", 8, HD)])],
  ]);
  const res = await getAdMedia(pageVideoAd("4343"), cfg);
  const [feed, story] = res.media;
  assert.match(feed.url, /^https:\/\/video\.fbcdn\.net\/v\/hd\.mp4\?efg=.*&oh=sig&oe=6AA$/);
  like(feed, { url_from: "preview", preview_format: "MOBILE_FEED_STANDARD", length: 52 });
  assert.equal(feed.error, undefined);
  assert.ok(story.url.includes("/story.mp4"));
  assert.equal(story.preview_format, "FACEBOOK_STORY_MOBILE");
  assert.equal(res.error, undefined);
  // the preview page is not sent the access token
  assert.equal(calls.find((c) => c.url.includes("preview_iframe")).auth, undefined);
});

test("films uploaded to the page: not taken from a preview that shows another one", async (t) => {
  const { cfg } = await serve(t, (base) => [
    ["/4343?", { error: { code: 190, message: "no page access" } }],
    ["/80", noPermission],
    previewRoute(base, "MOBILE_FEED_STANDARD", "feed"),
    ["ad_format=", { data: [{ body: `<iframe src="${base}/ads/api/preview_iframe.php?d=other&amp;t=1"></iframe>` }] }],
    ["preview_iframe.php?d=feed", previewHtml("feed", [mp4("hd", 7, HD)])],
    ["preview_iframe.php?d=other", previewHtml("feed", [mp4("hd", 7, HD)])],
  ]);
  const res = await getAdMedia(pageVideoAd("4343"), cfg);
  assert.ok(res.media[0].url.includes("/hd.mp4"));
  assert.equal(res.media[1].url, undefined);
  assert.match(res.media[1].error, /pages_read_engagement/);
  assert.match(res.error, /1 of 2 could not be reached/);
});

test("films uploaded to the page: the preview left alone when asked", async (t) => {
  const { cfg, calls } = await serve(t, [
    ["/4343?", { error: { code: 190, message: "no page access" } }],
    ["/80", noPermission],
  ]);
  const res = await getAdMedia(pageVideoAd("4343"), cfg, { preview_video_urls: false });
  assert.ok(res.media.every((m) => !m.url));
  assert.match(res.media[0].error, /page 4343.*pages_read_engagement/);
  assert.equal(
    calls.some((c) => c.url.includes("/previews")),
    false,
  );
});

test("a preview frame anywhere but Meta's host is not fetched", async (t) => {
  const { cfg, calls } = await serve(t, [
    ["/4343?", { error: { code: 190, message: "no page access" } }],
    ["/80", noPermission],
    ["ad_format=", { data: [{ body: `<iframe src="https://evil.example/preview.php?d=feed"></iframe>` }] }],
  ]);
  const res = await getAdMedia(pageVideoAd("4343"), cfg);
  assert.ok(res.media.every((m) => !m.url));
  assert.ok(calls.every((c) => !c.url.includes("preview.php")));
});

test("the wording of an ad that boosts a post: read with a token for the page", async (t) => {
  const { cfg, calls } = await serve(t, [
    ["/7?", { creative: { id: "2", object_story_spec: { page_id: "888" }, effective_object_story_id: "888_999" } }],
    ["/888?", { access_token: "PAGETOKEN" }],
    ["/888_999", { message: "The primary text", attachments: { data: [{ title: "The headline" }] } }],
  ]);
  assert.deepEqual(await getAdText("7", cfg), { headline: "The headline", body: "The primary text" });
  const post = calls.find((c) => c.url.includes("888_999"));
  assert.equal(post.auth, "Bearer PAGETOKEN");
});

// A flexible creative names its pictures by hash only. The address of each
// one is held by the ad account's picture library.
const hashAd = {
  id: "120254266274370547",
  name: "3_STJ16890_FB_Dental",
  creative: {
    id: "1700780627695097",
    object_type: "SHARE",
    object_story_spec: { page_id: "106755536029753" },
    effective_object_story_id: "106755536029753_1515321970628655",
  },
};

const hashCreative = { ...hashAd.creative, asset_feed_spec: { images: [{ hash: "aaa" }, { hash: "bbb" }] } };

test("pictures named by hash: the picture library is asked with a list, as Meta wants hashes", async (t) => {
  const { cfg, calls } = await serve(t, [
    ["/120254266274370547", { account_id: "998", creative: hashCreative }],
    [
      "/adimages",
      {
        data: [
          { hash: "aaa", url: "https://example.com/a.jpg", width: 1080, height: 1080 },
          { hash: "bbb", url: "https://example.com/b.jpg", width: 1080, height: 1080 },
        ],
      },
    ],
  ]);
  const res = await getAdMedia(hashAd, cfg);
  assert.equal(res.type, "image");
  assert.deepEqual(
    res.media.map((m) => m.url),
    ["https://example.com/a.jpg", "https://example.com/b.jpg"],
  );
  assert.equal(res.media[0].width, 1080);
  assert.equal(res.error, undefined);
  const lookup = calls.find((c) => c.url.includes("adimages"));
  assert.ok(lookup.url.includes("act_998"));
  // a JSON list, not the comma separated kind Meta takes for fields
  assert.ok(decodeURIComponent(lookup.url).includes('hashes=["aaa","bbb"]'));
});

test("pictures named by hash: the post when the ad account does not hold them", async (t) => {
  const { cfg } = await serve(t, [
    ["/120254266274370547", { account_id: "998", creative: hashCreative }],
    ["/adimages", { data: [] }],
    ["/106755536029753?", { access_token: "PAGETOKEN" }],
    [
      "/106755536029753_1515321970628655",
      { attachments: { data: [{ media_type: "photo", media: { image: { src: "https://example.com/post.jpg" } } }] } },
    ],
  ]);
  const res = await getAdMedia(hashAd, cfg);
  assert.equal(res.type, "image");
  assert.equal(res.from_post, true);
  assert.deepEqual(res.media, [{ kind: "image", url: "https://example.com/post.jpg" }]);
  assert.equal(res.error, undefined);
});

test("pictures named by hash: says why when neither the library nor the post has them", async (t) => {
  const { cfg } = await serve(t, [
    ["/120254266274370547", { account_id: "998", creative: hashCreative }],
    ["/adimages", { error: { code: 100, message: "Invalid hashes" } }],
    ["/106755536029753?", { error: { code: 190, message: "no page access" } }],
    ["/106755536029753_1515321970628655", { error: { code: 100, message: "Unsupported get request" } }],
  ]);
  const res = await getAdMedia(hashAd, cfg);
  assert.equal(res.type, "image");
  assert.ok(res.media.every((m) => !m.url));
  assert.match(res.error, /2 of 2 could not be reached/);
  assert.match(res.error, /could not read the pictures of ad account act_998/);
});

test("pictures named by hash: says so when there is no ad account to ask", async (t) => {
  const { cfg } = await serve(t, []);
  const ad = { id: "1", creative: { id: "2", asset_feed_spec: { images: [{ hash: "aaa" }] } } };
  const res = await getAdMedia(ad, cfg);
  assert.match(res.error, /held by the ad account/);
});
