// The module's tables (GA3.1): what the manifest says it creates and runs is what the code declares,
// the credentials are a secret field, and money is in micros.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const { tables } = require("../tables.js");

const manifest = JSON.parse(readFileSync(new URL("../feldspar-module.json", import.meta.url), "utf8"));
const TYPES = new Set(["text", "int", "float", "bool", "json", "timestamp", "date"]);

test("the manifest lists the tables and services the code declares, each table named in what it supplies", () => {
  assert.deepEqual(manifest.tables, tables.map((t) => t.name));
  assert.deepEqual(manifest.services, Object.keys(plugin.services));
  assert.deepEqual(plugin.tables({}), tables, "without conversion columns, the tables as declared");
  for (const name of manifest.tables) assert.ok(manifest.supplies.some((line) => line.includes(name)), name);
  for (const t of tables) assert.ok(t.name.startsWith("ga_"), t.name);
});

test("every field is a type the server knows, a reference to a table there is, a secret or a file", () => {
  const names = new Set([...tables.map((t) => t.name), "users"]);
  for (const t of tables) {
    assert.deepEqual([t.min_role_read, t.min_role_write], [1, 1], `${t.name} is the admins'`);
    const fields = new Set(t.fields.map((f) => f.name));
    for (const f of t.fields) {
      const kinds = [f.type && "type", f.references && "references", f.secret && "secret", f.file_store && "file_store"].filter(Boolean);
      assert.equal(kinds.length, 1, `${t.name}.${f.name}`);
      if (f.type) assert.ok(TYPES.has(f.type), `${t.name}.${f.name}: ${f.type}`);
      if (f.references) assert.ok(names.has(f.references), `${t.name}.${f.name}`);
      // Money is in micros, as Google gives it, and says so.
      if (/_micros$/.test(f.name)) assert.match(`${f.type} ${f.description}`, /^int .*micros/);
    }
    for (const list of [...(t.unique || []), ...(t.indexes || [])]) for (const name of list) assert.ok(fields.has(name), `${t.name}: ${name}`);
  }
  const conn = tables.find((t) => t.name === "ga_connections");
  assert.deepEqual(conn.fields.filter((f) => f.secret).map((f) => f.name), ["credentials"]);
  // The media library's files are in its own store, which the server makes on install.
  const files = tables.flatMap((t) => t.fields.filter((f) => f.file_store).map((f) => `${t.name}.${f.name} ${f.file_store}:${f.file_folder}`));
  assert.deepEqual(files, ["ga_media.file google-ads-media:media"]);
});
