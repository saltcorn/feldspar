// **Targeting searches and brand safety** (TODO-google-ads GA9.2, GA9.3), for the service `launches`.
//
// - **Searches** (`ga_targeting_searches`): a person (or, later, the builder) adds a row with words,
//   and the service answers with what a Display launch can target. Google's audience segments
//   (`user_interest`, affinity and in-market) and topics (`topic_constant`) are the same for every
//   account and change seldom: each is read whole, once a day at most (one operation), and searched
//   in the module. Placements have no search at Google: the answer is the sites the account's ads
//   showed on in the last 30 days (`group_placement_view`), and the words themselves when they are a
//   site's address.
// - **Brand safety** (`ga_brand_safety`): Apply adds what each of the client's accounts lacks of its
//   settings as the account's own exclusions (`customer_negative_criterion`), checked with Google
//   (`validateOnly`) first and then sent through the change log. An exclusion only narrows where ads
//   show, and nothing is ever removed. What was made is written into the mirror's
//   `ga_account_exclusions` at once, so the launches' warnings go without waiting for the next read.

"use strict";

const gads = require("./gads.js");
const gaql = require("./gaql.js");
const display = require("./display.js");

const ROWS = 1000;
const DAY_MS = 24 * 60 * 60 * 1000;
/** Results kept for one search. */
const RESULTS = 50;
/** The days of placements a placement search looks through. */
const PLACEMENT_DAYS = 30;
const iso = (ms) => new Date(ms).toISOString();
const said = (e) => (e && e.message) || String(e);
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered || e.nothing_done || e.waiting));
const SEARCH_KINDS = ["segment", "topic", "placement"];

/** A text's words, lower case, for matching. */
const wordsOf = (s) =>
  String(s || "")
    .toLowerCase()
    .normalize("NFKC")
    .split(/[^\p{L}\p{N}.]+/u)
    .filter(Boolean);
/** Whether every word of `query` is in a word of `text` ("bak" finds "Bakeries"). */
function matches(text, query) {
  const have = wordsOf(text);
  const want = wordsOf(query);
  return want.length > 0 && want.every((q) => have.some((w) => w.includes(q)));
}

//
// Searches (GA9.2)
//

/** Google's whole list of a kind (`segments`, `topics`), read through an account at most daily. */
async function catalogOf(context, kind, account, cfg, now) {
  const kept = context.catalogs.get(kind);
  if (kept && now - kept.at < DAY_MS) return kept.rows;
  const login = account.login_customer_id || null;
  let rows;
  if (kind === "segments") {
    const q = gaql.query({ select: gaql.fieldsOf("user_interest"), from: "user_interest", where: ["user_interest.taxonomy_type IN ('AFFINITY', 'IN_MARKET')"] });
    rows = (await gads.search(account.customer_id, q, cfg, { login })).map((r) => ({
      google_id: String(r.user_interest.user_interest_id),
      name: r.user_interest.name,
      kind: String(r.user_interest.taxonomy_type || "").toLowerCase(),
    }));
  } else {
    const q = gaql.query({ select: gaql.fieldsOf("topic_constant"), from: "topic_constant" });
    rows = (await gads.search(account.customer_id, q, cfg, { login }))
      .map((r) => ({ google_id: String(r.topic_constant.id), name: (r.topic_constant.path || []).filter(Boolean).join(" / ") }))
      .filter((t) => t.name);
  }
  context.catalogs.set(kind, { at: now, rows });
  return rows;
}

/** The sites an account's ads showed on in the last 30 days, with the words, most shown first. */
async function placementsOf(account, query, cfg, now) {
  const today = gaql.todayIn(account.time_zone || "UTC", now);
  const from = new Date(Date.parse(`${today}T00:00:00Z`) - (PLACEMENT_DAYS - 1) * DAY_MS).toISOString().slice(0, 10);
  const q = gaql.query({
    select: [...gaql.fieldsOf("group_placement_view"), "metrics.impressions"],
    from: "group_placement_view",
    where: ["metrics.impressions > 0"],
    between: { from, to: today },
  });
  const seen = new Map();
  for (const r of await gads.search(account.customer_id, q, cfg, { login: account.login_customer_id || null })) {
    const v = r.group_placement_view;
    const url = v.target_url || v.placement;
    if (!url || !matches(`${v.display_name || ""} ${url}`, query)) continue;
    const key = String(url).toLowerCase();
    const was = seen.get(key) || { url, name: v.display_name || url, type: v.placement_type || null, impressions: 0 };
    was.impressions += Number(r.metrics?.impressions) || 0;
    seen.set(key, was);
  }
  const out = [...seen.values()].sort((a, b) => b.impressions - a.impressions);
  const typed = display.siteOf(query);
  if (typed && !/^[a-z0-9-]+$/i.test(String(query).trim()) && !out.some((p) => display.siteOf(p.url) === typed)) out.unshift({ url: typed, name: typed, type: "WEBSITE", impressions: null, typed: true });
  return out;
}

/** Answer one search: `{ status, results, problem }` written on its row. */
async function answer(db, context, search, account, cfg, now) {
  const done = (values) => db.ga_targeting_searches.where({ id: search.id }).update({ answered_at: iso(now), ...values });
  if (!SEARCH_KINDS.includes(search.kind)) return await done({ status: "failed", problem: `A search is for a segment, a topic or a placement, not ${JSON.stringify(search.kind)}` });
  if (!String(search.query || "").trim()) return await done({ status: "failed", problem: "Give the words to look for" });
  if (!account || !cfg) return await done({ status: "failed", problem: "The module does not read this account: it needs a client, an enabled connection and to be open" });
  let results;
  if (search.kind === "placement") results = await placementsOf(account, search.query, cfg, now);
  else {
    const rows = await catalogOf(context, search.kind === "segment" ? "segments" : "topics", account, cfg, now);
    results = rows.filter((r) => matches(r.name, search.query)).sort((a, b) => a.name.length - b.name.length || a.name.localeCompare(b.name));
  }
  return await done({ status: "done", problem: null, results: results.slice(0, RESULTS) });
}

/** Every search not yet answered. Google's quota leaves a search waiting; other failures are written on it. */
async function answerSearches(db, context, reach, now) {
  for (const search of await db.ga_targeting_searches.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows()) {
    if (context.stopped()) return { more: true };
    const key = `search:${search.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const account = reach.accounts.get(search.account) || null;
    try {
      await answer(db, context, search, account, account ? reach.cfg(account) : null, now);
      context.waits.delete(key);
    } catch (e) {
      if (passing(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + 5 * 60 * 1000));
        await db.ga_targeting_searches.where({ id: search.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else await db.ga_targeting_searches.where({ id: search.id }).update({ status: "failed", answered_at: iso(now), problem: said(e) });
    }
  }
  return { more: false };
}

//
// Brand safety (GA9.3)
//

/** Write what Apply made into the mirror, so the launches see it before the next read. */
async function mirrorMade(db, account, missing, outcomes, now) {
  const made = [...missing.labels.map((l) => ({ type: "CONTENT_LABEL", content_label: l })), ...missing.sites.map((p) => ({ type: "PLACEMENT", placement: p }))];
  for (const [i, o] of outcomes.entries()) {
    if (!o.ok || !o.resource_name || !made[i]) continue;
    if (await db.ga_account_exclusions.where({ resource_name: o.resource_name }).first()) continue;
    await db.ga_account_exclusions.insert({
      account: account.id, customer_id: account.customer_id, resource_name: o.resource_name, google_id: String(o.resource_name).split("/").pop(),
      at_google: true, read_at: iso(now), ...made[i],
    });
  }
}

/**
 * Apply a client's brand safety settings to each of its accounts the module reads: what an account
 * lacks, checked with Google, then sent. Answers what happened, account by account.
 */
async function applySafety(db, reach, row, now) {
  const safety = display.safetyOf(row);
  if (safety.problems.length) return { result: `Not applied: ${safety.problems.join("; ")}`, problems: safety.problems };
  if (!safety.labels.length && !safety.sites.length) return { result: "Nothing to apply: the settings exclude nothing", problems: [] };
  const accounts = [...reach.accounts.values()].filter((a) => a.client === row.client);
  if (!accounts.length) return { result: "Not applied: the module reads none of the client's accounts", problems: [] };
  const said_ = [];
  for (const account of accounts) {
    const label = account.name || account.customer_id;
    const exclusions = await db.ga_account_exclusions.where({ account: account.id }).limit(ROWS).rows();
    const missing = display.missingAt(safety, exclusions);
    const ops = display.exclusionOperations(missing);
    if (!ops.length) {
      said_.push(`${label}: has them all`);
      continue;
    }
    const cfg = reach.cfg(account);
    const login = account.login_customer_id || null;
    try {
      await gads.mutate(account.customer_id, "googleAds", ops, cfg, { validate_only: true, login });
    } catch (e) {
      if (passing(e) || !(e instanceof gads.GoogleAdsError)) throw e;
      said_.push(`${label}: Google would not take them: ${said(e)}`);
      continue;
    }
    let out;
    try {
      out = await gads.mutate(account.customer_id, "googleAds", ops, cfg, {
        login, partial_failure: true, object: `customers/${account.customer_id}`, who: row.requested_by ? `user ${row.requested_by}` : null,
        after: { excluded_content: missing.labels, excluded_placements: missing.sites },
      });
    } catch (e) {
      said_.push(e instanceof gads.GoogleAdsError || e.nothing_done ? `${label}: Google refused them: ${said(e)}` : `${label}: no answer came, so they may have been added: look again after the next read (${said(e)})`);
      continue;
    }
    await mirrorMade(db, account, missing, out.operations, now);
    const ok = out.operations.filter((o) => o.ok).length;
    const refused = out.operations.filter((o) => !o.ok);
    said_.push(`${label}: added ${ok} of ${ops.length}${refused.length ? `; refused: ${refused.map((o) => o.error).join("; ")}` : ""}`);
  }
  return { result: said_.join(". "), problems: [] };
}

/** Every Apply asked for. Google's quota leaves it asked for; anything else is written on the row. */
async function applyAll(db, context, reach, now) {
  for (const row of await db.ga_brand_safety.where({ apply_requested: true }).limit(ROWS).rows()) {
    if (context.stopped()) return { more: true };
    const key = `safety:${row.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    try {
      const { result, problems } = await applySafety(db, reach, row, now);
      await db.ga_brand_safety.where({ id: row.id }).update({ apply_requested: false, applied_at: iso(now), apply_result: result, problems });
      context.waits.delete(key);
    } catch (e) {
      if (passing(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + 5 * 60 * 1000));
        await db.ga_brand_safety.where({ id: row.id }).update({ apply_result: `Waiting to go on: ${said(e)}` });
      } else await db.ga_brand_safety.where({ id: row.id }).update({ apply_requested: false, applied_at: iso(now), apply_result: `It failed: ${said(e)}` });
    }
  }
  return { more: false };
}

/** The problems of each client's settings, kept on its row whenever they change. */
async function checkSettings(db) {
  for (const row of await db.ga_brand_safety.where({}).limit(ROWS).rows()) {
    const { problems } = display.safetyOf(row);
    const had = typeof row.problems === "string" ? JSON.parse(row.problems) : row.problems ?? [];
    if (JSON.stringify(had) !== JSON.stringify(problems)) await db.ga_brand_safety.where({ id: row.id }).update({ problems });
  }
}

module.exports = { SEARCH_KINDS, RESULTS, matches, catalogOf, placementsOf, answer, answerSearches, applySafety, applyAll, checkSettings };
