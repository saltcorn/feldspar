// The ad platforms' adapters (TODO-web-analytics WA3.5): what the delivery service (`delivery.js`)
// hands each destination's conversions to. One per platform, added as each is built: Meta's
// Conversions API (WA4), the Google Ads API (WA5), later the secondary platforms. Until a
// platform has one, its deliveries wait, saying so, and fail at the platform's deadline.
//
// An adapter is `{ batch?, send(call), adjust?(call) }`:
// - `batch`: the most items one call carries, if lower than the platform's limit (`PLATFORMS`);
// - `send({ destination, items, now })` sends conversions; `adjust` the same, for retractions and
//   restatements of conversions already sent (only on a platform that `adjusts`). `destination`
//   is the `vc_destinations` row, its `credentials` parsed from JSON; each item is
//   `{ delivery, conversion, mapping }`, the conversion's value being `restated_value` when it
//   has one;
// - each answers one result per item, in order: `{ status: "sent", response? }`,
//   `{ status: "failed", error }` (the platform refused it, and will again) or
//   `{ status: "retry", error }` (it may take it later);
// - a call that fails as a whole throws: retried later, with the delivery's back-off. An error
//   with `retryAfter` (seconds) is the platform asking to be left alone that long — a rate limit,
//   an outage — and puts off every delivery to the destination without counting an attempt.
//
// The platforms' API versions are pinned in each adapter, with their sunset dates.

"use strict";

/** The adapters this module has, by platform. */
const ADAPTERS = {};

/** The adapter of `platform` among `adapters` (the module's, unless a test gives its own), or
 * null. */
function adapterFor(platform, adapters = ADAPTERS) {
  return Object.prototype.hasOwnProperty.call(adapters, platform) ? adapters[platform] : null;
}

module.exports = { ADAPTERS, adapterFor };
