"use strict";
// Builds a native app on an external build service instead of this machine.
// A target's command runs it from the project directory:
//
//   node src/feldspar/services/run.cjs <service> <platform> <artifact>
//
// e.g. `eas android android-output/app-eas-release.aab`. It starts the build on
// the service, logs how it goes, and downloads the result to <artifact>, where
// Saltcorn picks it up as from any other target.
//
// Every service is one file next to this one, with the same four functions:
//
//   label                      "Expo EAS"
//   prepare(build) → undo()    write what the service needs into the project;
//                              undo(), synchronous, removes what was only
//                              needed to start (credentials, a key file)
//   start(build)   → { id, url? }
//   poll(build, id) → { state, message?, artifactUrl? }
//                              state: queued | running | succeeded | failed | canceled
//   download(build, url, file)
//
// A cloud build outlives this process. The build's ID is kept in
// `build-logs/<service>-<platform>.pending.json` until it ends, so when the
// server stops waiting (a restart, the target's timeout) the next build of the
// same target picks it up instead of starting another.

const fs = require("fs");
const path = require("path");

/** The services, by the name a target's command gives. */
const SERVICES = {
  eas: () => require("./eas.cjs"),
};

/** How often a running build is asked about. */
const POLL_MS = 30 * 1000;

/** How many failed questions in a row end the wait (the build itself goes on). */
const POLL_ATTEMPTS = 10;

/** The states a build ends in. */
const ENDED = new Set(["succeeded", "failed", "canceled"]);

const STATE_TEXT = {
  queued: "waiting in the queue",
  running: "building",
  succeeded: "finished",
  failed: "failed",
  canceled: "canceled",
};

const readJson = (file) => {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return null;
  }
};

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Build `build.platform` of the project on `service`, or pick up the build
 * of it that is still running. `build`: { projectDir, platform, artifact (relative
 * to the project), native (native.json), env, log }. `options.pollMs` and
 * `options.sleep` are for tests. */
async function runBuild(service, name, build, options = {}) {
  const pollMs = options.pollMs ?? POLL_MS;
  const wait = options.sleep ?? sleep;
  const { log } = build;
  const pendingFile = path.join(build.projectDir, "build-logs", `${name}-${build.platform}.pending.json`);
  const target = path.join(build.projectDir, build.artifact);

  let pending = readJson(pendingFile);
  // A build of other settings (a release where this one is debug) is not
  // what was asked for now.
  if (pending && pending.artifact !== build.artifact) {
    log(`Not picking up the ${service.label} build ${pending.id}: it was for ${pending.artifact}.`);
    pending = null;
  }
  if (pending) {
    log(`Picking up the ${service.label} build ${pending.id}, started ${pending.started}.`);
  } else {
    const undo = await service.prepare(build);
    // Also when the server stops the build during the upload (`main`).
    build.onStop = undo;
    let started;
    try {
      started = await service.start(build);
    } finally {
      build.onStop = null;
      undo();
    }
    pending = {
      id: started.id,
      url: started.url || null,
      artifact: build.artifact,
      started: new Date().toISOString(),
    };
    fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
    fs.writeFileSync(pendingFile, `${JSON.stringify(pending, null, 2)}\n`);
    log(`Started the ${service.label} build ${pending.id}.`);
  }
  if (pending.url) log(`Follow it at ${pending.url}`);

  // One question about the build: its status, logged when it changed, or
  // null when the service did not answer (given up on after POLL_ATTEMPTS).
  let last = null;
  let failures = 0;
  const ask = async () => {
    try {
      const status = await service.poll(build, pending.id);
      failures = 0;
      if (status.state !== last) {
        log(`${service.label}: ${STATE_TEXT[status.state] || status.state}.`);
        last = status.state;
      }
      return status;
    } catch (e) {
      failures += 1;
      if (failures >= POLL_ATTEMPTS) {
        throw new Error(
          `Could not ask ${service.label} about the build ${failures} times in a row (${e.message}). ` +
            "The build goes on there; build again to pick it up."
        );
      }
      log(`Could not ask ${service.label} about the build: ${e.message}. Trying again.`);
      return null;
    }
  };

  let status = await ask();
  while (!status || !ENDED.has(status.state)) {
    await wait(pollMs);
    status = await ask();
  }

  // Kept until the app is downloaded, so a failed download is tried again by
  // the next build rather than starting another.
  if (status.state === "succeeded" && status.artifactUrl) {
    fs.mkdirSync(path.dirname(target), { recursive: true });
    await service.download(build, status.artifactUrl, target);
    fs.rmSync(pendingFile, { force: true });
    log(`Downloaded the app to ${build.artifact}.`);
    return;
  }
  fs.rmSync(pendingFile, { force: true });
  if (status.state === "succeeded") {
    throw new Error(`The ${service.label} build finished without a file to download.`);
  }
  const message = String(status.message || "").trim();
  throw new Error(
    `The ${service.label} build ${STATE_TEXT[status.state]}` +
      (message ? `: ${message}${/[.!?]$/.test(message) ? "" : "."}` : ".") +
      (pending.url ? ` Its log is at ${pending.url}` : "")
  );
}

/** The command line: `<service> <platform> <artifact>`, from the project
 * directory. */
async function main(argv) {
  const [name, platform, artifact] = argv;
  const load = SERVICES[name];
  if (!load || !["android", "ios"].includes(platform) || !artifact) {
    throw new Error(
      `Usage: node run.cjs <${Object.keys(SERVICES).join("|")}> <android|ios> <artifact>`
    );
  }
  const native = readJson(path.join(__dirname, "..", "native.json"));
  if (!native) throw new Error("native.json is missing; build the app from Saltcorn.");
  const build = {
    projectDir: process.cwd(),
    platform,
    artifact,
    native,
    env: process.env,
    log: (line) => console.log(line),
  };
  const service = load();
  // The server stops waiting (a restart, the target's timeout): the cloud
  // build goes on, and the pending file lets the next build pick it up.
  for (const signal of ["SIGTERM", "SIGINT"]) {
    process.on(signal, () => {
      if (build.onStop) build.onStop();
      console.log(`Stopped waiting. The ${service.label} build goes on; build again to pick it up.`);
      process.exit(1);
    });
  }
  await runBuild(service, name, build);
}

if (require.main === module) {
  main(process.argv.slice(2)).catch((e) => {
    console.error(e.message);
    process.exit(1);
  });
}

module.exports = { runBuild, SERVICES };
