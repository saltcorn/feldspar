// **Browser, operating system and device** (TODO-web-analytics WA2.7), from a request's headers.
//
// Chromium browsers send the low-entropy client hints with every request over HTTPS without being
// asked — `Sec-CH-UA` (the brands), `Sec-CH-UA-Mobile` (`?1`) and `Sec-CH-UA-Platform` — and freeze
// their user agent string (Android's always says `Android 10; K`, Windows' always `Windows NT
// 10.0`). So the hints are preferred where they are sent, and the user agent string is read where
// they are not: Firefox and Safari, and Chromium over plain HTTP.
//
// What comes out is coarse on purpose — a name, never a version or a model — which is what a
// report groups by, and nothing more to keep about a visitor:
// - `browser`: Chrome, Edge, Firefox, Safari, Opera, Samsung Internet, Brave, Vivaldi, Yandex,
//   UC Browser, a WebView name ("Facebook", "Instagram", "TikTok", "Android WebView"), or "Other";
// - `os`: Windows, macOS, iOS, iPadOS, Android, Linux, ChromeOS, or "Other";
// - `device`: `desktop`, `mobile`, `tablet` or `other` (a TV, a console, a car).

"use strict";

/** The brands of a `Sec-CH-UA` header (`"Chromium";v="131", "Not_A Brand";v="24"`). */
function brandsOf(header) {
  const out = [];
  const re = /"([^"]*)"\s*;\s*v\s*=\s*"[^"]*"/g;
  let m;
  while ((m = re.exec(String(header || "")))) out.push(m[1]);
  return out;
}

/** Brand names as a browser's name: the first that is not Chromium itself or a GREASE brand. */
const BRANDS = [
  ["Microsoft Edge", "Edge"],
  ["Google Chrome", "Chrome"],
  ["Opera", "Opera"],
  ["Opera GX", "Opera"],
  ["Brave", "Brave"],
  ["Vivaldi", "Vivaldi"],
  ["YaBrowser", "Yandex"],
  ["Yandex", "Yandex"],
  ["Samsung Internet", "Samsung Internet"],
  ["Android WebView", "Android WebView"],
];

function browserFromBrands(brands) {
  for (const [brand, name] of BRANDS) if (brands.includes(brand)) return name;
  // Only "Chromium" (and GREASE): a Chromium build that names no brand of its own.
  return brands.includes("Chromium") ? "Chrome" : null;
}

/** A `Sec-CH-UA-Platform` value as an operating system's name. */
const PLATFORMS = {
  windows: "Windows",
  macos: "macOS",
  android: "Android",
  "chrome os": "ChromeOS",
  chromeos: "ChromeOS",
  linux: "Linux",
  ios: "iOS",
};

/** The user agent string's browser. Order matters: most browsers also say "Chrome" and "Safari". */
const UA_BROWSERS = [
  [/\bFBAN\/|\bFBAV\//, "Facebook"],
  [/\bInstagram\b/, "Instagram"],
  [/\b(?:BytedanceWebview|musical_ly|TikTok)\b/i, "TikTok"],
  [/\bEdg(?:e|A|iOS)?\//, "Edge"],
  [/\b(?:OPR|OPT|Opera|OPiOS)\//, "Opera"],
  [/\bSamsungBrowser\//, "Samsung Internet"],
  [/\bYaBrowser\//, "Yandex"],
  [/\bVivaldi\//, "Vivaldi"],
  [/\bUCBrowser\//, "UC Browser"],
  [/\b(?:Firefox|FxiOS)\//, "Firefox"],
  [/\bCriOS\//, "Chrome"],
  [/; wv\)/, "Android WebView"],
  [/\b(?:Chrome|Chromium)\//, "Chrome"],
  [/\bVersion\/[\d.]+.*\bSafari\//, "Safari"],
  [/\b(?:iPhone|iPad|iPod)\b.*\bAppleWebKit\//, "Safari"],
];

function osFromUa(ua) {
  if (/\bWindows Phone\b/.test(ua)) return "Other";
  if (/\bWindows\b/.test(ua)) return "Windows";
  if (/\biPad\b/.test(ua)) return "iPadOS";
  if (/\b(?:iPhone|iPod)\b/.test(ua)) return "iOS";
  if (/\bAndroid\b/.test(ua)) return "Android";
  if (/\bCrOS\b/.test(ua)) return "ChromeOS";
  if (/\bMac OS X\b|\bMacintosh\b/.test(ua)) return "macOS";
  if (/\bLinux\b|\bX11\b/i.test(ua)) return "Linux";
  return "Other";
}

function deviceFromUa(ua, os) {
  if (/\b(?:SmartTV|SMART-TV|Tizen|Web0S|webOS|HbbTV|AppleTV|CrKey|AFT[A-Z]|PlayStation|Xbox|Nintendo)\b/i.test(ua)) return "other";
  if (os === "iPadOS" || /\bTablet\b|\bKindle\b|\bSilk\//.test(ua)) return "tablet";
  // Android without "Mobile" is a tablet: Chrome on Android says "Mobile" only on phones.
  if (os === "Android") return /\bMobile\b/.test(ua) ? "mobile" : "tablet";
  if (os === "iOS" || /\bMobile\b|\bMobi\b/.test(ua)) return "mobile";
  if (os === "Other") return "other";
  return "desktop";
}

const unquote = (value) => String(value || "").trim().replace(/^"(.*)"$/, "$1");

/**
 * `{ browser, os, device }` of a request, from its lower-cased `headers`.
 *
 * The client hints win where they are sent; the user agent string fills in the rest. An iPad's
 * Safari says it is a Mac ("Macintosh", with no hint to say otherwise), so it is counted as macOS
 * on a desktop: the same answer every analytics tool without a script-side check gives.
 */
function deviceOf(headers) {
  const h = headers || {};
  const ua = String(h["user-agent"] || "");
  let browser = null;
  for (const [re, name] of UA_BROWSERS) {
    if (re.test(ua)) {
      browser = name;
      break;
    }
  }
  // In-app browsers name themselves only in the user agent string: their hints say Chrome.
  const inApp = browser === "Facebook" || browser === "Instagram" || browser === "TikTok";
  const fromBrands = h["sec-ch-ua"] ? browserFromBrands(brandsOf(h["sec-ch-ua"])) : null;
  if (fromBrands && !inApp) browser = fromBrands;
  let os = osFromUa(ua);
  const platform = PLATFORMS[unquote(h["sec-ch-ua-platform"]).toLowerCase()];
  if (platform) os = platform;
  let device = deviceFromUa(ua, os);
  const mobile = String(h["sec-ch-ua-mobile"] || "").trim();
  if (platform && (mobile === "?1" || mobile === "?0") && device !== "other") {
    // The hint says whether it is a phone; an Android that is not one is a tablet.
    if (mobile === "?1") device = "mobile";
    else device = os === "Android" ? "tablet" : "desktop";
  }
  return { browser: browser || "Other", os, device };
}

module.exports = { deviceOf, brandsOf };
