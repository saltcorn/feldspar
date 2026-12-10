// **The module's actions** (TODO-google-ads GA11.2, GA11.4–GA11.7): what a trigger runs, and what
// the agency's screen (GA16) will call.
//
// - Approve launch, Turn on launch and Ask for a policy exemption are a person's, as themselves: an
//   admin, or a user of a role the settings name as a spend approver (decision 6). A trigger without
//   such a signed-in user (a schedule, a table event, another role) is refused. They name the launch
//   (`{ launch }`, or the row of `ga_launches` a trigger fired on); the service `launches` then
//   publishes it paused, or turns it on. None of them is ever an agent's tool (decision 12).
// - Pause, Resume, Set budget, Set end, Set target, Add keyword, Add negative and Remove keyword take
//   a resource name (`{ resource_name }`, or the row's) of a campaign, budget, ad group, ad or
//   keyword, and write to Google at once (`running.js`). They are for a person and for a trigger of
//   an application's own rules alike; what could spend more is checked against the client's limits,
//   and every one is in the change log, as the user or the trigger that ran it.
//
// They are a function of the module's settings (`actionsFor(configuration)`): an action's own
// `configuration` is its trigger's.

"use strict";

const { settingsOf } = require("./settings.js");
const publish = require("./publish.js");
const running = require("./running.js");

const opt = (t) => ({ optional: t });

/** Who a change is for, in the change log: the user, or the trigger. */
const whoOf = ({ user, trigger }) => (user && (user.email || user.id) ? String(user.email || user.id) : trigger ? `the trigger ${trigger}` : "a trigger");

const body = (payload) => (payload && typeof payload === "object" && !Array.isArray(payload) ? payload : {});
const launchOf = ({ payload, row }) => body(payload).launch ?? row?.id ?? null;
const resourceOf = ({ payload, row }) => body(payload).resource_name ?? row?.resource_name ?? null;

const TABLES = { ad: "ga_launch_ads", keyword: "ga_launch_keywords", ga_launch_ads: "ga_launch_ads", ga_launch_keywords: "ga_launch_keywords" };

/** The actions. `extra` goes to every connection (tests: `fetch`, `quota`, `sleep`, `now`). */
function actionsFor(configuration, extra = {}) {
  const now = () => (extra.now ? extra.now() : Date.now());
  const settings = () => settingsOf(configuration || {});
  const changed = (what, returns, run) => ({ description: what, payload: { object: returns.payload }, returns: { object: returns.answer }, run });
  return {
    google_ads_approve: {
      description:
        "Approve a Google ads launch as the signed-in admin or spend approver, so the launches service makes it at Google, paused. Refused when the module " +
        "finds an error in it or its brief's landing page is not published yet. A change to it afterwards takes the approval back. Payload: { launch } " +
        "(its id), or run it from a trigger on Google ads launches.",
      payload: { object: { launch: opt("json") } },
      returns: { object: { launch: "int", status: "string", approved_version: "string" } },
      run: async (args) => await publish.approve(args.db, settings(), launchOf(args), args.user, now()),
    },
    google_ads_turn_on: {
      description:
        "Turn on a Google ads launch made at Google (published), as the signed-in admin or spend approver: now, or at a time. The launches service checks " +
        "the client's limits again and sets its ads, ad groups and campaign running. Payload: { launch, at } (at: a time, empty for now).",
      payload: { object: { launch: opt("json"), at: opt("string") } },
      returns: { object: { launch: "int", turn_on_at: "string" } },
      run: async (args) => await publish.requestTurnOn(args.db, settings(), launchOf(args), args.user, body(args.payload).at ?? null, now()),
    },
    google_ads_request_exemption: {
      description:
        "Ask Google for a policy exemption for a launch's ad or keyword that Google refused for a policy it says may be exempted, as the signed-in admin " +
        "or spend approver, with the reason you give. It is sent with the ad or keyword when the launch is next checked or published (approve it again), " +
        "and the change log keeps the reason. Payload: { table: \"ad\" or \"keyword\", id, reason }.",
      payload: { object: { table: opt("string"), id: opt("int"), reason: opt("string") } },
      returns: { object: { table: "string", id: "int", policies: { array: "string" } } },
      run: async (args) => {
        const p = body(args.payload);
        return await publish.requestExemption(args.db, settings(), { table: TABLES[p.table] || p.table, id: p.id, reason: p.reason }, args.user, now());
      },
    },
    google_ads_pause: changed(
      "Pause a Google Ads campaign, ad group, ad or keyword, by its resource name. Logged in Google ads changes. Payload: { resource_name }.",
      { payload: { resource_name: opt("string") }, answer: { resource_name: "string", kind: "string", status: "string" } },
      async (args) => await running.pause(args.db, configuration, resourceOf(args), whoOf(args), extra),
    ),
    google_ads_resume: changed(
      "Resume a paused Google Ads campaign, ad group, ad or keyword, by its resource name, unless its campaign's budget is over the client's limits. " +
        "Logged in Google ads changes. Payload: { resource_name }.",
      { payload: { resource_name: opt("string") }, answer: { resource_name: "string", kind: "string", status: "string" } },
      async (args) => await running.resume(args.db, configuration, resourceOf(args), whoOf(args), extra, now()),
    ),
    google_ads_set_budget: changed(
      "Change a Google Ads campaign's daily budget, by the campaign's or its budget's resource name, in micros, unless it is over the client's limits. " +
        "Payload: { resource_name, amount_micros }.",
      { payload: { resource_name: opt("string"), amount_micros: opt("int") }, answer: { resource_name: "string", budget: "string", amount_micros: "int", before: "int" } },
      async (args) => await running.setBudget(args.db, configuration, resourceOf(args), body(args.payload).amount_micros, whoOf(args), extra, now()),
    ),
    google_ads_set_end: changed(
      "Set a Google Ads campaign's last day, by its resource name (YYYY-MM-DD, the account's day), unless it could then spend more in a month than the " +
        "client's limit. Payload: { resource_name, end_date }.",
      { payload: { resource_name: opt("string"), end_date: opt("string") }, answer: { resource_name: "string", end_date: "string", before: opt("string") } },
      async (args) => await running.setEnd(args.db, configuration, resourceOf(args), body(args.payload).end_date, whoOf(args), extra, now()),
    ),
    google_ads_set_target: changed(
      "Change a Google Ads campaign's own target cost per conversion (in micros) or target return on ad spend (like 4 for 400%), by its resource name. " +
        "Answers a warning when it is past the client's target. Payload: { resource_name, target_cpa_micros } or { resource_name, target_roas }.",
      {
        payload: { resource_name: opt("string"), target_cpa_micros: opt("int"), target_roas: opt("float") },
        answer: { resource_name: "string", target_cpa_micros: opt("int"), target_roas: opt("float"), before: opt("json"), warning: opt("string") },
      },
      async (args) => await running.setTarget(args.db, configuration, resourceOf(args), body(args.payload), whoOf(args), extra, now()),
    ),
    google_ads_add_keyword: changed(
      "Add a keyword to a Google Ads ad group, by the ad group's resource name, unless its campaign is over the client's limits; or a search term " +
        "(a row of Google ads search terms) as a keyword of its ad group. Answers a warning for another client's brand term. Payload: { parent, text, " +
        "match_type } or { search_term, match_type }.",
      { payload: { parent: opt("string"), text: opt("string"), match_type: opt("string"), search_term: opt("int") }, answer: { resource_name: "string", parent: "string", text: "string", match_type: "string", warnings: { array: "string" } } },
      async (args) => await running.addKeyword(args.db, configuration, { ...body(args.payload), negative: false }, whoOf(args), extra, now()),
    ),
    google_ads_add_negative: changed(
      "Add a negative keyword to a Google Ads ad group or campaign, by its resource name, or a search term (a row of Google ads search terms) as a " +
        "negative of its ad group, or of its campaign with level campaign. Payload: { parent, text, match_type } or { search_term, level, match_type }.",
      { payload: { parent: opt("string"), text: opt("string"), match_type: opt("string"), search_term: opt("int"), level: opt("string") }, answer: { resource_name: "string", parent: "string", text: "string", match_type: "string" } },
      async (args) => await running.addKeyword(args.db, configuration, { ...body(args.payload), negative: true }, whoOf(args), extra, now()),
    ),
    google_ads_remove_keyword: changed(
      "Remove a Google Ads keyword or negative keyword, by its resource name. Logged in Google ads changes with what it was. Payload: { resource_name }.",
      { payload: { resource_name: opt("string") }, answer: { resource_name: "string", removed: "bool" } },
      async (args) => await running.removeKeyword(args.db, configuration, resourceOf(args), whoOf(args), extra, now()),
    ),
  };
}

module.exports = { actionsFor, whoOf };
