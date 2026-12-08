// **The service `sync`** (TODO-google-ads GA4.2): keeps the mirror (`mirror.js`) and the change
// history (`history.js`) of every Google Ads account with a client.
//
// - **What is due.** An account is read whole first, and then once a day; between, its changes are
//   read every quarter of an hour (every hour at Test or Explorer access, whose operations a day are
//   few). Every read ends with the change history.
// - **Turns.** A read is a list of searches. Each pass gives every due account a turn of at most
//   `READS_PER_TURN` searches, those in the middle of a read first and then the longest waiting, so
//   a large account does not hold up the others.
// - **Stopping part way.** Google's quota (`RateLimited`), Google unreachable, or the service
//   stopped: what was written stays, and the read goes on from the search it stopped at. A whole
//   read's progress is kept on the account's row (`mirror_job`), so it goes on after a restart too;
//   a changes read is cheap and starts again (the account's change list was not marked read).
// - **Refusals.** Google refusing the account (its access, the account closed) stops the read and is
//   written on the row (`mirror_problem`); the health service raises the alerts about accounts.
//   Google refusing one of the parts that are not needed for the rest (recommendations, the ads'
//   asset performance, the change history) is noted on the row and the read goes on.

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");
const mirror = require("./mirror.js");
const history = require("./history.js");
const { settingsOf } = require("./settings.js");
const { MIRROR_TABLES } = require("./tables.js");

const MINUTE_MS = 60 * 1000;
const DAY_MS = 24 * 60 * MINUTE_MS;
const iso = (ms) => new Date(ms).toISOString();

const FULL_MS = DAY_MS;
const CHANGES_MS = 15 * MINUTE_MS;
/** At Test or Explorer access (2,880 operations a day against real accounts), changes hourly. */
const CHANGES_SLOW_MS = 60 * MINUTE_MS;

const INTERVAL_MS = MINUTE_MS;
const SOON_MS = 2000;
/** How long an account whose read failed (other than for the quota) is left alone. */
const RETRY_MS = 15 * MINUTE_MS;
/** Searches in one turn of one account. */
const READS_PER_TURN = 4;
const ROWS = 1000;

const changesEvery = (settings) => (["test", "explorer"].includes(settings.access_level) ? CHANGES_SLOW_MS : CHANGES_MS);

/** What is due for an account now: "full", "changes", or null. */
function due(acct, now, changesMs = CHANGES_MS) {
  if (!acct.mirror_full_at || !acct.mirror_changes_to || !acct.mirrored_at) return "full";
  if (now - Date.parse(acct.mirror_full_at) >= FULL_MS) return "full";
  if (now - Date.parse(acct.mirrored_at) >= changesMs) return "changes";
  return null;
}

const fullReads = () => [...mirror.ORDER.map((kind) => ({ kind })), { history: true }];

/** A new read of an account: whole, or its changes (worked out at its first search). */
function newJob(acct, full, now) {
  return {
    full,
    started: now,
    to: gaql.nowIn(acct.time_zone, now),
    reads: full ? fullReads() : [{ changes: true }, { history: true }],
    counts: { read: 0, new: 0, changed: 0, gone: 0, outside: 0 },
    notes: [],
    failed: new Set(),
  };
}

/** A whole read's progress as the account's row keeps it, and back. */
const saved = (job) => ({ started: job.started, to: job.to, reads: job.reads.map((r) => r.kind || "history"), notes: job.notes, failed: [...job.failed] });
function restored(acct, now) {
  const j = acct.mirror_job;
  if (!j || typeof j !== "object" || !Array.isArray(j.reads) || !(now - Number(j.started) < FULL_MS)) return null;
  const reads = j.reads.filter((k) => k === "history" || mirror.KINDS[k]).map((k) => (k === "history" ? { history: true } : { kind: k }));
  return { full: true, started: Number(j.started), to: String(j.to), reads, counts: { read: 0, new: 0, changed: 0, gone: 0, outside: 0 }, notes: j.notes || [], failed: new Set(j.failed || []) };
}

const add = (job, c) => {
  for (const k of ["read", "new", "changed", "gone"]) job.counts[k] += c[k] || 0;
};

/** The resource names of the ads whose review has not finished: read again at every changes read. */
async function unsettledAds(db, acct) {
  const rows = await db.ga_ads.where({ account: acct.id, at_google: true, review_status: "REVIEW_IN_PROGRESS" }).limit(ROWS).rows();
  return rows.map((r) => r.resource_name);
}

/** The changes read's first search: what changed, as searches by name, in the whole read's order. */
async function expandChanges(db, cfg, acct, job) {
  const from = gaql.shiftWall(acct.mirror_changes_to, -mirror.CHANGES_OVERLAP_MS);
  const changed = await mirror.changedSince(cfg, acct, from, job.to);
  if (changed.full) {
    // As many as Google lists: read it all instead.
    job.full = true;
    job.notes.push(`more than ${mirror.CHANGES_LIMIT - 1} changes since the last read: read in full`);
    return fullReads().filter((r) => !r.history);
  }
  const unsettled = await unsettledAds(db, acct);
  if (unsettled.length) changed.names.ad_group_ad = [...new Set([...(changed.names.ad_group_ad || []), ...unsettled])];
  const reads = [];
  for (const kind of mirror.ORDER) {
    for (const names of mirror.chunks(changed.names[kind] || [], mirror.NAMES_PER_QUERY)) reads.push({ kind, names });
  }
  return reads;
}

/** Google refused a part the rest does not need: noted, and the read goes on. */
const soft = (read, e) => e instanceof gads.GoogleAdsError && (read.history || (read.kind && mirror.KINDS[read.kind].soft));

/**
 * One turn of a read: at most `limit` searches. Answers whether the read is finished. A failure
 * that passes is thrown with the read left where it was, so the next turn makes the same search.
 */
async function turn(db, cfg, acct, conn, job, now, limit = READS_PER_TURN) {
  for (let n = 0; job.reads.length && n < limit; n++) {
    const read = job.reads[0];
    try {
      if (read.changes) {
        const reads = await expandChanges(db, cfg, acct, job);
        job.reads.splice(0, 1, ...reads);
        continue;
      }
      if (read.history) {
        const c = await history.readHistory(db, cfg, acct, conn, now);
        job.counts.outside += c.new;
        if (!c.more) job.reads.shift();
        continue;
      }
      add(job, await mirror.readKind(db, cfg, acct, read.kind, read.names || null, now));
      job.reads.shift();
    } catch (e) {
      if (mirror.passing(e) || !soft(read, e)) throw e;
      job.notes.push(`${read.history ? "the change history" : read.kind.replace(/_/g, " ")} could not be read: ${e.message}`);
      if (read.kind) for (const t of mirror.KINDS[read.kind].tables) job.failed.add(t);
      job.reads.shift();
    }
  }
  return job.reads.length === 0;
}

/** The accounts the mirror reads: open client accounts with a client, reached by an enabled connection. */
async function mirrored(db) {
  const conns = new Map();
  for (const c of await db.ga_connections.where({ enabled: true }).limit(ROWS).rows()) if (c.credentials) conns.set(c.id, c);
  const accounts = (await db.ga_accounts.where({ reachable: true }).limit(ROWS).rows()).filter(
    (a) => a.client !== null && !a.is_manager && a.status === "ENABLED" && a.time_zone && conns.has(a.connection),
  );
  return { conns, accounts };
}

/**
 * One pass: each account that is due, or whose read is not finished, gets one turn. Answers
 * `{ more }`: whether a read is left unfinished, so the next pass should come soon. `context`
 * keeps each account's read (`jobs`) and how long it is left alone (`waits`) between passes.
 */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const changesMs = changesEvery(settings);
  const stopped = context.stopped || (() => false);
  const { conns, accounts } = await mirrored(db);
  const waiting = (a) => (a.mirrored_at ? Date.parse(a.mirrored_at) : 0);
  const busy = (a) => context.jobs.has(a.id) || !!a.mirror_job;
  accounts.sort((a, b) => Number(busy(b)) - Number(busy(a)) || waiting(a) - waiting(b));

  let more = false;
  for (const acct of accounts) {
    if (stopped()) return { more: true };
    if ((context.waits.get(acct.id) || 0) > now) continue;
    let job = context.jobs.get(acct.id) || restored(acct, now);
    if (!job) {
      const what = due(acct, now, changesMs);
      if (!what) continue;
      job = newJob(acct, what === "full", now);
    }
    context.jobs.set(acct.id, job);
    const conn = conns.get(acct.connection);
    const cfg = gads.connection(settings, conn.credentials, context.extra);
    const name = acct.name ? `${acct.name} (${acct.customer_id})` : acct.customer_id;
    try {
      const finished = await turn(db, cfg, acct, conn, job, now, context.reads_per_turn);
      if (!finished) {
        if (job.full) await db.ga_accounts.where({ id: acct.id }).update({ mirror_job: saved(job) });
        more = true;
        continue;
      }
      if (job.full) {
        const tables = MIRROR_TABLES.filter((t) => !job.failed.has(t));
        job.counts.gone += await mirror.markGone(db, acct, tables, iso(job.started), now);
      }
      const done = { mirrored_at: iso(job.started), mirror_changes_to: job.to, mirror_problem: job.notes.join("; ") || null, mirror_job: null };
      if (job.full) done.mirror_full_at = iso(job.started);
      await db.ga_accounts.where({ id: acct.id }).update(done);
      context.jobs.delete(acct.id);
      context.waits.delete(acct.id);
      const c = job.counts;
      if (job.full || c.new || c.changed || c.gone || c.outside) {
        context.log(`google-ads: ${name}: ${job.full ? "whole read" : "changes"}: ${c.read} read, ${c.new} new, ${c.changed} changed, ${c.gone} gone, ${c.outside} changes made outside`);
      }
    } catch (e) {
      let problem;
      if (mirror.passing(e)) {
        // Google asked to wait, or did not answer: the read goes on from here later.
        context.waits.set(acct.id, Math.max(Number(e.retry_at) || 0, e.rate_limited ? 0 : now + RETRY_MS));
        problem = `waiting to go on: ${e.message}`;
        if (job.full) await db.ga_accounts.where({ id: acct.id }).update({ mirror_job: saved(job) });
      } else {
        // Google refused, or something else went wrong: started again later.
        context.jobs.delete(acct.id);
        context.waits.set(acct.id, now + RETRY_MS);
        problem = `could not read its campaigns: ${(e && e.message) || e}`;
        await db.ga_accounts.where({ id: acct.id }).update({ mirror_job: null });
        if (!(e instanceof gads.GoogleAdsError)) context.log.error(`google-ads: ${name}: ${problem}`);
      }
      if (problem !== acct.mirror_problem) await db.ga_accounts.where({ id: acct.id }).update({ mirror_problem: problem });
    }
  }
  return { more };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `quota`). */
async function start(ctx, extra) {
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = { configuration: ctx.configuration, log: ctx.log, extra: extra || {}, jobs: new Map(), waits: new Map(), stopped: () => stopped };
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    let more = false;
    try {
      more = (await sweep(ctx.db, context)).more;
    } catch (e) {
      ctx.log.error(`google-ads: mirror: ${(e && e.message) || e}`);
    }
    running = false;
    schedule(more || again ? SOON_MS : INTERVAL_MS);
  }
  // An account given a client is read at once, not at the next pass.
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("ga_accounts", (change) => {
      if (change.own || change.op === "delete") return;
      if (running) again = true;
      else schedule(SOON_MS);
    });
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { FULL_MS, CHANGES_MS, CHANGES_SLOW_MS, READS_PER_TURN, due, newJob, turn, sweep, start, changesEvery, mirrored };
