// An in-memory `ctx.db` for the module's tests: the part of the query builder the module uses
// (`where` with equality, `gte`/`gt`/`lte`/`lt`, `orderBy`, `limit`, `first`, `rows`, `count`,
// `insert` with each table's unique keys, `update`, `delete`), over the tables `tables.js` declares.

import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const { tables } = require("../tables.js");
const { forgetSecrets } = require("../identity.js");

function matches(row, cond) {
  return Object.entries(cond).every(([key, want]) => {
    const have = row[key] === undefined ? null : row[key];
    if (want && typeof want === "object" && !Array.isArray(want)) {
      return Object.entries(want).every(([op, v]) => {
        if (op === "gte") return have !== null && have >= v;
        if (op === "gt") return have !== null && have > v;
        if (op === "lte") return have !== null && have <= v;
        if (op === "lt") return have !== null && have < v;
        if (op === "is_null") return (have === null) === v;
        if (op === "in") return v.includes(have);
        throw new Error(`fake db: no operator ${op}`);
      });
    }
    return have === want;
  });
}

export function fakeDb() {
  // The worker's cache of salts belongs to one database; each test has its own.
  forgetSecrets();
  const data = {};
  let nextId = 1;
  const db = { data };
  for (const table of tables) {
    data[table.name] = [];
    const uniques = [
      ...table.fields.filter((f) => f.unique).map((f) => [f.name]),
      ...(table.unique || []),
    ];
    const query = (conds, order, limit = null) => ({
      where: (c) => query([...conds, c], order, limit),
      orderBy: (field, dir = "asc") => query(conds, [...order, [field, dir]], limit),
      limit: (n) => query(conds, order, n),
      rows: async () => {
        const rows = data[table.name].filter((r) => conds.every((c) => matches(r, c)));
        for (const [field, dir] of [...order].reverse()) {
          rows.sort((a, b) => (a[field] < b[field] ? -1 : a[field] > b[field] ? 1 : 0) * (dir === "desc" ? -1 : 1));
        }
        const read = limit === null ? rows : rows.slice(0, limit);
        // As the server: a read over the row cap is refused, not truncated.
        if (read.length > 1000) throw new Error("read over the row cap");
        return read.map((r) => ({ ...r }));
      },
      first: async () => (await query(conds, order, 1).rows())[0] || null,
      count: async () => data[table.name].filter((r) => conds.every((c) => matches(r, c))).length,
      delete: async () => {
        if (!conds.length) throw new Error("delete without where");
        const ids = new Set((await query(conds, order, limit).rows()).map((r) => r.id));
        // As the server: more rows than one call may touch is refused, not truncated.
        if (ids.size > 1000) throw new Error("delete over the row cap");
        data[table.name] = data[table.name].filter((r) => !ids.has(r.id));
        return { deleted: ids.size, ids: [...ids] };
      },
      insert: async (values) => {
        const row = { id: nextId++ };
        for (const f of table.fields) {
          row[f.name] = values[f.name] !== undefined ? values[f.name] : f.default !== undefined ? f.default : null;
        }
        for (const f of table.fields) {
          if (f.required && (row[f.name] === null || row[f.name] === "")) throw new Error(`${table.name}.${f.name} is required`);
        }
        for (const key of uniques) {
          // As SQL: a key with a null in it is no key.
          if (key.some((k) => row[k] === null)) continue;
          if (data[table.name].some((r) => key.every((k) => r[k] === row[k]))) {
            throw new Error(`duplicate key ${table.name}(${key.join(", ")})`);
          }
        }
        data[table.name].push(row);
        return { ...row };
      },
      update: async (values) => {
        if (!conds.length) throw new Error("update without where");
        const hit = data[table.name].filter((r) => conds.every((c) => matches(r, c)));
        for (const r of hit) Object.assign(r, values);
        return { updated: hit.length, ids: hit.map((r) => r.id) };
      },
    });
    db[table.name] = query([], []);
  }
  return db;
}
