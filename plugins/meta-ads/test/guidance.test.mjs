// Guidance (MA9.5): each built-in rule against a recorded mirror and history, a rule switched off
// or given other thresholds for one client, a dismissed alert, alerts emailed through a trigger,
// and the weekly summary. Nothing here calls Meta: the guidance service has no Graph client.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const rules = require("../rules.js");
const guidance = require("../guidance.js");

// Wednesday 10 March 2027, 09:00 UTC.
const T0 = Date.parse("2027-03-10T09:00:00Z");
const MINUTE = 60 * 1000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const log = { info() {}, warn() {}, error() {}, debug() {} };

const day = (d) => `2027-03-${String(d).padStart(2, "0")}`;

/**
 * A client with one ad account, recorded as the sync service would have left it:
 * - campaign 601, on, with ad set 701 (sales, in limited learning) and its ads 801, which people
 *   are tired of (frequency rising, CTR falling), and 802;
 * - campaign 602, on since the 1st, with an ad on, that has spent nothing;
 * - ad 804, refused by Meta's review, and ad 805, refused too but made by a launch;
 * - ad 801's landing page, whose brief was retired.
 */
async function recorded() {
  const db = fakeDb();
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR", monthly_spend_limit: 100000, target_cost_per_result: 2000 });
  const other = await db.ma_clients.insert({ name: "Quiet client", currency: "EUR" });
  const account = await db.ma_accounts.insert({ meta_id: "111", name: "Client Ltd ads", client: client.id, currency: "EUR", insights_recent_at: new Date(T0 - 30 * MINUTE).toISOString() });
  await db.ma_accounts.insert({ meta_id: "333", name: "Nobody's", currency: "EUR" });
  const campaign = await db.ma_campaigns.insert({ meta_id: "601", account: account.id, name: "Spring", status: "ACTIVE", effective_status: "ACTIVE", created_time: "2027-02-01T10:00:00Z", start_time: "2027-02-01T10:00:00Z" });
  const quiet = await db.ma_campaigns.insert({ meta_id: "602", account: account.id, name: "Quiet", status: "ACTIVE", effective_status: "ACTIVE", created_time: "2027-03-01T10:00:00Z" });
  const adset = await db.ma_adsets.insert({ meta_id: "701", account: account.id, name: "Denmark", campaign: campaign.id, campaign_meta_id: "601", effective_status: "ACTIVE", optimization_goal: "OFFSITE_CONVERSIONS", conversion_event: "PURCHASE", learning_stage: "FAIL" });
  const quietSet = await db.ma_adsets.insert({ meta_id: "702", account: account.id, name: "Sweden", campaign: quiet.id, campaign_meta_id: "602", effective_status: "ACTIVE", learning_stage: "LEARNING" });
  const ad = (meta_id, more) => db.ma_ads.insert({ meta_id, account: account.id, name: `Ad ${meta_id}`, campaign: campaign.id, adset: adset.id, campaign_meta_id: "601", adset_meta_id: "701", effective_status: "ACTIVE", ...more });
  await ad("801");
  await ad("802");
  await ad("803", { campaign: quiet.id, adset: quietSet.id, campaign_meta_id: "602", adset_meta_id: "702" });
  await ad("804", { effective_status: "DISAPPROVED", refused_because: "The picture shows a before and after" });
  await ad("805", { effective_status: "DISAPPROVED", refused_because: "Too much text" });
  const launch = await db.ma_launches.insert({ name: "Launch", client: client.id, account: account.id, objective: "OUTCOME_SALES", status: "live" });
  const launchSet = await db.ma_launch_adsets.insert({ launch: launch.id, name: "Launched ad set" });
  await db.ma_launch_ads.insert({ launch: launch.id, adset: launchSet.id, name: "Launched ad", meta_id: "805" });
  await db.ma_landing_pages.insert({ ad_meta_id: "801", ad_name: "Ad 801", client: client.id, account: account.id, address: "https://shop.example.com/landing/spring", problem: "its brief is retired", checked_at: new Date(T0).toISOString() });

  const row = (ad_meta_id, d, more) =>
    db.ma_insights.insert({ account: account.id, campaign_meta_id: "601", adset_meta_id: "701", ad_meta_id, day: day(d), currency: "EUR", impressions: 1000, clicks: 20, frequency: 1.2, result_type: "purchase", ...more });
  // Ad 801, the 3rd to the 9th: people see it more often and click less; 40 EUR a day for one sale.
  const frequency = [1.2, 1.3, 1.4, 1.7, 1.9, 2.2, 2.4];
  const clicks = [30, 29, 28, 24, 18, 15, 12];
  for (let i = 0; i < 7; i++) await row("801", 3 + i, { frequency: frequency[i], clicks: clicks[i], spend: 40, results: 1, purchases: 1 });
  // Ad 802, from the 1st: 20 EUR a day, steady, no sale.
  for (let d = 1; d <= 9; d++) await row("802", d, { spend: 20, results: 0 });
  return { db, client, other, account, campaign, quiet, adset };
}

const open = (db, kind) => db.data.ma_alerts.filter((a) => (!kind || a.kind === kind) && !a.resolved_at);
const objects = (db, kind) => open(db, kind).map((a) => a.object).sort();

test("each built-in rule raises its alert from a recorded mirror and history, and nothing is sent to Meta", async () => {
  const { db, client } = await recorded();
  const counts = await rules.evaluate(db, T0);
  assert.deepEqual(counts, { tired_creative: 1, pacing: 1, not_spending: 1, cost_above_target: 1, limited_learning: 1, ad_refused: 1, landing_page: 1 });

  // The rules for all clients are made, one per kind, with the defaults.
  const kinds = db.data.ma_rules.map((r) => r.kind);
  assert.deepEqual(kinds, Object.keys(rules.KINDS));
  assert.deepEqual(db.data.ma_rules.find((r) => r.kind === "cost_above_target").thresholds, { days: 3 });

  const [tired] = open(db, "tired_creative");
  assert.equal(tired.object, "801");
  assert.match(tired.message, /frequency 1\.3 → 2\.17/);
  assert.match(tired.message, /CTR 2\.9% → 1\.5%/);
  assert.equal(tired.details.action, "meta_ads_pause");

  // 460 EUR in the eight days before today, so about 1,584 EUR in March, against 1,000.
  const [pacing] = open(db, "pacing");
  assert.equal(pacing.object, `client ${client.id} 2027-03`);
  assert.match(pacing.message, /on course to spend about 1584\.44 EUR this month, against its monthly limit of 1000\.00 EUR \(460\.00 EUR spent so far\)/);

  assert.deepEqual(objects(db, "not_spending"), ["602"]);
  assert.match(open(db, "not_spending")[0].message, /spent nothing since 2027-03-09/);
  // 60 EUR a day for one sale, against 20.
  assert.deepEqual(objects(db, "cost_above_target"), ["701"]);
  assert.match(open(db, "cost_above_target")[0].message, /on each of the last 3 days: 60\.00, 60\.00, 60\.00/);
  assert.deepEqual(objects(db, "limited_learning"), ["701"]);
  // The launch's refused ad is the launches service's to raise.
  assert.deepEqual(objects(db, "ad_refused"), ["804"]);
  assert.match(open(db, "ad_refused")[0].message, /before and after/);
  assert.deepEqual(objects(db, "landing_page"), ["801"]);
  assert.match(open(db, "landing_page")[0].message, /but its brief is retired/);
  // Every alert is the client's: the quiet client and the account without one raise nothing.
  assert.ok(open(db).every((a) => a.client === client.id));

  // Again, nothing changes: an open alert is not raised twice.
  await rules.evaluate(db, T0 + 15 * MINUTE);
  assert.equal(db.data.ma_alerts.length, 7);
  assert.equal(db.data.ma_changes.length, 0, "rules suggest; nothing is sent to Meta");
});

test("a rule ends its alert when the problem goes", async () => {
  const { db } = await recorded();
  await rules.evaluate(db, T0);
  // The quiet campaign spends; the ad set learns; the refused ad is fixed; the page is published.
  await db.ma_insights.insert({ account: db.data.ma_accounts[0].id, campaign_meta_id: "602", adset_meta_id: "702", ad_meta_id: "803", day: day(10), currency: "EUR", spend: 3 });
  await db.ma_adsets.where({ meta_id: "701" }).update({ learning_stage: "SUCCESS" });
  await db.ma_ads.where({ meta_id: "804" }).update({ effective_status: "ACTIVE", refused_because: null });
  await db.ma_landing_pages.where({ ad_meta_id: "801" }).update({ problem: null });
  await rules.evaluate(db, T0 + HOUR);
  assert.deepEqual(open(db).map((a) => a.kind).sort(), ["cost_above_target", "pacing", "tired_creative"]);
  assert.ok(db.data.ma_alerts.filter((a) => a.resolved_at).every((a) => a.resolved_at === new Date(T0 + HOUR).toISOString()));
});

test("the rules that do not see a problem: steady clicks, too few impressions, a new campaign, no target", async () => {
  const { db, client } = await recorded();
  // Steady CTR for ad 801; too few impressions would also keep it quiet.
  await db.ma_insights.where({ ad_meta_id: "801" }).update({ clicks: 25 });
  // A campaign made yesterday has had no time to spend.
  await db.ma_campaigns.where({ meta_id: "602" }).update({ created_time: new Date(T0 - 20 * HOUR).toISOString() });
  // No target, and a limit far above the month's course.
  await db.ma_clients.where({ id: client.id }).update({ target_cost_per_result: null, monthly_spend_limit: 500000 });
  const counts = await rules.evaluate(db, T0);
  assert.deepEqual([counts.tired_creative, counts.not_spending, counts.cost_above_target, counts.pacing], [0, 0, 0, 0]);

  // Passing the limit is said so, whatever the course.
  await db.ma_clients.where({ id: client.id }).update({ monthly_spend_limit: 40000 });
  await rules.evaluate(db, T0);
  assert.match(open(db, "pacing")[0].message, /has spent 460\.00 EUR this month, passing its monthly limit of 400\.00 EUR/);

  // An account whose history was not read lately is not taken to have spent nothing.
  await db.ma_campaigns.where({ meta_id: "602" }).update({ created_time: "2027-03-01T10:00:00Z" });
  await db.ma_accounts.where({ meta_id: "111" }).update({ insights_recent_at: new Date(T0 - 5 * HOUR).toISOString() });
  assert.equal((await rules.evaluate(db, T0)).not_spending, 0);
});

test("a client's own rule: switched off, other thresholds, and a threshold that is not a number", async () => {
  const { db, client } = await recorded();
  await rules.evaluate(db, T0);
  await db.ma_rules.insert({ kind: "tired_creative", client: client.id, enabled: false });
  await db.ma_rules.insert({ kind: "cost_above_target", client: client.id, thresholds: { days: 12 } });
  const all = db.data.ma_rules.find((r) => r.kind === "not_spending" && r.client === null);
  await db.ma_rules.where({ id: all.id }).update({ thresholds: { days: "two", weeks: 1 } });
  const counts = await rules.evaluate(db, T0 + HOUR);
  // Off for the client: its alert ends. Twelve days of history are not there: no alert.
  assert.equal(counts.tired_creative, 0);
  assert.equal(counts.cost_above_target, 0);
  assert.deepEqual(open(db).map((a) => a.kind).sort(), ["ad_refused", "landing_page", "limited_learning", "not_spending", "pacing"]);
  // The default is used, and the row says what is wrong with it.
  assert.equal(db.data.ma_rules.find((r) => r.id === all.id).problem, 'days must be a number, not "two"; weeks is not a threshold of not_spending (it has days)');
  await db.ma_rules.where({ id: all.id }).update({ thresholds: { days: 2 } });
  await rules.evaluate(db, T0 + 2 * HOUR);
  assert.equal(db.data.ma_rules.find((r) => r.id === all.id).problem, null);
});

test("a dismissed alert stays dismissed while the problem lasts, and comes back as a new one after it ended", async () => {
  const { db } = await recorded();
  await rules.evaluate(db, T0);
  const [learning] = open(db, "limited_learning");
  await db.ma_alerts.where({ id: learning.id }).update({ dismissed: true });
  await rules.evaluate(db, T0 + HOUR);
  assert.equal(db.data.ma_alerts.filter((a) => a.kind === "limited_learning").length, 1);
  await db.ma_adsets.where({ meta_id: "701" }).update({ learning_stage: "SUCCESS" });
  await rules.evaluate(db, T0 + 2 * HOUR);
  assert.ok(db.data.ma_alerts.find((a) => a.id === learning.id).resolved_at);
  await db.ma_adsets.where({ meta_id: "701" }).update({ learning_stage: "FAIL" });
  await rules.evaluate(db, T0 + 3 * HOUR);
  const again = db.data.ma_alerts.filter((a) => a.kind === "limited_learning");
  assert.equal(again.length, 2);
  assert.equal(again[1].dismissed, false);
});

/** A context whose trigger records what it was asked to send, or fails while `failing`. */
function emailing(configuration = { alert_trigger: "email ad alerts", alert_email: "ads@agency.example" }) {
  const sent = [];
  const state = { failing: false };
  const context = guidance.newContext(configuration, log, async (name, payload) => {
    if (state.failing) throw new Error("the mail server said no");
    sent.push({ name, payload });
    return null;
  });
  return { context, sent, state };
}

test("new alerts are emailed together through the trigger the settings name, once", async () => {
  const { db, client } = await recorded();
  // An alert of the health service's, raised two days ago, is not sent; one whose rule says not to
  // email is not either.
  await db.ma_alerts.insert({ kind: "token_ending", object: "Agency", message: "Connection Agency: the token ends on 2027-03-20", raised_at: new Date(T0 - 2 * DAY).toISOString(), dismissed: false });
  await rules.seedRules(db);
  await db.ma_rules.insert({ kind: "pacing", client: client.id, email: false });

  const { context, sent: all, state } = emailing();
  // Last week's summary goes through the same trigger; here only the alerts are looked at.
  const sent = { get length() { return all.filter((s) => s.payload.kind === "alerts").length; } };
  const alertsSent = () => all.filter((s) => s.payload.kind === "alerts");
  state.failing = true;
  await guidance.pass(db, context, T0);
  assert.equal(sent.length, 0);
  // The failed email marks nothing but the alerts not to be sent; it is tried again later.
  assert.deepEqual(db.data.ma_alerts.filter((a) => a.notified_at).map((a) => [a.kind, a.notified]).sort(), [
    ["pacing", "not sent: its rule says not to"],
    ["token_ending", "not sent: raised more than a day before"],
  ]);
  state.failing = false;
  await guidance.pass(db, context, T0 + MINUTE);
  assert.equal(sent.length, 0, "not before the retry");
  await guidance.pass(db, context, T0 + 16 * MINUTE);
  assert.equal(sent.length, 1);
  const [{ name, payload }] = alertsSent();
  assert.equal(name, "email ad alerts");
  assert.equal(payload.kind, "alerts");
  assert.equal(payload.to, "ads@agency.example");
  assert.equal(payload.subject, "6 new ad alerts");
  assert.equal(payload.alerts.length, 6);
  assert.match(payload.text, /^Client Ltd\n- /);
  assert.match(payload.html, /<h3>Client Ltd<\/h3><ul><li>/);
  assert.ok(db.data.ma_alerts.every((a) => a.notified_at));

  // Nothing new: nothing sent. A new alert is sent alone.
  await guidance.pass(db, context, T0 + 17 * MINUTE);
  assert.equal(sent.length, 1);
  await db.ma_adsets.where({ meta_id: "702" }).update({ learning_stage: "FAIL" });
  await guidance.pass(db, context, T0 + 40 * MINUTE);
  assert.equal(sent.length, 2);
  assert.match(alertsSent()[1].payload.subject, /^Ad alert: The ad set Sweden is in limited learning/);
});

test("with no trigger named nothing is sent or marked", async () => {
  const { db } = await recorded();
  const { context, sent } = emailing({});
  await guidance.pass(db, context, T0);
  assert.equal(sent.length, 0);
  assert.ok(db.data.ma_alerts.length > 0);
  assert.ok(db.data.ma_alerts.every((a) => a.notified_at === null));
});

test("each client's week is summed up on Monday, and sent through the trigger", async () => {
  const { db, client, campaign } = await recorded();
  const week = "2027-03-01";
  const period = (level, more) =>
    db.ma_periods.insert({
      period: "week", starts: week, ends: "2027-03-07", level, group_key: `${level} ${more.meta_id || client.id} EUR`, client: client.id, currency: "EUR",
      spend: 200, conversions: 4, meta_conversions: 5, cost_per_conversion: 50, meta_cost_per_conversion: 40, roas: 1.5, meta_roas: 2, ...more,
    });
  await period("client", { spend: 300 });
  await period("campaign", { meta_id: "601", name: "Spring", spend: 250 });
  await period("campaign", { meta_id: "602", name: "Quiet", spend: 50 });
  await db.ma_alerts.insert({ kind: "limited_learning", object: "701", client: client.id, message: "The ad set Denmark is in limited learning", raised_at: new Date(T0 - DAY).toISOString(), dismissed: false });
  await db.ma_daily_days.insert({ day: "2027-03-05", dirty: true, periods_dirty: false });

  const { context, sent } = emailing();
  const monday = Date.parse("2027-03-08T05:00:00Z");
  // Before 06:00 on Monday, nothing; then the week waits for its days to be built.
  assert.equal(guidance.summaryWeek(monday), null);
  assert.equal(await guidance.summaries(db, context, monday), 0);
  assert.equal(await guidance.summaries(db, context, monday + 2 * HOUR), 0);
  await db.ma_daily_days.where({ day: "2027-03-05" }).update({ dirty: false });
  assert.equal(await guidance.summaries(db, context, monday + 3 * HOUR), 1, "one summary: the other client has no ad account");

  const [row] = db.data.ma_summaries;
  assert.equal(row.client, client.id);
  assert.equal(row.week, week);
  assert.equal(row.status, "sent");
  assert.equal(row.subject, "Client Ltd: ads, week of 2027-03-01");
  assert.match(row.text, /300\.00 EUR spent; conversions 4 by Visits, 5 by Meta; cost per conversion 50\.00 EUR by Visits, 40\.00 EUR by Meta; return on ad spend 1\.5 by Visits, 2 by Meta/);
  assert.match(row.text, /Campaigns that spent most:\n- Spring: 250\.00 EUR spent/);
  assert.match(row.text, /Open alerts:\n- The ad set Denmark is in limited learning/);
  assert.deepEqual(row.figures.campaigns.map((c) => c.meta_id), ["601", "602"]);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].payload.kind, "summary");
  assert.equal(sent[0].payload.client, "Client Ltd");
  assert.equal(sent[0].payload.week, week);
  assert.equal(campaign.meta_id, "601");

  // Written once: later in the week nothing more.
  assert.equal(await guidance.summaries(db, context, T0), 0);
  assert.equal(sent.length, 1);
});

test("a summary is written with no trigger named, and sent once one is", async () => {
  const { db } = await recorded();
  const monday = Date.parse("2027-03-08T07:00:00Z");
  const quiet = emailing({});
  assert.equal(await guidance.summaries(db, quiet.context, monday), 1);
  const [row] = db.data.ma_summaries;
  assert.equal(row.status, "written");
  assert.match(row.text, /Nothing was spent\./);
  const named = emailing();
  assert.equal(await guidance.summaries(db, named.context, monday + HOUR), 0);
  assert.equal(named.sent.length, 1);
  assert.equal(db.data.ma_summaries[0].status, "sent");
});
