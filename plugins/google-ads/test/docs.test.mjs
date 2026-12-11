// The documentation: the README and the tutorial name everything the module has, and link only
// within the module, which moves to its own repository, so a link out of it would break.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { existsSync, readFileSync, readdirSync } from "node:fs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const { API_VERSION, API_SUNSETS } = require("../settings.js");
const { KINDS } = require("../rules.js");
const { skills } = require("../agents.js");

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const DOCS = { "README.md": read("../README.md"), "TUTORIAL.md": read("../TUTORIAL.md") };
const readme = DOCS["README.md"];
const manifest = JSON.parse(read("../feldspar-module.json"));
const pkg = JSON.parse(read("../package.json"));

const missing = (names, text, shape = (n) => `\`${n}\``) => names.filter((n) => !text.includes(shape(n)));

test("the README names every table, service, setting, action, rule and agent tool", () => {
  assert.deepEqual(missing(manifest.tables, readme), [], "tables");
  assert.deepEqual(missing(Object.keys(plugin.services), readme, (n) => `**${n}**`), [], "services");
  assert.deepEqual(Object.keys(plugin.services), manifest.services);
  const fields = plugin.configuration_workflow().steps[0].form.fields;
  assert.deepEqual(missing(fields.map((f) => f.label), readme, (l) => `| ${l} |`), [], "settings");
  assert.deepEqual(missing(Object.keys(plugin.actions({})), readme), [], "actions");
  assert.deepEqual(missing(Object.keys(KINDS), readme), [], "alert kinds");
  for (const Skill of skills) {
    assert.ok(readme.includes(`**${Skill.skill_name}** (\`${Skill.trait_name}\``), Skill.skill_name);
    const tools = new Skill({}).provideTools().map((t) => t.function.name);
    assert.ok(tools.length > 0);
    assert.deepEqual(missing(tools, readme), [], `${Skill.skill_name}'s tools`);
  }
});

test("the README names the pinned API version and its end, the screen, the store and the csp key", () => {
  assert.ok(readme.includes(`\`${API_VERSION}\``), "the pinned version");
  assert.ok(API_SUNSETS[API_VERSION], "the pinned version has an end");
  const [, month] = API_SUNSETS[API_VERSION].match(/^\d{4}-(\d{2})/);
  const monthName = new Date(Date.UTC(2000, Number(month) - 1, 1)).toLocaleString("en", { month: "long", timeZone: "UTC" });
  assert.ok(new RegExp(`sunset\\s+in ${monthName} ${API_SUNSETS[API_VERSION].slice(0, 4)}`).test(readme), "its end");
  const screen = plugin.admin_screens[0];
  assert.ok(readme.includes(`\`#/m/${pkg.name.split("/").pop()}/${screen.name}\``), "the screen's address");
  assert.ok(readme.includes(`**${screen.label}**`), "the screen's label");
  assert.ok(readme.includes("`google-ads-media`"), "the file store");
  for (const key of Object.keys(plugin.csp)) assert.ok(readme.includes(`\`${pkg.name}:${key}\``), `csp ${key}`);
  for (const host of manifest.permissions.net) assert.ok(readme.includes(`\`${host}\``), host);
});

test("the README's list of tests is every test file", () => {
  const files = readdirSync(new URL(".", import.meta.url)).filter((f) => f.endsWith(".test.mjs"));
  assert.deepEqual(missing(files.map((f) => `test/${f}`), readme), []);
});

/** GitHub's anchor for a heading. */
const slug = (heading) =>
  heading
    .toLowerCase()
    .replace(/[^\p{L}\p{N} _-]/gu, "")
    .replace(/ /g, "-");
const headings = (text) => new Set([...text.matchAll(/^#{1,6} (.+)$/gm)].map((m) => slug(m[1].trim())));

for (const [name, text] of Object.entries(DOCS)) {
  test(`${name} links only within the module, to files and headings that exist`, () => {
    const links = [...text.matchAll(/\]\(([^)\s]+)\)/g)].map((m) => m[1]);
    assert.ok(links.length > 0);
    for (const link of links) {
      if (/^https:\/\//.test(link)) continue;
      const [file, anchor] = link.split("#");
      assert.ok(!file.startsWith("/") && !file.includes(".."), `${link} leaves the module`);
      if (file) assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), `${link}: no such file`);
      const target = file ? DOCS[file] : text;
      if (anchor) {
        assert.ok(target, `${link}: anchors are checked in the README and the tutorial only`);
        assert.ok(headings(target).has(anchor), `${link}: no such heading`);
      }
    }
  });

  test(`${name} speaks of the module as it is, not of this repository's plan`, () => {
    // TODO-google-ads.md, its milestones and its numbered decisions stay behind when the module moves out.
    assert.equal(text.match(/\bGA\d+(\.\d+)?\b/)?.[0], undefined);
    assert.ok(!text.includes("TODO-google-ads"));
    assert.equal(text.match(/\(decision \d+\)/)?.[0], undefined);
    assert.ok(!/being built|comes later|plugins\/google-ads/i.test(text));
  });
}

test("the tutorial walks from a brief to results through the module's own names", () => {
  const tutorial = DOCS["TUTORIAL.md"];
  for (const name of [
    "mk_briefs",
    "live_url",
    "ga_connections",
    "ga_accounts",
    "ga_clients",
    "ga_launches",
    "ga_launch_ads",
    "ga_launch_keywords",
    "ga_launch_targets",
    "ga_media",
    "ga_keyword_searches",
    "ga_daily",
    "ga_periods",
    "ga_client_users",
    "Check with Google",
    "Approve",
    "Turn on",
    "`search`",
    "`display`",
  ]) {
    assert.ok(tutorial.includes(name), name);
  }
  assert.ok(readme.includes("(TUTORIAL.md)"), "the README points to the tutorial");
});
