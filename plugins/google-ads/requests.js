// **Changes an admin asks for through an agent** (TODO-google-ads GA15.3), as Meta ads' MA10.3:
// pausing and resuming a campaign, ad group, ad or keyword, a campaign's budget or end, and a
// negative keyword added (a search term's words too) or removed.
//
// An agent's tool reads and writes the tables as the run's caller, and the tables a caller reads keep
// their secrets hidden: the tool never has the credentials, so it cannot call Google itself, and a
// key never reaches an agent's context. So the tool writes what the admin asked for as a row of
// `ga_requests` (`ask`), and the service `launches`, which reads the connections' credentials, makes
// the change (`doSome`) through `running.js`, as the action of the same name would: checked against
// the client's limits, logged in `ga_changes` as the admin's (through an agent), and the answer
// written on the row, which the tool waits for (`waitFor`).
//
// A request not made within an hour of being asked (the service was stopped, Google kept asking to
// wait) is refused rather than made late: the admin asks again if it is still wanted.
//
// The agency's screen (GA16.1) asks the same way, for the same reason (a route reads the tables as
// the admin, without the credentials): a search term added as a keyword (`add_keyword`, which no
// agent tool asks for) or as a negative. Its requests are `via` screen, and the change log names
// the admin alone.

"use strict";

const running = require("./running.js");
const { ADMIN_ROLE } = require("./publish.js");
const { passing, validDay, MATCH_TYPES } = require("./launches.js");
const { REQUEST_KINDS, REQUEST_VIA } = require("./tables.js");

const iso = (ms) => new Date(ms).toISOString();
const ms = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.getTime() : Date.parse(v));
const has = (v) => v !== null && v !== undefined && v !== "";
const said = (e) => (e && e.message) || String(e);
const ROWS = 1000;

/** How long a request may wait to be made. */
const STALE_MS = 60 * 60 * 1000;
/** How long a request Google asked to wait for waits, at least. */
const RETRY_MS = 60 * 1000;

/** The admin a user is, `{ id, email }`, or null: an administrator, signed in as themselves. */
function adminOf(user) {
  if (!user || typeof user !== "object" || !has(user.id)) return null;
  if (Number(user.role_id ?? user.role) !== ADMIN_ROLE) return null;
  return { id: user.id, email: user.email ? String(user.email) : String(user.id) };
}

/** Who the change log names for a request: the admin, through an agent, or on the screen. */
const whoOf = (request) => (request.via === "screen" ? String(request.asked_by_email) : `${request.asked_by_email}, through an agent`);

/** The kinds that add something at Google: made again only when Google said nothing was done. */
const ADDS = { add_negative: "negative", add_keyword: "keyword" };

/**
 * Ask for a change, as the admin `user`, from the agent run `run` (or `via` the screen): a row of
 * `ga_requests`, which the launches service makes. `args` has the resource name and the change's own
 * values: `amount_micros` for `set_budget`, `end_date` for `set_end`, `text` and `match_type` (or
 * `search_term`, and `level` for a negative) for `add_negative` and `add_keyword`. Throws, saying
 * why, for a request it can see is wrong; the limits are checked when it is made.
 */
async function ask(db, user, kind, args = {}, run = null, now = Date.now(), via = "agent") {
  const admin = adminOf(user);
  if (!admin) throw new Error("Only an admin, at the admin console, changes what runs at Google, as themselves");
  if (!REQUEST_KINDS.includes(kind)) throw new Error(`Not a change: ${JSON.stringify(kind)}`);
  if (!REQUEST_VIA.includes(via)) throw new Error(`Not a way of asking: ${JSON.stringify(via)}`);
  const row = { kind, asked_by: admin.id, asked_by_email: admin.email, run: run && has(run.id) ? String(run.id) : null, via, asked_at: iso(now), status: "wanted" };
  if (ADDS[kind] && has(args.search_term)) {
    // The search term's words, to its ad group or its campaign: known now, so the request says what it adds.
    const term = await db.ga_search_terms.where({ id: Number(args.search_term) }).first();
    if (!term) throw new Error(`There is no search term ${args.search_term}`);
    // A keyword goes to the ad group the search was for; only a negative may be the campaign's.
    const level = kind === "add_negative" && args.level === "campaign" ? "campaign" : "ad_group";
    const parent = level === "campaign" ? await db.ga_campaigns.where({ id: term.campaign ?? -1 }).first() : await db.ga_ad_groups.where({ id: term.ad_group ?? -1 }).first();
    if (!parent) throw new Error(`The mirror does not have the search term's ${level === "campaign" ? "campaign" : "ad group"} yet`);
    Object.assign(row, { resource_name: parent.resource_name, text: term.search_term, search_term: term.id, level });
  } else {
    row.resource_name = String(args.resource_name ?? "").trim();
    if (!row.resource_name) throw new Error("Give the resource name of what to change");
  }
  // Known now, so a wrong resource name is said at once rather than by the service.
  const o = await running.findObject(db, row.resource_name);
  if (kind === "set_budget") {
    const v = Number(args.amount_micros);
    if (!Number.isInteger(v) || v <= 0) throw new Error("A budget is a whole number of micros, more than nothing");
    row.amount_micros = v;
  }
  if (kind === "set_end") {
    if (!validDay(String(args.end_date ?? ""))) throw new Error(`The end is a day, YYYY-MM-DD, not ${JSON.stringify(args.end_date ?? null)}`);
    row.end_date = String(args.end_date);
  }
  if (kind === "add_negative") {
    if (!["adGroups", "campaigns"].includes(o.collection)) throw new Error("A negative keyword goes to an ad group or a campaign: give its resource name");
  }
  if (kind === "add_keyword" && o.collection !== "adGroups") throw new Error("A keyword goes to an ad group: give its resource name, or a search term");
  if (ADDS[kind]) {
    if (!has(row.text)) row.text = String(args.text ?? "").trim();
    if (!row.text) throw new Error(`Give the ${ADDS[kind] === "negative" ? "negative keyword" : "keyword"}'s words, or a search term`);
    row.match_type = String(args.match_type || (kind === "add_negative" ? "EXACT" : "PHRASE")).toUpperCase();
    if (!MATCH_TYPES.includes(row.match_type)) throw new Error(`The match type is EXACT, PHRASE or BROAD, not ${JSON.stringify(args.match_type)}`);
  }
  if (kind === "remove_negative") {
    const negative = o.mirrorTable === "ga_negatives" || o.mirror?.negative === true || o.row?.negative === true;
    if (!["adGroupCriteria", "campaignCriteria"].includes(o.collection) || !negative) throw new Error(`${row.resource_name} is not a negative keyword: an agent removes only negatives`);
  }
  return await db.ga_requests.insert(row);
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

/** Wait for the service to make a request, up to `wait_ms`: its row as it then is. `sleep` and `now` are for tests. */
async function waitFor(db, id, { wait_ms = 20000, step_ms = 1000, sleep = (t) => new Promise((r) => setTimeout(r, t)), now = () => Date.now() } = {}) {
  const until = now() + wait_ms;
  for (;;) {
    const row = await db.ga_requests.where({ id }).first();
    if (!row || row.status !== "wanted" || now() >= until) return row;
    await sleep(step_ms);
  }
}

/** Make one request: the running change it names, as its admin. */
async function make(db, context, request, now) {
  const who = whoOf(request);
  const { configuration, extra } = context;
  const rn = request.resource_name;
  switch (request.kind) {
    case "pause":
      return await running.pause(db, configuration, rn, who, extra);
    case "resume":
      return await running.resume(db, configuration, rn, who, extra, now);
    case "set_budget":
      return await running.setBudget(db, configuration, rn, request.amount_micros, who, extra, now);
    case "set_end":
      return await running.setEnd(db, configuration, rn, request.end_date, who, extra, now);
    case "add_negative":
      return await running.addKeyword(db, configuration, { parent: rn, text: request.text, match_type: request.match_type, negative: true }, who, extra, now);
    case "remove_negative":
      return await running.removeKeyword(db, configuration, rn, who, extra, now);
    case "add_keyword":
      return await running.addKeyword(db, configuration, { parent: rn, text: request.text, match_type: request.match_type, negative: false }, who, extra, now);
    default:
      throw new Error(`Not a change: ${JSON.stringify(request.kind)}`);
  }
}

/** The launches service's part: the requests waiting, made in the order they were asked. */
async function doSome(db, context, now) {
  for (const request of await db.ga_requests.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows()) {
    if (context.stopped()) return;
    const key = `request:${request.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const refuse = async (problem) => await db.ga_requests.where({ id: request.id }).update({ status: "refused", problem, done_at: iso(now) });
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
      await db.ga_requests.where({ id: request.id }).update({ status: "done", result, problem: null, done_at: iso(now) });
      context.waits.delete(key);
    } catch (e) {
      // Google asked to wait, or gave no answer to a change that sets a value (making it twice is
      // making it once): tried again until the request is an hour old. A keyword or negative is
      // added again only when Google said nothing was done: without an answer it may have been made.
      const adds = !!ADDS[request.kind];
      const again = adds ? !!(e && (e.nothing_done || e.rate_limited || e.waiting)) : passing(e);
      if (again) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ga_requests.where({ id: request.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else if (adds && passing(e)) {
        await refuse(`Google gave no clear answer, so the ${ADDS[request.kind]} may have been added: look at the mirror before asking again. ${said(e)}`);
      } else await refuse(said(e));
    }
  }
}

module.exports = { STALE_MS, adminOf, ask, outcomeOf, waitFor, doSome, whoOf };
