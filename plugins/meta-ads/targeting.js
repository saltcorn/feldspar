// **Help with targeting** (TODO-meta-ads MA6.3): Meta's interests and locations searched by name,
// for a launch's ad set, and Meta's estimate of how many people an ad set could reach.
//
// A search is a row of `ma_targeting_searches` (kind `interest` or `location`, what to look for,
// and optionally the ad account whose connection asks), answered by the service `launches` within
// seconds: each result is written ready to go into an ad set, an interest as `{ id, name }` for
// `interests`, a location with the part of Meta's `geo_locations` that names it (`geo`) for
// `locations`. The agency's screens (MA11) will ask the same functions directly.
//
// The estimate is made when a launch is checked with Meta (`launches.js`): `delivery_estimate`
// takes the ad set's targeting and goal as Meta would in the ad set, so it refuses what the ad set
// would be refused for, and is how an ad set is checked before its campaign exists.

"use strict";

const graph = require("./graph.js");

const iso = (ms) => new Date(ms).toISOString();
const said = (e) => (e && e.message) || String(e);

/** The most results a search keeps. */
const RESULTS = 25;
/** The kinds of location a search finds. */
const LOCATION_TYPES = ["country", "region", "city", "zip"];
const ROWS = 1000;

/** Meta's interests named like `q`: `{ id, name, audience_low, audience_high, path, topic }`. */
async function searchInterests(q, cfg) {
  const json = await graph.graphFetch("/search", { query: { type: "adinterest", q, limit: RESULTS } }, cfg);
  return (json?.data || []).map((i) => ({
    id: String(i.id),
    name: i.name,
    audience_low: i.audience_size_lower_bound ?? null,
    audience_high: i.audience_size_upper_bound ?? null,
    path: Array.isArray(i.path) ? i.path : [],
    topic: i.topic ?? null,
  }));
}

/** The part of `geo_locations` that names a location Meta found. */
function geoOf(l) {
  if (l.type === "country") return { countries: [l.country_code || l.key] };
  const key = { key: String(l.key) };
  if (l.type === "region") return { regions: [key] };
  if (l.type === "city") return { cities: [key] };
  if (l.type === "zip") return { zips: [key] };
  return { [`${l.type}s`]: [key] };
}

/** Meta's locations named like `q`: `{ key, name, type, country_code, country_name, region, geo }`. */
async function searchLocations(q, cfg) {
  const json = await graph.graphFetch(
    "/search",
    // A JSON list: Meta does not take this one comma separated.
    { query: { type: "adgeolocation", q, location_types: JSON.stringify(LOCATION_TYPES), limit: RESULTS } },
    cfg,
  );
  return (json?.data || []).map((l) => ({
    key: String(l.key),
    name: l.name,
    type: l.type,
    country_code: l.country_code ?? null,
    country_name: l.country_name ?? null,
    region: l.region ?? null,
    geo: geoOf(l),
  }));
}

/**
 * How many people an ad set could reach, as Meta estimates it for its targeting and goal (and the
 * dataset event it optimises for): `{ low, high, ready }`. Meta refuses a targeting it would refuse
 * in the ad set, with its reason.
 */
async function estimate(accountMetaId, { targeting, optimization_goal, promoted_object }, cfg) {
  const json = await graph.graphFetch(
    `/${graph.actId(accountMetaId)}/delivery_estimate`,
    { query: { targeting_spec: targeting, optimization_goal, ...(promoted_object ? { promoted_object } : {}) } },
    cfg,
  );
  const e = json?.data?.[0] || {};
  const low = e.estimate_mau_lower_bound ?? e.estimate_mau ?? null;
  const high = e.estimate_mau_upper_bound ?? e.estimate_mau ?? null;
  return { low: low === null ? null : Number(low), high: high === null ? null : Number(high), ready: e.estimate_ready !== false };
}

/** A failure that passes: the search is tried again later. */
const passing = (e) => !!(e?.rate || e?.rate_limited || e?.transient || e?.unanswered);

/**
 * Answer the searches that are wanted. `reach` gives a connection for an ad account (`cfg`), and
 * any enabled one (`any`) for a search that names none. One Meta asks to wait for is tried again a
 * minute later.
 */
async function searchSome(db, context, reach, now) {
  const rows = await db.ma_targeting_searches.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows();
  for (const row of rows) {
    if (context.stopped()) return;
    const key = `search:${row.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const fail = async (problem) => await db.ma_targeting_searches.where({ id: row.id }).update({ status: "failed", problem, searched_at: iso(now) });
    if (!["interest", "location"].includes(row.kind)) {
      await fail("The kind is interest or location");
      continue;
    }
    const q = String(row.q || "").trim();
    if (!q) {
      await fail("Say what to look for");
      continue;
    }
    const account = row.account !== null && row.account !== undefined ? await db.ma_accounts.where({ id: row.account }).first() : null;
    const cfg = account ? reach.cfg(account) : reach.any();
    if (!cfg) {
      await fail(account ? "No enabled connection reaches the ad account" : "There is no enabled connection to search with");
      continue;
    }
    try {
      const results = row.kind === "interest" ? await searchInterests(q, cfg) : await searchLocations(q, cfg);
      await db.ma_targeting_searches.where({ id: row.id }).update({ status: "done", results, problem: results.length ? null : "Meta has nothing by that name", searched_at: iso(now) });
      context.waits.delete(key);
    } catch (e) {
      if (passing(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + 60 * 1000));
        await db.ma_targeting_searches.where({ id: row.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else await fail(said(e));
    }
  }
}

module.exports = { RESULTS, LOCATION_TYPES, searchInterests, searchLocations, geoOf, estimate, searchSome };
