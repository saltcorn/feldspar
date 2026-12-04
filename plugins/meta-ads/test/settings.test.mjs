// The module's settings and what it reads (MA0.2), and that the package is what its manifest says.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const { API_VERSION, DEFAULTS, settingsOf, reads } = require("../settings.js");

const json = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));

test("the manifest names the package, and asks only for Meta's hosts and to build the client portal", () => {
  const manifest = json("../feldspar-module.json");
  assert.equal(manifest.name, json("../package.json").name);
  assert.equal(manifest.name, "@feldspar/meta-ads");
  // The Graph API and its film uploads; the frames ad previews are drawn in (www.facebook.com);
  // and Meta's CDN, whose hosts differ by edge server (scontent.xx.fbcdn.net,
  // video.fcph1-1.fna.fbcdn.net), so it is named by a subdomain wildcard, which Deno allows.
  // `apps: build` writes the client portal into an application and builds it (MA11.3).
  assert.deepEqual(manifest.permissions, { net: ["graph.facebook.com", "graph-video.facebook.com", "www.facebook.com", "*.fbcdn.net"], apps: ["build"] });
  for (const host of manifest.permissions.net) assert.ok(host.endsWith(".facebook.com") || host === "*.fbcdn.net", host);
});

test("the plugin declares its settings, its reads, its tables, its services, its actions, its agent skills and its screen", () => {
  assert.deepEqual(Object.keys(plugin).sort(), ["actions", "admin_screens", "agent_skills", "configuration_workflow", "csp", "onLoad", "reads", "routes", "sc_plugin_api_version", "services", "tables"]);
  assert.deepEqual(Object.keys(plugin.actions({})), ["meta_ads_approve", "meta_ads_turn_on", "meta_ads_pause", "meta_ads_resume", "meta_ads_set_budget", "meta_ads_set_end"]);
  assert.deepEqual(Object.keys(plugin.services), ["health", "sync", "media", "launches", "guidance"]);
  for (const service of Object.values(plugin.services)) assert.equal(typeof service.start, "function");
  const [step] = plugin.configuration_workflow().steps;
  const fields = Object.fromEntries(step.form.fields.map((f) => [f.name, f]));
  assert.deepEqual(Object.keys(fields).sort(), [
    "alert_email", "alert_trigger", "api_version", "app_id", "app_secret", "appsecret_proof", "backfill_months", "briefs_table",
    "graph_base_url", "properties_table", "results_table", "video_base_url",
  ]);
  // The secret is a password field, which the server keeps secret.
  assert.equal(fields.app_secret.fieldview, "password");
  for (const [name, field] of Object.entries(fields)) {
    if (name !== "app_secret") assert.notEqual(field.fieldview, "password", name);
    if (name in DEFAULTS && DEFAULTS[name] !== "") assert.equal(field.default, DEFAULTS[name], name);
  }
});

test("the card lists the tables and the service the plugin declares", () => {
  const manifest = json("../feldspar-module.json");
  assert.deepEqual(manifest.tables, plugin.tables.map((t) => t.name));
  assert.deepEqual(manifest.services, Object.keys(plugin.services));
  for (const table of plugin.tables) {
    assert.ok(table.name.startsWith("ma_"), table.name);
    // Admins write; a client's people read their client's rows of some through read rules (MA11.2).
    assert.deepEqual([table.min_role_read, table.min_role_write], [1, 1], table.name);
  }
  // The token is a secret field, and the only one.
  const secrets = plugin.tables.flatMap((t) => t.fields.filter((f) => f.secret).map((f) => `${t.name}.${f.name}`));
  assert.deepEqual(secrets, ["ma_connections.token"]);
  // The media library's files (MA5.1): one store, a folder for files and one for Meta's stills.
  const fileFields = plugin.tables.flatMap((t) => t.fields.filter((f) => f.file_store).map((f) => [`${t.name}.${f.name}`, f.file_store, f.file_folder]));
  assert.deepEqual(fileFields, [["ma_media.file", "meta-ads-media", "media"], ["ma_media.thumbnail", "meta-ads-media", "thumbnails"]]);
  assert.ok(manifest.supplies.some((line) => line.includes("meta-ads-media")), "the card names the store");
  // A table a reference names is declared before it, so a fresh install creates it first.
  const seen = new Set(["users"]);
  for (const table of plugin.tables) {
    for (const f of table.fields.filter((f) => f.references)) assert.ok(seen.has(f.references) || f.references === table.name, `${table.name}.${f.name} → ${f.references}`);
    seen.add(table.name);
  }
});

test("empty settings are the defaults: Meta's hosts, the pinned version, proof on", () => {
  const s = settingsOf({});
  assert.equal(s.graph_base_url, "https://graph.facebook.com");
  assert.equal(s.video_base_url, "https://graph-video.facebook.com");
  assert.equal(s.api_version, API_VERSION);
  assert.equal(s.appsecret_proof, true);
  assert.equal(s.app_secret, "");
  assert.deepEqual([s.results_table, s.briefs_table, s.properties_table], ["mk_results", "mk_briefs", "mk_properties"]);
  assert.equal(s.backfill_months, 37, "the history goes back as far as Meta keeps it");
  assert.deepEqual(settingsOf(undefined), s);
  // No further than Meta keeps; none at all for 0; a form's text is read as a number.
  assert.deepEqual([settingsOf({ backfill_months: 60 }).backfill_months, settingsOf({ backfill_months: 0 }).backfill_months, settingsOf({ backfill_months: "6" }).backfill_months], [37, 0, 6]);
});

test("saved settings are used, trimmed, with a trailing slash dropped", () => {
  const s = settingsOf({
    graph_base_url: " http://127.0.0.1:4010/ ",
    video_base_url: "http://localhost:4011",
    api_version: "v25.0",
    app_id: " 1234567890 ",
    app_secret: "s3cret",
    appsecret_proof: false,
    results_table: "my_results",
  });
  assert.equal(s.graph_base_url, "http://127.0.0.1:4010");
  assert.equal(s.video_base_url, "http://localhost:4011");
  assert.equal(s.api_version, "v25.0");
  assert.equal(s.app_id, "1234567890");
  assert.equal(s.app_secret, "s3cret");
  assert.equal(s.appsecret_proof, false);
  assert.equal(s.results_table, "my_results");
  assert.equal(s.briefs_table, "mk_briefs");
});

test("an address that would send calls elsewhere is refused by setting name", () => {
  for (const [value, says] of [
    ["http://graph.facebook.com", "https://"],
    ["https://graph.facebook.com/v26.0", "host only"],
    ["https://graph.facebook.com/?x=1", "host only"],
    ["https://user:pw@graph.facebook.com", "host only"],
    ["graph.facebook.com", "not an address"],
  ]) {
    assert.throws(() => settingsOf({ graph_base_url: value }), (e) => e.message.includes("graph_base_url") && e.message.includes(says), value);
  }
  assert.throws(() => settingsOf({ api_version: "26" }), /api_version/);
  assert.throws(() => settingsOf({ app_id: "my app" }), /app_id/);
  assert.throws(() => settingsOf({ backfill_months: "a year" }), /backfill_months/);
  assert.throws(() => settingsOf({ backfill_months: -1 }), /backfill_months/);
});

test("an error never carries the app secret", () => {
  const secret = "very-secret-value";
  for (const bad of [{ api_version: "x" }, { app_id: "x" }, { graph_base_url: "ftp://x" }]) {
    assert.throws(() => settingsOf({ ...bad, app_secret: secret }), (e) => !e.message.includes(secret));
  }
});

test("reads asks only for the tables the saved settings name", () => {
  // Unsaved settings ask for nothing, because the server admits only what the settings name.
  assert.deepEqual(reads({}), []);
  assert.deepEqual(reads(undefined), []);
  assert.deepEqual(
    reads({ results_table: "mk_results", briefs_table: " mk_briefs ", properties_table: "mk_properties", app_secret: "x" }),
    ["mk_results", "mk_briefs", "mk_properties"],
  );
  assert.deepEqual(reads({ results_table: "mk_results", briefs_table: "", properties_table: "mk_results" }), ["mk_results"]);
  // The module's own function is the one the server calls.
  assert.equal(plugin.reads, reads);
});
