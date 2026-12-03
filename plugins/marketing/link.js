// **One call to a property** over its marketing link (TODO-web-analytics WA10.1).
//
// An error says whether trying again may help:
// - `offline`: the property was not reached, or is too busy. Try again later;
// - `denied`: the token or a permission. The property's row says so, and the admin must act;
// - neither: the property refuses this very request, and would again.

"use strict";

const TIMEOUT_MS = 60 * 1000;

/** The largest answer read. */
const MAX_BYTES = 64 * 1024 * 1024;

const PREFIX = "/_feldspar/marketing/v1";

const failure = (message, what) => Object.assign(new Error(message), what);

/** A property's address: https, or plain http to this machine. */
function originOf(address) {
  let url;
  try {
    url = new URL(String(address || "").trim());
  } catch (_) {
    throw failure("the address is not one: write it as https://admin.example.com", { denied: true });
  }
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) || url.hostname.endsWith(".localhost");
  if (url.protocol !== "https:" && !(url.protocol === "http:" && local)) {
    throw failure("the address must begin with https://, so the token is not sent in the open", { denied: true });
  }
  return url.origin;
}

/** Call `property`. Answers the JSON body. */
async function call(property, method, path, body, { fetch = globalThis.fetch } = {}) {
  const origin = originOf(property.address);
  const token = String(property.token || "").trim();
  if (!/^fsmk_[\x21-\x7e]+$/.test(token)) {
    throw failure("the link token is missing, or is not one: it begins with fsmk_", { denied: true });
  }
  let response;
  let text;
  try {
    response = await fetch(`${origin}${PREFIX}${path}`, {
      method,
      headers: { authorization: `Bearer ${token}`, ...(body ? { "content-type": "application/json" } : {}) },
      ...(body ? { body: JSON.stringify(body) } : {}),
      // A redirect would take the token elsewhere.
      redirect: "error",
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    text = await response.text();
  } catch (e) {
    const reason = (e && e.cause && e.cause.message) || (e && e.message) || String(e);
    throw failure(`it could not be reached: ${reason}`, { offline: true });
  }
  if (text.length > MAX_BYTES) throw failure("its answer is too large", { offline: true });
  let answer = null;
  try {
    answer = JSON.parse(text);
  } catch (_) {
    // Not JSON: perhaps a proxy's page.
  }
  if (response.ok && answer) return answer;
  const said = answer && typeof answer.error === "string" ? answer.error : `it answered ${response.status}`;
  if (response.status === 401 || response.status === 403) throw failure(said, { denied: true });
  if (response.status === 429 || response.status >= 500 || !answer) throw failure(said, { offline: true });
  throw failure(said, {});
}

module.exports = { call, originOf };
