// A hand check of the API client against real Google: read-only, and one change checked with
// `validateOnly`, which Google checks fully and does not make. Run by the person who holds the key,
// on their own machine; nothing it prints is secret.
//
//   node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]
//
// It lists the accounts the key reaches, walks them as the health service does (managers' client
// accounts too), reads the account (name, currency, time zone, auto-tagging) and its billing as the
// health service reads an account with a client, and its campaigns' last 7 days, and checks a paused
// campaign budget with validateOnly. Then it mirrors the account into a database in memory, as the
// service sync does, and reads its results of the last 7 days as the service insights does, with
// its first conversion action kept as a column. A picture made here (a plain landscape PNG) is
// checked as the media library checks one, and its upload as an image asset checked with
// validateOnly, as the service media sends it. Then the account's tagging and conversion actions
// are checked as the service tracking checks them (with its two searches), and the fix it would
// send for auto-tagging and the account's final URL suffix is checked with validateOnly. Last, a
// Search launch (an ad group, a responsive search ad, keywords, negatives, a negative list and
// assets) is checked as the service launches checks one, by the module and then by Google with
// validateOnly, its objections shown by the row they are about. Then targeting searches are answered
// as the service launches answers them (Google's audience segments and topics, and the sites the
// account's ads showed on), and a Display launch (a responsive display ad with pictures and a logo
// made here, sent as image assets in the same validateOnly request; a segment and a topic the
// searches found, a site, an excluded site, and a custom segment, checked on its own) is checked the
// same way, with the brand safety exclusions Apply would add. Last, a Performance Max launch (an
// asset group with texts, pictures, logos, a call to action, a search theme and an audience signal)
// and a Demand Gen launch (a picture ad and a video ad, with channels and an audience) are checked
// the same way. Then the Search launch is sent as publishing sends it (GA11): its campaign's part
// alone, and everything with partial failure, a keyword's policy exemption, and the budget, end and
// pause the actions send, made of the launch's temporary names, all with validateOnly; and the
// searches that find what a write whose answer never came made are run. Last, keyword ideas, a
// keyword forecast and the Demand Gen launch's reach are asked for as the service launches asks
// (GA14): refused by the module at Explorer access without calling Google, then sent as if the
// project had Basic, to see Google's answer (its refusal, at Explorer). Nothing is written anywhere.

import { readFileSync } from "node:fs";
import zlib from "node:zlib";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const gads = require("../gads.js");
const gaql = require("../gaql.js");
const { settingsOf } = require("../settings.js");
const health = require("../connections.js");
const sync = require("../sync.js");
const insights = require("../insights.js");
const media = require("../media.js");
const tracking = require("../tracking.js");
const launches = require("../launches.js");
const publish = require("../publish.js");
const targeting = require("../targeting.js");
const planning = require("../planning.js");
const display = require("../display.js");
const { probe } = require("../probe.js");
const { check } = require("../checks.js");
const { MIRROR_TABLES, PERFORMANCE_TABLES, tablesFor } = require("../tables.js");
const { fakeDb } = await import("../test/fake-db.mjs");

const [, , keyPath, customerArg, managerArg] = process.argv;
if (!keyPath || !customerArg) {
  console.error("usage: node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]");
  process.exit(2);
}

const cfg = gads.connection(settingsOf({ login_customer_id: managerArg || "", access_level: "explorer" }), readFileSync(keyPath, "utf8"), {
  log: (line) => console.log(`  ${line}`),
});
const customer = gads.customerOf(customerArg);

const step = async (what, fn) => {
  console.log(`\n${what}`);
  try {
    const out = await fn();
    console.log(JSON.stringify(out, null, 2));
  } catch (e) {
    console.log(`FAILED: ${e.message}`);
  }
};

await step("Accounts the key reaches directly", () => gads.accessibleCustomers(cfg));
let reachedThrough = null;
await step("Discovery, as the health service lists accounts", async () => {
  const found = await health.discover(cfg);
  reachedThrough = found.accounts.get(customer)?.login_customer_id ?? null;
  return { accounts: [...found.accounts.values()], notes: found.notes, complete: found.complete };
});
let accountColumns = {};
await step("The account's settings and billing, as the health service reads an account with a client", async () => {
  const { columns, read_problem } = await health.readAccount(cfg, { customer_id: customer, login_customer_id: reachedThrough, name: null });
  accountColumns = columns;
  return { ...columns, read_problem };
});
let timeZone = "UTC";
await step("The account", async () => {
  const [row] = await gads.searchStream(customer, gaql.query({ select: gaql.fieldsOf("customer"), from: "customer", limit: 1 }), cfg);
  timeZone = row.customer.time_zone || "UTC";
  return row.customer;
});
await step("Campaigns, the last 7 days in the account's time zone", async () => {
  const days = gaql.lastDays(7, timeZone);
  const rows = await gads.searchStream(
    customer,
    gaql.query({ select: ["campaign.id", "campaign.name", "campaign.status", ...gaql.METRICS], from: "campaign", between: days, limit: 20 }),
    cfg,
  );
  return { days, rows };
});
await step("A paused budget, checked with validateOnly (nothing is made)", () =>
  gads.mutate(customer, "campaignBudgets", [{ create: { name: `Feldspar hand check ${Date.now()}`, amountMicros: "1000000", deliveryMethod: "STANDARD", explicitlyShared: false } }], cfg, {
    validate_only: true,
  }),
);

/** A real PNG of one colour: `width` × `height`, made with zlib, so Google can read it. */
function plainPng(width, height, [r, g, b]) {
  const table = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (buf) => {
    let c = 0xffffffff;
    for (const byte of buf) c = table[(c ^ byte) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const sum = Buffer.alloc(4);
    sum.writeUInt32BE(crc(body));
    return Buffer.concat([len, body, sum]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.alloc(1 + width * 3);
  for (let x = 0; x < width; x++) row.set([r, g, b], 1 + x * 3);
  const raw = Buffer.concat(Array.from({ length: height }, () => row));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}
await step("A picture checked as the media library checks one, and its upload as an image asset checked with validateOnly (nothing is made)", async () => {
  const picture = plainPng(1200, 628, [240, 200, 120]);
  const checks = check({ ...probe(picture), size: picture.length }, "picture");
  const answer = await gads.mutate(customer, "assets", [media.imageOperation(`Feldspar hand check ${Date.now()}`, picture)], cfg, { validate_only: true });
  return { bytes: picture.length, fits: checks.fits, errors: checks.errors, answer };
});
const keyText = readFileSync(keyPath, "utf8");
// A column for one conversion action, named once the mirror has the account's actions.
const db = fakeDb([], tablesFor({ conversion_columns: "check = any" }));
const context = {
  configuration: { login_customer_id: managerArg || "", access_level: "explorer" },
  log: (line) => console.log(`  ${line}`),
  extra: { log: (line) => console.log(`  ${line}`) },
  jobs: new Map(),
  waits: new Map(),
  reads_per_turn: 100,
};
context.log.error = context.log;
const mirrorStep = (what, at) =>
  step(what, async () => {
    if (!db.data.ga_accounts.length) {
      const client = await db.ga_clients.insert({ name: "hand check" });
      const conn = await db.ga_connections.insert({ name: "hand check", credentials: keyText, google_user: JSON.parse(keyText).client_email });
      await db.ga_accounts.insert({ customer_id: customer, client: client.id, connection: conn.id, status: "ENABLED", time_zone: timeZone, reachable: true, login_customer_id: reachedThrough });
    }
    await sync.sweep(db, context, at);
    const a = db.data.ga_accounts[0];
    const rows = Object.fromEntries(MIRROR_TABLES.map((t) => [t, db.data[t].length]));
    const { mirror_full_at, mirrored_at, mirror_changes_to, history_to, mirror_problem, auto_applied_recommendations } = a;
    return { rows, account: { mirror_full_at, mirrored_at, mirror_changes_to, history_to, mirror_problem, auto_applied_recommendations } };
  });
await mirrorStep("The mirror, a whole read as the service sync does it (in memory)", Date.now());
await mirrorStep("The mirror, a changes read an hour on (change_status, then the history)", Date.now() + 61 * 60 * 1000);
await step("Changes made outside, as kept in ga_changes (the last five)", async () =>
  db.data.ga_changes.slice(-5).map(({ resource_type, operation, client_type, changed_fields, changed_at }) => ({ resource_type, operation, client_type, changed_fields, changed_at })),
);
await step("Results of the last 7 days, as the service insights reads them (in memory), the first conversion action as a column", async () => {
  const action = db.data.ga_conversion_actions[0];
  const configuration = { ...context.configuration, conversion_window_days: 7, backfill_months: 0, conversion_columns: action ? `check = ${action.name}` : "" };
  await insights.sweep(db, { ...context, configuration, jobs: new Map(), waits: new Map() }, Date.now() + 62 * 60 * 1000);
  const a = db.data.ga_accounts[0];
  const rows = Object.fromEntries(PERFORMANCE_TABLES.map((t) => [t, db.data[t].length]));
  const { results_window_at, results_recent_at, results_backfill_to, results_problem } = a;
  return { conversion_action: action ? action.name : null, rows, account: { results_window_at, results_recent_at, results_backfill_to, results_problem } };
});
await step("Tagging and conversion actions, as the service tracking checks them (in memory, two searches)", async () => {
  const { auto_tagging, tracking_url_template, final_url_suffix, name } = accountColumns;
  await db.ga_accounts.where({ id: db.data.ga_accounts[0].id }).update({ auto_tagging: auto_tagging ?? null, tracking_url_template: tracking_url_template ?? null, final_url_suffix: final_url_suffix ?? null, name: name ?? null });
  const settings = settingsOf({ ...context.configuration, visits_actions: db.data.ga_conversion_actions.map((a) => a.name).slice(0, 1).join("\n") });
  const found = await tracking.checkAccount(db, cfg, db.data.ga_accounts[0], settings, Date.now());
  return {
    ...found,
    goals: { campaign_goals: db.data.ga_campaign_goals.length, goal_configs: db.data.ga_goal_configs.length, custom_goals: db.data.ga_custom_goals.length },
    actions: db.data.ga_conversion_actions.map(({ name, type, primary_for_goal, last_conversion_date, last_received_at }) => ({ name, type, primary_for_goal, last_conversion_date, last_received_at })),
    campaigns: db.data.ga_campaigns.map(({ name, tracking_problem, conversions_note }) => ({ name, tracking_problem, conversions_note })),
  };
});
await step("Auto-tagging and Visits' final URL suffix set on the account, as a fix would send them, checked with validateOnly (nothing is changed)", async () => {
  const acct = db.data.ga_accounts[0];
  const plan = await tracking.planFix(db, { account: acct.id, auto_tagging: true, set_suffix: true }, acct);
  if (plan.refused) return { refused: plan.refused };
  const answer = await gads.mutate(customer, "googleAds", [plan.operation], cfg, { validate_only: true, ...(reachedThrough ? { login: reachedThrough } : {}) });
  return { operation: plan.operation, answer };
});
let searchLaunch = null;
await step("A Search launch, checked by the module and then by Google with validateOnly (nothing is made)", async () => {
  const acct = db.data.ga_accounts[0];
  await db.ga_accounts.where({ id: acct.id }).update({ currency: accountColumns.currency ?? null, auto_tagging: accountColumns.auto_tagging ?? null });
  const list = await db.ga_negative_lists.insert({ name: `Feldspar hand check ${Date.now()}`, keywords: 'jobs\n"bakery jobs"\n[careers]' });
  const launch = await db.ga_launches.insert({
    name: `Feldspar hand check ${Date.now()}`, client: acct.client, account: acct.id, type: "search", goal: "traffic", daily_budget_micros: 1000000,
    bidding: "MAXIMIZE_CLICKS", max_cpc_micros: 500000, locations: [2826], languages: [1000], ad_schedule: [{ day: "MONDAY", from: 9, to: 17 }],
    start_date: gaql.shiftDay(gaql.todayIn(timeZone), 7), end_date: gaql.shiftDay(gaql.todayIn(timeZone), 37), eu_political_ads: false, negative_lists: [list.id],
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Sourdough" });
  await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, final_url: "https://www.example.com/",
    headlines: [{ text: "Fresh Sourdough Daily", pin: 1 }, "Baked Every Morning", "Order Online Today", "Free Local Delivery"],
    descriptions: ["Slow-fermented loaves from our ovens to your table.", "Order by 8pm for delivery tomorrow morning."],
    path1: "bread", path2: "sourdough",
  });
  for (const [text, match_type, negative] of [["sourdough bread", "PHRASE", false], ["buy sourdough", "EXACT", false], ["free", "BROAD", true]]) {
    await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text, match_type, negative });
  }
  await db.ga_launch_keywords.insert({ launch: launch.id, text: "recipe", match_type: "PHRASE", negative: true });
  for (const a of [
    { kind: "sitelink", text: "Our Bread", description1: "Sourdough, rye and spelt", description2: "Baked fresh every day", final_url: "https://www.example.com/bread" },
    { kind: "sitelink", text: "Delivery", final_url: "https://www.example.com/delivery" },
    { kind: "callout", text: "Free Delivery" },
    { kind: "callout", text: "Organic Flour" },
    { kind: "structured_snippet", header: "Types", snippet_values: ["Sourdough", "Rye", "Spelt"] },
    { kind: "business_name", text: "Hand Check Bakery" },
  ]) {
    await db.ga_launch_assets.insert({ launch: launch.id, ...a });
  }
  const settings = settingsOf(context.configuration);
  searchLaunch = launch.id;
  const model = await launches.load(db, settings, await db.ga_launches.where({ id: launch.id }).first(), Date.now());
  const reviewed = launches.review(model);
  const module = reviewed.problems.map((p) => `${p.severity} ${p.table}.${p.field}: ${p.message}`);
  if (launches.errorsIn(reviewed.problems).length) return { module };
  const { operations, about } = launches.operationsOf(model, reviewed);
  try {
    await gads.mutate(customer, "googleAds", operations, cfg, { validate_only: true, ...(reachedThrough ? { login: reachedThrough } : {}) });
    return { module, operations: operations.length, google: "nothing to object to" };
  } catch (e) {
    if (!(e instanceof gads.GoogleAdsError)) throw e;
    const google = e.errors.map((x) => ({ about: x.operation !== null ? about[x.operation] : null, kind: x.operation !== null ? Object.keys(operations[x.operation])[0] : null, ...launches.objection(x) }));
    return { module, operations: operations.length, google };
  }
});
await step("Publishing the Search launch in parts, a policy exemption, and the actions' changes, with validateOnly (nothing is made or changed); and the searches for what a lost answer made", async () => {
  if (!searchLaunch) return "There is no Search launch to send";
  const settings = settingsOf(context.configuration);
  const keyword = (await db.ga_launch_keywords.where({ launch: searchLaunch }).orderBy("id").rows())[0];
  // A policy exemption as a person asks for one: sent with the keyword's operation.
  await db.ga_launch_keywords.where({ id: keyword.id }).update({ exemption: { reason: "Hand check", keys: [{ policyName: "trademark", violatingText: keyword.text }] } });
  const launch = await db.ga_launches.where({ id: searchLaunch }).first();
  const model = await launches.load(db, settings, launch, Date.now());
  const reviewed = launches.review(model);
  const plan = launches.operationsOf(model, reviewed);
  const { xs } = publish.partsOf(plan);
  const login = reachedThrough ? { login: reachedThrough } : {};
  /** One request with validateOnly, as `call` sends it, so a partial failure's answer is seen too. */
  const ask = async (what, ops, partialFailure = false) => {
    const body = { mutateOperations: ops, validateOnly: true, ...(partialFailure ? { partialFailure: true } : {}) };
    const objections = (errors) => errors.map((x) => ({ kind: x.operation !== null ? Object.keys(ops[x.operation])[0] : null, ...launches.objection(x) }));
    try {
      const json = await gads.call(cfg, { path: `customers/${customer}/googleAds:mutate`, body, customer, operations: ops.length, write: true, ...login });
      const partial = json && json.partialFailureError ? new gads.GoogleAdsError(json.partialFailureError, 200, cfg) : null;
      return { [what]: partial ? objections(partial.errors) : `${ops.length} operations, nothing to object to` };
    } catch (e) {
      if (!(e instanceof gads.GoogleAdsError)) throw e;
      return { [what]: objections(e.errors) };
    }
  };
  const out = [];
  out.push(await ask("the campaign's part alone", xs.filter((x) => x.group === null).map((x) => x.op)));
  const name = (key) => plan.operations.find((op) => op[key])[key].create.resourceName;
  const end = gaql.shiftDay(gaql.todayIn(timeZone), 20);
  const changes = [
    { campaignBudgetOperation: { update: { resourceName: name("campaignBudgetOperation"), amountMicros: "2000000" }, updateMask: "amountMicros" } },
    { campaignOperation: { update: { resourceName: name("campaignOperation"), endDateTime: `${end} 23:59:59` }, updateMask: "endDateTime" } },
    { adGroupOperation: { update: { resourceName: name("adGroupOperation"), status: "PAUSED" }, updateMask: "status" } },
  ];
  out.push(await ask("everything, with partial failure, the exemption, and a budget, an end and a pause", [...plan.operations, ...changes], true));
  const q = publish.queries;
  const campaign = `customers/${customer}/campaigns/1`;
  for (const [what, query] of [
    ["a campaign by name", q.campaign(launch.name)],
    ["a campaign's negatives", q.campaignNegatives(campaign)],
    ["an ad group by name", q.group("ad_group", campaign, "Sourdough")],
    ["an asset group by name", q.group("asset_group", campaign, "Bread lovers")],
    ["an ad group's ads", q.ads(`customers/${customer}/adGroups/1`, "DESC")],
    ["a keyword by its words", q.keyword("ad_group_criterion", `ad_group_criterion.ad_group = 'customers/${customer}/adGroups/1'`, "sourdough bread", "PHRASE")],
    ["a negative by its words", q.keyword("campaign_criterion", `campaign_criterion.campaign = '${campaign}'`, "recipe", "PHRASE")],
    ["a custom audience by name", q.customAudience("Feldspar hand check")],
  ]) {
    try {
      out.push({ [what]: `${(await gads.search(customer, query, cfg, login)).length} found` });
    } catch (e) {
      out.push({ [what]: `FAILED: ${e.message}` });
    }
  }
  return out;
});
const found = {};
await step("Targeting searches, as the service launches answers them (three searches: segments and topics read whole, and the account's sites)", async () => {
  const acct = db.data.ga_accounts[0];
  await db.ga_accounts.where({ id: acct.id }).update({ time_zone: timeZone });
  const tctx = { catalogs: new Map() };
  const out = {};
  for (const [kind, query] of [["segment", "cooking"], ["topic", "cooking"], ["placement", "news"]]) {
    const search = await db.ga_targeting_searches.insert({ account: acct.id, kind, query });
    await targeting.answer(db, tctx, search, { ...acct, time_zone: timeZone }, cfg, Date.now());
    const row = await db.ga_targeting_searches.where({ id: search.id }).first();
    found[kind] = row.results || [];
    out[kind] = { status: row.status, problem: row.problem, count: found[kind].length, first: found[kind].slice(0, 3) };
  }
  return out;
});
await step("A Display launch, checked by the module and then by Google with validateOnly (nothing is made)", async () => {
  const acct = db.data.ga_accounts[0];
  const stamp = Date.now();
  const files = [
    ["Hand check landscape", "picture", plainPng(1200, 628, [240, 200, 120])],
    ["Hand check square", "picture", plainPng(600, 600, [200, 160, 90])],
    ["Hand check logo", "logo", plainPng(300, 300, [60, 60, 60])],
  ];
  const pics = [];
  for (const [name, kind, bytes] of files) pics.push({ row: await db.ga_media.insert({ name, kind, checks: check({ ...probe(bytes), size: bytes.length }, kind) }), bytes });
  await db.ga_brand_safety.insert({ client: acct.client, excluded_content: ["TRAGEDY", "SEXUALLY_SUGGESTIVE"], excluded_placements: "gossip.example.net" });
  const launch = await db.ga_launches.insert({
    name: `Feldspar hand check display ${stamp}`, client: acct.client, account: acct.id, type: "display", goal: "traffic", daily_budget_micros: 1000000,
    bidding: "MAXIMIZE_CLICKS", locations: [2826], languages: [1000], start_date: gaql.shiftDay(gaql.todayIn(timeZone), 7), eu_political_ads: false,
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Bread lovers" });
  await db.ga_launch_ads.insert({
    launch: launch.id, group: group.id, final_url: "https://www.example.com/",
    headlines: ["Fresh Sourdough Daily", "Baked Every Morning"], long_headline: "Slow-fermented sourdough, baked every morning and delivered to your door",
    descriptions: ["Order by 8pm for delivery tomorrow morning."], business_name: "Hand Check Bakery",
    pictures: [pics[0].row.id, pics[1].row.id], logos: [pics[2].row.id],
  });
  const target = (more) => db.ga_launch_targets.insert({ launch: launch.id, group: group.id, ...more });
  if (found.segment?.[0]) await target({ kind: "segment", google_id: found.segment[0].google_id, name: found.segment[0].name });
  if (found.topic?.[0]) await target({ kind: "topic", google_id: found.topic[0].google_id, name: found.topic[0].name });
  await target({ kind: "placement", url: "www.example.com" });
  await target({ kind: "placement", url: "gossip.example.net", negative: true });
  await target({ kind: "custom_segment", name: `Feldspar hand check ${stamp}`, members: [{ type: "KEYWORD", value: "sourdough starter" }, { type: "URL", value: "www.example.com" }] });
  const settings = settingsOf(context.configuration);
  const model = await launches.load(db, settings, await db.ga_launches.where({ id: launch.id }).first(), Date.now());
  const reviewed = launches.review(model);
  const module = reviewed.problems.map((p) => `${p.severity} ${p.table}.${p.field}: ${p.message}`);
  if (launches.errorsIn(reviewed.problems).length) return { module };
  // The pictures go as image assets in the same request, by temporary names, where the service would have uploaded them first.
  const uploads = new Map(pics.map((m, i) => [m.row.id, `customers/${customer}/assets/${-1001 - i}`]));
  const images = pics.map((m) => ({ assetOperation: { create: { resourceName: uploads.get(m.row.id), ...media.imageOperation(`${m.row.name} ${stamp}`, m.bytes).create } } }));
  const { operations, about, left } = launches.operationsOf(model, reviewed, { uploads });
  const all = [...images, ...operations];
  const login = reachedThrough ? { login: reachedThrough } : {};
  const objections = (e, of) => {
    if (!(e instanceof gads.GoogleAdsError)) throw e;
    return e.errors.map((x) => ({ about: x.operation !== null ? of(x.operation) : null, ...launches.objection(x) }));
  };
  const out = { module, operations: all.length, sketch: reviewed.sketches.values().next().value?.formats.map((f) => f.format) };
  try {
    await gads.mutate(customer, "googleAds", all, cfg, { validate_only: true, ...login });
    out.google = "nothing to object to";
  } catch (e) {
    out.google = objections(e, (i) => (i < images.length ? { image: pics[i].row.name } : { ...about[i - images.length], kind: Object.keys(all[i])[0] }));
  }
  try {
    await gads.mutate(customer, "customAudiences", left.map((t) => display.customAudienceOf(t, model.launch)), cfg, { validate_only: true, ...login });
    out.custom_segments = `${left.length}: nothing to object to`;
  } catch (e) {
    out.custom_segments = objections(e, (i) => ({ table: "ga_launch_targets", id: left[i]?.id }));
  }
  const missing = display.missingAt(display.safetyOf(model.safety), model.exclusions);
  const ops = display.exclusionOperations(missing);
  try {
    if (ops.length) await gads.mutate(customer, "googleAds", ops, cfg, { validate_only: true, ...login });
    out.brand_safety = { would_add: missing, google: "nothing to object to" };
  } catch (e) {
    out.brand_safety = { would_add: missing, google: objections(e, (i) => ops[i]) };
  }
  return out;
});
/** A launch of `type` made by `fill`, checked by the module and then by Google with validateOnly, its pictures sent as image assets in the same request. */
async function checkLaunchOfType(type, fill) {
  const acct = db.data.ga_accounts[0];
  const stamp = Date.now();
  const files = [
    ["Hand check landscape", "picture", plainPng(1200, 628, [240, 200, 120])],
    ["Hand check square", "picture", plainPng(600, 600, [200, 160, 90])],
    ["Hand check portrait", "picture", plainPng(480, 600, [180, 140, 80])],
    ["Hand check logo", "logo", plainPng(300, 300, [60, 60, 60])],
  ];
  const pics = [];
  for (const [name, kind, bytes] of files) pics.push({ row: await db.ga_media.insert({ name: `${name} ${type}`, kind, checks: check({ ...probe(bytes), size: bytes.length }, kind) }), bytes });
  const launch = await db.ga_launches.insert({
    name: `Feldspar hand check ${type} ${stamp}`, client: acct.client, account: acct.id, type, goal: "sales", daily_budget_micros: 10000000,
    bidding: "MAXIMIZE_CONVERSIONS", locations: [2826], languages: [1000], start_date: gaql.shiftDay(gaql.todayIn(timeZone), 7), eu_political_ads: false,
  });
  const group = await db.ga_launch_groups.insert({ launch: launch.id, name: "Bread lovers" });
  await fill({ launch, group, pics: pics.map((p) => p.row.id), stamp });
  const settings = settingsOf(context.configuration);
  const model = await launches.load(db, settings, await db.ga_launches.where({ id: launch.id }).first(), Date.now());
  const reviewed = launches.review(model);
  const module = reviewed.problems.map((p) => `${p.severity} ${p.table}.${p.field}: ${p.message}`);
  // The account's two conversion actions are YouTube ones, so conversion bidding is refused by the
  // module there; Google is asked anyway, as long as nothing else is wrong.
  const blocking = launches.errorsIn(reviewed.problems).filter((p) => p.field !== "bidding");
  if (blocking.length) return { module };
  const uploads = new Map(pics.map((m, i) => [m.row.id, `customers/${customer}/assets/${-1001 - i}`]));
  const images = pics.map((m) => ({ assetOperation: { create: { resourceName: uploads.get(m.row.id), ...media.imageOperation(`${m.row.name} ${stamp}`, m.bytes).create } } }));
  const { operations, about, left } = launches.operationsOf(model, reviewed, { uploads });
  const all = [...images, ...operations];
  const login = reachedThrough ? { login: reachedThrough } : {};
  const out = { module, operations: all.length, custom_segments_left_out: left.length };
  try {
    await gads.mutate(customer, "googleAds", all, cfg, { validate_only: true, ...login });
    out.google = "nothing to object to";
  } catch (e) {
    if (!(e instanceof gads.GoogleAdsError)) throw e;
    out.google = e.errors.map((x) => ({
      about: x.operation === null ? null : x.operation < images.length ? { image: pics[x.operation].row.name } : { ...about[x.operation - images.length], kind: Object.keys(all[x.operation])[0] },
      ...launches.objection(x),
    }));
  }
  return out;
}
await step("A Performance Max launch, checked by the module and then by Google with validateOnly (nothing is made)", async () =>
  checkLaunchOfType("performance_max", async ({ launch, group, pics }) => {
    await db.ga_launch_ads.insert({
      launch: launch.id, group: group.id, final_url: "https://www.example.com/",
      headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Order by 8pm"],
      long_headlines: ["Slow-fermented sourdough, baked every morning and delivered to your door"],
      descriptions: ["Order by 8pm for delivery tomorrow morning.", "Slow-fermented for two days, baked at dawn."],
      business_name: "Hand Check Bakery", pictures: pics.slice(0, 3), logos: [pics[3]], call_to_action: "SHOP_NOW", path1: "bread",
    });
    await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, kind: "search_theme", name: "sourdough delivery" });
    if (found.segment?.[0]) await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, kind: "segment", google_id: found.segment[0].google_id, name: found.segment[0].name });
  }));
await step("A Demand Gen launch (a picture ad and a video ad), checked by the module and then by Google with validateOnly (nothing is made)", async () =>
  checkLaunchOfType("demand_gen", async ({ launch, group, pics, stamp }) => {
    await db.ga_launches.where({ id: launch.id }).update({ channels: ["youtube_in_feed", "youtube_in_stream", "youtube_shorts", "discover", "gmail"] });
    const texts = {
      // The third headline is 36 characters: Google's Help Center says 40, its v26 reference 30.
      headlines: ["Fresh Sourdough Daily", "Baked Every Morning", "Sourdough to your door every morning"],
      descriptions: ["Order by 8pm for delivery tomorrow morning.", "Slow-fermented for two days, baked at dawn.", "Free delivery over 20 pounds."],
      business_name: "Hand Check Bakery", logos: [pics[3]], final_url: "https://www.example.com/",
    };
    await db.ga_launch_ads.insert({ launch: launch.id, group: group.id, ...texts, pictures: pics.slice(0, 3), call_to_action: "Shop now" });
    const video = await db.ga_videos.insert({ youtube_id: "dQw4w9WgXcQ", name: `Hand check ${stamp}`, length: 212, checked_at: new Date().toISOString() });
    await db.ga_launch_ads.insert({
      launch: launch.id, group: group.id, ...texts, videos: [video.id], call_to_action: "ORDER_NOW",
      long_headlines: ["Slow-fermented sourdough, baked every morning", "Delivered to your door by breakfast", "Two days of fermenting in every loaf"],
    });
    if (found.segment?.[0]) await db.ga_launch_targets.insert({ launch: launch.id, group: group.id, kind: "segment", google_id: found.segment[0].google_id, name: found.segment[0].name });
  }));
await step("Keyword ideas, a keyword forecast and a Demand Gen launch's reach, as the service launches asks for them (read-only; refused before Google at Explorer, then asked as if the project had Basic, to see what Google answers)", async () => {
  const acct = { ...db.data.ga_accounts[0], time_zone: timeZone, login_customer_id: reachedThrough };
  const reach = { accounts: new Map([[acct.id, acct]]), cfg: () => cfg };
  const pctx = { planned: new Map() };
  const demandGen = db.data.ga_launches.find((l) => l.type === "demand_gen");
  const asks = [
    { kind: "ideas", keywords: "sourdough bread\nrye bread", url: "https://www.example.com/", locations: [2826], language: 1000 },
    { kind: "forecast", keywords: "sourdough bread\nrye bread", bidding: "MAXIMIZE_CLICKS", daily_budget_micros: 5000000, locations: [2826], language: 1000, days: 7 },
    ...(demandGen ? [{ kind: "reach", launch: demandGen.id }] : []),
  ];
  const out = [];
  for (const level of ["explorer", "basic"]) {
    for (const values of asks) {
      const search = await db.ga_keyword_searches.insert({ client: acct.client, account: acct.id, ...values });
      await planning.answer(db, pctx, settingsOf({ ...context.configuration, access_level: level }), search, reach, Date.now());
      const row = await db.ga_keyword_searches.where({ id: search.id }).first();
      out.push({ as_if: level, kind: row.kind, status: row.status, problem: row.problem, result: row.result, results: row.results && (row.results.closest ? { ...row.results, closest: row.results.closest.slice(0, 5) } : { ...row.results, curve: undefined }) });
    }
  }
  return { searches: out, ideas_kept: db.data.ga_keyword_ideas.length };
});
await step("Ads Google disapproved or limited, in words", async () => db.data.ga_ads.filter((a) => a.refused_because).map((a) => ({ ad: a.google_id, refused_because: a.refused_because })));
console.log(`\nOperations counted: ${cfg.quota ? cfg.quota.used() : require("../quota.js").shared.used()}`);
