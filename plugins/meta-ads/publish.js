// **Approval, publishing and turning on** (TODO-meta-ads MA7.2–MA7.4, MA7.6): a launch checked as a
// draft (`launches.js`) goes to Meta in three steps, the first and last each a named admin's.
//
// - **Approving** (`approve`, the action Approve launch). Only an admin, as themselves: the launch
//   is reviewed again, and one with an error or held by its brief is refused. What was approved is
//   kept as a fingerprint (`approved_version`); a change after it sends the launch back to draft
//   (`reviewLaunch`). Approval is never a tool of an agent (decision 10). A client that approves in
//   the portal (MA11) has its people with "may approve" approve as well (`approveAs`, from
//   `portal.js`).
// - **Publishing** (`publishLaunch`, by the service `launches`): the media at the ad account first
//   (MA5), then the campaign, the ad sets, and each ad's creative and ad, in that order, **all
//   paused**. Each Meta id is written on its row as soon as Meta answers, so a publish that stops
//   part way (a refusal, a restart, a rate limit) goes on from there. A write whose answer never came
//   is the change log's `unknown`: before making that object again, its parent is asked for one of
//   that name made since (`made`), so nothing that spends is made twice. A creative is made again
//   (a creative alone runs nothing).
// - **Turning on** (`turnOn`, the action Turn on launch, now or at a time): the client's limits
//   checked again, then the ads, the ad sets and last the campaign set `ACTIVE`, each a logged
//   change; the launch is `live`.
//
// A launch at Meta can still get new ad sets and ads, and an ad's text or media can change: they
// are approved like the first time and published paused. A changed ad becomes a new ad (Meta does
// not change a creative), and the old one is paused; in a live launch the new ad is turned on in
// its place, since a person turned the launch on and approved the change.
//
// Ads Meta's review refuses (MA7.6) are read from the mirror (`ma_ads`, kept by the sync service):
// the reason is written on the launch's ad and the launch, and raised as an alert.

"use strict";

const graph = require("./graph.js");
const { lastChange } = require("./changes.js");
const alerts = require("./alerts.js");
const launches = require("./launches.js");

const iso = (ms) => new Date(ms).toISOString();
const ms = (v) => (v === null || v === undefined || v === "" ? null : v instanceof Date ? v.getTime() : Date.parse(v));
const ROWS = 1000;

/** The role of an admin. */
const ADMIN_ROLE = 1;

/** How long before a write's start an object Meta lists may have been made by it (clocks differ). */
const CLOCK_SLACK_MS = 5 * 60 * 1000;

/** The admin a user is, `{ id, email }`, or null: approving and turning on are an admin's, as themselves. */
function adminOf(user) {
  if (!user || typeof user !== "object" || Number(user.role_id) !== ADMIN_ROLE) return null;
  if (user.id === null || user.id === undefined || user.id === "") return null;
  return { id: user.id, email: user.email ? String(user.email) : String(user.id) };
}

/** The keys a part of a launch has in the change log (`ma_changes.object`). An ad's include its version. */
const keys = {
  campaign: (launch) => `launch ${launch.id} campaign`,
  adset: (launch, s) => `launch ${launch.id} ad set ${s.id}`,
  creative: (launch, ad, version) => `launch ${launch.id} ad ${ad.id} creative ${version.slice(0, 12)}`,
  ad: (launch, ad, version) => `launch ${launch.id} ad ${ad.id} version ${version.slice(0, 12)}`,
};

/** A launch's ad as it should be made now: its version, from its landing address as reviewed. */
const versionOf = (ad, reviewed) => launches.adVersion(ad, reviewed.ads.get(ad.id)?.landing_url ?? ad.landing_url);

/**
 * The id of the object `object` names, made by `create` unless an earlier publish made it: a change
 * Meta answered gives its id; one whose answer never came (`sending`, `unknown`) is looked for at
 * Meta with `find(since)`; a refusal made nothing.
 */
async function made(db, object, create, find) {
  const last = await lastChange(db, object);
  if (last && last.status === "done" && last.meta_id) return String(last.meta_id);
  if (last && (last.status === "sending" || last.status === "unknown") && find) {
    const found = await find(ms(last.sent_at) - CLOCK_SLACK_MS);
    if (found) return String(found);
  }
  const answer = await create();
  if (!answer || !answer.id) throw new Error(`Meta made ${object} without saying its id`);
  return String(answer.id);
}

/** The newest object of `name` on an edge (`/act_1/campaigns`, `/<campaign>/adsets`), made since `since`. */
async function findByName(edge, name, since, cfg) {
  // Meta lists what is not deleted or archived by default, and what a publish made is paused.
  const query = { fields: "id,name,created_time" };
  if (edge.endsWith("/campaigns")) query.filtering = [{ field: "name", operator: "CONTAIN", value: name }];
  const rows = await graph.getAllPages(edge, query, cfg);
  const hit = rows.filter((r) => r.name === name && (ms(r.created_time) ?? 0) >= since).sort((a, b) => (ms(b.created_time) ?? 0) - (ms(a.created_time) ?? 0))[0];
  return hit ? hit.id : null;
}

/** Set an object's status at Meta, as a logged change. */
async function setStatus(metaId, status, before, cfg, opts) {
  await graph.post(`/${metaId}`, { status }, cfg, { ...opts, object: String(metaId), before: before ? { status: before } : null, after: { status } });
}

//
// Approving (MA7.2)
//

/**
 * Approve a launch, as the admin `user`. A draft (or a launch whose publishing failed) becomes
 * `approved`, and the service publishes it; a launch at Meta keeps its status, and the service
 * publishes what it does not have yet. Throws, saying why, when it may not be approved.
 */
async function approve(db, settings, launchId, user, now = Date.now()) {
  const admin = adminOf(user);
  if (!admin) throw new Error("Only an admin approves a launch, as themselves: run the action as a signed-in admin");
  return await approveAs(db, settings, launchId, admin, now);
}

/**
 * Approve a launch as `approver` (`{ id, email }`): an admin (`approve`), or a client's person in
 * the portal (`portal.js`), who names the `version` they were shown, so a launch changed since is
 * refused rather than approved unseen.
 */
async function approveAs(db, settings, launchId, approver, now = Date.now(), version = null) {
  const admin = approver;
  const launch = await db.ma_launches.where({ id: Number(launchId) }).first();
  if (!launch) throw new Error(`There is no launch ${launchId}`);
  if (!["draft", "failed", "published", "live"].includes(launch.status)) throw new Error(`The launch is ${launch.status}: there is nothing to approve`);
  const reviewed = await launches.reviewLaunch(db, settings, launch, now);
  if (version !== null && reviewed.version !== version) throw new Error("The launch has changed since it was shown: look at it again");
  const errors = reviewed.problems.filter((p) => p.severity === "error");
  if (errors.length) throw new Error(`The launch cannot be approved: ${errors.map((e) => e.message).join("; ")}`);
  if (reviewed.held) throw new Error(`The launch cannot be approved yet: ${reviewed.held}`);
  const running = ["published", "live"].includes(launch.status);
  if (running && !launches.pendingOf(reviewed.model, reviewed.ads).count) throw new Error("Everything of the launch is at Meta: there is nothing to approve");
  const status = running ? launch.status : "approved";
  await db.ma_launches.where({ id: launch.id }).update({
    status,
    approved_by: admin.id,
    approved_by_email: admin.email,
    approved_at: iso(now),
    approved_version: reviewed.version,
    publish_result: running ? "Approved: what is new is being made at Meta, paused" : "Approved: being made at Meta, paused",
  });
  return { launch: launch.id, status, approved_version: reviewed.version };
}

//
// Publishing (MA7.3)
//

/** Whether a launch has something approved to publish. */
const toPublish = (launch) =>
  ["approved", "publishing"].includes(launch.status) ||
  (["published", "live"].includes(launch.status) && !!launch.approved_version && launch.approved_version !== launch.published_version);

/**
 * Publish what was approved of a launch, paused. Answers `{ done }`: false while its media is on its
 * way. Meta's refusal fails the launch (its objection on the row it concerns, and an alert); a
 * failure that passes is thrown, and the service tries again later.
 */
async function publishLaunch(db, settings, launch, cfg, now) {
  const reviewed = await launches.reviewLaunch(db, settings, launch, now);
  const { model } = reviewed;
  const fresh = await db.ma_launches.where({ id: launch.id }).first();
  const running = ["published", "live"].includes(fresh.status);
  const UNAPPROVED = { approved_by: null, approved_at: null, approved_by_email: null, approved_version: null };

  /**
   * Stop, the approval taken back: a launch the module finds wrong before anything is made goes back
   * to draft; one Meta refused, or with something at Meta already, has failed. A launch at Meta keeps
   * its status.
   */
  const stop = async (publish_result, { failed = false, problem = publish_result } = {}) => {
    const status = running ? fresh.status : failed || fresh.meta_id ? "failed" : "draft";
    await db.ma_launches.where({ id: launch.id }).update({ ...UNAPPROVED, status, publish_result });
    if (status !== "draft") {
      await alerts.raise(db, { kind: "launch_failed", object: `launch ${launch.id}`, message: `The launch ${launch.name} was not published: ${problem}`, client: launch.client, account: launch.account, details: { launch: launch.id } }, now);
    }
    return { done: true };
  };

  // The review took the approval back: changed since.
  if (!fresh.approved_version) return { done: true };
  if (reviewed.version !== fresh.approved_version) return await stop("Changed after it was approved: approve it again");
  const errors = reviewed.problems.filter((p) => p.severity === "error");
  if (errors.length) return await stop(`Not published: ${errors.map((e) => e.message).join("; ")}`);
  if (reviewed.held) return await stop(`Not published: ${reviewed.held}`);
  if (!cfg) {
    const publish_result = "Waiting: no enabled connection reaches the ad account";
    if (fresh.publish_result !== publish_result) await db.ma_launches.where({ id: launch.id }).update({ publish_result });
    return { done: false };
  }
  if (fresh.status === "approved") await db.ma_launches.where({ id: launch.id }).update({ status: "publishing" });

  const media = await launches.mediaAtAccount(db, model, now);
  if (media.failed.size) {
    const [id, why] = [...media.failed][0];
    return await stop(`${model.media.get(id).name} did not reach the ad account: ${why}`, { failed: true });
  }
  if (media.waiting) {
    const publish_result = `Waiting for ${media.waiting === 1 ? "a picture or film" : `${media.waiting} pictures and films`} to reach the ad account`;
    if (fresh.publish_result !== publish_result) await db.ma_launches.where({ id: launch.id }).update({ publish_result });
    return { done: false };
  }

  const account = model.account.meta_id;
  const act = `act_${account}`;
  const opts = { account, who: `${fresh.approved_by_email || "an admin"}, who approved the launch` };
  let at = { table: "ma_launches", id: launch.id };
  const counts = { sets: 0, ads: 0, changed: 0 };
  try {
    // The campaign.
    let campaignId = fresh.meta_id;
    if (!campaignId) {
      campaignId = await made(
        db,
        keys.campaign(launch),
        () => graph.post(`/${act}/campaigns`, launches.campaignParams(fresh), cfg, { ...opts, object: keys.campaign(launch) }),
        (since) => findByName(`/${act}/campaigns`, fresh.name, since, cfg),
      );
      await db.ma_launches.where({ id: launch.id }).update({ meta_id: campaignId });
    }
    // The ad sets.
    const adsetIds = new Map();
    for (const s of model.adsets) {
      at = { table: "ma_launch_adsets", id: s.id };
      let id = s.meta_id;
      if (!id) {
        const key = keys.adset(launch, s);
        id = await made(
          db,
          key,
          () => graph.post(`/${act}/adsets`, launches.adsetParams(fresh, s, campaignId, model.assets), cfg, { ...opts, object: key }),
          (since) => findByName(`/${campaignId}/adsets`, s.name, since, cfg),
        );
        await db.ma_launch_adsets.where({ id: s.id }).update({ meta_id: id, published_version: launches.adsetVersion(s), meta_problems: [] });
        counts.sets += 1;
      }
      adsetIds.set(s.id, id);
    }
    // The ads: new ones, and those whose text or media changed.
    for (const ad of model.ads) {
      at = { table: "ma_launch_ads", id: ad.id };
      const version = versionOf(ad, reviewed);
      if (ad.meta_id && ad.published_version === version) continue;
      const landing_url = reviewed.ads.get(ad.id).landing_url;
      const ids = launches.list(ad.media).map(Number);
      const creativeKey = keys.creative(launch, ad, version);
      const creativeId = await made(db, creativeKey, () =>
        graph.post(
          `/${act}/adcreatives`,
          launches.creativeParams(ad, {
            media: ids.map((id) => ({ ...model.media.get(id), upload: media.ready.get(id) })),
            page: model.assets.get(ad.page),
            instagram: ad.instagram !== null && ad.instagram !== undefined ? model.assets.get(ad.instagram) : null,
            landing_url,
          }),
          cfg,
          { ...opts, object: creativeKey },
        ),
      );
      await db.ma_launch_ads.where({ id: ad.id }).update({ creative_meta_id: creativeId });
      const adsetId = adsetIds.get(ad.adset);
      const adKey = keys.ad(launch, ad, version);
      const adId = await made(
        db,
        adKey,
        () => graph.post(`/${act}/ads`, adParams(ad, adsetId, creativeId), cfg, { ...opts, object: adKey }),
        (since) => findByName(`/${adsetId}/ads`, ad.name, since, cfg),
      );
      const update = { meta_id: adId, published_version: version, meta_problems: [] };
      if (ad.meta_id && ad.meta_id !== adId) {
        // A changed ad: the new one takes the old one's place, which is paused.
        if (fresh.status === "live") await setStatus(adId, "ACTIVE", "PAUSED", cfg, opts);
        await setStatus(ad.meta_id, "PAUSED", null, cfg, opts);
        update.replaced_meta_ids = [...launches.list(ad.replaced_meta_ids), ad.meta_id];
        update.review_status = null;
        update.refused_because = null;
        await alerts.resolve(db, "ad_refused", ad.meta_id, now);
      }
      await db.ma_launch_ads.where({ id: ad.id }).update(update);
      if (ad.meta_id) counts.changed += 1;
      else counts.ads += 1;
    }
  } catch (e) {
    if (launches.passing(e)) throw e;
    await db[at.table].where({ id: at.id }).update({ meta_problems: [launches.objection(e)] });
    const { message } = launches.objection(e);
    return await stop(`Meta refused it: ${message} (see Meta's objections)`, { failed: true, problem: message });
  }

  await db.ma_launches.where({ id: launch.id }).update({
    status: running ? fresh.status : "published",
    published_version: fresh.approved_version,
    published_at: iso(now),
    meta_problems: [],
    publish_result: running ? madeAtMeta(counts, fresh.status === "live") : "Made at Meta, paused: turn it on to run",
  });
  await alerts.resolve(db, "launch_failed", `launch ${launch.id}`, now);
  return { done: true };
}

/** What publishing more of a launch at Meta made, in words. */
function madeAtMeta({ sets, ads, changed }, live) {
  const what = [];
  if (sets) what.push(sets === 1 ? "a new ad set" : `${sets} new ad sets`);
  if (ads) what.push(ads === 1 ? "a new ad" : `${ads} new ads`);
  if (changed) what.push(changed === 1 ? "a changed ad's new ad" : `${changed} changed ads' new ads`);
  if (!what.length) return "Nothing new to make at Meta";
  const notes = [`Made at Meta, paused: ${what.length === 1 ? what[0] : `${what.slice(0, -1).join(", ")} and ${what.at(-1)}`}`];
  if (changed) notes.push(live ? "a changed ad's new ad runs in place of the old one, which is paused" : "the old ad of a changed one is paused");
  if (live && (sets || ads)) notes.push("resume the new ones to run them");
  return notes.join("; ");
}

/** An ad, `POST /act_<id>/ads`. Always paused. */
const adParams = (ad, adsetId, creativeId) => ({ name: ad.name, adset_id: String(adsetId), creative: { creative_id: String(creativeId) }, status: "PAUSED" });

//
// Turning on (MA7.4)
//

/**
 * Ask for a launch to be turned on, as the admin `user`: now, or at `at`. The service does it
 * (`turnOn`). Throws, saying why, when it may not be.
 */
async function requestTurnOn(db, launchId, user, at, now = Date.now()) {
  const admin = adminOf(user);
  if (!admin) throw new Error("Only an admin turns a launch on, as themselves: run the action as a signed-in admin");
  const launch = await db.ma_launches.where({ id: Number(launchId) }).first();
  if (!launch) throw new Error(`There is no launch ${launchId}`);
  if (launch.status !== "published") throw new Error(`The launch is ${launch.status}: only a launch made at Meta, and not running yet, is turned on`);
  let when = now;
  if (at !== null && at !== undefined && at !== "") {
    when = ms(at);
    if (!Number.isFinite(when)) throw new Error(`Not a time: ${JSON.stringify(at)}`);
    when = Math.max(when, now);
  }
  await db.ma_launches.where({ id: launch.id }).update({ turn_on_at: iso(when), turn_on_by: admin.id, turn_on_by_email: admin.email, publish_result: when > now ? `To be turned on at ${iso(when)}` : "Being turned on" });
  return { launch: launch.id, turn_on_at: iso(when) };
}

/**
 * Turn a launch on: the client's limits checked again (what was spent may have grown since it was
 * approved), then its ads, its ad sets and last its campaign set `ACTIVE`. Answers `{ done }`.
 */
async function turnOn(db, settings, launch, cfg, now) {
  const refuse = async (publish_result) => {
    await db.ma_launches.where({ id: launch.id }).update({ turn_on_at: null, publish_result });
    await alerts.raise(db, { kind: "launch_failed", object: `launch ${launch.id}`, message: `The launch ${launch.name} was not turned on: ${publish_result}`, client: launch.client, account: launch.account, details: { launch: launch.id } }, now);
    return { done: true };
  };
  if (launch.status !== "published") return await refuse(`Not turned on: the launch is ${launch.status}`);
  const model = await launches.load(db, settings, launch, now);
  const end = ms(launch.end_time);
  if (end !== null && end <= now) return await refuse("Not turned on: the launch has ended");
  const errors = launches.limitsOf(model, now).filter((p) => p.severity === "error");
  if (errors.length) return await refuse(`Not turned on: ${errors.map((e) => e.message).join("; ")}`);
  if (!cfg) {
    const publish_result = "Waiting to be turned on: no enabled connection reaches the ad account";
    if (launch.publish_result !== publish_result) await db.ma_launches.where({ id: launch.id }).update({ publish_result });
    return { done: false };
  }
  const opts = { account: model.account.meta_id, who: `${launch.turn_on_by_email || "an admin"}, who turned the launch on` };
  try {
    for (const ad of model.ads) if (ad.meta_id) await setStatus(ad.meta_id, "ACTIVE", "PAUSED", cfg, opts);
    for (const s of model.adsets) if (s.meta_id) await setStatus(s.meta_id, "ACTIVE", "PAUSED", cfg, opts);
    await setStatus(launch.meta_id, "ACTIVE", "PAUSED", cfg, opts);
  } catch (e) {
    if (launches.passing(e)) throw e;
    return await refuse(`Meta refused to turn it on: ${launches.objection(e).message}`);
  }
  await db.ma_launches.where({ id: launch.id }).update({ status: "live", turned_on_at: iso(now), turn_on_at: null, publish_result: "Turned on: it runs at Meta" });
  await alerts.resolve(db, "launch_failed", `launch ${launch.id}`, now);
  return { done: true };
}

//
// Ads Meta refuses (MA7.6)
//

/**
 * Meta's review of a launch's ads, from the mirror: each refused ad's reason on its row and in the
 * launch's `refused`, with an alert that ends when the ad is no longer refused.
 */
async function watchReview(db, launch, now) {
  const ads = (await db.ma_launch_ads.where({ launch: launch.id }).orderBy("id").limit(ROWS).rows()).filter((a) => a.meta_id);
  const refused = [];
  for (const ad of ads) {
    const mirror = await db.ma_ads.where({ meta_id: String(ad.meta_id) }).first();
    if (!mirror) continue;
    const why = mirror.refused_because || (mirror.effective_status === "DISAPPROVED" ? "Meta refused it without saying why" : null);
    const change = {};
    if ((ad.review_status || null) !== (mirror.effective_status || null)) change.review_status = mirror.effective_status || null;
    if ((ad.refused_because || null) !== why) change.refused_because = why;
    if (Object.keys(change).length) await db.ma_launch_ads.where({ id: ad.id }).update(change);
    if (why) refused.push(`${ad.name}: ${why}`);
    await alerts.keep(db, why ? `Meta refused the ad ${ad.name} of the launch ${launch.name}: ${why}` : null, {
      kind: "ad_refused",
      object: String(ad.meta_id),
      client: launch.client,
      account: launch.account,
      details: { launch: launch.id, ad: ad.id },
    }, now);
  }
  const summary = refused.length ? refused.join("; ") : null;
  if ((launch.refused || null) !== summary) await db.ma_launches.where({ id: launch.id }).update({ refused: summary });
}

module.exports = { ADMIN_ROLE, adminOf, keys, made, findByName, approve, approveAs, toPublish, publishLaunch, adParams, requestTurnOn, turnOn, watchReview };
