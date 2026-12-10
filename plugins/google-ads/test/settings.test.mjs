// The module's settings and what it reads (GA1.2), and that the package is what its manifest says (GA1.1).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const { API_VERSION, ACCESS_LEVELS, DEFAULTS, settingsOf, reads } = require("../settings.js");

const json = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));

test("the manifest names the package, and asks only for Google's API and token hosts, and to build the client portal", () => {
  const manifest = json("../feldspar-module.json");
  const pkg = json("../package.json");
  assert.equal(manifest.name, pkg.name);
  assert.equal(manifest.name, "@saltcorn/feldspar-google-ads");
  assert.equal(pkg.private, true);
  // apps: build writes the client portal into an application an admin made (GA16.3).
  assert.deepEqual(manifest.permissions, { net: ["googleads.googleapis.com", "oauth2.googleapis.com"], apps: ["build"] });
  assert.deepEqual(manifest.installs, []);
  // The defaults reach only hosts the manifest asks for.
  for (const url of [DEFAULTS.api_base_url, DEFAULTS.token_url]) {
    assert.ok(manifest.permissions.net.includes(new URL(url).hostname), url);
  }
});

test("the plugin declares its settings, its reads, its tables, its services, its actions, its agent skills, its screen and the portal's content security", () => {
  assert.deepEqual(Object.keys(plugin).sort(), [
    "actions", "admin_screens", "agent_skills", "configuration_workflow", "csp", "onLoad", "reads", "routes", "sc_plugin_api_version", "services", "tables",
  ]);
  // The actions (GA11): each described, with its payload and answer; none is an agent's tool.
  const actions = plugin.actions({});
  assert.deepEqual(Object.keys(actions), [
    "google_ads_approve", "google_ads_turn_on", "google_ads_request_exemption", "google_ads_pause", "google_ads_resume", "google_ads_set_budget",
    "google_ads_set_end", "google_ads_set_target", "google_ads_add_keyword", "google_ads_add_negative", "google_ads_remove_keyword",
  ]);
  for (const [name, a] of Object.entries(actions)) {
    assert.ok(a.description && a.payload?.object && a.returns?.object && typeof a.run === "function", name);
  }
  const [step] = plugin.configuration_workflow().steps;
  const fields = Object.fromEntries(step.form.fields.map((f) => [f.name, f]));
  assert.deepEqual(Object.keys(fields).sort(), Object.keys(DEFAULTS).sort());
  // The one secret is a password field, which the server keeps secret. No field holds a service
  // account key: that is a connection's (`ga_connections.credentials`, a secret field).
  assert.equal(fields.oauth_client_secret.fieldview, "password");
  for (const [name, field] of Object.entries(fields)) {
    if (name !== "oauth_client_secret") assert.notEqual(field.fieldview, "password", name);
    if (DEFAULTS[name] !== "") assert.equal(field.default, DEFAULTS[name], name);
    assert.ok(!/key/i.test(name), name);
  }
  assert.deepEqual(fields.access_level.attributes.options, ["test", "explorer", "basic", "standard"]);
});

test("empty settings are the defaults: Google's hosts, the pinned version, Explorer", () => {
  const s = settingsOf({});
  assert.equal(s.api_base_url, "https://googleads.googleapis.com");
  assert.equal(s.token_url, "https://oauth2.googleapis.com/token");
  assert.equal(s.api_version, API_VERSION);
  assert.equal(API_VERSION, "v26");
  assert.equal(s.access_level, "explorer");
  assert.equal(s.daily_operations, 2880);
  assert.equal(s.login_customer_id, "");
  assert.equal(s.oauth_client_secret, "");
  assert.deepEqual(s.approver_roles, []);
  assert.deepEqual(
    [s.results_table, s.param_results_table, s.briefs_table, s.properties_table],
    ["mk_results", "mk_param_results", "mk_briefs", "mk_properties"],
  );
  assert.deepEqual(settingsOf(undefined), s);
});

test("saved settings are used, trimmed, with a customer id's dashes dropped", () => {
  const s = settingsOf({
    api_base_url: " http://127.0.0.1:4010/ ",
    token_url: "http://localhost:4011/token",
    api_version: "v27",
    access_level: "Basic",
    login_customer_id: " 123-456-7890 ",
    oauth_client_id: " 1234-abc.apps.googleusercontent.com ",
    oauth_client_secret: "s3cret",
    approver_roles: "4, 3,4 1",
    param_results_table: "my_params",
  });
  assert.equal(s.api_base_url, "http://127.0.0.1:4010");
  assert.equal(s.token_url, "http://localhost:4011/token");
  assert.equal(s.api_version, "v27");
  assert.equal(s.access_level, "basic");
  assert.equal(s.daily_operations, 15000);
  assert.equal(s.login_customer_id, "1234567890");
  assert.equal(s.oauth_client_id, "1234-abc.apps.googleusercontent.com");
  assert.equal(s.oauth_client_secret, "s3cret");
  // Admins (role 1) approve anyway; duplicates go.
  assert.deepEqual(s.approver_roles, [3, 4]);
  assert.equal(s.param_results_table, "my_params");
  assert.equal(s.results_table, "mk_results");
  assert.equal(settingsOf({ access_level: "standard" }).daily_operations, Infinity);
  assert.equal(settingsOf({ login_customer_id: 1234567890 }).login_customer_id, "1234567890");
  assert.deepEqual(Object.keys(ACCESS_LEVELS), ["test", "explorer", "basic", "standard"]);
});

test("a value that would send calls elsewhere, or is not what Google takes, is refused by setting name", () => {
  for (const [name, value, says] of [
    ["api_base_url", "http://googleads.googleapis.com", "https://"],
    ["api_base_url", "https://googleads.googleapis.com/v26", "host only"],
    ["api_base_url", "googleads.googleapis.com", "not an address"],
    ["token_url", "https://oauth2.googleapis.com/token?x=1", "no query"],
    ["token_url", "https://user:pw@oauth2.googleapis.com/token", "no query"],
    ["token_url", "http://oauth2.googleapis.com/token", "https://"],
    ["api_version", "v26.0", "like v26"],
    ["access_level", "premium", "one of"],
    ["login_customer_id", "123-456-789", "ten digits"],
    ["login_customer_id", "abc-def-ghij", "ten digits"],
    ["oauth_client_id", "my client", "apps.googleusercontent.com"],
    ["approver_roles", "admin", "role ids"],
  ]) {
    assert.throws(() => settingsOf({ [name]: value }), (e) => e.message.includes(name) && e.message.includes(says), `${name}=${value}`);
  }
});

test("an error never carries the OAuth client secret", () => {
  const secret = "very-secret-value";
  for (const bad of [{ api_version: "x" }, { oauth_client_id: "x" }, { api_base_url: "ftp://x" }, { login_customer_id: "1" }]) {
    assert.throws(() => settingsOf({ ...bad, oauth_client_secret: secret }), (e) => !e.message.includes(secret));
  }
});

test("reads asks only for the tables the saved settings name", () => {
  // Unsaved settings ask for nothing, because the server admits only what the settings name.
  assert.deepEqual(reads({}), []);
  assert.deepEqual(reads(undefined), []);
  assert.deepEqual(
    reads({
      results_table: "mk_results",
      param_results_table: " mk_param_results ",
      briefs_table: "mk_briefs",
      properties_table: "mk_properties",
      oauth_client_secret: "x",
      login_customer_id: "1234567890",
    }),
    ["mk_results", "mk_param_results", "mk_briefs", "mk_properties"],
  );
  assert.deepEqual(reads({ results_table: "mk_results", briefs_table: "", properties_table: "mk_results" }), ["mk_results"]);
  // The module's own function is the one the server calls.
  assert.equal(plugin.reads, reads);
});
