// **What a client's people do in the portal** (TODO-google-ads GA16.2, GA16.3), as Meta ads'
// MA11.3: approving and commenting on a launch, as a row of `ga_launch_reviews`.
//
// The portal is an application whose users are the clients' people. It reads the module's tables
// under their read rules (`tables.js`), and writes one thing: a review of a launch. The table's rule
// lets a person add a comment on a launch of their client, and an approval only with "may approve"
// (`ga_client_users.may_approve`). The service launches (`doReviews`) then checks it all again,
// because a rule decides rows, not what a row asks for:
//
// - a comment is kept as it is, for the agency to read on the launch's screen;
// - an approval approves the launch (`publish.approveAs`) as that person, when the client approves
//   in the portal (`ga_clients.client_approves`), the person still may, and the launch is the
//   version they were shown (`ga_launches.version`). Anything else refuses it, saying why on the row.
//
// Approved by a client's person, a launch goes on as an approver's does: made at Google paused, and
// turned on by an admin or a spend approver. Turning on is never the portal's.

"use strict";

const publish = require("./publish.js");

const iso = (ms) => new Date(ms).toISOString();
const said = (e) => (e && e.message) || String(e);
const ROWS = 1000;

/** The reviews not yet taken, oldest first: approved or refused, and comments kept. */
async function doReviews(db, settings, context, now) {
  const fresh = await db.ga_launch_reviews.where({ status: "new" }).orderBy("id").limit(ROWS).rows();
  const unset = await db.ga_launch_reviews.where({ status: null }).orderBy("id").limit(ROWS).rows();
  for (const review of [...fresh, ...unset].sort((a, b) => a.id - b.id)) {
    if (context.stopped()) return;
    const member = await memberOf(db, review);
    const finish = async (change) =>
      await db.ga_launch_reviews.where({ id: review.id }).update({ by_email: member?.email ?? review.by_email ?? null, done_at: iso(now), ...change });
    try {
      await take(db, settings, review, member, now);
      await finish({ status: "done", problem: null });
    } catch (e) {
      await finish({ status: "refused", problem: said(e) });
    }
  }
}

/** The person's row of the launch's client, or null. */
async function memberOf(db, review) {
  const launch = review.launch !== null ? await db.ga_launches.where({ id: review.launch }).first() : null;
  if (!launch || review.by === null || review.by === undefined) return null;
  return await db.ga_client_users.where({ member: review.by, client: launch.client }).first();
}

/** What a review asks for, done; throws, saying why, for one that may not be. */
async function take(db, settings, review, member, now) {
  if (!member) throw new Error("Only the client's people review its launches");
  if (review.kind === "comment") return;
  if (review.kind !== "approve") throw new Error(`Not a review: ${JSON.stringify(review.kind)}`);
  const launch = await db.ga_launches.where({ id: review.launch }).first();
  const client = await db.ga_clients.where({ id: launch.client }).first();
  if (!client || client.client_approves !== true) throw new Error(`${client ? client.name : "The client"}'s launches are approved by the agency`);
  if (member.may_approve !== true) throw new Error("Only the client's people who may approve approve its launches");
  if (!review.version) throw new Error("An approval names the version of the launch it approves");
  const approver = { id: member.member, email: member.email ? `${member.email} (in the portal)` : `user ${member.member} (in the portal)` };
  await publish.approveAs(db, settings, launch.id, approver, now, review.version);
}

module.exports = { doReviews };
