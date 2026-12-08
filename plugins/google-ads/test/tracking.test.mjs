// Tracking and conversion actions (GA7.6): each tagging problem in words; a launch without Visits'
// suffix refused; what a campaign bids on from its goals and custom goal; an action Visits sends to
// that is missing, of the wrong kind or not primary; an action that received nothing; the stage to
// bid on; the service against the fake Google, writing rows and alerts; and fixes a person asks
// for, checked by the module and by Google, then sent through the change log.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const tracking = require("../tracking.js");
const gaql = require("../gaql.js");

const NOW = Date.parse("2026-12-08T09:00:00Z");
const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });
const rn = (collection, id) => `customers/${CUSTOMER}/${collection}/${id}`;
const { SUFFIX, suffixFor, suffixProblems, templateProblems } = tracking;
const PMAX_SUFFIX = suffixFor("PERFORMANCE_MAX");

test("each tagging problem, in words", () => {
  assert.equal(SUFFIX, "utm_source=google&utm_medium=cpc&utm_id={campaignid}&utm_content={creative}&utm_term={adgroupid}");
  assert.equal(PMAX_SUFFIX, `${SUFFIX}&assetgroup={assetgroupid}`);
  assert.deepEqual(suffixProblems(SUFFIX), []);
  assert.deepEqual(suffixProblems(`?${SUFFIX}&utm_campaign=winter`), [], "other parameters are left alone");
  assert.match(suffixProblems("")[0], /^is empty: Visits needs utm_source=google&/);
  assert.deepEqual(suffixProblems("utm_source=google&utm_medium=cpc"), ["lacks utm_id={campaignid}, utm_content={creative} and utm_term={adgroupid}"]);
  assert.deepEqual(suffixProblems(SUFFIX.replace("utm_source=google", "utm_source=adwords")), ["has utm_source=adwords where Visits needs utm_source=google"]);
  assert.deepEqual(suffixProblems(SUFFIX.replace("{campaignid}", "%7Bcampaignid%7D")), [], "as Google may write it, encoded");
  // Performance Max: the asset group, and not the ad or ad group, which Google does not fill there.
  assert.deepEqual(suffixProblems(SUFFIX, "PERFORMANCE_MAX"), ["lacks assetgroup={assetgroupid}"]);
  assert.deepEqual(suffixProblems("utm_source=google&utm_medium=cpc&utm_id={campaignid}&assetgroup={assetgroupid}", "PERFORMANCE_MAX"), []);
  assert.deepEqual(suffixProblems(PMAX_SUFFIX, "SEARCH"), [], "an account's Performance Max part is harmless elsewhere");

  // Tracking templates: the landing page kept, no utm_ of their own.
  assert.deepEqual(templateProblems(null), []);
  assert.deepEqual(templateProblems("{lpurl}?src=ads"), []);
  assert.deepEqual(templateProblems("https://track.example/c?u={escapedlpurl}"), []);
  assert.deepEqual(templateProblems("https://track.example/c?id=1"), ["does not contain {lpurl}, so visitors may not land on the final URL with its suffix"]);
  assert.deepEqual(templateProblems("{lpurl}?utm_source=ads&utm_medium=x"), ["sets utm_source, utm_medium of its own, which may replace the suffix's"]);

  // The account: auto-tagging off (not when it is not read yet), its own suffix and template.
  assert.deepEqual(tracking.accountTracking({ auto_tagging: null }), []);
  assert.deepEqual(tracking.accountTracking({ auto_tagging: true, final_url_suffix: SUFFIX }), []);
  const acctProblems = tracking.accountTracking({ auto_tagging: false, final_url_suffix: "utm_source=google", tracking_url_template: "https://t.example/x" });
  assert.equal(acctProblems.length, 3);
  assert.match(acctProblems[0], /^auto-tagging is off, so Google adds no gclid/);
  assert.match(acctProblems[1], /^its final URL suffix lacks utm_medium=cpc, /);
  assert.match(acctProblems[2], /^its tracking template does not contain \{lpurl\}/);

  // A campaign: its own suffix, or else the account's; and its ads' and asset groups' own.
  const good = { auto_tagging: true, final_url_suffix: SUFFIX };
  const search = { channel_type: "SEARCH", final_url_suffix: null };
  assert.deepEqual(tracking.campaignTracking(good, search), []);
  assert.deepEqual(tracking.campaignTracking({ final_url_suffix: null }, search), [`has no final URL suffix, its own or the account's: Visits needs ${SUFFIX}`]);
  assert.deepEqual(tracking.campaignTracking({ final_url_suffix: "utm_source=google&utm_medium=cpc&utm_id={campaignid}" }, search), [
    "its final URL suffix (the account's) lacks utm_content={creative} and utm_term={adgroupid}",
  ]);
  assert.deepEqual(tracking.campaignTracking({ final_url_suffix: null }, { ...search, final_url_suffix: SUFFIX }), [], "its own is enough");
  assert.deepEqual(tracking.campaignTracking(good, { ...search, final_url_suffix: "x=1" })[0].startsWith("its final URL suffix (its own) lacks utm_source=google"), true);
  const pmax = { channel_type: "PERFORMANCE_MAX", final_url_suffix: null };
  assert.deepEqual(tracking.campaignTracking(good, pmax), ["its final URL suffix (the account's) lacks assetgroup={assetgroupid}"]);
  const groups = [
    { name: "Bread", status: "ENABLED", final_url_suffix: "utm_source=google" },
    { name: "Cakes", status: "ENABLED", final_url_suffix: PMAX_SUFFIX },
    { name: "Old", status: "REMOVED", final_url_suffix: "x=1" },
  ];
  assert.deepEqual(tracking.campaignTracking(good, { ...pmax, final_url_suffix: PMAX_SUFFIX }, { assetGroups: groups }), [
    'the asset group "Bread" has a final URL suffix of its own, which lacks utm_medium=cpc, utm_id={campaignid} and assetgroup={assetgroupid}',
  ]);
  const ads = [1, 2, 3, 4].map((i) => ({ google_id: String(i), status: "ENABLED", final_url_suffix: "utm_source=google" }));
  assert.match(tracking.campaignTracking(good, search, { ads })[0], /^the ads "1", "2", "3" and 1 more have a final URL suffix of their own, which lacks utm_medium=cpc/);

  // A fix keeps what else the suffix had.
  assert.equal(tracking.mergedSuffix("utm_source=old&ref=newsletter"), `${SUFFIX}&ref=newsletter`);
  assert.equal(tracking.mergedSuffix(null, "PERFORMANCE_MAX"), PMAX_SUFFIX);
});

test("a launch without Visits' suffix cannot be saved (GA8's check)", () => {
  assert.match(tracking.launchProblems({ channel_type: "SEARCH" })[0], /^its final URL suffix is empty: Visits needs/);
  assert.deepEqual(tracking.launchProblems({ channel_type: "SEARCH", final_url_suffix: suffixFor("SEARCH") }), []);
  assert.deepEqual(tracking.launchProblems({ channel_type: "PERFORMANCE_MAX", final_url_suffix: SUFFIX }), ["its final URL suffix lacks assetgroup={assetgroupid}"]);
  assert.deepEqual(tracking.launchProblems({ channel_type: "PERFORMANCE_MAX", final_url_suffix: PMAX_SUFFIX }), []);
});

const action = (id, name, more = {}) => ({
  id: Number(id),
  resource_name: rn("conversionActions", id),
  name,
  type: "UPLOAD_CLICKS",
  status: "ENABLED",
  category: "PURCHASE",
  origin: "WEBSITE",
  primary_for_goal: true,
  at_google: true,
  ...more,
});
const ACTIONS = [
  action("81", "purchase", { last_conversion_date: "2026-12-06" }),
  action("82", "lead", { type: "WEBPAGE", category: "SUBMIT_LEAD_FORM" }),
  action("83", "signup", { category: "SIGNUP", primary_for_goal: false }),
  action("84", "old", { status: "REMOVED" }),
];
const GOALS = [
  { category: "PURCHASE", origin: "WEBSITE", biddable: true },
  { category: "SUBMIT_LEAD_FORM", origin: "WEBSITE", biddable: false },
];

test("what a campaign bids on, an action not primary, and an action that received nothing", () => {
  const names = (rows) => rows.map((a) => a.name);
  assert.deepEqual(names(tracking.bidsOn(ACTIONS, GOALS, null, new Map())), ["purchase"], "a category its goals do not bid on is left out");
  assert.deepEqual(names(tracking.bidsOn(ACTIONS, [], null, new Map())), ["lead", "purchase"], "goals not read yet: every primary action");
  // A custom goal's actions, primary or not; a removed custom goal counts for nothing.
  const custom = new Map([[7, { id: 7, status: "ENABLED", conversion_actions: [rn("conversionActions", "83")] }]]);
  assert.deepEqual(names(tracking.bidsOn(ACTIONS, GOALS, { custom_goal: 7 }, custom)), ["purchase", "signup"]);
  custom.get(7).status = "REMOVED";
  assert.deepEqual(names(tracking.bidsOn(ACTIONS, GOALS, { custom_goal: 7 }, custom)), ["purchase"]);

  // The sentence, and the problems.
  const today = "2026-12-08";
  const bidding = { bidding_strategy_type: "MAXIMIZE_CONVERSIONS" };
  const purchase = ACTIONS[0];
  assert.deepEqual(tracking.campaignConversions(bidding, [purchase], today, { purchase: 12 }), {
    note: 'Bids on "purchase" (last received 2 days ago, 12 in the last 30 days).',
    problem: null,
  });
  assert.deepEqual(tracking.campaignConversions(bidding, [purchase], today), { note: 'Bids on "purchase" (last received 2 days ago).', problem: null });
  const stale = { ...purchase, last_conversion_date: "2026-11-20", last_received_at: "2026-11-26 10:00:00" };
  const never = { ...ACTIONS[2], last_conversion_date: null };
  assert.deepEqual(tracking.campaignConversions(bidding, [stale, never], today, {}), {
    note: 'Bids on "purchase" (last received 12 days ago, none in the last 30 days) and "signup" (never received, none in the last 30 days).',
    problem: 'bids on conversions, but "purchase" has received nothing for 12 days and "signup" has never received a conversion',
  });
  assert.match(tracking.campaignConversions(bidding, [], today).problem, /^bids on conversions, but on no conversion action/);
  assert.deepEqual(tracking.campaignConversions({ bidding_strategy_type: "MANUAL_CPC" }, [], today), { note: "Does not bid on conversions: its bidding is manual cpc.", problem: null });

  // The actions Visits sends to: at the account, imports from clicks, primary.
  assert.deepEqual(tracking.visitsActionProblems(ACTIONS, ["purchase", "lead", "signup", "old", "refund"]), [
    '"lead" is of the kind WEBPAGE, not an import of conversions from clicks (UPLOAD_CLICKS), so Visits cannot send to it',
    '"signup" is secondary, so no campaign bids on it but through a custom goal',
    'it has no conversion action "old", which Visits sends to',
    'it has no conversion action "refund", which Visits sends to',
  ]);
});

test("the stage to bid on: the furthest with enough conversions a month", () => {
  const stages = ["lead", "qualified", "opportunity", "won"];
  assert.equal(tracking.MIN_MONTHLY, 30);
  assert.equal(tracking.stageSuggestion(["lead"], { lead: 50 }), null, "one stage is no choice");
  assert.equal(tracking.stageSuggestion(stages, null), null, "nothing read yet");
  assert.equal(
    tracking.stageSuggestion(stages, { lead: 120, qualified: 41, opportunity: 9, won: 2 }, [{ name: "lead" }]),
    'Bid on "qualified", the furthest stage with 30 conversions or more in the last 30 days ("lead" 120, "qualified" 41, "opportunity" 9, "won" 2), which Google\'s bidding needs to learn from. It bids on "lead" now.',
  );
  assert.match(tracking.stageSuggestion(stages, { lead: 120, qualified: 41 }, [{ name: "qualified" }]), /It does\.$/);
  assert.equal(
    tracking.stageSuggestion(stages, { lead: 12, qualified: 3 }),
    'No stage had 30 conversions in the last 30 days ("lead" 12, "qualified" 3, "opportunity" 0, "won" 0): bid on "lead", which had the most, until a later stage has enough.',
  );
  assert.deepEqual(tracking.stagesOf({ conversion_stages: " lead\n\nqualified\r\nlead\n" }), ["lead", "qualified"]);
});

//
// The service, against the fake Google
//

/** Google's answers to the service's two searches and its mutates; `refuse` a mutate's validation. */
function routes(state) {
  return [
    [
      (req) => req.path.endsWith("googleAds:searchStream"),
      (req) => {
        const q = req.body.query;
        if (/FROM conversion_action/.test(q)) {
          assert.equal(q, tracking.LAST_RECEIVED);
          return [{ results: state.lastReceived, requestId: "r1" }];
        }
        assert.match(q, /FROM campaign WHERE metrics\.all_conversions > 0 AND segments\.date BETWEEN '\d{4}-\d\d-\d\d' AND '\d{4}-\d\d-\d\d'$/);
        state.countQueries.push(q);
        return [{ results: state.counts, requestId: "r2" }];
      },
    ],
    [
      (req) => req.path.endsWith("googleAds:mutate"),
      (req) => {
        state.mutates.push(req.body);
        if (state.refuse && req.body.validateOnly) {
          return failure(400, "INVALID_ARGUMENT", [{ errorCode: { urlFieldError: "INVALID_TAG_IN_FINAL_URL_SUFFIX" }, message: "The final URL suffix has an invalid tag." }]);
        }
        if (req.body.validateOnly) return {};
        const op = req.body.mutateOperations[0];
        const update = Object.values(op)[0].update;
        const key = Object.keys(op)[0].replace(/Operation$/, "Result");
        return { mutateOperationResponses: [{ [key]: { resourceName: update.resourceName } }] };
      },
    ],
  ];
}

async function setup(t, { stages = null, visits = "purchase" } = {}) {
  const state = {
    lastReceived: [
      { conversionAction: { resourceName: rn("conversionActions", "81") }, metrics: { conversionLastConversionDate: "2026-12-06", conversionLastReceivedRequestDateTime: "2026-12-07 08:00:00" } },
      // Never received: Google answers the epoch, on the account's clock.
      { conversionAction: { resourceName: rn("conversionActions", "83") }, metrics: { conversionLastReceivedRequestDateTime: "1970-01-01 01:00:00" } },
    ],
    counts: [
      { campaign: { resourceName: rn("campaigns", "21") }, segments: { conversionAction: rn("conversionActions", "81") }, metrics: { allConversions: 12 } },
      { campaign: { resourceName: rn("campaigns", "22") }, segments: { conversionAction: rn("conversionActions", "82") }, metrics: { allConversions: 40.5 } },
    ],
    mutates: [],
    countQueries: [],
  };
  const g = await fakeGoogleAds(t, { routes: routes(state) });
  const db = fakeDb();
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", conversion_stages: stages });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const acct = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP",
    time_zone: "Europe/London", reachable: true, auto_tagging: false, final_url_suffix: null, mirror_full_at: new Date(NOW - HOUR).toISOString(),
  });
  const mirrored = (more) => ({ account: acct.id, customer_id: CUSTOMER, at_google: true, ...more });
  for (const a of ACTIONS) {
    const { id, last_conversion_date, ...rest } = a;
    await db.ga_conversion_actions.insert(mirrored({ ...rest, google_id: id }));
  }
  const search = await db.ga_campaigns.insert(mirrored({ resource_name: rn("campaigns", "21"), name: "Search - Bakery", status: "ENABLED", channel_type: "SEARCH", bidding_strategy_type: "MAXIMIZE_CONVERSIONS", final_url_suffix: SUFFIX }));
  const pmax = await db.ga_campaigns.insert(mirrored({ resource_name: rn("campaigns", "22"), name: "PMax - Bakery", status: "ENABLED", channel_type: "PERFORMANCE_MAX", bidding_strategy_type: "MAXIMIZE_CONVERSIONS", final_url_suffix: SUFFIX }));
  const paused = await db.ga_campaigns.insert(mirrored({ resource_name: rn("campaigns", "23"), name: "Display - Old", status: "PAUSED", channel_type: "DISPLAY", bidding_strategy_type: "MANUAL_CPC" }));
  const group = await db.ga_asset_groups.insert(mirrored({ resource_name: rn("assetGroups", "91"), name: "Bread", status: "ENABLED", campaign: pmax.id, campaign_resource: pmax.resource_name }));
  for (const [c, category, biddable] of [
    [search, "PURCHASE", true],
    [search, "SUBMIT_LEAD_FORM", false],
    [pmax, "PURCHASE", false],
    [pmax, "SUBMIT_LEAD_FORM", true],
  ]) {
    await db.ga_campaign_goals.insert(mirrored({ resource_name: rn("campaignConversionGoals", `${c.google_id || c.id}~${category}~WEBSITE`), campaign: c.id, category, origin: "WEBSITE", biddable }));
  }
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = tracking.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard", visits_actions: visits }, log, extra);
  const pass = (now = NOW) => tracking.pass(db, context, now);
  const campaign = async (id) => await db.ga_campaigns.where({ id }).first();
  const alert = (kind) => db.data.ga_alerts.find((a) => a.kind === kind && !a.resolved_at);
  return { g, db, state, client, acct, search, pmax, paused, group, context, pass, campaign, alert };
}

const searches = (g) => g.calls.filter((c) => c.path.endsWith("googleAds:searchStream")).length;

test("the service checks an account: rows written, an alert for tagging and one for conversions", async (t) => {
  const { g, db, state, acct, search, pmax, paused, pass, campaign, alert } = await setup(t, { visits: "purchase\nlead\nsignup" });
  await pass();
  assert.equal(searches(g), 2, "two searches an account");
  assert.match(state.countQueries[0], /BETWEEN '2026-11-09' AND '2026-12-08'$/, "the last 30 days, the account's, today included");

  // When each action last received a conversion, on its row.
  const purchase = db.data.ga_conversion_actions.find((a) => a.name === "purchase");
  assert.deepEqual([purchase.last_conversion_date, purchase.last_received_at], ["2026-12-06", "2026-12-07 08:00:00"]);
  const signup = db.data.ga_conversion_actions.find((a) => a.name === "signup");
  assert.deepEqual([signup.last_conversion_date, signup.last_received_at], [null, null], "the epoch is never");

  const s = await campaign(search.id);
  assert.equal(s.tracking_problem, null);
  assert.deepEqual(s.bids_on, ["purchase"]);
  assert.deepEqual(s.conversions_30d, { purchase: 12 });
  assert.equal(s.conversions_note, 'Bids on "purchase" (last received yesterday, 12 in the last 30 days).');
  assert.equal(s.conversion_problem, null);

  const p = await campaign(pmax.id);
  assert.equal(p.tracking_problem, "its final URL suffix (its own) lacks assetgroup={assetgroupid}");
  assert.deepEqual(p.bids_on, ["lead"]);
  assert.equal(p.conversion_problem, 'bids on conversions, but "lead" has never received a conversion');

  const d = await campaign(paused.id);
  assert.equal(d.tracking_problem, `has no final URL suffix, its own or the account's: Visits needs ${SUFFIX}`);
  assert.equal(d.conversions_note, "Does not bid on conversions: its bidding is manual cpc.");

  const a = await db.ga_accounts.where({ id: acct.id }).first();
  assert.match(a.tracking_problem, /^auto-tagging is off/);
  assert.equal(
    a.conversion_problem,
    '"lead" is of the kind WEBPAGE, not an import of conversions from clicks (UPLOAD_CLICKS), so Visits cannot send to it; "signup" is secondary, so no campaign bids on it but through a custom goal',
  );
  assert.equal(a.tracking_checked_at, new Date(NOW).toISOString());

  // One alert each, about the account; a paused campaign is on its row only.
  assert.equal(
    alert("tracking").message,
    `Google Ads account Bakery ads (${CUSTOMER.slice(0, 3)}-${CUSTOMER.slice(3, 6)}-${CUSTOMER.slice(6)}): auto-tagging is off, so Google adds no gclid and Visits cannot send its conversions to Google; the campaign "PMax - Bakery" its final URL suffix (its own) lacks assetgroup={assetgroupid}`,
  );
  assert.match(alert("conversions").message, /: "lead" is of the kind WEBPAGE.*; the campaign "PMax - Bakery" bids on conversions, but "lead" has never received a conversion$/);

  // Not due again until the next whole read, or a day.
  await pass(NOW + HOUR);
  assert.equal(searches(g), 2);
  await db.ga_accounts.where({ id: acct.id }).update({ mirror_full_at: new Date(NOW + 2 * HOUR).toISOString(), mirror_job: { reads: [] } });
  await pass(NOW + 3 * HOUR);
  assert.equal(searches(g), 2, "not while a whole read is going on");
  await db.ga_accounts.where({ id: acct.id }).update({ mirror_job: null });
  await pass(NOW + 3 * HOUR);
  assert.equal(searches(g), 4, "after it");
  await pass(NOW + 3 * HOUR + DAY);
  assert.equal(searches(g), 6, "and daily");
});

test("the stage to bid on is written on each campaign of a client with stages, and checked again without Google when they change", async (t) => {
  const { g, db, client, search, pmax, context, pass, campaign } = await setup(t, { stages: "lead\npurchase" });
  await pass();
  assert.match((await campaign(pmax.id)).stage_suggestion, /^Bid on "lead", the furthest stage with 30 conversions or more .*\("lead" 40\.5, "purchase" 0\).* It does\.$/);
  assert.match((await campaign(search.id)).stage_suggestion, /^No stage had 30 conversions .*: bid on "purchase", which had the most, until a later stage has enough\. It does\.$/);
  // The stages change (the service hears it): written again from what was read, without a search.
  await db.ga_clients.where({ id: client.id }).update({ conversion_stages: "purchase\nlead" });
  context.again.add(db.data.ga_accounts[0].id);
  await pass(NOW + HOUR);
  assert.equal(searches(g), 2);
  assert.match((await campaign(pmax.id)).stage_suggestion, /^Bid on "lead", .*\("purchase" 0, "lead" 40\.5\)/);
});

test("fixes: refused by the module before Google is called, refused by Google's check, and sent through the change log", async (t) => {
  const { g, db, state, acct, search, pmax, group, pass, campaign } = await setup(t);
  const fix = async (more) => (await db.ga_tracking_fixes.insert({ account: acct.id, ...more })).id;
  const row = async (id) => await db.ga_tracking_fixes.where({ id }).first();

  // The module's own refusals: nothing reaches Google.
  const onCampaign = await fix({ campaign: search.id, auto_tagging: true });
  const bad = await fix({ campaign: search.id, final_url_suffix: "utm_source=google" });
  const nothing = await fix({ set_suffix: false });
  const wrongGroup = await fix({ campaign: search.id, asset_group: group.id });
  await pass();
  assert.deepEqual(state.mutates, []);
  assert.deepEqual([(await row(onCampaign)).status, (await row(onCampaign)).problem], ["refused", "auto-tagging is the account's: leave the campaign and asset group empty"]);
  assert.equal((await row(bad)).problem, "the final URL suffix lacks utm_medium=cpc, utm_id={campaignid}, utm_content={creative} and utm_term={adgroupid}");
  assert.match((await row(nothing)).problem, /asks for nothing/);
  assert.equal((await row(wrongGroup)).problem, "the asset group is not the campaign's");

  // Google's check refuses it: nothing sent for real, nothing logged.
  state.refuse = true;
  const refused = await fix({ campaign: pmax.id });
  await pass(NOW + 1);
  assert.equal(state.mutates.length, 1);
  assert.equal(state.mutates[0].validateOnly, true);
  assert.match((await row(refused)).problem, /^Google would not take it: The final URL suffix has an invalid tag\./);
  assert.equal(db.data.ga_changes.length, 0);
  state.refuse = false;

  // The account's auto-tagging and suffix: checked, then sent, logged, and on the rows at once.
  const account = await fix({ auto_tagging: true, requested_by: 1 });
  const onPmax = await fix({ campaign: pmax.id });
  const onGroup = await fix({ asset_group: group.id, final_url_suffix: `${PMAX_SUFFIX}&ref=bread` });
  await pass(NOW + 2);
  const sent = state.mutates.slice(1);
  assert.deepEqual(sent.map((b) => !!b.validateOnly), [true, false, true, false, true, false]);
  assert.deepEqual(sent[1].mutateOperations, [
    { customerOperation: { update: { autoTaggingEnabled: true, finalUrlSuffix: SUFFIX, resourceName: `customers/${CUSTOMER}` }, updateMask: "autoTaggingEnabled,finalUrlSuffix" } },
  ]);
  assert.deepEqual(sent[3].mutateOperations, [{ campaignOperation: { update: { finalUrlSuffix: PMAX_SUFFIX, resourceName: pmax.resource_name }, updateMask: "finalUrlSuffix" } }]);
  assert.deepEqual(sent[5].mutateOperations, [{ assetGroupOperation: { update: { finalUrlSuffix: `${PMAX_SUFFIX}&ref=bread`, resourceName: group.resource_name }, updateMask: "finalUrlSuffix" } }]);
  for (const id of [account, onPmax, onGroup]) assert.deepEqual([(await row(id)).status, (await row(id)).problem], ["done", null]);
  // Nothing but the two fields is ever in an update.
  for (const b of sent) for (const op of b.mutateOperations) for (const mask of Object.values(op)[0].updateMask.split(",")) assert.ok(["autoTaggingEnabled", "finalUrlSuffix"].includes(mask), mask);

  // The change log: one row each, the person who asked, before and after.
  assert.deepEqual(
    db.data.ga_changes.map((c) => [c.origin, c.resource_type, c.operation, c.status, c.object, c.who]),
    [
      ["module", "CUSTOMER", "UPDATE", "done", `customers/${CUSTOMER}`, "user 1"],
      ["module", "CAMPAIGN", "UPDATE", "done", pmax.resource_name, "tracking service"],
      ["module", "ASSET_GROUP", "UPDATE", "done", group.resource_name, "tracking service"],
    ],
  );
  assert.deepEqual([db.data.ga_changes[0].before, db.data.ga_changes[0].after], [{ auto_tagging: false, final_url_suffix: null }, { auto_tagging: true, final_url_suffix: SUFFIX }]);

  // The rows say so, and the account is checked again: no tagging problem is left.
  const a = await db.ga_accounts.where({ id: acct.id }).first();
  assert.deepEqual([a.auto_tagging, a.final_url_suffix], [true, SUFFIX]);
  assert.equal((await campaign(pmax.id)).final_url_suffix, PMAX_SUFFIX);
  assert.equal(a.tracking_problem, null);
  assert.equal((await campaign(pmax.id)).tracking_problem, null);
  assert.equal(db.data.ga_alerts.find((x) => x.kind === "tracking").resolved_at, new Date(NOW + 2).toISOString());
});

test("the service's searches select fields of the pinned version", async () => {
  const { readFileSync } = await import("node:fs");
  const { API_VERSION } = require("../settings.js");
  const recorded = JSON.parse(readFileSync(new URL(`./fixtures/fields-${API_VERSION}.json`, import.meta.url), "utf8")).fields;
  for (const q of [tracking.LAST_RECEIVED, tracking.countsQuery("Europe/London", NOW)]) for (const f of gaql.selected(q)) assert.ok(recorded[f], f);
});
