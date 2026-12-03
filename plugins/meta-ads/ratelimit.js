// **Rate limits** (TODO-meta-ads MA1.3): how close each ad account, and the app, is to the limits
// Meta enforces, read from the usage headers of every answer, so the module slows down before Meta
// refuses rather than after.
//
// Meta reports usage as percentages of the current window in four headers:
//
// - `X-App-Usage`: the app as a whole (`call_count`, `total_cputime`, `total_time`).
// - `X-Business-Use-Case-Usage`: per business object (for the Marketing API, the ad account), keyed
//   by its id, with `estimated_time_to_regain_access` in minutes once it is throttled.
// - `X-Ad-Account-Usage`: the ad account the call was about (`acc_id_util_pct`,
//   `reset_time_duration` in seconds). It does not name the account, so the caller does.
// - `X-FB-Ads-Insights-Throttle`: the same for insights (`app_id_util_pct`, `acc_id_util_pct`).
//
// The policy, per key (an ad account's id without `act_`, or `app`):
//
// - below `slow` (75%) calls go as fast as they come;
// - from `slow` to `stop` (95%) calls on that key are spaced, up to `pace_ms` apart at `stop`;
// - at `stop`, or when Meta says how long until access returns, or after Meta refused a call for
//   its rate, the key is closed until then (at least `block_ms`).
//
// One limiter is shared by every call on the worker (`shared`), so two services reading the same
// account see each other's usage. A wait longer than the caller allows (`max_wait_ms`) is not
// waited: a `RateLimited` error says when to come back, so a service moves on to another account.

"use strict";

const SLOW = 75;
const STOP = 95;
const PACE_MS = 10 * 1000;
const BLOCK_MS = 60 * 1000;
/** Meta's window is an hour long: usage older than that says nothing. */
const STALE_MS = 60 * 60 * 1000;
/** How long one call may wait for its turn, unless the caller says otherwise. */
const MAX_WAIT_MS = 60 * 1000;

/** The key of an ad account: its id without `act_`. `null` for none. */
function accountKey(account) {
  if (account === undefined || account === null || account === "") return null;
  return String(account).trim().replace(/^act_/, "");
}

/** The ad account a Graph path is about, from `/act_<id>…`, or `null`. */
function accountOfPath(path) {
  const m = /(?:^|\/)act_(\d+)(?:[/?]|$)/.exec(String(path || ""));
  return m ? m[1] : null;
}

const parseJson = (text) => {
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
};

const num = (v) => (typeof v === "number" && Number.isFinite(v) ? v : Number.isFinite(+v) && v !== "" && v !== null ? +v : 0);

/** A header from a `Headers` object or a plain object. */
function header(headers, name) {
  if (!headers) return null;
  if (typeof headers.get === "function") return headers.get(name);
  const key = Object.keys(headers).find((k) => k.toLowerCase() === name);
  return key ? headers[key] : null;
}

/** An error saying the call was not made because a limit is near, and when to try again. */
class RateLimited extends Error {
  constructor(key, retry_at) {
    const who = key === "app" ? "the Meta app" : `ad account act_${key}`;
    super(`${who} is near Meta's rate limit; try again after ${new Date(retry_at).toISOString()}`);
    this.name = "RateLimited";
    this.rate_limited = true;
    this.key = key;
    this.retry_at = retry_at;
  }
}

class Limiter {
  constructor(options = {}) {
    this.slow = options.slow ?? SLOW;
    this.stop = options.stop ?? STOP;
    this.pace_ms = options.pace_ms ?? PACE_MS;
    this.block_ms = options.block_ms ?? BLOCK_MS;
    this.keys = new Map();
  }

  entry(key) {
    let e = this.keys.get(key);
    if (!e) {
      e = { usage: 0, seen_at: 0, blocked_until: 0, last_call: 0 };
      this.keys.set(key, e);
    }
    return e;
  }

  /** Forget everything (tests). */
  reset() {
    this.keys.clear();
  }

  /** What is known of one key: `{ usage, blocked_until }`, or `null`. */
  state(key) {
    const e = this.keys.get(key);
    return e ? { usage: e.usage, blocked_until: e.blocked_until } : null;
  }

  /** The keys a call on `account` counts against. */
  keysFor(account) {
    const k = accountKey(account);
    return k ? ["app", k] : ["app"];
  }

  /** Record one key's usage, in percent, and how long until access returns if Meta said. */
  note(key, usage, now, regain_ms = 0) {
    const e = this.entry(key);
    e.usage = usage;
    e.seen_at = now;
    let until = 0;
    if (regain_ms > 0) until = now + regain_ms;
    if (usage >= this.stop) until = Math.max(until, now + Math.max(regain_ms, this.block_ms));
    if (until > e.blocked_until) e.blocked_until = until;
  }

  /** Read the usage headers of one answer to a call on `account`. */
  record(account, headers, now = Date.now()) {
    const acct = accountKey(account);
    const app = parseJson(header(headers, "x-app-usage"));
    if (app) this.note("app", Math.max(num(app.call_count), num(app.total_cputime), num(app.total_time)), now);

    const buc = parseJson(header(headers, "x-business-use-case-usage"));
    if (buc && typeof buc === "object") {
      for (const [id, entries] of Object.entries(buc)) {
        const list = Array.isArray(entries) ? entries : [entries];
        let usage = 0;
        let regain = 0;
        for (const u of list) {
          if (!u || typeof u !== "object") continue;
          usage = Math.max(usage, num(u.call_count), num(u.total_cputime), num(u.total_time));
          regain = Math.max(regain, num(u.estimated_time_to_regain_access) * 60 * 1000);
        }
        this.note(accountKey(id), usage, now, regain);
      }
    }

    if (acct) {
      const ad = parseJson(header(headers, "x-ad-account-usage"));
      const insights = parseJson(header(headers, "x-fb-ads-insights-throttle"));
      if (ad || insights) {
        const e = this.entry(acct);
        // The business use case header may have spoken for this account already: keep the higher.
        const base = e.seen_at === now ? e.usage : 0;
        const usage = Math.max(base, num(ad?.acc_id_util_pct), num(insights?.acc_id_util_pct));
        this.note(acct, usage, now, num(ad?.reset_time_duration) * 1000 * (usage >= this.stop ? 1 : 0));
      }
      if (insights && insights.app_id_util_pct !== undefined) {
        const e = this.entry("app");
        const base = e.seen_at === now ? e.usage : 0;
        this.note("app", Math.max(base, num(insights.app_id_util_pct)), now);
      }
    }
  }

  /** Meta refused a call for its rate: close the key it concerns for at least `block_ms`. */
  refused(account, code, now = Date.now()) {
    const key = code === 4 || !accountKey(account) ? "app" : accountKey(account);
    const e = this.entry(key);
    e.blocked_until = Math.max(e.blocked_until, now + this.block_ms);
    e.usage = Math.max(e.usage, this.stop);
    e.seen_at = now;
  }

  /** How long a call on `account` should wait now, and on which key: `{ ms, key }`. */
  waitFor(account, now = Date.now()) {
    let worst = { ms: 0, key: null };
    for (const key of this.keysFor(account)) {
      const e = this.keys.get(key);
      if (!e) continue;
      let ms = 0;
      if (e.blocked_until > now) ms = e.blocked_until - now;
      else if (now - e.seen_at < STALE_MS && e.usage >= this.slow) {
        const gap = Math.round(((Math.min(e.usage, this.stop) - this.slow) / (this.stop - this.slow)) * this.pace_ms);
        ms = Math.max(0, e.last_call + gap - now);
      }
      if (ms > worst.ms) worst = { ms, key };
    }
    return worst;
  }

  /**
   * Wait for a call on `account` to be allowed, then count it. Throws `RateLimited` instead when
   * the wait is longer than `max_wait_ms`.
   */
  async before(account, { now = () => Date.now(), sleep, max_wait_ms = MAX_WAIT_MS } = {}) {
    const t = now();
    const { ms, key } = this.waitFor(account, t);
    if (ms > max_wait_ms) throw new RateLimited(key, t + ms);
    if (ms > 0) await sleep(ms);
    for (const k of this.keysFor(account)) this.entry(k).last_call = t + ms;
  }
}

/** The limiter every call on this worker shares. */
const shared = new Limiter();

module.exports = { Limiter, RateLimited, shared, accountKey, accountOfPath, SLOW, STOP, PACE_MS, BLOCK_MS, MAX_WAIT_MS };
