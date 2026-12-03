// **Ad click identifiers** (TODO-web-analytics WA2.2): the parameters an ad platform adds to the
// landing URL, which platform each is, and Meta's two browser ids built from them.
//
// The module stores a click id only with advertising allowed (WA2.4) and keeps it 90 days,
// Google's longest click window. The source and medium a click id implies when a landing URL
// carries no `utm_*` are WA2.6's; they live here so the list of click ids is one list.

"use strict";

/** Each click id parameter: its platform, and the source / medium it implies (WA2.6). `fbclid`'s
 * medium is unknown, because Meta adds it to organic links too. */
const CLICK_IDS = {
  gclid: { platform: "google", source: "google", medium: "cpc" },
  gbraid: { platform: "google", source: "google", medium: "cpc" },
  wbraid: { platform: "google", source: "google", medium: "cpc" },
  fbclid: { platform: "meta", source: "facebook", medium: null },
  msclkid: { platform: "microsoft", source: "bing", medium: "cpc" },
  ttclid: { platform: "tiktok", source: "tiktok", medium: "paid" },
  li_fat_id: { platform: "linkedin", source: "linkedin", medium: "paid" },
};

/** How long a click id is kept, in days (Google's longest click window). */
const CLICK_RETENTION_DAYS = 90;

/** The longest click id the module keeps: anything longer is not one. */
const MAX_CLICK_ID = 512;

/** The click ids of a landing URL's parameters (an object or a `URLSearchParams`), as
 * `[{ kind, platform, click_id }]` in the order of CLICK_IDS. A value that is empty, too long
 * or not printable ASCII is left out. */
function clickIdsOf(params) {
  const get = (name) => (params && typeof params.get === "function" ? params.get(name) : params ? params[name] : undefined);
  const out = [];
  for (const [kind, { platform }] of Object.entries(CLICK_IDS)) {
    const value = get(kind);
    if (typeof value !== "string") continue;
    const id = value.trim();
    if (!id || id.length > MAX_CLICK_ID || !/^[\x21-\x7e]+$/.test(id)) continue;
    out.push({ kind, platform, click_id: id });
  }
  return out;
}

/** Meta's click id cookie value, `fb.1.<ms>.<fbclid>`, for a click seen at `at` (ms). */
function fbc(fbclid, at = Date.now()) {
  return `fb.1.${Math.floor(at)}.${fbclid}`;
}

/** A fresh Meta browser id, `fb.1.<ms>.<random>`, in the format Meta's pixel writes to `_fbp`;
 * made when a visitor is first seen with advertising allowed (WA2.2). */
function fbp(at = Date.now()) {
  let random;
  if (globalThis.crypto && typeof globalThis.crypto.getRandomValues === "function") {
    random = globalThis.crypto.getRandomValues(new Uint32Array(1))[0];
  } else {
    random = Math.floor(Math.random() * 0x100000000);
  }
  // Meta's own are ten digits.
  return `fb.1.${Math.floor(at)}.${1000000000 + (random % 9000000000)}`;
}

module.exports = { CLICK_IDS, CLICK_RETENTION_DAYS, MAX_CLICK_ID, clickIdsOf, fbc, fbp };
