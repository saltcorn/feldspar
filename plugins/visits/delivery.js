// **The service** `delivery` (TODO-web-analytics WA3.5): the outbox (`vc_deliveries`) delivered to
// the ad platforms.
//
// A sweep claims the deliveries that are due, groups them by destination and hands each group,
// in batches no larger than the platform takes in one call, to the platform's adapter
// (`adapters.js`). Then each delivery is:
// - `sent`, with the platform's answer;
// - `failed`, with the reason: the platform refused it; or it is past the platform's deadline
//   (Meta: a conversion more than 7 days old; Google: a click older than the conversion
//   window, at most 90 days); or a retry would be; or it was tried `MAX_ATTEMPTS` times;
// - `skipped`: retracted, or no longer mapped, before it was sent;
// - or left pending for later: retried with an exponential back-off on an error, put off without
//   an attempt counted when the platform rate-limits (`retryAfter`), and put off for an hour
//   while its destination is disabled or its platform has no adapter yet.
//
// Once a conversion's deliveries are all final, its matching data (address, user agent, hashed
// identifiers) is cleared: it was kept only to be sent.
//
// **Claiming.** The due rows are read, then claimed in one conditional update — still pending,
// still due — that moves their next attempt a lease ahead; only the rows that update answers are
// delivered. Two sweeps at once, on one server or two, never send a delivery twice, and a sweep
// that dies mid-way leaves its rows to be tried again when the lease runs out.
//
// The service sweeps every minute, and soon after a delivery is queued.

"use strict";

const { PLATFORMS, clearMatching } = require("./conversions.js");
const { adapterFor } = require("./adapters.js");

const DAY_MS = 86400 * 1000;

/** Deliveries claimed at a time (one call's row cap), and how many times a sweep claims: enough
 * to fill Google's batch of 2000. */
const CLAIM_LIMIT = 1000;
const CLAIM_ROUNDS = 4;

/** How long a claim holds a delivery: a sweep that dies leaves it to be tried again after. */
const LEASE_MS = 10 * 60 * 1000;

/** The back-off after a failed attempt: a minute, doubling, at most six hours. */
const RETRY_BASE_MS = 60 * 1000;
const RETRY_MAX_MS = 6 * 3600 * 1000;

/** Attempts before a delivery is given up. */
const MAX_ATTEMPTS = 20;

/** How long a delivery waits while its destination is disabled or has no adapter. */
const UNAVAILABLE_MS = 3600 * 1000;

/** How often the service sweeps, and how soon after a delivery is queued. */
const INTERVAL_MS = 60 * 1000;
const SOON_MS = 2000;

const iso = (ms) => new Date(ms).toISOString();

/** The wait before attempt `attempts + 1`. */
function backoff(attempts) {
  return Math.min(RETRY_BASE_MS * 2 ** Math.max(0, attempts - 1), RETRY_MAX_MS);
}

/** A destination's own settings and credentials, parsed when they are JSON text. */
function parsed(value) {
  if (typeof value !== "string") return value || {};
  try {
    return JSON.parse(value);
  } catch (_) {
    return {};
  }
}

/** The last moment a conversion may be sent to a destination (ms), and what it is counted from;
 * null for a platform with no deadline. Google's window is the destination's
 * `click_window_days` when it is shorter than the platform's. */
function deadlineOf(destination, conversion) {
  const platform = PLATFORMS[destination.platform];
  if (!platform || !platform.deadline) return null;
  let days = platform.deadline.days;
  const own = Number(parsed(destination.settings).click_window_days);
  if (platform.deadline.from === "click" && Number.isInteger(own) && own >= 1 && own < days) days = own;
  const click = conversion.source && conversion.source.clicks ? conversion.source.clicks[destination.platform] : null;
  if (platform.deadline.from === "click" && click && click.at) {
    return { at: Date.parse(click.at) + days * DAY_MS, reason: `its ${destination.platform} ad click is more than ${days} days old` };
  }
  return { at: Date.parse(conversion.created_at) + days * DAY_MS, reason: `the conversion is more than ${days} days old` };
}

/** Each element of `list`, keyed by `key(element)`. */
function byKey(list, key) {
  const out = new Map();
  for (const x of list) out.set(key(x), x);
  return out;
}

/** Rows of `table` whose ids are `ids`, by id. */
async function rowsById(table, ids) {
  const unique = [...new Set(ids)];
  return unique.length ? byKey(await table.where({ id: { in: unique } }).rows(), (r) => r.id) : new Map();
}

/**
 * One sweep at `now` (ms): the due deliveries claimed and delivered. `adapters` are the module's
 * unless a test gives its own. Answers what became of them: `{ sent, failed, skipped, retried,
 * deferred, cleared }`, and `full` when it claimed as many as one sweep may (so there may be more).
 */
async function deliver(db, { now = Date.now(), adapters, log } = {}) {
  const out = { sent: 0, failed: 0, skipped: 0, retried: 0, deferred: 0, cleared: 0, full: false };
  const claimed = [];
  for (let round = 0; round < CLAIM_ROUNDS; round++) {
    const due = await db.vc_deliveries
      .where({ status: "pending", next_attempt: { lte: iso(now) } })
      .orderBy("next_attempt")
      .limit(CLAIM_LIMIT)
      .rows();
    if (!due.length) break;
    const claim = await db.vc_deliveries
      .where({ id: { in: due.map((d) => d.id) }, status: "pending", next_attempt: { lte: iso(now) } })
      .update({ next_attempt: iso(now + LEASE_MS) });
    const won = new Set(Array.isArray(claim && claim.ids) ? claim.ids : due.map((d) => d.id));
    claimed.push(...due.filter((d) => won.has(d.id)));
    out.full = due.length >= CLAIM_LIMIT;
    if (!out.full) break;
  }
  if (!claimed.length) return out;

  const conversions = await rowsById(db.vc_conversions, claimed.map((d) => d.conversion));
  const destinations = await rowsById(db.vc_destinations, claimed.map((d) => d.destination));
  const mappingRows = destinations.size ? await db.vc_mappings.where({ destination: { in: [...destinations.keys()] } }).rows() : [];
  const mappings = byKey(mappingRows, (m) => `${m.destination}\u0000${m.event}`);
  const touched = new Set();

  /** A delivery's new state, written. Only over a delivery still pending — a retraction made
   * while it was claimed has the last word — except that one the platform took is `sent`
   * whatever happened meanwhile. */
  const settle = async (delivery, values, count) => {
    const where = count === "sent" ? { id: delivery.id } : { id: delivery.id, status: "pending" };
    const { updated } = await db.vc_deliveries.where(where).update(values);
    if (updated) out[count] += 1;
    touched.add(delivery.conversion);
  };
  const final = (delivery, status, error, extra = {}) =>
    settle(delivery, { status, last_error: error || null, next_attempt: null, ...extra }, status === "sent" ? "sent" : status);
  const later = (delivery, ms, error, attempted, deadline) => {
    const attempts = delivery.attempts + (attempted ? 1 : 0);
    if (attempted && attempts >= MAX_ATTEMPTS) return final(delivery, "failed", `gave up after ${attempts} attempts: ${error}`, { attempts });
    if (deadline && now + ms > deadline.at) {
      return final(delivery, "failed", `${error}; a later attempt would be past the deadline: ${deadline.reason}`, { attempts });
    }
    return settle(delivery, { attempts, next_attempt: iso(now + ms), last_error: error }, attempted ? "retried" : "deferred");
  };

  const groups = new Map();
  for (const d of claimed) {
    if (!groups.has(d.destination)) groups.set(d.destination, []);
    groups.get(d.destination).push(d);
  }
  for (const [destinationId, group] of groups) {
    const row = destinations.get(destinationId);
    if (!row) {
      for (const d of group) await final(d, "failed", "its destination no longer exists");
      continue;
    }
    const destination = { ...row, settings: parsed(row.settings), credentials: parsed(row.credentials) };
    const platform = PLATFORMS[destination.platform];
    // What can be decided without the platform.
    const ready = [];
    for (const d of group) {
      const conversion = conversions.get(d.conversion);
      if (!conversion) {
        await final(d, "failed", "its conversion no longer exists");
        continue;
      }
      const deadline = deadlineOf(destination, conversion);
      if (deadline && now > deadline.at) {
        await final(d, "failed", `past ${destination.platform}'s deadline: ${deadline.reason}`);
        continue;
      }
      if (d.kind === "conversion" && conversion.retracted_at) {
        await final(d, "skipped", "retracted before it was sent");
        continue;
      }
      const mapping = mappings.get(`${destination.id}\u0000${conversion.name}`);
      if (!mapping) {
        await final(d, "skipped", `${conversion.name} is no longer mapped to ${destination.name}`);
        continue;
      }
      ready.push({ delivery: d, conversion, mapping, deadline });
    }
    if (!ready.length) continue;
    const adapter = platform ? adapterFor(destination.platform, adapters) : null;
    const unavailable = !destination.enabled
      ? `the destination ${destination.name} is disabled`
      : !adapter
        ? `this module cannot send to ${destination.platform} yet`
        : null;
    if (unavailable) {
      for (const item of ready) await later(item.delivery, UNAVAILABLE_MS, unavailable, false, item.deadline);
      continue;
    }

    const size = Math.max(1, Math.min(platform.batch, Number.isInteger(adapter.batch) && adapter.batch > 0 ? adapter.batch : platform.batch));
    const batches = [];
    for (const kind of ["conversion", "adjustment"]) {
      const items = ready.filter((i) => (i.delivery.kind === "conversion") === (kind === "conversion"));
      for (let i = 0; i < items.length; i += size) batches.push({ kind, items: items.slice(i, i + size) });
    }
    let pausedFor = null;
    for (const { kind, items } of batches) {
      if (pausedFor !== null) {
        for (const item of items) await later(item.delivery, pausedFor.ms, pausedFor.error, false, item.deadline);
        continue;
      }
      const call = kind === "conversion" ? adapter.send : adapter.adjust;
      if (typeof call !== "function") {
        for (const item of items) await final(item.delivery, "failed", `${destination.platform} conversions cannot be ${item.delivery.kind === "retraction" ? "retracted" : "restated"}`);
        continue;
      }
      const argument = {
        destination,
        now,
        items: items.map(({ delivery, conversion, mapping }) => ({
          delivery,
          conversion: conversion.restated_value !== null && conversion.restated_value !== undefined ? { ...conversion, value: conversion.restated_value } : conversion,
          mapping,
        })),
      };
      let results;
      try {
        results = await call.call(adapter, argument);
      } catch (e) {
        const error = (e && e.message) || String(e);
        const retryAfter = Number(e && e.retryAfter);
        if (Number.isFinite(retryAfter) && retryAfter > 0) {
          pausedFor = { ms: retryAfter * 1000, error: `${destination.platform} asked to wait ${retryAfter}s: ${error}` };
          for (const item of items) await later(item.delivery, pausedFor.ms, pausedFor.error, false, item.deadline);
        } else {
          if (log) log.warn(`visits: delivery to ${destination.name} failed: ${error}`);
          for (const item of items) await later(item.delivery, backoff(item.delivery.attempts + 1), error, true, item.deadline);
        }
        continue;
      }
      for (let i = 0; i < items.length; i++) {
        const { delivery, deadline } = items[i];
        const result = Array.isArray(results) ? results[i] : null;
        const attempts = delivery.attempts + 1;
        if (result && result.status === "sent") {
          await final(delivery, "sent", null, { attempts, sent_at: iso(now), response: result.response === undefined ? null : result.response });
        } else if (result && result.status === "failed") {
          await final(delivery, "failed", String(result.error || "refused"), {
            attempts,
            response: result.response === undefined ? null : result.response,
          });
        } else {
          const error = result && result.error ? String(result.error) : `${destination.platform} gave no answer for it`;
          await later(delivery, backoff(attempts), error, true, deadline);
        }
      }
    }
  }
  out.cleared = await clearMatching(db, [...touched]);
  return out;
}

/** The service's `start`: a sweep now, every minute, and soon after a delivery is queued, until
 * it is stopped. A full sweep is followed at once by the next. */
async function start(ctx, { adapters } = {}) {
  let timer = null;
  let timerAt = 0;
  let stopped = false;
  let running = false;
  let again = false;
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timerAt = Date.now() + ms;
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    if (running) {
      again = true;
      return;
    }
    running = true;
    let full = false;
    try {
      const done = await deliver(ctx.db, { adapters, log: ctx.log });
      full = done.full;
      const { sent, failed, retried } = done;
      if (sent || failed || retried) ctx.log(`visits: delivered ${JSON.stringify({ sent, failed, retried })}`);
    } catch (e) {
      ctx.log.error(`visits: delivery: ${(e && e.stack) || e}`);
    } finally {
      running = false;
    }
    schedule(full || again ? 0 : INTERVAL_MS);
    again = false;
  }
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("vc_deliveries", (change) => {
      // Sooner than the next sweep, and never later: a stream of conversions must not keep
      // putting it off.
      if (change.op !== "insert" || !change.row || change.row.status !== "pending") return;
      if (!running && (!timer || timerAt > Date.now() + SOON_MS)) schedule(SOON_MS);
      if (running) again = true;
    });
  }
  await run();
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { CLAIM_LIMIT, LEASE_MS, MAX_ATTEMPTS, UNAVAILABLE_MS, backoff, deadlineOf, deliver, start };
