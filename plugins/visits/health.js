// **A destination's health** (TODO-web-analytics WA4.5): what the delivery service writes on each
// `vc_destinations` row, and the destinations page (`page.js`) shows.
//
// Over the last 28 days: how many deliveries are in each state (and how many the platform never confirmed), the reasons for the failures, and
// for how many of the events sent each thing the platform matches people with was there. Those
// things themselves are gone by then (`clearMatching`), so each delivery's `response.matched` says
// which it had. Reasons and shares are of the latest 1000, which one read may answer.

"use strict";

const DAY_MS = 86400 * 1000;
const HEALTH_DAYS = 28;
const SAMPLE = 1000;

/** The health of `destination` at `now` (ms); `inputs` is its adapter's list, if it has one. */
async function healthOf(db, destination, inputs, now) {
  const recent = (where) => db.vc_deliveries.where({ destination: destination.id, created_at: { gte: new Date(now - HEALTH_DAYS * DAY_MS).toISOString() }, ...where });
  const counts = {};
  for (const status of ["sent", "accepted", "pending", "failed", "skipped"]) counts[status] = await recent({ status }).count();
  const failures = new Map();
  if (counts.failed) {
    for (const d of await recent({ status: "failed" }).orderBy("created_at", "desc").limit(SAMPLE).rows()) {
      const reason = d.last_error || "no reason given";
      failures.set(reason, (failures.get(reason) || 0) + 1);
    }
  }
  const out = {
    days: HEALTH_DAYS,
    ...counts,
    failures: [...failures].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([reason, count]) => ({ reason, count })),
  };
  if (inputs && (counts.sent || counts.accepted)) {
    const sent = (await recent({ status: { in: ["sent", "accepted"] }, kind: "conversion" }).orderBy("created_at", "desc").limit(SAMPLE).rows()).filter(
      (d) => d.response && Array.isArray(d.response.matched),
    );
    out.unconfirmed = sent.filter((d) => d.response.unconfirmed).length;
    if (sent.length) {
      out.sampled = sent.length;
      out.inputs = inputs.map(({ key, label, advice }) => {
        const share = Math.round((100 * sent.filter((d) => d.response.matched.includes(key)).length) / sent.length);
        return { key, label, share, advice: share < 80 ? advice : null };
      });
    }
  }
  return out;
}

module.exports = { HEALTH_DAYS, healthOf };
