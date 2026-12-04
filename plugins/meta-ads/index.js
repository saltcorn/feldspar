// **Meta ads** — the module `@feldspar/meta-ads` (TODO-meta-ads.md): Facebook and Instagram ads
// run by an agency for its clients, from the marketing instance. Developed here, and moved to its
// own repository before anything is merged (MA13), so nothing in it imports from this repository.
//
// The parts:
// - `settings.js`: the module's settings — the Graph API's address and version, the agency's Meta
//   app, the Marketing module's tables it reads, and the trigger that emails alerts.
// - `graph.js`: the Graph API client (MA1), carried over from Saltcorn 1's module: a connection per
//   access token, signed calls, Meta's errors, retries, batches, and writes through the change log.
// - `ratelimit.js`: Meta's usage headers, per ad account, shared by every call on the worker.
// - `creatives.js`: what an ad says and what it is made of, as v1 worked it out.
// - `common.js`: Meta's values as rows (the query for a kind of object, flattening, numbers).
// - `tables.js`: the module's tables — clients, connections, ad accounts, pages and the like, alerts,
//   the mirror of campaigns, ad sets, ads and creatives, the history, the media library and the
//   change log.
// - `connections.js`: the service `health` (MA2): each connection's token checked and renewed, and
//   the ad accounts, pages, Instagram accounts and datasets it reaches listed, daily.
// - `alerts.js`: raising and ending alerts.
// - `sync.js`: the service `sync` (MA3): the campaigns, ad sets, ads and creatives of every ad
//   account with a client, mirrored in tables, with what Meta no longer has marked so.
// - `insights.js`: the performance history (MA4), read by the same service: what each ad cost and
//   did by day, and by week split by audience, placement and device.
// - `daily.js`: results next to spend (MA8), written by the same service: each ad's spend beside
//   the visits, conversions and revenue the Marketing module's results count from it, by day, week
//   and month, and the brief and landing page each ad sends people to.
// - `media.js`: the service `media` (MA5): the media library's pictures and films checked
//   (`probe.js` says what a file is, `checks.js` holds Meta's specifications), uploaded to ad
//   accounts, followed through Meta's processing, and brought in from accounts and briefs.
// - `changes.js`: the change log every write to Meta goes through (MA7.1).
// - `launches.js`: the service `launches` (MA6): new campaigns, ad sets and ads as drafts, checked
//   against the client's limits and the brief's landing page, and with Meta (`validate_only`, with
//   previews); `targeting.js` searches Meta's interests and locations and estimates an audience.
// - `publish.js` (MA7): approving a launch, publishing it paused (resuming a publish that stopped
//   part way without making anything twice), turning it on, and Meta's review of its ads.
// - `rules.js` and `guidance.js`: the service `guidance` (MA9): built-in rules over the mirror, the
//   history and the results, raising alerts, which are emailed through a trigger the agency names,
//   with a weekly summary of each client. Rules suggest; they never act.
// - `running.js` (MA7.5): pausing, resuming, budgets and ends of what runs, checked against the
//   client's limits; `actions.js` holds the actions that call it and `publish.js`.
// - `agents.js` (MA10): three agent skills — reading the clients, campaigns, results, alerts and
//   launches; drafting launches; and, for an admin at the console only, turning on, pausing,
//   resuming, budgets and ends, which the launches service makes (`requests.js`), since an agent's
//   tools never see a token. What Meta and the clients wrote reaches an agent marked as text from
//   outside (`outside.js`). Saving a launch's parts is `drafts.js`'s, the agent's and the screen's.
// - `screens.js` and `screen.js` (MA11.1): the agency's admin screen — clients and their people,
//   the media library, the launch builder, alerts, the change log — and the routes it calls.
// - `portal.js` (MA11.2, MA11.3): approvals and comments from the client portal, taken by the
//   launches service; `portal-project.js` writes the portal's starting project into an
//   application and builds it. A client's people read their client's rows by the tables' read
//   rules (`tables.js`).

"use strict";

const { configuration_workflow, reads } = require("./settings.js");
const { tables } = require("./tables.js");
const agents = require("./agents.js");
const screens = require("./screens.js");

module.exports = {
  sc_plugin_api_version: 1,
  tables,
  configuration_workflow,
  // The settings, for the agent skills, which are not given them (v1's place for a module's state).
  onLoad: (configuration) => agents.configure(configuration),
  // Agents (MA10): reading, drafting, and (an admin's at the console) managing what runs.
  agent_skills: agents.skills,
  // The Marketing module's tables (decision 5), read-only, admitted by the server only because
  // the saved settings name them.
  reads,
  // Approving, turning on, and changes to what runs (MA7), for an admin and for triggers.
  actions: (configuration) => require("./actions.js").actionsFor(configuration),
  // The agency's screen (MA11.1), opened from the module's card, and the routes it calls; one of
  // them writes the client portal into an application (MA11.3).
  routes: screens.routes,
  admin_screens: screens.admin_screens,
  // Meta's previews of an ad are frames of www.facebook.com showing pictures from Meta's CDN: an
  // application that shows them (the client portal) switches this on in its settings (MA11.4).
  csp: {
    previews: {
      description: "Meta's previews of an ad, framed from www.facebook.com with pictures from Meta's CDN, as the client portal shows them",
      sources: { "frame-src": ["https://www.facebook.com"], "img-src": ["https://*.fbcdn.net"] },
    },
  },
  services: {
    health: {
      description: "Checks each Meta connection's token daily, renews a person's, and lists the ad accounts, pages and datasets it reaches",
      start: (ctx) => require("./connections.js").start(ctx),
    },
    sync: {
      description: "Keeps the campaigns, ad sets, ads and creatives of each ad account with a client in tables (changes every quarter of an hour, everything daily), what each ad cost and did by day, that beside the visits and sales the Marketing module counted from each ad, by day, week and month, and the landing page each ad sends people to",
      start: (ctx) => require("./sync.js").start(ctx),
    },
    media: {
      description: "Checks the media library's pictures and films against Meta's specifications, uploads them to ad accounts when asked, follows Meta's processing of films, and brings in an ad account's or a brief's",
      start: (ctx) => require("./media.js").start(ctx),
    },
    launches: {
      description: "Checks each draft launch against its client's limits and its brief's landing page as it changes, checks it with Meta when asked (creating nothing), publishes an approved launch paused, turns one on when an admin asks, watches Meta's review of its ads, and answers targeting searches",
      start: (ctx) => require("./launches.js").start(ctx),
    },
    guidance: {
      description: "Runs the rules over the mirror, the results and the landing pages every quarter of an hour, raising alerts (an ad people are tired of, a client spending too fast, a campaign spending nothing, a cost per result above target, limited learning, a refused ad, a landing page that is not live), emails new ones through the trigger the settings name, and writes each client's weekly summary",
      start: (ctx) => require("./guidance.js").start(ctx),
    },
  },
};
