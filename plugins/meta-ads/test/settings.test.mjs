// The module's settings and what it reads (MA0.2), and that the package is what its manifest says.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const { API_VERSION, DEFAULTS, settingsOf, reads } = require("../settings.js");

const json = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));

test("the manifest names the package, and asks only for Meta's hosts", () => {
  const manifest = json("../feldspar-module.json");
  assert.equal(manifest.name, json("../package.json").name);
  assert.equal(manifest.name, "@feldspar/meta-ads");
  // The Graph API and its film uploads; the frames ad previews are drawn in (www.facebook.com);
  // and Meta's CDN, whose hosts differ by edge server (scontent.xx.fbcdn.net,
  // video.fcph1-1.fna.fbcdn.net), so it is named by a subdomain wildcard, which Deno allows.
  assert.deepEqual(manifest.permissions, { net: ["graph.facebook.com", "graph-video.facebook.com", "www.facebook.com", "*.fbcdn.net"] });
  for (const host of manifest.permissions.net) assert.ok(host.endsWith(".facebook.com") || host === "*.fbcdn.net", host);
});

test("the plugin declares its settings and its reads, and nothing else yet", () => {
  assert.deepEqual(Object.keys(plugin).sort(), ["configuration_workflow", "reads", "sc_plugin_api_version"]);
  const [step] = plugin.configuration_workflow().steps;
  const fields = Object.fromEntries(step.form.fields.map((f) => [f.name, f]));
  assert.deepEqual(Object.keys(fields).sort(), [
    "api_version", "app_id", "app_secret", "appsecret_proof", "briefs_table",
    "graph_base_url", "properties_table", "results_table", "video_base_url",
  ]);
  // The secret is a password field, which the server keeps secret.
  assert.equal(fields.app_secret.fieldview, "password");
  for (const [name, field] of Object.entries(fields)) {
    if (name !== "app_secret") assert.notEqual(field.fieldview, "password", name);
    if (name in DEFAULTS && DEFAULTS[name] !== "") assert.equal(field.default, DEFAULTS[name], name);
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
  assert.deepEqual(settingsOf(undefined), s);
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
