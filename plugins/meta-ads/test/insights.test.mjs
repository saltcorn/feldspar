// The performance history (MA4.5) against the fake Graph server: yesterday and today read by the
// account's day, revised figures replacing the old, a backfill interrupted and resumed after a
// restart, and two currencies (and two time zones), with the breakdowns of MA4.4.
//
// The fake Meta keeps facts, one per ad and day, and answers the insights edge as Meta does: by
// day (`time_increment=1`) or by week from `since` (`7`), split by the breakdowns asked, with
// deleted and archived ads left out unless the filtering asks for them, read at once (GET) or
// through a report run (POST, then the run's status, then its rows).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGraph, APP_ID, APP_SECRET, TOKEN } from "./fake-graph.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const insights = require("../insights.js");
const sync = require("../sync.js");
const { sweep, due, goalOf, metrics, backfillPiece, today, monday, oldestDay } = insights;

// A Wednesday, 04:00 in Copenhagen and still Tuesday evening in Los Angeles.
const T0 = Date.parse("2027-03-10T03:00:00Z");
const MIN = 60 * 1000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged an error: ${m}`) });

const SPLITS = {
  age_gender: [{ age: "25-34", gender: "female", share: 0.75 }, { age: "35-44", gender: "male", share: 0.25 }],
  placement: [{ publisher_platform: "instagram", platform_position: "story", share: 1 }],
  device: [{ impression_device: "iphone", share: 1 }],
};
const PURCHASE = ["omni_purchase", "purchase", "offsite_conversion.fb_pixel_purchase"];
const dayMs = (day) => Date.parse(`${day}T00:00:00Z`);
const addDays = (day, n) => new Date(dayMs(day) + n * DAY).toISOString().slice(0, 10);

/** One ad's day at Meta. */
const fact = (ad_id, day, more = {}) => ({
  account_id: "111", campaign_id: "601", adset_id: "701", ad_id, day, status: "ACTIVE", currency: "EUR",
  spend: 10, impressions: 1000, reach: 800, clicks: 30, link_clicks: 20, purchases: 0, purchase_value: 0, video: 0, ...more,
});

/** Facts added up, as a row of Meta's insights. */
function rowOf(facts, date_start, date_stop, group = {}) {
  const f0 = facts[0];
  const share = group.share ?? 1;
  const sum = (k) => facts.reduce((a, f) => a + f[k], 0) * share;
  const [spend, impressions, reach, clicks, link_clicks, purchases, value, video] = ["spend", "impressions", "reach", "clicks", "link_clicks", "purchases", "purchase_value", "video"].map(sum);
  const actions = [{ action_type: "link_click", value: String(link_clicks) }];
  // Meta names one purchase three ways.
  if (purchases) for (const t of PURCHASE) actions.push({ action_type: t, value: String(purchases) });
  if (video) actions.push({ action_type: "video_view", value: String(video) });
  const row = {
    account_id: f0.account_id, account_currency: f0.currency, campaign_id: f0.campaign_id, adset_id: f0.adset_id, ad_id: f0.ad_id,
    date_start, date_stop, spend: spend.toFixed(2), impressions: String(impressions), reach: String(reach),
    frequency: String(impressions / reach), clicks: String(clicks), inline_link_clicks: String(link_clicks),
    ctr: String((clicks / impressions) * 100), cpm: String((spend / impressions) * 1000), actions,
  };
  if (value) row.action_values = PURCHASE.map((t) => ({ action_type: t, value: value.toFixed(2) }));
  if (video) {
    row.video_p50_watched_actions = [{ action_type: "video_view", value: String(Math.floor(video / 2)) }];
    row.video_p100_watched_actions = [{ action_type: "video_view", value: String(Math.floor(video / 4)) }];
    row.video_thruplay_watched_actions = [{ action_type: "video_view", value: String(Math.floor(video / 3)) }];
  }
  for (const [k, v] of Object.entries(group)) if (k !== "share") row[k] = v;
  return row;
}

/** A Meta with facts, answering the insights edge and report runs. */
function fakeMeta() {
  const meta = { facts: [], runs: new Map(), submitted: [], status: () => "Job Completed", next: 1 };
  const parse = (p) => ({
    since: JSON.parse(p.time_range).since,
    until: JSON.parse(p.time_range).until,
    increment: Number(p.time_increment || 1),
    breakdowns: p.breakdowns ? p.breakdowns.split(",") : [],
    level: p.level,
    filtering: p.filtering ? JSON.parse(p.filtering) : [],
    unified: p.use_unified_attribution_setting,
  });
  meta.rows = (account, q) => {
    assert.equal(q.level, "ad");
    assert.equal(q.unified, "true");
    const filter = q.filtering.find((f) => f.field === "ad.effective_status");
    const statuses = filter ? filter.value : ["ACTIVE", "PAUSED"];
    const facts = meta.facts.filter((f) => f.account_id === account && f.day >= q.since && f.day <= q.until && statuses.includes(f.status));
    const kind = Object.keys(SPLITS).find((k) => SPLITS[k].every((s) => q.breakdowns.every((b) => b in s)) && q.breakdowns.length);
    const groups = kind ? SPLITS[kind] : [{}];
    const buckets = new Map();
    for (const f of facts) {
      const n = Math.floor((dayMs(f.day) - dayMs(q.since)) / DAY / q.increment);
      const start = addDays(q.since, n * q.increment);
      const key = `${f.ad_id}|${start}`;
      if (!buckets.has(key)) buckets.set(key, { start, facts: [] });
      buckets.get(key).facts.push(f);
    }
    const out = [];
    for (const { start, facts: fs } of buckets.values()) {
      const stop = [addDays(start, q.increment - 1), q.until].sort()[0];
      for (const g of groups) out.push(rowOf(fs, start, stop, kind ? g : {}));
    }
    return out;
  };
  const page = (g, req, rows) => {
    const after = Number(req.query.after || 0);
    const limit = Number(req.query.limit || 25);
    const body = { data: rows.slice(after, after + limit) };
    if (after + limit < rows.length) body.paging = { next: `${g.url}${req.path}?${new URLSearchParams({ ...req.query, after: String(after + limit), access_token: TOKEN })}` };
    return body;
  };
  meta.reply = (g) => (req) => {
    if (req.url.endsWith("#batch")) return {};
    const edge = /^\/v27\.0\/act_(\d+)\/insights$/.exec(req.path);
    if (edge && req.method === "GET") {
      meta.read = parse(req.query);
      return page(g, req, meta.rows(edge[1], parse(req.query)));
    }
    if (edge && req.method === "POST") {
      const id = `77${String(meta.next++).padStart(4, "0")}`;
      const run = { id, account: edge[1], query: parse(req.form), polls: 0 };
      meta.runs.set(id, run);
      meta.submitted.push(run);
      return { report_run_id: id };
    }
    const runPath = /^\/v27\.0\/(77\d+)(\/insights)?$/.exec(req.path);
    const run = runPath && meta.runs.get(runPath[1]);
    if (run && !runPath[2]) {
      run.polls += 1;
      const async_status = meta.status(run);
      return { id: run.id, async_status, async_percent_completion: async_status === "Job Completed" ? 100 : 40 };
    }
    if (run) return page(g, req, meta.rows(run.account, run.query));
    return { error: { code: 100, error_subcode: 33, message: `Unsupported get request. Object with ID '${req.path}' does not exist`, type: "GraphMethodException" } };
  };
  return meta;
}

/** A fake Meta, a database with mirrored accounts, and a sweep at a time. */
async function setup(t, { accounts = [["111", "EUR", "Europe/Copenhagen"]], backfill_months = 0 } = {}) {
  const meta = fakeMeta();
  const g = await fakeGraph(t);
  g.serve([[() => true, meta.reply(g)]]);
  const db = fakeDb();
  const conn = await db.ma_connections.insert({ name: "agency", token: TOKEN });
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR" });
  const mirrored = new Date(T0 - HOUR).toISOString();
  const accts = {};
  for (const [meta_id, currency, timezone] of accounts) {
    accts[meta_id] = await db.ma_accounts.insert({
      meta_id, name: `Account ${meta_id}`, client: client.id, connection: conn.id, currency, timezone, reachable: true, mirrored_at: mirrored, mirror_full_at: mirrored,
    });
  }
  // The mirror of 111: a sales ad set optimising for purchases and a traffic one, three ads.
  const account = accts["111"].id;
  const campaign = await db.ma_campaigns.insert({ meta_id: "601", account, name: "Spring" });
  const sales = await db.ma_adsets.insert({ meta_id: "701", account, campaign: campaign.id, campaign_meta_id: "601", optimization_goal: "OFFSITE_CONVERSIONS", conversion_event: "PURCHASE", dataset_id: "4002" });
  const traffic = await db.ma_adsets.insert({ meta_id: "702", account, campaign: campaign.id, campaign_meta_id: "601", optimization_goal: "LINK_CLICKS" });
  const ads = {};
  for (const [id, adset, status] of [["801", sales, "ACTIVE"], ["802", traffic, "ACTIVE"], ["803", sales, "DELETED"]]) {
    ads[id] = await db.ma_ads.insert({ meta_id: id, account, campaign: campaign.id, adset: adset.id, campaign_meta_id: "601", adset_meta_id: adset.meta_id, status, effective_status: status });
  }
  const context = {
    configuration: { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: APP_SECRET, backfill_months },
    log,
    extra: { limiter: new Limiter(), sleep: async () => {} },
  };
  const run = async (at) => await sweep(db, context, at);
  const acct = (id = "111") => db.data.ma_accounts.find((a) => a.meta_id === id);
  const row = (ad, day) => db.data.ma_insights.find((r) => r.ad_meta_id === ad && r.day === day);
  return { meta, g, db, context, run, acct, row, accts, ads, campaign, sales, traffic };
}

test("yesterday and today are read first, by the account's day, with each ad's figures, results and links to the mirror", async (t) => {
  const { meta, g, db, run, acct, row, ads, campaign, sales } = await setup(t);
  meta.facts.push(
    fact("801", "2027-03-09", { spend: 12.5, purchases: 2, purchase_value: 99.8, video: 120 }),
    fact("801", "2027-03-10", { spend: 4 }),
    fact("802", "2027-03-10", { adset_id: "702", spend: 6, link_clicks: 40 }),
    // A deleted ad still has its history.
    fact("803", "2027-03-09", { status: "DELETED", spend: 3 }),
    // Not yesterday or today.
    fact("801", "2027-03-07"),
  );
  const out = await run(T0);
  assert.equal(out.more, true, "the window is due next");

  // One read of yesterday and today in Copenhagen, every ad in every status, at once (not a report run).
  const calls = g.calls.filter((c) => c.path === "/v27.0/act_111/insights");
  assert.deepEqual(calls.map((c) => c.method), ["GET"]);
  const q = calls[0].query;
  assert.deepEqual(JSON.parse(q.time_range), { since: "2027-03-09", until: "2027-03-10" });
  assert.deepEqual([q.level, q.time_increment, q.use_unified_attribution_setting], ["ad", "1", "true"]);
  assert.ok(JSON.parse(q.filtering)[0].value.includes("DELETED"));
  assert.ok(JSON.parse(q.filtering)[0].value.includes("ARCHIVED"));
  for (const f of ["spend", "reach", "inline_link_clicks", "actions", "action_values", "video_p100_watched_actions", "account_currency"]) assert.ok(q.fields.split(",").includes(f), f);

  assert.equal(db.data.ma_insights.length, 4);
  const r = row("801", "2027-03-09");
  assert.deepEqual(
    [r.account, r.campaign, r.adset, r.ad, r.campaign_meta_id, r.adset_meta_id, r.timezone, r.currency],
    [acct().id, campaign.id, sales.id, ads["801"].id, "601", "701", "Europe/Copenhagen", "EUR"],
  );
  assert.deepEqual([r.spend, r.impressions, r.reach, r.frequency, r.clicks, r.link_clicks, r.ctr, r.cpm], [12.5, 1000, 800, 1.25, 30, 20, 3, 12.5]);
  // A purchase Meta names three ways is counted once, and is the sales ad set's result.
  assert.deepEqual([r.purchases, r.purchase_value, r.leads, r.lead_value], [2, 99.8, 0, 0]);
  assert.deepEqual([r.result_type, r.results, r.cost_per_result], ["purchase", 2, 6.25]);
  assert.deepEqual([r.video_3s_plays, r.video_p50, r.video_p100, r.thruplays], [120, 60, 30, 40]);
  assert.equal(r.actions.length, 5);
  // The traffic ad set's result is a link click; a day with no conversions has no cost per result.
  assert.deepEqual([row("802", "2027-03-10").result_type, row("802", "2027-03-10").results, row("802", "2027-03-10").cost_per_result], ["link_click", 40, 0.15]);
  assert.deepEqual([row("801", "2027-03-10").results, row("801", "2027-03-10").cost_per_result], [0, null]);
  assert.equal(row("803", "2027-03-09").spend, 3);
  assert.equal(row("801", "2027-03-07"), undefined);

  assert.equal(acct().insights_recent_at, new Date(T0).toISOString());
  assert.equal(acct().insights_problem, null);
  assert.equal(due(acct(), T0 + MIN, 0), "window");
});

test("revised figures replace the old: the last 28 days are read again daily, and a day Meta no longer reports is removed", async (t) => {
  const { meta, db, run, acct, row } = await setup(t);
  for (let d = 0; d < 30; d++) meta.facts.push(fact("801", addDays("2027-02-09", d), { spend: 10 + d, purchases: d % 3 }));
  meta.facts.push(fact("802", "2027-02-20", { adset_id: "702" }));
  await run(T0);
  await run(T0 + 1000);

  // The window: 28 days by day and, by week from the Monday before them, the three breakdowns, as
  // report runs. Then nothing is due until the next hour.
  assert.deepEqual(
    meta.submitted.map((r) => [r.query.since, r.query.until, r.query.increment, r.query.breakdowns.join(",")]),
    [
      ["2027-02-11", "2027-03-10", 1, ""],
      ["2027-02-08", "2027-03-10", 7, "age,gender"],
      ["2027-02-08", "2027-03-10", 7, "publisher_platform,platform_position"],
      ["2027-02-08", "2027-03-10", 7, "impression_device"],
    ],
  );
  assert.equal(acct().insights_window_at, new Date(T0 + 1000).toISOString());
  assert.equal(due(acct(), T0 + 2000, 0), null);
  assert.equal(db.data.ma_insights.filter((r) => r.ad_meta_id === "801").length, 28, "2027-02-11 to 2027-03-10");
  const before = { changed: { ...row("801", "2027-03-01") }, same: { ...row("801", "2027-02-25") }, gone: row("802", "2027-02-20").id };

  // MA4.4: by week from Monday, a row per group, in the account's currency.
  const weekly = db.data.ma_insights_breakdowns.filter((r) => r.ad_meta_id === "801" && r.week === "2027-03-01");
  assert.deepEqual(
    weekly.map((r) => [r.breakdown, r.segment, r.age, r.gender, r.publisher_platform, r.platform_position, r.device, r.currency]).sort(),
    [
      ["age_gender", "25-34/female", "25-34", "female", null, null, null, "EUR"],
      ["age_gender", "35-44/male", "35-44", "male", null, null, null, "EUR"],
      ["device", "iphone", null, null, null, null, "iphone", "EUR"],
      ["placement", "instagram/story", null, null, "instagram", "story", null, "EUR"],
    ],
  );
  const week = (breakdown, segment) => db.data.ma_insights_breakdowns.find((r) => r.ad_meta_id === "801" && r.week === "2027-03-01" && r.breakdown === breakdown && r.segment === segment);
  // 2027-03-01 to 2027-03-07: spend 30 to 36.
  assert.equal(week("device", "iphone").spend, 231);
  assert.equal(week("age_gender", "25-34/female").spend, 173.25);
  assert.equal(week("device", "iphone").result_type, "purchase");

  // Meta revises a day, and finds a day of 802 was nothing after all. The oldest day leaves the window.
  meta.facts.find((f) => f.ad_id === "801" && f.day === "2027-03-01").spend = 99;
  meta.facts = meta.facts.filter((f) => !(f.ad_id === "802" && f.day === "2027-02-20") && !(f.day === "2027-02-11"));
  const T1 = T0 + DAY + MIN;
  await run(T1);
  await run(T1 + 1000);
  assert.equal(acct().insights_window_at, new Date(T1 + 1000).toISOString());

  const changed = row("801", "2027-03-01");
  assert.equal(changed.id, before.changed.id, "the day's row is replaced in place");
  assert.equal(changed.spend, 99);
  assert.equal(changed.cost_per_result, 49.5, "with its cost per result: two purchases that day");
  const same = row("801", "2027-02-25");
  assert.equal(same.id, before.same.id);
  assert.deepEqual({ ...same, read_at: null }, { ...before.same, read_at: null });
  assert.equal(same.read_at, new Date(T1 + 1000).toISOString(), "an unchanged row is only stamped as read");
  assert.equal(db.data.ma_insights.find((r) => r.id === before.gone), undefined, "a day revised to nothing is removed");
  // Outside the window now: kept as last read.
  assert.equal(row("801", "2027-02-11").spend, 12);
  // The revised week too; 802's week of 2027-02-15 is gone from every breakdown.
  assert.equal(week("device", "iphone").spend, 231 - 30 + 99);
  assert.equal(db.data.ma_insights_breakdowns.filter((r) => r.ad_meta_id === "802").length, 0);
  // No duplicates: one row per key.
  const keys = db.data.ma_insights.map((r) => `${r.ad_meta_id}|${r.day}`);
  assert.equal(new Set(keys).size, keys.length);
});

test("a backfill goes back in pieces of four weeks, waits for Meta's reports, and after a restart goes on from the piece it was in", async (t) => {
  const { meta, db, run, acct, row, context } = await setup(t, { backfill_months: 3 });
  for (const day of ["2027-01-20", "2026-12-20", "2026-12-12", "2026-12-01"]) meta.facts.push(fact("801", day));
  // As far back as Meta has results of, three months before today, and a day to spare.
  assert.equal(oldestDay("2027-03-10", 3), "2026-12-11");

  await run(T0); // yesterday and today
  await run(T0 + 1000); // the window
  assert.equal(due(acct(), T0 + 2000, 3), "backfill");
  assert.deepEqual(backfillPiece(acct(), T0, 3), { from: "2027-01-11", to: "2027-02-07" });

  // The first piece: the four weeks before the window's, by day and by week.
  meta.submitted.length = 0;
  assert.equal((await run(T0 + 2000)).more, true);
  assert.deepEqual(meta.submitted.map((r) => [r.query.since, r.query.until, r.query.breakdowns.length > 0]), [
    ["2027-01-11", "2027-02-07", false], ["2027-01-11", "2027-02-07", true], ["2027-01-11", "2027-02-07", true], ["2027-01-11", "2027-02-07", true],
  ]);
  assert.equal(acct().insights_backfilled_to, "2027-01-11");
  assert.equal(row("801", "2027-01-20").spend, 10);

  // The second piece: Meta takes its time with the report.
  meta.submitted.length = 0;
  meta.status = (r) => (r.query.since === "2026-12-14" ? "Job Running" : "Job Completed");
  const T1 = T0 + 3000;
  assert.equal((await run(T1)).more, true, "come back soon to look at the report again");
  assert.deepEqual(meta.submitted.map((r) => r.query.since), ["2026-12-14"]);
  const polls = meta.submitted[0].polls;
  await run(T1 + 5000);
  assert.equal(meta.submitted[0].polls, polls, "not looked at again before ten seconds");
  await run(T1 + 11000);
  assert.equal(meta.submitted[0].polls, polls + 1);
  assert.equal(acct().insights_backfilled_to, "2027-01-11", "the piece is not done");

  // The service restarts: what it had in memory is gone, the account still says how far it got.
  delete context.insights;
  meta.submitted.length = 0;
  meta.status = () => "Job Completed";
  // And the next report Meta runs fails once, and is asked for again.
  let failed = false;
  meta.status = (r) => {
    if (r.query.since === "2026-12-11" && !failed) {
      failed = true;
      return "Job Failed";
    }
    return "Job Completed";
  };
  const T2 = T1 + 20000;
  await run(T2);
  assert.equal(acct().insights_backfilled_to, "2026-12-14");
  assert.deepEqual(meta.submitted.map((r) => r.query.since), ["2026-12-14", "2026-12-14", "2026-12-14", "2026-12-14"], "the second piece again, not the first");
  meta.submitted.length = 0;
  await run(T2 + 1000);
  // The last piece is cut at the oldest day Meta has, and its weeks start there.
  assert.deepEqual(meta.submitted.map((r) => [r.query.since, r.query.until]), [["2026-12-11", "2026-12-13"], ["2026-12-11", "2026-12-13"], ["2026-12-11", "2026-12-13"], ["2026-12-11", "2026-12-13"], ["2026-12-11", "2026-12-13"]]);
  assert.ok(failed);
  assert.equal(acct().insights_backfilled_to, "2026-12-11");
  assert.equal(acct().insights_problem, null);
  assert.equal(due(acct(), T2 + 2000, 3), null, "the history is complete");
  assert.ok(row("801", "2026-12-12") && row("801", "2026-12-20"));
  assert.equal(row("801", "2026-12-01"), undefined, "older than Meta keeps: never asked for");
  assert.ok(db.data.ma_insights_breakdowns.some((r) => r.week === "2026-12-11" && r.breakdown === "device"));
});

test("two currencies and two time zones: each account's rows are in its own currency and its own days", async (t) => {
  const { meta, db, run, acct } = await setup(t, { accounts: [["111", "EUR", "Europe/Copenhagen"], ["222", "USD", "America/Los_Angeles"]] });
  meta.facts.push(fact("801", "2027-03-10", { spend: 20 }));
  meta.facts.push(fact("811", "2027-03-09", { account_id: "222", campaign_id: "611", adset_id: "711", currency: "USD", spend: 30 }));
  meta.facts.push(fact("811", "2027-03-10", { account_id: "222", campaign_id: "611", adset_id: "711", currency: "USD", spend: 99 }));
  await run(T0);

  // In Los Angeles it is still the 9th: its today is the 9th, and the 10th is not read yet.
  assert.equal(today("America/Los_Angeles", T0), "2027-03-09");
  const read = (id) => db.data.ma_insights.filter((r) => r.account === acct(id).id).map((r) => [r.ad_meta_id, r.day, r.spend, r.currency, r.timezone]);
  assert.deepEqual(read("111"), [["801", "2027-03-10", 20, "EUR", "Europe/Copenhagen"]]);
  assert.deepEqual(read("222"), [["811", "2027-03-09", 30, "USD", "America/Los_Angeles"]]);
  // An ad the mirror does not have yet keeps Meta's ids and no result.
  const r = db.data.ma_insights.find((x) => x.ad_meta_id === "811");
  assert.deepEqual([r.ad, r.adset, r.campaign, r.adset_meta_id, r.result_type, r.results], [null, null, null, "711", null, null]);
});

test("history read before the mirror had its campaign is linked to it when the mirror writes it", async (t) => {
  const { meta, db, run, acct } = await setup(t);
  meta.facts.push(fact("809", "2027-03-10", { campaign_id: "699", adset_id: "799" }));
  await run(T0);
  assert.equal(db.data.ma_insights[0].campaign, null);
  const job = { full: true, reads: [], queued: new Set(), counts: { read: 0, new: 0, changed: 0, gone: 0 } };
  await sync.writePage(db, {}, acct(), "campaign", [{ id: "699", account_id: "111", name: "New", status: "ACTIVE", effective_status: "ACTIVE" }], job, T0);
  const campaign = db.data.ma_campaigns.find((c) => c.meta_id === "699");
  assert.equal(db.data.ma_insights[0].campaign, campaign.id);
});

test("an account is read only once its mirror has had a whole read, and a refused token is said on the account", async (t) => {
  const { g, db, run, acct } = await setup(t);
  await db.ma_accounts.where({ id: acct().id }).update({ mirror_full_at: null });
  await run(T0);
  assert.equal(g.calls.length, 0);
  await db.ma_accounts.where({ id: acct().id }).update({ mirror_full_at: new Date(T0).toISOString() });
  g.serve([[() => true, { error: { code: 190, message: "Error validating access token", type: "OAuthException" } }]]);
  await run(T0 + 1000);
  assert.match(acct().insights_problem, /could not read its results: Error validating access token/);
  assert.equal(acct().insights_recent_at, null);
  const asked = g.calls.length;
  await run(T0 + 5 * MIN);
  assert.equal(g.calls.length, asked, "left alone for a while");
});

test("what a result is follows the ad set's goal", () => {
  assert.equal(goalOf(null), null);
  assert.equal(goalOf({ optimization_goal: "OFFSITE_CONVERSIONS", conversion_event: "LEAD" }), "lead");
  assert.equal(goalOf({ optimization_goal: "VALUE", conversion_event: "PURCHASE" }), "purchase");
  assert.equal(goalOf({ optimization_goal: "OFFSITE_CONVERSIONS", conversion_event: "CONTACT" }), "offsite_conversion.fb_pixel_contact");
  assert.equal(goalOf({ optimization_goal: "OFFSITE_CONVERSIONS", conversion_event: "OTHER", data: JSON.stringify({ promoted_object: { custom_conversion_id: "55" } }) }), "offsite_conversion.custom.55");
  assert.equal(goalOf({ optimization_goal: "LANDING_PAGE_VIEWS" }), "landing_page_view");
  assert.equal(goalOf({ optimization_goal: "AD_RECALL_LIFT" }), null);
  // Reach is paid for by the thousand, as Ads Manager shows it.
  const m = metrics({ spend: "50.00", impressions: "20000", reach: "10000" }, "reach");
  assert.deepEqual([m.results, m.cost_per_result], [10000, 5]);
  const lp = metrics({ spend: "9", actions: [{ action_type: "landing_page_view", value: "3" }] }, "landing_page_view");
  assert.deepEqual([lp.results, lp.cost_per_result, lp.purchases], [3, 3, 0]);
  assert.equal(monday("2027-03-14"), "2027-03-08");
  assert.equal(monday("2027-03-08"), "2027-03-08");
  assert.equal(today("Not/AZone", T0), "2027-03-10", "an unknown time zone is UTC");
});
