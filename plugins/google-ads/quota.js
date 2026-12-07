// **Quota** (TODO-google-ads GA2.4): Google's limit on the Cloud project's operations, counted here
// so that the module slows down before Google refuses, not after.
//
// - **Operations in a sliding 24 hours**, against the access level's limit (Explorer 2,880, Basic
//   15,000, Standard none). A search request is one operation, its further pages none; each mutate
//   operation is one (a `validateOnly` one too). From `slow` (80%) of the limit calls are spaced, up
//   to `pace_ms` apart at the limit; past it, a call waits until enough of the last day's operations
//   have aged out.
// - **Google's refusals close calls.** A `QuotaError` closes the project, or one customer account when
//   Google says the limit is the account's (`rateScope` ACCOUNT), until its `retryDelay`; without
//   one, for `block_ms`, doubled with each refusal in a row (with jitter), up to `max_block_ms`.
// - **One count per worker** (`shared`), so every service sees the others' operations. The count is
//   in memory: a restarted worker starts again at nothing, which Google's own refusals then correct.
// - **A long wait is not waited.** Over `max_wait_ms` (a minute) a call throws `RateLimited` with
//   `retry_at`, so a service moves on and comes back.

"use strict";

const DAY_MS = 24 * 60 * 60 * 1000;
const SLOW = 0.8;
const PACE_MS = 10 * 1000;
const BLOCK_MS = 60 * 1000;
const MAX_BLOCK_MS = 60 * 60 * 1000;
const MAX_WAIT_MS = 60 * 1000;

/** A call not made, because Google's quota is used up or Google asked for a pause, and when to come back. */
class RateLimited extends Error {
  constructor(scope, retry_at, why) {
    const who = scope === "project" ? "the Google Cloud project" : `Google Ads account ${scope}`;
    super(`${who} ${why}; try again after ${new Date(retry_at).toISOString()}`);
    this.name = "RateLimited";
    this.rate_limited = true;
    this.scope = scope;
    this.retry_at = retry_at;
  }
}

class Quota {
  constructor(options = {}) {
    this.slow = options.slow ?? SLOW;
    this.pace_ms = options.pace_ms ?? PACE_MS;
    this.block_ms = options.block_ms ?? BLOCK_MS;
    this.max_block_ms = options.max_block_ms ?? MAX_BLOCK_MS;
    this.random = options.random ?? Math.random;
    this.reset();
  }

  /** Forget everything (tests). */
  reset() {
    /** The operations of the last day, oldest first: `{ at, n }`. */
    this.log = [];
    this.total = 0;
    this.last_call = 0;
    /** Closed scopes (`project`, or a customer id): `{ until, strikes }`. */
    this.blocks = new Map();
  }

  prune(now) {
    while (this.log.length && this.log[0].at <= now - DAY_MS) this.total -= this.log.shift().n;
  }

  /** The operations counted in the 24 hours before `now`. */
  used(now = Date.now()) {
    this.prune(now);
    return this.total;
  }

  /** When `n` more operations fit under `limit`: now, or when enough of the oldest have aged out. */
  fitsAt(n, limit, now) {
    this.prune(now);
    if (this.total + n <= limit) return now;
    if (n > limit) return Infinity;
    let over = this.total + n - limit;
    for (const entry of this.log) {
      over -= entry.n;
      if (over <= 0) return entry.at + DAY_MS;
    }
    return now;
  }

  /** How long a call of `n` operations on `customer` should wait, and why: `{ ms, scope, why }`. */
  waitFor({ customer, operations = 1, limit = Infinity }, now) {
    let worst = { ms: 0, scope: null, why: "" };
    const consider = (ms, scope, why) => {
      if (ms > worst.ms) worst = { ms, scope, why };
    };
    for (const scope of ["project", customer ? String(customer) : null]) {
      const block = scope && this.blocks.get(scope);
      if (block && block.until > now) consider(block.until - now, scope, "was refused by Google for its quota");
    }
    if (Number.isFinite(limit) && operations > 0) {
      const at = this.fitsAt(operations, limit, now);
      if (at > now) consider(at - now, "project", `has used its ${limit} operations of the last 24 hours`);
      else {
        const share = (this.total + operations) / limit;
        if (share >= this.slow) {
          const gap = Math.round(((Math.min(share, 1) - this.slow) / (1 - this.slow)) * this.pace_ms);
          consider(Math.max(0, this.last_call + gap - now), "project", "is near its daily operations");
        }
      }
    }
    return worst;
  }

  /**
   * Wait until a call of `operations` on `customer` may go, then count it. Throws `RateLimited`
   * instead when the wait would be longer than `max_wait_ms`.
   */
  async before({ customer, operations = 1, limit = Infinity, now = () => Date.now(), sleep, max_wait_ms = MAX_WAIT_MS }) {
    if (operations > limit) {
      throw new Error(`a call of ${operations} operations is more than the ${limit} a day the Google Cloud project's access level allows: split it`);
    }
    const t = now();
    const { ms, scope, why } = this.waitFor({ customer, operations, limit }, t);
    if (ms > max_wait_ms) throw new RateLimited(scope, t + ms, why);
    if (ms > 0) await sleep(ms);
    const at = t + ms;
    if (operations > 0) {
      this.log.push({ at, n: operations });
      this.total += operations;
      this.last_call = at;
    }
  }

  /**
   * Google refused a call for its quota: close `scope` (`project`, or a customer id) for Google's
   * `retry_ms`, or else a backoff that doubles with each refusal in a row. Answers the time it opens.
   */
  refused(scope, retry_ms, now = Date.now()) {
    const block = this.blocks.get(scope) || { until: 0, strikes: 0 };
    block.strikes += 1;
    let ms = retry_ms > 0 ? retry_ms : Math.min(this.block_ms * 2 ** (block.strikes - 1), this.max_block_ms);
    if (!(retry_ms > 0)) ms = Math.round(ms * (0.75 + this.random() * 0.25));
    block.until = Math.max(block.until, now + ms);
    this.blocks.set(scope, block);
    return block.until;
  }

  /** A call on `customer` went through: the refusals in a row are over. */
  answered(customer) {
    for (const scope of ["project", customer ? String(customer) : null]) {
      const block = scope && this.blocks.get(scope);
      if (block) block.strikes = 0;
    }
  }
}

/** The count every call on this worker shares. */
const shared = new Quota();

module.exports = { Quota, RateLimited, shared, DAY_MS, SLOW, PACE_MS, BLOCK_MS, MAX_BLOCK_MS, MAX_WAIT_MS };
