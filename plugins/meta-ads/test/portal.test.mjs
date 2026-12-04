// The client's people (TODO-meta-ads MA11.2, MA11.5): which tables they read and through what, and
// what the launches service makes of their approvals and comments in the portal. That a read rule
// grants a client's people their client's rows and nobody else's is the formula language's,
// tested in core with the same rules (`ownership_enforcement.rs`, `rls_policies.rs`); here, that
// each rule reaches the client by the table's own keys.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { T0, setup } from "./launch-fixture.mjs";

const require = createRequire(import.meta.url);
const { tables, CLIENT_TABLES, membersOf } = require("../tables.js");

const byName = Object.fromEntries(tables.map((t) => [t.name, t]));

/** Meta, making what it is sent. */
const META = [
  [(r) => r.method === "POST" && /^\/v27\.0\/act_111\/(campaigns|adsets|adcreatives|ads)$/.test(r.path) && !r.form?.execution_options, (() => {
    let n = 0;
    return () => ({ id: `12020000000000000${++n}`.slice(-18) });
  })()],
];

test("the tables about a client's ads are read by its people, through keys that lead to the client", () => {
  for (const [name, path] of Object.entries(CLIENT_TABLES)) {
    const table = byName[name];
    assert.ok(table, name);
    assert.equal(table.ownership, membersOf(path), name);
    assert.equal(table.min_role_read, 1, `${name}: everyone else is an admin`);
    assert.equal(table.min_role_write, 1, `${name}: only an admin writes`);
    // Each link is a key of the table it is on, and the last one leads to the clients.
    let at = table;
    for (const link of path.split("Ⱶ").filter(Boolean)) {
      const field = at.fields.find((f) => f.name === link);
      assert.ok(field && field.references, `${name}: ${link} is a key of ${at.name}`);
      at = byName[field.references];
    }
    assert.equal(at.name, "ma_clients", `${name} reaches the client`);
  }
  assert.equal(membersOf("clientⱵ"), "_read && clientⱵma_client_usersↃclient.some(u => u.member === user.id)");
  // A person reads their own memberships, and the reviews of their client's launches; adds a
  // comment, and an approval only when they may approve.
  assert.equal(byName.ma_client_users.ownership, "_read && member === user.id");
  const rule = byName.ma_launch_reviews.ownership;
  assert.match(rule, /^launchⱵclientⱵma_client_usersↃclient\.some\(u => u\.member === user\.id && /);
  assert.match(rule, /_insert && by === user\.id && \(kind === "comment" \|\| u\.may_approve === true\)/);
  assert.doesNotMatch(rule, /_update|_delete|_write/, "a review is never changed or deleted by the client's people");
  // Nothing else is theirs: not the connections and their tokens, the accounts, the change log or
  // the history.
  const theirs = new Set([...Object.keys(CLIENT_TABLES), "ma_client_users", "ma_launch_reviews"]);
  for (const table of tables) if (!theirs.has(table.name)) assert.equal(table.ownership, undefined, `${table.name} is the admins' alone`);
});

/** The fixture with the client approving in the portal, and three of its people. */
async function people(t) {
  const s = await setup(t, { routes: META });
  await s.uploaded();
  await s.db.ma_clients.where({ id: s.client.id }).update({ client_approves: true });
  const approver = await s.db.ma_client_users.insert({ member: 501, client: s.client.id, email: "cleo@client.example", may_approve: true });
  const viewer = await s.db.ma_client_users.insert({ member: 502, client: s.client.id, email: "vic@client.example" });
  const outsider = await s.db.ma_client_users.insert({ member: 503, client: s.other.id, email: "otto@other.example", may_approve: true });
  await s.run();
  const version = (await s.get("ma_launches", s.launch.id)).version;
  const review = async (by, kind, extra = {}) => await s.db.ma_launch_reviews.insert({ launch: s.launch.id, kind, by: by.member, version, at: new Date(T0).toISOString(), ...extra });
  return { ...s, approver, viewer, outsider, version, review };
}

test("the launch's version is what the portal shows and an approval names", async (t) => {
  const s = await people(t);
  assert.match(s.version, /^[0-9a-f]{16,}$/);
  // A change gives another version.
  await s.db.ma_launches.where({ id: s.launch.id }).update({ name: "Spring sale, again" });
  s.changed("ma_launches", { id: s.launch.id });
  await s.run();
  assert.notEqual((await s.get("ma_launches", s.launch.id)).version, s.version);
});

test("a comment is kept, with the person's email", async (t) => {
  const s = await people(t);
  const c = await s.review(s.viewer, "comment", { text: "Can the headline say Easter?" });
  await s.run();
  const row = await s.get("ma_launch_reviews", c.id);
  assert.equal(row.status, "done");
  assert.equal(row.by_email, "vic@client.example");
  assert.equal((await s.get("ma_launches", s.launch.id)).status, "draft", "a comment approves nothing");
});

test("an approval in the portal needs the client's setting, a person who may approve, and the version shown", async (t) => {
  const s = await people(t);
  const refusedFor = async (by, extra, problem) => {
    const r = await s.review(by, "approve", extra);
    await s.run();
    const row = await s.get("ma_launch_reviews", r.id);
    assert.equal(row.status, "refused", problem.source);
    assert.match(row.problem, problem);
    assert.equal((await s.get("ma_launches", s.launch.id)).status, "draft");
  };
  await refusedFor(s.viewer, {}, /who may approve/);
  await refusedFor(s.outsider, {}, /Only the client's people/);
  await refusedFor({ member: 999 }, {}, /Only the client's people/);
  await refusedFor(s.approver, { version: "0123456789abcdef0123" }, /changed since it was shown/);
  await refusedFor(s.approver, { version: null }, /names the version/);
  await s.db.ma_clients.where({ id: s.client.id }).update({ client_approves: false });
  await refusedFor(s.approver, {}, /approved by the agency/);
  // Nothing was sent to Meta.
  assert.deepEqual(s.g.calls.filter((r) => r.method === "POST"), []);
});

test("an approval by a person who may approve approves the launch as them, and it is made at Meta paused", async (t) => {
  const s = await people(t);
  const r = await s.review(s.approver, "approve");
  await s.run();
  const row = await s.get("ma_launch_reviews", r.id);
  assert.equal(row.status, "done", row.problem);
  assert.equal(row.by_email, "cleo@client.example");
  const launch = await s.get("ma_launches", s.launch.id);
  assert.equal(launch.approved_by, 501);
  assert.equal(launch.approved_by_email, "cleo@client.example (in the portal)");
  assert.equal(launch.approved_version, s.version);
  assert.ok(["publishing", "published"].includes(launch.status), launch.status);
  // Made paused, and named in the change log as the person who approved it.
  const made = s.g.calls.filter((r) => r.method === "POST" && /\/(campaigns|adsets|ads)$/.test(r.path));
  assert.ok(made.length >= 3);
  for (const m of made) assert.equal(m.form.status, "PAUSED");
  const changes = await s.db.ma_changes.where({}).rows();
  assert.ok(changes.length && changes.every((c) => /cleo@client\.example \(in the portal\)/.test(c.who)), JSON.stringify(changes.map((c) => c.who)));
  assert.equal(launch.turned_on_at, null, "turning on stays an admin's");
});
