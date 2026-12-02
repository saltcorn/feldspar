// The time limit of A/B test rows (TODO-web-analytics WA9.7).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { daysOf, sweep, start } = require("../retention.js");

const NOW = Date.parse("2026-12-02T12:00:00Z");
const ago = (days) => new Date(NOW - days * 86400000).toISOString();

function fakeDb(data) {
  const holds = (row, cond) =>
    Object.entries(cond).every(([k, want]) => {
      if (want && want.in) return want.in.includes(row[k]);
      if (want && want.lt) return row[k] !== null && row[k] < want.lt;
      return row[k] === want;
    });
  const query = (name, cond, cap = Infinity) => {
    const matching = () => data[name].filter((r) => holds(r, cond)).slice(0, cap);
    return {
      where: (c) => query(name, c),
      orderBy: () => query(name, cond, cap),
      limit: (n) => query(name, cond, n),
      rows: async () => matching(),
      delete: async () => {
        const gone = new Set(matching());
        data[name] = data[name].filter((r) => !gone.has(r));
        return { deleted: gone.size };
      },
    };
  };
  return { astro_exposures: query("astro_exposures", {}), astro_conversions: query("astro_conversions", {}) };
}

const rows = () => ({
  astro_exposures: [
    { id: 1, site: "A", experiment: "hero", visitor: "old", created_at: ago(101) },
    { id: 2, site: "A", experiment: "hero", visitor: "new", created_at: ago(99) },
    { id: 3, site: "B", experiment: "hero", visitor: "old", created_at: ago(1) },
  ],
  astro_conversions: [
    // Recent, but of an exposure that goes.
    { id: 1, site: "A", experiment: "hero", visitor: "old", created_at: ago(50) },
    // The same visitor and name on another site, and another visitor: stay.
    { id: 2, site: "B", experiment: "hero", visitor: "old", created_at: ago(1) },
    { id: 3, site: "A", experiment: "hero", visitor: "new", created_at: ago(98) },
    // Of no test: by age.
    { id: 4, site: "A", experiment: null, visitor: "x", created_at: ago(101) },
    { id: 5, site: "A", experiment: null, visitor: "x", created_at: ago(50) },
  ],
});
const ids = (data) => [data.astro_exposures.map((r) => r.id), data.astro_conversions.map((r) => r.id)];

test("off unless set, and at least 30 days", async () => {
  assert.deepEqual([undefined, {}, { test_days: 0 }, { test_days: -5 }, { test_days: "x" }].map(daysOf), [0, 0, 0, 0, 0]);
  assert.deepEqual([7, 30, 400].map((test_days) => daysOf({ test_days })), [30, 30, 400]);
  const data = rows();
  await sweep(fakeDb(data), {}, NOW);
  assert.deepEqual(ids(data), [[1, 2, 3], [1, 2, 3, 4, 5]]);
  const stop = await start({ configuration: {}, db: null });
  await stop();
});

test("an exposure goes with its conversions", async () => {
  const data = rows();
  const deleted = await sweep(fakeDb(data), { test_days: 100 }, NOW);
  assert.deepEqual(deleted, { astro_exposures: 1, astro_conversions: 2 });
  assert.deepEqual(ids(data), [[2, 3], [2, 3, 5]]);
});

test("more than one batch", async () => {
  const data = { astro_exposures: [], astro_conversions: [] };
  for (let id = 0; id < 1200; id++) {
    data.astro_exposures.push({ id, site: "A", experiment: "hero", visitor: `v${id}`, created_at: ago(200) });
  }
  await sweep(fakeDb(data), { test_days: 100 }, NOW);
  assert.equal(data.astro_exposures.length, 0);
});
