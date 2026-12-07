// **Connections, discovery and health** (TODO-google-ads GA3.2, GA3.3).
//
// A connection is one set of Google credentials in `ga_connections`: a service account's JSON key,
// or a person's refresh token. When one is added (or its credentials changed, or *Look again*
// ticked), and once a day after that, the service `health`:
//
// 1. **signs in** afresh, so a key deleted, a service account removed from the Cloud project or a
//    refresh token revoked is seen the day it happens, and checks that the sign-in allows Google
//    Ads (the `adwords` scope);
// 2. **lists what it reaches** (discovery): the accounts the credentials reach directly
//    (`listAccessibleCustomers`), and under each manager account its `customer_client` hierarchy,
//    a level at a time, every manager under it walked too. Each account is a row of `ga_accounts`;
//    a new one has no client, and an admin gives each client account one. Calls to an account
//    under a manager go through the top manager that reached it (`login_customer_id`);
// 3. **reads each client account with a client**: its status, auto-tagging, tracking template and
//    final URL suffix (`customer`) and its billing (`billing_setup`). Two operations an account a
//    day; an account without a client costs nothing past the listing;
// 4. writes each **problem** to the row it concerns and raises it as an alert (`alerts.js`):
//    credentials Google refuses, an access level that does not reach production accounts, reaching
//    no account or not the settings' manager; an account suspended, cancelled or closed, without
//    billing, a manager given a client, an account that could not be read, an account no longer
//    reached. Account alerts are raised for accounts with a client only (the rest are on their rows),
//    and every alert ends by itself when its problem goes.
//
// The credentials never leave this file but to `gads.js`, and never appear in a row, a log line or a
// problem (`gads.js` scrubs Google's messages of them).

"use strict";

const crypto = require("node:crypto");
const gads = require("./gads.js");
const gaql = require("./gaql.js");
const { settingsOf } = require("./settings.js");
const alerts = require("./alerts.js");

const DAY_MS = 86400 * 1000;
const iso = (ms) => new Date(ms).toISOString();

/** How often each connection is checked and listed again. */
const CHECK_MS = DAY_MS;

/** How often the service looks for a connection that is due. */
const INTERVAL_MS = 60 * 1000;
const SOON_MS = 2000;

/** How long a connection whose check failed (Google unreachable, quota) is left alone. */
const RETRY_MS = 15 * 60 * 1000;

const ROWS = 1000;

/** How deep manager accounts under manager accounts are walked. Google allows a few levels. */
const MAX_DEPTH = 6;

/** A customer id as people write it: 123-456-7890. */
const dashed = (id) => (/^\d{10}$/.test(String(id)) ? `${id.slice(0, 3)}-${id.slice(3, 6)}-${id.slice(6)}` : String(id));

const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));
const sha256 = (value) => crypto.createHash("sha256").update(String(value ?? ""), "utf8").digest("hex");

/** A failure that passes: Google unreachable, busy, or its quota. Tried again later. */
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered));

/** The connection's alerts, and the accounts'. */
const CONNECTION_ALERTS = ["credentials", "access_level", "reach", "manager", "lists_refused"];
const ACCOUNT_ALERTS = ["account_status", "billing", "manager_client", "account_read"];

/** What an account's status says is wrong, or null. */
const STATUS_PROBLEMS = {
  SUSPENDED: "is suspended by Google, and its ads do not run: Google Ads says why, and how to appeal",
  CANCELED: "is cancelled, and its ads do not run: it can be reactivated in Google Ads",
  CLOSED: "is closed, and its ads do not run",
  NOT_ENABLED: "is not enabled: its sign-up in Google Ads was not finished, or it was cancelled",
};

const BILLING_PROBLEMS = {
  none: "has no billing set up: its ads cannot run until a payment method is added in Google Ads (Billing)",
  pending: "has a billing set-up waiting for Google's approval: its ads do not run until then",
};

//
// Discovery (GA3.2)
//

const CLIENT_FIELDS = gaql.fieldsOf("customer_client");
const HIERARCHY = gaql.query({ select: CLIENT_FIELDS, from: "customer_client", where: ["customer_client.level <= 1"] });

/** One `customer_client` row as an account found. */
const foundOf = (c, more) => ({
  customer_id: String(c.id),
  name: str(c.descriptive_name),
  currency: str(c.currency_code),
  time_zone: str(c.time_zone),
  status: str(c.status),
  is_manager: c.manager === true,
  hidden: c.hidden === true,
  test_account: c.test_account === true,
  problem: null,
  ...more,
});

/** Google says an account itself is not open (suspended, cancelled, never finished). */
const notEnabled = (e) => e instanceof gads.GoogleAdsError && e.codes.includes("authorizationError.CUSTOMER_NOT_ENABLED");

/**
 * What a connection reaches: `{ direct, accounts, notes, complete }`. `direct` is the customer ids
 * the credentials reach themselves; `accounts` a map by customer id of each account found (its row's
 * columns); `notes` what could not be listed; `complete` whether every list was read, since only
 * then is an account missing from it really gone. Google unreachable, its quota, or a refusal of the
 * whole connection (its access level, its credentials) is thrown.
 */
async function discover(cfg) {
  const direct = await gads.accessibleCustomers(cfg);
  const accounts = new Map();
  const notes = [];
  let complete = true;
  const put = (found) => {
    const had = accounts.get(found.customer_id);
    if (!had) accounts.set(found.customer_id, found);
    // An account reached directly is called directly, however else it is reached; what the other
    // way said of it (its manager, the name an account that is not open no longer gives) is kept.
    else if (found.login_customer_id === null && had.login_customer_id !== null) {
      accounts.set(found.customer_id, { ...found, name: found.name ?? had.name, manager_customer_id: found.manager_customer_id ?? had.manager_customer_id });
    }
  };

  // `id` is reached through `login` (null: directly), and is linked under `parent`.
  const walk = async (id, login, parent, depth, seen) => {
    let rows;
    try {
      rows = await gads.searchStream(id, HIERARCHY, cfg, { login });
    } catch (e) {
      if (passing(e) || (e instanceof gads.GoogleAdsError && e.access)) throw e;
      if (notEnabled(e)) {
        // It cannot be read, but it is there: an account Google has not opened, or closed.
        put(foundOf({ id, status: "NOT_ENABLED" }, { login_customer_id: login, manager_customer_id: parent }));
        return;
      }
      notes.push(`could not list account ${dashed(id)}: ${e.message}`);
      complete = false;
      return;
    }
    for (const row of rows) {
      const c = row.customer_client || {};
      // The account itself is level 0 of its own hierarchy.
      if (String(c.id) === id || c.level === 0) {
        put(foundOf(c, { login_customer_id: login, manager_customer_id: parent }));
        continue;
      }
      const child = String(c.id);
      const childLogin = login || id;
      if (c.manager === true && c.status === "ENABLED") {
        if (seen.has(child)) continue;
        if (depth >= MAX_DEPTH) {
          notes.push(`manager account ${dashed(child)} is more than ${MAX_DEPTH} levels down: its accounts were not listed`);
          complete = false;
          put(foundOf(c, { login_customer_id: childLogin, manager_customer_id: id }));
          continue;
        }
        await walk(child, childLogin, id, depth + 1, new Set([...seen, child]));
        // Its own row (level 0 of its walk) may have failed to come: keep what this one says.
        if (!accounts.has(child)) put(foundOf(c, { login_customer_id: childLogin, manager_customer_id: id }));
      } else {
        put(foundOf(c, { login_customer_id: childLogin, manager_customer_id: id }));
      }
    }
  };

  for (const id of direct) await walk(id, null, null, 0, new Set([id]));
  return { direct, accounts, notes, complete };
}

/**
 * Write what discovery found: new rows without a client, known ones brought up to date (their
 * client never touched), and those the connection reached before and no longer does marked so. A
 * row another connection still reaches keeps that connection.
 */
async function applyDiscovery(db, conn, found, now = Date.now()) {
  const seen_at = iso(now);
  const counts = { accounts: 0, new: 0, gone: 0 };
  const owns = (row) => row.connection === conn.id || row.connection === null || row.reachable === false;

  for (const [customer_id, a] of found.accounts) {
    const columns = {
      name: a.name,
      currency: a.currency,
      time_zone: a.time_zone,
      status: a.status,
      is_manager: a.is_manager,
      hidden: a.hidden,
      test_account: a.test_account,
      login_customer_id: a.login_customer_id,
      manager_customer_id: a.manager_customer_id,
    };
    const row = await db.ga_accounts.where({ customer_id }).first();
    counts.accounts += 1;
    if (!row) {
      await db.ga_accounts.insert({ customer_id, ...columns, connection: conn.id, reachable: true, seen_at });
      counts.new += 1;
    } else if (owns(row)) {
      // A name Google no longer gives (an account that is not open) keeps the one it had.
      if (columns.name === null) delete columns.name;
      await db.ga_accounts.where({ id: row.id }).update({ ...columns, connection: conn.id, reachable: true, seen_at });
    }
  }

  // What this connection reached before and no longer does: only when every list was read.
  if (found.complete) {
    for (const row of await db.ga_accounts.where({ connection: conn.id, reachable: true }).limit(ROWS).rows()) {
      if (found.accounts.has(row.customer_id)) continue;
      await db.ga_accounts.where({ id: row.id }).update({ reachable: false });
      counts.gone += 1;
    }
  }
  return counts;
}

//
// Reading an account with a client (GA3.3)
//

/** An account's billing from its billing set-ups: one of `BILLING`. */
function billingOf(setups, now = Date.now()) {
  // Google writes the end in the account's time zone, `2027-01-31 23:59:59`; a day either way is
  // close enough to say whether it has ended.
  const live = (s) => !s.end_date_time || !(Date.parse(`${String(s.end_date_time).replace(" ", "T")}Z`) <= now);
  const has = (status) => setups.some((s) => s.status === status && live(s));
  if (has("APPROVED")) return "approved";
  if (has("APPROVED_HELD")) return "approved_held";
  if (has("PENDING")) return "pending";
  return "none";
}

const CUSTOMER = gaql.query({ select: gaql.fieldsOf("customer"), from: "customer", limit: 1 });
const BILLING_SETUPS = gaql.query({ select: gaql.fieldsOf("billing_setup"), from: "billing_setup" });

/**
 * Read a client account's settings and billing: the columns for its row, and `read_problem` when
 * Google would not give them. Google unreachable or its quota is thrown.
 */
async function readAccount(cfg, row, now = Date.now()) {
  const id = row.customer_id;
  const login = row.login_customer_id || null;
  let customer;
  try {
    [customer] = (await gads.searchStream(id, CUSTOMER, cfg, { login })).map((r) => r.customer);
  } catch (e) {
    if (passing(e)) throw e;
    if (notEnabled(e)) return { columns: { status: "NOT_ENABLED", checked_at: iso(now) }, read_problem: null };
    return { columns: { checked_at: iso(now) }, read_problem: `could not be read: ${e.message}` };
  }
  const columns = {
    checked_at: iso(now),
    ...(customer && {
      name: str(customer.descriptive_name) ?? row.name,
      currency: str(customer.currency_code),
      time_zone: str(customer.time_zone),
      status: str(customer.status),
      test_account: customer.test_account === true,
      auto_tagging: customer.auto_tagging_enabled === true,
      tracking_url_template: str(customer.tracking_url_template),
      final_url_suffix: str(customer.final_url_suffix),
    }),
  };
  try {
    const setups = (await gads.searchStream(id, BILLING_SETUPS, cfg, { login })).map((r) => r.billing_setup);
    columns.billing = billingOf(setups, now);
  } catch (e) {
    if (passing(e)) throw e;
    // An access level, or a user role, that does not show billing: not known, and not an alarm.
    columns.billing = null;
  }
  return { columns, read_problem: null };
}

/** The problems of an account's row as it now is: `{ kind, message }`, each an alert kind. */
function accountProblems(row, read_problem) {
  const problems = [];
  const status = STATUS_PROBLEMS[row.status];
  if (status) problems.push({ kind: "account_status", message: status });
  if (row.is_manager && row.client) {
    problems.push({ kind: "manager_client", message: "is a manager account, which has no ads of its own: give its client accounts the client instead" });
  }
  if (!row.is_manager && !status && BILLING_PROBLEMS[row.billing]) problems.push({ kind: "billing", message: BILLING_PROBLEMS[row.billing] });
  if (read_problem) problems.push({ kind: "account_read", message: read_problem });
  return problems;
}

const UNREACHABLE = (conn) => `is no longer reached by the connection ${conn.name}: was the service account removed from it, or the account unlinked from the manager?`;

/** Write an account's problems to its row, and keep its alerts (an account with a client only). */
async function keepAccountAlerts(db, conn, row, problems, now) {
  const all = row.reachable === false ? [{ kind: "unreachable", message: UNREACHABLE(conn) }, ...problems] : problems;
  const problem = all.map((p) => p.message).join("; ") || null;
  if (problem !== row.problem) await db.ga_accounts.where({ id: row.id }).update({ problem });
  const label = `Google Ads account ${row.name ? `${row.name} (${dashed(row.customer_id)})` : dashed(row.customer_id)}`;
  for (const kind of [...ACCOUNT_ALERTS, "unreachable"]) {
    const p = row.client ? all.find((x) => x.kind === kind) : null;
    await alerts.keep(db, p && `${label} ${p.message}`, { kind, object: row.customer_id, client: row.client, account: row.id, connection: conn.id }, now);
  }
}

/** An account with a client is read (an open client account, reached). */
const wanted = (row) => row.reachable && row.client && !row.is_manager && (row.status === "ENABLED" || row.status === null);

/** The accounts of the connection given a client and not read yet. */
async function newlyGiven(db, conn) {
  return (await db.ga_accounts.where({ connection: conn.id, reachable: true, checked_at: null }).limit(ROWS).rows()).filter(wanted);
}

/**
 * Read the client accounts with a client that this connection reaches (all of them, or with
 * `only_new` those never read), and write their problems and alerts; the rest of its accounts get
 * their problems written from what discovery saw. Answers how many were read.
 */
async function checkAccounts(db, cfg, conn, now = Date.now(), { only_new = false } = {}) {
  let read = 0;
  const rows = only_new
    ? await newlyGiven(db, conn)
    : [
        ...(await db.ga_accounts.where({ connection: conn.id, reachable: true }).limit(ROWS).rows()),
        ...(await db.ga_accounts.where({ connection: conn.id, reachable: false }).limit(ROWS).rows()),
      ];
  for (const row of rows) {
    let read_problem = null;
    let current = row;
    if (wanted(row)) {
      const out = await readAccount(cfg, row, now);
      read_problem = out.read_problem;
      await db.ga_accounts.where({ id: row.id }).update(out.columns);
      current = { ...row, ...out.columns };
      read += 1;
    }
    await keepAccountAlerts(db, conn, current, accountProblems(current, read_problem), now);
  }
  return read;
}

//
// The health check of one connection (GA3.3)
//

/**
 * Check one connection now: sign in, list what it reaches, read its client accounts. Writes the
 * outcome to its row and raises (or ends) its alerts. Google unreachable or its quota is thrown, for
 * the service to try again later; everything Google says about the credentials is written down
 * instead.
 */
async function checkConnection(db, conn, settings, now = Date.now(), extra = {}) {
  const object = `connection:${conn.id}`;
  const problems = [];
  const update = { checked_at: iso(now), discover: false };
  const finish = async (ok, counts = null) => {
    update.problem = problems.map((p) => p.message).join("; ") || null;
    await db.ga_connections.where({ id: conn.id }).update(update);
    for (const kind of CONNECTION_ALERTS) {
      const p = problems.find((x) => x.kind === kind);
      await alerts.keep(db, p && `Connection ${conn.name}: ${p.message}`, { kind, object, connection: conn.id }, now);
    }
    return { ok, counts, problems };
  };

  let cfg;
  try {
    if (!conn.credentials) throw Object.assign(new Error("no credentials: paste the service account's JSON key in"), { problem: true });
    cfg = gads.connection(settings, conn.credentials, extra);
    const c = cfg.credentials;
    update.kind = c.kind;
    update.google_user = c.kind === "service_account" ? c.email : null;
    // Signed in afresh: a key deleted or a grant revoked is seen today, not when a token ends.
    await gads.accessToken(cfg, true);
    update.scopes = await gads.grantedScopes(cfg);
  } catch (e) {
    if (passing(e)) throw e;
    problems.push({ kind: "credentials", message: e.problem ? e.message : `could not sign in: ${e.message}` });
    return finish(false);
  }
  if (update.scopes.length && !update.scopes.includes(gads.SCOPE)) {
    problems.push({ kind: "credentials", message: "the sign-in does not allow Google Ads (the adwords scope): sign in again and allow it" });
    return finish(false);
  }

  let found;
  try {
    found = await discover(cfg);
  } catch (e) {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    problems.push({ kind: e.access ? "access_level" : "reach", message: e.message });
    return finish(false);
  }
  const who = update.google_user ? `the service account ${update.google_user}` : "the person who signed in";
  if (!found.direct.length) {
    problems.push({ kind: "reach", message: `it reaches no Google Ads account: add ${who} as a user of the agency's manager account in Google Ads (Admin, then Access and security)` });
  }
  const manager = settings.login_customer_id;
  if (manager && found.direct.length && !found.direct.includes(manager)) {
    problems.push({
      kind: "manager",
      message: `it does not reach the manager account in the module's settings (${dashed(manager)}) directly: add ${who} as a user of that manager account`,
    });
  }
  if (found.notes.length) problems.push({ kind: "lists_refused", message: found.notes.join("; ") });

  const counts = await applyDiscovery(db, conn, found, now);
  update.discovered_at = iso(now);
  counts.read = await checkAccounts(db, cfg, conn, now);
  return finish(true, counts);
}

//
// The service
//

/** Check the connections due now, and read accounts just given a client. `context.seen` remembers
 * what the service knows of each connection. */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  for (const conn of await db.ga_connections.where({ enabled: true }).limit(ROWS).rows()) {
    // A connection first seen now (the service has just started) is due only by its row.
    const hash = sha256(conn.credentials);
    const seen = context.seen.get(conn.id) || { credentials: hash };
    context.seen.set(conn.id, seen);
    const changed = seen.credentials !== hash;
    const last = conn.checked_at ? Date.parse(conn.checked_at) : 0;
    const due = changed || conn.discover === true || now - last >= CHECK_MS;
    if (!changed && seen.notBefore > now) continue;
    seen.credentials = hash;
    try {
      if (due) {
        const out = await checkConnection(db, conn, settings, now, context.extra);
        if (out.counts) {
          context.log(`google-ads: ${conn.name}: ${out.counts.accounts} accounts (${out.counts.new} new, ${out.counts.gone} gone), ${out.counts.read} with a client read`);
        }
      } else if (!conn.problem && (await newlyGiven(db, conn)).length) {
        // An account just given a client is read now, not tomorrow.
        await checkAccounts(db, gads.connection(settings, conn.credentials, context.extra), conn, now, { only_new: true });
      }
      seen.notBefore = 0;
    } catch (e) {
      // Google could not be reached, or asked to wait: tried again later, and said once.
      seen.notBefore = Math.max(now + RETRY_MS, Number(e && e.retry_at) || 0);
      const problem = `could not check it: ${(e && e.message) || e}`;
      if (problem !== conn.problem) {
        context.log.error(`google-ads: ${conn.name}: ${problem}`);
        await db.ga_connections.where({ id: conn.id }).update({ problem });
      }
    }
  }
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `quota`). */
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
      ctx.log.error(`google-ads: ${(e && e.message) || e}`);
    }
    running = false;
    schedule(again ? SOON_MS : INTERVAL_MS);
  }
  const wake = (change) => {
    if (change.own || change.op === "delete") return;
    if (running) again = true;
    else schedule(SOON_MS);
  };
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("ga_connections", wake);
    // An account given a client is read at once.
    await ctx.onTableChange("ga_accounts", wake);
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = {
  STATUS_PROBLEMS,
  BILLING_PROBLEMS,
  accountProblems,
  applyDiscovery,
  billingOf,
  checkAccounts,
  checkConnection,
  discover,
  readAccount,
  start,
  sweep,
  dashed,
};
