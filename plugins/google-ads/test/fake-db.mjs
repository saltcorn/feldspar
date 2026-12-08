// An in-memory `ctx.db` for the module's tests, copied from Meta ads': the part of the query
// builder the module uses (`where` with equality and `gte`/`gt`/`lte`/`lt`/`in`, `orderBy`, `limit`,
// `first`, `rows`, `count`, `sum`, `insert` with each table's unique keys and defaults, `update`,
// `delete`), over the tables `tables.js` declares.

import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const { tables } = require("../tables.js");

function matches(row, cond) {
  return Object.entries(cond).every(([key, want]) => {
    const have = row[key] === undefined ? null : row[key];
    if (want && typeof want === "object" && !Array.isArray(want)) {
      return Object.entries(want).every(([op, v]) => {
        if (op === "gte") return have !== null && have >= v;
        if (op === "gt") return have !== null && have > v;
        if (op === "lte") return have !== null && have <= v;
        if (op === "lt") return have !== null && have < v;
        if (op === "in") return v.includes(have);
        throw new Error(`fake db: no operator ${op}`);
      });
    }
    return have === want;
  });
}

/**
 * The module's tables (or `base`, such as `tablesFor(settings)`), and `more` declared as the module
 * declares them (another module's, read).
 */
export function fakeDb(more = [], base = tables) {
  const data = {};
  let nextId = 1;
  const db = { data };
  for (const table of [...base, ...more]) {
    data[table.name] = [];
    const uniques = [...table.fields.filter((f) => f.unique).map((f) => [f.name]), ...(table.unique || [])];
    const known = new Set(["id", ...table.fields.map((f) => f.name)]);
    const checkFields = (values) => {
      for (const k of Object.keys(values)) if (!known.has(k)) throw new Error(`${table.name} has no field ${k}`);
    };
    const checkUnique = (row) => {
      for (const key of uniques) {
        if (key.some((k) => row[k] === null)) continue;
        if (data[table.name].some((r) => r.id !== row.id && key.every((k) => r[k] === row[k]))) throw new Error(`duplicate key ${table.name}(${key.join(", ")})`);
      }
    };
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
        if (read.length > 1000) throw new Error("read over the row cap");
        return read.map((r) => ({ ...r }));
      },
      first: async () => (await query(conds, order, 1).rows())[0] || null,
      count: async () => data[table.name].filter((r) => conds.every((c) => matches(r, c))).length,
      sum: async (field) => {
        const hit = data[table.name].filter((r) => conds.every((c) => matches(r, c)) && r[field] !== null && r[field] !== undefined);
        return hit.length ? hit.reduce((n, r) => n + Number(r[field]), 0) : null;
      },
      delete: async () => {
        if (!conds.length) throw new Error("delete without where");
        const ids = new Set((await query(conds, order, limit).rows()).map((r) => r.id));
        data[table.name] = data[table.name].filter((r) => !ids.has(r.id));
        return { deleted: ids.size, ids: [...ids] };
      },
      insert: async (values) => {
        checkFields(values);
        const row = { id: nextId++ };
        for (const f of table.fields) row[f.name] = values[f.name] !== undefined ? values[f.name] : f.default !== undefined ? f.default : null;
        for (const f of table.fields) {
          if (f.required && (row[f.name] === null || row[f.name] === "")) throw new Error(`${table.name}.${f.name} is required`);
        }
        checkUnique(row);
        data[table.name].push(row);
        return { ...row };
      },
      update: async (values) => {
        if (!conds.length) throw new Error("update without where");
        checkFields(values);
        const hit = data[table.name].filter((r) => conds.every((c) => matches(r, c)));
        for (const r of hit) {
          checkUnique({ ...r, ...values });
          Object.assign(r, values);
        }
        return { updated: hit.length, ids: hit.map((r) => r.id) };
      },
    });
    db[table.name] = query([], []);
  }
  return db;
}
