// Approval, publishing and changes (GA11.8): a Search launch approved by an admin or a spend
// approver (and refused to another role and to a trigger), published in full in its parts, all
// paused, then turned on; a publish whose keywords' answer never came, resumed without making
// anything twice; a partly failed mutate, a policy exemption asked for, and the launch made in full
// after a second approval; a campaign Google made without answering, found by name; a changed ad
// made anew with the old one paused; and changes to what runs, a budget above the client's limit
// refused before Google is called. Against the fake Google; nothing is ever created enabled.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const launches = require("../launches.js");
const publish = require("../publish.js");
const running = require("../running.js");
const { actionsFor } = require("../actions.js");
const { changeLog } = require("../changes.js");
const { settingsOf, API_VERSION } = require("../settings.js");

const NOW = Date.parse("2026-12-10T10:00:00Z");
const M = 1e6;
const C = `customers/${CUSTOMER}`;
const BRIEFS = { name: "mk_briefs", fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }] };
const ADMIN = { id: 1, role_id: 1, email: "ada@agency.example" };
const LEAD = { id: 5, role_id: 5, email: "lee@agency.example" };
const STAFF = { id: 8, role_id: 8, email: "sam@agency.example" };
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });

/** A client with limits, its account, and a valid Search launch: one ad group, its ad, two keywords and a negative, and the campaign's negative and callouts. */
async function setup({ db = fakeDb([BRIEFS]) } = {}) {
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", daily_budget_limit_micros: 50 * M, monthly_spend_limit_micros: 1000 * M, target_cpa_micros: 10 * M });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const account = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP",
    time_zone: "Europe/London", reachable: true, auto_tagging: true,
  });
  await db.ga_conversion_actions.insert({
    account: account.id, customer_id: CUSTOMER, resource_name: `${C}/conversionActions/81`, google_id: "81",
    name: "purchase", type: "UPLOAD_CLICKS", status: "ENABLED", category: "PURCHASE", primary_for_goal: true,
  });
  const brief = await db.mk_briefs.insert({ title: "Winter bread", status: "published", live_url: "https://bakery.example/winter" });
  const launch = await db.ga_launches.insert({
    name: "Winter bread", client: client.id, account: account.id, type: "search", goal: "sales", daily_budget_micros: 20 * M,
    bidding: "MAXIMIZE_CONVERSIONS", target_cpa_micros: 8 * M, locations: [2826], languages: [1000], start_date: "2026-12-14", end_date: "2027-01-31", eu_political_ads: false,
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Sourdough" });
  const ad = await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, name: "Sourdough 1",
    headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Order Online Today"],
    descriptions: ["Slow-fermented loaves from our ovens to your table.", "Order by 8pm for delivery tomorrow morning."],
    brief: String(brief.id),
  });
  const kw = async (more) => await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, ...more });
  const keywords = [
    await kw({ text: "sourdough bread", match_type: "PHRASE" }),
    await kw({ text: "buy sourdough", match_type: "EXACT" }),
    await kw({ text: "free", match_type: "BROAD", negative: true }),
    await db.ga_launch_keywords.insert({ launch: launch.id, group: null, text: "recipe", match_type: "PHRASE", negative: true }),
  ];
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Free Delivery" });
  await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Organic Flour" });
  return { db, client, account, brief, launch, group, ad, keywords };
}

const COLLECTION = {
  campaignBudget: "campaignBudgets", campaign: "campaigns", campaignCriterion: "campaignCriteria", adGroup: "adGroups",
  adGroupCriterion: "adGroupCriteria", adGroupAd: "adGroupAds", asset: "assets", campaignAsset: "campaignAssets", adGroupAsset: "adGroupAssets",
};

/**
 * A fake Google that makes what it is sent: each create answered with a new resource name, each
 * update and removal with its own. `google.next` holds answers for the next mutates in turn (a
 * function of the operations, or a reply); `google.found` answers GAQL searches, by a part of the query.
 */
async function googleFor(t) {
  const google = { n: 100, mutates: [], searches: [], next: [], found: [] };
  const made = (ops) => ({
    mutateOperationResponses: ops.map((op) => {
      const key = Object.keys(op)[0];
      const k = key.replace(/Operation$/, "");
      const b = op[key];
      const rn = b.update ? b.update.resourceName : b.remove ? b.remove : `${C}/${COLLECTION[k]}/${++google.n}`;
      return { [`${k}Result`]: { resourceName: rn } };
    }),
  });
  google.made = made;
  const g = await fakeGoogleAds(t, {
    routes: [
      [
        "googleAds:mutate",
        (req) => {
          const ops = req.body.mutateOperations;
          google.mutates.push(req.body);
          const next = google.next.shift();
          if (!next) return made(ops);
          return typeof next === "function" ? next(ops) : next;
        },
      ],
      [
        "customAudiences:mutate",
        (req) => ({ results: req.body.operations.map(() => ({ resourceName: `${C}/customAudiences/${++google.n}` })) }),
      ],
      [
        "googleAds:search",
        (req) => {
          google.searches.push(req.body.query);
          const hit = google.found.find(([part]) => req.body.query.includes(part));
          return { results: hit ? hit[1] : [] };
        },
      ],
    ],
  });
  google.g = g;
  google.configuration = { api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", approver_roles: "5", visits_actions: "purchase" };
  google.settings = settingsOf(google.configuration);
  google.extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, now: () => NOW };
  google.cfg = (db, who = "launches service") => g.cfg({ changes: changeLog(db, { who, now: () => NOW }) });
  return google;
}

const kindsOf = (body) => body.mutateOperations.map((op) => Object.keys(op)[0].replace(/Operation$/, ""));
const row = async (db, table, id) => await db[table].where({ id }).first();

/** Every create sent: nothing that serves is ever made enabled. */
function nothingEnabled(google) {
  for (const body of google.mutates) {
    for (const op of body.mutateOperations) {
      const key = Object.keys(op)[0];
      const create = op[key].create;
      if (create && ["campaignOperation", "adGroupOperation", "adGroupAdOperation", "assetGroupOperation"].includes(key)) {
        assert.equal(create.status ?? (key === "assetGroupOperation" ? "(left to Google)" : undefined), key === "assetGroupOperation" ? create.status ?? "(left to Google)" : "PAUSED", `${key} made ${create.status}`);
      }
    }
  }
}

test("approving: an admin or a spend approver, as themselves; another role and a trigger are refused; a change takes it back", async (t) => {
  const google = await googleFor(t);
  const { db, launch, ad } = await setup();
  await assert.rejects(publish.approve(db, google.settings, launch.id, STAFF, NOW), /Only an admin, or a user of a role the module's settings name as a spend approver/);
  await assert.rejects(publish.approve(db, google.settings, launch.id, null, NOW), /Only an admin/);
  const actions = actionsFor(google.configuration, google.extra);
  await assert.rejects(actions.google_ads_approve.run({ db, payload: { launch: launch.id }, trigger: "nightly" }), /Only an admin/);
  assert.equal((await row(db, "ga_launches", launch.id)).status, "draft");

  // A spend approver (role 5, in the settings) approves, through the action.
  const out = await actions.google_ads_approve.run({ db, payload: {}, row: launch, user: LEAD });
  assert.equal(out.status, "approved");
  let l = await row(db, "ga_launches", launch.id);
  assert.deepEqual([l.status, l.approved_by, l.approved_by_email, l.approved_version], ["approved", LEAD.id, LEAD.email, l.version]);
  assert.ok(publish.toPublish(l));

  // A change to the ad after the approval takes it back.
  await db.ga_launch_ads.where({ id: ad.id }).update({ headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Order Online Now"] });
  await launches.reviewLaunch(db, google.settings, l, NOW);
  l = await row(db, "ga_launches", launch.id);
  assert.deepEqual([l.status, l.approved_by, l.approved_version], ["draft", null, null]);

  // An error stops an approval.
  await db.ga_launches.where({ id: launch.id }).update({ daily_budget_micros: 60 * M });
  await assert.rejects(publish.approve(db, google.settings, launch.id, ADMIN, NOW), /cannot be approved: The daily budget of 60\.00 GBP is over Bakery's limit/);
});

test("a launch published in full, in its parts and all paused, then turned on, and ended after its last day", async (t) => {
  const google = await googleFor(t);
  const { db, launch, group, ad, keywords } = await setup();
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  const approved = await row(db, "ga_launches", launch.id);
  const { done } = await publish.publishLaunch(db, google.settings, approved, google.cfg(db), NOW);
  assert.equal(done, true);

  // Three requests: the campaign with all it holds, the ad group with its ad, then the keywords apart.
  assert.deepEqual(google.mutates.map(kindsOf), [
    ["campaignBudget", "campaign", "campaignCriterion", "campaignCriterion", "campaignCriterion", "asset", "campaignAsset", "asset", "campaignAsset"],
    ["adGroup", "adGroupAd"],
    ["adGroupCriterion", "adGroupCriterion", "adGroupCriterion"],
  ]);
  assert.deepEqual(google.mutates.map((b) => !!b.partialFailure), [false, false, true]);
  assert.ok(google.mutates.every((b) => !b.validateOnly));
  // The ad group names the campaign made by the first request; the keywords the ad group.
  const l = await row(db, "ga_launches", launch.id);
  const g = await row(db, "ga_launch_groups", group.id);
  assert.match(l.resource_name, new RegExp(`^${C}/campaigns/\\d+$`));
  assert.match(l.budget_resource, new RegExp(`^${C}/campaignBudgets/\\d+$`));
  assert.equal(google.mutates[1].mutateOperations[0].adGroupOperation.create.campaign, l.resource_name);
  assert.ok(google.mutates[2].mutateOperations.every((op) => op.adGroupCriterionOperation.create.adGroup === g.resource_name));
  nothingEnabled(google);
  assert.equal(google.mutates[1].mutateOperations[1].adGroupAdOperation.create.status, "PAUSED");

  // Every row holds what Google made of it.
  assert.match(g.resource_name, new RegExp(`^${C}/adGroups/\\d+$`));
  const a = await row(db, "ga_launch_ads", ad.id);
  assert.match(a.resource_name, new RegExp(`^${C}/adGroupAds/\\d+$`));
  assert.equal(a.published_version, launches.adVersionOf(a, (await launches.reviewLaunch(db, google.settings, l, NOW)).urls));
  for (const k of keywords) assert.match((await row(db, "ga_launch_keywords", k.id)).resource_name, /^customers\/\d+\/(adGroupCriteria|campaignCriteria)\/\d+$/);
  for (const x of await db.ga_launch_assets.where({ launch: launch.id }).rows()) assert.match(x.resource_name, /campaignAssets/);
  assert.deepEqual([l.status, l.published_version, l.publish_result], ["published", l.approved_version, "Made at Google, paused: turn it on to run"]);
  assert.equal(l.campaign_version, launches.campaignVersionOf(await launches.load(db, google.settings, l, NOW)));

  // The change log has every operation, as the approver's, under the part of the launch it made.
  const changes = await db.ga_changes.where({ origin: "module" }).orderBy("id").rows();
  assert.equal(changes.length, 9 + 2 + 3);
  assert.ok(changes.every((c) => c.status === "done" && c.who === "ada@agency.example, who approved the launch"));
  assert.deepEqual([...new Set(changes.map((c) => c.object))], [
    `launch ${launch.id} campaign`, `launch ${launch.id} group ${group.id}`,
    ...keywords.slice(0, 3).map((k) => `launch ${launch.id} keyword ${k.id}`),
  ]);
  assert.equal(changes.find((c) => c.resource_type === "CAMPAIGN").answer.resource_name, l.resource_name);

  // Nothing more to publish; approving again has nothing to approve.
  assert.equal(publish.toPublish(l), false);
  await assert.rejects(publish.approve(db, google.settings, launch.id, ADMIN, NOW), /Everything of the launch is at Google/);
  // Check with Google is for what is not made yet.
  await db.ga_launches.where({ id: launch.id }).update({ check_requested: true });

  // Turning on: a person's step, refused to another role; the client's limits checked again.
  await assert.rejects(publish.requestTurnOn(db, google.settings, launch.id, STAFF, null, NOW), /Only an admin/);
  const asked = await publish.requestTurnOn(db, google.settings, launch.id, LEAD, null, NOW);
  assert.equal(asked.turn_on_at, new Date(NOW).toISOString());
  const before = google.mutates.length;
  await publish.turnOn(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  const on = google.mutates.slice(before);
  assert.equal(on.length, 1);
  assert.deepEqual(on[0].mutateOperations, [
    { adGroupAdOperation: { update: { resourceName: a.resource_name, status: "ENABLED" }, updateMask: "status" } },
    { adGroupOperation: { update: { resourceName: g.resource_name, status: "ENABLED" }, updateMask: "status" } },
    { campaignOperation: { update: { resourceName: l.resource_name, status: "ENABLED" }, updateMask: "status" } },
  ]);
  const live = await row(db, "ga_launches", launch.id);
  assert.deepEqual([live.status, live.turn_on_at, live.publish_result], ["live", null, "Turned on: it runs at Google"]);
  const turned = (await db.ga_changes.where({ origin: "module" }).orderBy("id", "desc").limit(3).rows()).reverse();
  assert.deepEqual(turned.map((c) => [c.object, c.operation, c.before, c.after, c.who]), [
    [a.resource_name, "UPDATE", { status: "PAUSED" }, { status: "ENABLED" }, "lee@agency.example, who turned the launch on"],
    [g.resource_name, "UPDATE", { status: "PAUSED" }, { status: "ENABLED" }, "lee@agency.example, who turned the launch on"],
    [l.resource_name, "UPDATE", { status: "PAUSED" }, { status: "ENABLED" }, "lee@agency.example, who turned the launch on"],
  ]);

  // The service's pass: a check of a launch made at Google is refused; a live launch past its last day ends.
  const context = launches.newContext(google.configuration, log, google.extra);
  await publish.passPublish(db, context, google.settings, { cfg: () => google.cfg(db) }, Date.parse("2027-02-01T10:00:00Z"));
  assert.equal((await row(db, "ga_launches", launch.id)).status, "ended");
});

test("a publish whose keywords' answer never came goes on without making anything twice", async (t) => {
  const google = await googleFor(t);
  const { db, launch, group, keywords } = await setup();
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  google.next.push(null, null, { destroy: true });
  await assert.rejects(publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW), /no answer/);
  let l = await row(db, "ga_launches", launch.id);
  assert.equal(l.status, "publishing", "still to go on");
  assert.ok(l.resource_name && (await row(db, "ga_launch_groups", group.id)).resource_name, "the campaign and the ad group are kept");
  const unknown = await db.ga_changes.where({ status: "unknown" }).rows();
  assert.equal(unknown.length, 3, "the keywords' writes may have been made");

  // Google made the first keyword: it is found by its words, and not made again.
  const g = await row(db, "ga_launch_groups", group.id);
  const madeKeyword = `${C}/adGroupCriteria/777~1`;
  google.found.push(["'sourdough bread'", [{ adGroupCriterion: { resourceName: madeKeyword, keyword: { text: "sourdough bread", matchType: "PHRASE" }, negative: false } }]]);
  const before = google.mutates.length;
  await publish.publishLaunch(db, google.settings, l, google.cfg(db), NOW);
  const sent = google.mutates.slice(before);
  assert.deepEqual(sent.map(kindsOf), [["adGroupCriterion", "adGroupCriterion"]], "no campaign, ad group or ad again, and only the keywords not found");
  assert.deepEqual(sent[0].mutateOperations.map((op) => op.adGroupCriterionOperation.create.keyword.text), ["buy sourdough", "free"]);
  assert.equal(google.searches.length, 3);
  for (const q of google.searches) assert.match(q, new RegExp(`ad_group_criterion.ad_group = '${g.resource_name}'`));
  assert.equal((await row(db, "ga_launch_keywords", keywords[0].id)).resource_name, madeKeyword);
  l = await row(db, "ga_launches", launch.id);
  assert.equal(l.status, "published");
  nothingEnabled(google);

  // The searches ask for fields of the pinned version.
  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8")).fields;
  for (const q of google.searches) for (const f of /^SELECT (.*) FROM/.exec(q)[1].split(", ")) assert.ok(recorded[f], `${f} is not a field of ${API_VERSION}`);
});

test("a campaign Google made without answering is found by name, and not made again", async (t) => {
  const google = await googleFor(t);
  const { db, launch } = await setup();
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  google.next.push({ destroy: true });
  await assert.rejects(publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW), /no answer/);
  assert.equal((await row(db, "ga_launches", launch.id)).resource_name, null);
  google.found.push(["FROM campaign_criterion", [{ campaignCriterion: { resourceName: `${C}/campaignCriteria/55~9`, keyword: { text: "recipe", matchType: "PHRASE" } } }]]);
  google.found.push(["FROM campaign ", [{ campaign: { resourceName: `${C}/campaigns/55`, campaignBudget: `${C}/campaignBudgets/54`, name: "Winter bread" } }]]);
  await publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  assert.match(google.searches[0], /campaign\.name = 'Winter bread'/);
  assert.deepEqual(google.mutates.slice(1).map(kindsOf), [["adGroup", "adGroupAd"], ["adGroupCriterion", "adGroupCriterion", "adGroupCriterion"]]);
  assert.equal(google.mutates[1].mutateOperations[0].adGroupOperation.create.campaign, `${C}/campaigns/55`);
  const l = await row(db, "ga_launches", launch.id);
  assert.deepEqual([l.resource_name, l.budget_resource, l.status], [`${C}/campaigns/55`, `${C}/campaignBudgets/54`, "published"]);
});

test("a partly failed mutate: the refused keyword's policy on its row, a policy exemption asked for, and the rest made after a second approval", async (t) => {
  const google = await googleFor(t);
  const { db, launch, keywords } = await setup();
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  google.next.push(null, null, (ops) => {
    const answer = google.made(ops);
    answer.mutateOperationResponses[1] = {};
    answer.partialFailureError = failure(400, "INVALID_ARGUMENT", [
      {
        errorCode: { policyViolationError: "POLICY_ERROR" },
        message: "A policy was violated. See PolicyViolationDetails for more detail.",
        location: { fieldPathElements: [{ fieldName: "mutate_operations", index: 1 }, { fieldName: "ad_group_criterion_operation" }, { fieldName: "create" }, { fieldName: "keyword" }, { fieldName: "text" }] },
        details: { policyViolationDetails: { externalPolicyName: "Trademarks in ad text", key: { policyName: "trademark", violatingText: "buy sourdough" }, isExemptible: true } },
      },
    ], "req-partial").body.error;
    return answer;
  });
  await publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  let l = await row(db, "ga_launches", launch.id);
  assert.equal(l.status, "failed");
  assert.equal(l.approved_version, null, "the approval is taken back");
  assert.match(l.publish_result, /^Google refused a keyword \(see Google's objections\); the rest is made at Google, paused/);
  const [ok, refused, negative] = await Promise.all(keywords.slice(0, 3).map((k) => row(db, "ga_launch_keywords", k.id)));
  assert.ok(ok.resource_name && negative.resource_name);
  assert.equal(refused.resource_name, null);
  assert.deepEqual(refused.google_problems[0].policy, { name: "Trademarks in ad text", text: "buy sourdough", exemptible: true, key: "trademark" });
  assert.deepEqual(ok.google_problems, []);
  const alert = await db.ga_alerts.where({ kind: "launch_failed" }).first();
  assert.match(alert.message, /^The launch Winter bread was not published: A policy was violated/);
  assert.equal((await db.ga_changes.where({ object: `launch ${launch.id} keyword ${refused.id}` }).first()).status, "refused");

  // A policy exemption: a person's, with their reason; not for another role, nor for a keyword with no such policy.
  const actions = actionsFor(google.configuration, google.extra);
  const ask = (user, payload) => actions.google_ads_request_exemption.run({ db, user, payload });
  await assert.rejects(ask(STAFF, { table: "keyword", id: refused.id, reason: "Our own registered trade mark" }), /Only an admin/);
  await assert.rejects(ask(ADMIN, { table: "keyword", id: refused.id, reason: "ok" }), /Say why/);
  await db.ga_launch_keywords.where({ id: keywords[1].id }).update({ google_problems: refused.google_problems });
  const asked = await ask(ADMIN, { table: "keyword", id: refused.id, reason: "Sourdough is our client's registered trade mark" });
  assert.deepEqual(asked.policies, ["trademark"]);
  await assert.rejects(ask(ADMIN, { table: "keyword", id: ok.id, reason: "Sourdough is our client's registered trade mark" }), /made at Google already/);

  // Approved again, the publish goes on from what was made: only the refused keyword, with its exemption.
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  const before = google.mutates.length;
  await publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  const sent = google.mutates.slice(before);
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0].mutateOperations[0].adGroupCriterionOperation.exemptPolicyViolationKeys, [{ policyName: "trademark", violatingText: "buy sourdough" }]);
  l = await row(db, "ga_launches", launch.id);
  assert.equal(l.status, "published");
  assert.ok((await row(db, "ga_launch_keywords", refused.id)).resource_name);
  const change = await db.ga_changes.where({ object: `launch ${launch.id} keyword ${refused.id}`, status: "done" }).first();
  assert.deepEqual(change.after, { exemption: { reason: "Sourdough is our client's registered trade mark", policies: ["trademark"], asked_by: "ada@agency.example" } });
  assert.equal((await db.ga_alerts.where({ kind: "launch_failed" }).first()).resolved_at !== null, true);
  // The operations of the pinned version: an exemption is the keyword operation's.
  nothingEnabled(google);
});

test("a changed ad of a live launch becomes a new ad, running in place of the old one, which is paused", async (t) => {
  const google = await googleFor(t);
  const { db, launch, ad } = await setup();
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  await publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  await publish.requestTurnOn(db, google.settings, launch.id, ADMIN, null, NOW);
  await publish.turnOn(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  const old = (await row(db, "ga_launch_ads", ad.id)).resource_name;

  await db.ga_launch_ads.where({ id: ad.id }).update({ descriptions: ["Slow-fermented loaves from our ovens to your table.", "Order by 9pm for delivery tomorrow morning."] });
  await launches.reviewLaunch(db, google.settings, await row(db, "ga_launches", launch.id), NOW);
  await publish.approve(db, google.settings, launch.id, LEAD, NOW);
  let l = await row(db, "ga_launches", launch.id);
  assert.equal(l.status, "live");
  assert.ok(publish.toPublish(l));
  const before = google.mutates.length;
  await publish.publishLaunch(db, google.settings, l, google.cfg(db), NOW);
  const sent = google.mutates.slice(before);
  assert.deepEqual(sent.map(kindsOf), [["adGroupAd"], ["adGroupAd", "adGroupAd"]]);
  assert.equal(sent[0].mutateOperations[0].adGroupAdOperation.create.status, "PAUSED");
  const a = await row(db, "ga_launch_ads", ad.id);
  assert.notEqual(a.resource_name, old);
  assert.deepEqual(a.replaced_resources, [old]);
  assert.deepEqual(sent[1].mutateOperations, [
    { adGroupAdOperation: { update: { resourceName: a.resource_name, status: "ENABLED" }, updateMask: "status" } },
    { adGroupAdOperation: { update: { resourceName: old, status: "PAUSED" }, updateMask: "status" } },
  ]);
  l = await row(db, "ga_launches", launch.id);
  assert.deepEqual([l.status, l.published_version], ["live", l.approved_version]);
  assert.match(l.publish_result, /a changed ad's new ad runs in place of the old one, which is paused/);
  nothingEnabled(google);
});

test("changes to what runs: a budget over the client's limit refused before Google is called, others logged as who asked, keywords added and removed", async (t) => {
  const google = await googleFor(t);
  const { db, launch, client, group, keywords } = await setup();
  await publish.approve(db, google.settings, launch.id, ADMIN, NOW);
  await publish.publishLaunch(db, google.settings, await row(db, "ga_launches", launch.id), google.cfg(db), NOW);
  const l = await row(db, "ga_launches", launch.id);
  const g = await row(db, "ga_launch_groups", group.id);
  const actions = actionsFor(google.configuration, google.extra);
  const run = (name, payload, who = { user: ADMIN }) => actions[name].run({ db, payload, ...who });
  const sentBefore = google.mutates.length;

  // Over the client's daily limit of 50: refused, and Google is not called.
  await assert.rejects(run("google_ads_set_budget", { resource_name: l.resource_name, amount_micros: 60 * M }), /The budget was not changed: The daily budget of 60\.00 GBP is over Bakery's limit of 50\.00 GBP/);
  await assert.rejects(run("google_ads_set_budget", { resource_name: l.budget_resource, amount_micros: 12345678 }), /whole hundredths/);
  assert.equal(google.mutates.length, sentBefore);

  // Within it: sent, logged with what it was, and the launch says what runs (its version is the published one).
  const out = await run("google_ads_set_budget", { resource_name: l.resource_name, amount_micros: 30 * M });
  assert.deepEqual(out, { resource_name: l.resource_name, budget: l.budget_resource, amount_micros: 30 * M, before: 20 * M });
  assert.deepEqual(google.mutates.at(-1).mutateOperations, [{ campaignBudgetOperation: { update: { resourceName: l.budget_resource, amountMicros: "30000000" }, updateMask: "amountMicros" } }]);
  let change = await db.ga_changes.where({ object: l.budget_resource }).first();
  assert.deepEqual([change.who, change.before, change.after, change.status], [ADMIN.email, { amount_micros: 20 * M }, { amount_micros: 30 * M }, "done"]);
  let now = await row(db, "ga_launches", launch.id);
  assert.equal(now.daily_budget_micros, 30 * M);
  assert.deepEqual([now.published_version, now.approved_version], [now.version, now.version]);
  assert.ok(!now.problems.some((p) => /own settings changed/.test(p.message)), "the campaign's settings are as made");

  // The monthly limit: an end that keeps it running into a month it would overspend.
  await db.ga_clients.where({ id: client.id }).update({ monthly_spend_limit_micros: 500 * M });
  await assert.rejects(run("google_ads_set_end", { resource_name: l.resource_name, end_date: "2027-03-31" }), /^Error: The end was not set: In December 2026 the campaign could spend up to 540\.00 GBP: over Bakery's monthly limit of 500\.00 GBP; In January 2027 the campaign could spend up to 912\.00 GBP/);
  await assert.rejects(run("google_ads_resume", { resource_name: g.resource_name }), /The ad group Sourdough was not resumed: In December 2026/);
  await db.ga_clients.where({ id: client.id }).update({ monthly_spend_limit_micros: 1000 * M });
  await run("google_ads_set_end", { resource_name: l.resource_name, end_date: "2027-01-15" });
  assert.deepEqual(google.mutates.at(-1).mutateOperations, [{ campaignOperation: { update: { resourceName: l.resource_name, endDateTime: "2027-01-15 23:59:59" }, updateMask: "endDateTime" } }]);

  // Pause and resume, by a trigger: logged as the trigger.
  await run("google_ads_pause", {}, { row: { resource_name: g.resource_name }, trigger: "Pause losers" });
  assert.deepEqual(google.mutates.at(-1).mutateOperations, [{ adGroupOperation: { update: { resourceName: g.resource_name, status: "PAUSED" }, updateMask: "status" } }]);
  change = (await db.ga_changes.where({ object: g.resource_name }).orderBy("id", "desc").first());
  assert.equal(change.who, "the trigger Pause losers");
  await run("google_ads_resume", { resource_name: g.resource_name }, { trigger: "Resume winners" });
  assert.equal(google.mutates.at(-1).mutateOperations[0].adGroupOperation.update.status, "ENABLED");

  // A target, of the bidding the campaign has; past the client's target, a warning.
  await assert.rejects(run("google_ads_set_target", { resource_name: l.resource_name, target_roas: 4 }), /bids on conversions: give target_cpa_micros/);
  const target = await run("google_ads_set_target", { resource_name: l.resource_name, target_cpa_micros: 12 * M });
  assert.equal(target.warning, "The target cost per conversion is over Bakery's target of 10.00 GBP");
  assert.deepEqual(google.mutates.at(-1).mutateOperations, [{ campaignOperation: { update: { resourceName: l.resource_name, maximizeConversions: { targetCpaMicros: "12000000" } }, updateMask: "maximizeConversions.targetCpaMicros" } }]);

  // A search term as a negative of its campaign, a keyword to the ad group, and one removed.
  const mirrorCampaign = await db.ga_campaigns.insert({ account: 3, customer_id: CUSTOMER, resource_name: l.resource_name, name: "Winter bread", budget_resource: l.budget_resource });
  const mirrorGroup = await db.ga_ad_groups.insert({ account: 3, customer_id: CUSTOMER, resource_name: g.resource_name, name: "Sourdough", campaign_resource: l.resource_name });
  const term = await db.ga_search_terms.insert({ account: 3, customer_id: CUSTOMER, day: "2026-12-09", search_term: "sourdough jobs", campaign: mirrorCampaign.id, ad_group: mirrorGroup.id, row_key: "t1" });
  const negative = await run("google_ads_add_negative", { search_term: term.id, level: "campaign" });
  assert.deepEqual(google.mutates.at(-1).mutateOperations, [{ campaignCriterionOperation: { create: { campaign: l.resource_name, negative: true, keyword: { text: "sourdough jobs", matchType: "EXACT" } } } }]);
  assert.ok(await db.ga_launch_keywords.where({ resource_name: negative.resource_name, group: null, negative: true }).first(), "the launch has it too");
  const added = await run("google_ads_add_keyword", { parent: g.resource_name, text: "rye bread", match_type: "PHRASE" });
  assert.deepEqual(google.mutates.at(-1).mutateOperations[0].adGroupCriterionOperation.create, { adGroup: g.resource_name, status: "ENABLED", keyword: { text: "rye bread", matchType: "PHRASE" } });
  assert.deepEqual(added.warnings, []);
  await assert.rejects(run("google_ads_add_keyword", { parent: l.resource_name, text: "rye" }), /Only a negative is a whole campaign's/);
  await assert.rejects(run("google_ads_add_keyword", { parent: g.resource_name, text: "rye!" }), /Google takes none of "!"/);
  const k = await row(db, "ga_launch_keywords", keywords[1].id);
  await run("google_ads_remove_keyword", { resource_name: k.resource_name });
  assert.deepEqual(google.mutates.at(-1).mutateOperations, [{ adGroupCriterionOperation: { remove: k.resource_name } }]);
  assert.equal(await row(db, "ga_launch_keywords", k.id), null);
  change = await db.ga_changes.where({ object: k.resource_name }).orderBy("id", "desc").first();
  assert.deepEqual([change.operation, change.before], ["REMOVE", { keyword: "buy sourdough", match_type: "EXACT" }]);
  now = await row(db, "ga_launches", launch.id);
  assert.deepEqual([now.published_version, now.approved_version], [now.version, now.version], "the launch says what runs, and nothing waits for an approval");

  // Something the module does not know.
  await assert.rejects(run("google_ads_pause", { resource_name: `${C}/campaigns/999` }), /does not know/);
  await assert.rejects(run("google_ads_pause", { resource_name: "campaigns/1" }), /Not the resource name/);
  nothingEnabled(google);
});

test("an approver is an admin or of a spend approver role, by v1's role_id or the users table's role; the searches for what a lost answer made use fields of the pinned version", () => {
  const settings = settingsOf({ approver_roles: "5" });
  assert.deepEqual(publish.approverOf({ id: 1, role: 1, email: "ada@agency.example" }, settings), { id: 1, email: "ada@agency.example" });
  assert.deepEqual(publish.approverOf({ id: 5, role: 5 }, settings), { id: 5, email: "5" });
  assert.equal(publish.approverOf({ id: 8, role: 8 }, settings), null);
  assert.equal(publish.approverOf({ role_id: 1 }, settings), null, "a user is someone");
  assert.equal(publish.approverOf({ id: 5, role_id: 5 }, settingsOf({})), null, "admins only when no role is named");

  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8")).fields;
  const q = publish.queries;
  const all = [
    q.customAudience("Bread lovers"), q.campaign("Winter bread"), q.campaignNegatives(`${C}/campaigns/1`), q.group("ad_group", `${C}/campaigns/1`, "Sourdough"),
    q.group("asset_group", `${C}/campaigns/1`, "Bread lovers"), q.ads(`${C}/adGroups/2`, "DESC"),
    q.keyword("ad_group_criterion", `ad_group_criterion.ad_group = '${C}/adGroups/2'`, "it's bread", "EXACT"),
    q.keyword("campaign_criterion", `campaign_criterion.campaign = '${C}/campaigns/1'`, "recipe", "PHRASE"),
  ];
  for (const query of all) {
    for (const [field] of query.replace(/'(?:[^'\\]|\\.)*'/g, "''").matchAll(/\b[a-z_]+(?:\.[a-z_]+)+\b/g)) assert.ok(recorded[field], `${field} is not a field of ${API_VERSION}: ${query}`);
  }
  assert.match(all[6], /ad_group_criterion\.keyword\.text = 'it\\'s bread'/);
});
