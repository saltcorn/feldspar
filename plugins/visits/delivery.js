// **The service** `delivery` (TODO-web-analytics WA3.5): the outbox (`vc_deliveries`) delivered to
// the ad platforms.
//
// A sweep claims the deliveries that are due, groups them by destination and hands each group,
// in batches no larger than the platform takes in one call, to the platform's adapter
// (`adapters.js`). Then each delivery is:
// - `sent`, with the platform's answer;
// - `accepted`, where the platform answers only later what became of it (Google, WA5.4): it is asked
//   after 30 minutes, then less often, up to hourly, until the delivery is `sent` or `failed`. With no
//   answer 24 hours after sending it is `sent`, marked `unconfirmed`. An adjustment waits for the
//   conversion it adjusts, and is not sent if that failed or was never confirmed;
// - `failed`, with the reason: the platform refused it; or it is past the platform's deadline
//   (Meta: a conversion more than 7 days old; Google: a click older than the conversion
//   window, at most 90 days); or a retry would be; or it was tried `MAX_ATTEMPTS` times;
// - `skipped`: retracted, no longer mapped, or advertising refused by the visitor, before it was
//   sent (an opt_out visitor's is sent marked as such where the platform allows it: Meta's
//   Limited Data Use);
// - or left pending for later: retried with an exponential back-off on an error, put off without
//   an attempt counted when the platform rate-limits (`retryAfter`), and put off for an hour
//   while its destination is disabled, needs something fixed (an expired token, shown as the
//   destination's `problem`) or its platform has no adapter yet.
//
// Once a conversion's deliveries are all final, its matching data (address, user agent, hashed
// identifiers) is cleared: it was kept only to be sent.
//
// **Claiming.** The due rows are read, then claimed in one conditional update — still pending,
// still due — that moves their next attempt a lease ahead; only the rows that update answers are
// delivered. Two sweeps at once, on one server or two, never send a delivery twice, and a sweep
// that dies mid-way leaves its rows to be tried again when the lease runs out.
//
// The service sweeps every minute, and soon after a delivery is queued. It also sends the test
// conversions an admin asks for (`send_test` on a destination) and reports each destination's
// health (`health.js`).

"use strict";

const { PLATFORMS, clearMatching, kindOf, mappingKind } = require("./conversions.js");
const { adapterFor } = require("./adapters.js");
const { matchedFields } = require("./reporting.js");
const { healthOf } = require("./health.js");

const DAY_MS = 86400 * 1000;

/** Deliveries claimed at a time (one call's row cap), and how many times a sweep claims: enough
 * to fill Google's batch of 2000. */
const CLAIM_LIMIT = 1000;
const CLAIM_ROUNDS = 4;

/** Rows read by id in one call. */
const READ_LIMIT = 500;

/** How long a claim holds a delivery: a sweep that dies leaves it to be tried again after. */
const LEASE_MS = 10 * 60 * 1000;

/** The back-off after a failed attempt: a minute, doubling, at most six hours. */
const RETRY_BASE_MS = 60 * 1000;
const RETRY_MAX_MS = 6 * 3600 * 1000;

/** Attempts before a delivery is given up. */
const MAX_ATTEMPTS = 20;

/** How long a delivery waits while its destination is disabled or has no adapter. */
const UNAVAILABLE_MS = 3600 * 1000;

/** When the platform is first asked what became of an accepted delivery; the most between two askings;
 * and when the asking ends. */
const CHECK_FIRST_MS = 30 * 60 * 1000;
const CHECK_MAX_MS = 3600 * 1000;
const CHECK_END_MS = DAY_MS;

/** How often the service sweeps, and how soon after a delivery is queued. */
const INTERVAL_MS = 60 * 1000;
const SOON_MS = 2000;

/** How often every destination's health is reported, beside those a sweep delivered to. */
const HEALTH_MS = 3600 * 1000;

const iso = (ms) => new Date(ms).toISOString();

/** The wait before attempt `attempts + 1`. */
function backoff(attempts) {
  return Math.min(RETRY_BASE_MS * 2 ** Math.max(0, attempts - 1), RETRY_MAX_MS);
}

/** The wait before the next check, `elapsed` ms after sending: 30 minutes, and 1.3 times the last each
 * time, up to an hour (Google's own advice). */
function checkWait(elapsed) {
  return Math.min(CHECK_FIRST_MS + 0.3 * Math.max(0, elapsed), CHECK_MAX_MS);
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

/** A destination's credentials: JSON, or an access token written as it is. */
function credentialsOf(value) {
  if (typeof value !== "string" || /^\s*\{/.test(value)) return parsed(value);
  return value.trim() ? { access_token: value.trim() } : {};
}

/** A `vc_destinations` row as an adapter is handed it. */
const opened = (row) => ({ ...row, settings: parsed(row.settings), credentials: credentialsOf(row.credentials) });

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
  const found = [];
  for (let i = 0; i < unique.length; i += READ_LIMIT) {
    found.push(...(await table.where({ id: { in: unique.slice(i, i + READ_LIMIT) } }).rows()));
  }
  return byKey(found, (r) => r.id);
}

/**
 * The conversions whose visitor has refused advertising since they were recorded (WA2.4), by the
 * choice `vc_consents` keeps: a set of ids.
 */
async function refusedSince(db, conversions) {
  const visitors = new Map();
  for (const c of conversions) if (c.visitor) visitors.set(c.visitor, [...(visitors.get(c.visitor) || []), c]);
  const refused = new Set();
  for (const [visitor, theirs] of visitors) {
    const last = await db.vc_consents.where({ visitor }).orderBy("created_at", "desc").first();
    if (!last || last.advertising) continue;
    for (const c of theirs) if (Date.parse(last.created_at) >= Date.parse(c.created_at)) refused.add(c.id);
  }
  return refused;
}

/** What is wrong with a destination (null: nothing), written when it changed. */
async function noteProblem(db, row, problem) {
  if ((row.problem || null) === problem) return;
  await db.vc_destinations.where({ id: row.id }).update({ problem });
  row.problem = problem;
}

/** The test conversions asked for: `send_test` ticked on a destination. Each is claimed by
 * unticking it, so two servers send one. */
async function sendTests(db, { now = Date.now(), adapters } = {}) {
  for (const row of await db.vc_destinations.where({ send_test: true }).rows()) {
    const { updated } = await db.vc_destinations.where({ id: row.id, send_test: true }).update({ send_test: false });
    if (!updated) continue;
    const adapter = adapterFor(row.platform, adapters);
    let result;
    try {
      if (!adapter || typeof adapter.test !== "function") throw new Error(`this module cannot send a test to ${row.platform}`);
      const mappings = await db.vc_mappings.where({ destination: row.id }).orderBy("id").limit(READ_LIMIT).rows();
      result = await adapter.test({ destination: opened(row), now, mappings });
      await noteProblem(db, row, null);
    } catch (e) {
      result = `failed: ${(e && e.message) || e}`;
    }
    await db.vc_destinations.where({ id: row.id }).update({ test_result: `${iso(now)}: ${result}` });
  }
}

/** Each destination's health, written on it. `ids`: only those. */
async function reportHealth(db, { now = Date.now(), adapters, ids } = {}) {
  for (const row of await db.vc_destinations.orderBy("id").limit(CLAIM_LIMIT).rows()) {
    if (ids && !ids.includes(row.id)) continue;
    const adapter = adapterFor(row.platform, adapters);
    await db.vc_destinations.where({ id: row.id }).update({ health: await healthOf(db, row, adapter && adapter.inputs, now) });
  }
}

/**
 * **Checking** (WA5.4): the accepted deliveries whose check is due, claimed as `deliver` claims, and
 * settled by what their platform says became of each request. Answers `{ sent, failed, waiting,
 * cleared, full, destinations }`.
 */
async function checkAccepted(db, { now = Date.now(), adapters, log } = {}) {
  const out = { sent: 0, failed: 0, waiting: 0, cleared: 0, full: false, destinations: [] };
  const claimed = [];
  for (let round = 0; round < CLAIM_ROUNDS; round++) {
    const isDue = { status: "accepted", next_check: { lte: iso(now) } };
    const due = await db.vc_deliveries.where(isDue).orderBy("next_check").limit(CLAIM_LIMIT).rows();
    if (!due.length) break;
    const claim = await db.vc_deliveries.where({ id: { in: due.map((d) => d.id) }, ...isDue }).update({ next_check: iso(now + LEASE_MS) });
    const won = new Set(Array.isArray(claim && claim.ids) ? claim.ids : due.map((d) => d.id));
    claimed.push(...due.filter((d) => won.has(d.id)));
    out.full = due.length >= CLAIM_LIMIT;
    if (!out.full) break;
  }
  if (!claimed.length) return out;
  const destinations = await rowsById(db.vc_destinations, claimed.map((d) => d.destination));
  out.destinations = [...destinations.keys()];

  const requests = new Map();
  for (const d of claimed) {
    const key = `${d.destination}\u0000${d.request_id}`;
    if (!requests.has(key)) requests.set(key, []);
    requests.get(key).push(d);
  }
  const paused = new Map();
  for (const group of requests.values()) {
    const [{ destination: id, request_id: requestId }] = group;
    const row = destinations.get(id);
    const adapter = row ? adapterFor(row.platform, adapters) : null;
    // Between two checks a request says nothing new, so an error just waits for the next one.
    let results = null;
    let error = null;
    if (!adapter || typeof adapter.check !== "function") {
      error = "its result cannot be asked for";
    } else if (paused.has(id)) {
      error = paused.get(id);
    } else {
      try {
        results = await adapter.check({ destination: opened(row), requestId, now, items: group.map((delivery) => ({ delivery })) });
      } catch (e) {
        error = (e && e.message) || String(e);
        if (e && e.problem) await noteProblem(db, row, error);
        if (e && (e.problem || e.retryAfter)) paused.set(id, error);
        if (log) log.warn(`visits: the result of a request to ${row.name} is not known yet: ${error}`);
      }
    }
    // Rows with one outcome are written together: a request may hold 2000.
    const writes = new Map();
    group.forEach((delivery, i) => {
      const result = (Array.isArray(results) && results[i]) || { status: "waiting" };
      const elapsed = now - Date.parse(delivery.sent_at);
      let count = result.status;
      let values;
      if (count === "sent" || count === "failed") {
        const why = count === "failed" ? String(result.error || "refused") : null;
        values = { status: count, last_error: why, next_check: null, response: result.response === undefined ? delivery.response : result.response };
      } else if (!(elapsed < CHECK_END_MS)) {
        count = "sent";
        values = { status: "sent", last_error: null, next_check: null, response: { ...(delivery.response || {}), unconfirmed: true } };
      } else {
        count = "waiting";
        values = { next_check: iso(now + checkWait(elapsed)), last_error: error };
      }
      const key = JSON.stringify([count, values]);
      if (!writes.has(key)) writes.set(key, { count, values, ids: [] });
      writes.get(key).ids.push(delivery.id);
    });
    for (const { count, values, ids } of writes.values()) {
      for (let i = 0; i < ids.length; i += READ_LIMIT) {
        // Only over the request asked about: an adjustment may have been queued again meanwhile.
        const still = { id: { in: ids.slice(i, i + READ_LIMIT) }, status: "accepted", request_id: requestId };
        const { updated } = await db.vc_deliveries.where(still).update(values);
        out[count] += updated;
      }
    }
  }
  // Only a conversion's own result makes its matching data final.
  out.cleared = await clearMatching(db, claimed.filter((d) => d.kind === "conversion").map((d) => d.conversion));
  return out;
}

/** The other deliveries of each adjustment's conversion to its destination, by `conversion\0destination`. */
async function siblingsOf(db, adjustments) {
  const out = new Map();
  const ids = [...new Set(adjustments.map((d) => d.conversion))];
  for (let i = 0; i < ids.length; i += 50) {
    for (const d of await db.vc_deliveries.where({ conversion: { in: ids.slice(i, i + 50) } }).rows()) {
      const key = `${d.conversion}\u0000${d.destination}`;
      out.set(key, [...(out.get(key) || []), d]);
    }
  }
  return out;
}

/**
 * One sweep at `now` (ms): the due deliveries claimed and delivered. `adapters` are the module's
 * unless a test gives its own. Answers what became of them: `{ sent, accepted, failed, skipped, retried,
 * deferred, cleared }`, `full` when it claimed as many as one sweep may (so there may be more), and the
 * `destinations` (ids) it had deliveries of.
 */
async function deliver(db, { now = Date.now(), adapters, log } = {}) {
  const out = { sent: 0, accepted: 0, failed: 0, skipped: 0, retried: 0, deferred: 0, cleared: 0, full: false, destinations: [] };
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
  const refused = await refusedSince(db, [...conversions.values()]);
  const siblings = await siblingsOf(db, claimed.filter((d) => d.kind !== "conversion"));
  out.destinations = [...destinations.keys()];
  const touched = new Set();

  /** A delivery's new state, written. Only over a delivery still pending — a retraction made
   * while it was claimed has the last word — except that one the platform took is `sent`
   * (or `accepted`) whatever happened meanwhile. */
  const settle = async (delivery, values, count) => {
    const where = count === "sent" || count === "accepted" ? { id: delivery.id } : { id: delivery.id, status: "pending" };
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
    const destination = opened(row);
    const adapter = adapterFor(destination.platform, adapters);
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
      if (!mapping || mappingKind(mapping) !== kindOf(conversion)) {
        await final(d, "skipped", `${conversion.name} is no longer mapped to ${destination.name}`);
        continue;
      }
      // Advertising refused after it was recorded (WA2.4). Where it had been asked for, nothing is
      // sent; in opt_out, what was queued may be sent if the platform has a way to mark it.
      // An adjustment is not sent either: it would name the visitor's click again.
      const limited = refused.has(conversion.id);
      const optOut = conversion.consent && conversion.consent.regime === "opt_out";
      if (limited && !(d.kind === "conversion" && optOut && adapter && adapter.limits)) {
        await final(d, "skipped", "the visitor refused advertising before it was sent");
        continue;
      }
      if (d.kind !== "conversion") {
        // The conversion it adjusts must be there, and what was sent before it settled.
        const others = (siblings.get(`${d.conversion}\u0000${d.destination}`) || []).filter((o) => o.id !== d.id);
        const working = others.find((o) => o.status === "accepted");
        if (working) {
          const ms = Math.max(Date.parse(working.next_check) - now || 0, INTERVAL_MS);
          await later(d, ms, `waiting for ${destination.platform} to confirm what was sent before it`, false, deadline);
          continue;
        }
        const original = others.find((o) => o.kind === "conversion");
        if (original && original.status !== "sent") {
          await final(d, "skipped", `${destination.platform} does not have the conversion`);
          continue;
        }
        if (original && original.response && original.response.unconfirmed) {
          await final(d, "skipped", `${destination.platform} never confirmed the conversion, so it cannot be adjusted`);
          continue;
        }
      }
      ready.push({ delivery: d, conversion, mapping, deadline, limited });
    }
    if (!ready.length) continue;
    const unavailable = !destination.enabled
      ? `the destination ${destination.name} is disabled`
      : !adapter || !platform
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
        items: items.map(({ delivery, conversion, mapping, limited }) => ({
          delivery,
          conversion: conversion.restated_value !== null && conversion.restated_value !== undefined ? { ...conversion, value: conversion.restated_value } : conversion,
          mapping,
          limited,
        })),
      };
      let results;
      try {
        results = await call.call(adapter, argument);
      } catch (e) {
        const error = (e && e.message) || String(e);
        const retryAfter = Number(e && e.retryAfter);
        if (e && e.problem) {
          await noteProblem(db, row, error);
          pausedFor = { ms: UNAVAILABLE_MS, error };
          for (const item of items) await later(item.delivery, pausedFor.ms, error, false, item.deadline);
        } else if (Number.isFinite(retryAfter) && retryAfter > 0) {
          pausedFor = { ms: retryAfter * 1000, error: `${destination.platform} asked to wait ${retryAfter}s: ${error}` };
          for (const item of items) await later(item.delivery, pausedFor.ms, pausedFor.error, false, item.deadline);
        } else {
          if (log) log.warn(`visits: delivery to ${destination.name} failed: ${error}`);
          for (const item of items) await later(item.delivery, backoff(item.delivery.attempts + 1), error, true, item.deadline);
        }
        continue;
      }
      let reached = false;
      for (let i = 0; i < items.length; i++) {
        const { delivery, deadline } = items[i];
        const result = Array.isArray(results) ? results[i] : null;
        const attempts = delivery.attempts + 1;
        if (result && result.status === "sent") {
          reached = true;
          await final(delivery, "sent", null, { attempts, sent_at: iso(now), response: result.response === undefined ? null : result.response, ...matchedFields(result.response) });
        } else if (result && result.status === "accepted") {
          reached = true;
          const values = {
            status: "accepted",
            attempts,
            last_error: null,
            next_attempt: null,
            sent_at: iso(now),
            request_id: String(result.requestId),
            request_index: result.index,
            next_check: iso(now + CHECK_FIRST_MS),
            response: result.response === undefined ? null : result.response,
            ...matchedFields(result.response),
          };
          await settle(delivery, values, "accepted");
        } else if (result && result.status === "failed") {
          await final(delivery, "failed", String(result.error || "refused"), {
            attempts,
            response: result.response === undefined ? null : result.response,
          });
        } else if (result && (result.problem || result.retryAfter > 0)) {
          const error = String(result.error);
          if (result.problem) await noteProblem(db, row, error);
          pausedFor = { ms: result.problem ? UNAVAILABLE_MS : result.retryAfter * 1000, error };
          await later(delivery, pausedFor.ms, error, false, deadline);
        } else {
          const error = result && result.error ? String(result.error) : `${destination.platform} gave no answer for it`;
          await later(delivery, backoff(attempts), error, true, deadline);
        }
      }
      if (reached && pausedFor === null) await noteProblem(db, row, null);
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
  let healthAt = 0;
  let reportedAt = 0;
  const unreported = new Set();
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
      await sendTests(ctx.db, { adapters });
      // Checked first: an adjustment due now may be waiting for it.
      const checked = await checkAccepted(ctx.db, { adapters, log: ctx.log });
      const done = await deliver(ctx.db, { adapters, log: ctx.log });
      // After a delivery, and every hour: the 28 days move on. At most once a minute, as it counts
      // and a busy service sweeps all the time.
      const now = Date.now();
      for (const id of [...checked.destinations, ...done.destinations]) unreported.add(id);
      if (now - healthAt >= HEALTH_MS) {
        healthAt = reportedAt = now;
        unreported.clear();
        await reportHealth(ctx.db, { adapters });
      } else if (unreported.size && now - reportedAt >= INTERVAL_MS) {
        reportedAt = now;
        const ids = [...unreported];
        unreported.clear();
        await reportHealth(ctx.db, { adapters, ids });
      }
      full = done.full || checked.full;
      const { sent, accepted, failed, retried } = done;
      if (sent || accepted || failed || retried) ctx.log(`visits: delivered ${JSON.stringify({ sent, ...(accepted ? { accepted } : {}), failed, retried })}`);
      if (checked.sent || checked.failed) ctx.log(`visits: results ${JSON.stringify({ sent: checked.sent, failed: checked.failed })}`);
    } catch (e) {
      ctx.log.error(`visits: delivery: ${(e && e.stack) || e}`);
    } finally {
      running = false;
    }
    schedule(full || again ? 0 : INTERVAL_MS);
    again = false;
  }
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("vc_destinations", (change) => {
      if (change.own || !change.row || change.row.send_test !== true) return;
      if (running) again = true;
      else schedule(0);
    });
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

module.exports = { CLAIM_LIMIT, LEASE_MS, MAX_ATTEMPTS, UNAVAILABLE_MS, CHECK_FIRST_MS, CHECK_END_MS, backoff, checkWait, checkAccepted, deadlineOf, deliver, sendTests, reportHealth, start };
