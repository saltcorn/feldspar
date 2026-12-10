"use strict";
// Expo Application Services (EAS Build) as a build service for run.cjs: the
// project is uploaded and built in Expo's cloud, Android and iOS alike, so an
// iOS app needs no Mac here.
//
// What it uses, all from the target's environment (the module's settings):
// - EXPO_TOKEN: an Expo access token.
// - FELDSPAR_EAS_ACCOUNT: the Expo account the app's EAS project belongs to
//   (blank: the token's own account).
// - FELDSPAR_KEYSTORE_PASSWORD: an Android release signed with the app's own
//   keystore; without one, EAS makes a keystore and keeps it.
// - FELDSPAR_ASC_* and FELDSPAR_APPLE_TEAM_ID: the App Store Connect API key
//   EAS signs an iOS app with, making its certificate and profile itself.
//
// What it writes into the project:
// - `eas-project.json`: the EAS project the app is linked to, made on its first
//   build. `app.config.js` reads it; it is the project's, to commit.
// - `eas.json`: the `feldspar` build profile, from the app's settings. Other
//   profiles in it are left alone.
// - For starting the build only: `credentials.json` (the app's own Android
//   keystore), and `native.json` without the signing the local builds do.

const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawn } = require("child_process");
const { Readable } = require("stream");
const { pipeline } = require("stream/promises");

/** The EAS CLI, by major version, run through npx. */
const EAS_CLI = "eas-cli@28";

/** Expo's API, as the CLI uses it, for linking the project. */
const EXPO_API = "https://api.expo.dev/graphql";

/** The build profile in `eas.json` the builds use. */
const PROFILE = "feldspar";

const PROJECT_FILE = "eas-project.json";

/** What `app.config.js` needs to name the EAS project, for a project created
 * before EAS builds existed. */
const APP_CONFIG_HINT = `app.config.js does not read ${PROJECT_FILE}, which EAS needs to find the app's \
EAS project. Projects created before EAS builds were supported need these lines in app.config.js: \
above module.exports,

const easProjectFile = path.join(__dirname, "${PROJECT_FILE}");
const easProject = fs.existsSync(easProjectFile) ? JSON.parse(fs.readFileSync(easProjectFile, "utf8")) : null;

and in the object module.exports returns, after \`slug\`,

...(easProject ? { owner: easProject.owner, extra: { eas: { projectId: easProject.projectId } } } : {}),`;

const STATES = {
  NEW: "queued",
  IN_QUEUE: "queued",
  IN_PROGRESS: "running",
  FINISHED: "succeeded",
  ERRORED: "failed",
  PENDING_CANCEL: "canceled",
  CANCELED: "canceled",
};

const readJson = (file) => (fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")) : null);
const writeJson = (file, value) => fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);

/** The .p8 key as a PEM file's text, whatever the line breaks became when it
 * was pasted into the settings. */
function pem(key) {
  const body = String(key || "")
    .replace(/-----[A-Z ]+-----/g, "")
    .replace(/\s+/g, "");
  return `-----BEGIN PRIVATE KEY-----\n${body.match(/.{1,64}/g).join("\n")}\n-----END PRIVATE KEY-----\n`;
}

/** The `feldspar` profile for `platform`, from the app's settings. */
function profileFor(native, platform) {
  if (platform === "ios") return { ios: { credentialsSource: "remote" } };
  const aab = native.packageFormat === "aab";
  if (native.buildType === "debug") {
    return {
      android: { gradleCommand: aab ? ":app:bundleDebug" : ":app:assembleDebug", withoutCredentials: true },
    };
  }
  return {
    android: {
      buildType: aab ? "app-bundle" : "apk",
      credentialsSource: native.signing ? "local" : "remote",
    },
  };
}

/** The app's slug, which names its EAS project: from `app.config.js`, which
 * the project may have changed, else `package.json`. */
function slugOf(projectDir) {
  try {
    const exported = require(path.join(projectDir, "app.config.js"));
    const config = typeof exported === "function" ? exported({ config: {} }) : exported;
    if (config && config.slug) return config.slug;
  } catch {
    // Fall back to the package name, which the scaffold makes the same.
  }
  const pkg = readJson(path.join(projectDir, "package.json"));
  if (pkg && pkg.name) return pkg.name;
  throw new Error("Could not tell the app's slug from app.config.js or package.json.");
}

/** Run the EAS CLI in the project: its stdout, with its stderr in the log. */
function runCli(args, { cwd, env, log }) {
  return new Promise((resolve, reject) => {
    const child = spawn("npx", ["--yes", EAS_CLI, ...args], { cwd, env, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let tail = "";
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      const text = String(chunk);
      tail = (tail + text).slice(-4000);
      for (const line of text.split("\n")) if (line.trim()) log(line);
    });
    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) resolve(stdout);
      else reject(new Error(`eas ${args[0]} failed (exit ${code}): ${tail.trim().split("\n").slice(-5).join(" ")}`));
    });
  });
}

/** One call to Expo's GraphQL API. Throws its first error, with its code. */
async function expoGraphql(query, variables, token) {
  const response = await fetch(EXPO_API, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
    body: JSON.stringify({ query, variables }),
  });
  const body = await response.json().catch(() => null);
  if (body && body.errors && body.errors.length) {
    const error = new Error(`Expo: ${body.errors[0].message}`);
    error.code = body.errors[0].extensions && body.errors[0].extensions.errorCode;
    throw error;
  }
  if (!response.ok || !body) throw new Error(`Expo answered ${response.status}.`);
  return body.data;
}

/** Save a download to `file`. */
async function fetchToFile(url, file) {
  const response = await fetch(url);
  if (!response.ok || !response.body) throw new Error(`downloading ${url} answered ${response.status}`);
  await pipeline(Readable.fromWeb(response.body), fs.createWriteStream(file));
}

const ACCOUNTS = `query { meActor { __typename accounts { id name } ... on UserActor { primaryAccount { id name } } } }`;
const APP_BY_NAME = `query ($fullName: String!) { app { byFullName(fullName: $fullName) { id } } }`;
const CREATE_APP = `mutation ($appInput: AppInput!) { app { createApp(appInput: $appInput) { id } } }`;

/** The EAS service. `cli`, `graphql` and `download` replace the CLI, Expo's
 * API and the download in tests. */
function createEas({ cli = runCli, graphql = expoGraphql, download = fetchToFile } = {}) {
  const token = (env) => {
    if (!env.EXPO_TOKEN) {
      throw new Error("No Expo access token: set it under Settings → Modules → React Native.");
    }
    return env.EXPO_TOKEN;
  };

  /** The app's EAS project, linked on its first build: found by
   * `@account/slug`, or made. */
  async function link(build) {
    const file = path.join(build.projectDir, PROJECT_FILE);
    const known = readJson(file);
    if (known && known.projectId) return known;
    const slug = slugOf(build.projectDir);
    const { meActor } = await graphql(ACCOUNTS, {}, token(build.env));
    const wanted = String(build.env.FELDSPAR_EAS_ACCOUNT || "").trim();
    const accounts = (meActor && meActor.accounts) || [];
    const account = wanted
      ? accounts.find((a) => a.name === wanted)
      : (meActor && meActor.primaryAccount) || (accounts.length === 1 ? accounts[0] : null);
    if (!account) {
      throw new Error(
        wanted
          ? `The Expo token has no access to the account "${wanted}".`
          : `The Expo token has access to several accounts (${accounts.map((a) => a.name).join(", ")}); ` +
              "name the one to use under Settings → Modules → React Native."
      );
    }
    let projectId = null;
    try {
      const { app } = await graphql(APP_BY_NAME, { fullName: `@${account.name}/${slug}` }, token(build.env));
      projectId = app.byFullName.id;
    } catch (e) {
      if (e.code !== "EXPERIENCE_NOT_FOUND") throw e;
    }
    if (projectId) {
      build.log(`Linked the app to its EAS project @${account.name}/${slug}.`);
    } else {
      const { app } = await graphql(
        CREATE_APP,
        { appInput: { accountId: account.id, projectName: slug } },
        token(build.env)
      );
      projectId = app.createApp.id;
      build.log(`Created the EAS project @${account.name}/${slug}.`);
    }
    const project = { projectId, owner: account.name, slug };
    writeJson(file, project);
    return project;
  }

  /** The environment the CLI runs with, and what to remove once it is done. */
  function cliEnv(build) {
    const env = { ...build.env, EXPO_TOKEN: token(build.env), EAS_NO_VCS: "1" };
    for (const name of Object.keys(env)) if (name.startsWith("FELDSPAR_")) delete env[name];
    return env;
  }

  return {
    label: "Expo EAS",

    async prepare(build) {
      const { projectDir, native, platform, env } = build;
      token(env);
      const ownKeystore = platform === "android" && native.buildType !== "debug" && Boolean(native.signing);
      if (ownKeystore && !env.FELDSPAR_KEYSTORE_PASSWORD) {
        throw new Error("Signing with your own keystore needs its password; set it in the Android app settings.");
      }
      const ascKey = platform === "ios" && Boolean(env.FELDSPAR_ASC_KEY);
      if (ascKey && !env.FELDSPAR_APPLE_TEAM_ID) {
        throw new Error("EAS signs iOS apps for an Apple team: set its team ID under Settings → Modules → React Native.");
      }
      const appConfig = path.join(projectDir, "app.config.js");
      if (!fs.existsSync(appConfig)) {
        throw new Error(
          "The project has no app.config.js, so it is not an Expo project: it was probably created " +
            "with another framework. Create a React Native application to build its apps."
        );
      }
      if (!fs.readFileSync(appConfig, "utf8").includes(PROJECT_FILE)) {
        throw new Error(APP_CONFIG_HINT);
      }
      const project = await link(build);
      build.project = project;

      const easJson = path.join(projectDir, "eas.json");
      const eas = readJson(easJson) || {};
      eas.cli = { appVersionSource: "local", ...eas.cli };
      eas.build = { ...eas.build, [PROFILE]: profileFor(native, platform) };
      writeJson(easJson, eas);

      // Undone once the build has started: these are for the upload only.
      const undo = [];
      const nativeFile = path.join(projectDir, "src", "feldspar", "native.json");
      const nativeText = fs.readFileSync(nativeFile, "utf8");
      // EAS signs the app itself; the signing app.config.js adds for a local
      // build would ask for a password the cloud does not have.
      writeJson(nativeFile, { ...native, signing: null });
      undo.push(() => fs.writeFileSync(nativeFile, nativeText));

      build.cliEnv = cliEnv(build);
      if (ownKeystore) {
        const password = env.FELDSPAR_KEYSTORE_PASSWORD;
        const credentialsFile = path.join(projectDir, "credentials.json");
        const before = fs.existsSync(credentialsFile) ? fs.readFileSync(credentialsFile, "utf8") : null;
        writeJson(credentialsFile, {
          ...(before ? JSON.parse(before) : {}),
          android: {
            keystore: {
              keystorePath: native.signing.keystore,
              keystorePassword: password,
              keyAlias: native.signing.alias,
              keyPassword: password,
            },
          },
        });
        undo.push(() =>
          before === null ? fs.rmSync(credentialsFile, { force: true }) : fs.writeFileSync(credentialsFile, before)
        );
      }
      if (ascKey) {
        const keyDir = fs.mkdtempSync(path.join(os.tmpdir(), "feldspar-asc-"));
        const keyFile = path.join(keyDir, "AuthKey.p8");
        fs.writeFileSync(keyFile, pem(env.FELDSPAR_ASC_KEY), { mode: 0o600 });
        Object.assign(build.cliEnv, {
          EXPO_ASC_API_KEY_PATH: keyFile,
          EXPO_ASC_KEY_ID: String(env.FELDSPAR_ASC_KEY_ID || "").trim(),
          EXPO_ASC_ISSUER_ID: String(env.FELDSPAR_ASC_ISSUER_ID || "").trim(),
          EXPO_APPLE_TEAM_ID: String(env.FELDSPAR_APPLE_TEAM_ID).trim(),
        });
        undo.push(() => fs.rmSync(keyDir, { recursive: true, force: true }));
      }
      // Synchronous, so run.cjs can still call it when the server stops it.
      return () => {
        for (const step of undo.reverse()) step();
      };
    },

    async start(build) {
      const out = await cli(
        ["build", "--platform", build.platform, "--profile", PROFILE, "--non-interactive", "--no-wait", "--json"],
        { cwd: build.projectDir, env: build.cliEnv, log: build.log }
      );
      const builds = JSON.parse(out);
      const started = Array.isArray(builds) ? builds[0] : builds;
      if (!started || !started.id) throw new Error("EAS started no build.");
      const { owner, slug } = build.project;
      return { id: started.id, url: `https://expo.dev/accounts/${owner}/projects/${slug}/builds/${started.id}` };
    },

    async poll(build, id) {
      const env = build.cliEnv || cliEnv(build);
      const out = await cli(["build:view", id, "--json"], { cwd: build.projectDir, env, log: build.log });
      const view = JSON.parse(out);
      const artifacts = view.artifacts || {};
      return {
        state: STATES[view.status] || "running",
        message: view.error && view.error.message,
        artifactUrl: artifacts.applicationArchiveUrl || artifacts.buildUrl || null,
      };
    },

    download(build, url, file) {
      return download(url, file);
    },
  };
}

module.exports = createEas();
module.exports.createEas = createEas;
module.exports.profileFor = profileFor;
module.exports.PROFILE = PROFILE;
