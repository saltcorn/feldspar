// **The Google Ads API client** (TODO-google-ads GA2), for every call this module makes to Google.
// REST, not gRPC (GA0.3), with the worker's `fetch`.
//
// - **A connection** (`connection(settingsOf(config), credentials)`) is everything a call needs: the
//   addresses, the pinned API version, the access level's daily operations, the manager account's
//   id, and one set of credentials: a service account's JSON key, or a person's refresh token with
//   the settings' OAuth client. Tests point the addresses at a fake Google.
// - **Access tokens** are asked for with a JWT the key signs (as Visits' `google.js` does, copied),
//   or with the refresh token, and kept until a minute before they end. One that Google stops
//   taking early is asked for again, once. The token travels in the `Authorization` header only;
//   no `developer-token` header is sent (Google ended them, GA0.1).
// - **`login-customer-id`** is the manager's id, for an account reached through the manager.
// - **Errors** are `GoogleAdsError`s, which keep each of Google's errors (its code's kind and value,
//   message, field path, trigger, policy findings) and the request id, Google's message first, and
//   what to do about the common ones. No secret is ever in a message: the connection's token,
//   refresh token, client secret and key are scrubbed from every one besides.
// - **Retries**: a read is tried again on Google's passing errors and on no answer, with backoff and
//   jitter; a write only where Google says nothing was done (its quota, a concurrent change).
// - **Quota** (`quota.js`): every call waits its turn on the worker's shared count.
// - **Writes** go through the connection's change log (`changes`), and are refused without one.

"use strict";

const crypto = require("node:crypto");
const quotas = require("./quota.js");
const { API_VERSION } = require("./settings.js");
const gaql = require("./gaql.js");

const SCOPE = "https://www.googleapis.com/auth/adwords";

/** How long one call may take before it is given up. */
const TIMEOUT_MS = 60 * 1000;

/** The first wait before a retry; it doubles with each. */
const RETRY_BASE_MS = 1000;

/** Characters of Google's own words kept in a message. */
const SAID_MAX = 500;

/** The most pages one `search` follows (10,000 rows a page). */
const MAX_PAGES = 100;

// Google's errors, by `kind.VALUE`.
const PASSING = new Set(["internalError.INTERNAL_ERROR", "internalError.TRANSIENT_ERROR", "internalError.DEADLINE_EXCEEDED"]);
// Refused for the project's quota or rate: nothing was done, so even a write may go again.
const QUOTA = new Set([
  "quotaError.RESOURCE_EXHAUSTED",
  "quotaError.RESOURCE_TEMPORARILY_EXHAUSTED",
  "quotaError.EXCESSIVE_SHORT_TERM_QUERY_RESOURCE_CONSUMPTION",
  "quotaError.EXCESSIVE_LONG_TERM_QUERY_RESOURCE_CONSUMPTION",
]);
// Another change to the same objects at the same moment: nothing was done; Google asks to try again.
const AGAIN = new Set(["databaseError.CONCURRENT_MODIFICATION"]);
// Refused for the Cloud project's access level: never tried again.
const ACCESS = new Set([
  "authorizationError.CLOUD_PROJECT_NOT_APPROVED_FOR_PRODUCTION",
  "authorizationError.SERVICE_ACCESS_DENIED",
  "authorizationError.METRIC_ACCESS_DENIED",
  // Deprecated in v26's enum, yet what Google answers at Explorer to Keyword Planner and the reach planner.
  "authorizationError.DEVELOPER_TOKEN_NOT_APPROVED",
]);

/** What to do about the errors an admin meets, said plainly (carried over from v1's `describeError`). */
const ADVICE = {
  "authorizationError.CLOUD_PROJECT_NOT_APPROVED_FOR_PRODUCTION":
    "The Google Cloud project has Test access, which reaches test accounts only: apply for Explorer access on the Google Ads API page of the Cloud Console, and set the module's access level when it is granted",
  "authorizationError.SERVICE_ACCESS_DENIED":
    "The Google Cloud project's access level does not include this service (Explorer has no Keyword Planner): it needs Basic access, which needs the project's brand verified first",
  "authorizationError.METRIC_ACCESS_DENIED": "The Google Cloud project's access level does not include these metrics",
  "authorizationError.DEVELOPER_TOKEN_NOT_APPROVED":
    "The Google Cloud project's access level does not include this method (Explorer has no Keyword Planner or reach planner): it needs Basic access, which needs the project's brand verified first",
  "authorizationError.USER_PERMISSION_DENIED":
    "The service account (or person) is not a user of this account. If it is a user of the manager account, set the manager's customer id in the module's settings",
  "authorizationError.INVALID_LOGIN_CUSTOMER_ID_SERVING_CUSTOMER_ID_COMBINATION":
    "This account is not under the manager account in the module's settings",
  "authorizationError.CUSTOMER_NOT_ENABLED":
    "Google Ads has not enabled this account: its sign-up was not finished (billing and a first campaign) or it was cancelled. Look at its status in Google Ads",
  "authorizationError.PROJECT_DISABLED": "The Google Ads API is not enabled in the Google Cloud project the credentials belong to",
  "authorizationError.MISSING_TOS": "The Google Ads API terms of service are not accepted for the Cloud project: accept them on its Google Ads API page",
  "authorizationError.ACTION_NOT_PERMITTED_FOR_SUSPENDED_ACCOUNT": "The account is suspended: nothing can be changed in it",
  "authenticationError.NOT_ADS_USER": "The Google account signed in with has no Google Ads account",
  "authenticationError.CUSTOMER_NOT_FOUND": "No Google Ads account has this customer id",
  "queryError.REQUESTED_METRICS_FOR_MANAGER": "This is a manager account, which has no campaigns or metrics of its own: ask its client accounts",
  "requestError.UNSUPPORTED_VERSION": "Google no longer takes this API version: move the module's API version on, as its README says",
  "quotaError.RESOURCE_EXHAUSTED": "The Google Cloud project's operations for the day are used up",
};

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const text = (value) => (typeof value === "string" ? value.trim() : "");
const sha256 = (value) => crypto.createHash("sha256").update(value, "utf8").digest("hex");

/** An error only an admin can fix: the credentials, or the settings. */
const problem = (message, props = {}) => Object.assign(new Error(message), { problem: true }, props);

/**
 * The credentials of a connection, checked: `{ kind: "service_account", email, privateKey, keyId }`
 * from a service account's JSON key (an object or its text), or `{ kind: "refresh_token",
 * refreshToken }`.
 */
function credentialsOf(credentials) {
  let c = credentials;
  if (typeof c === "string") {
    const raw = c.trim();
    if (raw.startsWith("{")) {
      try {
        c = JSON.parse(raw);
      } catch {
        throw problem("the credentials are not a service account key: paste the whole JSON file Google Cloud gives");
      }
    } else c = { refresh_token: raw };
  }
  c = c || {};
  if (text(c.refresh_token)) return { kind: "refresh_token", refreshToken: text(c.refresh_token) };
  if (text(c.client_email) && text(c.private_key)) {
    return { kind: "service_account", email: text(c.client_email), privateKey: c.private_key, keyId: text(c.private_key_id) };
  }
  throw problem("the credentials are neither a service account key (the whole JSON file Google Cloud gives) nor a refresh token");
}

/**
 * A connection: everything a call needs, from the module's settings (as `settingsOf` gives them)
 * and one set of credentials. `extra` may carry `fetch`, `sleep`, `now`, `random`, `quota`,
 * `changes` (the change log writes go through), `max_retries`, `retry_base_ms`, `max_wait_ms`,
 * `timeout_ms`, `max_pages` and `log` (a function given lines without secrets).
 */
function connection(settings, credentials, extra = {}) {
  return {
    api_base_url: settings.api_base_url,
    token_url: settings.token_url,
    api_version: settings.api_version || API_VERSION,
    daily_operations: settings.daily_operations ?? Infinity,
    login_customer_id: settings.login_customer_id || "",
    oauth_client_id: settings.oauth_client_id || "",
    oauth_client_secret: settings.oauth_client_secret || "",
    credentials: credentialsOf(credentials),
    ...extra,
  };
}

/** The connection's secrets, longest first, for scrubbing. */
function secretsOf(cfg, more = []) {
  const c = (cfg && cfg.credentials) || {};
  const pem = typeof c.privateKey === "string" ? c.privateKey : "";
  // A key may be quoted whole or a line of it.
  const lines = pem.split(/\r?\n/).filter((l) => l.length >= 16 && !l.startsWith("-----"));
  return [c.refreshToken, pem, ...lines, cfg && cfg.oauth_client_secret, ...[...tokensOf(cfg)], ...more]
    .filter((s) => typeof s === "string" && s.length >= 4)
    .sort((a, b) => b.length - a.length);
}

/** A text with every secret of the connection replaced. */
function scrub(value, cfg, more) {
  let out = String(value ?? "");
  for (const s of secretsOf(cfg, more)) out = out.split(s).join("[hidden]");
  return out;
}

//
// Access tokens (GA2.1)
//

/** The tokens in hand, by token address and credentials: `{ token, until }`. Shared by the worker. */
const tokens = new Map();
/** Requests for a token under way, so that calls at the same moment share one. */
const asking = new Map();

const tokenKey = (cfg) => {
  const c = cfg.credentials;
  const who = c.kind === "service_account" ? `${c.email}\n${c.privateKey}` : `${cfg.oauth_client_id}\n${c.refreshToken}`;
  return sha256(`${cfg.token_url}\n${c.kind}\n${who}`);
};

/** The access tokens of a connection now held, for scrubbing. */
function* tokensOf(cfg) {
  if (!cfg || !cfg.credentials || !cfg.token_url) return;
  const kept = tokens.get(tokenKey(cfg));
  if (kept) yield kept.token;
  if (cfg.last_token) yield cfg.last_token;
}

/** The token request's form: a signed JWT for a service account, or the refresh token. */
function tokenForm(cfg, now) {
  const c = cfg.credentials;
  if (c.kind === "refresh_token") {
    if (!cfg.oauth_client_id || !cfg.oauth_client_secret) {
      throw problem("a refresh token needs the OAuth client id and secret in the module's settings");
    }
    return { grant_type: "refresh_token", client_id: cfg.oauth_client_id, client_secret: cfg.oauth_client_secret, refresh_token: c.refreshToken };
  }
  const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const seconds = Math.floor(now / 1000);
  const unsigned = `${part({ alg: "RS256", typ: "JWT", ...(c.keyId ? { kid: c.keyId } : {}) })}.${part({
    iss: c.email,
    scope: SCOPE,
    aud: cfg.token_url,
    iat: seconds,
    exp: seconds + 3600,
  })}`;
  let signature;
  try {
    signature = crypto.createSign("RSA-SHA256").update(unsigned).sign(c.privateKey).toString("base64url");
  } catch {
    throw problem("the service account's private_key cannot be read: paste the whole JSON file Google Cloud gives");
  }
  return { grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion: `${unsigned}.${signature}` };
}

/** Ask Google for an access token. */
async function askForToken(cfg, now) {
  const form = tokenForm(cfg, now);
  const fetchFn = cfg.fetch || fetch;
  let response;
  try {
    response = await fetchFn(cfg.token_url, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" },
      body: new URLSearchParams(form).toString(),
      signal: AbortSignal.timeout(cfg.timeout_ms || TIMEOUT_MS),
    });
  } catch (e) {
    throw failure(cfg, `no answer from ${new URL(cfg.token_url).host}: ${reasonOf(e)}`, { unanswered: true, transient: true });
  }
  const json = await jsonOf(response);
  if (response.ok && text(json && json.access_token)) {
    const life = Number(json.expires_in) > 0 ? Number(json.expires_in) : 3600;
    // A refresh grant says what the person allowed; a service account's JWT asked for SCOPE alone.
    const scope = text(json.scope) || (cfg.credentials.kind === "service_account" ? SCOPE : "");
    return { token: json.access_token, until: now + (life - 60) * 1000, scope };
  }
  const said = `Google: ${[text(json && json.error), text(json && json.error_description)].filter(Boolean).join(": ").slice(0, SAID_MAX) || `status ${response.status}`}`;
  if (response.status >= 500 || response.status === 429) throw failure(cfg, `could not sign in. ${said}`, { status: response.status, transient: true });
  const kind = cfg.credentials.kind;
  if (json && json.error === "invalid_client") {
    throw problem(scrub(`Google does not know the OAuth client: check the OAuth client id and secret in the module's settings. ${said}`, cfg));
  }
  if (kind === "refresh_token") {
    throw problem(
      scrub(
        "the refresh token no longer works: it was revoked, went unused for six months, or came from an OAuth app left in Testing (7 days). " +
          `Sign in again. ${said}`,
        cfg,
      ),
    );
  }
  throw problem(scrub(`the service account cannot sign in: its key was deleted or is wrong, or this server's clock is. ${said}`, cfg));
}

/** An access token for the connection: one in hand, or a new one. `fresh` drops the one in hand. */
async function accessToken(cfg, fresh = false) {
  const key = tokenKey(cfg);
  const now = (cfg.now || Date.now)();
  if (fresh) tokens.delete(key);
  const kept = tokens.get(key);
  if (kept && kept.until > now) return kept.token;
  if (!asking.has(key)) {
    asking.set(
      key,
      askForToken(cfg, now)
        .then((got) => {
          for (const [k, t] of tokens) if (t.until <= now) tokens.delete(k);
          tokens.set(key, got);
          return got.token;
        })
        .finally(() => asking.delete(key)),
    );
  }
  const token = await asking.get(key);
  cfg.last_token = token;
  return token;
}

/**
 * What the connection's access token may do: Google's scopes, as the token answer said them (empty
 * when it did not say). Signs in first when no token is in hand.
 */
async function grantedScopes(cfg) {
  await accessToken(cfg);
  const kept = tokens.get(tokenKey(cfg));
  return kept && kept.scope ? kept.scope.split(/\s+/).filter(Boolean) : [];
}

/** Forget every token in hand (tests). */
function forgetTokens() {
  tokens.clear();
  asking.clear();
}

//
// Errors (GA2.3)
//

const reasonOf = (e) => (e && e.cause && (e.cause.code || e.cause.message)) || (e && (e.name === "TimeoutError" ? "timed out" : e.message)) || String(e);

/** Something other than Google's own error: no answer, or an answer that is not Google's. */
function failure(cfg, message, props = {}) {
  return Object.assign(new Error(scrub(`Google Ads: ${message}`, cfg)), { name: "GoogleFailure" }, props);
}

/** A field path as Google gives it, as one: `operations[0].create.name`. */
function fieldPath(location) {
  const elements = (location && Array.isArray(location.fieldPathElements) && location.fieldPathElements) || [];
  return elements
    .map((e) => `${snakeName(text(e.fieldName))}${Number.isInteger(e.index) ? `[${e.index}]` : ""}`)
    .filter(Boolean)
    .join(".");
}
const snakeName = (s) => s.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);

/** The operation an error is about: the index of the first element of its path, for a mutate. */
function operationOf(location) {
  const [first] = (location && Array.isArray(location.fieldPathElements) && location.fieldPathElements) || [];
  return first && ["operations", "mutate_operations", "mutateOperations"].includes(first.fieldName) && Number.isInteger(first.index) ? first.index : null;
}

/** A retry delay as Google writes one (`"30s"`, `"1.5s"`), in milliseconds, or 0. */
function delayMs(value) {
  const m = /^(\d+(?:\.\d+)?)s$/.exec(text(value));
  return m ? Math.round(Number(m[1]) * 1000) : 0;
}

/** One of Google's errors, as plain data. */
function errorOf(e, cfg) {
  const code = (e && e.errorCode) || {};
  const [kind, value] = Object.entries(code)[0] || ["unknown", "UNKNOWN"];
  const details = (e && e.details) || {};
  const quota = details.quotaErrorDetails || null;
  const policy = details.policyViolationDetails || details.policyFindingDetails || null;
  const trigger = e && e.trigger ? Object.values(e.trigger)[0] : undefined;
  return {
    kind,
    value: String(value),
    code: `${kind}.${value}`,
    message: scrub(text(e && e.message).slice(0, SAID_MAX), cfg),
    field: fieldPath(e && e.location),
    operation: operationOf(e && e.location),
    ...(trigger !== undefined ? { trigger: scrub(String(trigger), cfg) } : {}),
    ...(policy ? { policy: JSON.parse(scrub(JSON.stringify(policy), cfg)) } : {}),
    ...(quota ? { quota: { scope: quota.rateScope || null, name: quota.rateName || null, retry_ms: delayMs(quota.retryDelay) } } : {}),
  };
}

/** The GoogleAdsFailure of a status (`error`), whichever detail holds it. */
function failureOf(status) {
  const details = Array.isArray(status && status.details) ? status.details : [];
  return details.find((d) => d && Array.isArray(d.errors)) || null;
}

/**
 * An error Google answered with. The message is Google's first error's, then what to do about it,
 * then its code, field and the request id, and how many more errors there are. Each error is in
 * `errors`, the operation it is about in its `operation`.
 */
class GoogleAdsError extends Error {
  constructor(status, httpStatus, cfg, headerRequestId) {
    const s = status && typeof status === "object" ? status : {};
    const found = failureOf(s);
    const errors = found ? found.errors.map((e) => errorOf(e, cfg)) : [];
    const requestId = text(found && found.requestId) || text(headerRequestId) || null;
    const first = errors[0];
    const lead = (first && first.message) || scrub(text(s.message).slice(0, SAID_MAX), cfg) || `HTTP ${httpStatus}`;
    const advice = first && ADVICE[first.code];
    const bits = [first ? first.code : s.status || `HTTP ${httpStatus}`];
    if (first && first.field) bits.push(`field ${first.field}`);
    if (requestId) bits.push(`request id ${requestId}`);
    const more = errors.length > 1 ? ` (and ${errors.length - 1} more)` : "";
    super(scrub(`${lead}${advice ? `. ${advice}` : ""} [Google Ads ${bits.join(", ")}]${more}`, cfg));
    this.name = "GoogleAdsError";
    this.status = httpStatus;
    this.grpc_status = s.status || null;
    this.request_id = requestId;
    this.errors = errors;
    this.codes = errors.map((e) => e.code);
    this.quota = errors.some((e) => QUOTA.has(e.code));
    this.access = errors.some((e) => ACCESS.has(e.code));
    this.transient = !this.access && (this.quota || errors.some((e) => PASSING.has(e.code)) || (!errors.length && [500, 502, 503, 504].includes(httpStatus)));
    // Nothing was done: a write may go again.
    this.nothing_done = this.quota || errors.some((e) => AGAIN.has(e.code)) || (!errors.length && httpStatus === 429);
    this.problem = this.access || errors.some((e) => ADVICE[e.code] && !QUOTA.has(e.code)) || httpStatus === 401 || httpStatus === 403;
    const q = errors.find((e) => e.quota);
    this.retry_ms = q ? q.quota.retry_ms : 0;
    this.rate_scope = q && q.quota.scope === "ACCOUNT" ? "account" : "project";
  }
}

/** A response's JSON, or `null` when it is not JSON (a proxy's page). */
async function jsonOf(response) {
  const body = await response.text();
  if (!body) return {};
  try {
    return JSON.parse(body);
  } catch {
    return null;
  }
}

/** The Status an answer carries, if it is an error: `{ error }`, or a stream's `[…, { error }]`. */
function statusOf(json) {
  if (Array.isArray(json)) {
    const bad = json.find((part) => part && part.error);
    return bad ? bad.error : null;
  }
  return json && json.error ? json.error : null;
}

//
// Calls
//

/** A customer id, as the API takes it: ten digits. */
function customerOf(value) {
  const id = String(value ?? "").replace(/[\s-]/g, "");
  if (!/^\d{10}$/.test(id)) throw new Error(`not a Google Ads customer id: ${JSON.stringify(String(value ?? ""))}`);
  return id;
}

/** The manager's id for a call: the call's own (`null` for none), else the connection's. */
function loginOf(cfg, opts) {
  const login = opts.login !== undefined ? opts.login : cfg.login_customer_id;
  return login ? customerOf(login) : null;
}

/**
 * The single point through which every request to the Google Ads API goes.
 *
 * opts: { method, path (under the version), body, customer (the account the call is about; counted
 * against it), login (the manager's id, or null for none; else the connection's), operations (what
 * the call counts against the quota: 1 for a search, the operations of a mutate, 0 for a further
 * page), write (true: retried only where nothing was done), headers (true: answer `{ json, headers }`) }
 */
async function call(cfg, opts) {
  const { method = "POST", path, body } = opts;
  if (/:\/\/|^\//.test(path)) throw failure(cfg, `refused to call ${path}: a path under the API version only`);
  const url = `${cfg.api_base_url}/${cfg.api_version}/${path}`;
  const fetchFn = cfg.fetch || fetch;
  const sleep = cfg.sleep || defaultSleep;
  const now = cfg.now || Date.now;
  const random = cfg.random || Math.random;
  const quota = cfg.quota || quotas.shared;
  const customer = opts.customer || null;
  const login = loginOf(cfg, opts);
  const where = `${method} ${path}`;
  const maxRetries = typeof cfg.max_retries === "number" ? cfg.max_retries : 3;
  const retryBase = cfg.retry_base_ms ?? RETRY_BASE_MS;
  let attempt = 0;
  let renewed = false;
  // A request tried again is counted again: Google may have counted the first.
  const operations = opts.operations ?? 1;
  const again = async () => {
    attempt += 1;
    await sleep(Math.round(retryBase * 2 ** (attempt - 1) * (0.5 + random() / 2)));
  };

  for (;;) {
    // The token first: a call that cannot sign in is not counted. (A token is kept until a minute
    // before it ends, and the quota waits a minute at most; one that ends anyway is renewed on 401.)
    const token = await accessToken(cfg);
    await quota.before({ customer, operations, limit: cfg.daily_operations, now, sleep, max_wait_ms: cfg.max_wait_ms });
    if (cfg.log) cfg.log(`Google Ads ${where}`);
    const headers = { authorization: `Bearer ${token}`, accept: "application/json" };
    if (body !== undefined) headers["content-type"] = "application/json";
    if (login) headers["login-customer-id"] = login;
    let response;
    try {
      response = await fetchFn(url, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: AbortSignal.timeout(cfg.timeout_ms || TIMEOUT_MS),
      });
    } catch (e) {
      // A write may have been done although no answer came: never sent twice.
      if (!opts.write && attempt < maxRetries) {
        await again();
        continue;
      }
      throw failure(cfg, `no answer to ${where}: ${reasonOf(e)}`, { unanswered: true, transient: true });
    }
    const json = await jsonOf(response);
    const status = statusOf(json);
    if (response.ok && json !== null && !status) {
      quota.answered(customer);
      return opts.headers ? { json, headers: response.headers } : json;
    }
    if (json === null || (!status && !response.ok)) {
      // Not Google's answer: a proxy's page, or an empty refusal.
      const transient = [500, 502, 503, 504].includes(response.status);
      if (response.status === 429) quota.refused("project", 0, now());
      if (!opts.write && (transient || response.status === 429) && attempt < maxRetries) {
        await again();
        continue;
      }
      if (opts.write && response.status === 429 && attempt < maxRetries) {
        attempt += 1;
        continue;
      }
      throw failure(cfg, `not an answer of Google's to ${where} (HTTP ${response.status})`, { status: response.status, transient: transient || response.status === 429, nothing_done: response.status === 429 });
    }
    const error = new GoogleAdsError(status, response.status, cfg, response.headers.get("request-id"));
    // A token Google stopped taking before its time: once more with a new one. Nothing was done.
    if (response.status === 401 && !renewed) {
      renewed = true;
      await accessToken(cfg, true);
      continue;
    }
    if (error.quota) {
      quota.refused(error.rate_scope === "account" && customer ? customer : "project", error.retry_ms, now());
      // The quota's block is the wait: the next turn waits it out, or throws RateLimited.
      if (attempt < maxRetries) {
        attempt += 1;
        continue;
      }
    }
    if (attempt < maxRetries && !error.access && (opts.write ? error.nothing_done : error.transient)) {
      await again();
      continue;
    }
    throw error;
  }
}

//
// Reading (GA2.2)
//

/**
 * A GAQL query through `searchStream`: every row at once, as `rowOf` makes them. One operation.
 * opts: { login, fields (the query's fields, if it was not written by `gaql.query`) }
 */
async function searchStream(customer, query, cfg, opts = {}) {
  const id = customerOf(customer);
  const fields = opts.fields || gaql.selected(query);
  const parts = await call(cfg, { path: `customers/${id}/googleAds:searchStream`, body: { query }, customer: id, login: opts.login, operations: 1 });
  const rows = [];
  for (const part of Array.isArray(parts) ? parts : [parts]) {
    for (const result of (part && part.results) || []) rows.push(gaql.rowOf(result, fields));
  }
  return rows;
}

/**
 * A GAQL query through `search`, page by page (10,000 rows a page), each page given to `onPage`
 * when there is one (answer false to stop). One operation; further pages are free. Answers the rows.
 * opts: { login, fields, max_pages, onPage }
 */
async function search(customer, query, cfg, opts = {}) {
  const id = customerOf(customer);
  const fields = opts.fields || gaql.selected(query);
  const maxPages = opts.max_pages || cfg.max_pages || MAX_PAGES;
  const rows = [];
  let pageToken;
  for (let page = 0; page < maxPages; page++) {
    const json = await call(cfg, {
      path: `customers/${id}/googleAds:search`,
      body: { query, ...(pageToken ? { pageToken } : {}) },
      customer: id,
      login: opts.login,
      operations: page === 0 ? 1 : 0,
    });
    const got = ((json && json.results) || []).map((r) => gaql.rowOf(r, fields));
    rows.push(...got);
    if (opts.onPage && (await opts.onPage(got)) === false) break;
    pageToken = text(json && json.nextPageToken);
    if (!pageToken) break;
  }
  return rows;
}

/** The accounts the credentials reach directly: their customer ids. */
async function accessibleCustomers(cfg) {
  const json = await call(cfg, { method: "GET", path: "customers:listAccessibleCustomers", login: null, operations: 1 });
  return ((json && json.resourceNames) || []).map((name) => String(name).split("/").pop());
}

//
// Writes (GA2.5)
//

/** `customers/<id>/<collection>/<id>`: a resource's name. */
function resourceName(customer, collection, id) {
  if (!/^[a-z][A-Za-z]*$/.test(collection)) throw new Error(`not a resource collection: ${JSON.stringify(collection)}`);
  return `customers/${customerOf(customer)}/${collection}/${id}`;
}

/**
 * Temporary resource names for one request (`customers/<id>/campaignBudgets/-1`, …), so a campaign
 * can name its budget, and an ad group its campaign, before Google has made them.
 */
function temporaryNames(customer) {
  let next = 0;
  return (collection) => resourceName(customer, collection, --next);
}

/** The resource name of a mutate's result: a service's `{ resourceName }`, or googleAds' `{ campaignResult: { resourceName } }`. */
function resultName(result) {
  if (!result || typeof result !== "object") return null;
  if (text(result.resourceName)) return result.resourceName;
  for (const value of Object.values(result)) if (value && text(value.resourceName)) return value.resourceName;
  return null;
}

/** Each operation's outcome, its error matched to it by the index Google's path starts with. */
function outcomesOf(count, results, partialError) {
  const byOperation = new Map();
  for (const e of (partialError && partialError.errors) || []) {
    if (e.operation === null) continue;
    byOperation.set(e.operation, [...(byOperation.get(e.operation) || []), e]);
  }
  return Array.from({ length: count }, (_, index) => {
    const errors = byOperation.get(index);
    if (errors) return { index, ok: false, errors, error: errors.map((e) => `${e.message} [${e.code}${e.field ? `, ${e.field}` : ""}]`).join("; ") };
    return { index, ok: true, resource_name: resultName(results[index]), result: results[index] || {} };
  });
}

/** A mutate's request, as the change log keeps it: no secret is in one. */
const changeOf = ({ customer, service, operations, opts, login }) => ({
  customer,
  service,
  operations,
  partial_failure: !!opts.partial_failure,
  login,
  object: opts.object ?? null,
  each: opts.each ?? null,
  who: opts.who ?? null,
  before: opts.before ?? null,
  after: opts.after ?? null,
});

/**
 * One mutate request. `service` is a collection (`campaigns`, `campaignBudgets`, …: its
 * `operations`), or `googleAds` for several resources at once (its `mutateOperations`, which may
 * name each other by temporary names). With `validate_only`, Google checks it fully and does
 * nothing, and nothing is logged. Otherwise the connection's change log is given the change with
 * `begin(change)` before it is sent, and `end(handle, outcome)` after: `{ ok: true, operations }`
 * (each operation's outcome; with `partial_failure`, some may have failed), or `{ ok: false,
 * outcome: "refused" | "unknown", error }`, where "unknown" means no answer came and the write may
 * have been done. With no change log, a write is refused before Google is called.
 *
 * Answers `{ operations: [{ index, ok, resource_name, result } | { index, ok: false, errors, error }],
 * request_id }`, or `{ validate_only: true }`. A refusal of the whole request throws.
 *
 * opts: { validate_only, partial_failure, login, object, who, before, after, each } — `each` gives an
 * operation its own `{ object, before, after }`, by its index.
 */
async function mutate(customer, service, operations, cfg, opts = {}) {
  const id = customerOf(customer);
  if (!/^[a-z][A-Za-z]*$/.test(service)) throw failure(cfg, `not a mutate service: ${JSON.stringify(service)}`);
  if (!Array.isArray(operations) || !operations.length) throw failure(cfg, `a mutate of ${service} needs operations`);
  const many = service === "googleAds";
  const body = {
    [many ? "mutateOperations" : "operations"]: operations,
    ...(opts.partial_failure ? { partialFailure: true } : {}),
    ...(opts.validate_only ? { validateOnly: true } : {}),
  };
  const request = { path: `customers/${id}/${service}:mutate`, body, customer: id, login: opts.login, operations: operations.length, write: true, headers: true };
  if (opts.validate_only) {
    await call(cfg, request);
    return { validate_only: true };
  }
  const log = cfg.changes;
  if (!log || typeof log.begin !== "function" || typeof log.end !== "function") {
    throw failure(cfg, `the mutate of ${service} in ${id} was not sent: every write to Google must go through the change log`);
  }
  const handle = await log.begin(changeOf({ customer: id, service, operations, opts, login: loginOf(cfg, opts) }));
  let answer;
  try {
    answer = await call(cfg, request);
  } catch (e) {
    const refused = e instanceof GoogleAdsError || e.nothing_done === true;
    await log.end(handle, { ok: false, outcome: refused ? "refused" : "unknown", error: summaryOf(e) });
    throw e;
  }
  const { json, headers } = answer;
  const results = (many ? json.mutateOperationResponses : json.results) || [];
  const partial = json.partialFailureError ? new GoogleAdsError(json.partialFailureError, 200, cfg, headers.get("request-id")) : null;
  const outcome = {
    operations: outcomesOf(operations.length, results, partial),
    request_id: (partial && partial.request_id) || text(headers.get("request-id")) || null,
  };
  await log.end(handle, { ok: true, ...outcome });
  return outcome;
}

/** An error as the change log keeps it. */
const summaryOf = (e) => ({
  message: e.message,
  ...(e.codes ? { codes: e.codes, errors: e.errors, request_id: e.request_id } : {}),
  ...(e.status ? { status: e.status } : {}),
});

module.exports = {
  SCOPE,
  grantedScopes,
  ADVICE,
  MAX_PAGES,
  GoogleAdsError,
  connection,
  credentialsOf,
  customerOf,
  scrub,
  accessToken,
  forgetTokens,
  call,
  searchStream,
  search,
  accessibleCustomers,
  resourceName,
  temporaryNames,
  mutate,
};
