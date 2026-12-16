// This file finds the application a route is about and the two agents that work on it.
//
// The admin chooses them in the application's settings, either on its Development tab or in Plan
// & build's Settings. The **Plan & build agent** (`constructor_agent`) asks the questions, plans
// the phases and tasks and builds the data model. Its tools work for any application, because
// every run is told which application it works for when it starts (`skillContext`), so one Plan
// & build agent can serve every application. The **Task agent** (`constructor_task_agent`) builds
// the feature tasks. It needs a `coding` trait, whose config names the one application whose
// project it edits, so it belongs to one application: the module compares its `coding` with the
// one the server describes for this application in `app.coding`.
//
// The module checks that each agent has the tools it needs, and adds them only when the admin
// asks. It deletes no agent, and creates one only when the admin presses "Create a Task agent":
// the server then makes the agent the application's framework declares, and the module chooses
// it.

"use strict";

const { invalid, notFound } = require("../rules/model.js");

/** The application setting naming the Plan & build agent. */
const CONSTRUCTOR_AGENT = "constructor_agent";
/** The application setting naming the Task agent. */
const TASK_AGENT = "constructor_task_agent";
/** This module's planning skill and the built-in trait that builds the data model, neither with
 * settings, and the trait that edits an application's code. */
const CONSTRUCTOR_SKILL = "constructor";
const DATA_MODEL_TRAIT = "data_model";
const CODING_TRAIT = "coding";
/** The tools the Plan & build agent needs. */
const REQUIRED_TRAITS = [CONSTRUCTOR_SKILL, DATA_MODEL_TRAIT];
/** The tools the Task agent needs. */
const TASK_TRAITS = [CODING_TRAIT];
/** The frameworks the constructor builds: app projects a Task agent codes, with a typed client
 * for the tables. Not Astro (a website of pages and content), nor frameworks without a project. */
const FRAMEWORKS = ["react", "vue", "react-native"];

const NEEDS_CONSOLE =
  'the App Constructor runs its agents as an administrator at the console, and this module was not granted that; an admin allows it on the Modules tab ("Agents": console)';

async function requireApp(env, raw) {
  const app = await env.apps.get(raw);
  if (!app) throw notFound(`no application with id ${raw}`);
  return app;
}

/** Refuse an application the constructor cannot build: one not in {@link FRAMEWORKS}. */
function requireConstructible(app) {
  if (!FRAMEWORKS.includes(app.framework)) {
    throw invalid(
      `the App Constructor builds React, Vue and React Native applications; \`${app.name}\` uses the \`${app.framework}\` framework`
    );
  }
}

/** The agent named by `app`'s setting `setting`, or `null`. */
function settingOf(app, setting) {
  const chosen = app.settings && app.settings[setting];
  return typeof chosen === "string" && chosen.trim() ? chosen.trim() : null;
}

/** The Plan & build agent `app`'s settings choose, by name, or `null`. */
function chosenAgent(app) {
  return settingOf(app, CONSTRUCTOR_AGENT);
}

/** The Task agent `app`'s settings choose, by name, or `null`. */
function chosenTaskAgent(app) {
  return settingOf(app, TASK_AGENT);
}

/** Of `traits`, the ones `agent` lacks, by trait name. */
function missingTools(agent, traits = REQUIRED_TRAITS) {
  const has = new Set((agent.traits || []).map((t) => t.trait));
  return traits.filter((name) => !has.has(name));
}

/** The application whose project `agent`'s `coding` trait edits, or `null` when it has no
 * `coding` trait or that names none. */
function codingFor(agent) {
  const coding = (agent.traits || []).find((t) => t.trait === CODING_TRAIT);
  const application = coding && coding.config && coding.config.application;
  return typeof application === "string" && application ? application : null;
}

/** The application `app`'s own `coding` trait edits, as the server sets it up. */
function codingOf(app) {
  return (app.coding && app.coding.config && app.coding.config.application) || null;
}

/** Load agent `name`, which `app`'s setting `label` chooses, refused when it is gone. */
async function loadChosen(env, app, name, label) {
  const agent = await env.agents.get(name);
  if (!agent)
    throw notFound(
      `there is no agent \`${name}\`, which \`${app.name}\`'s settings choose as its ${label}; choose another in Plan & build's Settings`
    );
  return agent;
}

/** Refuse `agent` as `label` unless it has `traits`. */
function requireTools(agent, traits, label) {
  const missing = missingTools(agent, traits);
  if (missing.length)
    throw invalid(
      `the ${label} \`${agent.name}\` lacks the tools it needs (${missing
        .map((m) => `\`${m}\``)
        .join(", ")}); add them in Plan & build's Settings`
    );
}

/** The name of the Plan & build agent of `app`, refused unless one is chosen, exists and has the
 * planning tools. */
async function requireAgent(env, app) {
  const name = chosenAgent(app);
  if (!name)
    throw invalid(
      `no Plan & build agent is chosen for \`${app.name}\`; choose one in Plan & build's Settings`
    );
  const agent = await loadChosen(env, app, name, "Plan & build agent");
  requireTools(agent, REQUIRED_TRAITS, "Plan & build agent");
  return name;
}

/** The name of the Task agent of `app`, refused unless one is chosen, exists and has a `coding`
 * trait that edits this application. */
async function requireTaskAgent(env, app) {
  const label = "Task agent";
  const name = chosenTaskAgent(app);
  if (!name)
    throw invalid(
      `no Task agent is chosen for \`${app.name}\`; choose or create one in Plan & build's Settings`
    );
  const agent = await loadChosen(env, app, name, label);
  requireTools(agent, TASK_TRAITS, label);
  const edits = codingFor(agent);
  if (edits !== codingOf(app))
    throw invalid(
      `the ${label} \`${agent.name}\` edits ${
        edits ? `the code of \`${edits}\`` : "no application's code"
      }, not \`${app.name}\`'s; choose or create another in Plan & build's Settings`
    );
  return agent.name;
}

/** What a run of the Plan & build agent is told about the application it works for: the
 * `constructor` skill reads it as `run.context` and loads the construction by it. Only the id,
 * so nothing in it goes stale when the application is renamed. */
function skillContext(app) {
  return { application: app.id };
}

/** Plan & build's Settings: the two agents chosen, the application whose code the Task agent's
 * `coding` trait must edit, and every agent with the planning tools it lacks, whether it has a
 * `coding` trait and the application that edits. */
async function agentSettings(env, app) {
  const agents = await env.agents.list();
  return {
    agent: chosenAgent(app),
    task_agent: chosenTaskAgent(app),
    coding: codingOf(app),
    agents: agents.map((a) => ({
      id: a.id || null,
      name: a.name,
      description: a.description || "",
      provider: a.provider || "",
      model: a.model || null,
      missing: missingTools(a),
      has_coding: missingTools(a, TASK_TRAITS).length === 0,
      coding: codingFor(a),
    })),
  };
}

/** Save `name` in `app`'s setting `setting`, or clear it with `null`: the same setting as the
 * application's Development tab. */
async function saveChoice(env, app, setting, name) {
  const chosen = typeof name === "string" && name.trim() ? name.trim() : null;
  if (chosen && !(await env.agents.get(chosen)))
    throw notFound(`there is no agent \`${chosen}\``);
  return env.apps.setSetting(app.id, setting, chosen);
}

/** Choose `name` as the Plan & build agent of `app`, or none with `null`. */
function chooseAgent(env, app, name) {
  return saveChoice(env, app, CONSTRUCTOR_AGENT, name);
}

/** Choose `name` as the Task agent of `app`, or none with `null`. */
function chooseTaskAgent(env, app, name) {
  return saveChoice(env, app, TASK_AGENT, name);
}

/** Give the chosen Plan & build agent (`which` is `"agent"`) the planning tools, or the chosen
 * Task agent (`"task_agent"`) the `coding` trait that edits this application, as the admin
 * asked. A trait the agent already has is left as it is. */
async function addTools(env, app, which = "agent") {
  const task = which === "task_agent";
  const name = task ? chosenTaskAgent(app) : chosenAgent(app);
  if (!name)
    throw invalid(
      `no ${task ? "Task" : "Plan & build"} agent is chosen for \`${app.name}\``
    );
  if (!task)
    return env.agents.addTraits(
      name,
      REQUIRED_TRAITS.map((trait) => ({ trait, config: {} }))
    );
  if (!app.coding)
    throw invalid(`\`${app.name}\` has no project for an agent to edit`);
  return env.agents.addTraits(name, [app.coding]);
}

/** Create a Task agent for `app` and choose it, as the admin asked: the agent the application's
 * framework declares for building it (its `coding` trait, a prompt about the application), on
 * the installation's default provider and model, under a name the server picks. */
async function createTaskAgent(env, app) {
  const agent = await env.agents.createForApplication(app.id);
  return chooseTaskAgent(env, app, agent.name);
}

module.exports = {
  CONSTRUCTOR_AGENT,
  TASK_AGENT,
  CONSTRUCTOR_SKILL,
  DATA_MODEL_TRAIT,
  CODING_TRAIT,
  REQUIRED_TRAITS,
  TASK_TRAITS,
  FRAMEWORKS,
  NEEDS_CONSOLE,
  requireApp,
  requireConstructible,
  chosenAgent,
  chosenTaskAgent,
  missingTools,
  codingFor,
  codingOf,
  requireAgent,
  requireTaskAgent,
  skillContext,
  agentSettings,
  chooseAgent,
  chooseTaskAgent,
  addTools,
  createTaskAgent,
};
