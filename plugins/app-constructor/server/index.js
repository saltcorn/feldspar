// **App Constructor** — the bundled module `@feldspar/app-constructor` (TODO-app-constructor
// AC13). An application described in a few paragraphs is broken into phases, each phase into
// tasks, and each task is run by an agent the application's settings choose: the Plan & build
// agent (`constructor_agent`) for the data model, and the Task agent (`constructor_task_agent`)
// for features. Before the phases are planned the agent may ask
// clarifying questions and propose mockups; after a phase is built the admin may give feedback,
// planned as follow-up tasks.
//
// The parts, under `server/` (the code the server runs; the screen's source is `ui/`, beside it):
// - `data/`: the database.
//   - `tables.js`: the module's tables, prefixed `ac_`;
//   - `store.js`: every read and write of the tables, over the `db` it is given;
//   - `mutex.js`: the per-construction lock that keeps the store's read-then-write changes whole.
// - `rules/`: pure code, no database.
//   - `model.js`: statuses, what may be saved, what the runner does next;
//   - `messages.js`: what each run is told, and what a task made, read from its runs' transcripts.
// - `agent/`: driving the agents.
//   - `skill.js`: the agent skill `constructor`, the planning tools, for the run's application;
//   - `runner.js`: the service that follows the runs the routes start and runs the constructions;
//   - `state.js`: what the routes and the runner share in this worker (who is busy, who drives).
// - `http/`: the Plan & build screen's routes.
//   - `routes.js`: the route list, the screen's script, and `applicationDeleted`;
//   - `handlers.js`: one handler per route, and which URL runs which;
//   - `agents.js`: the application a route names, and the agent chosen to plan and build it;
//   - `checks.js`: what a handler checks before it changes a construction;
//   - `launch.js`: starting the construction agent's runs from a route;
//   - `json.js`: a construction as the screen reads it.
// - `test/`: the tests of all the above (`npm test` in the module's root).
//
// Beside `server/`: `ui/`, the screen's source, whose `npm run build` writes `screen/ui.cjs`.

"use strict";

const { tables } = require("./data/tables.js");
const { routes, applicationDeleted, CONSTRUCTOR_AGENT } = require("./http/routes.js");
const { ConstructorSkill } = require("./agent/skill.js");
const { TASK_AGENT, REQUIRED_TRAITS, TASK_TRAITS, FRAMEWORKS } = require("./http/agents.js");
const runner = require("./agent/runner.js");

module.exports = {
  sc_plugin_api_version: 1,
  tables,
  agent_skills: [ConstructorSkill],
  routes,
  services: {
    runner: {
      description: "Follows the Plan & build agent's runs and runs each construction's tasks with the Plan & build agent and the Task agent, as the admin who started it",
      start: (ctx) => runner.start(ctx),
    },
  },
  // The settings this module adds to the Development settings of an application it builds: the agent
  // that plans and builds it, and the one that builds its feature tasks. Plan & build's Settings
  // shows and changes the same settings.
  application_settings: [
    {
      name: CONSTRUCTOR_AGENT,
      label: "Plan & build agent",
      kind: "agent",
      frameworks: FRAMEWORKS,
      // Only agents with these are offered; Plan & build's Settings lists every agent and adds them.
      traits: REQUIRED_TRAITS,
      description: "Asks the questions, plans the phases and tasks and builds the data model. One agent can do this for every application. Only agents with the `constructor` skill and the `data_model` trait are listed; Plan & build's Settings can add them.",
    },
    {
      name: TASK_AGENT,
      label: "Task agent",
      kind: "agent",
      frameworks: FRAMEWORKS,
      traits: TASK_TRAITS,
      // A button beside it creates the agent this application's framework declares, and chooses it.
      create: true,
      description: "Builds the feature tasks by editing this application's code. Only agents with the `coding` trait are listed, and their `coding` must edit this application. Set one up by hand on the Agents page, or create one here.",
    },
  ],
  admin_screens: [
    {
      name: "construct",
      label: "Plan & build",
      description: "Describe the application, answer the agent's questions, then review the phases and tasks it plans and have them built.",
      script: "/ui.js",
      scope: "application",
      frameworks: FRAMEWORKS,
    },
  ],
  on_application_deleted: (app, ctx) => applicationDeleted(app, ctx),
};
