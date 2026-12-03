// **Alerts** (TODO-meta-ads MA2.3, and the table MA9 builds its rules on): what a person should look
// at. One open alert per kind and object: raising it again while it is open changes nothing, and
// when the problem is no longer seen, the alert ends by itself (`resolved_at`). A dismissed alert
// that comes back is raised again, as a new row.

"use strict";

const iso = (ms) => new Date(ms).toISOString();

/** The open alert of `kind` about `object`: not ended, not dismissed. */
async function openAlert(db, kind, object) {
  const rows = await db.ma_alerts.where({ kind, object: String(object), resolved_at: null, dismissed: false }).limit(1).rows();
  return rows[0] || null;
}

/**
 * Raise an alert, unless the same one is open. `alert` is `{ kind, object, message, client,
 * connection, account, details }`. Answers the open row.
 */
async function raise(db, alert, now = Date.now()) {
  const open = await openAlert(db, alert.kind, alert.object);
  if (open) {
    if (open.message !== alert.message) await db.ma_alerts.where({ id: open.id }).update({ message: alert.message, details: alert.details ?? null });
    return open;
  }
  return await db.ma_alerts.insert({
    kind: alert.kind,
    object: String(alert.object),
    message: alert.message,
    details: alert.details ?? null,
    client: alert.client ?? null,
    connection: alert.connection ?? null,
    account: alert.account ?? null,
    raised_at: iso(now),
    dismissed: false,
  });
}

/** End the open alert of `kind` about `object`, if there is one: the problem is gone. */
async function resolve(db, kind, object, now = Date.now()) {
  const open = await openAlert(db, kind, object);
  if (open) await db.ma_alerts.where({ id: open.id }).update({ resolved_at: iso(now) });
}

/** Raise the alert when `problem` is a message, end it when it is not. */
async function keep(db, problem, alert, now = Date.now()) {
  if (problem) return await raise(db, { ...alert, message: problem }, now);
  await resolve(db, alert.kind, alert.object, now);
  return null;
}

module.exports = { raise, resolve, keep };
