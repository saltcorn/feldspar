// The documentation (MA12): the README and the tutorial name everything the module has, and link
// only within the module, which moves to its own repository (MA13), so a link out of it would break.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { existsSync, readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const { API_VERSION } = require("../settings.js");
const { KINDS } = require("../rules.js");
const { skills } = require("../agents.js");

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const DOCS = { "README.md": read("../README.md"), "TUTORIAL.md": read("../TUTORIAL.md") };
const readme = DOCS["README.md"];
const manifest = JSON.parse(read("../feldspar-module.json"));

const missing = (names, text, shape = (n) => `\`${n}\``) => names.filter((n) => !text.includes(shape(n)));

test("the README names every table, service, setting, action, rule and agent tool", () => {
  assert.deepEqual(missing(manifest.tables, readme), [], "tables");
  assert.deepEqual(missing(Object.keys(plugin.services), readme, (n) => `**${n}**`), [], "services");
  const fields = plugin.configuration_workflow().steps[0].form.fields;
  assert.deepEqual(missing(fields.map((f) => f.label), readme, (l) => `| ${l} |`), [], "settings");
  assert.deepEqual(missing(Object.keys(plugin.actions({})), readme), [], "actions");
  assert.deepEqual(missing(Object.keys(KINDS), readme), [], "alert kinds");
  for (const Skill of skills) {
    assert.ok(readme.includes(`**${Skill.skill_name}** (\`${Skill.trait_name}\`)`), Skill.skill_name);
    const tools = new Skill({}).provideTools().map((t) => t.function.name);
    assert.ok(tools.length > 0);
    assert.deepEqual(missing(tools, readme), [], `${Skill.skill_name}'s tools`);
  }
  assert.ok(readme.includes(`\`${API_VERSION}\``), "the pinned version");
  assert.ok(readme.includes("meta-ads:previews"), "the csp suggestion");
});

/** GitHub's anchor for a heading. */
const slug = (heading) =>
  heading
    .toLowerCase()
    .replace(/[^\p{L}\p{N} _-]/gu, "")
    .replace(/ /g, "-");

for (const [name, text] of Object.entries(DOCS)) {
  test(`${name} links only within the module, to files and headings that exist`, () => {
    const anchors = new Set([...text.matchAll(/^#{1,6} (.+)$/gm)].map((m) => slug(m[1].trim())));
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
        const known = new Set([...target.matchAll(/^#{1,6} (.+)$/gm)].map((m) => slug(m[1].trim())));
        assert.ok((file ? known : anchors).has(anchor), `${link}: no such heading`);
      }
    }
  });

  test(`${name} speaks of the module as it is, not of this repository's plan`, () => {
    // TODO-meta-ads.md and its milestones stay behind when the module moves out.
    assert.equal(text.match(/\bMA\d+(\.\d+)?\b/)?.[0], undefined);
    assert.ok(!text.includes("TODO-meta-ads"));
    assert.ok(!/being built|until the agency's screens/i.test(text));
  });
}

test("the tutorial walks from a brief to results through the module's own names", () => {
  const tutorial = DOCS["TUTORIAL.md"];
  for (const name of ["mk_briefs", "live_url", "ma_clients", "ma_connections", "ma_launches", "ma_daily", "ma_periods", "Check with Meta", "Approve", "Turn on"]) {
    assert.ok(tutorial.includes(name), name);
  }
  assert.ok(readme.includes("(TUTORIAL.md)"), "the README points to the tutorial");
});
