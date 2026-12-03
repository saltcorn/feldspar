// **How long A/B test rows are kept** (TODO-web-analytics WA9.7): the module's setting `test_days`
// and the service that obeys it. Off unless set, because a site built before it existed keeps its
// rows for ever.
//
// An exposure goes with the conversions it led to. Left behind, they would count for a variant with
// nobody in it, and would stop the visitor's next conversion being counted. Conversions that belong
// to no exposure go by their own age.

"use strict";

/** Rows per call. */
const BATCH = 500;

/** Batches per table per sweep; the next hour carries on. */
const MAX_BATCHES = 100;

const INTERVAL_MS = 3600 * 1000;
const DAY_MS = 86400 * 1000;

/** The shortest limit, in days: a test needs time to run. */
const MIN_DAYS = 30;

const RETENTION_FIELDS = [
  {
    name: "test_days",
    label: "Delete A/B test data after (days)",
    type: "Integer",
    default: 0,
    attributes: { min: 0, max: 3650 },
    sublabel:
      "0 keeps it for ever. Otherwise at least 30. After this many days a visitor's variant and goals are " +
      "deleted: they leave the results, and a visitor who comes back is new to the test and may see another variant",
  },
];

/** The time limit in days, or 0 for none. */
function daysOf(configuration) {
  const n = Number((configuration || {}).test_days);
  if (!Number.isInteger(n) || n <= 0) return 0;
  return Math.min(Math.max(n, MIN_DAYS), 3650);
}

/** One sweep at `now` (ms): how many rows of each table it deleted. */
async function sweep(db, configuration, now = Date.now()) {
  const out = { astro_exposures: 0, astro_conversions: 0 };
  const limit = daysOf(configuration);
  if (!limit) return out;
  const old = { created_at: { lt: new Date(now - limit * DAY_MS).toISOString() } };
  for (let i = 0; i < MAX_BATCHES; i++) {
    const rows = await db.astro_exposures.where(old).orderBy("id").limit(BATCH).rows();
    const tests = new Map();
    for (const row of rows) {
      const key = JSON.stringify([row.site, row.experiment]);
      if (!tests.has(key)) tests.set(key, { site: row.site, experiment: row.experiment, visitors: [], ids: [] });
      tests.get(key).visitors.push(row.visitor);
      tests.get(key).ids.push(row.id);
    }
    for (const { site, experiment, visitors, ids } of tests.values()) {
      out.astro_conversions += await deleteAll(db.astro_conversions, { site, experiment, visitor: { in: visitors } });
      out.astro_exposures += (await db.astro_exposures.where({ id: { in: ids } }).delete()).deleted || 0;
    }
    if (rows.length < BATCH) break;
  }
  out.astro_conversions += await deleteAll(db.astro_conversions, old);
  return out;
}

/** Delete the rows matching `where`, in batches: how many. */
async function deleteAll(table, where) {
  let total = 0;
  for (let i = 0; i < MAX_BATCHES; i++) {
    const { deleted } = await table.where(where).orderBy("id").limit(BATCH).delete();
    total += deleted || 0;
    if (!deleted || deleted < BATCH) break;
  }
  return total;
}

/** The service: a sweep now and every hour. Nothing at all when there is no limit; a saved setting
 * starts it again. */
async function start(ctx) {
  if (!daysOf(ctx.configuration)) return async () => {};
  let timer = null;
  let stopped = false;
  const run = async () => {
    timer = null;
    try {
      const deleted = await sweep(ctx.db, ctx.configuration);
      if (deleted.astro_exposures || deleted.astro_conversions) ctx.log(`astro: deleted ${JSON.stringify(deleted)}`);
    } catch (e) {
      ctx.log.error(`astro: deleting old A/B test rows: ${(e && e.stack) || e}`);
    }
    if (!stopped) timer = setTimeout(run, INTERVAL_MS);
  };
  await run();
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { RETENTION_FIELDS, daysOf, sweep, start };
