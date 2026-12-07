// A fake Google for the module's tests (TODO-google-ads ground rules: no test calls Google): the
// Google Ads API and Google's OAuth token endpoint, on 127.0.0.1, stopped when the test ends.
//
// `fakeGoogleAds(t, options)` answers the API from a list of routes, `[match, reply]`, the first that
// matches winning:
//
// - `match` is a string the request's `METHOD path` must contain (`googleAds:searchStream`,
//   `GET customers:listAccessibleCustomers`), or a function of the request.
// - `reply` is an object or array (sent as JSON, 200), or a function of the request giving one, or
//   `{ status, body, headers }` (a body that is a string is sent as it is), or `{ destroy: true }`
//   (the connection dropped with no answer). `failure(...)` makes Google's error answer.
//
// A request with no route is answered with Google's 404. The token endpoint (`POST /token`) is the
// fake's own: it takes a service account's signed JWT, checking its signature with `KEY`'s public
// half, its claims, and the scope, or a refresh token with the OAuth client's id and secret, and
// issues `ya29.fake-<n>` tokens that live `token_life` seconds, a refresh grant's with the scope
// `refresh_scope`. `expire()` makes Google stop taking every token issued so far, as when one is
// revoked; a request with one is answered 401.
//
// It checks what it is sent, as Google would, and the test fails at its end on any of these
// (`problems`): a path not under the pinned version; an access token anywhere but the
// Authorization header; a `developer-token` header; a `login-customer-id` that is not ten digits; a
// POST without a JSON body.
//
// Every request is in `calls` — `{ method, path, url, headers, body, auth, login }` — in order, and
// `events` holds them interleaved with what a test notes itself (`note`), so a test can see that a
// change was logged before the write reached Google.

import http from "node:http";
import crypto from "node:crypto";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { API_VERSION, settingsOf } = require("../settings.js");
const { connection } = require("../gads.js");
const { Quota } = require("../quota.js");

const { privateKey, publicKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });

/** A service account's key, as Google Cloud gives it (made for the tests). */
export const KEY = Object.freeze({
  type: "service_account",
  project_id: "fake-project",
  private_key_id: "fake-key-id",
  private_key: privateKey.export({ type: "pkcs8", format: "pem" }),
  client_email: "feldspar-ads@fake-project.iam.gserviceaccount.com",
  token_uri: "https://oauth2.googleapis.com/token",
});

export const CLIENT_ID = "1234-fake.apps.googleusercontent.com";
export const CLIENT_SECRET = "GOCSPX-fake-client-secret";
export const REFRESH_TOKEN = "1//fake-refresh-token-for-tests";
export const CUSTOMER = "1234567890";
export const MANAGER = "9876543210";

/** Google's error answer: `failure(400, "INVALID_ARGUMENT", [{ errorCode: { queryError: "…" }, message }], "req-1")`. */
export function failure(status, grpc, errors, requestId = "fake-request-id") {
  return {
    status,
    body: {
      error: {
        code: status,
        message: grpc === "INVALID_ARGUMENT" ? "Request contains an invalid argument." : `Fake ${grpc}`,
        status: grpc,
        details: [{ "@type": `type.googleapis.com/google.ads.googleads.${API_VERSION}.errors.GoogleAdsFailure`, errors, requestId }],
      },
    },
  };
}

const b64json = (part) => JSON.parse(Buffer.from(part, "base64url").toString("utf8"));

export async function fakeGoogleAds(t, { routes = [], token_life = 3600, version = API_VERSION, now = () => Date.now(), refresh_scope = "https://www.googleapis.com/auth/adwords" } = {}) {
  const calls = [];
  const events = [];
  const problems = [];
  const issued = new Map(); // token -> { valid, until }
  const tokenRequests = [];
  let table = routes;
  let n = 0;

  // A refresh grant's answer says what the person allowed (`refresh_scope`); a JWT's says nothing.
  const issue = (scope) => {
    const token = `ya29.fake-${++n}`;
    issued.set(token, { valid: true, until: now() + token_life * 1000 });
    return { status: 200, body: { access_token: token, expires_in: token_life, token_type: "Bearer", ...(scope ? { scope } : {}) } };
  };

  const tokenAnswer = (form) => {
    tokenRequests.push(form);
    if (form.grant_type === "refresh_token") {
      if (form.client_id !== CLIENT_ID || form.client_secret !== CLIENT_SECRET) {
        return { status: 401, body: { error: "invalid_client", error_description: "The OAuth client was not found." } };
      }
      if (form.refresh_token !== REFRESH_TOKEN) return { status: 400, body: { error: "invalid_grant", error_description: "Token has been expired or revoked." } };
      return issue(refresh_scope);
    }
    if (form.grant_type === "urn:ietf:params:oauth:grant-type:jwt-bearer") {
      const [h, c, s] = String(form.assertion || "").split(".");
      const ok = h && c && s && crypto.createVerify("RSA-SHA256").update(`${h}.${c}`).verify(publicKey, Buffer.from(s, "base64url"));
      if (!ok) return { status: 400, body: { error: "invalid_grant", error_description: "Invalid JWT Signature." } };
      const header = b64json(h);
      const claims = b64json(c);
      if (header.alg !== "RS256" || header.kid !== KEY.private_key_id) problems.push(`a JWT header Google would refuse: ${JSON.stringify(header)}`);
      if (claims.iss !== KEY.client_email) problems.push(`a JWT for ${claims.iss}`);
      if (claims.scope !== "https://www.googleapis.com/auth/adwords") problems.push(`a JWT for the scope ${claims.scope}`);
      if (claims.aud !== `${base}/token`) problems.push(`a JWT for the audience ${claims.aud}`);
      if (!(claims.exp > claims.iat && claims.exp - claims.iat <= 3600)) problems.push("a JWT that lives over an hour");
      return issue();
    }
    return { status: 400, body: { error: "unsupported_grant_type" } };
  };

  const answerFor = (req) => {
    const hit = table.find(([match]) => (typeof match === "function" ? match(req) : `${req.method} ${req.path}`.includes(match)));
    if (!hit) return failure(404, "NOT_FOUND", [], "fake-no-route");
    const reply = typeof hit[1] === "function" ? hit[1](req) : hit[1];
    if (reply && typeof reply === "object" && !Array.isArray(reply) && (("status" in reply && "body" in reply) || reply.destroy)) return reply;
    return { status: 200, body: reply };
  };

  const check = (req) => {
    if (!req.path.startsWith(`/${version}/`)) problems.push(`not under ${version}: ${req.method} ${req.path}`);
    if (/ya29\.|access_token/.test(req.url)) problems.push(`a token in an address: ${req.url}`);
    if (req.headers["developer-token"] !== undefined) problems.push(`a developer-token header: ${req.path}`);
    if (req.login !== undefined && !/^\d{10}$/.test(req.login)) problems.push(`a login-customer-id Google would refuse: ${req.login}`);
    if (req.method === "POST" && !/^application\/json/.test(req.headers["content-type"] || "")) problems.push(`a POST that is not JSON: ${req.path}`);
    for (const [name, value] of Object.entries(req.headers)) {
      if (name !== "authorization" && /ya29\./.test(String(value))) problems.push(`a token in the header ${name}`);
    }
  };

  const server = http.createServer((hreq, res) => {
    const chunks = [];
    hreq.on("data", (c) => chunks.push(c));
    hreq.on("end", () => {
      const raw = Buffer.concat(chunks).toString("utf8");
      const u = new URL(hreq.url, "http://fake");
      const send = ({ status, body, headers = {}, destroy }) => {
        if (destroy) return hreq.socket.destroy();
        const text = typeof body === "string" ? body : JSON.stringify(body);
        res.writeHead(status, { "content-type": typeof body === "string" ? "text/html" : "application/json", ...headers });
        res.end(text);
      };
      if (hreq.method === "POST" && u.pathname === "/token") {
        events.push("POST /token");
        return send(tokenAnswer(Object.fromEntries(new URLSearchParams(raw))));
      }
      let body;
      try {
        body = raw ? JSON.parse(raw) : undefined;
      } catch {
        body = raw;
      }
      const req = {
        method: hreq.method,
        path: u.pathname,
        url: hreq.url,
        headers: hreq.headers,
        body,
        auth: hreq.headers.authorization,
        login: hreq.headers["login-customer-id"],
      };
      calls.push(req);
      events.push(`${req.method} ${req.path}`);
      check(req);
      const token = String(req.auth || "").replace(/^Bearer /, "");
      const known = issued.get(token);
      if (!known || !known.valid || known.until <= now()) {
        return send(
          failure(401, "UNAUTHENTICATED", [{ errorCode: { authenticationError: known ? "OAUTH_TOKEN_EXPIRED" : "OAUTH_TOKEN_INVALID" }, message: `Fake: the token ${token} is not valid.` }]),
        );
      }
      send(answerFor(req));
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;

  t.after(async () => {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
    assert.deepEqual(problems, [], "the fake Google noticed requests Google would refuse");
  });

  /** The module's settings, pointed at the fake. */
  const settings = (more = {}) => settingsOf({ api_base_url: base, token_url: `${base}/token`, access_level: "standard", ...more });

  return {
    base,
    calls,
    events,
    problems,
    tokenRequests,
    settings,
    /** A connection to the fake, with a quota of its own and no real waiting: `slept` holds the waits. */
    cfg(extra = {}, { credentials = KEY, settings: more = {} } = {}) {
      const slept = [];
      const cfg = connection(settings(more), credentials, {
        quota: new Quota(),
        sleep: async (ms) => {
          slept.push(ms);
        },
        retry_base_ms: 10,
        random: () => 1,
        ...extra,
      });
      cfg.slept = slept;
      return cfg;
    },
    route(more) {
      table = [...more, ...table];
    },
    routes(next) {
      table = next;
    },
    note(event) {
      events.push(event);
    },
    expire() {
      for (const entry of issued.values()) entry.valid = false;
    },
  };
}
