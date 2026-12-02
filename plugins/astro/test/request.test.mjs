// `Astro.request.country` and `.region` (TODO-web-analytics WA1.9): what the
// router found out about where the visitor is, or null; reading either makes
// the page the visitor's own, so the render cache does not keep it.
//
//     node --test plugins/astro/test/request.test.mjs

import { test } from "node:test";
import assert from "node:assert/strict";

const { PageRequest } = await import("../files/server.mjs");

test("the visitor's country and region, and the page becomes theirs", () => {
  const vary = { cacheable: true };
  const request = new PageRequest(
    { method: "GET", country: "US", region: "US-CA" },
    new URL("https://shop.example.com/"),
    vary,
  );
  assert.equal(vary.cacheable, true, "nothing read yet");
  assert.equal(request.country, "US");
  assert.equal(request.region, "US-CA");
  assert.equal(vary.cacheable, false);
});

test("unknown is null", () => {
  const request = new PageRequest({}, new URL("https://shop.example.com/"), {});
  assert.equal(request.country, null);
  assert.equal(request.region, null);
});
