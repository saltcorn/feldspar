// **The mirror** (TODO-meta-ads MA3): the campaigns, ad sets, ads and creatives of every ad account
// with a client, kept in `ma_campaigns`, `ma_adsets`, `ma_ads` and `ma_creatives` by the service
// `sync`, so that reports, rules and the portal read tables rather than Meta, and so that what Meta
// no longer has is still there.
//
// Per account, the service reads:
//
// - **changes**, every quarter of an hour: the campaigns, ad sets and ads whose `updated_time` is
//   after the last read (less a few minutes, for the clocks), in every status, archived and deleted
//   included. A campaign or ad set whose effective status changed has its children read again,
//   since a parent paused changes their effective status without changing them. Ads in review
//   (pending review, in process, with issues) are read again by id, so a refusal is seen;
// - **everything**, once a day (and first): every campaign, ad set and ad. What the mirror has
//   that this read did not list is marked gone (`at_meta` off), never deleted.
//
// A creative is read when an ad first names it. Meta does not change a creative once it is made (a
// changed ad gets a new one), so it is read once. Its pictures and films are found as v1 found them
// (`creatives.js`, MA1.6), and kept one row each in `ma_creative_media`, named by image hash or
// video id, and linked to the media library's file (MA5) when the account has it.
//
// **A large account does not starve the others.** A read is done in turns of at most
// `PAGES_PER_TURN` pages; after a turn the account waits for every other due account to have had
// one. A read that stops part way — Meta's rate limit (`RateLimited`, MA1.3), Meta unreachable, the
// service stopped — keeps what it wrote, and the next turn goes on from the page it stopped at
// (while the service runs; after a restart, from the start). Writing a page twice changes nothing.
//
// After each pass of the mirror, the same service reads the performance history of the accounts it
// has mirrored (`insights.js`, MA4), and then puts spend beside the Marketing module's results, by
// day, week and month, and follows the ads' landing pages (`daily.js`, MA8).

"use strict";

const graph = require("./graph.js");
const creatives = require("./creatives.js");
const { settingsOf } = require("./settings.js");
const { stable, byMetaId } = require("./common.js");
const { libraryMedia } = require("./media.js");

const MINUTE_MS = 60 * 1000;
const DAY_MS = 24 * 60 * MINUTE_MS;
const iso = (ms) => new Date(ms).toISOString();

/** How often each account's changes are read, and how often all of it. */
const CHANGES_MS = 15 * MINUTE_MS;
const FULL_MS = DAY_MS;
/** Meta's clock and ours may differ: changes are read from a little before the last read. */
const SKEW_MS = 5 * MINUTE_MS;

/** How often the service looks for an account that is due, and how soon it goes on with one
 * whose read is not finished. */
const INTERVAL_MS = MINUTE_MS;
const SOON_MS = 2000;

/** How long an account whose read failed (other than for the rate limit) is left alone. */
const RETRY_MS = 15 * MINUTE_MS;

/** One turn of one account: at most this many pages of `PAGE` objects. */
const PAGES_PER_TURN = 20;
const PAGE = 100;
const ROWS = 1000;

// Every status, so that archived and deleted objects are read too (Meta's edges leave them out
// unless asked).
const STATUSES = {
  campaign: ["ACTIVE", "PAUSED", "DELETED", "ARCHIVED", "IN_PROCESS", "WITH_ISSUES"],
  adset: ["ACTIVE", "PAUSED", "DELETED", "CAMPAIGN_PAUSED", "ARCHIVED", "IN_PROCESS", "WITH_ISSUES"],
  ad: [
    "ACTIVE",
    "PAUSED",
    "DELETED",
    "PENDING_REVIEW",
    "DISAPPROVED",
    "PREAPPROVED",
    "PENDING_BILLING_INFO",
    "CAMPAIGN_PAUSED",
    "ARCHIVED",
    "ADSET_PAUSED",
    "IN_PROCESS",
    "WITH_ISSUES",
  ],
};

/** An ad in one of these is read again by id at every changes read, until Meta has decided. */
const UNSETTLED = ["PENDING_REVIEW", "IN_PROCESS", "WITH_ISSUES", "PENDING_BILLING_INFO"];

const FIELDS = {
  campaign: [
    "id", "account_id", "name", "status", "effective_status", "configured_status", "objective", "buying_type",
    "bid_strategy", "daily_budget", "lifetime_budget", "budget_remaining", "spend_cap", "special_ad_categories",
    "issues_info", "start_time", "stop_time", "created_time", "updated_time",
  ],
  adset: [
    "id", "account_id", "campaign_id", "name", "status", "effective_status", "configured_status", "optimization_goal",
    "billing_event", "bid_strategy", "bid_amount", "daily_budget", "lifetime_budget", "budget_remaining", "promoted_object",
    "destination_type", "learning_stage_info", "targeting", "issues_info", "start_time", "end_time", "created_time", "updated_time",
  ],
  ad: [
    "id", "account_id", "campaign_id", "adset_id", "name", "status", "effective_status", "configured_status", "creative{id}",
    "ad_review_feedback", "issues_info", "preview_shareable_link", "created_time", "updated_time",
  ],
  creative: [
    "id", "account_id", "name", "status", "object_type", "title", "body", "image_url", "image_hash", "video_id", "thumbnail_url",
    "link_url", "url_tags", "call_to_action_type", "effective_object_story_id", "object_story_spec", "asset_feed_spec",
    "instagram_user_id",
  ],
};

const KINDS = ["campaign", "adset", "ad"];
const TABLE = { campaign: "ma_campaigns", adset: "ma_adsets", ad: "ma_ads", creative: "ma_creatives" };
const EDGE = { campaign: "campaigns", adset: "adsets", ad: "ads" };

const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));
/** Money in the minor unit. Meta writes "0" for a budget that is not set. */
const cents = (v) => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) && n !== 0 ? n : null;
};
const at = (t) => {
  const ms = t ? Date.parse(t) : NaN;
  return Number.isFinite(ms) ? iso(ms) : null;
};

/** Meta says the token itself is no good; the health service deals with it. */
const tokenRefused = (e) => +e?.code === 190 || +e?.code === 102;
/** A failure that passes: tried again later, going on from where it stopped. */
const passing = (e) => !!(e?.rate || e?.rate_limited || e?.transient || e?.unanswered);

//
// Meta's objects as columns (MA3.1, MA3.3)
//

/**
 * Why Meta's review refused an ad, from `ad_review_feedback`: its `global` reasons (title →
 * explanation) and those for some placements only. Null when nothing was refused.
 */
function refusal(ad) {
  const feedback = ad?.ad_review_feedback;
  const reasons = [];
  const add = (map, where) => {
    for (const [title, text] of Object.entries(map || {})) {
      const said = typeof text === "string" && text && text !== title ? `${title}: ${text}` : title;
      reasons.push(where ? `${said} (on ${where})` : said);
    }
  };
  if (feedback && typeof feedback === "object") {
    add(feedback.global);
    for (const [placement, map] of Object.entries(feedback.placement_specific || {})) add(map, placement.replace(/_/g, " "));
  }
  if (reasons.length) return reasons.join("; ");
  return ad?.effective_status === "DISAPPROVED" ? "Meta refused it without saying why" : null;
}

/** What Meta says is in the way of delivery (`issues_info`), in words. */
const issues = (o) =>
  (Array.isArray(o?.issues_info) ? o.issues_info : [])
    .map((i) => str(i?.error_summary) || str(i?.error_message))
    .filter(Boolean)
    .join("; ") || null;

const common = (o) => ({ name: str(o.name), status: str(o.status), effective_status: str(o.effective_status) });
const times = (o) => ({ created_time: at(o.created_time), updated_time: at(o.updated_time) });

const COLUMNS = {
  campaign: (o, acct) => ({
    ...common(o),
    objective: str(o.objective),
    buying_type: str(o.buying_type),
    bid_strategy: str(o.bid_strategy),
    daily_budget: cents(o.daily_budget),
    lifetime_budget: cents(o.lifetime_budget),
    spend_cap: cents(o.spend_cap),
    currency: acct.currency,
    special_ad_categories: Array.isArray(o.special_ad_categories) ? o.special_ad_categories : null,
    start_time: at(o.start_time),
    stop_time: at(o.stop_time),
    ...times(o),
  }),
  adset: (o, acct) => ({
    ...common(o),
    campaign_meta_id: str(o.campaign_id),
    optimization_goal: str(o.optimization_goal),
    billing_event: str(o.billing_event),
    bid_strategy: str(o.bid_strategy),
    bid_amount: cents(o.bid_amount),
    daily_budget: cents(o.daily_budget),
    lifetime_budget: cents(o.lifetime_budget),
    currency: acct.currency,
    dataset_id: str(o.promoted_object?.pixel_id),
    conversion_event: str(o.promoted_object?.custom_event_type),
    destination_type: str(o.destination_type),
    learning_stage: str(o.learning_stage_info?.status),
    start_time: at(o.start_time),
    end_time: at(o.end_time),
    ...times(o),
  }),
  ad: (o) => ({
    ...common(o),
    campaign_meta_id: str(o.campaign_id),
    adset_meta_id: str(o.adset_id),
    creative_meta_id: str(o.creative?.id),
    refused_because: refusal(o),
    review_feedback: o.ad_review_feedback && typeof o.ad_review_feedback === "object" ? o.ad_review_feedback : null,
    issues: issues(o),
    preview_link: str(o.preview_shareable_link),
    ...times(o),
  }),
};

/**
 * A creative as its row and its media rows (MA3.4): its text, link and what it shows, found as v1
 * found them. A creative that carries no media of its own boosts a page post, whose media is read
 * (with a token for the page when the connection can get one); what could not be read is said in
 * `media_error`.
 */
async function creativeOf(c, cfg) {
  const spec = c.object_story_spec || {};
  const feed = c.asset_feed_spec || {};
  let media = creatives.creativeMedia(c);
  let error = null;
  let album = false;
  if (!media.length && c.effective_object_story_id) {
    const post = await creatives.postMedia(c, cfg);
    media = post.media;
    album = !!post.album;
    error = post.error || null;
  }
  const children = spec.link_data?.child_attachments || spec.template_data?.child_attachments || [];
  const headlines = creatives.creativeHeadlines(c);
  const bodies = creatives.creativeBodies(c);
  const row = {
    name: str(c.name),
    status: str(c.status),
    object_type: str(c.object_type),
    media_kind: creatives.mediaType(media),
    carousel: children.length > 1 || album,
    headline: headlines[0] ?? null,
    body: bodies[0] ?? null,
    headlines,
    bodies,
    link_url: str(c.link_url || spec.link_data?.link || spec.video_data?.call_to_action?.value?.link || spec.template_data?.link || feed.link_urls?.[0]?.website_url),
    url_tags: str(c.url_tags),
    call_to_action: str(c.call_to_action_type || spec.link_data?.call_to_action?.type || spec.video_data?.call_to_action?.type || feed.call_to_action_types?.[0]),
    page_id: str(spec.page_id),
    instagram_id: str(spec.instagram_user_id || c.instagram_user_id),
    story_id: str(c.effective_object_story_id),
    thumbnail_url: str(c.thumbnail_url),
    media_error: error || (media.length ? null : "Meta gave no picture or film for it"),
  };
  const items = media.map((m, position) => ({
    position,
    kind: m.kind,
    image_hash: str(m.image_hash),
    video_id: str(m.video_id),
    url: str(m.url),
    thumbnail_url: str(m.thumbnail_url),
    placements: m.placements || null,
    in_feed: typeof m.feed === "boolean" ? m.feed : null,
  }));
  return { row, items };
}

//
// Writing what was read
//

/** Read and write the creatives the ads name that the mirror does not have yet. */
async function addCreatives(db, cfg, acct, ids, read_at) {
  const have = await byMetaId(db, TABLE.creative, ids);
  const wanted = [...new Set(ids.filter((id) => id && !have.has(id)))];
  if (!wanted.length) return have;
  const answers = await graph.getObjects(wanted, { fields: FIELDS.creative.join(",") }, cfg, { account: acct.meta_id });
  for (const id of wanted) {
    const answer = answers[id];
    if (!answer.ok) {
      if (tokenRefused(answer.error) || passing(answer.error)) throw answer.error;
      // Not there, or not readable: the ad keeps the creative's id, and it is asked for again
      // when the ad is next read.
      continue;
    }
    const { row, items } = await creativeOf(answer.body, cfg);
    const saved = await db.ma_creatives.insert({ meta_id: id, account: acct.id, ...row, data: answer.body, at_meta: true, read_at });
    // Linked to the media library's file when the account has it (MA5.1).
    for (const item of items) await db.ma_creative_media.insert({ creative: saved.id, account: acct.id, ...item, media: await libraryMedia(db, acct.id, item) });
    have.set(id, saved);
  }
  return have;
}

/**
 * Write one page of objects of `kind` read from Meta: new ones inserted, changed ones updated,
 * the rest only stamped as read. A parent the mirror does not have yet is left empty and filled in
 * when it is written. In a changes read, a campaign or ad set whose effective status changed has
 * its children queued to be read again.
 */
async function writePage(db, cfg, acct, kind, objects, job, now) {
  const read_at = iso(now);
  const table = TABLE[kind];
  const rows = objects.filter((o) => o && o.id);
  if (!rows.length) return { new: 0, changed: 0 };
  const have = await byMetaId(db, table, rows.map((o) => o.id));
  const campaigns = kind !== "campaign" ? await byMetaId(db, TABLE.campaign, rows.map((o) => o.campaign_id)) : null;
  const adsets = kind === "ad" ? await byMetaId(db, TABLE.adset, rows.map((o) => o.adset_id)) : null;
  const made = kind === "ad" ? await addCreatives(db, cfg, acct, rows.map((o) => str(o.creative?.id)), read_at) : null;

  const counts = { new: 0, changed: 0 };
  const unchanged = [];
  for (const o of rows) {
    const id = String(o.id);
    const row = have.get(id);
    const columns = COLUMNS[kind](o, acct);
    if (campaigns) columns.campaign = campaigns.get(String(o.campaign_id))?.id ?? null;
    if (adsets) columns.adset = adsets.get(String(o.adset_id))?.id ?? null;
    if (made) columns.creative = made.get(String(o.creative?.id))?.id ?? null;
    const links = ["campaign", "adset", "creative"].filter((k) => k in columns);
    const same = row && row.at_meta && row.account === acct.id && stable(row.data) === stable(o) && links.every((k) => row[k] === columns[k]);
    if (same) {
      unchanged.push(row.id);
      continue;
    }
    const values = { ...columns, account: acct.id, data: o, at_meta: true, read_at, gone_at: null };
    if (row) {
      await db[table].where({ id: row.id }).update(values);
      counts.changed += 1;
      if (!job.full && kind !== "ad" && row.effective_status !== columns.effective_status) {
        queue(job, { kind: "adset", parent: id, edge: kind === "campaign" ? `/${id}/adsets` : null });
        queue(job, { kind: "ad", parent: id, edge: `/${id}/ads` });
      }
    } else {
      const saved = await db[table].insert({ meta_id: id, ...values });
      counts.new += 1;
      // Children written before their parent (made at Meta between the reads) get it now, and so
      // does the history (MA4) of what was read before the mirror had it.
      if (kind === "campaign") {
        await db.ma_adsets.where({ campaign_meta_id: id, campaign: null }).update({ campaign: saved.id });
        await db.ma_ads.where({ campaign_meta_id: id, campaign: null }).update({ campaign: saved.id });
      } else if (kind === "adset") {
        await db.ma_ads.where({ adset_meta_id: id, adset: null }).update({ adset: saved.id });
      }
      for (const history of ["ma_insights", "ma_insights_breakdowns"]) {
        await db[history].where({ [`${kind}_meta_id`]: id, [kind]: null }).update({ [kind]: saved.id });
      }
    }
  }
  if (unchanged.length) await db[table].where({ id: { in: unchanged } }).update({ read_at });
  job.counts.new += counts.new;
  job.counts.changed += counts.changed;
  job.counts.read += rows.length;
  return counts;
}

//
// A read of one account, in turns
//

const listQuery = (kind, since) => {
  const query = { fields: FIELDS[kind].join(","), limit: PAGE, effective_status: JSON.stringify(STATUSES[kind]) };
  if (since !== null) query.filtering = [{ field: "updated_time", operator: "GREATER_THAN", value: Math.floor(since / 1000) }];
  return query;
};

/** Add a read of a parent's children to a changes read, once. */
function queue(job, { kind, edge }) {
  if (!edge || job.queued.has(edge)) return;
  job.queued.add(edge);
  job.reads.push({ kind, path: edge, query: listQuery(kind, null) });
}

/**
 * A new read of one account: `full` lists everything, otherwise what changed since the account was
 * last mirrored, and the ads Meta has not finished reviewing.
 */
async function newJob(db, acct, full, now) {
  const since = full ? null : Date.parse(acct.mirrored_at) - SKEW_MS;
  const reads = KINDS.map((kind) => ({ kind, path: `/act_${acct.meta_id}/${EDGE[kind]}`, query: listQuery(kind, since) }));
  if (!full) {
    const unsettled = await db.ma_ads.where({ account: acct.id, at_meta: true, effective_status: { in: UNSETTLED } }).limit(ROWS).rows();
    const ids = unsettled.map((r) => r.meta_id);
    for (let i = 0; i < ids.length; i += graph.BATCH_MAX) reads.push({ kind: "ad", ids: ids.slice(i, i + graph.BATCH_MAX) });
  }
  return { full, started: now, reads, queued: new Set(), counts: { read: 0, new: 0, changed: 0, gone: 0 } };
}

/**
 * One turn of a read: at most `PAGES_PER_TURN` pages. Answers whether the read is finished. A
 * failure is thrown with the read left where it was, so the next turn reads the same page again.
 */
async function turn(db, cfg, acct, job, now, limit = PAGES_PER_TURN) {
  const account = acct.meta_id;
  for (let pages = 0; job.reads.length && pages < limit; pages++) {
    const read = job.reads[0];
    if (read.ids) {
      const answers = await graph.batch(read.ids.map((id) => ({ path: `/${id}`, query: { fields: FIELDS[read.kind].join(",") } })), cfg, { account });
      const found = [];
      for (const answer of answers) {
        if (answer.ok) found.push(answer.body);
        else if (tokenRefused(answer.error) || passing(answer.error)) throw answer.error;
        // Gone from Meta: the next whole read marks it so.
      }
      await writePage(db, cfg, acct, read.kind, found, job, now);
      job.reads.shift();
      continue;
    }
    const json = read.next ? await graph.graphFetch(read.next, { account }, cfg) : await graph.graphFetch(read.path, { query: read.query, account }, cfg);
    await writePage(db, cfg, acct, read.kind, Array.isArray(json?.data) ? json.data : [], job, now);
    if (json?.paging?.next) read.next = json.paging.next;
    else job.reads.shift();
  }
  return job.reads.length === 0;
}

/** After a whole read: what the mirror has of the account that the read did not list is gone. */
async function markGone(db, acct, job, now) {
  const started = iso(job.started);
  let gone = 0;
  for (const table of [TABLE.campaign, TABLE.adset, TABLE.ad]) {
    for (;;) {
      const rows = await db[table].where({ account: acct.id, at_meta: true, read_at: { lt: started } }).limit(ROWS).rows();
      if (!rows.length) break;
      await db[table].where({ id: { in: rows.map((r) => r.id) } }).update({ at_meta: false, gone_at: iso(now) });
      gone += rows.length;
      if (rows.length < ROWS) break;
    }
  }
  return gone;
}

/** What is due for an account now: "full", "changes", or null. */
function due(acct, now) {
  if (!acct.mirrored_at || !acct.mirror_full_at) return "full";
  if (now - Date.parse(acct.mirror_full_at) >= FULL_MS) return "full";
  if (now - Date.parse(acct.mirrored_at) >= CHANGES_MS) return "changes";
  return null;
}

//
// The service
//

/**
 * One pass: each account that is due, or whose read is not finished, gets one turn, those in the
 * middle of a read first and then the longest waiting. Answers `{ more }`: whether a read is left
 * unfinished, so the next pass should come soon. `context` keeps, between passes, each account's
 * read (`jobs`) and how long it is left alone (`waits`); `pages_per_turn` is for tests.
 */
async function sweep(db, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  const stopped = context.stopped || (() => false);
  const conns = new Map();
  for (const c of await db.ma_connections.where({ enabled: true }).limit(ROWS).rows()) if (c.token) conns.set(c.id, c);
  // An account is mirrored once an admin has given it a client, while its connection reaches it.
  const accounts = (await db.ma_accounts.where({ reachable: true }).limit(ROWS).rows()).filter((a) => a.client !== null && conns.has(a.connection));
  const waiting = (a) => (a.mirrored_at ? Date.parse(a.mirrored_at) : 0);
  accounts.sort((a, b) => (context.jobs.has(b.id) ? 1 : 0) - (context.jobs.has(a.id) ? 1 : 0) || waiting(a) - waiting(b));

  let more = false;
  for (const acct of accounts) {
    if (stopped()) return { more: true };
    if ((context.waits.get(acct.id) || 0) > now) continue;
    let job = context.jobs.get(acct.id);
    if (!job) {
      const what = due(acct, now);
      if (!what) continue;
      job = await newJob(db, acct, what === "full", now);
      context.jobs.set(acct.id, job);
    }
    const cfg = graph.connection(settings, conns.get(acct.connection).token, context.extra);
    const name = acct.name || `act_${acct.meta_id}`;
    try {
      if (!(await turn(db, cfg, acct, job, now, context.pages_per_turn))) {
        more = true;
        continue;
      }
      if (job.full) job.counts.gone = await markGone(db, acct, job, now);
      const done = { mirrored_at: iso(job.started), mirror_problem: null };
      if (job.full) done.mirror_full_at = iso(job.started);
      await db.ma_accounts.where({ id: acct.id }).update(done);
      context.jobs.delete(acct.id);
      context.waits.delete(acct.id);
      const c = job.counts;
      if (job.full || c.new || c.changed) context.log(`meta-ads: ${name}: ${job.full ? "whole read" : "changes"}: ${c.read} read, ${c.new} new, ${c.changed} changed, ${c.gone} gone`);
    } catch (e) {
      let problem;
      if (passing(e)) {
        // Meta asked to wait, or did not answer: the read goes on from here later.
        context.waits.set(acct.id, Math.max(Number(e.retry_at) || 0, e.rate_limited ? 0 : now + RETRY_MS));
        problem = `waiting to go on: ${e.message}`;
      } else {
        // Meta refused (the token, a permission) or something else went wrong: started again later.
        context.jobs.delete(acct.id);
        context.waits.set(acct.id, now + RETRY_MS);
        problem = `could not read its campaigns and ads: ${(e && e.message) || e}`;
        if (!(e instanceof graph.MetaError)) context.log.error(`meta-ads: ${name}: ${problem}`);
      }
      if (problem !== acct.mirror_problem) await db.ma_accounts.where({ id: acct.id }).update({ mirror_problem: problem });
    }
  }
  return { more };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `now`). */
async function start(ctx, extra) {
  // Not at the top: the history reads the mirror's statuses from this file.
  const insights = require("./insights.js");
  const daily = require("./daily.js");
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = { configuration: ctx.configuration, log: ctx.log, extra: extra || {}, jobs: new Map(), waits: new Map(), stopped: () => stopped };
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    let more = false;
    try {
      more = (await sweep(ctx.db, context)).more;
    } catch (e) {
      ctx.log.error(`meta-ads: ${(e && e.message) || e}`);
    }
    // The performance history (MA4), of the accounts the mirror has read.
    try {
      if (!stopped) more = (await insights.sweep(ctx.db, context)).more || more;
    } catch (e) {
      ctx.log.error(`meta-ads: results: ${(e && e.message) || e}`);
    }
    // Spend beside Visits' results, by day, week and month, and the ads' landing pages (MA8).
    try {
      if (!stopped) more = (await daily.sweep(ctx.db, context, context.extra.now ? context.extra.now() : Date.now())).more || more;
    } catch (e) {
      ctx.log.error(`meta-ads: results next to spend: ${(e && e.message) || e}`);
    }
    running = false;
    schedule(more || again ? SOON_MS : INTERVAL_MS);
  }
  // An account given a client (or a connection) is read at once, not at the next pass.
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("ma_accounts", (change) => {
      if (change.own || change.op === "delete") return;
      if (running) again = true;
      else schedule(SOON_MS);
    });
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { FIELDS, STATUSES, UNSETTLED, PAGES_PER_TURN, CHANGES_MS, FULL_MS, refusal, creativeOf, writePage, due, sweep, start };
