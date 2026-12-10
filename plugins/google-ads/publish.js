// **Approval, publishing and turning on** (TODO-google-ads GA11.2–GA11.5): a launch checked as a
// draft (`launches.js`) goes to Google in three steps, the first and last each a named person's.
//
// - **Approving** (`approve`, the action Approve launch). An admin, or a user of a role the settings
//   name as a spend approver (decision 6), as themselves: the launch is reviewed again, and one with
//   an error or held by its brief is refused. What was approved is a fingerprint (`approved_version`);
//   a change after it takes the approval back (`launches.reviewLaunch`). Approval is never an agent's
//   tool (decision 12). The client's approval in the portal comes with GA16 (`approveAs`).
// - **Publishing** (`publishLaunch`, by the service `launches`, following the approval: nothing made
//   paused spends). The pictures and logos reach the account first (GA6), a custom segment's custom
//   audience is made next (Google makes those with their own service), then the launch in parts,
//   each one `googleAds:mutate` that Google makes whole or not at all:
//   1. the campaign: its budget, the campaign, its criteria, negatives, negative keyword lists and
//      assets;
//   2. each ad group (or asset group) with everything in it but its keywords;
//   3. each ad group's keywords, with `partialFailure`, so that Google's refusal of one keyword (a
//      policy, most often) is written on its row while the others are made.
//   Every operation is what Check with Google sent (`launches.operationsOf`), with the temporary
//   resource names of the parts already made replaced by their real ones. **All paused**: the
//   campaign, its ad groups and its ads; keywords and asset links are made enabled, as they cannot
//   serve without them. Each resource name is written on its row as soon as Google answers, so a
//   publish that stops part way (a refusal, a restart, a quota) goes on from there. A part whose
//   answer never came (the change log's `sending` or `unknown`) is looked for at Google by name
//   before it is made again: the campaign, an ad group or asset group, a keyword by its words, an ad
//   among its ad group's ads that no row holds. A refusal fails the launch, with Google's objections
//   on the rows they concern, and keeps what was made; once fixed and approved again, publishing goes
//   on from there.
// - **Turning on** (`requestTurnOn`, the action Turn on launch, now or at a time, then `turnOn` by
//   the service): the client's limits checked again first (what was spent may have grown since it was
//   approved), then the ads, the ad groups and the campaign set `ENABLED` in one request (a
//   Performance Max launch's campaign only: its asset groups are made enabled, as Google's guide
//   asks). A live launch whose last day has passed becomes `ended`.
//
// A launch at Google may still get new ad groups, ads and keywords: they are approved like the first
// time and made paused. A changed ad becomes a new ad (Google does not change an ad's text), and the
// old one is paused; in a live launch the new ad runs in its place, since a person turned the launch
// on and approved the change. The campaign's own settings are changed with the actions
// (`running.js`), not by approving.
//
// **Policy exemptions** (GA11.4, `requestExemption`): an ad or keyword Google refused for a policy it
// says may be exempted shows the policy in its `google_problems`; a person (who may approve) gives
// the reason with the action Ask for a policy exemption, which is written on the row, takes the
// approval back, and is sent with the row's operation when the launch is next checked or published,
// with the reason and the person in the change log. Never an agent's tool.

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");
const alerts = require("./alerts.js");
const display = require("./display.js");
const launches = require("./launches.js");
const { lastChange, lastRequest, describe } = require("./changes.js");

const iso = (ms) => new Date(ms).toISOString();
const msOf = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.getTime() : Date.parse(v));
const has = (row, k) => row && row[k] !== null && row[k] !== undefined && row[k] !== "";
const { list, json, said, passing } = launches;
const ROWS = 1000;
const RETRY_MS = 5 * 60 * 1000;

/** The role of an admin. */
const ADMIN_ROLE = 1;

/**
 * The approver a user is, `{ id, email }`, or null: an admin, or a user of a spend approver role
 * (`settings.approver_roles`, decision 6), signed in as themselves.
 */
function approverOf(user, settings) {
  if (!user || typeof user !== "object" || !has(user, "id")) return null;
  const role = Number(user.role_id ?? user.role);
  if (role !== ADMIN_ROLE && !(settings.approver_roles || []).includes(role)) return null;
  return { id: user.id, email: user.email ? String(user.email) : String(user.id) };
}

const WHO_MAY = "an admin, or a user of a role the module's settings name as a spend approver";

/** The keys a launch's parts have in the change log (`ga_changes.object`). An ad's include its version. */
const keys = {
  audience: (launch, t) => `launch ${launch.id} target ${t.id} audience`,
  campaign: (launch) => `launch ${launch.id} campaign`,
  group: (launch, g) => `launch ${launch.id} group ${g.id}`,
  ad: (launch, ad, version) => `launch ${launch.id} ad ${ad.id} version ${version.slice(0, 12)}`,
  keyword: (launch, k) => `launch ${launch.id} keyword ${k.id}`,
  turnOn: (launch) => `launch ${launch.id} turned on`,
};

const UNAPPROVED = { approved_by: null, approved_by_email: null, approved_at: null, approved_version: null };

//
// Approving (GA11.2)
//

/** Approve a launch as `user`, who must be an approver. Throws, saying why, when it may not be approved. */
async function approve(db, settings, launchId, user, now = Date.now()) {
  const approver = approverOf(user, settings);
  if (!approver) throw new Error(`Only ${WHO_MAY} approves a launch, as themselves: run the action signed in`);
  return await approveAs(db, settings, launchId, approver, now);
}

/** What of a launch is not at Google yet: `{ count, what }`. A Performance Max asset group's changed assets are not sent. */
function pendingOf(model, reviewed) {
  const { launch, groups, ads, keywords } = model;
  const isPmax = launch.type === "performance_max";
  const made = new Set(groups.filter((g) => has(g, "resource_name")).map((g) => g.id));
  const what = [];
  if (!has(launch, "resource_name")) what.push("the campaign");
  for (const g of groups) if (!made.has(g.id)) what.push(`the ${isPmax ? "asset" : "ad"} group ${g.name}`);
  if (!isPmax) {
    for (const ad of ads) {
      if (!made.has(ad.group)) continue;
      if (!has(ad, "resource_name")) what.push(`the ad ${ad.name || ad.id}`);
      else if (ad.published_version !== launches.adVersionOf(ad, reviewed.urls)) what.push(`the changed ad ${ad.name || ad.id}`);
    }
  }
  for (const k of keywords) if (!has(k, "resource_name") && (!has(k, "group") ? has(launch, "resource_name") : made.has(k.group))) what.push(`the keyword "${k.text}"`);
  return { count: what.length, what };
}

/**
 * Approve a launch as `approver` (`{ id, email }`): an approver (`approve`), or a client's person in
 * the portal (GA16), who names the `version` they were shown, so a launch changed since is refused
 * rather than approved unseen. A draft (or a launch whose publishing failed) becomes `approved`, and
 * the service publishes it; a launch at Google keeps its status, and the service makes what is new.
 */
async function approveAs(db, settings, launchId, approver, now = Date.now(), version = null) {
  const launch = await db.ga_launches.where({ id: Number(launchId) }).first();
  if (!launch) throw new Error(`There is no launch ${launchId}`);
  if (!["draft", "failed", "published", "live"].includes(launch.status)) throw new Error(`The launch is ${launch.status}: there is nothing to approve`);
  const reviewed = await launches.reviewLaunch(db, settings, launch, now);
  if (version !== null && reviewed.version !== version) throw new Error("The launch has changed since it was shown: look at it again");
  const errors = launches.errorsIn(reviewed.problems);
  if (errors.length) throw new Error(`The launch cannot be approved: ${errors.map((e) => e.message).join("; ")}`);
  if (reviewed.held) throw new Error(`The launch cannot be approved yet: ${reviewed.held}`);
  const running = ["published", "live"].includes(launch.status);
  if (running && !pendingOf(reviewed.model, reviewed).count) throw new Error("Everything of the launch is at Google: there is nothing to approve. Change its budget, end and targets with the actions");
  const status = running ? launch.status : "approved";
  await db.ga_launches.where({ id: launch.id }).update({
    status,
    approved_by: approver.id,
    approved_by_email: approver.email,
    approved_at: iso(now),
    approved_version: reviewed.version,
    publish_result: running ? "Approved: what is new is being made at Google, paused" : "Approved: being made at Google, paused",
  });
  return { launch: launch.id, status, approved_version: reviewed.version };
}

//
// Policy exemptions (GA11.4)
//

/** The policies of a row's objections that may be exempted: `{ keys, topics, names }`. */
function exemptibleOf(row) {
  const keys = [];
  const topics = [];
  for (const o of list(row.google_problems)) {
    const p = o && o.policy;
    if (!p) continue;
    if ((p.key || p.name) && p.exemptible) keys.push({ policyName: p.key || p.name, ...(p.text ? { violatingText: p.text } : {}) });
    // An ad's policy findings: Google decides whether a topic may be ignored, and says so when it is asked.
    for (const t of list(p.topics)) if (t.topic && t.type !== "PROHIBITED") topics.push(t.topic);
  }
  return { keys, topics: [...new Set(topics)], names: [...new Set([...keys.map((k) => k.policyName), ...topics])] };
}

/**
 * Ask for a policy exemption for a launch's ad or keyword (`table`, `id`), as `user`, who must be an
 * approver, with the reason they typed. Written on the row; sent with it when the launch is checked
 * or published next. Throws, saying why, when it may not be asked.
 */
async function requestExemption(db, settings, { table, id, reason }, user, now = Date.now()) {
  const person = approverOf(user, settings);
  if (!person) throw new Error(`Only ${WHO_MAY} asks for a policy exemption, as themselves, with the reason they give`);
  if (!["ga_launch_ads", "ga_launch_keywords"].includes(table)) throw new Error("An exemption is asked for an ad (ga_launch_ads) or a keyword (ga_launch_keywords)");
  const why = String(reason ?? "").trim();
  if (why.length < 10) throw new Error("Say why the ad or keyword keeps to the policy: Google is told it was asked for, and the change log keeps the reason");
  const row = await db[table].where({ id: Number(id) }).first();
  if (!row) throw new Error(`There is no row ${id} in ${table}`);
  if (has(row, "resource_name")) throw new Error("It is made at Google already: ask for a review of it at Google");
  const launch = await db.ga_launches.where({ id: row.launch }).first();
  if (!launch || !["draft", "approved", "failed", "published", "live"].includes(launch.status)) throw new Error(`The launch is ${launch ? launch.status : "gone"}`);
  const found = exemptibleOf(row);
  if (!found.names.length) throw new Error("Google found no policy it may exempt on it: check the launch with Google first, and see Google's objections");
  const exemption = { reason: why, keys: found.keys, topics: table === "ga_launch_ads" ? found.topics : [], requested_by: person.id, requested_by_email: person.email, requested_at: iso(now) };
  await db[table].where({ id: row.id }).update({ exemption });
  // The row's operation is not what was approved any more: the launch is reviewed (and approved) again.
  await launches.reviewLaunch(db, settings, launch, now);
  return { table, id: row.id, policies: found.names };
}

/** What the change log keeps of an exemption sent with an operation. */
const exemptionNote = (row) => {
  const e = launches.exemptionOf(row);
  return e ? { exemption: { reason: e.reason, policies: [...list(e.keys).map((k) => k.policyName), ...list(e.topics)], asked_by: e.requested_by_email || e.requested_by || null } } : null;
};

//
// Publishing (GA11.3)
//

/** Whether a launch has something approved to publish. */
const toPublish = (launch) =>
  ["approved", "publishing"].includes(launch.status) ||
  (["published", "live"].includes(launch.status) && has(launch, "approved_version") && launch.approved_version !== launch.published_version);

const opKey = (op) => Object.keys(op)[0];
const bodyOf = (op) => op[opKey(op)] || {};
const createdName = (op) => bodyOf(op).create?.resourceName ?? null;
const GROUP_OPS = new Set(["adGroupOperation", "assetGroupOperation"]);

/**
 * The parts of a launch's operations (`launches.operationsOf`): each operation with the row it is of
 * and the ad group it belongs to (`group`, null for the campaign's), by the temporary name it
 * mentions. Something made only for one ad group's operations (an asset, an audience) goes with them.
 */
function partsOf(plan) {
  const xs = plan.operations.map((op, i) => ({ op, about: plan.about[i], text: JSON.stringify(op), group: null }));
  const groupTemp = new Map();
  for (const x of xs) if (GROUP_OPS.has(opKey(x.op)) && x.about.table === "ga_launch_groups") groupTemp.set(createdName(x.op), x.about.id);
  const mentions = (x, name) => x.text.includes(JSON.stringify(name));
  for (const x of xs) {
    for (const [temp, g] of groupTemp) {
      if (mentions(x, temp)) {
        x.group = g;
        break;
      }
    }
  }
  for (let moved = true; moved; ) {
    moved = false;
    for (const x of xs) {
      const name = createdName(x.op);
      if (!name || x.group !== null || /\/(campaigns|campaignBudgets)\//.test(name)) continue;
      const users = new Set(xs.filter((u) => u !== x && mentions(u, name)).map((u) => u.group));
      if (users.size === 1 && !users.has(null)) {
        x.group = [...users][0];
        moved = true;
      }
    }
  }
  return { xs, groupTemp };
}

/** An operation with the temporary names of parts already made replaced by their real ones. */
const substitute = (op, names) => JSON.parse(JSON.stringify(op, (k, v) => (typeof v === "string" && names.has(v) ? names.get(v) : v)));

/** A launch's rows by `table:id`. */
function rowsOf(model) {
  const out = new Map();
  const put = (table, rows) => rows.forEach((r) => out.set(`${table}:${r.id}`, r));
  out.set(`ga_launches:${model.launch.id}`, model.launch);
  put("ga_launch_groups", model.groups);
  put("ga_launch_ads", model.ads);
  put("ga_launch_keywords", model.keywords);
  put("ga_launch_assets", model.assets);
  put("ga_launch_targets", model.targets);
  return out;
}

/** The operation that makes a row, whose resource name the row keeps: the last of the row's, but for these. */
const MAIN = {
  ga_launch_groups: GROUP_OPS,
  ga_launch_ads: new Set(["adGroupAdOperation"]),
  ga_launch_keywords: new Set(["adGroupCriterionOperation", "campaignCriterionOperation"]),
};

/** A Google refusal that is not passing: its objections, each with its operation's index. */
const objectionsOf = (e) => (e.errors && e.errors.length ? e.errors : [{ message: said(e), code: e.codes?.[0] || null }]);

/** The search for an object Google may have made while its answer did not come. */
async function searchFor(account, cfg, query) {
  return await gads.search(account.customer_id, query, cfg, { login: account.login_customer_id || null });
}

/**
 * Publish what was approved of a launch, paused. Answers `{ done }`: false while its pictures are on
 * their way. Google's refusal fails the launch (its objections on the rows they concern, and an
 * alert); a failure that passes is thrown, and the service tries again later.
 */
async function publishLaunch(db, settings, launch, cfg, now) {
  const reviewed = await launches.reviewLaunch(db, settings, launch, now);
  const { model } = reviewed;
  const fresh = await db.ga_launches.where({ id: launch.id }).first();
  const running = ["published", "live"].includes(fresh.status);

  /**
   * Stop, the approval taken back: a launch the module finds wrong before anything is made goes back
   * to draft; one Google refused, or with something at Google already, has failed. A launch at Google
   * keeps its status.
   */
  const stop = async (publish_result, { failed = false, problem = publish_result } = {}) => {
    const now_ = await db.ga_launches.where({ id: launch.id }).first();
    const status = running ? fresh.status : failed || has(now_, "resource_name") ? "failed" : "draft";
    await db.ga_launches.where({ id: launch.id }).update({ ...UNAPPROVED, status, publish_result });
    if (status !== "draft" || failed) {
      await alerts.raise(db, { kind: "launch_failed", object: `launch ${launch.id}`, message: `The launch ${launch.name} was not published: ${problem}`, client: launch.client, account: launch.account, details: { launch: launch.id } }, now);
    }
    return { done: true };
  };

  // The review took the approval back: changed since.
  if (!has(fresh, "approved_version")) return { done: true };
  if (reviewed.version !== fresh.approved_version) return await stop("Changed after it was approved: approve it again");
  const errors = launches.errorsIn(reviewed.problems);
  if (errors.length) return await stop(`Not published: ${errors.map((e) => e.message).join("; ")}`);
  if (reviewed.held) return await stop(`Not published: ${reviewed.held}`);
  if (!cfg) {
    const publish_result = "Waiting: the module does not reach the account (it needs a client, an enabled connection, and to be open)";
    if (fresh.publish_result !== publish_result) await db.ga_launches.where({ id: launch.id }).update({ publish_result });
    return { done: false };
  }
  if (fresh.status === "approved") await db.ga_launches.where({ id: launch.id }).update({ status: "publishing" });

  const media = await launches.mediaAtAccount(db, model, now);
  if (media.failed.size) {
    const [id, why] = [...media.failed][0];
    return await stop(`${model.media.get(id).name} did not reach the account: ${why}`, { failed: true });
  }
  if (media.waiting) {
    const publish_result = `Waiting for ${media.waiting === 1 ? "a picture" : `${media.waiting} pictures`} to reach the account`;
    if (fresh.publish_result !== publish_result) await db.ga_launches.where({ id: launch.id }).update({ publish_result });
    return { done: false };
  }

  const { account } = model;
  const cid = account.customer_id;
  const opts = { login: account.login_customer_id || null, who: `${fresh.approved_by_email || "an approver"}, who approved the launch` };
  const rows = rowsOf(model);
  const isPmax = fresh.type === "performance_max";
  const made = { videos: {}, shared_sets: {}, ...(json(fresh.made) || {}) };
  const counts = { groups: 0, ads: 0, changed: 0, keywords: 0, refused: 0 };
  const objections = new Map(); // "table:id" → Google's objections
  const object = (table, id, o) => objections.set(`${table}:${id}`, [...(objections.get(`${table}:${id}`) || []), o]);

  /** Google's refusal of a whole request: each objection on the row its operation is of. */
  const refusedAll = async (e, abouts) => {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    for (const x of objectionsOf(e)) {
      const row = x.operation !== null && x.operation !== undefined ? abouts[x.operation] : null;
      object(row ? row.table : "ga_launches", row ? row.id : launch.id, launches.objection(x));
    }
    await writeObjections();
    const first = launches.objection(objectionsOf(e)[0]).message;
    return await stop(`Google refused it: ${first} (see Google's objections)`, { failed: true, problem: first });
  };
  /** Every row's objections, written fresh for the rows this publish sent. */
  const sentRows = new Set();
  const writeObjections = async () => {
    for (const k of sentRows) {
      const [table, id] = [k.slice(0, k.indexOf(":")), Number(k.slice(k.indexOf(":") + 1))];
      const want = objections.get(k) || [];
      const row = rows.get(k);
      if (row && JSON.stringify(json(row.google_problems) ?? null) !== JSON.stringify(want)) await db[table].where({ id }).update({ google_problems: want });
    }
  };

  // Custom segments' custom audiences, made before the ad groups that use them.
  const customAudiences = new Map();
  const groupMade = new Map(model.groups.map((g) => [g.id, has(g, "resource_name") ? g.resource_name : null]));
  for (const t of model.targets.filter((t) => t.kind === "custom_segment")) {
    if (has(t, "audience_resource")) {
      customAudiences.set(t.id, t.audience_resource);
      continue;
    }
    if (groupMade.get(t.group)) continue; // added after its ad group was made: not sent
    const key = keys.audience(fresh, t);
    sentRows.add(`ga_launch_targets:${t.id}`);
    let rn = await earlierName(db, key, "CUSTOM_AUDIENCE", async () => {
      const q = queries.customAudience(String(t.name).trim());
      const hit = (await searchFor(account, cfg, q))[0];
      return hit ? hit.custom_audience.resource_name : null;
    });
    if (!rn) {
      try {
        const out = await gads.mutate(cid, "customAudiences", [display.customAudienceOf(t, fresh)], cfg, { ...opts, object: key });
        rn = out.operations[0].resource_name;
      } catch (e) {
        return await refusedAll(e, [{ table: "ga_launch_targets", id: t.id }]);
      }
    }
    await db.ga_launch_targets.where({ id: t.id }).update({ audience_resource: rn });
    customAudiences.set(t.id, rn);
  }

  // Everything that makes the launch, as Check with Google sent it, in its parts.
  const sharedSets = await launches.sharedSetsOf(db, account);
  for (const [name, rn] of Object.entries(made.shared_sets)) sharedSets.set(name, rn);
  const videoAssets = await launches.videoAssetsOf(db, model);
  for (const [id, rn] of Object.entries(made.videos)) videoAssets.set(id, rn);
  const plan = launches.operationsOf(model, reviewed, { uploads: media.ready, sharedSets, videoAssets, customAudiences });
  const { xs, groupTemp } = partsOf(plan);
  // What is made already, by temporary name.
  const names = new Map();
  for (const x of xs) {
    const k = opKey(x.op);
    if (k === "campaignOperation" && has(fresh, "resource_name")) names.set(createdName(x.op), fresh.resource_name);
    if (k === "campaignBudgetOperation" && has(fresh, "budget_resource")) names.set(createdName(x.op), fresh.budget_resource);
  }
  for (const [temp, g] of groupTemp) if (groupMade.get(g)) names.set(temp, groupMade.get(g));

  /**
   * What one part made, from Google's answer to each of its operations (`{ ok, resource_name }`):
   * written on the rows as soon as it is known, and kept for the parts that follow.
   */
  const record = async (part, outcomes) => {
    const launchChange = {};
    const rowNames = new Map();
    part.forEach((x, i) => {
      const o = outcomes[i];
      if (!o || !o.ok || !o.resource_name) return;
      const created = createdName(x.op);
      if (created) names.set(created, o.resource_name);
      const k = opKey(x.op);
      if (k === "campaignBudgetOperation") launchChange.budget_resource = o.resource_name;
      else if (k === "campaignOperation") launchChange.resource_name = o.resource_name;
      else if (x.about.table !== "ga_launches" && (!MAIN[x.about.table] || MAIN[x.about.table].has(k))) rowNames.set(`${x.about.table}:${x.about.id}`, o.resource_name);
      if (k === "assetOperation" && bodyOf(x.op).create?.youtubeVideoAsset) made.videos[bodyOf(x.op).create.youtubeVideoAsset.youtubeVideoId] = o.resource_name;
      if (k === "sharedSetOperation") made.shared_sets[bodyOf(x.op).create.name] = o.resource_name;
    });
    for (const [k, rn] of rowNames) {
      const [table, id] = [k.slice(0, k.indexOf(":")), Number(k.slice(k.indexOf(":") + 1))];
      const update = { resource_name: rn };
      if (table === "ga_launch_ads") update.published_version = launches.adVersionOf(rows.get(k), reviewed.urls);
      await db[table].where({ id }).update(update);
      rows.set(k, { ...rows.get(k), ...update });
    }
    if (Object.keys(launchChange).length) Object.assign(fresh, launchChange);
    await db.ga_launches.where({ id: launch.id }).update({ ...launchChange, made });
  };

  /** Send one part whole (no partial failure), unless an earlier publish made it. Answers false when Google refused it. */
  const sendWhole = async (key, part, find) => {
    for (const x of part) sentRows.add(`${x.about.table}:${x.about.id}`);
    let outcomes = await earlierOutcomes(db, key, part);
    if (!outcomes && find) outcomes = await find();
    if (!outcomes) {
      try {
        const ops = part.map((x) => substitute(x.op, names));
        const each = part.map((x) => ({ object: key, after: exemptionNote(rows.get(`${x.about.table}:${x.about.id}`)) }));
        outcomes = (await gads.mutate(cid, "googleAds", ops, cfg, { ...opts, object: key, each })).operations;
      } catch (e) {
        await refusedAll(e, part.map((x) => x.about));
        return false;
      }
    }
    await record(part, outcomes);
    return true;
  };

  // 1. The campaign.
  const campaignPart = xs.filter((x) => x.group === null && !(has(fresh, "resource_name") && x.about.table === "ga_launch_keywords"));
  if (!has(fresh, "resource_name")) {
    const ok = await sendWhole(keys.campaign(fresh), campaignPart, async () => {
      if (!["sending", "unknown"].includes((await lastChange(db, keys.campaign(fresh)))?.status)) return null;
      const q = queries.campaign(fresh.name);
      const hit = (await searchFor(account, cfg, q))[0];
      if (!hit) return null;
      // Its negatives were made with it: found by their words, so that they are not made again.
      const qn = queries.campaignNegatives(hit.campaign.resource_name);
      const negatives = campaignPart.some((x) => bodyOf(x.op).create?.keyword) ? await searchFor(account, cfg, qn) : [];
      return campaignPart.map((x) => {
        const k = opKey(x.op);
        if (k === "campaignOperation") return { ok: true, resource_name: hit.campaign.resource_name };
        if (k === "campaignBudgetOperation") return { ok: true, resource_name: hit.campaign.campaign_budget };
        const kw = bodyOf(x.op).create?.keyword;
        const n = kw && negatives.find((r) => r.campaign_criterion.keyword.text === kw.text && r.campaign_criterion.keyword.match_type === kw.matchType);
        return n ? { ok: true, resource_name: n.campaign_criterion.resource_name } : null;
      });
    });
    if (!ok) return { done: true };
    await db.ga_launches.where({ id: launch.id }).update({ campaign_version: launches.campaignVersionOf(model) });
  }

  // 2. Each ad group or asset group, and its new or changed ads.
  const isKeyword = (x) => x.about.table === "ga_launch_keywords";
  for (const g of model.groups) {
    const groupPart = xs.filter((x) => x.group === g.id && !isKeyword(x));
    if (!groupMade.get(g.id)) {
      const key = keys.group(fresh, g);
      const ok = await sendWhole(key, groupPart, async () => {
        if (!["sending", "unknown"].includes((await lastChange(db, key))?.status)) return null;
        return await findGroup(account, cfg, fresh, g, groupPart, isPmax);
      });
      if (!ok) return { done: true };
      counts.groups += 1;
      const rn = rows.get(`ga_launch_groups:${g.id}`).resource_name;
      groupMade.set(g.id, rn);
      // A Performance Max asset group's assets are its row of ads: it is the asset group.
      if (isPmax) {
        for (const ad of model.ads.filter((a) => a.group === g.id)) {
          await db.ga_launch_ads.where({ id: ad.id }).update({ resource_name: rn, published_version: launches.adVersionOf(ad, reviewed.urls) });
        }
      }
      continue;
    }
    if (isPmax) continue;
    for (const ad of model.ads.filter((a) => a.group === g.id)) {
      const row = rows.get(`ga_launch_ads:${ad.id}`);
      const version = launches.adVersionOf(ad, reviewed.urls);
      if (has(row, "resource_name") && row.published_version === version) continue;
      const old = has(row, "resource_name") ? row.resource_name : null;
      const part = groupPart.filter((x) => x.about.table === "ga_launch_ads" && x.about.id === ad.id);
      const key = keys.ad(fresh, ad, version);
      const ok = await sendWhole(key, part, async () => {
        if (!["sending", "unknown"].includes((await lastChange(db, key))?.status)) return null;
        return await findAd(db, account, cfg, groupMade.get(g.id), part, model);
      });
      if (!ok) return { done: true };
      const now_ = rows.get(`ga_launch_ads:${ad.id}`);
      if (old && now_.resource_name !== old) {
        // A changed ad: the new one takes the old one's place, which is paused.
        const status = (rn, to, from) => ({ adGroupAdOperation: { update: { resourceName: rn, status: to }, updateMask: "status" }, from });
        const changes = [status(old, "PAUSED", "ENABLED")];
        if (fresh.status === "live") changes.unshift(status(now_.resource_name, "ENABLED", "PAUSED"));
        try {
          await gads.mutate(cid, "googleAds", changes.map(({ from, ...op }) => op), cfg, {
            ...opts,
            each: changes.map((c) => ({ object: c.adGroupAdOperation.update.resourceName, before: { status: c.from }, after: { status: c.adGroupAdOperation.update.status } })),
          });
        } catch (e) {
          return await refusedAll(e, changes.map(() => ({ table: "ga_launch_ads", id: ad.id })));
        }
        await db.ga_launch_ads.where({ id: ad.id }).update({ replaced_resources: [...list(row.replaced_resources), old] });
        counts.changed += 1;
      } else counts.ads += 1;
    }
  }

  // 3. Keywords and negatives, each apart: Google's refusal of one is written on its row.
  const wanted = model.keywords.filter((k) => !has(rows.get(`ga_launch_keywords:${k.id}`), "resource_name") && (!has(k, "group") || groupMade.get(k.group)));
  const batch = [];
  for (const k of wanted) {
    const x = xs.find((y) => isKeyword(y) && y.about.id === k.id);
    if (!x) continue;
    sentRows.add(`ga_launch_keywords:${k.id}`);
    const key = keys.keyword(fresh, k);
    let outcome = await earlierOutcomes(db, key, [x]);
    if (!outcome && ["sending", "unknown"].includes((await lastChange(db, key))?.status)) outcome = await findKeyword(account, cfg, fresh, k, groupMade.get(k.group));
    if (outcome) await record([x], outcome);
    else batch.push({ x, key });
  }
  if (batch.length) {
    let out;
    try {
      out = await gads.mutate(cid, "googleAds", batch.map(({ x }) => substitute(x.op, names)), cfg, {
        ...opts,
        partial_failure: true,
        each: batch.map(({ x, key }) => ({ object: key, after: exemptionNote(rows.get(`ga_launch_keywords:${x.about.id}`)) })),
      });
    } catch (e) {
      return await refusedAll(e, batch.map(({ x }) => x.about));
    }
    await record(batch.map(({ x }) => x), out.operations);
    out.operations.forEach((o, i) => {
      if (o.ok) counts.keywords += 1;
      else {
        counts.refused += 1;
        for (const err of o.errors || [{ message: o.error }]) object("ga_launch_keywords", batch[i].x.about.id, launches.objection(err));
      }
    });
  }
  await writeObjections();
  if (counts.refused) {
    const first = [...objections.values()].flat()[0]?.message || "a keyword was refused";
    return await stop(
      `Google refused ${counts.refused === 1 ? "a keyword" : `${counts.refused} keywords`} (see Google's objections); the rest is made at Google, paused: fix them, or take them out, and approve again`,
      { failed: true, problem: first },
    );
  }

  await db.ga_launches.where({ id: launch.id }).update({
    status: running ? fresh.status : "published",
    published_version: fresh.approved_version,
    published_at: iso(now),
    google_problems: [],
    publish_result: running ? madeAtGoogle(counts, fresh.status === "live") : "Made at Google, paused: turn it on to run",
  });
  await alerts.resolve(db, "launch_failed", `launch ${launch.id}`, now);
  return { done: true };
}

const quote = (s) => `'${String(s).replace(/\\/g, "\\\\").replace(/'/g, "\\'")}'`;

/** The searches that find what a write whose answer never came made (each a GAQL query). */
const queries = {
  customAudience: (name) =>
    gaql.query({ select: ["custom_audience.resource_name", "custom_audience.name"], from: "custom_audience", where: [`custom_audience.name = ${quote(name)}`, "custom_audience.status = 'ENABLED'"] }),
  campaign: (name) =>
    gaql.query({ select: ["campaign.resource_name", "campaign.campaign_budget", "campaign.name"], from: "campaign", where: [`campaign.name = ${quote(name)}`, "campaign.status != 'REMOVED'"] }),
  campaignNegatives: (campaign) =>
    gaql.query({
      select: ["campaign_criterion.resource_name", "campaign_criterion.keyword.text", "campaign_criterion.keyword.match_type"],
      from: "campaign_criterion",
      where: [`campaign_criterion.campaign = ${quote(campaign)}`, "campaign_criterion.type = 'KEYWORD'", "campaign_criterion.negative = TRUE"],
    }),
  group: (kind, campaign, name) =>
    gaql.query({ select: [`${kind}.resource_name`, `${kind}.name`], from: kind, where: [`${kind}.campaign = ${quote(campaign)}`, `${kind}.name = ${quote(name)}`, `${kind}.status != 'REMOVED'`] }),
  ads: (group, order = "") =>
    gaql.query({ select: ["ad_group_ad.resource_name", "ad_group_ad.ad.id"], from: "ad_group_ad", where: [`ad_group_ad.ad_group = ${quote(group)}`], orderBy: `ad_group_ad.ad.id${order ? ` ${order}` : ""}` }),
  keyword: (kind, parentClause, text, match) =>
    gaql.query({
      select: [`${kind}.resource_name`, `${kind}.keyword.text`, `${kind}.keyword.match_type`, `${kind}.negative`],
      from: kind,
      where: [parentClause, `${kind}.keyword.text = ${quote(text)}`, `${kind}.keyword.match_type = '${match}'`],
    }),
};

/**
 * Google's answer to a part an earlier publish sent (`part`, its operations as they would be sent
 * now): each operation's outcome from the change log, when its request was answered and made
 * (`done`), or null. The change log's rows are matched to the operations by their kind of resource,
 * in order, so a part rebuilt with an operation more or less still finds what was made.
 */
async function earlierOutcomes(db, key, part) {
  const last = await lastChange(db, key);
  if (!last || last.status !== "done") return null;
  const byType = new Map();
  for (const r of await lastRequest(db, key)) byType.set(r.resource_type, [...(byType.get(r.resource_type) || []), r]);
  return part.map((x) => {
    const r = (byType.get(describe("googleAds", x.op).resource_type) || []).shift();
    return r ? { ok: r.status === "done", resource_name: json(r.answer)?.resource_name ?? null } : null;
  });
}

/** The resource name of a `type` an earlier request about `key` made, or found at Google by `find` when its answer never came. */
async function earlierName(db, key, type, find) {
  const last = await lastChange(db, key);
  if (!last) return null;
  if (last.status === "done") {
    const rows = await lastRequest(db, key);
    const hit = rows.find((r) => r.resource_type === type && r.status === "done");
    return hit ? json(hit.answer)?.resource_name ?? null : null;
  }
  if (["sending", "unknown"].includes(last.status)) return await find();
  return null;
}

/**
 * An ad group or asset group of `g`'s name in the launch's campaign, made by a request whose answer
 * never came: its outcome, and its ads' in the order they were made (by their ids), or null.
 */
async function findGroup(account, cfg, launch, g, part, isPmax) {
  const kind = isPmax ? "asset_group" : "ad_group";
  const q = queries.group(kind, launch.resource_name, g.name);
  const hit = (await searchFor(account, cfg, q))[0];
  if (!hit) return null;
  const rn = hit[kind].resource_name;
  let ads = [];
  if (!isPmax) {
    const qa = queries.ads(rn);
    ads = (await searchFor(account, cfg, qa)).map((r) => r.ad_group_ad.resource_name);
  }
  let n = 0;
  return part.map((x) => (GROUP_OPS.has(opKey(x.op)) ? { ok: true, resource_name: rn } : opKey(x.op) === "adGroupAdOperation" ? { ok: !!ads[n], resource_name: ads[n++] ?? null } : null));
}

/** An ad made by a request whose answer never came: an ad of its ad group that no row of the module holds. */
async function findAd(db, account, cfg, groupResource, part, model) {
  const q = queries.ads(groupResource, "DESC");
  const known = new Set();
  for (const a of model.ads) {
    if (has(a, "resource_name")) known.add(a.resource_name);
    for (const r of list(a.replaced_resources)) known.add(r);
  }
  for (const m of await db.ga_ads.where({ ad_group_resource: groupResource }).limit(ROWS).rows()) known.add(m.resource_name);
  const hit = (await searchFor(account, cfg, q)).find((r) => !known.has(r.ad_group_ad.resource_name));
  if (!hit) return null;
  return part.map((x) => (opKey(x.op) === "adGroupAdOperation" ? { ok: true, resource_name: hit.ad_group_ad.resource_name } : null));
}

/** A keyword made by a request whose answer never came: the ad group's (or campaign's) keyword of its words and match type. */
async function findKeyword(account, cfg, launch, k, groupResource) {
  const [kind, parent] = has(k, "group") ? ["ad_group_criterion", `ad_group_criterion.ad_group = ${quote(groupResource)}`] : ["campaign_criterion", `campaign_criterion.campaign = ${quote(launch.resource_name)}`];
  const q = queries.keyword(kind, parent, String(k.text).trim(), k.match_type);
  const hit = (await searchFor(account, cfg, q)).find((r) => !!r[kind].negative === !!k.negative);
  return hit ? [{ ok: true, resource_name: hit[kind].resource_name }] : null;
}

/** What publishing more of a launch at Google made, in words. */
function madeAtGoogle({ groups, ads, changed, keywords }, live) {
  const what = [];
  if (groups) what.push(groups === 1 ? "a new ad group" : `${groups} new ad groups`);
  if (ads) what.push(ads === 1 ? "a new ad" : `${ads} new ads`);
  if (changed) what.push(changed === 1 ? "a changed ad's new ad" : `${changed} changed ads' new ads`);
  if (keywords) what.push(keywords === 1 ? "a new keyword" : `${keywords} new keywords`);
  if (!what.length) return "Nothing new to make at Google";
  const notes = [`Made at Google, paused: ${what.length === 1 ? what[0] : `${what.slice(0, -1).join(", ")} and ${what.at(-1)}`}`];
  if (changed) notes.push(live ? "a changed ad's new ad runs in place of the old one, which is paused" : "the old ad of a changed one is paused");
  if (live && (groups || ads)) notes.push("resume the new ones to run them (the action Resume)");
  return notes.join("; ");
}

//
// Turning on (GA11.5)
//

/** Ask for a launch to be turned on, as `user`, who must be an approver: now, or at `at`. The service does it. */
async function requestTurnOn(db, settings, launchId, user, at, now = Date.now()) {
  const person = approverOf(user, settings);
  if (!person) throw new Error(`Only ${WHO_MAY} turns a launch on, as themselves: run the action signed in`);
  const launch = await db.ga_launches.where({ id: Number(launchId) }).first();
  if (!launch) throw new Error(`There is no launch ${launchId}`);
  if (launch.status !== "published") throw new Error(`The launch is ${launch.status}: only a launch made at Google, and not running yet, is turned on`);
  let when = now;
  if (at !== null && at !== undefined && at !== "") {
    when = msOf(at);
    if (!Number.isFinite(when)) throw new Error(`Not a time: ${JSON.stringify(at)}`);
    when = Math.max(when, now);
  }
  await db.ga_launches.where({ id: launch.id }).update({
    turn_on_at: iso(when),
    turn_on_by: person.id,
    turn_on_by_email: person.email,
    publish_result: when > now ? `To be turned on at ${iso(when)}` : "Being turned on",
  });
  return { launch: launch.id, turn_on_at: iso(when) };
}

/**
 * Turn a launch on: the client's limits checked again, then its ads, ad groups and campaign set
 * `ENABLED` in one request. Answers `{ done }`.
 */
async function turnOn(db, settings, launch, cfg, now) {
  const refuse = async (publish_result) => {
    await db.ga_launches.where({ id: launch.id }).update({ turn_on_at: null, publish_result });
    await alerts.raise(db, { kind: "launch_failed", object: `launch ${launch.id}`, message: `The launch ${launch.name} was not turned on: ${publish_result}`, client: launch.client, account: launch.account, details: { launch: launch.id } }, now);
    return { done: true };
  };
  if (launch.status !== "published") return await refuse(`Not turned on: the launch is ${launch.status}`);
  const model = await launches.load(db, settings, launch, now);
  if (has(launch, "end_date") && launch.end_date < model.today) return await refuse("Not turned on: its last day has passed");
  const errors = launches.errorsIn(launches.limitsOf(model));
  if (errors.length) return await refuse(`Not turned on: ${errors.map((e) => e.message).join("; ")}`);
  if (!cfg) {
    const publish_result = "Waiting to be turned on: the module does not reach the account";
    if (launch.publish_result !== publish_result) await db.ga_launches.where({ id: launch.id }).update({ publish_result });
    return { done: false };
  }
  const enable = (k, rn) => ({ [k]: { update: { resourceName: rn, status: "ENABLED" }, updateMask: "status" } });
  const ops = [];
  if (launch.type !== "performance_max") {
    for (const ad of model.ads) if (has(ad, "resource_name")) ops.push(enable("adGroupAdOperation", ad.resource_name));
    for (const g of model.groups) if (has(g, "resource_name")) ops.push(enable("adGroupOperation", g.resource_name));
  }
  ops.push(enable("campaignOperation", launch.resource_name));
  const opts = { login: model.account.login_customer_id || null, who: `${launch.turn_on_by_email || "an approver"}, who turned the launch on` };
  try {
    await gads.mutate(model.account.customer_id, "googleAds", ops, cfg, {
      ...opts,
      each: ops.map((op) => ({ object: bodyOf(op).update.resourceName, before: { status: "PAUSED" }, after: { status: "ENABLED" } })),
    });
  } catch (e) {
    if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
    return await refuse(`Google refused to turn it on: ${launches.objection(objectionsOf(e)[0]).message}`);
  }
  await db.ga_launches.where({ id: launch.id }).update({ status: "live", turned_on_at: iso(now), turn_on_at: null, publish_result: "Turned on: it runs at Google" });
  await alerts.resolve(db, "launch_failed", `launch ${launch.id}`, now);
  return { done: true };
}

//
// The service's part (`launches.pass`)
//

/**
 * Publish what was approved, turn on what is due, and end live launches past their last day.
 * Answers `{ more }`: whether it stopped part way.
 */
async function passPublish(db, context, settings, reach, now) {
  const run = async (launch, key, work, failed) => {
    if ((context.waits.get(key) || 0) > now) return;
    const account = has(launch, "account") ? await db.ga_accounts.where({ id: launch.account }).first() : null;
    try {
      const { done } = await work(account ? reach.cfg(account) : null);
      if (done) context.waits.delete(key);
    } catch (e) {
      if (passing(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ga_launches.where({ id: launch.id }).update({ publish_result: `Waiting to go on: ${said(e)}` });
      } else {
        context.log.error(`google-ads: ${failed} ${launch.name}: ${said(e)}`);
        context.waits.set(key, now + RETRY_MS);
        await db.ga_launches.where({ id: launch.id }).update({ publish_result: `Stopped: ${said(e)}; it is tried again in a few minutes` });
      }
    }
  };
  const candidates = await db.ga_launches.where({ status: { in: ["approved", "publishing", "published", "live"] } }).limit(ROWS).rows();
  for (const launch of candidates.filter(toPublish)) {
    if (context.stopped()) return { more: true };
    await run(launch, `publish:${launch.id}`, (cfg) => publishLaunch(db, settings, launch, cfg, now), "could not publish the launch");
  }
  for (const launch of await db.ga_launches.where({ status: "published" }).limit(ROWS).rows()) {
    if (context.stopped()) return { more: true };
    const at = msOf(launch.turn_on_at);
    if (at === null || at > now || toPublish(launch)) continue;
    await run(launch, `turn on:${launch.id}`, (cfg) => turnOn(db, settings, launch, cfg, now), "could not turn on the launch");
  }
  for (const launch of await db.ga_launches.where({ status: "live" }).limit(ROWS).rows()) {
    if (!has(launch, "end_date")) continue;
    const account = has(launch, "account") ? await db.ga_accounts.where({ id: launch.account }).first() : null;
    let today;
    try {
      today = gaql.todayIn(account?.time_zone || "UTC", now);
    } catch {
      today = gaql.todayIn("UTC", now);
    }
    if (launch.end_date < today) await db.ga_launches.where({ id: launch.id }).update({ status: "ended", ended_at: iso(now), publish_result: "Ended: its last day has passed" });
  }
  return { more: false };
}

module.exports = {
  ADMIN_ROLE,
  approverOf,
  keys,
  queries,
  approve,
  approveAs,
  pendingOf,
  exemptibleOf,
  requestExemption,
  toPublish,
  partsOf,
  substitute,
  publishLaunch,
  requestTurnOn,
  turnOn,
  passPublish,
};
