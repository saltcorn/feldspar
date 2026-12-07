// **Alerts** (TODO-google-ads GA3.3, copied from Meta ads; GA13's rules raise theirs here too): what
// a person should look at. One open alert per kind and object: raising it again while it is open
// changes nothing, and when the problem is no longer seen, the alert ends by itself
// (`resolved_at`). A dismissed alert stays dismissed while the problem is still seen (raising it
// again changes nothing), and ends when the problem goes like any other; if the problem comes back
// after that, it is raised again, as a new row.

"use strict";

const iso = (ms) => new Date(ms).toISOString();

/** The alert of `kind` about `object` that has not ended, dismissed or not. */
async function openAlert(db, kind, object) {
  const rows = await db.ga_alerts.where({ kind, object: String(object), resolved_at: null }).orderBy("id", "desc").limit(1).rows();
  return rows[0] || null;
}

/**
 * Raise an alert, unless the same one is open (or was dismissed and has not ended). `alert` is `{ kind, object, message, client,
 * connection, account, details }`. Answers the open row.
 */
async function raise(db, alert, now = Date.now()) {
  const open = await openAlert(db, alert.kind, alert.object);
  if (open) {
    if (open.dismissed) return open;
    if (open.message !== alert.message) await db.ga_alerts.where({ id: open.id }).update({ message: alert.message, details: alert.details ?? null });
    return open;
  }
  return await db.ga_alerts.insert({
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

/** End the alert of `kind` about `object` that has not ended, if there is one: the problem is
 * gone. A dismissed one ends too, so the problem coming back is a new alert. */
async function resolve(db, kind, object, now = Date.now()) {
  const open = await openAlert(db, kind, object);
  if (open) await db.ga_alerts.where({ id: open.id }).update({ resolved_at: iso(now) });
}

/** Raise the alert when `problem` is a message, end it when it is not. */
async function keep(db, problem, alert, now = Date.now()) {
  if (problem) return await raise(db, { ...alert, message: problem }, now);
  await resolve(db, alert.kind, alert.object, now);
  return null;
}

module.exports = { raise, resolve, keep };
