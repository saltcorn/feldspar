// The ad platforms' adapters (TODO-web-analytics WA3.5): what the delivery service (`delivery.js`)
// hands each destination's conversions to. One per platform, added as each is built: Meta's
// Conversions API (`meta.js`, WA4), Google's Data Manager API (`google.js`, WA5), later the secondary platforms. Until a
// platform has one, its deliveries wait, saying so, and fail at the platform's deadline.
//
// An adapter is `{ batch?, send(call), adjust?(call), check?(call) }`:
// - `batch`: the most items one call carries, if lower than the platform's limit (`PLATFORMS`);
// - `send({ destination, items, now })` sends conversions; `adjust` the same, for retractions and
//   restatements of conversions already sent (only on a platform that `adjusts`). `destination`
//   is the `vc_destinations` row, its `credentials` parsed from JSON; each item is
//   `{ delivery, conversion, mapping, limited }`, the conversion's value being `restated_value`
//   when it has one; `limited` is true for an opt_out visitor who opted out since;
// - each answers one result per item, in order: `{ status: "sent", response? }`,
//   `{ status: "accepted", requestId, index, response? }` (taken, its result known only later: the
//   item's place in the platform's request),
//   `{ status: "failed", error }` (the platform refused it, and will again) or
//   `{ status: "retry", error }` (it may take it later), which may also have `retryAfter` or
//   `problem` (below), for a call that failed after part of it was settled;
// - a call that fails as a whole throws: retried later, with the delivery's back-off. An error
//   with `retryAfter` (seconds) is the platform asking to be left alone that long — a rate limit,
//   an outage — and puts off every delivery to the destination without counting an attempt.
//   An error with `problem` is one only the admin can fix: it is shown on the destination, whose
//   deliveries wait an hour, with no attempt counted;
// - `check({ destination, requestId, items, now })` asks what became of an accepted request. It answers
//   one result per item (`{ delivery }`): `sent`, `failed`, or `{ status: "waiting" }`; or throws, as above.
//   `response.unconfirmed` marks one the platform never confirmed, which is then not adjusted;
// - `limits`: whether it can send a `limited` item, marked as the platform asks. Without it such
//   an item is skipped;
// - `test({ destination, now, mappings })` sends a test conversion and answers a sentence, or throws;
// - `inputs`: what the platform matches people with, `[{ key, label, advice }]`, for the
//   destination's health (`health.js`): each sent item's `response.matched` lists the keys it had.
//
// The platforms' API versions are pinned in each adapter, with their sunset dates.

"use strict";

/** The adapters this module has, by platform. */
const ADAPTERS = { meta: require("./meta.js"), google: require("./google.js") };

/** The adapter of `platform` among `adapters` (the module's, unless a test gives its own), or
 * null. */
function adapterFor(platform, adapters = ADAPTERS) {
  return Object.prototype.hasOwnProperty.call(adapters, platform) ? adapters[platform] : null;
}

module.exports = { ADAPTERS, adapterFor };
