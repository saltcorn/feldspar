// **Crawlers** (TODO-web-analytics WA2.5): user agents that are search engines, link previews and
// other robots, whose beacons are not counted.
//
// The same list as the Astro module's A/B tests (`plugins/astro/files/server.mjs`, `CRAWLER`): two
// packages cannot share a file, so `test/collect.test.mjs` checks that the two are the same, and a
// change to one fails until the other has it too.

"use strict";

/** User agents that are search engines, link previews and other robots. */
const CRAWLER =
  /bot\b|crawl|spider|slurp|bingpreview|facebookexternalhit|embedly|quora link preview|outbrain|pinterest|vkshare|w3c_validator|whatsapp|lighthouse|headlesschrome|preview/i;

/** Whether a user agent is a crawler's; no user agent at all is not a browser either. */
function isCrawler(userAgent) {
  const ua = String(userAgent || "");
  return !ua.trim() || CRAWLER.test(ua);
}

module.exports = { CRAWLER, isCrawler };
