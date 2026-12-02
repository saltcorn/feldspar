// **Identity** (TODO-web-analytics decision 2, WA2.5): who a page view is counted as.
//
// - **By cookie**, where the visitor's regime and choice allow it: the visitor id the server keeps
//   in its visitor cookie (WA1.7), stored on the row, and as its `identity` an HMAC of it under
//   the module's permanent key, so that what reports group by is not the cookie's value.
// - **Cookieless**, otherwise: a SHA-256 of the day's salt, the client's address and its user
//   agent (with `fingerprinting: extended`, also its languages, time zone and screen width). It sets
//   nothing, and a new salt each day (UTC) means a visitor is never linked across days.
//
// The key and the salts are rows of `vc_salts` (`day` "key", or `YYYY-MM-DD`), made the first time
// they are needed; the service (WA2.9) makes tomorrow's ahead of midnight and deletes old ones.

"use strict";

const crypto = require("node:crypto");

/** The `vc_salts` day of the permanent key. */
const KEY_DAY = "key";

/** A day, as `vc_salts` names it: `YYYY-MM-DD` in UTC. */
const dayOf = (ms) => new Date(ms).toISOString().slice(0, 10);

/** The salts and the key this worker has read: they never change once made. */
const known = new Map();

/** The secret `vc_salts` holds for `day`, made if there is none. Two beacons making the same day's
 * at once both end up with the one that was stored first: `day` is unique. */
async function secretFor(db, day) {
  if (known.has(day)) return known.get(day);
  let row = await db.vc_salts.where({ day }).first();
  if (!row) {
    try {
      await db.vc_salts.insert({ day, salt: crypto.randomBytes(32).toString("hex") });
    } catch (_) {
      // Another beacon made it first.
    }
    row = await db.vc_salts.where({ day }).first();
    if (!row) throw new Error(`the salt for ${day} could neither be read nor made`);
  }
  if (known.size > 16) known.clear();
  known.set(day, row.salt);
  return row.salt;
}

/** A visitor id's identity: an HMAC under the permanent key, 32 hex digits. */
async function cookieIdentity(db, visitor) {
  const key = await secretFor(db, KEY_DAY);
  return crypto.createHmac("sha256", key).update(`visitor:${visitor}`).digest("hex").slice(0, 32);
}

/** What a cookieless identity is made of, beyond the salt. */
function traits({ ip, headers, tz, width }, fingerprinting) {
  const parts = [ip || "", String((headers || {})["user-agent"] || "")];
  if (fingerprinting === "extended") {
    parts.push(String((headers || {})["accept-language"] || ""), String(tz || ""), String(width || ""));
  }
  return parts.join("\n");
}

/** A cookieless identity on the day of `ms`, 32 hex digits. */
async function cookielessIdentity(db, request, fingerprinting, ms) {
  const salt = await secretFor(db, dayOf(ms));
  return crypto.createHash("sha256").update(`${salt}\n${traits(request, fingerprinting)}`).digest("hex").slice(0, 32);
}

/** Forget the salts this worker has read: for tests, whose databases come and go under one worker. */
const forgetSecrets = () => known.clear();

/** A new random id, 32 hex digits: sessions. */
const newId = () => crypto.randomBytes(16).toString("hex");

module.exports = { KEY_DAY, dayOf, secretFor, cookieIdentity, cookielessIdentity, newId, forgetSecrets };
