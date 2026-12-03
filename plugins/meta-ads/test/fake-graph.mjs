// A fake Graph API server for the module's tests (TODO-meta-ads ground rules: no test calls Meta).
//
// `fakeGraph(t, options)` starts one on 127.0.0.1 and stops it when the test ends. It answers from
// a list of routes, `[match, reply]`, the first that matches winning:
//
// - `match` is a string the request's path and query must contain (`/act_9/adimages`,
//   `ad_format=INSTAGRAM_STANDARD`), or a function of the request.
// - `reply` is an object (sent as JSON), a string (sent as it is: a preview page), or a function
//   of the request giving either, or `{ status, body, headers }`, `{ destroy: true }` (the
//   connection dropped with no answer), or `null` for no answer inside a batch, as when Meta times
//   one out. The batch call itself is matched as its URL with `#batch` added, for its headers.
//
// A request with no route is Meta's "unknown path" error. Batches (`POST /<version>/` with
// `batch=`) are taken apart and each request answered from the same routes, as Meta does.
//
// It checks what it is sent, as Meta would, and the test fails at its end on any of these
// (`problems`): a path not under the pinned version; an access token in an address; a call signed
// with the wrong appsecret_proof (or none, when the app has a secret); a token sent to a preview
// page.
//
// Every request is in `calls` — `{ method, path, url, query, form, auth, in_batch }` — in the
// order they arrived, and `events` holds them interleaved with what a test notes itself (`note`),
// so a test can see that a change was logged before the write reached Meta.

import http from "node:http";
import crypto from "node:crypto";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { API_VERSION, settingsOf } = require("../settings.js");
const { connection } = require("../graph.js");
const { Limiter } = require("../ratelimit.js");

export const APP_ID = "1234567890";
export const APP_SECRET = "app-secret-for-tests";
export const TOKEN = "EAAusertokenfortests";

const proofOf = (token, secret) => crypto.createHmac("sha256", secret).update(token).digest("hex");

export async function fakeGraph(t, { routes = [], app_secret = APP_SECRET, version = API_VERSION } = {}) {
  const calls = [];
  const events = [];
  const problems = [];
  let table = routes;

  const answerFor = (req) => {
    const hit = table.find(([match]) => (typeof match === "function" ? match(req) : req.url.includes(match)));
    if (!hit) return { status: 400, body: { error: { code: 100, error_subcode: 33, message: `Unsupported get request: no route for ${req.method} ${req.url}`, type: "GraphMethodException", fbtrace_id: "FAKE" } } };
    let reply = typeof hit[1] === "function" ? hit[1](req) : hit[1];
    if (reply === null) return null;
    if (reply && typeof reply === "object" && (("status" in reply && "body" in reply) || reply.destroy)) return reply;
    return { status: reply && typeof reply === "object" && reply.error ? 400 : 200, body: reply };
  };

  const check = (req) => {
    const preview = req.path.startsWith("/ads/api/");
    if (!preview && !req.path.startsWith(`/${version}/`)) problems.push(`not under ${version}: ${req.method} ${req.path}`);
    if (req.query.access_token !== undefined || req.form?.access_token !== undefined) problems.push(`an access token in the request: ${req.path}`);
    if (preview) {
      if (req.auth) problems.push(`a token sent to a preview page: ${req.path}`);
      return;
    }
    const token = req.auth?.replace(/^Bearer /, "");
    // The app's own token (id|secret) is not signed; every other token is, when the app has a secret.
    if (token && app_secret && !token.includes("|")) {
      const proof = req.query.appsecret_proof ?? req.form?.appsecret_proof;
      if (proof !== proofOf(token, app_secret)) problems.push(`wrong or missing appsecret_proof: ${req.method} ${req.path}`);
    }
  };

  const server = http.createServer((res_req, res) => {
    let text = "";
    res_req.on("data", (c) => (text += c));
    res_req.on("end", () => {
      const u = new URL(res_req.url, "http://fake");
      const form = res_req.headers["content-type"] === "application/x-www-form-urlencoded" ? Object.fromEntries(new URLSearchParams(text)) : null;
      const req = {
        method: res_req.method,
        path: u.pathname,
        url: res_req.url,
        query: Object.fromEntries(u.searchParams),
        form,
        auth: res_req.headers.authorization,
        in_batch: false,
      };
      calls.push(req);
      events.push(`${req.method} ${req.path}`);
      check(req);

      // A batch: each request answered from the routes, as a GET of its own.
      if (req.method === "POST" && req.path === `/${version}/` && form?.batch) {
        const answers = JSON.parse(form.batch).map((item) => {
          const sub = new URL(`/${version}/${item.relative_url}`, "http://fake");
          const one = { method: item.method, path: sub.pathname, url: `${sub.pathname}${sub.search}`, query: Object.fromEntries(sub.searchParams), form: null, auth: req.auth, in_batch: true };
          calls.push(one);
          const a = answerFor(one);
          return a && { code: a.status, headers: [], body: JSON.stringify(a.body) };
        });
        const out = answerFor({ ...req, url: `${req.url}#batch` });
        res.writeHead(200, { "content-type": "application/json", ...(out?.headers || {}) });
        res.end(JSON.stringify(answers));
        return;
      }

      const out = answerFor(req);
      if (out?.destroy) {
        res_req.socket.destroy();
        return;
      }
      const isText = typeof out.body === "string";
      res.writeHead(out.status, { "content-type": isText ? "text/html" : "application/json", ...(out.headers || {}) });
      res.end(isText ? out.body : JSON.stringify(out.body));
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const url = `http://127.0.0.1:${server.address().port}`;
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  t.after(() => assert.deepEqual(problems, [], "the fake Graph server saw requests Meta would refuse"));

  const sleeps = [];
  return {
    url,
    calls,
    events,
    problems,
    sleeps,
    /** Replace the routes. */
    serve(next) {
      table = next;
      calls.length = 0;
    },
    /** Put a line of the test's own among the requests. */
    note(line) {
      events.push(line);
    },
    /** The module's settings, pointed at this server. */
    settings(more = {}) {
      return settingsOf({ graph_base_url: url, video_base_url: url, app_id: APP_ID, app_secret, ...more });
    },
    /** A connection to this server, with a limiter of its own and sleeps that only count. */
    cfg(token = TOKEN, extra = {}) {
      return connection(this.settings(), token, {
        limiter: new Limiter(),
        sleep: async (ms) => {
          sleeps.push(ms);
        },
        ...extra,
      });
    },
  };
}
