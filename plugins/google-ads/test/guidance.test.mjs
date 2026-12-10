// Guidance (GA13.5): each built-in rule against a recorded mirror and results, a rule switched off or
// given other thresholds for one client, a dismissed alert, the actions an alert names (GA13.4),
// alerts emailed through a trigger at most once a minute, and the weekly summary. Nothing here calls
// Google: the guidance service has no Google client.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const rules = require("../rules.js");
const guidance = require("../guidance.js");
const alerts = require("../alerts.js");

// Wednesday 10 March 2027, 09:00 UTC.
const T0 = Date.parse("2027-03-10T09:00:00Z");
const MINUTE = 60 * 1000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const M = 1e6;
const C = "customers/1234567890";
const log = { info() {}, warn() {}, error() {}, debug() {} };

const day = (d) => `2027-03-${String(d).padStart(2, "0")}`;

/**
 * A client (GBP, a monthly limit of 1,000 and a target of 20 a conversion) with one account,
 * recorded as the services would have left it:
 * - campaign 601 (Search), 60 a day for one conversion, losing 40% of its impressions to rank; its
 *   ad group 701 has keyword 801 (quality score 3, spending) and 802 (7), ad 9001 disapproved, ad
 *   9002 of poor ad strength running to a landing page that is retired, and three search terms;
 * - campaign 602, on since February, which has spent nothing since the 8th;
 * - campaign 603 (Display), 90 clicks in nine days and no conversion;
 * - campaign 604, limited by its budget each day, at 5 a conversion;
 * - the account lets Google apply keyword recommendations by itself.
 * Another client has no targets and an account with nothing wrong; an account without a client has
 * a disapproved ad, which raises nothing.
 */
async function recorded() {
  const db = fakeDb();
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP", monthly_spend_limit_micros: 1000 * M, target_cpa_micros: 20 * M });
  const other = await db.ga_clients.insert({ name: "Florist", currency: "GBP" });
  const account = await db.ga_accounts.insert({
    customer_id: "1234567890", name: "Bakery ads", client: client.id, currency: "GBP", time_zone: "Europe/London", status: "ENABLED",
    results_recent_at: new Date(T0 - 30 * MINUTE).toISOString(), auto_applied_recommendations: [{ type: "KEYWORD", status: "ENABLED", since: "2027-01-02" }],
  });
  const florist = await db.ga_accounts.insert({ customer_id: "2222222222", name: "Florist ads", client: other.id, currency: "GBP", results_recent_at: new Date(T0).toISOString(), auto_applied_recommendations: [] });
  const nobody = await db.ga_accounts.insert({ customer_id: "3333333333", name: "Nobody's", currency: "GBP" });

  const at = (acct, kind, id, more) => ({ account: acct.id, customer_id: acct.customer_id, resource_name: `customers/${acct.customer_id}/${kind}/${id}`, google_id: String(id).split("~").pop(), ...more });
  const on = { status: "ENABLED", primary_status: "ELIGIBLE" };
  const campaign = (id, name, more) => db.ga_campaigns.insert(at(account, "campaigns", id, { name, channel_type: "SEARCH", start_date: "2027-01-04", currency: "GBP", ...on, ...more }));
  const search = await campaign(601, "Bread search");
  const quiet = await campaign(602, "Cakes", { start_date: "2027-02-01" });
  const display = await campaign(603, "Rolls display", { channel_type: "DISPLAY" });
  const limited = await campaign(604, "Sourdough limited");
  const group = await db.ga_ad_groups.insert(at(account, "adGroups", 701, { name: "Sourdough", campaign: search.id, ...on }));
  const keyword = (id, more) => db.ga_keywords.insert(at(account, "adGroupCriteria", `701~${id}`, { ad_group: group.id, campaign: search.id, match_type: "PHRASE", ...on, ...more }));
  const poorKeyword = await keyword(801, { text: "bread delivery", quality_score: 3, expected_ctr: "BELOW_AVERAGE", ad_relevance: "AVERAGE", landing_page_experience: "BELOW_AVERAGE" });
  const goodKeyword = await keyword(802, { text: "sourdough", quality_score: 7 });
  const ad = (id, more) => db.ga_ads.insert(at(account, "adGroupAds", `701~${id}`, { name: `Ad ${id}`, type: "RESPONSIVE_SEARCH_AD", ad_group: group.id, campaign: search.id, ...on, ...more }));
  const refused = await ad(9001, {
    approval_status: "DISAPPROVED", primary_status: "NOT_ELIGIBLE", ad_strength: "GOOD",
    policy_topics: [{ topic: "HEALTH_IN_PERSONALIZED_ADS", type: "PROHIBITED" }], refused_because: "Disapproved: Health in personalised advertising",
  });
  const weak = await ad(9002, { approval_status: "APPROVED", ad_strength: "POOR" });
  await db.ga_ads.insert(at(nobody, "adGroupAds", "799~9999", { name: "Not ours", ...on, approval_status: "DISAPPROVED", refused_because: "Disapproved: Trademarks" }));
  const roses = await db.ga_campaigns.insert(at(florist, "campaigns", 611, { name: "Roses", channel_type: "SEARCH", start_date: "2027-01-04", ...on }));
  await db.ga_campaign_days.insert({ account: florist.id, client: other.id, day: day(10), currency: "GBP", row_key: "roses", campaign: roses.id, campaign_id: "611", cost_micros: 1 * M, clicks: 1 });
  await db.ga_landing_pages.insert({
    object_key: "ad:9002", level: "ad", ad: weak.id, google_id: "9002", name: "Ad 9002", status: "ENABLED", serving: "ELIGIBLE", client: client.id, account: account.id,
    address: "https://www.example.com/spring", brief: 5, problem: "Its landing page is retired, and the ad runs", checked_at: new Date(T0).toISOString(),
  });

  // The results by day, as the service insights writes them.
  const campaignDay = (c, d, more) =>
    db.ga_campaign_days.insert({
      account: c.account, client: client.id, customer_id: "1234567890", day: day(d), currency: "GBP", row_key: `1234567890|${day(d)}|${c.google_id}`,
      campaign: c.id, campaign_id: c.google_id, channel_type: c.channel_type, impressions: 0, clicks: 0, cost_micros: 0, conversions: 0, conversions_value: 0, ...more,
    });
  for (let d = 1; d <= 9; d++) {
    await campaignDay(search, d, { impressions: 1000, clicks: 30, cost_micros: 60 * M, conversions: 1, conversions_value: 70, search_rank_lost_impression_share: 0.4, search_budget_lost_impression_share: 0 });
    await campaignDay(display, d, { impressions: 1000, clicks: 10, cost_micros: 2 * M, display_rank_lost_impression_share: 0.05 });
    if (d <= 7) await campaignDay(quiet, d, { cost_micros: 5 * M, clicks: 4, conversions: 1 });
    if (d >= 3) await campaignDay(limited, d, { cost_micros: 10 * M, clicks: 8, conversions: 2, conversions_value: 60, budget_limited: true });
  }
  for (let d = 1; d <= 9; d++) {
    for (const [k, cost] of [[poorKeyword, 4], [goodKeyword, 9]]) {
      await db.ga_keyword_days.insert({ account: account.id, client: client.id, day: day(d), currency: "GBP", row_key: `kw|${day(d)}|${k.google_id}`, keyword: k.id, cost_micros: cost * M, clicks: 2 });
    }
  }
  const term = (search_term, d, more) =>
    db.ga_search_terms.insert({
      account: account.id, client: client.id, day: day(d), currency: "GBP", row_key: `st|${day(d)}|${search_term}`, search_term, status: "NONE",
      campaign: search.id, ad_group: group.id, campaign_id: "601", group_id: "701", clicks: 0, cost_micros: 0, conversions: 0, ...more,
    });
  await term("sourdough starter kit", 4, { clicks: 3, cost_micros: 3 * M, conversions: 1 });
  await term("sourdough starter kit", 6, { clicks: 2, cost_micros: 2 * M, conversions: 1 });
  await term("free bread", 5, { clicks: 15, cost_micros: 9 * M });
  await term("free bread", 8, { clicks: 10, cost_micros: 6 * M });
  await term("sourdough", 8, { status: "ADDED", clicks: 40, cost_micros: 30 * M });
  await term("rye", 8, { clicks: 3, cost_micros: 1 * M });
  return { db, client, other, account, search, quiet, display, limited, group, poorKeyword, refused, weak };
}

const open = (db, kind) => db.data.ga_alerts.filter((a) => (!kind || a.kind === kind) && !a.resolved_at);
const only = (db, kind) => {
  const list = open(db, kind);
  assert.equal(list.length, 1, `one ${kind}`);
  return list[0];
};

test("each built-in rule raises its alert from a recorded mirror and results, naming the action that would act, and nothing is sent to Google", async () => {
  const s = await recorded();
  const { db, client } = s;
  const counts = await rules.evaluate(db, T0);
  assert.deepEqual(counts, {
    budget_limited: 1, rank_lost: 1, low_quality_keyword: 1, ad_refused: 1, no_conversions: 1, search_term: 2, ad_strength: 1,
    cost_above_target: 1, pacing: 1, not_spending: 1, auto_applied: 1, landing_page: 1, api_version: 0,
  });

  // The rules for all clients are made, one per kind, with the defaults; the kinds other services raise too.
  assert.deepEqual(db.data.ga_rules.map((r) => r.kind), Object.keys(rules.KINDS));
  assert.deepEqual(db.data.ga_rules.find((r) => r.kind === "no_conversions").thresholds, { days: 14, min_clicks: 50 });
  assert.ok(db.data.ga_rules.find((r) => r.kind === "tracking"), "the tracking service's alerts can be kept out of the emails");

  // 70 a day over the last 7 days for 14 conversions: 5 a conversion, against 20.
  const budget = only(db, "budget_limited");
  assert.equal(budget.object, s.limited.resource_name);
  assert.match(budget.message, /limited by its budget on 7 of the last 7 days, and converts well \(5\.00 GBP a conversion against Bakery's target of 20\.00 GBP\)/);
  assert.equal(budget.details.action, "google_ads_set_budget");
  assert.deepEqual(budget.details.payload, { resource_name: s.limited.resource_name });

  const rank = only(db, "rank_lost");
  assert.equal(rank.object, s.search.resource_name);
  assert.match(rank.message, /lost 40% of the impressions it could have had on Search to its ad rank/);

  const keyword = only(db, "low_quality_keyword");
  assert.equal(keyword.object, s.poorKeyword.resource_name);
  assert.match(keyword.message, /bread delivery \(phrase\) has a quality score of 3 and spent 36\.00 GBP in the last 30 days: its expected click-through rate, landing page experience are below average/);
  assert.equal(keyword.details.action, "google_ads_pause");

  const refused = only(db, "ad_refused");
  assert.equal(refused.object, s.refused.resource_name, "the account without a client raises nothing");
  assert.match(refused.message, /Google disapproved the ad Ad 9001: Disapproved: Health in personalised advertising/);
  assert.deepEqual(refused.details.topics, ["HEALTH_IN_PERSONALIZED_ADS"]);

  const none = only(db, "no_conversions");
  assert.equal(none.object, s.display.resource_name);
  assert.match(none.message, /had 90 clicks in the last 14 days and no conversion/);

  // A search term that converted is worth adding; one with clicks and none, excluding. A keyword already is neither.
  const terms = open(db, "search_term").sort((a, b) => (a.object < b.object ? -1 : 1));
  assert.deepEqual(terms.map((a) => a.object), ["search_term 701 free bread", "search_term 701 sourdough starter kit"]);
  const [exclude, add] = terms;
  assert.match(add.message, /"sourdough starter kit" brought conversions in the ad group Sourdough \(5 clicks, 2 conversions, 5\.00 GBP in the last 30 days\)/);
  assert.equal(add.details.action, "google_ads_add_keyword");
  const latestKit = db.data.ga_search_terms.find((r) => r.search_term === "sourdough starter kit" && r.day === day(6));
  assert.deepEqual(add.details.payload, { search_term: latestKit.id, match_type: "EXACT" });
  assert.equal(add.details.resource_name, s.group.resource_name);
  assert.match(exclude.message, /"free bread" had clicks but no conversion/);
  assert.equal(exclude.details.action, "google_ads_add_negative");

  assert.equal(only(db, "ad_strength").object, s.weak.resource_name);

  // 60 a conversion by Google's count over the last 7 days; Visits counted none.
  const cost = only(db, "cost_above_target");
  assert.equal(cost.object, s.search.resource_name);
  assert.match(cost.message, /cost 60\.00 GBP a conversion by Google's count in the last 7 days, above Bakery's target of 20\.00 GBP \(by Visits' count: none counted\)/);

  // 663 in the nine days before today: about 2,283 in March, against 1,000.
  const pacing = only(db, "pacing");
  assert.equal(pacing.object, `client ${client.id} 2027-03`);
  assert.match(pacing.message, /Bakery is on course to spend about 2283\.67 GBP this month, against its monthly limit of 1000\.00 GBP \(663\.00 GBP spent so far\)/);

  const quiet = only(db, "not_spending");
  assert.equal(quiet.object, s.quiet.resource_name);
  assert.match(quiet.message, /Cakes is on but has spent nothing since 2027-03-09/);

  const auto = only(db, "auto_applied");
  assert.equal(auto.object, "1234567890");
  assert.match(auto.message, /lets Google apply its recommendations by itself \(keyword\)/);

  const page = only(db, "landing_page");
  assert.equal(page.object, s.weak.resource_name);
  assert.match(page.message, /The ad Ad 9002, to https:\/\/www\.example\.com\/spring: Its landing page is retired, and the ad runs/);
  assert.equal(page.details.action, "google_ads_pause");

  // Every alert is the client's: the other client and the account without one raise nothing.
  assert.ok(open(db).every((a) => a.client === client.id));
  // Every alert says what a person might do.
  assert.ok(open(db).every((a) => a.details && a.details.suggest), "a suggestion on each");

  // Again, nothing changes: an open alert is not raised twice.
  await rules.evaluate(db, T0 + 15 * MINUTE);
  assert.equal(db.data.ga_alerts.length, 13);
  assert.equal(db.data.ga_changes.length, 0, "rules suggest; nothing is sent to Google");
});

test("a rule ends its alert when the problem goes, and a dismissed alert stays dismissed while it is seen", async () => {
  const s = await recorded();
  const { db } = s;
  await rules.evaluate(db, T0);
  const dismissed = only(db, "rank_lost");
  await db.ga_alerts.where({ id: dismissed.id }).update({ dismissed: true });
  // The quiet campaign spends; the ad is approved; the page is published again; auto-apply is off;
  // the term is added as a keyword.
  await db.ga_campaign_days.insert({ account: s.account.id, client: s.client.id, day: day(10), currency: "GBP", row_key: "q10", campaign: s.quiet.id, campaign_id: "602", cost_micros: 3 * M });
  await db.ga_ads.where({ id: s.refused.id }).update({ approval_status: "APPROVED", refused_because: null, primary_status: "ELIGIBLE" });
  await db.ga_landing_pages.where({ object_key: "ad:9002" }).update({ problem: null });
  await db.ga_accounts.where({ id: s.account.id }).update({ auto_applied_recommendations: [] });
  await db.ga_search_terms.where({ search_term: "sourdough starter kit" }).update({ status: "ADDED" });
  await rules.evaluate(db, T0 + HOUR);
  assert.deepEqual(
    open(db).map((a) => a.kind).sort(),
    ["ad_strength", "budget_limited", "cost_above_target", "low_quality_keyword", "no_conversions", "pacing", "rank_lost", "search_term"],
  );
  assert.ok(db.data.ga_alerts.filter((a) => a.resolved_at).every((a) => a.resolved_at === new Date(T0 + HOUR).toISOString()));
  assert.equal(db.data.ga_alerts.filter((a) => a.kind === "rank_lost").length, 1, "dismissed, not raised again");
  assert.equal(only(db, "rank_lost").dismissed, true);
});

test("a client's own rule: switched off, other thresholds, a threshold that is not a number", async () => {
  const s = await recorded();
  const { db, client } = s;
  await rules.evaluate(db, T0);
  await db.ga_rules.insert({ kind: "rank_lost", client: client.id, enabled: false });
  await db.ga_rules.insert({ kind: "no_conversions", client: client.id, thresholds: { min_clicks: 100 } });
  await db.ga_rules.insert({ kind: "low_quality_keyword", client: client.id, thresholds: { max_quality_score: "low", min_spend: 50 } });
  await db.ga_rules.insert({ kind: "tired", client: client.id });
  const counts = await rules.evaluate(db, T0 + HOUR);
  assert.equal(counts.rank_lost, 0, "switched off for the client: its alert ends");
  assert.equal(counts.no_conversions, 0, "90 clicks are under the client's 100");
  assert.equal(counts.low_quality_keyword, 0, "36 spent is under the client's 50; the score's default is used");
  assert.equal(open(db, "rank_lost").length, 0);
  const bad = db.data.ga_rules.find((r) => r.kind === "low_quality_keyword" && r.client === client.id);
  assert.match(bad.problem, /max_quality_score must be a number, not "low"/);
  assert.match(db.data.ga_rules.find((r) => r.kind === "tired").problem, /not a kind of rule/);
  // The all-clients row still applies to others: a lower threshold for everyone raises it again.
  await db.ga_rules.where({ kind: "no_conversions", client: null }).update({ thresholds: { days: 14, min_clicks: 50 } });
  await db.ga_rules.where({ kind: "no_conversions", client: client.id }).update({ thresholds: { min_clicks: 80 } });
  assert.equal((await rules.evaluate(db, T0 + 2 * HOUR)).no_conversions, 1);
});

test("the rules that do not see a problem: no target, a campaign too new, results not read lately, a paused campaign", async () => {
  const s = await recorded();
  const { db, client } = s;
  await db.ga_clients.where({ id: client.id }).update({ target_cpa_micros: null, target_roas: null, monthly_spend_limit_micros: null });
  await db.ga_campaigns.where({ id: s.quiet.id }).update({ start_date: "2027-03-09" });
  await db.ga_campaigns.where({ id: s.display.id }).update({ status: "PAUSED", primary_status: "PAUSED" });
  const counts = await rules.evaluate(db, T0);
  assert.equal(counts.budget_limited, 0, "no target to compare with");
  assert.equal(counts.cost_above_target, 0);
  assert.equal(counts.pacing, 0);
  assert.equal(counts.not_spending, 0, "started on the 9th");
  assert.equal(counts.no_conversions, 0, "paused");
  // A target return on ad spend instead: 60 of value on 10 spent is 6, above 4.
  await db.ga_clients.where({ id: client.id }).update({ target_roas: 4 });
  await db.ga_campaigns.where({ id: s.quiet.id }).update({ start_date: "2027-02-01" });
  await db.ga_accounts.where({ id: s.account.id }).update({ results_recent_at: new Date(T0 - 6 * HOUR).toISOString() });
  const again = await rules.evaluate(db, T0 + HOUR);
  assert.equal(again.budget_limited, 1);
  assert.match(only(db, "budget_limited").message, /a return on ad spend of 6 against Bakery's target of 4/);
  assert.equal(again.not_spending, 0, "the account's results were not read lately");
});

test("the API version near its end raises an alert for the agency, and the version the settings call is the one watched", async () => {
  const db = fakeDb();
  const sunset = Date.parse("2027-11-01T00:00:00Z");
  assert.equal((await rules.evaluate(db, sunset - 100 * DAY)).api_version, 0);
  assert.equal((await rules.evaluate(db, sunset - 80 * DAY)).api_version, 1);
  const [alert] = open(db, "api_version");
  assert.equal(alert.object, "api v26");
  assert.equal(alert.client, null);
  assert.match(alert.message, /v26 the module calls may be turned off by Google from 2027-11-01, in 80 days/);
  // A newer version set in the settings: nothing is known of its end, and the alert ends.
  assert.equal((await rules.evaluate(db, sunset - 79 * DAY, { api_version: "v27" })).api_version, 0);
  assert.equal(open(db, "api_version").length, 0);
});

/** The emails of alerts the trigger was given (a pass on a weekday also sends last week's summaries). */
const mails = (c) => c.sent.filter((e) => e.payload.kind === "alerts");

/** A context whose trigger records what it is given, or fails when `fail` is set. */
function context(configuration = { alert_trigger: "Email alerts", alert_email: "ads@example.com" }) {
  const sent = [];
  const c = guidance.newContext(configuration, log, async (name, payload) => {
    if (c.fail) throw new Error("the mail server refused");
    sent.push({ name, payload });
  });
  c.sent = sent;
  return c;
}

test("new alerts are emailed together through the trigger, at most once a minute; dismissed, ended, old and unwanted ones are not", async () => {
  const s = await recorded();
  const { db, client } = s;
  const c = context();
  // An alert of the health service's, raised two days before: too old to send.
  await alerts.raise(db, { kind: "billing", object: "2222222222", client: s.other.id, message: "Florist ads has no billing set up" }, T0 - 2 * DAY);
  await db.ga_rules.insert({ kind: "ad_strength", client: null, email: false });
  await guidance.pass(db, c, T0);
  assert.equal(mails(c).length, 1, "one email for all of them");
  const [{ name, payload }] = mails(c);
  assert.equal(name, "Email alerts");
  assert.equal(payload.kind, "alerts");
  assert.equal(payload.to, "ads@example.com");
  assert.equal(payload.subject, "12 new Google ads alerts");
  assert.match(payload.text, /^Bakery\n- /);
  assert.match(payload.text, /Google disapproved the ad Ad 9001/);
  assert.match(payload.html, /<h3>Bakery<\/h3><ul><li>/);
  assert.ok(payload.alerts.every((a) => a.client === "Bakery"));
  assert.equal(payload.alerts.find((a) => a.kind === "budget_limited").details.action, "google_ads_set_budget");
  const marked = (kind) => db.data.ga_alerts.find((a) => a.kind === kind).notified;
  assert.equal(marked("ad_strength"), "not sent: its rule says not to");
  assert.equal(marked("billing"), "not sent: raised more than a day before");
  assert.equal(marked("pacing"), "sent");

  // A new alert, and one dismissed before the next email: the new one alone, in the next minute.
  const fresh = await alerts.raise(db, { kind: "launch_failed", object: "launch 9", client: client.id, message: "The launch Spring was not published: CUSTOMER_NOT_VERIFIED" }, T0 + 10 * 1000);
  const gone = await alerts.raise(db, { kind: "launch_failed", object: "launch 10", client: client.id, message: "The launch Summer was not published" }, T0 + 10 * 1000);
  await db.ga_alerts.where({ id: gone.id }).update({ dismissed: true });
  await guidance.pass(db, c, T0 + MINUTE);
  assert.equal(mails(c).length, 2);
  assert.equal(mails(c)[1].payload.subject, "Google ads alert: The launch Spring was not published: CUSTOMER_NOT_VERIFIED");
  assert.equal(db.data.ga_alerts.find((a) => a.id === fresh.id).notified, "sent");
  assert.equal(db.data.ga_alerts.find((a) => a.id === gone.id).notified, "not sent: dismissed first");

  // The trigger fails: nothing is marked, and it is tried again a quarter of an hour later.
  const third = await alerts.raise(db, { kind: "launch_failed", object: "launch 11", client: client.id, message: "The launch Autumn was not turned on" }, T0 + 2 * MINUTE);
  c.fail = true;
  await guidance.pass(db, c, T0 + 2 * MINUTE);
  assert.equal(db.data.ga_alerts.find((a) => a.id === third.id).notified_at ?? null, null);
  c.fail = false;
  await guidance.pass(db, c, T0 + 3 * MINUTE);
  assert.equal(mails(c).length, 2, "not before the retry");
  await guidance.pass(db, c, T0 + 18 * MINUTE);
  assert.equal(mails(c).length, 3);
  assert.equal(db.data.ga_alerts.find((a) => a.id === third.id).notified, "sent");
});

test("with no trigger named, nothing is marked, so naming one later sends the last day's", async () => {
  const { db } = await recorded();
  const quiet = context({});
  await guidance.pass(db, quiet, T0);
  assert.ok(db.data.ga_alerts.length > 0);
  assert.ok(db.data.ga_alerts.every((a) => !a.notified_at));
  const c = context();
  await guidance.pass(db, c, T0 + HOUR);
  assert.equal(mails(c).length, 1);
  assert.equal(mails(c)[0].payload.alerts.length, 13);
});

test("the weekly summary: written on Monday once the week is built, with both counts, the campaigns that spent most and the open alerts, and sent", async () => {
  const s = await recorded();
  const { db, client } = s;
  await rules.evaluate(db, T0);
  // Monday 15 March, 07:00: the week of the 8th is due.
  const monday = Date.parse("2027-03-15T07:00:00Z");
  assert.equal(guidance.summaryWeek(Date.parse("2027-03-15T05:00:00Z")), null, "not before 06:00 on a Monday");
  assert.equal(guidance.summaryWeek(monday), "2027-03-08");
  const period = (level, google_id, name, spend, more = {}) =>
    db.ga_periods.insert({
      period: "week", starts: "2027-03-08", ends: "2027-03-14", level, group_key: `${level}:${google_id ?? client.id}:GBP`, client: client.id, account: s.account.id,
      google_id, name, currency: "GBP", spend, impressions: 1000, clicks: 50, platform_conversions: 4, conversions: 2, visits: 40, revenue: 100,
      cost_per_conversion: spend / 2, platform_cost_per_conversion: spend / 4, roas: round(100 / spend), platform_roas: round(140 / spend), days: 7, ...more,
    });
  await period("client", null, "Bakery", 500);
  const names = ["Bread search", "Cakes", "Rolls display", "Sourdough limited", "Pies", "Tarts"];
  for (const [i, name] of names.entries()) await period("campaign", String(601 + i), name, 100 - i * 10);
  // A day of the week still to be built: the summary waits.
  await db.ga_daily_days.insert({ day: "2027-03-12", dirty: true });
  const c = context();
  assert.equal(await guidance.summaries(db, c, monday), 0);
  assert.equal(db.data.ga_summaries.length, 0);
  await db.ga_daily_days.where({ day: "2027-03-12" }).update({ dirty: false });

  assert.equal(await guidance.summaries(db, c, monday), 2, "a summary per client with an account");
  const summary = db.data.ga_summaries.find((r) => r.client === client.id);
  assert.equal(summary.week, "2027-03-08");
  assert.equal(summary.ends, "2027-03-14");
  assert.equal(summary.status, "sent");
  assert.equal(summary.subject, "Bakery: Google ads, week of 2027-03-08");
  assert.match(summary.text, /500\.00 GBP spent; conversions 2 by Visits, 4 by Google; cost per conversion 250\.00 GBP by Visits, 125\.00 GBP by Google/);
  assert.deepEqual(summary.figures.campaigns.map((p) => p.name), names.slice(0, 5), "the five that spent most");
  assert.equal(summary.figures.alerts.length, 13);
  assert.match(summary.html, /<h3>Open alerts<\/h3>/);
  const florist = db.data.ga_summaries.find((r) => r.client === s.other.id);
  assert.match(florist.text, /Nothing was spent\.\n\nNo open alerts\./);
  const sent = c.sent.filter((e) => e.payload.kind === "summary");
  assert.deepEqual(sent.map((e) => e.payload.client).sort(), ["Bakery", "Florist"]);
  assert.equal(sent.find((e) => e.payload.client === "Bakery").payload.week, "2027-03-08");

  // Written once: a later pass sends nothing again.
  assert.equal(await guidance.summaries(db, c, monday + HOUR), 0);
  assert.equal(c.sent.filter((e) => e.payload.kind === "summary").length, 2);
});

test("the service runs the rules on its first pass, listens for changed rules, and stops", async () => {
  const { db } = await recorded();
  const clock = T0;
  const handlers = {};
  const ctx = { db, configuration: {}, log, onTableChange: async (table, fn) => (handlers[table] = fn) };
  const stop = await guidance.start(ctx, { now: () => clock });
  await new Promise((r) => setTimeout(r, 50));
  assert.equal(open(db, "rank_lost").length, 1, "the first pass ran the rules");
  assert.ok(handlers.ga_rules, "it listens to ga_rules");
  await stop();
});

const round = (n) => Math.round(n * 100) / 100;
