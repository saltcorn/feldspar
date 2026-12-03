// This file finds the application a route is about and the agent that plans and builds it.
//
// The admin chooses that agent in the application's setting `constructor_agent`, either on the
// application's Development tab or in Plan & build's Settings. The module never creates or
// deletes the agent. It checks that the agent has the Plan & build tools, and adds them only when
// the admin asks.
//
// One agent can plan and build any number of applications. Every run is told which application
// it works for when it starts (`skillContext`), and the `constructor` skill reads it from there.

"use strict";

const { invalid, notFound } = require("../rules/model.js");

/** The application setting naming the agent Plan & build uses. */
const CONSTRUCTOR_AGENT = "constructor_agent";
/** The tools the agent needs: this module's planning skill, and the built-in trait that builds
 * the data model. Neither has settings. */
const CONSTRUCTOR_SKILL = "constructor";
const DATA_MODEL_TRAIT = "data_model";
const REQUIRED_TRAITS = [CONSTRUCTOR_SKILL, DATA_MODEL_TRAIT];
const REACT = "react";

const NEEDS_CONSOLE =
  'the App Constructor runs its agents as an administrator at the console, and this module was not granted that; an admin allows it on the Modules tab ("Agents": console)';

async function requireApp(env, raw) {
  const app = await env.apps.get(raw);
  if (!app) throw notFound(`no application with id ${raw}`);
  return app;
}

/** Refuse an application the constructor cannot build: anything but React. A feature task is
 * the builder agent's, and the other frameworks' builders are not what the prompts are for. */
function requireConstructible(app) {
  if (app.framework !== REACT) {
    throw invalid(
      `the App Constructor builds React applications; \`${app.name}\` uses the \`${app.framework}\` framework`
    );
  }
}

/** The agent `app`'s settings choose for Plan & build, by name, or `null`. */
function chosenAgent(app) {
  const chosen = app.settings && app.settings[CONSTRUCTOR_AGENT];
  return typeof chosen === "string" && chosen.trim() ? chosen.trim() : null;
}

/** The Plan & build tools `agent` lacks, by trait name. */
function missingTools(agent) {
  const has = new Set((agent.traits || []).map((t) => t.trait));
  return REQUIRED_TRAITS.filter((name) => !has.has(name));
}

/** The name of the agent that plans and builds `app`, refused unless one is chosen, exists and
 * has the Plan & build tools. */
async function requireAgent(env, app) {
  const name = chosenAgent(app);
  if (!name)
    throw invalid(
      `no agent is chosen to plan and build \`${app.name}\`; choose one in Plan & build's Settings`
    );
  const agent = await env.agents.get(name);
  if (!agent)
    throw notFound(
      `there is no agent \`${name}\`, which \`${app.name}\`'s settings choose for Plan & build; choose another in Plan & build's Settings`
    );
  const missing = missingTools(agent);
  if (missing.length)
    throw invalid(
      `agent \`${name}\` lacks the Plan & build tools (${missing
        .map((m) => `\`${m}\``)
        .join(", ")}); add them in Plan & build's Settings`
    );
  return name;
}

/** What a run of the agent is told about the application it works for: the `constructor` skill
 * reads it as `run.context` and loads the construction by it. Only the id, so nothing in it goes
 * stale when the application is renamed. */
function skillContext(app) {
  return { application: app.id };
}

/** Plan & build's Settings: the agent chosen, and every agent with the tools it lacks. */
async function agentSettings(env, app) {
  const agents = await env.agents.list();
  return {
    agent: chosenAgent(app),
    agents: agents.map((a) => ({
      id: a.id || null,
      name: a.name,
      description: a.description || "",
      provider: a.provider || "",
      model: a.model || null,
      missing: missingTools(a),
    })),
  };
}

/** Choose `name` as the agent that plans and builds `app`, or none with `null`: the same setting
 * as the application's Development tab. */
async function chooseAgent(env, app, name) {
  const chosen = typeof name === "string" && name.trim() ? name.trim() : null;
  if (chosen && !(await env.agents.get(chosen)))
    throw notFound(`there is no agent \`${chosen}\``);
  return env.apps.setSetting(app.id, CONSTRUCTOR_AGENT, chosen);
}

/** Give the chosen agent the Plan & build tools it lacks, as the admin asked. */
async function addTools(env, app) {
  const name = chosenAgent(app);
  if (!name) throw invalid(`no agent is chosen to plan and build \`${app.name}\``);
  return env.agents.addTraits(
    name,
    REQUIRED_TRAITS.map((trait) => ({ trait, config: {} }))
  );
}

module.exports = {
  CONSTRUCTOR_AGENT,
  CONSTRUCTOR_SKILL,
  DATA_MODEL_TRAIT,
  REQUIRED_TRAITS,
  NEEDS_CONSOLE,
  requireApp,
  requireConstructible,
  chosenAgent,
  missingTools,
  requireAgent,
  skillContext,
  agentSettings,
  chooseAgent,
  addTools,
};
