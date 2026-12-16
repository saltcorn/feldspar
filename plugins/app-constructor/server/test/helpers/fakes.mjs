// Stand-ins for what the server lends the module — `agents`, `apps`, a route's `req` and `res` —
// so the routes, the skill and the runner are tested without a server. They keep the shapes
// crates/sc-module/src/js/module-host.mjs documents: a run is `{ id, agent, state, live, driven,
// conclusion, answer, error, authority, … }`, an application `{ id, name, subdomain, framework,
// settings, coding }`.

import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const routes = require("../../http/routes.js");
const state = require("../../agent/state.js");
const { Runner } = require("../../agent/runner.js");

const copy = (v) => JSON.parse(JSON.stringify(v));
const tick = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Agents and runs. `script(opts, run)` is what a started run does: it may act (save tasks, as
 * the model's tool call would) and answers how the run ends — `{ answer, conclusion, state,
 * error, messages }`, an answered run by default; a promise it returns keeps the run going until
 * it settles. `authority` is what a started run is lent. */
export function fakeAgents({ script = () => ({ answer: "Done." }), providers, authority = "console" } = {}) {
  const agents = new Map();
  const runs = new Map();
  const started = [];
  /** The applications `createForApplication` made an agent for, by id. */
  const created = [];
  let n = 0;
  const view = (r) => {
    const { done, abort, prompt, on_behalf_of, messages, ...out } = r;
    return copy(out);
  };
  const end = (r, outcome) => {
    if (!r.live) return;
    r.state = outcome.state || "done";
    r.conclusion = outcome.conclusion !== undefined ? outcome.conclusion : r.state === "done" ? "answered" : null;
    r.answer = outcome.answer ?? null;
    r.error = outcome.error ?? null;
    r.messages = outcome.messages || [];
    r.live = false;
    r.driven = false;
  };
  const own = (id) => {
    const r = runs.get(id);
    if (!r) throw new Error(`module \`app-constructor\` started no run ${id}`);
    return r;
  };
  const api = {
    providers: async () => copy(providers || [{ name: "house", default: true, model: "claude-sonnet-4-5" }, { name: "other", default: false, model: "claude-sonnet-4-5" }, { name: "bare", default: false, model: null }]),
    get: async (name) => (agents.has(name) ? copy(agents.get(name)) : null),
    list: async () => copy([...agents.values()].sort((a, b) => a.name.localeCompare(b.name))),
    addTraits: async (name, traits) => {
      const agent = agents.get(name);
      if (!agent) throw new Error(`there is no agent \`${name}\``);
      for (const t of traits) {
        if (!agent.traits.some((has) => has.trait === t.trait)) agent.traits.push(copy(t));
      }
      return copy(agent);
    },
    // The server's agent for building the application: its `coding` trait, under a free name.
    createForApplication: async (id) => {
      let name = "build-crm";
      for (let n = 2; agents.has(name); n++) name = `build-crm-${n}`;
      const agent = { name, provider: "house", model: null, traits: [codingFor("crm")], attributes: {} };
      agents.set(name, agent);
      created.push(id);
      return copy(agent);
    },
    save: async (agent) => {
      const current = agents.get(agent.name) || { name: agent.name, traits: [], model: null, attributes: { module: "app-constructor" } };
      const next = { ...current, ...copy(agent) };
      agents.set(agent.name, next);
      return copy(next);
    },
    remove: async (name) => ({ deleted: agents.delete(name) }),
    start: async (opts) => {
      if (!agents.has(opts.agent)) throw new Error(`there is no agent \`${opts.agent}\``);
      if (opts.on_behalf_of && !runs.has(opts.on_behalf_of)) throw new Error(`module \`app-constructor\` started no run ${opts.on_behalf_of}`);
      n += 1;
      const r = {
        id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`,
        agent: opts.agent,
        description: opts.description || "",
        state: "running",
        live: true,
        driven: true,
        conclusion: null,
        answer: null,
        error: null,
        authority: typeof authority === "function" ? authority(opts) : authority,
        prompt: opts.prompt,
        on_behalf_of: opts.on_behalf_of || null,
        skill_context: opts.skill_context ?? null,
        messages: [],
      };
      const aborted = new Promise((resolve) => (r.abort = resolve));
      const work = Promise.resolve()
        .then(() => script(opts, view(r)))
        .then(
          (outcome) => end(r, outcome || {}),
          (e) => end(r, { state: "failed", error: e.message }),
        );
      r.done = Promise.race([work, aborted]);
      runs.set(r.id, r);
      started.push(r);
      return view(r);
    },
    run: async (id) => view(own(id)),
    messages: async (id) => copy(own(id).messages),
    wait: async (id) => {
      const r = own(id);
      if (r.driven) await Promise.race([r.done, tick(20)]);
      return view(r);
    },
    abort: async (id) => {
      const r = own(id);
      if (r.live) {
        r.state = "aborted";
        r.conclusion = "aborted";
        r.live = false;
        r.driven = false;
        r.abort();
      }
      return view(r);
    },
    drive: async (id) => {
      const r = own(id);
      if (r.live) r.driven = true;
      return view(r);
    },
  };
  return {
    api,
    agents,
    runs,
    started,
    created,
    /** A run as a restart leaves it: live, nothing driving it, its work done once driven on. */
    leave(id, outcome) {
      const r = own(id);
      r.driven = false;
      r.done = new Promise((resolve) => {
        const check = setInterval(() => {
          if (r.driven || !r.live) {
            clearInterval(check);
            end(r, outcome);
            resolve();
          }
        }, 5);
      });
    },
  };
}

/** Applications and their projects. `build` decides each build: `"succeeded"` or `"failed"`.
 * `targets(app)` lists an application's build targets (`apps.targets`' shape), and
 * `targetBuild(target)` decides how a target build ends: `"succeeded"` or `"failed"`. A target
 * build is `running` when started and has ended the first time it is read. */
export function fakeApps(list = [], { build = () => "succeeded", targets = () => [], targetBuild = () => "succeeded" } = {}) {
  const files = new Map();
  const builds = [];
  const targetJobs = [];
  const find = (ref) => list.find((a) => a.id === ref || a.subdomain === ref) || null;
  const api = {
    get: async (ref) => (find(ref) ? copy(find(ref)) : null),
    list: async () => copy(list),
    build: async (ref) => {
      const outcome = build(find(ref));
      builds.push({ app: ref, outcome });
      return { state: "running", log: "", error: null };
    },
    waitBuild: async () => {
      const last = builds[builds.length - 1];
      return last.outcome === "succeeded" ? { state: "succeeded", log: "", error: null } : { state: "failed", log: "", error: "src/App.tsx(3,7): error TS2322" };
    },
    lastBuild: async () => null,
    targets: async (ref) => copy(targets(find(ref))),
    buildTarget: async (ref, target) => {
      const app = find(ref);
      const known = targets(app).find((t) => t.name === target);
      if (!known) throw new Error(`no target ${target}`);
      const job = {
        app: app.id,
        target,
        label: known.label,
        status: "running",
        store: "apps",
        log_path: `${app.subdomain}/build-logs/${target}.log`,
        artifact: null,
        error: null,
        build_host: null,
        started_at: new Date().toISOString(),
        finished_at: null,
      };
      targetJobs.push(job);
      return copy(job);
    },
    targetBuild: async (ref, target) => {
      const app = find(ref);
      const job = targetJobs.filter((j) => j.app === app.id && j.target === target).pop();
      if (!job) return null;
      if (job.status === "running") {
        const outcome = targetBuild(target);
        job.status = outcome;
        job.finished_at = new Date().toISOString();
        if (outcome === "succeeded") job.artifact = `${app.subdomain}/${target}-output/app.${target === "ios" ? "ipa" : "aab"}`;
        else job.error = "Gradle failed";
      }
      return copy(job);
    },
    read: async (ref, p) => files.get(`${find(ref).id}:${p}`) ?? null,
    write: async (ref, p, content) => {
      files.set(`${find(ref).id}:${p}`, String(content));
      return null;
    },
    files: async (ref, dir) => {
      const prefix = `${find(ref).id}:${dir}/`;
      return [...files.keys()]
        .filter((k) => k.startsWith(prefix))
        .map((k) => {
          const p = k.slice(k.indexOf(":") + 1);
          return { name: p.slice(dir.length + 1), path: p, dir: false };
        });
    },
    remove: async (ref, p) => ({ deleted: files.delete(`${find(ref).id}:${p}`) }),
    setSetting: async (ref, name, value) => {
      const app = find(ref);
      if (value === null || value === undefined) delete app.settings[name];
      else app.settings[name] = value;
      return copy(app);
    },
  };
  return { api, files, builds, targetJobs };
}

/** A React application, with the `coding` trait that edits it. */
export function reactApp(subdomain = "crm", extra = {}) {
  return {
    id: globalThis.crypto.randomUUID(),
    name: subdomain.toUpperCase(),
    subdomain,
    description: "",
    framework: "react",
    settings: {},
    coding: codingFor(subdomain),
    ...extra,
  };
}

export const ADMIN = { id: "11111111-1111-4111-8111-111111111111", email: "admin@example.com", role_id: 1 };
export const STAFF = { id: "22222222-2222-4222-8222-222222222222", email: "staff@example.com", role_id: 80 };

/** The params `pattern` binds in `path`, or `null`. */
function bind(pattern, path) {
  const want = pattern.split("/").filter(Boolean);
  const got = path.split("/").filter(Boolean);
  if (want.length !== got.length) return null;
  const params = {};
  for (let i = 0; i < want.length; i++) {
    if (want[i].startsWith(":")) params[want[i].slice(1)] = decodeURIComponent(got[i]);
    else if (want[i] !== got[i]) return null;
  }
  return params;
}

/** What `res` records. */
export function fakeRes() {
  const out = { status: 200, headers: {}, body: undefined };
  const res = {
    out,
    status(code) {
      out.status = code;
      return res;
    },
    set(k, v) {
      out.headers[k.toLowerCase()] = v;
      return res;
    },
    json(v) {
      out.body = copy(v === undefined ? null : v);
      return res;
    },
    send(v) {
      out.body = v;
      return res;
    },
  };
  return res;
}

/** One request to the module's route at `path`, as `user`: `{ status, body }`. */
export async function call(env, method, path, body = {}, user = ADMIN) {
  for (const route of routes.routes) {
    if (route.method !== method.toLowerCase()) continue;
    const params = bind(route.url, path);
    if (!params) continue;
    const res = fakeRes();
    await route.callback({ params, body, user, feldspar: { db: env.db, agents: env.agents.api, apps: env.apps.api } }, res);
    return { status: res.out.status, body: res.out.body, headers: res.out.headers };
  }
  throw new Error(`no route ${method} ${path}`);
}

/** The `coding` trait that edits the application `subdomain`, as the server describes it. */
export function codingFor(subdomain) {
  return { trait: "coding", config: { store: "apps", root: subdomain, application: subdomain } };
}

/** The agent the world's application chooses for Plan & build, with the tools it needs. */
export const PLANNER = "planner";
export const PLAN_TOOLS = [
  { trait: "constructor", config: {} },
  { trait: "data_model", config: {} },
];
/** The world's Task agent, with the `coding` trait that edits `crm`. */
export const CODER = "coder";

/** A world to construct in: a fake db, agents, one React application `crm` with its builder
 * agent and the agent its settings choose for Plan & build (`PLANNER`, unless `app.settings`
 * says otherwise), and a runner over them, as the service would have it. */
export async function world({ script, build, authority, app: extra, targets, targetBuild } = {}) {
  state.reset();
  const { db, tables } = fakeDb();
  const agents = fakeAgents({ script: (opts, run) => (env.script ? env.script(opts, run) : { answer: "Done." }), authority });
  const app = reactApp("crm", { settings: { constructor_agent: PLANNER, constructor_task_agent: CODER }, ...extra });
  const apps = fakeApps([app], {
    build: (a) => (env.build ? env.build(a) : "succeeded"),
    targets: () => env.targets || [],
    targetBuild: (t) => (env.targetBuild ? env.targetBuild(t) : "succeeded"),
  });
  await agents.api.save({ name: PLANNER, provider: "house", traits: copy(PLAN_TOOLS) });
  await agents.api.save({ name: CODER, provider: "house", traits: [codingFor("crm")] });
  const controller = new AbortController();
  const env = { db, tables, agents, apps, app, controller, script, build, targets, targetBuild };
  env.runner = new Runner({ db, agents: agents.api, apps: apps.api, signal: controller.signal, log: { error: () => {}, warn: () => {} }, buildPollMs: 1 });
  env.base = `/applications/${app.id}/construction`;
  /** Let the runner do what there is to do, to the end. */
  env.work = async () => {
    await env.runner.scan({ all: true });
    await env.runner.settled();
  };
  return env;
}
