// **Retract conversion** (TODO-web-analytics WA3.5): an order refunded or cancelled after its
// conversion was recorded. Run by a trigger on the refund (the payments module's refunded payment,
// an order's cancellation), by `order_ref`.
//
// - A **retraction** (no value, or 0) withdraws it. A delivery still pending is `skipped`, as it
//   was never sent. One already sent is adjusted on a platform that `adjusts`: a delivery of kind
//   `retraction`. Google has no cancellation, so it is told the value is now 0 (WA5.5).
//   Meta keeps what it was sent: nothing can be withdrawn there, and the answer says so.
//   One the platform has accepted and not yet confirmed is adjusted once it has; one it never
//   confirmed cannot be, since an adjustment that matches nothing counts as a new conversion.
// - A **restatement** (a value: what it is worth after a partial refund) is kept as
//   `restated_value`. A pending delivery is sent with it; one already sent is restated by an
//   adjustment of kind `restatement` where the platform adjusts. A later restatement replaces an
//   earlier one: the adjustment row is reused and queued again with the latest value.
//
// Its matching data is cleared once nothing is left to send.

"use strict";

const { PLATFORMS, CONVERSION_NAME, clearMatching, currencyOf, orderRefOf, valueOf } = require("./conversions.js");

/** The `vc_deliveries` adjustment of `kind` for a delivery sent, queued (or queued again). */
async function queueAdjustment(db, delivery, kind, adjustment, at) {
  const values = {
    status: "pending",
    attempts: 0,
    next_attempt: at,
    last_error: null,
    response: null,
    sent_at: null,
    request_id: null,
    request_index: null,
    next_check: null,
    adjustment,
  };
  const key = { conversion: delivery.conversion, destination: delivery.destination, kind };
  const existing = await db.vc_deliveries.where(key).first();
  if (existing) {
    // An earlier one the platform is still working on: after it, so that the latest value stands.
    if (existing.status === "accepted" && existing.next_check) values.next_attempt = existing.next_check;
    await db.vc_deliveries.where({ id: existing.id }).update(values);
  } else {
    await db.vc_deliveries.insert({ ...key, ...values, created_at: at, day: at.slice(0, 10) });
  }
}

/**
 * Retract (or, with a `value`, restate) the conversions of an order: of `name`, or of every name.
 * Answers `{ retracted, restated, adjustments, unadjustable }`: how many conversions were withdrawn
 * or restated, how many adjustments were queued, and the destinations that were sent one and
 * cannot take an adjustment.
 */
async function retractConversion(db, input) {
  const now = input.now === undefined ? Date.now() : input.now;
  const at = new Date(now).toISOString();
  const orderRef = orderRefOf(input.order_ref);
  if (orderRef === null) throw new Error("say which order's conversion to retract: its order_ref");
  const where = { order_ref: orderRef };
  const name = typeof input.name === "string" ? input.name.trim() : "";
  if (name) {
    if (!CONVERSION_NAME.test(name)) throw new Error(`a conversion's name is letters, digits and _ .:/-, at most 64: not ${JSON.stringify(input.name)}`);
    where.name = name;
  }
  const value = valueOf(input.value);
  const restating = value !== null && value > 0;
  const out = { retracted: 0, restated: 0, adjustments: 0, unadjustable: [] };

  for (const conversion of await db.vc_conversions.where(where).rows()) {
    if (conversion.retracted_at) continue;
    if (restating) {
      await db.vc_conversions.where({ id: conversion.id }).update({ restated_value: value });
      out.restated += 1;
    } else {
      await db.vc_conversions.where({ id: conversion.id }).update({ retracted_at: at });
      out.retracted += 1;
    }
    const deliveries = await db.vc_deliveries.where({ conversion: conversion.id }).rows();
    const destinationIds = [...new Set(deliveries.map((d) => d.destination))];
    const destinations = new Map(
      destinationIds.length ? (await db.vc_destinations.where({ id: { in: destinationIds } }).rows()).map((d) => [d.id, d]) : [],
    );
    for (const delivery of deliveries) {
      const destination = destinations.get(delivery.destination);
      const platform = destination ? PLATFORMS[destination.platform] : null;
      if (delivery.kind !== "conversion") {
        // A restatement not yet sent, overtaken by the retraction.
        if (!restating && delivery.kind === "restatement" && delivery.status === "pending") {
          await db.vc_deliveries.where({ id: delivery.id }).update({ status: "skipped", next_attempt: null, last_error: "retracted before it was sent" });
        }
        continue;
      }
      if (delivery.status === "pending") {
        if (!restating) {
          await db.vc_deliveries.where({ id: delivery.id }).update({ status: "skipped", next_attempt: null, last_error: "retracted before it was sent" });
        }
        continue;
      }
      if (delivery.status !== "sent" && delivery.status !== "accepted") continue;
      const unconfirmed = delivery.status === "sent" && delivery.response && delivery.response.unconfirmed;
      if (!platform || !platform.adjusts || unconfirmed) {
        if (destination && !out.unadjustable.includes(destination.name)) out.unadjustable.push(destination.name);
        continue;
      }
      const kind = restating ? "restatement" : "retraction";
      const adjustment = restating ? { value, currency: currencyOf(conversion.currency) } : null;
      await queueAdjustment(db, delivery, kind, adjustment, at);
      out.adjustments += 1;
    }
    await clearMatching(db, [conversion.id]);
  }
  return out;
}

module.exports = { retractConversion };
