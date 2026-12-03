// **The change log** (TODO-meta-ads MA7.1, brought forward by MA5: uploading media is the module's
// first write to Meta). Every write the Graph client sends goes through `cfg.changes` (`graph.js`
// `write`), and this is it: a row in `ma_changes` before the call, completed after it, so a crash in
// the middle leaves a record of what may have been made.
//
// The request is kept without its secrets (the client strips tokens and proofs before it gets
// here) and without its bulk: a picture's bytes are a long string, and are kept as their length.

"use strict";

const iso = (ms) => new Date(ms).toISOString();

/** The longest parameter value kept as it is. */
const KEEP_CHARS = 2000;

const slim = (params) =>
  Object.fromEntries(
    Object.entries(params || {}).map(([k, v]) => [k, typeof v === "string" && v.length > KEEP_CHARS ? `[${v.length} characters, not kept]` : v]),
  );

/** The latest change about `object` (`launch 3 campaign`, …): how a publish that stopped part way
 * learns what it may already have made. */
async function lastChange(db, object) {
  return await db.ma_changes.where({ object }).orderBy("id", "desc").first();
}

/** The object a change made or touched, from Meta's answer: its `id`, or a video's `video_id`. */
const madeId = (response) => (response && (response.id || response.video_id)) || null;

/**
 * The change log to give a connection as `cfg.changes`. `who` names the person or service the
 * writes are for (`"media service"`, or a user's email); `now` is for tests.
 */
function changeLog(db, { who = null, now = () => Date.now() } = {}) {
  return {
    async begin(change) {
      const row = await db.ma_changes.insert({
        method: change.method,
        path: change.path,
        account_meta_id: change.account ? String(change.account).replace(/^act_/, "") : null,
        object: change.object ?? null,
        who: change.who ?? who,
        request: slim(change.params),
        before: change.before ?? null,
        after: change.after ?? null,
        status: "sending",
        sent_at: iso(now()),
      });
      return row.id;
    },
    async end(id, outcome) {
      const done = { ended_at: iso(now()) };
      if (outcome.ok) {
        done.status = "done";
        done.response = outcome.response ?? null;
        done.meta_id = madeId(outcome.response);
      } else {
        done.status = outcome.outcome === "refused" ? "refused" : "unknown";
        done.error = outcome.error ?? null;
      }
      await db.ma_changes.where({ id }).update(done);
    },
  };
}

module.exports = { changeLog, lastChange, KEEP_CHARS };
