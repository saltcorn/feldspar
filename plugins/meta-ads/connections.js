// **Connections, discovery and health** (TODO-meta-ads MA2.2–MA2.4).
//
// A connection is one Meta access token in `ma_connections`. When one is added (or its token
// changed, or "Look again" ticked), and once a day after that, the service `health`:
//
// 1. **checks the token** with `debug_token`: whether it is valid, whose it is (a system user or a
//    person), what it may do, and when it and its data access end;
// 2. **renews** a person's token: a short-lived one is exchanged for a long-lived one at once, and a
//    long-lived one again in its last ten days. A system user token needs neither;
// 3. **lists what it reaches** (discovery): the ad accounts, Facebook pages, Instagram accounts and
//    datasets of the token's user and of the businesses it is in (owned and client assets), as
//    rows of `ma_accounts` and `ma_assets`. New rows have no client: an admin gives each one;
// 4. writes each **problem** to the row it concerns, and raises it as an alert (`alerts.js`): a token
//    that is invalid, lacks a permission or is about to end; an account that is disabled or whose
//    payment is failing; an account or asset the connection no longer reaches. An alert ends by
//    itself when its problem goes.
//
// The token never leaves this file but in the Authorization header of a call (graph.js), and never
// appears in a row, a log line or a problem.

"use strict";

const graph = require("./graph.js");
const { settingsOf } = require("./settings.js");
const alerts = require("./alerts.js");

const DAY_MS = 86400 * 1000;
const iso = (ms) => new Date(ms).toISOString();

/** How often each connection is checked and listed again. */
const CHECK_MS = DAY_MS;

/** How often the service looks for a connection that is due. */
const INTERVAL_MS = 60 * 1000;
const SOON_MS = 2000;

/** How long a connection whose check failed (Meta unreachable, rate limited) is left alone. */
const RETRY_MS = 15 * 60 * 1000;

/** A person's token is renewed in its last days; alerts come before it ends. */
const RENEW_MS = 10 * DAY_MS;
const TOKEN_WARN_MS = 7 * DAY_MS;
const DATA_ACCESS_WARN_MS = 14 * DAY_MS;

const ROWS = 1000;
const PAGE = 100;
const MAX_PAGES = 50;

/** What the module asks Meta for (decision 3): without these, some of it cannot work. */
const SCOPES = {
  ads_management: "create, change and pause ads",
  ads_read: "read campaigns and their results",
  business_management: "list the ad accounts and pages of the businesses it is in",
  pages_show_list: "list the Facebook pages it may advertise for",
  pages_read_engagement: "read a page's posts, as boosting one needs",
};

// Meta's `account_status` and `disable_reason`, in words.
const ACCOUNT_STATUS = {
  1: "active",
  2: "disabled",
  3: "unsettled",
  7: "pending risk review",
  8: "pending settlement",
  9: "in grace period",
  100: "pending closure",
  101: "closed",
  201: "any active",
  202: "any closed",
};
const DISABLE_REASON = {
  1: "ads integrity policy",
  2: "ads intellectual property review",
  3: "payment risk",
  4: "gray account shut down",
  5: "ads AFC review",
  6: "business integrity review",
  7: "permanently closed",
  8: "unused reseller account",
  9: "unused account",
  10: "umbrella ad account",
  11: "business manager integrity policy",
  12: "misrepresented ad account",
  13: "legal entity unshared",
  14: "thread review",
  15: "compromised ad account",
};

/** What an account's status says is wrong, or null when it is active. */
function accountProblem(status_code, disable_code) {
  const code = Number(status_code);
  if (code === 1 || !Number.isFinite(code)) return null;
  const status = ACCOUNT_STATUS[code] || `status ${code}`;
  const reason = DISABLE_REASON[Number(disable_code)];
  if (code === 3 || code === 8 || code === 9) return `the account is ${status}: a payment has failed, and its ads stop unless the bill is paid`;
  return `the account is ${status}${reason ? ` (${reason})` : ""}`;
}

const ACCOUNT_FIELDS = "id,account_id,name,account_status,disable_reason,currency,timezone_name,amount_spent,spend_cap,business{id,name}";
const PAGE_FIELDS = "id,name,tasks,instagram_business_account{id,username,name}";

const str = (v) => (v === undefined || v === null ? null : String(v));
const cents = (v) => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) ? n : null;
};
const plainId = (id) => String(id).replace(/^act_/, "");
const when = (seconds) => (Number(seconds) > 0 ? iso(Number(seconds) * 1000) : null);
const day = (ms) => iso(ms).slice(0, 10);

/** Meta says the token itself is no good: nothing else can be done with it. */
const tokenRefused = (e) => +e?.code === 190 || +e?.code === 102;

/** A failure that passes: Meta unreachable, busy or asking to wait. Tried again later. */
const passing = (e) => !!(e?.rate || e?.rate_limited || e?.transient || e?.unanswered);

//
// The token (MA2.4)
//

/** The connection's kind, from `debug_token`'s `type`. */
function kindOf(type) {
  if (type === "SYSTEM_USER") return "system user";
  if (type === "USER") return "user";
  return type ? String(type).toLowerCase() : null;
}

/**
 * Check a token: `{ fields, problems, valid }`. `fields` go on the connection's row; `problems`
 * are `{ kind, message }`, each an alert.
 */
async function checkToken(cfg, now = Date.now()) {
  const data = await graph.debugToken(cfg);
  const scopes = Array.isArray(data?.scopes) ? data.scopes.map(String) : [];
  const fields = {
    kind: kindOf(data?.type),
    meta_user_id: str(data?.user_id),
    scopes,
    expires_at: when(data?.expires_at),
    data_access_expires_at: when(data?.data_access_expires_at),
    checked_at: iso(now),
  };
  const problems = [];
  if (data?.is_valid === false) {
    const said = data?.error?.message ? `: ${graph.scrub(data.error.message, cfg)}` : "";
    problems.push({ kind: "token_invalid", message: `Meta no longer accepts the token${said}. Make a new one and paste it in` });
    return { fields, problems, valid: false };
  }
  if (cfg.app_id && data?.app_id && String(data.app_id) !== String(cfg.app_id)) {
    problems.push({ kind: "token_invalid", message: `the token is for another Meta app (${data.app_id}), not the one in the module's settings (${cfg.app_id})` });
    return { fields, problems, valid: false };
  }
  if (data?.type && !["USER", "SYSTEM_USER"].includes(data.type)) {
    problems.push({ kind: "token_invalid", message: `a ${String(data.type).toLowerCase()} token cannot run ads: use a system user token of the agency's business` });
    return { fields, problems, valid: false };
  }
  // ads_management covers reading ads, so a token with it does not need ads_read as well.
  const missing = Object.keys(SCOPES).filter((s) => !scopes.includes(s) && !(s === "ads_read" && scopes.includes("ads_management")));
  if (missing.length) {
    const lacks = missing.map((s) => `${s} (to ${SCOPES[s]})`).join(", ");
    const readOnly = missing.includes("ads_management") && !missing.includes("ads_read") ? ": it can read ads but not create or change them" : "";
    problems.push({ kind: "token_scopes", message: `the token lacks ${lacks}${readOnly}` });
  }
  const ends = Number(data?.expires_at) * 1000;
  if (ends > 0 && ends - now < TOKEN_WARN_MS) {
    problems.push({ kind: "token_ending", message: ends <= now ? "the token has ended" : `the token ends on ${day(ends)}` });
  }
  const access = Number(data?.data_access_expires_at) * 1000;
  if (access > 0 && access - now < DATA_ACCESS_WARN_MS) {
    problems.push({
      kind: "data_access_ending",
      message: `${access <= now ? "the token's data access has ended" : `the token's data access ends on ${day(access)}`}: whoever made the token must sign in to the agency's app again`,
    });
  }
  return { fields, problems, valid: !(ends > 0 && ends <= now) && !(access > 0 && access <= now) };
}

/**
 * A person's token is exchanged for a long-lived one when it is short-lived or in its last days:
 * `{ token, expires_at }`, or null when there was nothing to do. A system user token needs
 * neither. Meta may answer with a token that ends no later; that is for the alert to say.
 */
async function renewToken(cfg, fields, now = Date.now()) {
  if (fields.kind !== "user" || !fields.expires_at) return null;
  const ends = Date.parse(fields.expires_at);
  if (ends - now > RENEW_MS) return null;
  const answer = await graph.exchangeLongLivedToken(cfg);
  if (!answer?.access_token) return null;
  const expires_at = Number(answer.expires_in) > 0 ? iso(now + Number(answer.expires_in) * 1000) : null;
  if (expires_at && Date.parse(expires_at) <= ends) return null;
  return { token: answer.access_token, expires_at };
}

//
// Discovery (MA2.2)
//

/**
 * What a token reaches: `{ user, accounts, assets, notes, complete }`. `accounts` and `assets` are
 * maps by id; `notes` the lists Meta would not give (a missing permission); `complete` says for
 * each of `accounts`, `page`, `instagram` and `dataset` whether every list of it was read, since
 * only then is something missing from it really gone.
 */
async function discover(cfg) {
  const accounts = new Map();
  const assets = new Map();
  const notes = [];
  const complete = { accounts: true, page: true, instagram: true, dataset: true };
  const list = async (path, fields, affects) => {
    try {
      return await graph.getAllPages(path, { fields, limit: PAGE }, cfg, { max_pages: MAX_PAGES });
    } catch (e) {
      if (tokenRefused(e) || passing(e)) throw e;
      notes.push(`could not list ${path.replace(/^\/\d+\//, "the business's ")}: ${e.message}`);
      for (const kind of affects) complete[kind] = false;
      return [];
    }
  };
  const addAccount = (a, business) => {
    const id = plainId(a.account_id || a.id);
    const b = a.business || business || null;
    const had = accounts.get(id);
    accounts.set(id, { ...a, meta_id: id, business_id: str(b?.id) ?? had?.business_id ?? null, business_name: str(b?.name) ?? had?.business_name ?? null });
  };
  const addAsset = (kind, id, row) => {
    const key = `${kind}:${id}`;
    const had = assets.get(key);
    assets.set(key, { ...had, ...row, kind, meta_id: String(id), reads_posts: had?.reads_posts || row.reads_posts || false });
  };
  const addPage = (p, business, direct) => {
    addAsset("page", p.id, { name: str(p.name), business_id: str(business?.id), business_name: str(business?.name), reads_posts: direct });
    const ig = p.instagram_business_account;
    if (ig?.id) addAsset("instagram", ig.id, { name: str(ig.username || ig.name), page_id: String(p.id), business_id: str(business?.id), business_name: str(business?.name) });
  };

  const user = await graph.getMe({ fields: "id,name" }, cfg);
  for (const a of await list("/me/adaccounts", ACCOUNT_FIELDS, ["accounts"])) addAccount(a);
  // The pages the token's user may act for: a page token can be had for each, which reading
  // posts needs, with pages_read_engagement.
  const canRead = (cfg.scopes || []).includes("pages_read_engagement");
  for (const p of await list("/me/accounts", PAGE_FIELDS, ["page", "instagram"])) addPage(p, null, canRead);
  for (const b of await list("/me/businesses", "id,name", ["accounts", "page", "instagram"])) {
    const business = { id: b.id, name: b.name };
    for (const edge of ["owned_ad_accounts", "client_ad_accounts"]) {
      for (const a of await list(`/${b.id}/${edge}`, ACCOUNT_FIELDS, ["accounts"])) addAccount(a, business);
    }
    for (const edge of ["owned_pages", "client_pages"]) {
      for (const p of await list(`/${b.id}/${edge}`, PAGE_FIELDS, ["page", "instagram"])) addPage(p, business, false);
    }
  }
  // Per ad account, the datasets an ad set of it may optimise for, and its Instagram accounts:
  // in batches, one account's refusal kept apart from the others'. Without every ad account,
  // they are not all listed either.
  if (!complete.accounts) complete.dataset = complete.instagram = false;
  const ids = [...accounts.keys()];
  const answers = await graph.batch(
    ids.flatMap((id) => [
      { path: `/act_${id}/adspixels`, query: { fields: "id,name", limit: PAGE } },
      { path: `/act_${id}/instagram_accounts`, query: { fields: "id,username", limit: PAGE } },
    ]),
    cfg,
  );
  ids.forEach((id, i) => {
    const account = accounts.get(id);
    const b = { id: account.business_id, name: account.business_name };
    for (const [answer, kind] of [[answers[2 * i], "dataset"], [answers[2 * i + 1], "instagram"]]) {
      if (!answer.ok) {
        if (tokenRefused(answer.error) || passing(answer.error)) throw answer.error;
        notes.push(`could not list the ${kind === "dataset" ? "datasets" : "Instagram accounts"} of ad account ${id}: ${answer.error.message}`);
        complete[kind] = false;
        continue;
      }
      for (const x of answer.body?.data || []) addAsset(kind, x.id, { name: str(x.name || x.username), business_id: str(b.id), business_name: str(b.name) });
    }
  });
  return { user, accounts, assets, notes, complete };
}

/** A found ad account as the columns of its row. */
const accountColumns = (a) => ({
  name: str(a.name),
  currency: str(a.currency),
  timezone: str(a.timezone_name),
  status: ACCOUNT_STATUS[Number(a.account_status)] || str(a.account_status),
  status_code: Number.isFinite(Number(a.account_status)) ? Number(a.account_status) : null,
  disable_reason: DISABLE_REASON[Number(a.disable_reason)] || null,
  // "0" is no cap.
  spend_cap: cents(a.spend_cap) || null,
  amount_spent: cents(a.amount_spent),
  business_id: a.business_id,
  business_name: a.business_name,
});

/**
 * Write what discovery found: new rows without a client, known ones brought up to date (their
 * client never touched), and those the connection reached before and no longer does marked so,
 * with an alert. A row another connection still reaches keeps that connection.
 */
async function applyDiscovery(db, conn, found, now = Date.now()) {
  const seen_at = iso(now);
  const counts = { accounts: 0, assets: 0, new: 0, gone: 0 };
  const owns = (row) => row.connection === conn.id || row.connection === null || row.reachable === false;

  for (const [id, a] of found.accounts) {
    const columns = accountColumns(a);
    const problem = accountProblem(a.account_status, a.disable_reason);
    const row = await db.ma_accounts.where({ meta_id: id }).first();
    counts.accounts += 1;
    let saved;
    if (!row) {
      saved = await db.ma_accounts.insert({ meta_id: id, ...columns, connection: conn.id, reachable: true, problem, seen_at });
      counts.new += 1;
    } else if (owns(row)) {
      await db.ma_accounts.where({ id: row.id }).update({ ...columns, connection: conn.id, reachable: true, problem, seen_at });
      saved = { ...row, ...columns };
    } else {
      continue;
    }
    await alerts.keep(db, problem, { kind: "account_status", object: `act_${id}`, client: saved.client, account: saved.id, connection: conn.id }, now);
    await alerts.resolve(db, "unreachable", `act_${id}`, now);
  }

  for (const a of found.assets.values()) {
    const { kind, meta_id } = a;
    const columns = { name: a.name ?? null, reads_posts: kind === "page" ? !!a.reads_posts : null, page_id: a.page_id ?? null, business_id: a.business_id ?? null, business_name: a.business_name ?? null };
    const row = await db.ma_assets.where({ kind, meta_id }).first();
    counts.assets += 1;
    if (!row) {
      await db.ma_assets.insert({ kind, meta_id, ...columns, connection: conn.id, reachable: true, problem: null, seen_at });
      counts.new += 1;
    } else if (owns(row)) {
      await db.ma_assets.where({ id: row.id }).update({ ...columns, connection: conn.id, reachable: true, problem: null, seen_at });
      await alerts.resolve(db, "unreachable", `${kind}:${meta_id}`, now);
    }
  }

  // What this connection reached before and no longer does: only where every list was read.
  const problem = `the connection ${conn.name} no longer reaches it: was its access removed in Business settings?`;
  if (found.complete.accounts) {
    for (const row of await db.ma_accounts.where({ connection: conn.id, reachable: true }).limit(ROWS).rows()) {
      if (found.accounts.has(row.meta_id)) continue;
      await db.ma_accounts.where({ id: row.id }).update({ reachable: false, problem });
      await alerts.raise(db, { kind: "unreachable", object: `act_${row.meta_id}`, message: `Ad account ${row.name || row.meta_id}: ${problem}`, client: row.client, account: row.id, connection: conn.id }, now);
      counts.gone += 1;
    }
  }
  for (const row of await db.ma_assets.where({ connection: conn.id, reachable: true }).limit(ROWS).rows()) {
    if (!found.complete[row.kind] || found.assets.has(`${row.kind}:${row.meta_id}`)) continue;
    await db.ma_assets.where({ id: row.id }).update({ reachable: false, problem });
    await alerts.raise(db, { kind: "unreachable", object: `${row.kind}:${row.meta_id}`, message: `The ${row.kind} ${row.name || row.meta_id}: ${problem}`, client: row.client, connection: conn.id }, now);
    counts.gone += 1;
  }
  return counts;
}

//
// The health check of one connection (MA2.3)
//

const TOKEN_ALERTS = ["token_invalid", "token_scopes", "token_ending", "data_access_ending", "lists_refused"];

/**
 * Check one connection now: its token, its renewal, and what it reaches. Writes the outcome to its
 * row and raises (or ends) its alerts. Meta being unreachable or rate limited is thrown, for the
 * service to try again later; everything Meta says about the token is written down instead.
 */
async function checkConnection(db, conn, settings, now = Date.now(), extra = {}) {
  const object = conn.name;
  const raiseAll = async (problems) => {
    for (const kind of TOKEN_ALERTS) {
      const p = problems.find((x) => x.kind === kind);
      await alerts.keep(db, p && `Connection ${conn.name}: ${p.message}`, { kind, object, connection: conn.id }, now);
    }
  };
  if (!conn.token) {
    await db.ma_connections.where({ id: conn.id }).update({ problem: "no access token: paste one in", checked_at: iso(now), discover: false });
    return { ok: false };
  }
  let cfg = graph.connection(settings, conn.token, extra);
  let checked;
  try {
    checked = await checkToken(cfg, now);
  } catch (e) {
    if (passing(e) || !(e instanceof graph.MetaError || /needs the app id/.test(e.message))) throw e;
    checked = { fields: { checked_at: iso(now) }, problems: [{ kind: "token_invalid", message: e.message }], valid: false };
  }
  const update = { ...checked.fields, discover: false };

  if (checked.valid) {
    try {
      const renewed = await renewToken(cfg, checked.fields, now);
      if (renewed) {
        update.token = renewed.token;
        update.expires_at = renewed.expires_at;
        cfg = graph.connection(settings, renewed.token, extra);
        checked = await checkToken(cfg, now);
        Object.assign(update, checked.fields);
      }
    } catch (e) {
      if (passing(e)) throw e;
      checked.problems.push({ kind: "token_ending", message: `Meta would not renew the token (${e.message}); make a new one, or better, use a system user token` });
    }
  }

  let counts = null;
  if (checked.valid) {
    try {
      const found = await discover({ ...cfg, scopes: checked.fields.scopes });
      update.meta_user_name = str(found.user?.name);
      update.meta_user_id = str(found.user?.id) ?? update.meta_user_id;
      update.discovered_at = iso(now);
      counts = await applyDiscovery(db, conn, found, now);
      if (found.notes.length) checked.problems.push({ kind: "lists_refused", message: found.notes.join("; ") });
    } catch (e) {
      if (!tokenRefused(e)) throw e;
      checked.problems.push({ kind: "token_invalid", message: `Meta refused the token: ${e.message}` });
    }
  }
  update.problem = checked.problems.map((p) => p.message).join("; ") || null;
  await db.ma_connections.where({ id: conn.id }).update(update);
  await raiseAll(checked.problems);
  return { ok: checked.valid, counts, problems: checked.problems };
}

//
// The service
//

/** The connections due a check now. `seen` remembers what the service knows of each. */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  for (const conn of await db.ma_connections.where({ enabled: true }).limit(ROWS).rows()) {
    // A connection first seen now (the service has just started) is due only by its row: a token
    // changed while the service was stopped is checked at the next daily check.
    const seen = context.seen.get(conn.id) || { token: conn.token };
    context.seen.set(conn.id, seen);
    const changed = seen.token !== conn.token;
    const last = conn.checked_at ? Date.parse(conn.checked_at) : 0;
    const due = changed || conn.discover === true || now - last >= CHECK_MS;
    if (!due || (!changed && seen.notBefore > now)) continue;
    seen.token = conn.token;
    try {
      const out = await checkConnection(db, conn, settings, now, context.extra);
      seen.notBefore = 0;
      if (out.counts) context.log(`meta-ads: ${conn.name}: ${out.counts.accounts} ad accounts, ${out.counts.assets} pages, Instagram accounts and datasets (${out.counts.new} new, ${out.counts.gone} gone)`);
    } catch (e) {
      // Meta could not be reached, or asked to wait: tried again later, and said once.
      seen.notBefore = Math.max(now + RETRY_MS, Number(e && e.retry_at) || 0);
      const problem = `could not check it: ${(e && e.message) || e}`;
      if (problem !== conn.problem) {
        context.log.error(`meta-ads: ${conn.name}: ${problem}`);
        await db.ma_connections.where({ id: conn.id }).update({ problem });
      }
    }
  }
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`). */
async function start(ctx, extra) {
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = { configuration: ctx.configuration, log: ctx.log, extra: extra || {}, seen: new Map() };
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    try {
      await sweep(ctx.db, context);
    } catch (e) {
      ctx.log.error(`meta-ads: ${(e && e.message) || e}`);
    }
    running = false;
    schedule(again ? SOON_MS : INTERVAL_MS);
  }
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("ma_connections", (change) => {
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

module.exports = {
  ACCOUNT_STATUS,
  DISABLE_REASON,
  SCOPES,
  accountProblem,
  applyDiscovery,
  checkConnection,
  checkToken,
  discover,
  renewToken,
  start,
  sweep,
};
