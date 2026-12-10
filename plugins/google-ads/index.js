// **Google ads** — the module `@saltcorn/feldspar-google-ads` (TODO-google-ads.md): Google Search
// and Display ads run by an agency for its clients, from the marketing instance. Developed here,
// and moved to its own repository before anything is merged (GA18), so nothing in it imports from
// this repository or from Meta ads.
//
// The parts:
// - `settings.js`: the module's settings — the Google Ads API's address and version, the Cloud
//   project's access level, the manager account, the OAuth fallback's client, the roles that may
//   approve spending, and the Marketing module's tables it reads.
// - `gads.js`: the Google Ads API client (GA2): sign-in with a service account's key or a refresh
//   token, GAQL reads, writes through the change log, Google's errors, retries; `gaql.js` writes the
//   queries and reads the rows; `quota.js` counts the Cloud project's operations.
// - `tables.js`: the module's tables — clients, connections, the Google Ads accounts they reach,
//   and alerts.
// - `connections.js`: the service `health` (GA3): each connection signed in and its accounts listed
//   daily, the client accounts' status, auto-tagging and billing read, and each problem written to
//   its row and raised as an alert (`alerts.js`).
// - `mirror.js`, `history.js` and `sync.js`: the service `sync` (GA4): each client account's
//   campaigns, ad groups, ads, assets, keywords, negatives, conversion actions, labels and Google's
//   recommendations kept in tables, its changes read every quarter of an hour and all of it daily,
//   and Google's change history of what was changed outside the module.
// - `insights.js`: the service `insights` (GA5): what each client account's ads, asset groups,
//   campaigns, keywords and search terms cost and did, by day, read hourly, read again daily while
//   Google may still add late conversions, and fetched back for a new account.
// - `daily.js`: results next to spend (GA12), built by the service `insights` after each pass: each
//   ad's or asset group's cost beside Visits' visits and sales by day (`ga_daily`, in the shape every
//   ads module shares), by week and month (`ga_periods`), and its landing page (`ga_landing_pages`).
// - `media.js`, `probe.js`, `checks.js` and `changes.js`: the service `media` (GA6): the media
//   library's pictures and logos checked against Google's specifications and uploaded as image
//   assets, through the change log (`ga_changes`, the module's own writes); YouTube videos by id;
//   imports from an account's assets and a brief's images.
// - `tracking.js`: the service `tracking` (GA7): whether each account is tagged for Visits
//   (auto-tagging, final URL suffixes, tracking templates), which conversion actions each campaign
//   bids on and when they last received one, the stage to bid on, and the fixes a person asks for.
// - `launches.js`: the service `launches` (GA8): new Search campaigns as drafts (`ga_launches` and
//   its ad groups, ads, keywords and assets), checked by the module whenever they change (Google's
//   limits, the client's spending limits, another client's brand terms) and with Google
//   (`validateOnly`) when asked, Google's objections and policy findings written on the rows.
// - `publish.js`, `running.js` and `actions.js` (GA11): a launch approved by a person (an admin or a
//   spend approver), made at Google paused by the service `launches`, and turned on by a person;
//   policy exemptions a person asks for; and changes to what runs (pause, resume, budget, end,
//   targets, keywords), each logged and checked against the client's limits, as actions for people
//   and triggers.
// - `rules.js` and `guidance.js`: the service `guidance` (GA13): built-in rules over the mirror and
//   the results (`ga_rules`, per client or for all), raising alerts that suggest and never act, new
//   alerts emailed through a trigger the settings name, and a weekly summary per client
//   (`ga_summaries`).
// - `planning.js` (GA14): keyword ideas, keyword forecasts and reach forecasts, asked for in
//   `ga_keyword_searches` and answered by the service `launches`, each client's ideas kept in
//   `ga_keyword_ideas`.
// - `agents.js` (GA15): three agent skills: reading the clients, campaigns, ads, keywords, search
//   terms, results, alerts, recommendations and launches; drafting launches (`drafts.js`), never
//   publishing; and an admin's at the console, turning on, pausing, resuming, budgets, ends and
//   negatives, which the service `launches` makes (`requests.js`), since an agent's tools have no
//   credentials. What Google and the clients wrote reaches an agent marked (`outside.js`).
// - `screens.js` and `screen.js` (GA16.1): the agency's admin screen, *Google ads* — clients and
//   their accounts and people, tracking and conversion actions, the media library, the launch
//   builder, search terms with Add and Exclude, recommendations, alerts, the change log — and the
//   routes it calls, none of which calls Google.
// - `portal.js` (GA16.2, GA16.3): approvals and comments from the client portal, taken by the
//   service `launches`; `portal-project.js` writes the portal's starting project into an
//   application and builds it. A client's people read their client's rows by the tables' read
//   rules (`tables.js`).

"use strict";

const { configuration_workflow, reads } = require("./settings.js");
const { tablesFor } = require("./tables.js");
const agents = require("./agents.js");
const screens = require("./screens.js");

module.exports = {
  sc_plugin_api_version: 1,
  // The tables, with a column for each conversion action the settings keep as one.
  tables: (configuration) => tablesFor(configuration),
  configuration_workflow,
  // The settings, for the agent skills, which are not given them (v1's place for a module's state).
  onLoad: (configuration) => agents.configure(configuration),
  // The Marketing module's tables (decision 7), read-only, admitted by the server only because
  // the saved settings name them.
  reads,
  // Approving, turning on, policy exemptions, and changes to what runs (GA11).
  actions: (configuration) => require("./actions.js").actionsFor(configuration),
  // Reading, drafting, and an admin's changes to what runs (GA15).
  agent_skills: agents.skills,
  // The agency's screen (GA16.1), opened from the module's card, and the routes it calls; one of them
  // writes the client portal into an application (GA16.3).
  routes: screens.routes,
  admin_screens: screens.admin_screens,
  // The pictures Google keeps for an ad and YouTube's thumbnails, which the client portal shows: an
  // application switches this on in its settings (GA16.4). The module itself never fetches them.
  csp: {
    pictures: {
      description: "The pictures and logos Google keeps for an ad, and YouTube videos' thumbnails, as the client portal shows a running ad's parts",
      sources: { "img-src": ["https://tpc.googlesyndication.com", "https://i.ytimg.com"] },
    },
  },
  services: {
    health: {
      description:
        "Signs in with each Google connection daily, lists the Google Ads accounts it reaches (under the manager accounts too), and reads each client account's status, auto-tagging and billing, raising an alert for each problem",
      start: (ctx) => require("./connections.js").start(ctx),
    },
    sync: {
      description:
        "Keeps each client account's campaigns, budgets, ad groups, ads with Google's policy review, assets, keywords, negatives, conversion actions, labels and recommendations in tables, reading its changes every quarter of an hour (hourly at Explorer access) and all of it daily, and keeps Google's history of changes made outside the module",
      start: (ctx) => require("./sync.js").start(ctx),
    },
    insights: {
      description:
        "Keeps what each client account's ads, Performance Max asset groups, campaigns (with impression share), keywords (with the day's quality score) and search terms cost and did, by day: yesterday and today hourly (every three hours at Explorer access), the days late conversions may change again daily, and a new account's history fetched a week at a time; after each pass it puts each ad's cost beside the visits and sales the Marketing module counted, by day, week and month, and checks the landing page each ad sends to",
      start: (ctx) => require("./insights.js").start(ctx),
    },
    media: {
      description:
        "Checks each picture and logo of the media library against Google's specifications, uploads it to the accounts asked for as an image asset (using the asset Google already has of the same picture), keeps YouTube videos by id, and brings in an account's image and video assets or a brief's images",
      start: (ctx) => require("./media.js").start(ctx),
    },
    tracking: {
      description:
        "Checks each client account's tagging for Visits daily and after each whole read (auto-tagging, the final URL suffix of the account, campaigns, ads and asset groups, tracking templates) and which conversion actions each campaign bids on and when each last received one, suggests the stage to bid on, raising an alert for each problem, and sets auto-tagging or a suffix when a person asks (ga_tracking_fixes), logged",
      start: (ctx) => require("./tracking.js").start(ctx),
    },
    launches: {
      description:
        "Checks each draft launch (a new Search, Display, Performance Max or Demand Gen campaign with its ad groups or asset groups, ads, keywords, targeting and assets) whenever it changes: Google's limits on ads and keywords, the client's daily and monthly spending limits, the account's currency and tagging, the schedule, a conversion action to bid on, and keywords that are another client's brand. When Check with Google is ticked, it uploads the launch's pictures to the account and sends everything with validateOnly, which makes nothing, writing Google's objections and policy findings on the rows. Once a person approves a launch, it makes it at Google, paused, in parts, going on where it stopped after a failure without making anything twice; it turns a launch on when a person asks, checking the client's limits again, and marks a live launch past its last day ended. It also answers targeting searches and keyword searches: keyword ideas, kept per client, keyword forecasts of a Search launch and reach forecasts of a Demand Gen launch, from Google's Keyword Planner and reach planner (Basic access or better); makes the changes to what runs that an admin asked an agent at the console or the Google ads screen for (ga_requests), as the admin's, within the client's limits, refusing one not made within an hour; and takes the client portal's approvals and comments (ga_launch_reviews), approving a launch as the client's person only when the client approves in the portal, the person may approve, and the launch is as they were shown it",
      start: (ctx) => require("./launches.js").start(ctx),
    },
    guidance: {
      description:
        "Runs the rules of ga_rules every quarter of an hour over the mirror and the results: budget-limited campaigns that convert below the client's target, impression share lost to rank, keywords with a low quality score that spend, disapproved or limited ads, clicks without conversions, search terms worth adding or excluding, poor ad strength, cost per conversion above target, pacing against the monthly limit, campaigns spending nothing, auto-applied recommendations, landing pages not live while their ads run, and the API version near its end. Each raises an alert that suggests and never acts, naming the action that would. New alerts are emailed together, at most once a minute, through the trigger the settings name, and each client's week is summed up on Monday in ga_summaries",
      start: (ctx) => require("./guidance.js").start(ctx),
    },
  },
};
