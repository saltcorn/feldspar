// Browser, OS and device (TODO-web-analytics WA2.7), over the headers real browsers send.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { deviceOf, brandsOf } = require("../useragent.js");

// Each: the headers as a browser sent them (user agent, and the low-entropy client hints when it
// sends them), and what is counted.
const REQUESTS = [
  {
    what: "Chrome on Windows, with its hints",
    headers: {
      "user-agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      "sec-ch-ua": '"Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?0",
      "sec-ch-ua-platform": '"Windows"',
    },
    want: { browser: "Chrome", os: "Windows", device: "desktop" },
  },
  {
    what: "Edge on Windows, with its hints",
    headers: {
      "user-agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0",
      "sec-ch-ua": '"Microsoft Edge";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?0",
      "sec-ch-ua-platform": '"Windows"',
    },
    want: { browser: "Edge", os: "Windows", device: "desktop" },
  },
  {
    what: "Chrome on an Android phone (the frozen user agent: Android 10; K)",
    headers: {
      "user-agent": "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
      "sec-ch-ua": '"Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?1",
      "sec-ch-ua-platform": '"Android"',
    },
    want: { browser: "Chrome", os: "Android", device: "mobile" },
  },
  {
    what: "Chrome on an Android tablet",
    headers: {
      "user-agent": "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      "sec-ch-ua": '"Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?0",
      "sec-ch-ua-platform": '"Android"',
    },
    want: { browser: "Chrome", os: "Android", device: "tablet" },
  },
  {
    what: "Samsung Internet on a phone",
    headers: {
      "user-agent": "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/26.0 Chrome/122.0.0.0 Mobile Safari/537.36",
      "sec-ch-ua": '"Chromium";v="122", "Not(A:Brand";v="24", "Samsung Internet";v="26.0"',
      "sec-ch-ua-mobile": "?1",
      "sec-ch-ua-platform": '"Android"',
    },
    want: { browser: "Samsung Internet", os: "Android", device: "mobile" },
  },
  {
    what: "Chrome on a Mac",
    headers: {
      "user-agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      "sec-ch-ua": '"Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?0",
      "sec-ch-ua-platform": '"macOS"',
    },
    want: { browser: "Chrome", os: "macOS", device: "desktop" },
  },
  {
    what: "Chrome on a Chromebook",
    headers: {
      "user-agent": "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      "sec-ch-ua": '"Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?0",
      "sec-ch-ua-platform": '"Chrome OS"',
    },
    want: { browser: "Chrome", os: "ChromeOS", device: "desktop" },
  },
  {
    what: "Brave on Linux (it names itself only in the hints)",
    headers: {
      "user-agent": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      "sec-ch-ua": '"Brave";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?0",
      "sec-ch-ua-platform": '"Linux"',
    },
    want: { browser: "Brave", os: "Linux", device: "desktop" },
  },
  {
    what: "Opera on Windows, without hints (plain HTTP)",
    headers: {
      "user-agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 OPR/115.0.0.0",
    },
    want: { browser: "Opera", os: "Windows", device: "desktop" },
  },
  {
    what: "Firefox on Windows (no hints)",
    headers: { "user-agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0" },
    want: { browser: "Firefox", os: "Windows", device: "desktop" },
  },
  {
    what: "Firefox on Linux",
    headers: { "user-agent": "Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0" },
    want: { browser: "Firefox", os: "Linux", device: "desktop" },
  },
  {
    what: "Firefox on an Android phone",
    headers: { "user-agent": "Mozilla/5.0 (Android 14; Mobile; rv:133.0) Gecko/133.0 Firefox/133.0" },
    want: { browser: "Firefox", os: "Android", device: "mobile" },
  },
  {
    what: "Safari on a Mac",
    headers: {
      "user-agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15",
    },
    want: { browser: "Safari", os: "macOS", device: "desktop" },
  },
  {
    what: "Safari on an iPhone",
    headers: {
      "user-agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1",
    },
    want: { browser: "Safari", os: "iOS", device: "mobile" },
  },
  {
    what: "Chrome on an iPhone",
    headers: {
      "user-agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/131.0.6778.73 Mobile/15E148 Safari/604.1",
    },
    want: { browser: "Chrome", os: "iOS", device: "mobile" },
  },
  {
    what: "Safari on an iPad in its mobile mode",
    headers: {
      "user-agent": "Mozilla/5.0 (iPad; CPU OS 17_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.7 Mobile/15E148 Safari/604.1",
    },
    want: { browser: "Safari", os: "iPadOS", device: "tablet" },
  },
  {
    what: "Instagram's in-app browser on an iPhone",
    headers: {
      "user-agent":
        "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148 Instagram 357.0.0.25.101 (iPhone15,2; iOS 18_1; en_GB; en; scale=3.00; 1179x2556; 652756123)",
    },
    want: { browser: "Instagram", os: "iOS", device: "mobile" },
  },
  {
    what: "Facebook's in-app browser on Android, whose hints say Chrome",
    headers: {
      "user-agent":
        "Mozilla/5.0 (Linux; Android 14; Pixel 8 Build/AP2A.240905.003; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/131.0.6778.39 Mobile Safari/537.36 [FB_IAB/FB4A;FBAV/489.0.0.53.81;]",
      "sec-ch-ua": '"Android WebView";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?1",
      "sec-ch-ua-platform": '"Android"',
    },
    want: { browser: "Facebook", os: "Android", device: "mobile" },
  },
  {
    what: "An Android WebView",
    headers: {
      "user-agent":
        "Mozilla/5.0 (Linux; Android 14; Pixel 8 Build/AP2A.240905.003; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/131.0.6778.39 Mobile Safari/537.36",
      "sec-ch-ua": '"Android WebView";v="131", "Chromium";v="131", "Not_A Brand";v="24"',
      "sec-ch-ua-mobile": "?1",
      "sec-ch-ua-platform": '"Android"',
    },
    want: { browser: "Android WebView", os: "Android", device: "mobile" },
  },
  {
    what: "A Samsung smart TV",
    headers: {
      "user-agent":
        "Mozilla/5.0 (SMART-TV; LINUX; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) 85.0.4183.93/6.5 TV Safari/537.36",
    },
    want: { browser: "Other", os: "Linux", device: "other" },
  },
];

for (const { what, headers, want } of REQUESTS) {
  test(`device: ${what}`, () => {
    assert.deepEqual(deviceOf(headers), want);
  });
}

test("a request with nothing to read is Other", () => {
  assert.deepEqual(deviceOf({}), { browser: "Other", os: "Other", device: "other" });
});

test("the brands of a Sec-CH-UA header, GREASE included", () => {
  assert.deepEqual(brandsOf('"Not)A;Brand";v="99", "Google Chrome";v="127", "Chromium";v="127"'), [
    "Not)A;Brand",
    "Google Chrome",
    "Chromium",
  ]);
});
