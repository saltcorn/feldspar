// Target builds (an Android APK, an iOS app): the admin chooses which targets a construction
// builds and when, off, once everything is done or after each phase; the runner builds them and
// waits for them, skips a target that isn't set up, and never fails the construction for a build.
// What was built is the server's record: the screen shows each target's latest build.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { world, call } from "../helpers/fakes.mjs";

const require = createRequire(import.meta.url);
const store = require("../../data/store.js");
const { ConstructorSkill } = require("../../agent/skill.js");

const ANDROID = { name: "android", label: "Android APK", ready: true, missing: [], build_host: null };
const IOS = { name: "ios", label: "iOS app", ready: false, missing: ["`xcodebuild` is not on the PATH."], build_host: null };

const phase = (title) => ({ title, description: `${title}, described`, requirements: [] });
const task = (kind, title) => ({ kind, title, brief: `Make ${title}.`, depends_on: [] });

/** A React Native-like `crm` with two targets and a construction with `titles` as phases, each
 * planned with one feature task. */
async function ready(titles) {
  const env = await world();
  env.targets = [ANDROID, IOS];
  await call(env, "POST", env.base, {});
  await call(env, "POST", `${env.base}/specification`, { specification: "A CRM." });
  await call(env, "POST", `${env.base}/phases`, { phases: titles.map(phase) });
  env.script = async (opts) => {
    if (/^Plan the tasks of/.test(opts.description)) {
      const id = Number(/\(id (\d+)\)/.exec(opts.prompt)[1]);
      await new ConstructorSkill({})
        .provideTools()
        .find((t) => t.function.name === "save_tasks")
        .process(
          { phase: id, tasks: [task("feature", `Build ${id}`)] },
          { db: env.db, user: null, run: { id: "r", context: { application: env.app.id } } },
        );
      return { answer: "Planned." };
    }
    return { answer: `Did ${opts.description}.` };
  };
  return env;
}

async function runToEnd(env) {
  const started = await call(env, "POST", `${env.base}/run`, {});
  assert.equal(started.status, 202, JSON.stringify(started.body));
  await env.work();
  return (await call(env, "GET", env.base)).body;
}

test("the build choices are offered from the application's targets and checked when saved", async () => {
  const env = await ready(["Contacts"]);
  let read = (await call(env, "GET", env.base)).body;
  assert.equal(read.build_when, "never");
  assert.deepEqual(read.targets_to_build, []);
  assert.deepEqual(read.targets.map((t) => t.name), ["android", "ios"]);
  assert.deepEqual(read.builds, []);

  const saved = await call(env, "POST", `${env.base}/builds`, { build_when: "after_each_phase", targets_to_build: ["ios", "android"] });
  assert.equal(saved.status, 200, JSON.stringify(saved.body));
  // In the framework's order, whatever order they were sent in.
  assert.deepEqual(saved.body.targets_to_build, ["android", "ios"]);
  assert.equal(saved.body.build_when, "after_each_phase");
  // A key left out keeps its choice.
  read = (await call(env, "POST", `${env.base}/builds`, { build_when: "at_end" })).body;
  assert.deepEqual(read.targets_to_build, ["android", "ios"]);

  assert.match((await call(env, "POST", `${env.base}/builds`, { build_when: "always" })).body.error, /must be one of never, at_end, after_each_phase/);
  assert.match((await call(env, "POST", `${env.base}/builds`, { targets_to_build: ["web"] })).body.error, /`web` is not a target of this application; it has android, ios/);
});

test("off builds nothing", async () => {
  const env = await ready(["Contacts"]);
  await call(env, "POST", `${env.base}/builds`, { targets_to_build: ["android"] });
  const read = await runToEnd(env);
  assert.equal(read.status, "done");
  assert.deepEqual(read.builds, []);
  assert.equal(env.apps.targetJobs.length, 0);
});

test("at the end, the chosen targets are built once; one not set up is skipped", async () => {
  const env = await ready(["Data", "Contacts"]);
  await call(env, "POST", `${env.base}/builds`, { build_when: "at_end", targets_to_build: ["android", "ios"] });
  const read = await runToEnd(env);
  assert.equal(read.status, "done", JSON.stringify(read.errors));
  // iOS isn't set up: never started, so it has no build.
  assert.deepEqual(read.builds.map((b) => [b.target, b.status]), [["android", "succeeded"]]);
  assert.equal(read.builds[0].artifact, "crm/android-output/app.aab");
  assert.equal(read.builds[0].store, "apps");
  assert.ok(read.builds[0].finished_at);
  assert.equal(env.apps.targetJobs.length, 1);
  // Recorded on the Run's session, after the last phase.
  const c = await store.requireConstruction(env.db, env.app.id);
  const session = await store.currentBuild(env.db, c.id);
  assert.equal(String(await store.builtAfterPhase(env.db, session)), String(read.phases[1].id));

  // Run again on a done construction: a new session builds again.
  await runToEnd(env);
  assert.equal(env.apps.targetJobs.length, 2);
});

test("after each phase, each done phase is built, the last one not again at the end", async () => {
  const env = await ready(["Data", "Contacts", "Reports"]);
  await call(env, "POST", `${env.base}/builds`, { build_when: "after_each_phase", targets_to_build: ["android"] });
  const read = await runToEnd(env);
  assert.equal(read.status, "done", JSON.stringify(read.errors));
  assert.equal(env.apps.targetJobs.length, 3);
});

test("a failed build is shown and the construction still ends done", async () => {
  const env = await ready(["Contacts"]);
  env.targetBuild = () => "failed";
  await call(env, "POST", `${env.base}/builds`, { build_when: "at_end", targets_to_build: ["android"] });
  const read = await runToEnd(env);
  assert.equal(read.status, "done");
  assert.equal(read.error, null);
  assert.equal(read.builds[0].status, "failed");
  assert.equal(read.builds[0].error, "Gradle failed");
});

test("a build already under way is waited for before the next step", async () => {
  const env = await ready(["Contacts"]);
  await call(env, "POST", `${env.base}/builds`, { build_when: "at_end", targets_to_build: ["android"] });
  // Started before a restart, or from the sidebar.
  await env.apps.api.buildTarget(env.app.id, "android");
  const read = await runToEnd(env);
  assert.equal(read.status, "done");
  // It ended before the end's own build started.
  assert.deepEqual(env.apps.targetJobs.map((j) => j.status), ["succeeded", "succeeded"]);
});
