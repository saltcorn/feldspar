// **The change log** (TODO-google-ads GA11.1, brought forward by GA6: uploading a picture is the
// module's first write to Google). Every write the client sends goes through `cfg.changes`
// (`gads.js` `mutate`), and this is it: a row in `ga_changes` per operation, `origin` module, written
// before the call and completed after, so a crash in the middle leaves a record of what may have
// been made.
//
// The operation is kept without credentials (the client never puts them in one) and without its
// bulk: a picture's bytes are a long string, and are kept as their length.

"use strict";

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
      const ids = [];
      for (const op of change.operations) {
        const row = await db.ga_changes.insert({
          account: acct ? acct.id : null,
          customer_id: change.customer,
          origin: "module",
          object: change.object ?? null,
          ...describe(change.service, op),
          who: change.who ?? who,
          before: change.before ?? null,
          after: change.after ?? null,
          status: "sending",
          service: change.service,
          request: { operation: slim(op), partial_failure: !!change.partial_failure },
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

module.exports = { changeLog, slim, describe, KEEP_CHARS };
