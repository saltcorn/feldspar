// **The change log** (TODO-google-ads GA11.1, brought forward by GA6: uploading a picture is the
// module's first write to Google). Every write the client sends goes through `cfg.changes`
// (`gads.js` `mutate`), and this is it: a row in `ga_changes` per operation, `origin` module, written
// before the call and completed after, so a crash in the middle leaves a record of what may have
// been made.
//
// `object` names what a write is about: a resource name, or for publishing (GA11.3) the part of a
// launch it makes (`launch 4 campaign`, `launch 4 group 7`, …), which is how a publish that stopped
// learns what it made (`lastChange`). A request's operations may each have their own (`each`), as a
// launch's keywords do, each kept apart so Google's refusal of one does not hide the others.
//
// The operation is kept without credentials (the client never puts them in one) and without its
// bulk: a picture's bytes are a long string, and are kept as their length.

"use strict";

const crypto = require("node:crypto");

const iso = (ms) => new Date(ms).toISOString();

/** The longest string kept as it is in an operation. */
const KEEP_CHARS = 2000;

const notKept = (s) => `[${s.length} characters, not kept]`;

/** An operation with a picture's bytes (`data`, of any length) and other long strings replaced by their length. */
function slim(value) {
  if (typeof value === "string") return value.length > KEEP_CHARS ? notKept(value) : value;
  if (Array.isArray(value)) return value.map(slim);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, k === "data" && typeof v === "string" ? notKept(v) : slim(v)]));
  return value;
}

/** `campaignBudgets` → `CAMPAIGN_BUDGET`. */
const typeOf = (collection) =>
  String(collection)
    .replace(/s$/, "")
    .replace(/[A-Z]/g, (c) => `_${c}`)
    .toUpperCase();

/** What one operation does and to what kind of resource: `{ resource_type, operation }`. */
function describe(service, op) {
  let body = op || {};
  let type = service === "googleAds" ? null : typeOf(service);
  if (service === "googleAds") {
    const key = Object.keys(body).find((k) => k.endsWith("Operation"));
    if (key) {
      type = key.replace(/Operation$/, "").replace(/[A-Z]/g, (c) => `_${c}`).toUpperCase();
      body = body[key] || {};
    }
  }
  const operation = body.create ? "CREATE" : body.update ? "UPDATE" : body.remove ? "REMOVE" : null;
  return { resource_type: type, operation };
}

/**
 * The change log to give a connection as `cfg.changes`. `who` names the person or service the writes
 * are for (`"media service"`, or a user's email); `now` is for tests.
 */
function changeLog(db, { who = null, now = () => Date.now() } = {}) {
  return {
    async begin(change) {
      const acct = await db.ga_accounts.where({ customer_id: change.customer }).first();
      const sent = iso(now());
      // The operations of one request share it, so `lastRequest` finds them together.
      const batch = crypto.randomUUID();
      const ids = [];
      for (const [i, op] of change.operations.entries()) {
        const own = (Array.isArray(change.each) && change.each[i]) || {};
        const row = await db.ga_changes.insert({
          account: acct ? acct.id : null,
          customer_id: change.customer,
          origin: "module",
          object: own.object ?? change.object ?? null,
          ...describe(change.service, op),
          who: change.who ?? who,
          before: own.before ?? change.before ?? null,
          after: own.after ?? change.after ?? null,
          status: "sending",
          service: change.service,
          request: { operation: slim(op), partial_failure: !!change.partial_failure, batch },
          login_customer_id: change.login || null,
          changed_at: sent,
        });
        ids.push(row.id);
      }
      return ids;
    },
    async end(ids, outcome) {
      const ended_at = iso(now());
      if (!outcome.ok) {
        const status = outcome.outcome === "refused" ? "refused" : "unknown";
        for (const id of ids) await db.ga_changes.where({ id }).update({ status, answer: { error: outcome.error ?? null }, ended_at });
        return;
      }
      for (const [i, id] of ids.entries()) {
        const o = (outcome.operations || [])[i] || {};
        const answer = o.ok ? { resource_name: o.resource_name ?? null } : { errors: o.errors ?? null, error: o.error ?? null };
        const done = { status: o.ok ? "done" : "refused", answer, request_id: outcome.request_id ?? null, ended_at };
        const row = await db.ga_changes.where({ id }).first();
        if (o.ok && o.resource_name && row && !row.object) done.object = o.resource_name;
        await db.ga_changes.where({ id }).update(done);
      }
    },
  };
}

/** The newest of the module's own changes about `object`, or null. */
async function lastChange(db, object) {
  return await db.ga_changes.where({ object, origin: "module" }).orderBy("id", "desc").first();
}

const batchOf = (row) => {
  let r = row && row.request;
  if (typeof r === "string") {
    try {
      r = JSON.parse(r);
    } catch {
      r = null;
    }
  }
  return (r && r.batch) || null;
};

/**
 * The module's own changes of the last request about `object`, in the order they were sent: the
 * rows of the newest one's request.
 */
async function lastRequest(db, object) {
  const last = await lastChange(db, object);
  if (!last) return [];
  const batch = batchOf(last);
  if (!batch) return [last];
  const rows = await db.ga_changes.where({ object, origin: "module" }).orderBy("id", "desc").limit(1000).rows();
  return rows.filter((r) => batchOf(r) === batch).reverse();
}

module.exports = { changeLog, lastChange, lastRequest, slim, describe, KEEP_CHARS };
