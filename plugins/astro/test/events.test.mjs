// `track`, `consent` and `openConsent` from `feldspar:components`
// (TODO-web-analytics WA1.6): in a page's `<script>` they dispatch the same
// `feldspar:*` events every code framework's `events.ts` does; in a
// frontmatter, on the server, they do nothing.
//
//     node --test plugins/astro/test/events.test.mjs
//
// Needs nothing installed: the runtime imports nothing.

import { test } from "node:test";
import assert from "node:assert/strict";

const runtime = await import("../files/server.mjs");

test("on the server, with no window, the calls do nothing", () => {
  assert.equal(typeof globalThis.window, "undefined");
  runtime.track("signup");
  runtime.consent({ analytics: true });
  runtime.openConsent();
});

test("in the browser, each dispatches its event and is kept for a late listener", () => {
  const seen = [];
  globalThis.window = new EventTarget();
  try {
    for (const type of ["feldspar:track", "feldspar:consent", "feldspar:open-consent"]) {
      window.addEventListener(type, (e) => seen.push([type, e.detail]));
    }
    runtime.track("purchase", { value: 30, currency: "EUR" });
    runtime.track("signup");
    runtime.consent({ analytics: true, advertising: "yes", other: 1 });
    runtime.openConsent();
    assert.deepEqual(seen, [
      ["feldspar:track", { name: "purchase", props: { value: 30, currency: "EUR" } }],
      ["feldspar:track", { name: "signup", props: {} }],
      ["feldspar:consent", { analytics: true }],
      ["feldspar:open-consent", {}],
    ]);
    assert.equal(window.__feldsparEvents.length, 4);
    for (let i = 0; i < 60; i += 1) runtime.track("scroll");
    assert.equal(window.__feldsparEvents.length, 50, "only the last 50 are kept");
  } finally {
    delete globalThis.window;
  }
});
