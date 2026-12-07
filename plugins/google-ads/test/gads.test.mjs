// The Google Ads API client (GA2.1–GA2.5, GA2.7) against the fake Google: where calls go and with
// which headers, signing in with a service account or a refresh token and keeping the token,
// reading by stream and by page, Google's errors and what is tried again, the quota, writes through
// the change log, and that no secret is ever in an error.

import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGoogleAds, failure, KEY, CLIENT_ID, CLIENT_SECRET, REFRESH_TOKEN, CUSTOMER, MANAGER } from "./fake-google-ads.mjs";

const require = createRequire(import.meta.url);
const gads = require("../gads.js");
const gaql = require("../gaql.js");
const { Quota, RateLimited } = require("../quota.js");
const { API_VERSION, ACCESS_LEVELS } = require("../settings.js");

beforeEach(() => gads.forgetTokens());

/** A change log as `ga_changes` will be (GA11.1): what it was given, noted on the fake's timeline. */
function changeLog(g) {
  const rows = [];
  return {
    rows,
    async begin(change) {
      g.note(`begin ${change.service}`);
      rows.push({ ...change, state: "sent" });
      return rows.length - 1;
    },
    async end(handle, outcome) {
      g.note(`end ${outcome.ok ? "ok" : outcome.outcome}`);
      Object.assign(rows[handle], { state: outcome.ok ? "done" : outcome.outcome, outcome });
    },
  };
}

const stream = (...pages) => pages.map((results, i) => ({ results, fieldMask: "x", requestId: `stream-${i}` }));
const campaignQuery = gaql.query({ select: [...gaql.fieldsOf("campaign"), ...gaql.METRICS, "segments.date"], from: "campaign", between: { from: "2026-12-01", to: "2026-12-07" } });

test("a read goes under the pinned version to the account, with a token from the service account's key", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["googleAds:searchStream", stream([{ campaign: { id: "11", name: "Shoes" } }])]] });
  const rows = await gads.searchStream(CUSTOMER, campaignQuery, g.cfg());
  assert.equal(rows.length, 1);
  const [call] = g.calls;
  assert.equal(call.method, "POST");
  assert.equal(call.path, `/${API_VERSION}/customers/${CUSTOMER}/googleAds:searchStream`);
  assert.equal(call.body.query, campaignQuery);
  assert.match(call.auth, /^Bearer ya29\.fake-1$/);
  // No manager in the settings: no login-customer-id. No developer-token ever (the fake checks).
  assert.equal(call.login, undefined);
  assert.equal(g.tokenRequests.length, 1);
  assert.equal(g.tokenRequests[0].grant_type, "urn:ietf:params:oauth:grant-type:jwt-bearer");
  assert.equal(API_VERSION, "v26");
});

test("login-customer-id is the manager's, from the settings or the call, digits only", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["googleAds:searchStream", stream([])], ["listAccessibleCustomers", { resourceNames: [`customers/${MANAGER}`] }]] });
  const cfg = g.cfg({}, { settings: { login_customer_id: "987-654-3210" } });
  await gads.searchStream("123-456-7890", campaignQuery, cfg);
  await gads.searchStream(CUSTOMER, campaignQuery, cfg, { login: null });
  await gads.searchStream(CUSTOMER, campaignQuery, cfg, { login: "1111111111" });
  assert.deepEqual(await gads.accessibleCustomers(cfg), [MANAGER]);
  assert.deepEqual(g.calls.map((c) => c.login), [MANAGER, undefined, "1111111111", undefined]);
  assert.equal(g.calls[3].method, "GET");
  assert.equal(g.calls[3].path, `/${API_VERSION}/customers:listAccessibleCustomers`);
  await assert.rejects(gads.searchStream("123", campaignQuery, cfg), /not a Google Ads customer id/);
});

test("a refresh token signs in with the settings' OAuth client", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["googleAds:searchStream", stream([])]] });
  const settings = { oauth_client_id: CLIENT_ID, oauth_client_secret: CLIENT_SECRET };
  await gads.searchStream(CUSTOMER, campaignQuery, g.cfg({}, { credentials: { refresh_token: REFRESH_TOKEN }, settings }));
  assert.deepEqual(g.tokenRequests, [{ grant_type: "refresh_token", client_id: CLIENT_ID, client_secret: CLIENT_SECRET, refresh_token: REFRESH_TOKEN }]);
  // Without the client, it is the admin's to fix, before Google is asked.
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, g.cfg({}, { credentials: REFRESH_TOKEN })), (e) => e.problem && /OAuth client id and secret/.test(e.message));
  assert.throws(() => gads.credentialsOf({ client_email: "x@y" }), /neither a service account key/);
  assert.equal(gads.credentialsOf(JSON.stringify(KEY)).kind, "service_account");
});

test("the token is kept, asked for again a minute before it ends, and once more when Google stops taking it", async (t) => {
  let clock = Date.parse("2026-12-07T10:00:00Z");
  const now = () => clock;
  const g = await fakeGoogleAds(t, { now, routes: [["googleAds:searchStream", stream([])]] });
  const cfg = g.cfg({ now });
  await gads.searchStream(CUSTOMER, campaignQuery, cfg);
  await gads.searchStream(CUSTOMER, campaignQuery, cfg);
  assert.equal(g.tokenRequests.length, 1, "kept");
  clock += 59 * 60 * 1000 + 1;
  await gads.searchStream(CUSTOMER, campaignQuery, cfg);
  assert.equal(g.tokenRequests.length, 2, "renewed before it ends");
  // Revoked early: Google answers 401, a new token is asked for, and the call goes again.
  g.expire();
  await gads.searchStream(CUSTOMER, campaignQuery, cfg);
  assert.equal(g.tokenRequests.length, 3);
  assert.deepEqual(
    g.calls.slice(-2).map((c) => c.auth),
    ["Bearer ya29.fake-2", "Bearer ya29.fake-3"],
  );
  // Calls at the same moment share one request for a token.
  gads.forgetTokens();
  await Promise.all([1, 2, 3].map(() => gads.searchStream(CUSTOMER, campaignQuery, cfg)));
  assert.equal(g.tokenRequests.length, 4);
});

test("credentials Google refuses are the admin's to fix, and say so without the secret", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["googleAds:searchStream", stream([])]] });
  const settings = { oauth_client_id: CLIENT_ID, oauth_client_secret: CLIENT_SECRET };
  const revoked = "1//a-revoked-refresh-token";
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, g.cfg({}, { credentials: { refresh_token: revoked }, settings })), (e) => {
    assert.ok(e.problem);
    assert.match(e.message, /refresh token no longer works.*invalid_grant/);
    assert.ok(!e.message.includes(revoked) && !e.message.includes(CLIENT_SECRET));
    return true;
  });
  const wrong = { oauth_client_id: CLIENT_ID, oauth_client_secret: "GOCSPX-wrong-secret" };
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, g.cfg({}, { credentials: { refresh_token: REFRESH_TOKEN }, settings: wrong })), /does not know the OAuth client/);
  const other = { ...KEY, private_key: (await import("node:crypto")).generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" }) };
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, g.cfg({}, { credentials: other })), (e) => e.problem && /service account cannot sign in/.test(e.message));
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, g.cfg({}, { credentials: { ...KEY, private_key: "not a key" } })), /private_key cannot be read/);
  assert.equal(g.calls.length, 0);
});

test("searchStream gives every part's rows, in GAQL's names, with int64 as numbers and what Google left out filled in", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:searchStream",
        stream(
          [
            {
              campaign: { resourceName: `customers/${CUSTOMER}/campaigns/11`, id: "11", name: "Shoes", status: "ENABLED", campaignBudget: `customers/${CUSTOMER}/campaignBudgets/5` },
              metrics: { impressions: "1200", clicks: "34", costMicros: "56780000", conversions: 2.5 },
              segments: { date: "2026-12-01" },
            },
          ],
          [{ campaign: { id: "12", name: "123" }, segments: { date: "2026-12-02" } }],
        ),
      ],
    ],
  });
  const rows = await gads.searchStream(CUSTOMER, campaignQuery, g.cfg());
  assert.equal(rows.length, 2);
  const [a, b] = rows;
  assert.equal(a.campaign.id, "11");
  assert.equal(a.campaign.campaign_budget, `customers/${CUSTOMER}/campaignBudgets/5`);
  assert.equal(a.campaign.resource_name, `customers/${CUSTOMER}/campaigns/11`);
  assert.deepEqual(a.metrics, { impressions: 1200, clicks: 34, cost_micros: 56780000, conversions: 2.5, conversions_value: 0, all_conversions: 0 });
  assert.equal(a.campaign.end_date_time, null);
  // A name of digits stays a name; a metric Google left out is 0.
  assert.equal(b.campaign.name, "123");
  assert.equal(b.metrics.cost_micros, 0);
  assert.equal(b.segments.date, "2026-12-02");
});

test("search follows pages with the page token, counting one operation for them all", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:search",
        (req) =>
          ({
            undefined: { results: [{ customerClient: { id: "1", level: "0", manager: true } }], nextPageToken: "p2" },
            p2: { results: [{ customerClient: { id: "2", level: "1" } }], nextPageToken: "p3" },
            p3: { results: [{ customerClient: { id: "3", level: "2", hidden: true } }] },
          })[req.body.pageToken],
      ],
    ],
  });
  const cfg = g.cfg();
  const query = gaql.query({ select: gaql.fieldsOf("customer_client"), from: "customer_client" });
  const rows = await gads.search(CUSTOMER, query, cfg);
  assert.deepEqual(
    rows.map((r) => [r.customer_client.id, r.customer_client.level, r.customer_client.manager, r.customer_client.hidden]),
    [
      ["1", 0, true, false],
      ["2", 1, false, false],
      ["3", 2, false, true],
    ],
  );
  assert.deepEqual(g.calls.map((c) => c.body.pageToken), [undefined, "p2", "p3"]);
  assert.equal(cfg.quota.used(), 1);
  // A page that says stop, stops.
  const pages = [];
  await gads.search(CUSTOMER, query, g.cfg(), { onPage: (got) => (pages.push(got.length), false) });
  assert.deepEqual(pages, [1]);
});

test("Google's error keeps each error's code, message, field, trigger, policy findings and the request id, the message first", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:searchStream",
        failure(
          400,
          "INVALID_ARGUMENT",
          [
            { errorCode: { queryError: "UNRECOGNIZED_FIELD" }, message: "Unrecognized field in the query: 'campaign.nme'.", trigger: { stringValue: "campaign.nme" } },
            { errorCode: { queryError: "PROHIBITED_FIELD_IN_SELECT_CLAUSE" }, message: "Another." },
          ],
          "req-abc",
        ),
      ],
      [
        "adGroupAds:mutate",
        failure(400, "INVALID_ARGUMENT", [
          {
            errorCode: { policyFindingError: "POLICY_FINDING" },
            message: "The resource has been disapproved since the policy summary includes policy topics of type PROHIBITED.",
            location: { fieldPathElements: [{ fieldName: "operations", index: 0 }, { fieldName: "create" }, { fieldName: "ad" }, { fieldName: "responsiveSearchAd" }, { fieldName: "headlines", index: 2 }] },
            details: { policyFindingDetails: { policyTopicEntries: [{ topic: "TRADEMARKS_IN_AD_TEXT", type: "LIMITED" }] } },
          },
        ]),
      ],
    ],
  });
  const cfg = g.cfg();
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), (e) => {
    assert.ok(e instanceof gads.GoogleAdsError);
    assert.match(e.message, /^Unrecognized field in the query: 'campaign.nme'\. \[Google Ads queryError\.UNRECOGNIZED_FIELD, request id req-abc\] \(and 1 more\)$/);
    assert.equal(e.status, 400);
    assert.equal(e.grpc_status, "INVALID_ARGUMENT");
    assert.equal(e.request_id, "req-abc");
    assert.deepEqual(e.codes, ["queryError.UNRECOGNIZED_FIELD", "queryError.PROHIBITED_FIELD_IN_SELECT_CLAUSE"]);
    assert.equal(e.errors[0].kind, "queryError");
    assert.equal(e.errors[0].value, "UNRECOGNIZED_FIELD");
    assert.equal(e.errors[0].trigger, "campaign.nme");
    assert.equal(e.transient, false);
    return true;
  });
  assert.equal(g.calls.length, 1, "a query error is not tried again");
  await assert.rejects(gads.mutate(CUSTOMER, "adGroupAds", [{ create: {} }], cfg, { validate_only: true }), (e) => {
    const [err] = e.errors;
    assert.equal(err.field, "operations[0].create.ad.responsive_search_ad.headlines[2]");
    assert.equal(err.operation, 0);
    assert.deepEqual(err.policy, { policyTopicEntries: [{ topic: "TRADEMARKS_IN_AD_TEXT", type: "LIMITED" }] });
    assert.match(e.message, /field operations\[0\]\.create\.ad\.responsive_search_ad\.headlines\[2\]/);
    return true;
  });
});

test("a read is tried again on Google's passing errors and on no answer, with backoff; then it gives up", async (t) => {
  let n = 0;
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:searchStream",
        () => {
          n += 1;
          if (n === 1) return failure(500, "INTERNAL", [{ errorCode: { internalError: "INTERNAL_ERROR" }, message: "An internal error has occurred." }]);
          if (n === 2) return { status: 503, body: "<html>Service Unavailable</html>" };
          if (n === 3) return { destroy: true };
          return stream([{ campaign: { id: "1" } }]);
        },
      ],
    ],
  });
  const cfg = g.cfg();
  const rows = await gads.searchStream(CUSTOMER, campaignQuery, cfg);
  assert.equal(rows.length, 1);
  assert.equal(n, 4);
  assert.deepEqual(cfg.slept, [10, 20, 40]);
  // Always passing: three retries, then the error.
  g.routes([["googleAds:searchStream", failure(500, "INTERNAL", [{ errorCode: { internalError: "TRANSIENT_ERROR" }, message: "Try again." }])]]);
  const before = g.calls.length;
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, g.cfg()), (e) => e.transient && /internalError\.TRANSIENT_ERROR/.test(e.message));
  assert.equal(g.calls.length - before, 4);
  // A stream that breaks after its first part (HTTP 200, the error as its last part): the rows so far
  // are not taken as all of them; the query goes again.
  let m = 0;
  g.routes([
    [
      "googleAds:searchStream",
      () => (++m === 1 ? [...stream([{ campaign: { id: "1" } }]), { error: failure(500, "INTERNAL", [{ errorCode: { internalError: "DEADLINE_EXCEEDED" }, message: "Deadline." }]).body.error }] : stream([{ campaign: { id: "1" } }], [{ campaign: { id: "2" } }])),
    ],
  ]);
  const whole = await gads.searchStream(CUSTOMER, campaignQuery, g.cfg());
  assert.deepEqual(whole.map((r) => r.campaign.id), ["1", "2"]);
  assert.equal(m, 2);
});

test("access refused for the project's access level is said plainly and not tried again", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [
      ["campaigns", failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "CLOUD_PROJECT_NOT_APPROVED_FOR_PRODUCTION" }, message: "The Google Cloud project is only approved for use with test accounts." }])],
      ["generateKeywordIdeas", failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "SERVICE_ACCESS_DENIED" }, message: "The developer specified does not have access to the service." }])],
      ["googleAds:searchStream", failure(403, "PERMISSION_DENIED", [{ errorCode: { authorizationError: "USER_PERMISSION_DENIED" }, message: "User doesn't have permission to access customer." }])],
    ],
  });
  const cfg = g.cfg();
  await assert.rejects(gads.call(cfg, { path: `customers/${CUSTOMER}/campaigns:mutate`, body: { operations: [{}] }, customer: CUSTOMER, write: true }), (e) => {
    assert.ok(e.access && e.problem && !e.transient);
    assert.match(e.message, /Test access, which reaches test accounts only: apply for Explorer/);
    return true;
  });
  await assert.rejects(gads.call(cfg, { path: `customers/${CUSTOMER}:generateKeywordIdeas`, body: {}, customer: CUSTOMER }), (e) => e.access && /needs Basic access/.test(e.message));
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), (e) => !e.access && e.problem && /set the manager's customer id/.test(e.message));
  assert.equal(g.calls.length, 3);
});

test("a quota answer closes calls for Google's retry delay: waited when short, RateLimited when long", async (t) => {
  let clock = Date.parse("2026-12-07T10:00:00Z");
  const now = () => clock;
  const quota = (delay, scope = "DEVELOPER") =>
    failure(429, "RESOURCE_EXHAUSTED", [
      { errorCode: { quotaError: "RESOURCE_TEMPORARILY_EXHAUSTED" }, message: "Too many requests.", details: { quotaErrorDetails: { rateScope: scope, rateName: "Requests per project", retryDelay: delay } } },
    ]);
  let n = 0;
  const g = await fakeGoogleAds(t, { now, routes: [["googleAds:searchStream", () => (++n === 1 ? quota("30s") : stream([]))]] });
  const cfg = g.cfg({ now, sleep: async (ms) => ((clock += ms), cfg.slept.push(ms)) });
  await gads.searchStream(CUSTOMER, campaignQuery, cfg);
  assert.deepEqual(cfg.slept, [30000], "waited Google's delay, then went again");
  assert.equal(n, 2);

  // A delay over a minute: the call is not made, and says when to come back.
  g.routes([["googleAds:searchStream", quota("7200s")]]);
  const at = clock;
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), (e) => {
    assert.ok(e instanceof RateLimited);
    assert.equal(e.scope, "project");
    assert.equal(e.retry_at, at + 7200 * 1000);
    return true;
  });
  // The next call does not reach Google at all.
  const calls = g.calls.length;
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), RateLimited);
  assert.equal(g.calls.length, calls);

  // A limit of one account closes that account only.
  const cfg2 = g.cfg({ now });
  g.routes([["googleAds:searchStream", quota("600s", "ACCOUNT")]]);
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg2), (e) => e instanceof RateLimited && e.scope === CUSTOMER);
  g.routes([["googleAds:searchStream", stream([])]]);
  await gads.searchStream("2222222222", campaignQuery, cfg2);
});

test("without a retry delay the quota backs off, doubling with jitter", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [["googleAds:searchStream", failure(429, "RESOURCE_EXHAUSTED", [{ errorCode: { quotaError: "RESOURCE_EXHAUSTED" }, message: "Too many requests." }])]],
  });
  const quota = new Quota({ random: () => 0 });
  // A clock that moves only when the call sleeps, so no real millisecond shortens a wait.
  const start = Date.now();
  const cfg = g.cfg({ quota, max_wait_ms: 10 * 60 * 1000, now: () => start + cfg.slept.reduce((a, b) => a + b, 0) });
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), (e) => {
    assert.ok(e instanceof gads.GoogleAdsError && e.quota);
    assert.match(e.message, /operations for the day are used up/);
    return true;
  });
  // Waits of 45, 90 and 180 seconds (75% of 60, 120, 240: the jitter at its least).
  assert.deepEqual(cfg.slept, [45000, 90000, 180000]);
});

test("the daily operations of the access level are counted: Explorer's 2,880", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["googleAds:searchStream", stream([])]] });
  const cfg = g.cfg({}, { settings: { access_level: "explorer" } });
  assert.equal(cfg.daily_operations, ACCESS_LEVELS.explorer);
  // The day's operations used up elsewhere on the worker: this call is not made.
  await cfg.quota.before({ operations: 2880, limit: 2880, sleep: async () => {} });
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), (e) => e instanceof RateLimited && /2880 operations of the last 24 hours/.test(e.message));
  assert.equal(g.calls.length, 0);
});

test("a write is refused without the change log, logged before it is sent, and its outcome after", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [["campaignBudgets:mutate", { results: [{ resourceName: `customers/${CUSTOMER}/campaignBudgets/77` }] }]],
  });
  const operations = [{ create: { name: "Shoes budget", amountMicros: "10000000", deliveryMethod: "STANDARD" } }];
  await assert.rejects(gads.mutate(CUSTOMER, "campaignBudgets", operations, g.cfg()), /must go through the change log/);
  assert.equal(g.calls.length, 0);
  const log = changeLog(g);
  const out = await gads.mutate(CUSTOMER, "campaignBudgets", operations, g.cfg({ changes: log }), { object: "launch 4", who: 2 });
  assert.deepEqual(out.operations, [{ index: 0, ok: true, resource_name: `customers/${CUSTOMER}/campaignBudgets/77`, result: { resourceName: `customers/${CUSTOMER}/campaignBudgets/77` } }]);
  assert.deepEqual(g.events, ["begin campaignBudgets", "POST /token", `POST /${API_VERSION}/customers/${CUSTOMER}/campaignBudgets:mutate`, "end ok"]);
  assert.deepEqual(g.calls[0].body, { operations });
  const [row] = log.rows;
  assert.equal(row.state, "done");
  assert.deepEqual([row.customer, row.service, row.object, row.who, row.partial_failure], [CUSTOMER, "campaignBudgets", "launch 4", 2, false]);
});

test("validateOnly checks with Google and logs nothing", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["campaigns:mutate", {}]] });
  const log = changeLog(g);
  const cfg = g.cfg({ changes: log });
  assert.deepEqual(await gads.mutate(CUSTOMER, "campaigns", [{ create: { name: "x" } }], cfg, { validate_only: true }), { validate_only: true });
  assert.equal(g.calls[0].body.validateOnly, true);
  assert.deepEqual(log.rows, []);
  // It counts against the quota as the write would.
  assert.equal(cfg.quota.used(), 1);
});

test("googleAds:mutate makes a budget, a campaign and an ad group together with temporary names", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:mutate",
        {
          mutateOperationResponses: [
            { campaignBudgetResult: { resourceName: `customers/${CUSTOMER}/campaignBudgets/501` } },
            { campaignResult: { resourceName: `customers/${CUSTOMER}/campaigns/601` } },
            { adGroupResult: { resourceName: `customers/${CUSTOMER}/adGroups/701` } },
          ],
        },
      ],
    ],
  });
  const temp = gads.temporaryNames(CUSTOMER);
  const budget = temp("campaignBudgets");
  const campaign = temp("campaigns");
  assert.equal(budget, `customers/${CUSTOMER}/campaignBudgets/-1`);
  assert.equal(campaign, `customers/${CUSTOMER}/campaigns/-2`);
  const operations = [
    { campaignBudgetOperation: { create: { resourceName: budget, name: "b", amountMicros: "5000000" } } },
    { campaignOperation: { create: { resourceName: campaign, name: "c", status: "PAUSED", campaignBudget: budget } } },
    { adGroupOperation: { create: { resourceName: temp("adGroups"), name: "g", campaign, status: "PAUSED" } } },
  ];
  const log = changeLog(g);
  const out = await gads.mutate(CUSTOMER, "googleAds", operations, g.cfg({ changes: log }));
  assert.deepEqual(g.calls[0].body, { mutateOperations: operations });
  assert.deepEqual(
    out.operations.map((o) => o.resource_name),
    [`customers/${CUSTOMER}/campaignBudgets/501`, `customers/${CUSTOMER}/campaigns/601`, `customers/${CUSTOMER}/adGroups/701`],
  );
  assert.equal(log.rows[0].operations.length, 3);
  assert.throws(() => gads.temporaryNames(CUSTOMER)("not-a-collection"), /not a resource collection/);
});

test("a partly failed mutate matches each error to its operation", async (t) => {
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "adGroupCriteria:mutate",
        {
          results: [{ resourceName: `customers/${CUSTOMER}/adGroupCriteria/1~10` }, {}, { resourceName: `customers/${CUSTOMER}/adGroupCriteria/1~12` }],
          partialFailureError: failure(400, "INVALID_ARGUMENT", [
            {
              errorCode: { criterionError: "KEYWORD_HAS_INVALID_CHARS" },
              message: "Keyword text has invalid characters or symbols.",
              trigger: { stringValue: "shoes!!" },
              location: { fieldPathElements: [{ fieldName: "operations", index: 1 }, { fieldName: "create" }, { fieldName: "keyword" }, { fieldName: "text" }] },
            },
          ], "req-partial").body.error,
        },
      ],
    ],
  });
  const log = changeLog(g);
  const ops = ["shoes", "shoes!!", "boots"].map((text) => ({ create: { adGroup: `customers/${CUSTOMER}/adGroups/1`, keyword: { text, matchType: "PHRASE" } } }));
  const out = await gads.mutate(CUSTOMER, "adGroupCriteria", ops, g.cfg({ changes: log }), { partial_failure: true });
  assert.equal(g.calls[0].body.partialFailure, true);
  assert.deepEqual(out.operations.map((o) => o.ok), [true, false, true]);
  assert.equal(out.operations[1].errors[0].code, "criterionError.KEYWORD_HAS_INVALID_CHARS");
  assert.equal(out.operations[1].errors[0].trigger, "shoes!!");
  assert.match(out.operations[1].error, /invalid characters.*operations\[1\]\.create\.keyword\.text/);
  assert.equal(out.operations[2].resource_name, `customers/${CUSTOMER}/adGroupCriteria/1~12`);
  assert.equal(out.request_id, "req-partial");
  // The log has each operation's outcome, for a row of its own.
  assert.deepEqual(log.rows[0].outcome.operations.map((o) => o.ok), [true, false, true]);
  assert.equal(log.rows[0].partial_failure, true);
});

test("a write is tried again only where Google says nothing was done", async (t) => {
  let n = 0;
  const g = await fakeGoogleAds(t, {
    routes: [
      ["campaigns:mutate", () => (++n === 1 ? failure(409, "ABORTED", [{ errorCode: { databaseError: "CONCURRENT_MODIFICATION" }, message: "Multiple requests were attempting to modify the same resource at once." }]) : { results: [{ resourceName: "customers/1234567890/campaigns/9" }] })],
      ["adGroups:mutate", failure(500, "INTERNAL", [{ errorCode: { internalError: "INTERNAL_ERROR" }, message: "An internal error has occurred." }])],
      ["ads:mutate", { destroy: true }],
    ],
  });
  const log = changeLog(g);
  const cfg = g.cfg({ changes: log });
  const out = await gads.mutate(CUSTOMER, "campaigns", [{ update: { resourceName: "customers/1234567890/campaigns/9", status: "PAUSED" }, updateMask: "status" }], cfg);
  assert.equal(out.operations[0].ok, true);
  assert.equal(n, 2, "a concurrent change: nothing was done, so once more");
  // Google's internal error on a write: not sent again, and logged as refused (Google answered).
  await assert.rejects(gads.mutate(CUSTOMER, "adGroups", [{ create: {} }], cfg), gads.GoogleAdsError);
  assert.equal(g.calls.filter((c) => c.path.endsWith("adGroups:mutate")).length, 1);
  // No answer: it may have been done, so never sent twice, and logged as unknown.
  await assert.rejects(gads.mutate(CUSTOMER, "ads", [{ update: {} }], cfg), (e) => e.unanswered);
  assert.equal(g.calls.filter((c) => c.path.endsWith("ads:mutate")).length, 1);
  assert.deepEqual(log.rows.map((r) => r.state), ["done", "refused", "unknown"]);
});

test("no secret is ever in an error, even when Google repeats one", async (t) => {
  const settings = { oauth_client_id: CLIENT_ID, oauth_client_secret: CLIENT_SECRET };
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:searchStream",
        (req) =>
          failure(400, "INVALID_ARGUMENT", [
            {
              errorCode: { requestError: "INVALID_ENUM_VALUE" },
              message: `Echo: ${req.auth} ${REFRESH_TOKEN} ${CLIENT_SECRET}`,
              trigger: { stringValue: req.auth },
            },
          ]),
      ],
      ["campaigns:mutate", { destroy: true }],
    ],
  });
  const seen = [];
  const secrets = [REFRESH_TOKEN, CLIENT_SECRET, "ya29.fake-"];
  const cfg = g.cfg({ changes: changeLog(g) }, { credentials: { refresh_token: REFRESH_TOKEN }, settings });
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, cfg), (e) => (seen.push(e.message, JSON.stringify(e.errors)), true));
  await assert.rejects(gads.mutate(CUSTOMER, "campaigns", [{}], cfg), (e) => (seen.push(e.message), true));
  const keyCfg = g.cfg({}, { credentials: KEY });
  g.routes([["googleAds:searchStream", failure(400, "INVALID_ARGUMENT", [{ errorCode: { requestError: "UNKNOWN" }, message: `Key: ${KEY.private_key.split("\n")[1]}` }])]]);
  await assert.rejects(gads.searchStream(CUSTOMER, campaignQuery, keyCfg), (e) => (seen.push(e.message), true));
  for (const message of seen) {
    for (const s of [...secrets, KEY.private_key.split("\n")[1]]) assert.ok(!message.includes(s), `${s} in ${message}`);
  }
  assert.match(seen[0], /Echo: Bearer \[hidden\] \[hidden\] \[hidden\]/);
});

test("a log line names the call and holds no secret", async (t) => {
  const g = await fakeGoogleAds(t, { routes: [["googleAds:searchStream", stream([])]] });
  const lines = [];
  await gads.searchStream(CUSTOMER, campaignQuery, g.cfg({ log: (line) => lines.push(line) }));
  assert.deepEqual(lines, [`Google Ads POST customers/${CUSTOMER}/googleAds:searchStream`]);
});
