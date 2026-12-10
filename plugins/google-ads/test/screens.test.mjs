// The agency's screen and its routes (GA16.1), and writing the client portal into an application
// (GA16.3), over the in-memory tables, the fake Google and a fake `apps`. No route calls Google:
// what Google must do is a row or a tick the services take.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { NOW, M, C, setup } from "./launch-fixture.mjs";

const require = createRequire(import.meta.url);
const plugin = require("../index.js");
const agents = require("../agents.js");
const drafts = require("../drafts.js");
const portalProject = require("../portal-project.js");
const { LIMITS } = require("../screens.js");

const ADMIN = { id: 1, email: "anna@agency.example", role_id: 1 };
const STAFF = { id: 2, email: "bob@agency.example", role_id: 40 };

/** A fake application's project and builds, as `req.feldspar.apps` speaks. */
function fakeApps() {
  const files = new Map();
  const builds = [];
  const apps = [
    { id: "a1", name: "Client portal", subdomain: "clients", framework: { name: "react" } },
    { id: "a2", name: "Shop", subdomain: "shop", framework: "none" },
  ];
  return {
    files,
    builds,
    list: async () => apps,
    get: async (ref) => apps.find((a) => a.id === ref || a.subdomain === ref) ?? null,
    read: async (_app, path) => (files.has(path) ? files.get(path) : null),
    write: async (_app, path, text) => void files.set(path, String(text)),
    build: async (app) => (builds.push(app), { state: "running" }),
    waitBuild: async () => ({ state: "succeeded", log: "built" }),
  };
}

/** The params of `url` for a route's pattern, or null. */
function match(pattern, url) {
  const p = pattern.split("/");
  const u = url.split("/");
  if (p.length !== u.length) return null;
  const params = {};
  for (let i = 0; i < p.length; i++) {
    if (p[i].startsWith(":")) params[p[i].slice(1)] = u[i];
    else if (p[i] !== u[i]) return null;
  }
  return params;
}

/** The fixture, with the routes called as `user`. */
async function screen(t) {
  const s = await setup(t);
  agents.configure(s.configuration);
  t.after(() => agents.configure({}));
  const apps = fakeApps();
  const call = async (method, url, { body = {}, query = {}, user = ADMIN } = {}) => {
    const route = plugin.routes.find((r) => r.method === method && match(r.url, url));
    assert.ok(route, `${method} ${url}`);
    let status = 200;
    let sent;
    const headers = {};
    const res = {
      status(code) {
        status = code;
        return res;
      },
      set(k, v) {
        headers[k] = v;
        return res;
      },
      json(v) {
        sent = v;
        return res;
      },
      send(v) {
        sent = v;
        return res;
      },
    };
    await route.callback({ user, params: match(route.url, url), query, body, feldspar: { db: s.db, apps } }, res);
    return { status, body: sent, headers };
  };
  return { ...s, call, apps };
}

test("the screen is the admin's, opened from the card, its script mounts, and no route calls Google", async (t) => {
  assert.deepEqual(plugin.admin_screens, [{ name: "agency", label: "Google ads", script: "/screen.js", scope: "admin" }]);
  const s = await screen(t);
  const script = await s.call("get", "/screen.js", { user: null });
  assert.equal(script.status, 200);
  assert.match(script.headers["content-type"], /javascript/);
  const loaded = await import(`data:text/javascript;base64,${Buffer.from(script.body).toString("base64")}`);
  assert.equal(typeof loaded.mount, "function");
  // Text from outside is never written as HTML.
  assert.doesNotMatch(script.body, /innerHTML|insertAdjacentHTML|outerHTML|document\.write/);
  // Every other route is an admin's: another role, nobody, and a user whose role is spelled `role`.
  for (const user of [STAFF, null, { id: 3, role: 40 }]) assert.equal((await s.call("get", "/state", { user })).status, 403);
  assert.equal((await s.call("get", "/state", { user: { id: 4, role: 1, email: "x@agency.example" } })).status, 200);
  // Every route is a GET that reads or a POST that writes rows: no module file but the services' calls Google.
  for (const r of plugin.routes) assert.ok(["get", "post"].includes(r.method), r.url);
  const source = readFileSync(new URL("../screens.js", import.meta.url), "utf8");
  assert.doesNotMatch(source, /require\("\.\/(gads|running|connections|media)\.js"\)\.(?!youtubeId)/);
  assert.doesNotMatch(source, /require\("\.\/gads\.js"\)|require\("\.\/running\.js"\)/);
});

test("clients: their limits in micros, accounts given a client or hidden, a manager refused, look again; never the credentials", async (t) => {
  const s = await screen(t);
  const state = (await s.call("get", "/state")).body;
  assert.deepEqual(state.clients.map((c) => c.name), ["Bakery", "Florist"]);
  assert.ok(state.connections.length && state.connections.every((c) => !("credentials" in c)), "no key, ever");
  const made = await s.call("post", "/clients", { body: { name: "New Co", currency: "eur", daily_budget_limit_micros: 5 * M, target_roas: "4", client_approves: true } });
  assert.equal(made.status, 200, made.body.error);
  assert.deepEqual([made.body.client.currency, made.body.client.daily_budget_limit_micros, made.body.client.target_roas, made.body.client.client_approves], ["EUR", 5 * M, 4, true]);
  const bad = await s.call("post", "/clients", { body: { id: made.body.client.id, credentials: "x" } });
  assert.equal(bad.status, 400);
  assert.match(bad.body.error, /credentials is not something this screen sets/);
  const found = await s.db.ga_accounts.insert({ customer_id: "5556667778", name: "Found", connection: s.conn.id, reachable: true });
  const given = await s.call("post", "/assign", { body: { account: found.id, client: made.body.client.id } });
  assert.equal(given.body.account.client, made.body.client.id);
  const hidden = await s.call("post", "/assign", { body: { account: found.id, hidden: true } });
  assert.equal(hidden.body.account.hidden, true);
  const manager = await s.db.ga_accounts.insert({ customer_id: "9998887776", name: "MCC", connection: s.conn.id, is_manager: true });
  assert.match((await s.call("post", "/assign", { body: { account: manager.id, client: s.client.id } })).body.error, /is a manager account/);
  assert.equal((await s.call("post", `/connections/${s.conn.id}/look-again`)).status, 200);
  assert.equal((await s.get("ga_connections", s.conn.id)).discover, true);
  assert.equal((await s.call("post", "/connections/999/look-again")).status, 404);
});

test("a client's people are users below admin, added by email, who may or may not approve", async (t) => {
  const s = await screen(t);
  await s.db.users.insert({ email: "cleo@www.example.com", role: 80 });
  await s.db.users.insert({ email: "anna@agency.example", role: 1 });
  const added = await s.call("post", `/clients/${s.client.id}/people`, { body: { email: "cleo@www.example.com", may_approve: true } });
  assert.equal(added.status, 200, added.body.error);
  assert.deepEqual([added.body.person.email, added.body.person.may_approve, added.body.person.client], ["cleo@www.example.com", true, s.client.id]);
  assert.match((await s.call("post", `/clients/${s.client.id}/people`, { body: { email: "anna@agency.example" } })).body.error, /is an admin/);
  assert.equal((await s.call("post", `/clients/${s.client.id}/people`, { body: { email: "who@www.example.com" } })).status, 404);
  const changed = await s.call("post", `/people/${added.body.person.id}`, { body: { may_approve: false } });
  assert.equal(changed.body.person.may_approve, false);
  await s.call("post", `/people/${added.body.person.id}`, { body: { remove: true } });
  assert.equal(await s.db.ga_client_users.where({}).count(), 0);
});

test("tracking: each account's tagging and conversion actions, and a fix asked of the tracking service", async (t) => {
  const s = await screen(t);
  const tr = (await s.call("get", "/tracking", { query: { client: String(s.client.id) } })).body;
  assert.deepEqual(tr.accounts.map((a) => a.customer_id), [s.account.customer_id]);
  assert.deepEqual(tr.accounts[0].actions.map((a) => a.name), ["purchase"]);
  const fix = await s.call("post", "/tracking/fix", { body: { account: s.account.id, auto_tagging: true, set_suffix: true } });
  assert.equal(fix.status, 200, fix.body.error);
  assert.deepEqual([fix.body.fix.status, fix.body.fix.auto_tagging, fix.body.fix.set_suffix, fix.body.fix.requested_by], ["wanted", true, true, ADMIN.id]);
  assert.match((await s.call("post", "/tracking/fix", { body: { account: s.account.id, auto_tagging: false, set_suffix: false } })).body.error, /Say what to fix/);
});

test("the launch builder saves as a person, with the counts' limits; approves, turns on and asks for exemptions as the admin; Check with Google is a tick", async (t) => {
  const s = await screen(t);
  // A new launch and its parts.
  const made = await s.call("post", "/launch/launch", { body: { client: s.client.id, name: "Summer", type: "display", goal: "traffic" } });
  assert.equal(made.status, 200, made.body.error);
  const id = made.body.launch.id;
  assert.deepEqual([made.body.launch.status, made.body.launch.account], ["draft", s.account.id], "the client's only account");
  const group = await s.call("post", "/launch/group", { body: { launch: id, name: "Gardeners" } });
  assert.equal(group.status, 200, group.body.error);
  const ad = await s.call("post", "/launch/ad", { body: { launch: id, group: group.body.group, name: "One", headlines: ["Hi"], long_headline: "Hello there", descriptions: ["Fresh"] } });
  assert.equal(ad.status, 200, ad.body.error);
  const target = await s.call("post", "/launch/target", { body: { launch: id, group: group.body.group, kind: "topic", google_id: "13" } });
  assert.equal(target.status, 200, target.body.error);
  for (const [field, why] of [["status", /approves a launch/], ["approved_by", /approves a launch/], ["check_requested", /asks Google to check/], ["resource_name", /the module and Google write it/]]) {
    const refused = await s.call("post", "/launch/launch", { body: { launch: id, [field]: "x" } });
    assert.equal(refused.status, 400);
    assert.match(refused.body.error, new RegExp(`${field} is not something the launch builder sets: .*${why.source}`));
  }
  const full = (await s.call("get", `/launches/${id}`)).body;
  assert.deepEqual([full.groups.length, full.ads.length, full.targets.length], [1, 1, 1]);
  assert.deepEqual(full.limits, LIMITS.display);
  assert.equal(full.limits.headlines.width, 30);
  assert.equal(full.now.checked, "now");
  assert.ok(full.now.problems.some((p) => p.severity === "error"), "the module's problems, as of now");
  assert.ok(full.briefs.length && full.accounts.length);
  assert.deepEqual((await s.call("get", `/launches/${s.launch.id}`)).body.limits.headlines, { what: "headline", min: 3, max: 15, width: 30, pins: 3 });

  // Check with Google is a tick the service answers.
  await s.call("post", `/launches/${id}/check`);
  assert.equal((await s.get("ga_launches", id)).check_requested, true);
  // The fixture's launch is valid: approved by the admin, as themselves.
  await s.run();
  const approved = await s.call("post", `/launches/${s.launch.id}/approve`);
  assert.equal(approved.status, 200, approved.body.error);
  let launch = await s.get("ga_launches", s.launch.id);
  assert.deepEqual([launch.status, launch.approved_by, launch.approved_by_email], ["approved", ADMIN.id, ADMIN.email]);
  assert.equal((await s.call("post", `/launches/${s.launch.id}/approve`, { user: STAFF })).status, 403);
  // A person may change an approved launch, which the service sends back to draft; an agent may not.
  const edited = await s.call("post", "/launch/ad", { body: { launch: s.launch.id, ad: s.ad.id, headlines: ["Fresh Sourdough Daily", "Baked Every Morning", { text: "Order Online Now", pin: 1 }] } });
  assert.equal(edited.status, 200, edited.body.error);
  await assert.rejects(drafts.saveLaunch(s.db, { launch: s.launch.id, notes: "x" }), /is approved: an agent changes only drafts/);
  await s.run(NOW + 6 * 60 * 1000);
  launch = await s.get("ga_launches", s.launch.id);
  assert.deepEqual([launch.status, launch.approved_by], ["draft", null]);

  // At Google: not its campaign's settings but its notes, a new ad group, a changed ad; what Google
  // has is paused there rather than removed here.
  await s.db.ga_launches.where({ id: s.launch.id }).update({ status: "published", resource_name: `${C}/campaigns/9` });
  await s.db.ga_launch_ads.where({ id: s.ad.id }).update({ resource_name: `${C}/adGroupAds/7~8` });
  await s.db.ga_launch_keywords.where({ id: s.keyword.id }).update({ resource_name: `${C}/adGroupCriteria/7~9` });
  assert.match((await s.call("post", "/launch/launch", { body: { launch: s.launch.id, daily_budget_micros: 30 * M } })).body.error, /campaign is at Google: change its budget/);
  assert.equal((await s.call("post", "/launch/launch", { body: { launch: s.launch.id, notes: "Dates are fixed" } })).status, 200);
  assert.equal((await s.call("post", "/launch/group", { body: { launch: s.launch.id, name: "Rye" } })).status, 200);
  assert.equal((await s.call("post", "/launch/ad", { body: { launch: s.launch.id, ad: s.ad.id, descriptions: ["Slow-fermented loaves from our ovens.", "Order by 8pm."] } })).status, 200);
  assert.match((await s.call("post", "/launch/remove", { body: { launch: s.launch.id, ad: s.ad.id } })).body.error, /is at Google: pause or remove it there/);
  assert.match((await s.call("post", "/launch/keywords", { body: { launch: s.launch.id, keyword: s.keyword.id, match_type: "EXACT" } })).body.error, /is at Google/);
  // Turning on, as the admin.
  const on = await s.call("post", `/launches/${s.launch.id}/turn-on`, { body: { at: "" } });
  assert.equal(on.status, 200, on.body.error);
  assert.equal((await s.get("ga_launches", s.launch.id)).turn_on_by, ADMIN.id);

  // A policy exemption, for an ad Google refused for a policy it may exempt, with the admin's reason.
  const fresh = await s.db.ga_launch_ads.insert({
    launch: id, group: group.body.group, name: "Two", headlines: ["Hi"],
    google_problems: [{ message: "Trademark", code: "POLICY_FINDING", policy: { key: "TRADEMARKS_IN_AD_TEXT", exemptible: true } }],
  });
  const short = await s.call("post", "/exemption", { body: { table: "ad", id: fresh.id, reason: "ok" } });
  assert.match(short.body.error, /Say why/);
  const asked = await s.call("post", "/exemption", { body: { table: "ad", id: fresh.id, reason: "We are the trademark's owner, and say so." } });
  assert.equal(asked.status, 200, asked.body.error);
  assert.equal((await s.get("ga_launch_ads", fresh.id)).exemption.requested_by_email, ADMIN.email);
  // A comment of the agency's beside the portal's.
  const said = await s.call("post", `/launches/${s.launch.id}/comment`, { body: { text: "Dates are fixed" } });
  assert.deepEqual([said.body.review.kind, said.body.review.status, said.body.review.by_email], ["comment", "done", ADMIN.email]);
  // Nothing here sent anything to Google: what was made was the service's.
  assert.equal(s.mutates.filter((b) => !b.validateOnly).length, 0);
});

test("search terms: added up by words and ad group; Add and Exclude are asked of the service, which makes them as the admin", async (t) => {
  const s = await screen(t);
  const at = { account: s.account.id, customer_id: s.account.customer_id };
  const budget = await s.db.ga_budgets.insert({ ...at, resource_name: `${C}/campaignBudgets/11`, name: "Bread", amount_micros: 20 * M, period: "DAILY", currency: "GBP" });
  const campaign = await s.db.ga_campaigns.insert({
    ...at, resource_name: `${C}/campaigns/21`, name: "Bread", status: "ENABLED", channel_type: "SEARCH", budget: budget.id, budget_resource: budget.resource_name, currency: "GBP",
  });
  const group = await s.db.ga_ad_groups.insert({ ...at, resource_name: `${C}/adGroups/31`, name: "Sourdough", status: "ENABLED", campaign: campaign.id, campaign_resource: campaign.resource_name });
  const day = (n) => new Date(Date.now() - n * 24 * 3600 * 1000).toISOString().slice(0, 10);
  const term = { ...at, client: s.client.id, currency: "GBP", campaign: campaign.id, ad_group: group.id, keyword_text: "sourdough", match_type: "BROAD", status: "NONE" };
  const loaf = await s.db.ga_search_terms.insert({ ...term, day: day(1), search_term: "sourdough loaf", row_key: "t1", cost_micros: 3 * M, clicks: 4, conversions: 1 });
  await s.db.ga_search_terms.insert({ ...term, day: day(2), search_term: "sourdough loaf", row_key: "t2", cost_micros: 2 * M, clicks: 2 });
  const free = await s.db.ga_search_terms.insert({ ...term, day: day(2), search_term: "free sourdough recipe", row_key: "t3", cost_micros: 4 * M, clicks: 5 });
  await s.db.ga_search_terms.insert({ ...term, day: day(200), search_term: "long ago", row_key: "t4", cost_micros: 9 * M });
  const list = (await s.call("get", "/search-terms", { query: { client: String(s.client.id), days: "30" } })).body;
  assert.deepEqual(list.terms.map((x) => [x.search_term, x.cost_micros, x.clicks, x.ad_group_name]), [["sourdough loaf", 5 * M, 6, "Sourdough"], ["free sourdough recipe", 4 * M, 5, "Sourdough"]]);
  const add = await s.call("post", "/search-terms/add", { body: { search_term: loaf.id, match_type: "EXACT" } });
  assert.equal(add.status, 200, add.body.error);
  assert.deepEqual([add.body.request.kind, add.body.request.via, add.body.request.text, add.body.request.resource_name, add.body.request.run], ["add_keyword", "screen", "sourdough loaf", group.resource_name, null]);
  const exclude = await s.call("post", "/search-terms/exclude", { body: { search_term: free.id, level: "campaign" } });
  assert.deepEqual([exclude.body.request.kind, exclude.body.request.match_type, exclude.body.request.resource_name], ["add_negative", "EXACT", campaign.resource_name]);
  assert.equal((await s.call("post", "/search-terms/add", { body: { search_term: loaf.id }, user: STAFF })).status, 403);
  assert.match((await s.call("post", "/search-terms/add", { body: { search_term: loaf.id, match_type: "FUZZY" } })).body.error, /match type is EXACT, PHRASE or BROAD/);
  // Nothing went to Google until the service ran; then each as the admin, without "through an agent".
  assert.equal(s.mutates.length, 0);
  await s.run(Date.now());
  for (const r of [add.body.request, exclude.body.request]) assert.equal((await s.get("ga_requests", r.id)).status, "done", (await s.get("ga_requests", r.id)).problem);
  const ops = s.mutates.flatMap((b) => b.mutateOperations);
  assert.deepEqual(ops.map((op) => Object.keys(op)[0]), ["adGroupCriterionOperation", "campaignCriterionOperation"]);
  assert.deepEqual(ops[0].adGroupCriterionOperation.create.keyword, { text: "sourdough loaf", matchType: "EXACT" });
  assert.equal(ops[0].adGroupCriterionOperation.create.negative, undefined);
  assert.equal(ops[1].campaignCriterionOperation.create.negative, true);
  const changes = await s.db.ga_changes.where({ origin: "module" }).rows();
  assert.deepEqual(changes.map((c) => c.who), [ADMIN.email, ADMIN.email]);
  // The list says what was asked.
  const again = (await s.call("get", "/search-terms", { query: { client: String(s.client.id) } })).body;
  assert.deepEqual(again.requests.map((r) => [r.kind, r.status]).sort(), [["add_keyword", "done"], ["add_negative", "done"]]);
});

test("media: a file uploaded to the library's folder becomes a row; one in use is kept; YouTube videos by address; imports asked for", async (t) => {
  const s = await screen(t);
  assert.match((await s.call("post", "/media", { body: { client: s.client.id, file: "../secrets/x.jpg" } })).body.error, /in the folder media/);
  const made = await s.call("post", "/media", { body: { client: s.client.id, name: "Shop.jpg", file: "media/1700000000-Shop.jpg", kind: "logo" } });
  assert.equal(made.status, 200, made.body.error);
  assert.deepEqual([made.body.media.source, made.body.media.client, made.body.media.kind, made.body.media.checked_file], ["upload", s.client.id, "logo", null]);
  const listed = (await s.call("get", "/media", { query: { client: String(s.client.id) } })).body;
  assert.equal(listed.store, "google-ads-media");
  assert.ok(listed.media.some((m) => m.id === made.body.media.id));
  await s.db.ga_launch_ads.where({ id: s.ad.id }).update({ logos: [made.body.media.id] });
  assert.match((await s.call("post", `/media/${made.body.media.id}/remove`)).body.error, /take it out of them first/);
  await s.db.ga_launch_ads.where({ id: s.ad.id }).update({ logos: null });
  assert.equal((await s.call("post", `/media/${made.body.media.id}/remove`)).status, 200);
  const video = await s.call("post", "/videos", { body: { youtube_id: "https://www.youtube.com/watch?v=dQw4w9WgXcQ", client: s.client.id } });
  assert.equal(video.status, 200, video.body.error);
  assert.equal(video.body.video.youtube_id, "dQw4w9WgXcQ");
  assert.match((await s.call("post", "/videos", { body: { youtube_id: "not a video" } })).body.error, /YouTube video's id/);
  const imp = await s.call("post", "/media/import", { body: { account: s.account.id } });
  assert.deepEqual([imp.body.import.status, imp.body.import.client], ["wanted", s.client.id]);
});

test("recommendations are shown, alerts dismissed, and the change log marks what was made outside the module", async (t) => {
  const s = await screen(t);
  const at = { account: s.account.id, customer_id: s.account.customer_id };
  await s.db.ga_recommendations.insert({ ...at, resource_name: `${C}/recommendations/1`, type: "KEYWORD", impact: { clicks: 3 } });
  await s.db.ga_recommendations.insert({ ...at, resource_name: `${C}/recommendations/2`, type: "TARGET_CPA_OPT_IN", dismissed: true });
  await s.db.ga_accounts.where({ id: s.account.id }).update({ auto_applied_recommendations: ["KEYWORD"] });
  const r = (await s.call("get", "/recommendations", { query: { client: String(s.client.id) } })).body;
  assert.deepEqual(r.recommendations.map((x) => x.type), ["KEYWORD"]);
  assert.deepEqual(r.auto_applied.map((a) => a.customer_id), [s.account.customer_id]);
  const a = await s.db.ga_alerts.insert({ client: s.client.id, kind: "pacing", object: "client 1", message: "Spending fast", raised_at: new Date().toISOString() });
  assert.equal((await s.call("get", "/alerts")).body.alerts.length, 1);
  await s.call("post", `/alerts/${a.id}/dismiss`);
  assert.equal((await s.call("get", "/alerts")).body.alerts.length, 0);
  assert.equal((await s.call("get", "/alerts", { query: { all: "1" } })).body.alerts.length, 1);
  await s.db.ga_changes.insert({ ...at, origin: "module", object: `${C}/campaigns/1`, who: ADMIN.email, changed_at: new Date(NOW).toISOString(), status: "done" });
  await s.db.ga_changes.insert({ ...at, origin: "outside", object: `${C}/campaigns/1`, who: "someone@www.example.com", client_type: "GOOGLE_ADS_WEB_CLIENT", changed_at: new Date(NOW + 1000).toISOString(), event: "e1" });
  assert.deepEqual((await s.call("get", "/changes")).body.changes.map((c) => c.origin), ["outside", "module"]);
  assert.deepEqual((await s.call("get", "/changes", { query: { origin: "outside" } })).body.changes.map((c) => c.who), ["someone@www.example.com"]);
  // The screen marks them: a badge and the row's colour, from the row's origin.
  assert.match(readFileSync(new URL("../screen.js", import.meta.url), "utf8"), /x\.origin === "outside" \? "table-warning"/);
});

test("the portal is written into a React application and built, keeping a file the agency changed", async (t) => {
  const s = await screen(t);
  const status = (await s.call("get", "/portal")).body;
  assert.deepEqual(status.apps.map((a) => a.id), ["a1"], "React applications only");
  // What an application stores to switch the suggestion on is `<package name>:<name>`.
  assert.equal(status.csp, `${JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).name}:pictures`);
  assert.ok(status.tables.includes("ga_launch_reviews"));
  assert.match((await s.call("post", "/portal", { body: { app: "a2" } })).body.error, /not a React application/);
  // The scaffold's routes are replaced the first time.
  s.apps.files.set("src/routes.tsx", "// the scaffold's\n");
  const first = (await s.call("post", "/portal", { body: { app: "a1", build: true } })).body;
  assert.deepEqual(first.written.sort(), [...Object.keys(portalProject.PORTAL_FILES), "src/routes.tsx"].sort());
  assert.deepEqual([first.kept, first.add_routes], [[], null]);
  assert.equal(first.build.state, "succeeded");
  assert.deepEqual(s.apps.builds, ["a1"]);
  for (const [path, text] of Object.entries(portalProject.PORTAL_FILES)) assert.equal(s.apps.files.get(path), text);
  assert.equal(s.apps.files.get("src/routes.tsx"), portalProject.ROUTES_TSX);
  assert.ok(Object.keys(portalProject.PORTAL_FILES).every((p) => p.startsWith("src/google-ads/")), "the module's own folder");
  // The pages read the tables the application is given, through the generated hooks.
  const pages = Object.values(portalProject.PORTAL_FILES).join("\n");
  for (const table of portalProject.PORTAL_TABLES.filter((x) => x !== "ga_launch_reviews")) {
    const hook = `useGa${table.slice(3).replace(/(^|_)([a-z])/g, (_m, _u, c) => c.toUpperCase())}`;
    assert.ok(new RegExp(`\\b${hook}\\b`).test(pages), hook);
  }
  assert.match(pages, /useCreateGaLaunchReviews/);
  // A file the agency changed is kept, and named; written over only when asked.
  s.apps.files.set("src/google-ads/Ads.tsx", "// ours now\n");
  const second = (await s.call("post", "/portal", { body: { app: "a1" } })).body;
  assert.deepEqual(second.kept, ["src/google-ads/Ads.tsx"]);
  assert.equal(s.apps.files.get("src/google-ads/Ads.tsx"), "// ours now\n");
  assert.equal(second.build, null);
  const third = (await s.call("post", "/portal", { body: { app: "a1", overwrite: true } })).body;
  assert.deepEqual(third.kept, []);
  assert.equal(s.apps.files.get("src/google-ads/Ads.tsx"), portalProject.PORTAL_FILES["src/google-ads/Ads.tsx"]);
});

test("beside Meta ads' portal: its routes and files are never touched, and the two lines to add are said", async (t) => {
  const s = await screen(t);
  const META = '// The client portal\'s routes (written by the Meta ads module; yours to change).\nimport Results from "./portal/Results";\n';
  s.apps.files.set("src/routes.tsx", META);
  s.apps.files.set("src/portal/Results.tsx", "// Meta's\n");
  const out = (await s.call("post", "/portal", { body: { app: "a1", overwrite: true } })).body;
  assert.deepEqual(out.kept, ["src/routes.tsx"]);
  assert.deepEqual(out.add_routes, ['import { googleAdsRoutes } from "./google-ads/routes";', "...googleAdsRoutes,"]);
  assert.equal(s.apps.files.get("src/routes.tsx"), META, "even when asked to write over");
  assert.equal(s.apps.files.get("src/portal/Results.tsx"), "// Meta's\n");
  assert.ok([...s.apps.files.keys()].every((p) => p.startsWith("src/google-ads/") || p.startsWith("src/portal/") || p === "src/routes.tsx"));
  // Once the agency adds the lines, the routes are theirs, and no more is asked.
  s.apps.files.set("src/routes.tsx", `${META}import { googleAdsRoutes } from "./google-ads/routes";\n// ...googleAdsRoutes,\n`);
  const again = (await s.call("post", "/portal", { body: { app: "a1" } })).body;
  assert.deepEqual([again.kept, again.add_routes], [["src/routes.tsx"], null]);
  // Google's pages are under their own paths, so they do not take Meta's.
  assert.match(portalProject.PORTAL_FILES["src/google-ads/routes.tsx"], /path: "\/google-ads"/);
  assert.doesNotMatch(portalProject.PORTAL_FILES["src/google-ads/routes.tsx"], /path: "\/"/);
});

test("the portal's pictures are a content-security suggestion of Google's picture host and YouTube's thumbnails, images only", () => {
  assert.deepEqual(plugin.csp, {
    pictures: {
      description: plugin.csp.pictures.description,
      sources: { "img-src": ["https://tpc.googlesyndication.com", "https://i.ytimg.com"] },
    },
  });
  // The portal shows only pictures from those hosts, whatever a row says, and never writes HTML.
  const data = portalProject.PORTAL_FILES["src/google-ads/data.tsx"];
  assert.match(data, /url\.startsWith\("https:\/\/tpc\.googlesyndication\.com\/"\)/);
  assert.match(data, /"https:\/\/i\.ytimg\.com\/vi\/" \+ id/);
  assert.doesNotMatch(Object.values(portalProject.PORTAL_FILES).join("\n"), /dangerouslySetInnerHTML|<iframe/);
  // The manifest asks for the build permission, and its card names the suggestion.
  const manifest = JSON.parse(readFileSync(new URL("../feldspar-module.json", import.meta.url), "utf8"));
  assert.deepEqual(manifest.permissions.apps, ["build"]);
  assert.ok(manifest.supplies.some((l) => l.includes(portalProject.CSP_KEY)));
});
