// The client's people (GA16.2, GA16.5): which tables they read and through what, and what the
// service launches makes of their approvals and comments in the portal. The formula language's own
// reading of a rule (that it grants a client's people their client's rows and nobody else's) is
// core's, tested there with Meta ads' rules of the same shape (`ownership_enforcement.rs`,
// `rls_policies.rs`). Here: each rule reaches the client by the table's own keys, and, followed
// over a fixture of two clients the way core follows it, gives each person their own client's rows
// only.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { NOW, M, C, setup } from "./launch-fixture.mjs";

const require = createRequire(import.meta.url);
const { tables, CLIENT_TABLES, membersOf } = require("../tables.js");
const launches = require("../launches.js");

const byName = Object.fromEntries(tables.map((t) => [t.name, t]));
const iso = (ms) => new Date(ms).toISOString();

test("the tables about a client's ads are read by its people, through keys that lead to the client; nothing else is theirs", () => {
  for (const [name, path] of Object.entries(CLIENT_TABLES)) {
    const table = byName[name];
    assert.ok(table, name);
    assert.equal(table.ownership, membersOf(path), name);
    assert.deepEqual([table.min_role_read, table.min_role_write], [1, 1], `${name}: everyone else is an admin, and only an admin writes`);
    // Each link is a key of the table it is on, and the last one leads to the clients.
    let at = table;
    for (const link of path.split("Ⱶ").filter(Boolean)) {
      const field = at.fields.find((f) => f.name === link);
      assert.ok(field && field.references, `${name}: ${link} is a key of ${at.name}`);
      at = byName[field.references];
    }
    assert.equal(at.name, "ga_clients", `${name} reaches the client`);
  }
  assert.equal(membersOf("clientⱵ"), "_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)");
  // A person reads their own memberships, and the reviews of their client's launches; adds a
  // comment, and an approval only when they may approve.
  assert.equal(byName.ga_client_users.ownership, "_read && member === user.id");
  const rule = byName.ga_launch_reviews.ownership;
  assert.match(rule, /^launchⱵclientⱵga_client_usersↃclient\.some\(u => u\.member === user\.id && /);
  assert.match(rule, /_insert && by === user\.id && \(kind === "comment" \|\| u\.may_approve === true\)/);
  assert.doesNotMatch(rule, /_update|_delete|_write/, "a review is never changed or deleted by the client's people");
  // Nothing else is theirs: not the connections and their credentials, the accounts, the change
  // log, the requests, the keyword ideas or the history.
  const theirs = new Set([...Object.keys(CLIENT_TABLES), "ga_client_users", "ga_launch_reviews"]);
  for (const table of tables) if (!theirs.has(table.name)) assert.equal(table.ownership, undefined, `${table.name} is the admins' alone`);
  for (const secret of ["ga_connections", "ga_accounts", "ga_changes", "ga_requests"]) assert.ok(!theirs.has(secret), secret);
});

/** Whether `user` reads `row` of `table` by its rule, followed as core follows a read rule's keys and its Ↄ relation. */
async function reads(db, table, row, user) {
  const rule = byName[table].ownership;
  if (rule === "_read && member === user.id") return row.member === user.id;
  const m = /^_read && ((?:\w+Ⱶ)*)ga_client_usersↃclient\.some\(u => u\.member === user\.id\)$/.exec(rule);
  assert.ok(m, `${table}: a rule of the shape this test follows`);
  let at = row;
  let name = table;
  for (const link of m[1].split("Ⱶ").filter(Boolean)) {
    const field = byName[name].fields.find((f) => f.name === link);
    at = at[link] === null || at[link] === undefined ? null : await db[field.references].where({ id: at[link] }).first();
    name = field.references;
    if (!at) return false;
  }
  return (await db.ga_client_users.where({ client: at.id }).rows()).some((u) => u.member === user.id);
}

test("followed over two clients' rows, a client's person reads their own client's, and nothing of the other's", async (t) => {
  const s = await setup(t);
  const { db } = s;
  const at = (account) => ({ account: account.id, customer_id: account.customer_id });
  // Each client: a campaign, an ad, an asset group, an asset and its link, results, a landing page,
  // a picture and a video, a launch with its parts, and an alert.
  const rowsOf = async (client, account, k) => {
    const campaign = await db.ga_campaigns.insert({ ...at(account), resource_name: `${C}/campaigns/${k}1`, name: `Campaign ${k}`, status: "ENABLED" });
    const asset = await db.ga_assets.insert({ ...at(account), resource_name: `${C}/assets/${k}2`, type: "IMAGE", image_url: `https://tpc.googlesyndication.com/simgad/${k}` });
    const launch = k === "a" ? s.launch : await db.ga_launches.insert({ name: `Launch ${k}`, client: client.id, account: account.id, type: "search" });
    const group = k === "a" ? s.group : await db.ga_launch_groups.insert({ launch: launch.id, name: "G" });
    return {
      ga_clients: client,
      ga_campaigns: campaign,
      ga_ads: await db.ga_ads.insert({ ...at(account), resource_name: `${C}/adGroupAds/${k}3`, campaign: campaign.id, status: "ENABLED" }),
      ga_asset_groups: await db.ga_asset_groups.insert({ ...at(account), resource_name: `${C}/assetGroups/${k}4`, campaign: campaign.id }),
      ga_assets: asset,
      ga_asset_links: await db.ga_asset_links.insert({ ...at(account), resource_name: `${C}/adGroupAdAssetViews/${k}5`, asset: asset.id, field_type: "MARKETING_IMAGE" }),
      ga_daily: await db.ga_daily.insert({ platform: "google", client: client.id, account: account.id, day: "2026-12-08", row_key: `d${k}`, level: "ad" }),
      ga_periods: await db.ga_periods.insert({ period: "week", starts: "2026-11-30", ends: "2026-12-06", group_key: `client ${client.id}`, level: "client", client: client.id, currency: "GBP", spend: 12.5 }),
      ga_landing_pages: await db.ga_landing_pages.insert({ object_key: `ad ${k}`, client: client.id, account: account.id, address: `https://www.example.com/${k}` }),
      ga_media: await db.ga_media.insert({ name: `Picture ${k}`, kind: "picture", client: client.id }),
      ga_videos: await db.ga_videos.insert({ youtube_id: `aaaaaaaaaa${k}`, name: `Video ${k}`, client: client.id }),
      ga_launches: launch,
      ga_launch_groups: group,
      ga_launch_ads: await db.ga_launch_ads.insert({ launch: launch.id, group: group.id, name: "Ad" }),
      ga_launch_keywords: await db.ga_launch_keywords.insert({ launch: launch.id, group: group.id, text: "bread" }),
      ga_launch_assets: await db.ga_launch_assets.insert({ launch: launch.id, kind: "callout", text: "Hi" }),
      ga_alerts: await db.ga_alerts.insert({ client: client.id, kind: "pacing", object: k, message: "Fast", raised_at: iso(NOW) }),
    };
  };
  const a = await rowsOf(s.client, s.account, "a");
  const b = await rowsOf(s.other, s.otherAccount, "b");
  assert.deepEqual(Object.keys(a).sort(), Object.keys(CLIENT_TABLES).sort(), "a row of every table the portal reads");
  const ann = { id: 501 };
  const ben = { id: 502 };
  const nobody = { id: 503 };
  await db.ga_client_users.insert({ member: ann.id, client: s.client.id, email: "ann@www.example.com" });
  await db.ga_client_users.insert({ member: ben.id, client: s.other.id, email: "ben@www.example.com" });
  for (const table of Object.keys(CLIENT_TABLES)) {
    assert.deepEqual(
      [await reads(db, table, a[table], ann), await reads(db, table, b[table], ann), await reads(db, table, b[table], ben), await reads(db, table, a[table], ben)],
      [true, false, true, false],
      table,
    );
    assert.equal(await reads(db, table, a[table], nobody), false, `${table}: a user who is nobody's reads nothing`);
  }
  // The agency's own picture (no client) is not a client's to read.
  assert.equal(await reads(db, "ga_media", await db.ga_media.insert({ name: "Ours", kind: "picture" }), ann), false);
  const mine = await db.ga_client_users.where({ member: ann.id }).first();
  assert.deepEqual([await reads(db, "ga_client_users", mine, ann), await reads(db, "ga_client_users", mine, ben)], [true, false]);
});

/** The fixture with the client approving in the portal, and three people: one who may approve, one who may not, and another client's. */
async function people(t) {
  const s = await setup(t);
  await s.db.ga_clients.where({ id: s.client.id }).update({ client_approves: true });
  const approver = await s.db.ga_client_users.insert({ member: 501, client: s.client.id, email: "cleo@www.example.com", may_approve: true });
  const viewer = await s.db.ga_client_users.insert({ member: 502, client: s.client.id, email: "vic@www.example.com" });
  const outsider = await s.db.ga_client_users.insert({ member: 503, client: s.other.id, email: "otto@www.example.com", may_approve: true });
  await s.run();
  const version = (await s.get("ga_launches", s.launch.id)).version;
  const review = async (by, kind, extra = {}) => await s.db.ga_launch_reviews.insert({ launch: s.launch.id, kind, by: by.member, version, at: new Date(NOW).toISOString(), ...extra });
  return { ...s, approver, viewer, outsider, version, review };
}

test("the launch's version is what the portal shows and an approval names; a review wakes the service", async (t) => {
  const s = await people(t);
  assert.match(s.version, /^[0-9a-f]{16,}$/);
  await s.db.ga_launches.where({ id: s.launch.id }).update({ name: "Winter bread, again" });
  await s.run(NOW + 6 * 60 * 1000);
  assert.notEqual((await s.get("ga_launches", s.launch.id)).version, s.version);
  // A new review is work for the service; one it has taken is not.
  assert.equal(launches.heard(s.context, "ga_launch_reviews", { row: { id: 1, launch: s.launch.id, status: "new" } }), true);
  assert.equal(launches.heard(s.context, "ga_launch_reviews", { row: { id: 1, launch: s.launch.id, status: "done" } }), false);
});

test("a comment is kept, with the person's email, and approves nothing", async (t) => {
  const s = await people(t);
  const c = await s.review(s.viewer, "comment", { text: "Can the headline say Christmas?" });
  await s.run();
  const row = await s.get("ga_launch_reviews", c.id);
  assert.deepEqual([row.status, row.by_email, row.problem], ["done", "vic@www.example.com", null]);
  assert.equal((await s.get("ga_launches", s.launch.id)).status, "draft");
});

test("an approval in the portal needs the client's setting, a person who may approve, and the version shown", async (t) => {
  const s = await people(t);
  const refusedFor = async (by, extra, problem) => {
    const r = await s.review(by, "approve", extra);
    await s.run();
    const row = await s.get("ga_launch_reviews", r.id);
    assert.equal(row.status, "refused", problem.source);
    assert.match(row.problem, problem);
    assert.equal((await s.get("ga_launches", s.launch.id)).status, "draft");
  };
  await refusedFor(s.viewer, {}, /who may approve/);
  await refusedFor(s.outsider, {}, /Only the client's people/);
  await refusedFor({ member: 999 }, {}, /Only the client's people/);
  await refusedFor(s.approver, { version: "0123456789abcdef0123" }, /changed since it was shown/);
  await refusedFor(s.approver, { version: null }, /names the version/);
  await refusedFor(s.approver, { kind: "turn_on" }, /Not a review/);
  await s.db.ga_clients.where({ id: s.client.id }).update({ client_approves: false });
  await refusedFor(s.approver, {}, /Bakery's launches are approved by the agency/);
  // An error in the launch refuses it too, as it refuses an admin.
  await s.db.ga_clients.where({ id: s.client.id }).update({ client_approves: true });
  await s.db.ga_launches.where({ id: s.launch.id }).update({ daily_budget_micros: 60 * M });
  await s.run(NOW + 6 * 60 * 1000);
  const changed = (await s.get("ga_launches", s.launch.id)).version;
  const r = await s.db.ga_launch_reviews.insert({ launch: s.launch.id, kind: "approve", by: s.approver.member, version: changed, at: new Date(NOW).toISOString() });
  await s.run(NOW + 6 * 60 * 1000);
  assert.match((await s.get("ga_launch_reviews", r.id)).problem, /cannot be approved: The daily budget of 60\.00 GBP is over Bakery's limit/);
  // Nothing was sent to Google.
  assert.deepEqual(s.mutates, []);
});

test("an approval by a person who may approve approves the launch as them, and it is made at Google paused; turning on stays the agency's", async (t) => {
  const s = await people(t);
  const r = await s.review(s.approver, "approve");
  await s.run();
  const row = await s.get("ga_launch_reviews", r.id);
  assert.equal(row.status, "done", row.problem);
  assert.equal(row.by_email, "cleo@www.example.com");
  let launch = await s.get("ga_launches", s.launch.id);
  assert.deepEqual([launch.approved_by, launch.approved_by_email, launch.approved_version], [501, "cleo@www.example.com (in the portal)", s.version]);
  // The same pass made it at Google, paused, named in the change log as the person who approved it.
  for (let i = 0; i < 5 && launch.status !== "published"; i++) {
    await s.run();
    launch = await s.get("ga_launches", s.launch.id);
  }
  assert.equal(launch.status, "published", launch.publish_result);
  const made = s.mutates.flatMap((b) => b.mutateOperations).map((op) => op[Object.keys(op)[0]].create).filter((c) => c && c.status && !c.keyword);
  assert.ok(made.length >= 3);
  for (const c of made) assert.equal(c.status, "PAUSED");
  const changes = await s.db.ga_changes.where({ origin: "module" }).rows();
  assert.ok(changes.length && changes.every((c) => c.who === "cleo@www.example.com (in the portal), who approved the launch"), JSON.stringify(changes.map((c) => c.who)));
  assert.equal(launch.turned_on_at, null);
  assert.equal(launch.turn_on_at, null);
});
