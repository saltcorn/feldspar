// **Meta's Conversions API** (TODO-web-analytics WA4): the adapter (`adapters.js`) that sends
// conversions and funnel events to a Meta dataset.
//
// A destination needs, in `settings`, `dataset_id` (and, for test conversions, `test_event_code`),
// and as `credentials` the access token: the token alone, or `{ "access_token": "…" }`.
//
// - **An event** carries what Meta matches a person with: the address, the user agent and Meta's
//   two browser ids as they are; email, phone and our user id only as SHA-256 (hashed when the
//   conversion was recorded). Meta requires the page's address and the user agent of a website
//   event, so a conversion without either is not sent.
// - **A batch** Meta rejects is sent again in halves until the event it objects to is found. Meta
//   keeps the valid events of a rejected batch, and `event_id` makes sending one twice harmless.
// - **What the admin must fix** (no dataset, a bad or expired token, no permission) is thrown with
//   `problem`: the delivery service shows it on the destination and tries again in an hour.
// - The token goes in a header, so it is in no URL and in no log.

"use strict";

/** The Graph API version, introduced on 4 November 2026. Meta supports a version for about two
 * years and then refuses it: move to a newer one before November 2028 (docs/OPERATIONS.md). */
const API_VERSION = "v27.0";

const BASE_URL = "https://graph.facebook.com";

/** How long one call may take. */
const TIMEOUT_MS = 30 * 1000;

/** The most calls one batch may take while it is halved. What is left then waits for a retry. */
const MAX_CALLS = 60;

/** How long to wait at a rate limit when Meta does not say, in seconds; and at most. */
const RATE_LIMIT_S = 300;
const RATE_LIMIT_MAX_S = 3600;

/** Meta's error codes that mean "too many calls", beside 80000–80014. */
const RATE_CODES = new Set([4, 17, 32, 341, 613]);

/** What an event may be matched with, and how to have more of each (WA4.5). */
const INPUTS = [
  { key: "fbc", label: "Meta click id (fbc)", advice: "Send visitors from ads straight to a page with the page script on: a redirect that drops the URL's fbclid loses the click." },
  { key: "fbp", label: "Browser id (fbp)", advice: "Make sure the order keeps its visitor (a visitor field with default =visitor()), so the conversion finds the browser it came from." },
  { key: "ip_ua", label: "Address and user agent", advice: "Both come from the visitor's last page view. They are missing when a conversion has no visitor." },
  { key: "em", label: "Hashed email", advice: "Give Record conversion the Email field, or record conversions of signed-in users." },
];

const text = (value) => (typeof value === "string" ? value.trim() : "");

/** An error only the admin can fix. */
function problem(message) {
  return Object.assign(new Error(message), { problem: true });
}

/** A destination's dataset id and token, or the problem with them. */
function accountOf(destination) {
  const raw = (destination.settings || {}).dataset_id;
  // A long id written as a JSON number may have been rounded already.
  if (typeof raw === "number" && !Number.isSafeInteger(raw)) throw problem("the dataset_id is too long for a number: write it in quotes");
  const dataset = raw === undefined || raw === null ? "" : String(raw).trim();
  if (!dataset) throw problem('the settings have no dataset_id: {"dataset_id": "1234567890"}');
  if (!/^\d+$/.test(dataset)) throw problem("the dataset_id must be digits only");
  const token = text((destination.credentials || {}).access_token);
  if (!token) throw problem("the credentials have no access token");
  if (!/^[\x21-\x7e]+$/.test(token)) throw problem("the access token has characters a token cannot have");
  return { dataset, token };
}

/** Which of INPUTS an event's user data has. */
function matchedOf(user) {
  const has = { fbc: user.fbc, fbp: user.fbp, ip_ua: user.client_ip_address && user.client_user_agent, em: user.em, ph: user.ph, external_id: user.external_id };
  return Object.keys(has).filter((k) => has[k]);
}

/** The event of one item, or `{ error }` for one Meta would not take. */
function eventOf({ conversion, mapping, limited }) {
  const name = text(mapping.platform_event);
  if (!name) return { error: "its mapping names no Meta event" };
  if (!conversion.url) return { error: "not sent: Meta needs the address of the page, and it is not known" };
  if (!conversion.user_agent) return { error: "not sent: Meta needs the visitor's user agent, and it is not known" };
  const source = conversion.source || {};
  const click = (source.clicks || {}).meta;
  const hashed = (conversion.hashed || {}).meta || {};
  const user = { client_user_agent: conversion.user_agent };
  if (conversion.ip) user.client_ip_address = conversion.ip;
  // fb.1.<ms>.<fbclid>, its case kept: built when the click was stored (clicks.js).
  if (click && click.fbc) user.fbc = click.fbc;
  if (source.fbp) user.fbp = source.fbp;
  for (const key of ["em", "ph", "external_id"]) if (hashed[key]) user[key] = [hashed[key]];
  const custom = {};
  if (mapping.send_value !== false && conversion.value !== null && conversion.value !== undefined) {
    custom.value = conversion.value;
    if (conversion.currency) custom.currency = conversion.currency;
  }
  if (conversion.order_ref) custom.order_id = conversion.order_ref;
  const event = {
    event_name: name,
    event_time: Math.floor(Date.parse(conversion.created_at) / 1000),
    event_id: String(conversion.id),
    action_source: "website",
    event_source_url: conversion.url,
    user_data: user,
  };
  if (Object.keys(custom).length) event.custom_data = custom;
  // Limited Data Use, with 0 and 0: Meta finds the visitor's state from the address.
  if (limited) Object.assign(event, { data_processing_options: ["LDU"], data_processing_options_country: 0, data_processing_options_state: 0 });
  return { event };
}

/** How long Meta asks to be left alone, in seconds. */
function waitOf(response) {
  const given = Number(response.headers.get("retry-after"));
  let seconds = Number.isFinite(given) && given > 0 ? given : 0;
  // { "<account>": [{ "estimated_time_to_regain_access": <minutes> }] }
  try {
    for (const uses of Object.values(JSON.parse(response.headers.get("x-business-use-case-usage") || "{}"))) {
      for (const use of uses) seconds = Math.max(seconds, (Number(use.estimated_time_to_regain_access) || 0) * 60);
    }
  } catch (_) {
    // Not what it is documented to be: the default, then.
  }
  return Math.min(seconds || RATE_LIMIT_S, RATE_LIMIT_MAX_S);
}

/** Meta's own words for an error. */
function sentence(error, status) {
  const said = [error.message, error.error_user_msg && error.error_user_msg !== error.message ? error.error_user_msg : null].filter(Boolean).join(" ");
  const code = error.code === undefined ? "" : ` (code ${error.code}${error.error_subcode ? `/${error.error_subcode}` : ""})`;
  return `Meta: ${(said || `status ${status}`).slice(0, 500)}${code}`;
}

/** One call with `events`. Answers Meta's answer; throws an error with `problem`, `retryAfter`,
 * or `refused` (Meta objects to the events), or a plain one (try again later). */
async function post(destination, account, events, extra = {}) {
  const base = text(destination.base_url).replace(/\/+$/, "") || BASE_URL;
  const response = await fetch(`${base}/${API_VERSION}/${account.dataset}/events`, {
    method: "POST",
    headers: { authorization: `Bearer ${account.token}`, "content-type": "application/json" },
    body: JSON.stringify({ data: events, ...extra }),
    signal: AbortSignal.timeout(TIMEOUT_MS),
  });
  const body = await response.text();
  let json = {};
  try {
    json = JSON.parse(body) || {};
  } catch (_) {
    // A proxy's page: the status decides.
  }
  if (response.ok && !json.error) return json;
  const error = json.error && typeof json.error === "object" ? json.error : {};
  const code = Number(error.code);
  const message = sentence(error, response.status);
  if (response.status === 429 || RATE_CODES.has(code) || (code >= 80000 && code <= 80014)) {
    throw Object.assign(new Error(message), { retryAfter: waitOf(response) });
  }
  if (code === 190 || code === 102 || response.status === 401) throw problem(`the access token has expired, was revoked or is wrong. ${message}`);
  if (code === 10 || (code >= 200 && code <= 299)) throw problem(`the access token may not send to this dataset. ${message}`);
  if (code === 100 && Number(error.error_subcode) === 33) throw problem(`there is no such dataset, or the access token may not use it. ${message}`);
  if (response.status >= 500 || code === 1 || code === 2 || error.is_transient === true || !json.error) throw new Error(message);
  throw Object.assign(new Error(message), { refused: true });
}

/** Send conversions: one result per item (`adapters.js`). */
async function send({ destination, items }) {
  const account = accountOf(destination);
  const results = new Array(items.length).fill(null);
  const ready = [];
  items.forEach((item, i) => {
    const built = eventOf(item);
    if (built.error) results[i] = { status: "failed", error: built.error };
    else ready.push({ i, event: built.event });
  });
  // Batches still to send; a refused one is put back as its two halves.
  const queue = ready.length ? [ready] : [];
  let calls = 0;
  while (queue.length) {
    const batch = queue.shift();
    let answer;
    try {
      if (calls >= MAX_CALLS) throw new Error("Meta refused other events of the same batch; this one waits for the next attempt");
      calls += 1;
      answer = await post(destination, account, batch.map((b) => b.event));
    } catch (e) {
      if (e.refused && batch.length > 1) {
        const half = Math.ceil(batch.length / 2);
        queue.unshift(batch.slice(0, half), batch.slice(half));
        continue;
      }
      if (e.refused) {
        results[batch[0].i] = { status: "failed", error: e.message };
        continue;
      }
      // Nothing was settled yet: the call failed as a whole.
      if (results.every((r) => r === null)) throw e;
      // Some of it was: what is left is retried, and what was settled stays so.
      const retry = { status: "retry", error: e.message };
      if (e.retryAfter) retry.retryAfter = e.retryAfter;
      if (e.problem) retry.problem = true;
      for (const b of [batch, ...queue].flat()) results[b.i] = retry;
      break;
    }
    for (const b of batch) {
      results[b.i] = {
        status: "sent",
        response: {
          events_received: answer.events_received,
          messages: Array.isArray(answer.messages) && answer.messages.length ? answer.messages : undefined,
          fbtrace_id: answer.fbtrace_id,
          matched: matchedOf(b.event.user_data),
        },
      };
    }
  }
  return results;
}

/** Send a test conversion with the destination's `test_event_code`, which Meta shows in Events
 * Manager and counts nowhere. Answers the sentence to show. */
async function test({ destination, now }) {
  const account = accountOf(destination);
  const code = text((destination.settings || {}).test_event_code);
  if (!code) throw problem("the settings have no test_event_code: copy it from Events Manager → Test events");
  const event = {
    event_name: "Purchase",
    event_time: Math.floor(now / 1000),
    event_id: `test-${now}`,
    action_source: "website",
    event_source_url: "https://example.com/",
    user_data: { client_user_agent: "Mozilla/5.0 (Feldspar test conversion)", client_ip_address: "192.0.2.1" },
    custom_data: { value: 1, currency: "USD", order_id: `test-${now}` },
  };
  const answer = await post(destination, account, [event], { test_event_code: code });
  return `Meta received ${answer.events_received === undefined ? "the test" : `${answer.events_received} test event(s)`}: see Events Manager → Test events`;
}

module.exports = { API_VERSION, MAX_CALLS, INPUTS, batch: 1000, limits: true, inputs: INPUTS, send, test, eventOf };
