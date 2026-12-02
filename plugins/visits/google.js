// **Google's Data Manager API** (TODO-web-analytics WA5): the adapter (`adapters.js`) that sends
// conversions, and changes of their value, to a Google Ads account.
//
// A destination needs, in `settings`, `customer_id` (and `login_customer_id`, the manager's id, for an
// account reached through a manager account), and as `credentials` a service account's key: the JSON
// file Google Cloud gives, as it is. A mapping's platform event is the conversion action's id.
//
// - **Signing in**: the module signs a short-lived request with the key and exchanges it for a token,
//   which is kept in memory until it expires. The key itself is never sent.
// - **An answer is only a receipt.** Google answers a request with an id, and works on it for 30 minutes
//   to 24 hours. So a conversion sent is `accepted`, and `check` asks later what became of it. A request
//   carries one conversion action's events, so its result is one destination's.
// - **One bad event rejects the whole request.** Google names the events it objects to: those fail, and
//   the rest are sent again. If it names none, the request is halved until they are found.
// - **Adjustments**: the event sent again with the same `transactionId` and a new value. Google documents
//   no way to withdraw a conversion, so a retraction sends the value 0.
// - **What the admin must fix** is a `problem` (`adapters.js`).

"use strict";

const crypto = require("node:crypto");

/** The API version. Google has named no end date for it (docs/OPERATIONS.md). */
const API_VERSION = "v1";

const BASE_URL = "https://datamanager.googleapis.com";
const TOKEN_URL = "https://oauth2.googleapis.com/token";
const SCOPE = "https://www.googleapis.com/auth/datamanager";

/** How long one call may take. */
const TIMEOUT_MS = 30 * 1000;

/** The most calls one batch may take while bad events are taken out of it. */
const MAX_CALLS = 60;

/** How long to wait at a rate limit when Google does not say, in seconds: for the limit per minute, for
 * the limit per day (it resets once a day, so it is tried each hour), and at most. */
const RATE_LIMIT_S = 60;
const DAY_LIMIT_S = 3600;

/** Characters of Google's own words kept in an error. */
const SAID_MAX = 500;

/** What an event may be matched with, and how to have more of each (WA5.6). */
const INPUTS = [
  { key: "click", label: "Google ad click id", advice: "Turn auto-tagging on in Google Ads, and send visitors from ads straight to a page with the page script on." },
  { key: "email", label: "Hashed email", advice: "Give Record conversion the Email field, or record conversions of signed-in users." },
  { key: "phone", label: "Hashed phone", advice: "Give Record conversion the Phone field, if the form asks for one." },
];

const text = (value) => (typeof value === "string" ? value.trim() : "");

/** An error only the admin can fix. */
function problem(message) {
  return Object.assign(new Error(message), { problem: true });
}

const sha256 = (value) => crypto.createHash("sha256").update(value, "utf8").digest("hex");

const baseOf = (destination) => text(destination.base_url).replace(/\/+$/, "");

/** A Google Ads customer id: digits, with or without dashes. */
function customerId(value) {
  const id = value === undefined || value === null ? "" : String(value).replace(/[\s-]/g, "");
  return /^\d{1,20}$/.test(id) ? id : null;
}

/** The accounts and the key a destination gives, or the problem with them. */
function accountOf(destination) {
  const settings = destination.settings || {};
  if (!text(String(settings.customer_id === undefined || settings.customer_id === null ? "" : settings.customer_id))) {
    throw problem('the settings have no customer_id: {"customer_id": "123-456-7890"}');
  }
  const customer = customerId(settings.customer_id);
  if (!customer) throw problem("the customer_id must be a Google Ads account's number (123-456-7890)");
  let login = null;
  if (settings.login_customer_id !== undefined && settings.login_customer_id !== null && settings.login_customer_id !== "") {
    login = customerId(settings.login_customer_id);
    if (!login) throw problem("the login_customer_id must be the manager account's number (123-456-7890)");
  }
  const key = destination.credentials || {};
  if (!text(key.client_email) || !text(key.private_key)) {
    throw problem("the credentials are not a service account key: paste the whole JSON file Google Cloud gives");
  }
  return { customer, login, email: text(key.client_email), privateKey: key.private_key, keyId: text(key.private_key_id) };
}

/** Where a request's events go: one conversion action of the account. */
function destinationOf(account, action) {
  const of = (accountId) => ({ accountType: "GOOGLE_ADS", accountId });
  return {
    operatingAccount: of(account.customer),
    ...(account.login ? { loginAccount: of(account.login) } : {}),
    productDestinationId: action,
  };
}

/** A fetch's answer: its JSON (or `{}`), and the response. */
async function call(url, options) {
  let response;
  try {
    response = await fetch(url, { ...options, signal: AbortSignal.timeout(TIMEOUT_MS) });
  } catch (e) {
    // The sandbox's refusal. An instance from before this adapter has not allowed Google's hosts.
    if (/requires net access/i.test(`${e && e.message} ${(e && e.cause && e.cause.message) || ""}`)) {
      throw problem(`this module may not reach ${new URL(url).host}: allow it on the module's card`);
    }
    throw e;
  }
  const body = await response.text();
  let json = {};
  try {
    json = JSON.parse(body) || {};
  } catch (_) {
    // A proxy's page: the status decides.
  }
  return { response, json };
}

/** The tokens in hand, by account and key: `{ token, until }`. */
const tokens = new Map();

const tokenKey = (destination, account) => sha256(`${baseOf(destination)}\n${account.email}\n${account.privateKey}`);

/** A token for the account, signed in for or still in hand. The clock is the real one, as Google's is. */
async function tokenOf(destination, account) {
  const key = tokenKey(destination, account);
  const now = Date.now();
  const kept = tokens.get(key);
  if (kept && kept.until > now) return kept.token;
  const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const seconds = Math.floor(now / 1000);
  const unsigned = `${part({ alg: "RS256", typ: "JWT", ...(account.keyId ? { kid: account.keyId } : {}) })}.${part({
    iss: account.email,
    scope: SCOPE,
    aud: TOKEN_URL,
    iat: seconds,
    exp: seconds + 3600,
  })}`;
  let signature;
  try {
    signature = crypto.createSign("RSA-SHA256").update(unsigned).sign(account.privateKey).toString("base64url");
  } catch (_) {
    throw problem("the service account's private_key cannot be read: paste the whole JSON file Google Cloud gives");
  }
  const base = baseOf(destination);
  const { response, json } = await call(base ? `${base}/token` : TOKEN_URL, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion: `${unsigned}.${signature}` }).toString(),
  });
  if (response.ok && text(json.access_token)) {
    const life = Number(json.expires_in) > 0 ? Number(json.expires_in) : 3600;
    for (const [k, t] of tokens) if (t.until <= now) tokens.delete(k);
    tokens.set(key, { token: json.access_token, until: now + (life - 60) * 1000 });
    return json.access_token;
  }
  const said = `Google: ${[text(json.error), text(json.error_description)].filter(Boolean).join(": ").slice(0, SAID_MAX) || `status ${response.status}`}`;
  if (response.status === 429) throw Object.assign(new Error(said), { retryAfter: waitOf(response, []) });
  if (response.status === 400 || response.status === 401 || response.status === 403) {
    throw problem(`the service account cannot sign in: its key was deleted or is wrong, or this server's clock is. ${said}`);
  }
  throw new Error(said);
}

/** How long Google asks to be left alone, in seconds. */
function waitOf(response, details) {
  const header = Number(response.headers.get("retry-after"));
  let seconds = Number.isFinite(header) && header > 0 ? header : 0;
  let daily = false;
  for (const d of details) {
    const delay = /^(\d+(?:\.\d+)?)s$/.exec(text(d.retryDelay));
    if (delay) seconds = Math.max(seconds, Number(delay[1]));
    if (/PerDay/i.test(text((d.metadata || {}).quota_limit))) daily = true;
  }
  return Math.min(Math.ceil(seconds) || (daily ? DAY_LIMIT_S : RATE_LIMIT_S), DAY_LIMIT_S);
}

/** One call of the API with a token. Answers the JSON; throws an error with `problem`, `retryAfter`, or
 * `refused` (Google objects to what was sent; `violations` says where), or a plain one (try later). */
async function request(destination, account, path, body) {
  const url = `${baseOf(destination) || BASE_URL}/${API_VERSION}/${path}`;
  let answer;
  for (let attempt = 0; ; attempt++) {
    const token = await tokenOf(destination, account);
    answer = await call(url, {
      method: body ? "POST" : "GET",
      headers: { authorization: `Bearer ${token}`, ...(body ? { "content-type": "application/json" } : {}) },
      ...(body ? { body: JSON.stringify(body) } : {}),
    });
    if (answer.response.status !== 401) break;
    // A token that stopped working before its time: once more with a new one.
    tokens.delete(tokenKey(destination, account));
    if (attempt) break;
  }
  const { response, json } = answer;
  if (response.ok && !json.error) return json;
  const error = json.error && typeof json.error === "object" ? json.error : {};
  const details = Array.isArray(error.details) ? error.details.filter((d) => d && typeof d === "object") : [];
  const violations = details.flatMap((d) => (Array.isArray(d.fieldViolations) ? d.fieldViolations : []));
  const message = `Google: ${(text(error.message) || `status ${response.status}`).slice(0, SAID_MAX)}${error.status ? ` (${error.status})` : ""}`;
  if (response.status === 429) throw Object.assign(new Error(message), { retryAfter: waitOf(response, details) });
  if (response.status === 401) throw problem(`Google does not accept the service account. ${message}`);
  if (response.status === 403 && json.error) {
    throw problem(
      "the service account may not send to this Google Ads account: check that the Data Manager API is enabled in its project, " +
        `that it is a user of the account with Standard or Admin access, and login_customer_id if it is a user of a manager account. ${message}`,
    );
  }
  if (response.status === 400 && json.error) throw Object.assign(new Error(message), { refused: true, violations });
  throw new Error(message);
}

/** A violation in words. */
const violationText = (v) => `Google: ${[text(v.description), text(v.reason)].filter(Boolean).join(" ").slice(0, SAID_MAX) || "not accepted"}${v.field ? ` (${v.field})` : ""}`;

/** The violations of a refusal, by the index of the event each is about. */
function byEvent(violations) {
  const out = new Map();
  for (const v of violations) {
    const at = /events\[(\d+)\]/.exec(text(v.field));
    if (!at) continue;
    const i = Number(at[1]);
    if (!out.has(i)) out.set(i, violationText(v));
  }
  return out;
}

/** The order Google knows a conversion by; ours, when it has none, is marked so that it is no order's. */
const transactionOf = (conversion) => conversion.order_ref || `vc-${conversion.id}`;

/** The event of one item and what it can be matched with, or `{ error }` for one that cannot be sent. */
function eventOf({ delivery, conversion, mapping }) {
  const kind = delivery && delivery.kind;
  const click = ((conversion.source || {}).clicks || {}).google;
  if (!click || !click.click_id || !["gclid", "gbraid", "wbraid"].includes(click.kind)) return { error: "not sent: it has no Google ad click" };
  const event = {
    transactionId: transactionOf(conversion),
    eventTimestamp: new Date(conversion.created_at).toISOString(),
    eventSource: "WEB",
    adIdentifiers: { [click.kind]: click.click_id },
  };
  if (kind === "retraction") {
    // Google has no cancellation: worth nothing is the nearest to it. Nothing is nothing in any currency.
    event.conversionValue = 0;
    event.currency = conversion.currency || "USD";
  } else if (kind === "restatement") {
    if (mapping.send_value === false) return { error: "not restated: its mapping does not send the value" };
    const adjustment = (typeof delivery.adjustment === "string" ? JSON.parse(delivery.adjustment) : delivery.adjustment) || {};
    event.conversionValue = adjustment.value;
    event.currency = adjustment.currency || conversion.currency || "USD";
  } else if (mapping.send_value !== false && conversion.value !== null && conversion.value !== undefined) {
    event.conversionValue = conversion.value;
    if (conversion.currency) event.currency = conversion.currency;
  }
  const matched = ["click"];
  const hashed = (conversion.hashed || {}).google || {};
  const identifiers = [];
  if (hashed.email) identifiers.push({ emailAddress: hashed.email });
  if (hashed.phone) identifiers.push({ phoneNumber: hashed.phone });
  for (const key of ["email", "phone"]) if (hashed[key]) matched.push(key);
  if (identifiers.length) event.userData = { userIdentifiers: identifiers };
  // The one advertising choice covers both of Google's.
  const consent = (conversion.consent || {}).advertising ? "CONSENT_GRANTED" : "CONSENT_DENIED";
  event.consent = { adUserData: consent, adPersonalization: consent };
  return { event, matched };
}

const bodyOf = (account, action, events, more = {}) => ({ destinations: [destinationOf(account, action)], events, encoding: "HEX", ...more });

/** Send conversions: one result per item (`adapters.js`). */
async function send({ destination, items }) {
  const account = accountOf(destination);
  const results = new Array(items.length).fill(null);
  const actions = new Map();
  items.forEach((item, i) => {
    const action = text(item.mapping.platform_event);
    if (!/^\d+$/.test(action)) {
      const error = `the mapping of ${item.conversion.name} must give, as its platform event, the id of a Google Ads conversion action (digits)`;
      results[i] = { status: "retry", problem: true, error };
      return;
    }
    const built = eventOf(item);
    if (built.error) results[i] = { status: "failed", error: built.error };
    else actions.set(action, [...(actions.get(action) || []), { i, ...built }]);
  });
  // Requests still to make, each one conversion action's events.
  const queue = [...actions].map(([action, batch]) => ({ action, batch }));
  let calls = 0;
  while (queue.length) {
    const { action, batch } = queue.shift();
    let answer;
    try {
      if (calls >= MAX_CALLS) throw new Error("Google refused other events of the same batch; this one waits for the next attempt");
      calls += 1;
      answer = await request(destination, account, "events:ingest", bodyOf(account, action, batch.map((b) => b.event)));
    } catch (e) {
      if (e.refused) {
        const bad = byEvent(e.violations);
        const rest = batch.filter((b, at) => !bad.has(at));
        if (rest.length < batch.length) {
          batch.forEach((b, at) => {
            if (bad.has(at)) results[b.i] = { status: "failed", error: bad.get(at) };
          });
          if (rest.length) queue.unshift({ action, batch: rest });
        } else if (e.violations.length) {
          // It objects to where they go: the account's numbers or the conversion action.
          const error = `conversion action ${action} of account ${account.customer} was refused. ${violationText(e.violations[0])}`;
          for (const b of batch) results[b.i] = { status: "retry", problem: true, error };
        } else if (batch.length > 1) {
          const half = Math.ceil(batch.length / 2);
          queue.unshift({ action, batch: batch.slice(0, half) }, { action, batch: batch.slice(half) });
        } else {
          results[batch[0].i] = { status: "failed", error: e.message };
        }
        continue;
      }
      // Nothing was settled yet: the call failed as a whole.
      if (results.every((r) => r === null)) throw e;
      const retry = { status: "retry", error: e.message };
      if (e.retryAfter) retry.retryAfter = e.retryAfter;
      if (e.problem) retry.problem = true;
      for (const b of [{ batch }, ...queue].flatMap((q) => q.batch)) results[b.i] = retry;
      break;
    }
    const requestId = text(answer.requestId);
    batch.forEach((b, index) => {
      results[b.i] = requestId
        ? { status: "accepted", requestId, index, response: { matched: b.matched } }
        : { status: "sent", response: { matched: b.matched, unconfirmed: true } };
    });
  }
  return results;
}

/** Google's reason, without the prefix each one has. */
const reasonText = (reason) => String(reason || "no reason given").replace(/^PROCESSING_(ERROR|WARNING)_REASON_/, "");

/** The reasons a list of counts gives, by event: `{ at: Map(index → [reason]), all: [reason], loose }`,
 * `loose` being whether a reason names no events. */
function reasonsOf(counts) {
  const out = { at: new Map(), all: [], loose: false };
  for (const c of Array.isArray(counts) ? counts : []) {
    const reason = reasonText(c.reason);
    out.all.push(reason);
    const indices = Array.isArray(c.recordIndices) ? c.recordIndices : [];
    if (!indices.length) out.loose = true;
    for (const i of indices.map(Number)) out.at.set(i, [...(out.at.get(i) || []), reason]);
  }
  return out;
}

/** What became of a request accepted earlier: one result per item (`adapters.js`). */
async function check({ destination, requestId, items }) {
  const account = accountOf(destination);
  const answer = await request(destination, account, `requestStatus:retrieve?requestId=${encodeURIComponent(requestId)}`);
  const [status] = Array.isArray(answer.requestStatusPerDestination) ? answer.requestStatusPerDestination : [];
  const state = status && status.requestStatus;
  if (!["SUCCESS", "PARTIAL_SUCCESS", "FAILED"].includes(state)) return items.map(() => ({ status: "waiting" }));
  const errors = reasonsOf((status.errorInfo || {}).errorCounts);
  const warnings = reasonsOf((status.warningInfo || {}).warningCounts);
  return items.map(({ delivery }) => {
    const reasons = errors.at.get(delivery.request_index);
    const response = { ...(delivery.response || {}) };
    if (warnings.at.has(delivery.request_index)) response.warnings = warnings.at.get(delivery.request_index);
    if (state !== "SUCCESS" && (reasons || state === "FAILED")) {
      const why = reasons || errors.all;
      // Google has it already: an earlier call whose answer was lost.
      if (delivery.kind === "conversion" && why.length && why.every((r) => r === "DUPLICATE_TRANSACTION_ID")) {
        return { status: "sent", response: { ...response, duplicate: true } };
      }
      return { status: "failed", error: `Google: ${why.length ? why.join(", ") : "no reason given"}`, response };
    }
    if (state === "PARTIAL_SUCCESS" && errors.loose) response.unconfirmed = true;
    return { status: "sent", response };
  });
}

/** Have Google check a test conversion, which it does not record (`validateOnly`). Answers the sentence
 * to show. */
async function test({ destination, now, mappings }) {
  const account = accountOf(destination);
  const action = (mappings || []).map((m) => text(m.platform_event)).find((id) => /^\d+$/.test(id));
  if (!action) throw problem("add a mapping to this destination first, its platform event the id of a Google Ads conversion action");
  const { event } = eventOf({
    delivery: { kind: "conversion" },
    mapping: {},
    conversion: {
      id: `test-${now}`,
      value: 1,
      currency: "USD",
      created_at: new Date(now).toISOString(),
      source: { clicks: { google: { kind: "gclid", click_id: "TestConversionFromFeldspar" } } },
      hashed: { google: { email: sha256("test@example.com") } },
      consent: { advertising: true },
    },
  });
  try {
    await request(destination, account, "events:ingest", bodyOf(account, action, [event], { validateOnly: true }));
  } catch (e) {
    if (e.refused && e.violations.length) throw new Error(violationText(e.violations[0]));
    throw e;
  }
  return `Google checked a test conversion for conversion action ${action} and would take it. Nothing was recorded. Whether a real click is found shows only after a real conversion`;
}

module.exports = { API_VERSION, MAX_CALLS, INPUTS, batch: 2000, inputs: INPUTS, send, adjust: send, check, test, eventOf };
