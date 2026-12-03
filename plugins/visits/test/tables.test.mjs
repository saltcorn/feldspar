// The module's tables and click ids (TODO-web-analytics WA2.1, WA2.2).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const { tables, TABLE_NAMES } = require("../tables.js");
const { CLICK_IDS, clickIdsOf, fbc, fbp } = require("../clicks.js");
const plugin = require("../index.js");

const manifest = JSON.parse(readFileSync(new URL("../feldspar-module.json", import.meta.url)));
const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url)));

test("the manifest lists the tables the package declares, and the package has no dependencies", () => {
  assert.deepEqual(manifest.tables, TABLE_NAMES);
  assert.deepEqual(plugin.tables.map((t) => t.name), TABLE_NAMES);
  assert.equal(manifest.name, pkg.name);
  assert.equal(pkg.dependencies, undefined);
  assert.deepEqual(manifest.installs, []);
  // Hosts by name, never *.
  assert.ok(manifest.permissions.net.length > 0);
  for (const host of manifest.permissions.net) assert.match(host, /^[a-z0-9.-]+\.[a-z]+$/);
});

test("every table is the module's (vc_), admin-only, and its keys name its own fields", () => {
  for (const table of tables) {
    assert.match(table.name, /^vc_/);
    assert.equal(table.min_role_read, 1, table.name);
    assert.equal(table.min_role_write, 1, table.name);
    const names = new Set(table.fields.map((f) => f.name));
    assert.equal(names.size, table.fields.length, `${table.name} names a field twice`);
    assert.ok(!names.has("id"), `${table.name}: every module table has an id already`);
    for (const list of [...(table.unique || []), ...(table.indexes || [])]) {
      for (const field of list) assert.ok(names.has(field), `${table.name}: ${field}`);
    }
  }
  const byName = Object.fromEntries(tables.map((t) => [t.name, t]));
  const field = (t, f) => byName[t].fields.find((x) => x.name === f);
  assert.equal(field("vc_visitors", "visitor").unique, true);
  assert.equal(field("vc_pageviews", "page_id").unique, true);
  assert.equal(field("vc_salts", "day").unique, true);
  assert.equal(field("vc_salts", "salt").secret, true);
  assert.equal(field("vc_visitors", "user_id").references, "users");
});

test("click ids are read from a landing URL, each with its platform", () => {
  const url = new URL("https://www.example.com/?utm_source=x&gclid=Cj0K-abc_1&fbclid=IwAR2&ttclid=&msclkid=" + "a".repeat(600));
  assert.deepEqual(clickIdsOf(url.searchParams), [
    { kind: "gclid", platform: "google", click_id: "Cj0K-abc_1" },
    { kind: "fbclid", platform: "meta", click_id: "IwAR2" },
  ]);
  assert.deepEqual(clickIdsOf({ wbraid: "w1", li_fat_id: "l 1" }), [{ kind: "wbraid", platform: "google", click_id: "w1" }]);
  assert.deepEqual(clickIdsOf(null), []);
  assert.deepEqual(Object.keys(CLICK_IDS), ["gclid", "gbraid", "wbraid", "fbclid", "msclkid", "ttclid", "li_fat_id"]);
  assert.equal(CLICK_IDS.fbclid.medium, null);
});

test("Meta's browser ids are in Meta's format", () => {
  assert.equal(fbc("IwAR2", 1733097600123.7), "fb.1.1733097600123.IwAR2");
  const made = fbp(1733097600123);
  assert.match(made, /^fb\.1\.1733097600123\.\d{10}$/);
  assert.notEqual(fbp(), fbp());
});
