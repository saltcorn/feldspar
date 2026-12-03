// **Changes an admin asks for through an agent** (TODO-meta-ads MA10.3): pausing, resuming, a new
// budget or a new end of a campaign, ad set or ad, by Meta id.
//
// An agent's tool reads and writes the tables as the run's caller, and the tables a caller reads
// keep their secrets hidden: the tool never has a token, so it cannot call Meta itself, and a token
// never reaches an agent's context. So the tool writes what the admin asked for as a row of
// `ma_requests` (`ask`), and the service `launches`, which reads the connections' tokens, makes the
// change (`doSome`) through `running.js`, as the action of the same name would: checked against the
// client's limits, logged in `ma_changes` as the admin's (through an agent), and the answer written
// on the row, which the tool waits for (`waitFor`).
//
// A request not made within an hour of being asked (the service was stopped, Meta kept asking to
// wait) is refused rather than made late: the admin asks again if it is still wanted.

"use strict";

const running = require("./running.js");
const { adminOf } = require("./publish.js");
const { passing } = require("./launches.js");
const { REQUEST_KINDS } = require("./tables.js");

const iso = (ms) => new Date(ms).toISOString();
const ms = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.getTime() : Date.parse(v));
const has = (v) => v !== null && v !== undefined && v !== "";
const said = (e) => (e && e.message) || String(e);
const ROWS = 1000;

/** How long a request may wait to be made. */
const STALE_MS = 60 * 60 * 1000;
/** How long a request Meta asked to wait for waits, at least. */
const RETRY_MS = 60 * 1000;

/** Who the change log names for a request: the admin, through an agent. */
const whoOf = (request) => `${request.asked_by_email}, through an agent`;

/**
 * Ask for a change, as the admin `user`, from the agent run `run`: a row of `ma_requests`, which
 * the launches service makes. `change` is `{ daily_budget }` or `{ lifetime_budget }` for
 * `set_budget`, `{ end_time }` for `set_end`. Throws, saying why, for a request it can see is
 * wrong; the limits are checked when it is made.
 */
async function ask(db, user, kind, metaId, change = {}, run = null, now = Date.now()) {
  const admin = adminOf(user);
  if (!admin) throw new Error("Only an admin changes what runs at Meta, as themselves");
  if (!REQUEST_KINDS.includes(kind)) throw new Error(`Not a change: ${JSON.stringify(kind)}`);
  const meta_id = String(metaId ?? "").trim();
  if (!/^\d+$/.test(meta_id)) throw new Error(`Not a Meta id: ${JSON.stringify(metaId ?? null)}`);
  // Known now, so a wrong id is said at once rather than by the service.
  await running.findObject(db, meta_id);
  const row = { kind, meta_id, asked_by: admin.id, asked_by_email: admin.email, run: run && has(run.id) ? String(run.id) : null, asked_at: iso(now), status: "wanted" };
  if (kind === "set_budget") {
    if (has(change.daily_budget) === has(change.lifetime_budget)) throw new Error("Give a daily_budget or a lifetime_budget, in cents");
    for (const k of ["daily_budget", "lifetime_budget"]) {
      if (!has(change[k])) continue;
      const v = Number(change[k]);
      if (!Number.isInteger(v) || v <= 0) throw new Error("A budget is a whole number of cents, more than nothing");
      row[k] = v;
    }
  }
  if (kind === "set_end") {
    const end = ms(change.end_time);
    if (!Number.isFinite(end)) throw new Error(`Not a time: ${JSON.stringify(change.end_time ?? null)}`);
    row.end_time = iso(end);
  }
  return await db.ma_requests.insert(row);
}

/** What a request came to, as a tool answers it. */
function outcomeOf(request) {
  if (request.status === "done") return { request: request.id, status: "done", result: request.result };
  if (request.status === "refused") return { request: request.id, status: "refused", problem: request.problem };
  return {
    request: request.id,
    status: "wanted",
    problem: request.problem || null,
    note: "Not made yet: the launches service makes it within seconds while it runs. Ask for the request again to see how it ended.",
  };
}

/**
 * Wait for the service to make a request, up to `wait_ms`: its row as it then is. `sleep` and
 * `now` are for tests.
 */
async function waitFor(db, id, { wait_ms = 20000, step_ms = 1000, sleep = (t) => new Promise((r) => setTimeout(r, t)), now = () => Date.now() } = {}) {
  const until = now() + wait_ms;
  for (;;) {
    const row = await db.ma_requests.where({ id }).first();
    if (!row || row.status !== "wanted" || now() >= until) return row;
    await sleep(step_ms);
  }
}

/** Make one request: the running change it names, as its admin. */
async function make(db, context, request, now) {
  const who = whoOf(request);
  const { configuration, extra } = context;
  switch (request.kind) {
    case "pause":
      return await running.pause(db, configuration, request.meta_id, who, extra);
    case "resume":
      return await running.resume(db, configuration, request.meta_id, who, extra, now);
    case "set_budget":
      return await running.setBudget(db, configuration, request.meta_id, { daily_budget: request.daily_budget, lifetime_budget: request.lifetime_budget }, who, extra, now);
    case "set_end":
      return await running.setEnd(db, configuration, request.meta_id, request.end_time, who, extra, now);
    default:
      throw new Error(`Not a change: ${JSON.stringify(request.kind)}`);
  }
}

/** The launches service's part: the requests waiting, made in the order they were asked. */
async function doSome(db, context, now) {
  for (const request of await db.ma_requests.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows()) {
    if (context.stopped()) return;
    const key = `request:${request.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const refuse = async (problem) => await db.ma_requests.where({ id: request.id }).update({ status: "refused", problem, done_at: iso(now) });
    if (!has(request.asked_by) || !has(request.asked_by_email)) {
      await refuse("It does not say which admin asked");
      continue;
    }
    if (now - ms(request.asked_at) > STALE_MS) {
      await refuse("Not made within an hour of being asked: ask again if it is still wanted");
      continue;
    }
    try {
      const result = await make(db, context, request, now);
      await db.ma_requests.where({ id: request.id }).update({ status: "done", result, problem: null, done_at: iso(now) });
      context.waits.delete(key);
    } catch (e) {
      // Meta asked to wait, or gave no answer: tried again (every change here sets a value, so
      // making it twice is making it once), until the request is an hour old.
      if (passing(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ma_requests.where({ id: request.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else await refuse(said(e));
    }
  }
}

module.exports = { STALE_MS, ask, outcomeOf, waitFor, doSome, whoOf };
