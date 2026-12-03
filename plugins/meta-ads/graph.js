// **The Graph API client** (TODO-meta-ads MA1), carried over from the Saltcorn 1 module
// `@saltcorn/meta-marketing-api` (its `api.js`), for every call this module makes to Meta.
//
// What changed on the way over:
//
// - **No global configuration.** Every function takes a connection, `cfg`, made by `connection()`
//   from the module's settings (`settingsOf`) and one access token: the Graph address, the API
//   version, the app id and secret, whether to sign calls, and the token. Tests point the address at
//   a fake Graph server.
// - **The worker's `fetch`**, not `node-fetch` (a connection may carry its own, for tests).
// - **Errors** (MA1.2) are `MetaError`s, which keep Meta's `code`, `error_subcode`,
//   `error_user_title`, `error_user_msg` and `fbtrace_id`, with the user message first. No token
//   and no app secret is ever in a message: the token travels in the `Authorization` header, and
//   every message is scrubbed of the connection's secrets besides.
// - **Retries**: reads retry Meta's transient codes, 5xx answers and failed connections, with
//   backoff; writes retry only refusals for rate, which mean nothing was done.
// - **Rate limits** (MA1.3): every call waits its turn on the worker's shared limiter
//   (`ratelimit.js`), which reads Meta's usage headers.
// - **Batches** (MA1.4) of up to 50 reads in one call, each answer's error kept apart.
// - **Writes** (MA1.5): `post` and `del`, with `validate_only`, and each one recorded through the
//   connection's change log before it is sent and after it is answered.
//
// The ad text and media resolution of v1 is in `creatives.js`.

"use strict";

const crypto = require("node:crypto");
const { Buffer } = require("node:buffer");
const ratelimit = require("./ratelimit.js");
const { API_VERSION } = require("./settings.js");

// Meta's Graph API only returns the object id unless you ask for more, so
// every read below has a sensible default set of fields.
const DEFAULT_FIELDS = {
  adaccount: [
    "id",
    "account_id",
    "name",
    "account_status",
    "disable_reason",
    "currency",
    "timezone_name",
    "amount_spent",
    "balance",
    "spend_cap",
    "business_name",
    "created_time",
  ],
  business: ["id", "name", "created_time", "verification_status"],
  campaign: [
    "id",
    "account_id",
    "name",
    "status",
    "effective_status",
    "configured_status",
    "objective",
    "buying_type",
    "bid_strategy",
    "daily_budget",
    "lifetime_budget",
    "budget_remaining",
    "start_time",
    "stop_time",
    "created_time",
    "updated_time",
  ],
  adset: [
    "id",
    "account_id",
    "campaign_id",
    "name",
    "status",
    "effective_status",
    "configured_status",
    "optimization_goal",
    "billing_event",
    "bid_amount",
    "bid_strategy",
    "daily_budget",
    "lifetime_budget",
    "budget_remaining",
    "start_time",
    "end_time",
    "created_time",
    "updated_time",
  ],
  ad: [
    "id",
    "account_id",
    "campaign_id",
    "adset_id",
    "name",
    "status",
    "effective_status",
    "configured_status",
    "bid_amount",
    "preview_shareable_link",
    "creative{id,name,object_type,thumbnail_url,image_url,video_id}",
    "created_time",
    "updated_time",
  ],
  adcreative: [
    "id",
    "account_id",
    "name",
    "status",
    "title",
    "body",
    "image_url",
    "thumbnail_url",
    "link_url",
    "url_tags",
    "call_to_action_type",
    "effective_object_story_id",
    "object_story_spec",
    "asset_feed_spec",
  ],
};

// Metrics that are valid at every insights level.
const BASE_INSIGHTS_FIELDS = [
  "impressions",
  "reach",
  "frequency",
  "clicks",
  "ctr",
  "cpc",
  "cpm",
  "spend",
  "actions",
  "action_values",
  "date_start",
  "date_stop",
];

// Naming the level adds the dimension columns that are valid at that level.
const INSIGHTS_LEVEL_FIELDS = {
  account: ["account_id", "account_name"],
  campaign: ["account_id", "account_name", "campaign_id", "campaign_name"],
  adset: ["account_id", "account_name", "campaign_id", "campaign_name", "adset_id", "adset_name"],
  ad: ["account_id", "account_name", "campaign_id", "campaign_name", "adset_id", "adset_name", "ad_id", "ad_name"],
};

// Insights columns that are returned as strings but are really numbers.
const NUMERIC_INSIGHTS_FIELDS = new Set([
  "impressions",
  "reach",
  "frequency",
  "clicks",
  "unique_clicks",
  "inline_link_clicks",
  "ctr",
  "unique_ctr",
  "inline_link_click_ctr",
  "cpc",
  "cpm",
  "cpp",
  "cost_per_inline_link_click",
  "spend",
  "social_spend",
  "objective_results",
]);

const insightsFields = (level) => [...(INSIGHTS_LEVEL_FIELDS[level] || []), ...BASE_INSIGHTS_FIELDS];

/** The most calls one batch may hold (Meta's limit). */
const BATCH_MAX = 50;

/** How long one call may take before it is given up. */
const TIMEOUT_MS = 60 * 1000;

/** The first wait before a retry; it doubles with each. */
const RETRY_BASE_MS = 1000;

// The codes that mean Meta refused the call for its rate: nothing was done, so even a write may
// be sent again. 341 is "application limit reached", which Meta documents as temporary.
const RATE_ERROR_CODES = new Set([4, 17, 32, 341, 613]);
const isRateError = (error) => {
  const code = +error?.code;
  return RATE_ERROR_CODES.has(code) || (code >= 80000 && code <= 80014);
};

// Codes worth trying a read again for: the rate codes, and Meta's own passing failures.
const isTransientError = (error) => {
  const code = +error?.code;
  return code === 1 || code === 2 || isRateError(error) || error?.is_transient === true;
};

/**
 * Encode one value for the Graph API query string. Arrays of scalars become
 * comma separated lists (fields, breakdowns); anything else structured -
 * time_range, filtering - becomes JSON, which is what Meta expects.
 */
const queryValue = (v) => {
  if (v === null || typeof v === "undefined") return null;
  // An empty list is sent as one: Meta requires `special_ad_categories=[]` on a new campaign.
  if (Array.isArray(v) && !v.length) return "[]";
  if (Array.isArray(v))
    return v.every((e) => typeof e === "string" || typeof e === "number") ? v.join(",") : JSON.stringify(v);
  if (v instanceof Date) return v.toISOString();
  if (typeof v === "object") return JSON.stringify(v);
  if (typeof v === "boolean") return v ? "true" : "false";
  return String(v);
};

const toQueryString = (q) =>
  Object.entries(q || {})
    .map(([k, v]) => [k, queryValue(v)])
    .filter(([, v]) => v !== null && v !== "")
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
    .join("&");

/** Ad account ids are addressed as act_<id> in the Graph API */
const actId = (accountId) => {
  const s = `${accountId}`.trim();
  return s.startsWith("act_") ? s : `act_${s}`;
};

const appSecretProof = (access_token, app_secret) =>
  crypto.createHmac("sha256", app_secret).update(access_token).digest("hex");

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * A connection: everything a call needs, from the module's settings (as `settingsOf` gives them)
 * and one access token. `extra` may carry `fetch`, `sleep`, `now`, `limiter`, `changes` (the
 * change log writes go through), `max_retries`, `retry_base_ms`, `max_wait_ms`, `timeout_ms`,
 * `max_pages`, `page_delay` and `log` (a function given lines without secrets).
 */
const connection = (settings, access_token, extra = {}) => ({
  graph_base_url: settings.graph_base_url,
  video_base_url: settings.video_base_url,
  api_version: settings.api_version || API_VERSION,
  app_id: settings.app_id || "",
  app_secret: settings.app_secret || "",
  appsecret_proof: settings.appsecret_proof !== false,
  access_token: access_token || "",
  ...extra,
});

/** The connection's secrets, longest first, for scrubbing. */
const secretsOf = (cfg, more = []) =>
  [cfg?.access_token, cfg?.app_secret, ...more]
    .filter((s) => typeof s === "string" && s.length >= 4)
    .sort((a, b) => b.length - a.length);

/** A text with every secret of the connection replaced. */
const scrub = (text, cfg, more = []) => {
  let out = String(text ?? "");
  for (const s of secretsOf(cfg, more)) out = out.split(s).join("[hidden]");
  return out;
};

/**
 * An error Meta answered with. The message puts what Meta says to a person first
 * (`error_user_title: error_user_msg`), then its own message when that says more, then the codes.
 */
class MetaError extends Error {
  constructor(error, status, cfg, more) {
    const e = error && typeof error === "object" ? error : {};
    const said = [e.error_user_title, e.error_user_msg].filter(Boolean).join(": ");
    const plain = e.message || (said ? "" : "unknown error");
    const bits = [`code ${e.code ?? "?"}`];
    if (e.error_subcode) bits.push(`subcode ${e.error_subcode}`);
    if (e.fbtrace_id) bits.push(`fbtrace_id ${e.fbtrace_id}`);
    const lead = said && plain && !said.includes(plain) ? `${said} (${plain})` : said || plain;
    super(scrub(`${lead} [Meta error ${bits.join(", ")}]`, cfg, more));
    this.name = "MetaError";
    this.status = status;
    this.code = e.code;
    this.error_subcode = e.error_subcode;
    this.type = e.type;
    this.error_user_title = e.error_user_title ? scrub(e.error_user_title, cfg, more) : undefined;
    this.error_user_msg = e.error_user_msg ? scrub(e.error_user_msg, cfg, more) : undefined;
    this.fbtrace_id = e.fbtrace_id;
    this.is_transient = e.is_transient === true;
    this.transient = isTransientError(e);
    this.rate = isRateError(e);
    // What Meta said about each field it objects to (validate_only, MA6.4).
    if (e.error_data !== undefined) this.error_data = e.error_data;
  }
}

/** Something other than Meta's error went wrong: no answer, or an answer that is not JSON. */
const failure = (message, cfg, props = {}, more) =>
  Object.assign(new Error(scrub(`Meta: ${message}`, cfg, more)), { name: "GraphFailure" }, props);

const baseOf = (cfg, host) => (host === "video" ? cfg?.video_base_url : cfg?.graph_base_url) || "https://graph.facebook.com";

/**
 * The address of a call. A path is put under the connection's version; a whole address (Meta's
 * `paging.next`) is taken only on the connection's own host, without the token Meta writes into
 * it, since the token goes in a header.
 */
const apiUrl = (path, cfg, host) => {
  const base = baseOf(cfg, host);
  if (/^https?:\/\//.test(path)) {
    const url = new URL(path);
    if (url.origin !== new URL(base).origin) throw failure(`refused to send a call to ${url.origin}, which is not the Graph API`, cfg);
    url.searchParams.delete("access_token");
    url.searchParams.delete("appsecret_proof");
    return url.toString();
  }
  const version = cfg?.api_version || API_VERSION;
  return `${base}/${version}${path.startsWith("/") ? path : `/${path}`}`;
};

const addQuery = (url, qs) => (qs ? `${url}${url.includes("?") ? "&" : "?"}${qs}` : url);

const reasonOf = (e) => e?.cause?.code || e?.cause?.message || e?.message || String(e);

/** A multipart body: the parameters as text parts, then the files. */
const multipartBody = (params, files) => {
  const data = new FormData();
  for (const [k, v] of Object.entries(params)) {
    const value = queryValue(v);
    if (value !== null) data.append(k, value);
  }
  for (const [name, file] of Object.entries(files)) {
    data.append(name, new Blob([file.data], { type: file.contentType || "application/octet-stream" }), file.filename || name);
  }
  return data;
};

/**
 * The single point through which every request to Meta goes.
 *
 * opts: { method, query, form (a POST's parameters), files (parts of a multipart POST: `{ name:
 * { data (bytes), filename, contentType } }`, sent with the form's parameters), host ("video"),
 * account (the ad account the call counts against; found in the path when it is /act_<id>), auth
 * (another token to send, e.g. a page's or the app's), proof (false: no appsecret_proof), noAuth,
 * read (a POST that changes nothing, retried as a read), retry (false: never retry),
 * headers (true: answer { json, headers }) }
 */
const graphFetch = async (path, opts = {}, cfg = {}) => {
  const { method = "GET", query, form, host, noAuth } = opts;
  const token = noAuth ? null : opts.auth || cfg.access_token || null;
  const more = [opts.auth, ...(opts.secrets || [])];
  const fetchFn = cfg.fetch || fetch;
  const sleep = cfg.sleep || defaultSleep;
  const now = cfg.now || (() => Date.now());
  const limiter = cfg.limiter || ratelimit.shared;
  const account = opts.account ?? ratelimit.accountOfPath(path);
  // A POST that only reads (a batch, an insights job) is retried as a read.
  const write = method !== "GET" && !opts.read;

  const params = { ...(query || {}) };
  const body = form || opts.files ? { ...(form || {}) } : null;
  if (token && opts.proof !== false && cfg.appsecret_proof && cfg.app_secret)
    (body || params).appsecret_proof = appSecretProof(token, cfg.app_secret);

  const fullUrl = addQuery(apiUrl(path, cfg, host), toQueryString(params));
  const headers = { Accept: "application/json" };
  if (token) headers.Authorization = `Bearer ${token}`;
  // A multipart body sets its own type, with its boundary.
  const multipart = body && opts.files ? multipartBody(body, opts.files) : null;
  if (body && !multipart) headers["Content-Type"] = "application/x-www-form-urlencoded";
  const where = `${method} ${String(path).split("?")[0].replace(/^https?:\/\/[^/]+/, "")}`;

  const maxRetries = opts.retry === false ? 0 : typeof cfg.max_retries === "number" ? cfg.max_retries : 3;
  const retryBase = cfg.retry_base_ms ?? RETRY_BASE_MS;
  let attempt = 0;
  const again = async () => {
    attempt += 1;
    await sleep(retryBase * Math.pow(2, attempt - 1));
  };

  for (;;) {
    await limiter.before(account, { now, sleep, max_wait_ms: cfg.max_wait_ms });
    if (cfg.log) cfg.log(`Meta ${where}`);
    let response;
    try {
      response = await fetchFn(fullUrl, {
        method,
        headers,
        body: multipart || (body ? toQueryString(body) : undefined),
        signal: AbortSignal.timeout(cfg.timeout_ms || TIMEOUT_MS),
      });
    } catch (e) {
      // A write may have been done although no answer came: never sent twice.
      if (!write && attempt < maxRetries) {
        await again();
        continue;
      }
      throw failure(`no answer to ${where}: ${reasonOf(e)}`, cfg, { unanswered: true, transient: true }, more);
    }
    limiter.record(account, response.headers, now());
    const text = await response.text();
    let json;
    try {
      json = JSON.parse(text);
    } catch {
      if (!write && response.status >= 500 && attempt < maxRetries) {
        await again();
        continue;
      }
      throw failure(`not a JSON answer to ${where} (HTTP ${response.status})`, cfg, { status: response.status, transient: response.status >= 500 }, more);
    }
    if (json && json.error) {
      const error = new MetaError(json.error, response.status, cfg, more);
      if (error.rate) limiter.refused(account, +json.error.code, now());
      if (attempt < maxRetries && (write ? error.rate : error.transient)) {
        await again();
        continue;
      }
      throw error;
    }
    return opts.headers ? { json, headers: response.headers } : json;
  }
};

/**
 * Follow the cursor pagination on an edge and return the concatenated rows.
 * Stops after max_pages pages (10 unless the call or the connection says) so a
 * mistaken call cannot walk a whole account's history.
 */
const getAllPages = async (path, query, cfg = {}, opts = {}) => {
  const maxPages = opts.max_pages || cfg.max_pages || 10;
  const sleep = cfg.sleep || defaultSleep;
  const account = opts.account ?? ratelimit.accountOfPath(path);
  let json = await graphFetch(path, { query, account }, cfg);
  const rows = [...(json?.data || [])];
  let pages = 1;
  while (json?.paging?.next && pages < maxPages) {
    if (cfg.page_delay) await sleep(cfg.page_delay);
    json = await graphFetch(json.paging.next, { account }, cfg);
    rows.push(...(json?.data || []));
    pages += 1;
  }
  return rows;
};

const withFields = (query, kind) => {
  const q = { ...(query || {}) };
  if (!q.fields && DEFAULT_FIELDS[kind]) q.fields = DEFAULT_FIELDS[kind];
  return q;
};

const withInsightsFields = (query) => {
  const q = { ...(query || {}) };
  if (!q.fields) q.fields = insightsFields(q.level);
  return q;
};

//
// Batches (MA1.4)
//

/** One request of a batch: `{ path, query }`, relative to the version. */
const relativeUrl = ({ path, query }) => addQuery(String(path).replace(/^\//, ""), toQueryString(query));

/**
 * Many reads in as few calls as Meta allows (50 a call). Answers come back in the order asked,
 * each `{ ok: true, body }` or `{ ok: false, error }`: one object's error does not fail the rest.
 * An answer Meta did not give (a timeout inside the batch) or a transient error is asked again in
 * a later batch, up to the connection's retries. Writes do not go in batches: each one is a
 * logged change of its own (`post`, `del`).
 */
const batch = async (requests, cfg = {}, opts = {}) => {
  for (const r of requests) {
    if ((r.method || "GET").toUpperCase() !== "GET") throw failure("a batch holds reads only; a write goes through post or del", cfg);
  }
  const results = new Array(requests.length);
  const maxRetries = typeof cfg.max_retries === "number" ? cfg.max_retries : 3;
  const sleep = cfg.sleep || defaultSleep;
  let pending = requests.map((_, i) => i);
  for (let attempt = 0; pending.length; attempt++) {
    if (attempt > 0) await sleep((cfg.retry_base_ms ?? RETRY_BASE_MS) * Math.pow(2, attempt - 1));
    const retry = [];
    for (let i = 0; i < pending.length; i += BATCH_MAX) {
      const chunk = pending.slice(i, i + BATCH_MAX);
      const answers = await graphFetch(
        "/",
        {
          method: "POST",
          read: true,
          account: opts.account,
          form: {
            batch: JSON.stringify(chunk.map((k) => ({ method: "GET", relative_url: relativeUrl(requests[k]) }))),
            include_headers: false,
          },
        },
        cfg,
      );
      chunk.forEach((k, j) => {
        const answer = Array.isArray(answers) ? answers[j] : null;
        let result;
        if (!answer) {
          result = { ok: false, error: failure(`no answer to ${requests[k].path} in a batch`, cfg, { transient: true }) };
        } else {
          let body;
          try {
            body = JSON.parse(answer.body);
          } catch {
            body = null;
          }
          if (answer.code === 200 && body && !body.error) result = { ok: true, body };
          else if (body?.error) result = { ok: false, error: new MetaError(body.error, answer.code, cfg) };
          else result = { ok: false, error: failure(`not a JSON answer to ${requests[k].path} in a batch (HTTP ${answer.code})`, cfg, { status: answer.code, transient: answer.code >= 500 }) };
        }
        results[k] = result;
        if (!result.ok && result.error.transient && attempt < maxRetries) retry.push(k);
      });
    }
    pending = retry;
  }
  return results;
};

/** Many objects by id, in batches: `{ id: { ok, body | error } }`. */
const getObjects = async (ids, query, cfg, opts) => {
  const unique = [...new Set(ids.map(String))];
  const answers = await batch(
    unique.map((id) => ({ path: `/${id}`, query })),
    cfg,
    opts,
  );
  return Object.fromEntries(unique.map((id, i) => [id, answers[i]]));
};

//
// Writes (MA1.5)
//

// Parameters never written to the change log, whatever a caller passes.
const SECRET_PARAMS = new Set(["access_token", "appsecret_proof", "client_secret", "fb_exchange_token", "input_token"]);
const redact = (params) => Object.fromEntries(Object.entries(params || {}).filter(([k]) => !SECRET_PARAMS.has(k)));

const errorSummary = (e) => ({
  message: e.message,
  code: e.code,
  error_subcode: e.error_subcode,
  error_user_title: e.error_user_title,
  error_user_msg: e.error_user_msg,
  fbtrace_id: e.fbtrace_id,
});

/**
 * One write to Meta. With `validate_only`, Meta checks it and does nothing
 * (`execution_options=["validate_only"]`), and nothing is logged. Otherwise the connection's
 * change log (`cfg.changes`, the module's `ma_changes`) is given the change with
 * `begin(change)` before it is sent, and `end(handle, outcome)` after: `{ ok: true, response }`,
 * or `{ ok: false, outcome: "refused" | "unknown", error }`, where "unknown" means no answer came
 * and the write may have been done. With no change log, a write is refused before Meta is called.
 *
 * opts: { validate_only, account, object (what it is about, for the log), who, before and after (what
 * the object was and becomes, for a change to one that exists), host }
 */
const write = async (method, path, params, cfg, opts = {}) => {
  const form = { ...(params || {}) };
  for (const k of SECRET_PARAMS) delete form[k];
  if (opts.validate_only) {
    // A JSON list, not the comma separated kind Meta takes for fields.
    form.execution_options = JSON.stringify(["validate_only"]);
    return await graphFetch(path, { method, form, account: opts.account, host: opts.host }, cfg);
  }
  const log = cfg.changes;
  if (!log || typeof log.begin !== "function" || typeof log.end !== "function")
    throw failure(`${method} ${path} was not sent: every write to Meta must go through the change log`, cfg);
  const account = opts.account ?? ratelimit.accountOfPath(path);
  const handle = await log.begin({
    method,
    path,
    params: redact(form),
    account: account ? actId(account) : null,
    object: opts.object ?? null,
    who: opts.who ?? null,
    before: opts.before ?? null,
    after: opts.after ?? null,
  });
  let response;
  try {
    response = await graphFetch(path, { method, form, account, host: opts.host }, cfg);
  } catch (e) {
    await log.end(handle, { ok: false, outcome: e instanceof MetaError ? "refused" : "unknown", error: errorSummary(e) });
    throw e;
  }
  await log.end(handle, { ok: true, response });
  return response;
};

/** Create or change an object: `POST path` with `params`. */
const post = (path, params, cfg, opts) => write("POST", path, params, cfg, opts);

/** Delete an object: `DELETE path`. */
const del = (path, cfg, opts) => write("DELETE", path, {}, cfg, opts);

//
// Media (MA5)
//

/**
 * Upload a picture to an ad account's library: `POST /act_<id>/adimages` with its bytes. Answers
 * `{ hash, url, width, height }`. A write, so it goes through the change log; the bytes are kept
 * there as their length only.
 */
const uploadImage = async (accountId, bytes, name, cfg, opts = {}) => {
  const json = await post(
    `/${actId(accountId)}/adimages`,
    { bytes: Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64"), name },
    cfg,
    { account: accountId, ...opts },
  );
  const image = Object.values(json?.images || {})[0];
  if (!image?.hash) throw failure(`no image hash in the answer to the upload of ${name}`, cfg);
  return image;
};

/**
 * A film's chunked upload (Meta's "resumable" upload to `/act_<id>/advideos`, on the video host).
 * `start` opens a session for `file_size` bytes and answers `{ video_id, upload_session_id,
 * start_offset, end_offset }`: the part Meta wants first. Logged as a change: it makes the video.
 */
const startVideoUpload = async (accountId, fileSize, cfg, opts = {}) =>
  await post(`/${actId(accountId)}/advideos`, { upload_phase: "start", file_size: fileSize }, cfg, { account: accountId, host: "video", ...opts });

/**
 * Send one part of the film, the bytes from `startOffset`: answers the next part Meta wants,
 * `{ start_offset, end_offset }`, both the file's size when it has it all. Not a change of its own
 * (its session's start is), and never retried here: the caller decides, since Meta may say where
 * to go on from.
 */
const transferVideoChunk = async (accountId, session, startOffset, chunk, cfg) =>
  await graphFetch(
    `/${actId(accountId)}/advideos`,
    {
      method: "POST",
      host: "video",
      account: accountId,
      retry: false,
      form: { upload_phase: "transfer", upload_session_id: session, start_offset: startOffset },
      files: { video_file_chunk: { data: chunk, filename: "chunk", contentType: "application/octet-stream" } },
    },
    cfg,
  );

/** Close the session, so Meta processes the film. Logged as a change. */
const finishVideoUpload = async (accountId, session, title, cfg, opts = {}) =>
  await post(`/${actId(accountId)}/advideos`, { upload_phase: "finish", upload_session_id: session, title }, cfg, { account: accountId, host: "video", ...opts });

/** What Meta has done with an uploaded film: its status, length and the stills it made. */
const VIDEO_STATUS_FIELDS = "id,status,length,picture,thumbnails{uri,width,height,is_preferred}";

//
// Accounts and businesses
//

const getMe = async (query, cfg) => await graphFetch("/me", { query: { fields: "id,name", ...(query || {}) } }, cfg);

const getAdAccounts = async (query, cfg) => await getAllPages("/me/adaccounts", withFields(query, "adaccount"), cfg);

const getAdAccount = async (accountId, query, cfg) =>
  await graphFetch(`/${actId(accountId)}`, { query: withFields(query, "adaccount") }, cfg);

const getBusinesses = async (query, cfg) => await getAllPages("/me/businesses", withFields(query, "business"), cfg);

const getBusinessAdAccounts = async (businessId, query, cfg) =>
  await getAllPages(`/${businessId}/owned_ad_accounts`, withFields(query, "adaccount"), cfg);

//
// Campaigns, ad sets, ads and creatives
//

const getCampaigns = async (accountId, query, cfg) =>
  await getAllPages(`/${actId(accountId)}/campaigns`, withFields(query, "campaign"), cfg);

const getCampaign = async (campaignId, query, cfg) =>
  await graphFetch(`/${campaignId}`, { query: withFields(query, "campaign") }, cfg);

const getAdSets = async (accountId, query, cfg) =>
  await getAllPages(`/${actId(accountId)}/adsets`, withFields(query, "adset"), cfg);

const getCampaignAdSets = async (campaignId, query, cfg) =>
  await getAllPages(`/${campaignId}/adsets`, withFields(query, "adset"), cfg);

const getAdSet = async (adSetId, query, cfg) => await graphFetch(`/${adSetId}`, { query: withFields(query, "adset") }, cfg);

const getAds = async (accountId, query, cfg) => await getAllPages(`/${actId(accountId)}/ads`, withFields(query, "ad"), cfg);

const getCampaignAds = async (campaignId, query, cfg) => await getAllPages(`/${campaignId}/ads`, withFields(query, "ad"), cfg);

const getAdSetAds = async (adSetId, query, cfg) => await getAllPages(`/${adSetId}/ads`, withFields(query, "ad"), cfg);

const getAd = async (adId, query, cfg) => await graphFetch(`/${adId}`, { query: withFields(query, "ad") }, cfg);

const getAdCreatives = async (accountId, query, cfg) =>
  await getAllPages(`/${actId(accountId)}/adcreatives`, withFields(query, "adcreative"), cfg);

const getAdCreative = async (creativeId, query, cfg) =>
  await graphFetch(`/${creativeId}`, { query: withFields(query, "adcreative") }, cfg);

/** Rendered HTML preview of an ad, as an iframe snippet */
const getAdPreview = async (adId, adFormat, cfg) => {
  const json = await graphFetch(`/${adId}/previews`, { query: { ad_format: adFormat || "DESKTOP_FEED_STANDARD" } }, cfg);
  return json?.data?.[0]?.body || "";
};

//
// Insights
//

const getInsights = async (objectId, query, cfg, opts) =>
  await getAllPages(`/${objectId}/insights`, withInsightsFields(query), cfg, opts);

/** Kick off an asynchronous insights job, returns { report_run_id }. Creates nothing at Meta's
 * that lasts, so it is a read, and not a change to log. */
const startInsightsReport = async (objectId, query, cfg) =>
  await graphFetch(`/${objectId}/insights`, { method: "POST", read: true, form: withInsightsFields(query) }, cfg);

const getReportRun = async (reportRunId, cfg) =>
  await graphFetch(`/${reportRunId}`, { query: { fields: "id,async_status,async_percent_completion,date_start,date_stop" } }, cfg);

const getReportRunInsights = async (reportRunId, query, cfg, opts) =>
  await getAllPages(`/${reportRunId}/insights`, query, cfg, opts);

/**
 * The full asynchronous insights flow: submit the job, poll it to completion
 * and read the results. Use this for large reports that time out when read
 * synchronously.
 */
const getInsightsAsync = async (objectId, query, cfg, opts = {}) => {
  const sleep = cfg.sleep || defaultSleep;
  const now = cfg.now || (() => Date.now());
  const pollInterval = opts.poll_interval_ms || 5000;
  const timeout = opts.timeout_ms || 10 * 60 * 1000;
  const { report_run_id } = await startInsightsReport(objectId, query, cfg);
  if (!report_run_id) throw failure("no report_run_id returned", cfg);
  const startedAt = now();
  for (;;) {
    const run = await getReportRun(report_run_id, cfg);
    if (run?.async_status === "Job Completed") break;
    if (["Job Failed", "Job Skipped"].includes(run?.async_status))
      throw failure(`insights job ${run.async_status} (${report_run_id})`, cfg);
    if (now() - startedAt > timeout) throw failure(`insights job timed out (${report_run_id})`, cfg);
    await sleep(pollInterval);
  }
  return await getReportRunInsights(report_run_id, {}, cfg, opts);
};

//
// Tokens
//

const needApp = (cfg, what) => {
  if (!cfg.app_id || !cfg.app_secret) throw failure(`${what} needs the app id and app secret in the module's settings`, cfg);
};

/**
 * Exchange the connection's short lived (or expiring) user token for a long
 * lived one: `{ access_token, token_type, expires_in }`. A system user token
 * needs no exchange.
 */
const exchangeLongLivedToken = async (cfg) => {
  needApp(cfg, "exchanging a token");
  return await graphFetch(
    "/oauth/access_token",
    {
      noAuth: true,
      query: {
        grant_type: "fb_exchange_token",
        client_id: cfg.app_id,
        client_secret: cfg.app_secret,
        fb_exchange_token: cfg.access_token,
      },
    },
    cfg,
  );
};

/**
 * Inspect a token (the connection's, unless another is given): which app it
 * belongs to, when it and its data access expire, its scopes. Asked with the
 * app's own token, in the header.
 */
const debugToken = async (cfg, token) => {
  needApp(cfg, "checking a token");
  const input = token || cfg.access_token;
  const json = await graphFetch(
    "/debug_token",
    { query: { input_token: input }, auth: `${cfg.app_id}|${cfg.app_secret}`, proof: false, secrets: [input] },
    cfg,
  );
  return json?.data || json;
};

module.exports = {
  DEFAULT_FIELDS,
  BASE_INSIGHTS_FIELDS,
  INSIGHTS_LEVEL_FIELDS,
  NUMERIC_INSIGHTS_FIELDS,
  BATCH_MAX,
  MetaError,
  insightsFields,
  queryValue,
  toQueryString,
  actId,
  appSecretProof,
  isTransientError,
  isRateError,
  connection,
  scrub,
  graphFetch,
  getAllPages,
  batch,
  getObjects,
  post,
  del,
  uploadImage,
  startVideoUpload,
  transferVideoChunk,
  finishVideoUpload,
  VIDEO_STATUS_FIELDS,
  getMe,
  getAdAccounts,
  getAdAccount,
  getBusinesses,
  getBusinessAdAccounts,
  getCampaigns,
  getCampaign,
  getAdSets,
  getCampaignAdSets,
  getAdSet,
  getAds,
  getCampaignAds,
  getAdSetAds,
  getAd,
  getAdCreatives,
  getAdCreative,
  getAdPreview,
  getInsights,
  startInsightsReport,
  getReportRun,
  getReportRunInsights,
  getInsightsAsync,
  exchangeLongLivedToken,
  debugToken,
};
