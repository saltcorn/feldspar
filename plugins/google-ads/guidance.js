// **Guidance** (TODO-google-ads GA13): the service `guidance`, which runs the rules (`rules.js`) over
// what the other services wrote, tells the agency of new alerts, and writes a weekly summary of each
// client. Meta ads' `guidance.js` (MA9) is the model.
//
// - **The rules**, every quarter of an hour, and at once when `ga_rules` changes.
// - **Email** (GA13.3). A module cannot send mail itself, so the module runs a trigger the agency
//   names in the settings (`alert_trigger`), with the email as its payload: `payload.to` (the
//   setting `alert_email`), `payload.subject`, `payload.text`, `payload.html`, and the alerts or the
//   summary as data. A trigger of the `send_email` action whose settings are those templates sends
//   it. New alerts go together, in one email a minute at most, whichever service raised them; an
//   alert whose rule says not to email, that ended or was dismissed before it was sent, or that was
//   raised more than a day before (a trigger named later does not send the old ones) is marked so
//   and not sent. With no trigger named nothing is marked, so naming one later sends the last day's.
// - **Anything else** is a trigger on `ga_alerts`' inserts, which the server fires for a module's
//   rows as for any other: an alert's `details` name the action and resource that would act
//   (GA13.4).
// - **The weekly summary**, per client, on Monday from 06:00 UTC, of the week before (Monday to
//   Sunday): spend, Google's and Visits' conversions, the cost per conversion and the return on ad
//   spend by both, the five campaigns that spent most, and the open alerts. It is a row of
//   `ga_summaries` whether or not a trigger sends it, once the week's days are built (GA12).
//
// Rules suggest; they never act (GA13.4). Nothing here calls Google.

"use strict";

const rules = require("./rules.js");
const { allRows, byColumn, monday, addDays } = require("./daily.js");

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const iso = (ms) => new Date(ms).toISOString();
const asDay = (v) => (v instanceof Date ? v.toISOString() : v ? String(v) : "").slice(0, 10) || null;
const num = (v) => (v === undefined || v === null || v === "" || !Number.isFinite(Number(v)) ? 0 : Number(v));
const money = (n, currency) => (n === null || n === undefined ? "–" : `${Number(n).toFixed(2)}${currency ? ` ${currency}` : ""}`);
const said = (e) => (e && e.message) || String(e);
const parsed = (v) => {
  if (typeof v !== "string") return v;
  try {
    return JSON.parse(v);
  } catch {
    return null;
  }
};

/** How often the rules run, how often new alerts are looked for, and the oldest one sent. */
const RULES_MS = 15 * MINUTE_MS;
const INTERVAL_MS = MINUTE_MS;
const OLDEST_MS = DAY_MS;
/** How long a trigger that failed is left before it is tried again. */
const RETRY_MS = 15 * MINUTE_MS;
/** The hour of Monday (UTC) from which last week's summaries are written. */
const SUMMARY_HOUR = 6;

const escape = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

/** The settings the emails use: the trigger's name and the addresses, both may be empty. */
function emailSettings(configuration) {
  const c = configuration || {};
  const text = (v) => (typeof v === "string" ? v.trim() : "");
  return { trigger: text(c.alert_trigger), to: text(c.alert_email) };
}

/** Whether the server can run a trigger for this service, and one is named. */
const canSend = (context) => !!(context.email.trigger && typeof context.runTrigger === "function");

//
// Alerts by email (GA13.3)
//

/** The email of new alerts, grouped by client; the agency's own (a connection's, the API's) first. */
function alertsEmail(list, clients) {
  const groups = new Map();
  for (const a of [...list].sort((x, y) => (x.client ?? 0) - (y.client ?? 0) || x.id - y.id)) {
    const name = a.client !== null && a.client !== undefined ? clients.get(a.client)?.name || `client ${a.client}` : "The agency";
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name).push(a);
  }
  const subject = list.length === 1 ? `Google ads alert: ${list[0].message}`.slice(0, 200) : `${list.length} new Google ads alerts`;
  const line = (a) => {
    const suggest = parsed(a.details)?.suggest;
    return suggest ? `${a.message}. ${suggest}` : a.message;
  };
  const text = [...groups].map(([name, as]) => `${name}\n${as.map((a) => `- ${line(a)}`).join("\n")}`).join("\n\n");
  const html = [...groups].map(([name, as]) => `<h3>${escape(name)}</h3><ul>${as.map((a) => `<li>${escape(line(a))}</li>`).join("")}</ul>`).join("");
  return { subject, text, html };
}

/**
 * Send the alerts not yet told of, in one email. Answers how many were sent. Those that are not
 * to be sent are marked so with the reason, sent or not.
 */
async function notify(db, context, now) {
  if (!canSend(context) || (context.retryAt && now < context.retryAt)) return 0;
  const waiting = await allRows(db.ga_alerts, { notified_at: null });
  if (!waiting.length) return 0;
  const { ruleFor } = await rules.loadRules(db);
  const send = [];
  for (const a of waiting) {
    let why = null;
    if (a.dismissed) why = "not sent: dismissed first";
    else if (a.resolved_at) why = "not sent: ended first";
    else if (now - Date.parse(a.raised_at) > OLDEST_MS) why = "not sent: raised more than a day before";
    else if (!ruleFor(a.kind, a.client ?? null).email) why = "not sent: its rule says not to";
    if (why) await db.ga_alerts.where({ id: a.id }).update({ notified_at: iso(now), notified: why });
    else send.push(a);
  }
  if (!send.length) return 0;
  const clients = await byColumn(db.ga_clients, "id", send.map((a) => a.client));
  const email = alertsEmail(send, clients);
  try {
    await context.runTrigger(context.email.trigger, {
      kind: "alerts",
      to: context.email.to,
      ...email,
      alerts: send.map((a) => ({
        id: a.id,
        kind: a.kind,
        object: a.object,
        client: clients.get(a.client)?.name ?? null,
        message: a.message,
        details: parsed(a.details) ?? null,
        raised_at: a.raised_at,
      })),
    });
  } catch (e) {
    context.retryAt = now + RETRY_MS;
    context.log.warn(`google-ads: the trigger ${context.email.trigger} did not send ${send.length} alert${send.length === 1 ? "" : "s"}: ${said(e)}`);
    return 0;
  }
  for (const a of send) await db.ga_alerts.where({ id: a.id }).update({ notified_at: iso(now), notified: "sent" });
  return send.length;
}

//
// The weekly summary (GA13.3)
//

/** The week a summary is due for at `now`: last week's Monday, from Monday 06:00 UTC (null
 * before then on a Monday, when the week before last's is long written). */
function summaryWeek(now) {
  const day = iso(now).slice(0, 10);
  const thisMonday = monday(day);
  if (day === thisMonday && new Date(now).getUTCHours() < SUMMARY_HOUR) return null;
  return addDays(thisMonday, -7);
}

/** Whether any day of the week, or its weeks and months, still waits to be built (GA12): the
 * summary waits for it. */
async function weekBuilding(db, week) {
  const end = addDays(week, 6);
  const days = { day: { gte: week, lte: end } };
  return !!((await db.ga_daily_days.where({ ...days, dirty: true }).first()) || (await db.ga_daily_days.where({ ...days, periods_dirty: true }).first()));
}

/** A client's week: its totals (one per currency), its five campaigns that spent most, and its
 * open alerts, with the email made of them. */
async function summaryOf(db, client, week) {
  const end = addDays(week, 6);
  const periods = (await allRows(db.ga_periods, { period: "week", client: client.id })).filter((p) => asDay(p.starts) === week);
  const totals = periods.filter((p) => p.level === "client");
  const campaigns = periods.filter((p) => p.level === "campaign").sort((a, b) => num(b.spend) - num(a.spend)).slice(0, 5);
  const open = (await allRows(db.ga_alerts, { client: client.id, resolved_at: null, dismissed: false })).sort((a, b) => a.id - b.id);
  const figure = (p) => ({
    currency: p.currency,
    spend: p.spend,
    impressions: p.impressions,
    clicks: p.clicks,
    platform_conversions: p.platform_conversions,
    conversions: p.conversions,
    visits: p.visits,
    revenue: p.revenue,
    cost_per_conversion: p.cost_per_conversion,
    platform_cost_per_conversion: p.platform_cost_per_conversion,
    roas: p.roas,
    platform_roas: p.platform_roas,
  });
  const figures = {
    totals: totals.map(figure),
    campaigns: campaigns.map((p) => ({ google_id: p.google_id, name: p.name, ...figure(p) })),
    alerts: open.map((a) => ({ id: a.id, kind: a.kind, message: a.message })),
  };
  const line = (p) =>
    `${money(p.spend, p.currency)} spent; conversions ${p.conversions ?? "–"} by Visits, ${p.platform_conversions ?? "–"} by Google; ` +
    `cost per conversion ${money(p.cost_per_conversion, p.currency)} by Visits, ${money(p.platform_cost_per_conversion, p.currency)} by Google; ` +
    `return on ad spend ${p.roas ?? "–"} by Visits, ${p.platform_roas ?? "–"} by Google`;
  const subject = `${client.name}: Google ads, week of ${week}`;
  const text = [
    `${client.name}, ${week} to ${end}`,
    totals.length ? totals.map(line).join("\n") : "Nothing was spent.",
    campaigns.length ? `Campaigns that spent most:\n${campaigns.map((p) => `- ${p.name || p.google_id}: ${line(p)}`).join("\n")}` : null,
    open.length ? `Open alerts:\n${open.map((a) => `- ${a.message}`).join("\n")}` : "No open alerts.",
  ]
    .filter(Boolean)
    .join("\n\n");
  const html =
    `<h2>${escape(client.name)}, ${week} to ${end}</h2>` +
    (totals.length ? totals.map((p) => `<p>${escape(line(p))}</p>`).join("") : "<p>Nothing was spent.</p>") +
    (campaigns.length ? `<h3>Campaigns that spent most</h3><ul>${campaigns.map((p) => `<li><b>${escape(p.name || p.google_id)}</b>: ${escape(line(p))}</li>`).join("")}</ul>` : "") +
    (open.length ? `<h3>Open alerts</h3><ul>${open.map((a) => `<li>${escape(a.message)}</li>`).join("")}</ul>` : "<p>No open alerts.</p>");
  return { figures, subject, text, html };
}

/**
 * Write last week's summary of each client with an account, once its days are built, and send
 * each through the trigger when one is named. A summary whose sending failed is tried again.
 */
async function summaries(db, context, now) {
  const week = summaryWeek(now);
  if (!week) return 0;
  const accounts = (await allRows(db.ga_accounts)).filter((a) => a.client !== null && a.client !== undefined && !a.is_manager);
  const clients = await byColumn(db.ga_clients, "id", accounts.map((a) => a.client));
  if (!clients.size) return 0;
  let written = 0;
  let building = null;
  for (const client of [...clients.values()].sort((a, b) => a.id - b.id)) {
    let row = (await allRows(db.ga_summaries, { client: client.id })).find((s) => asDay(s.week) === week) || null;
    if (!row) {
      if (building === null) building = await weekBuilding(db, week);
      if (building) return written;
      const s = await summaryOf(db, client, week);
      row = await db.ga_summaries.insert({ client: client.id, week, ends: addDays(week, 6), figures: s.figures, subject: s.subject, text: s.text, html: s.html, status: "written", written_at: iso(now) });
      written++;
    }
    if (row.status === "sent" || !canSend(context) || (context.retryAt && now < context.retryAt)) continue;
    try {
      await context.runTrigger(context.email.trigger, {
        kind: "summary",
        to: context.email.to,
        subject: row.subject,
        text: row.text,
        html: row.html,
        client: client.name,
        week: asDay(row.week),
        figures: parsed(row.figures),
      });
      await db.ga_summaries.where({ id: row.id }).update({ status: "sent", sent_at: iso(now), problem: null });
    } catch (e) {
      context.retryAt = now + RETRY_MS;
      await db.ga_summaries.where({ id: row.id }).update({ status: "failed", problem: said(e) });
      context.log.warn(`google-ads: the trigger ${context.email.trigger} did not send ${client.name}'s summary: ${said(e)}`);
    }
  }
  return written;
}

//
// The service
//

/** One pass: the rules when due, then the emails, then the summaries. */
async function pass(db, context, now = Date.now()) {
  if (context.rulesDue || !context.rulesAt || now - context.rulesAt >= RULES_MS) {
    context.rulesDue = false;
    context.rulesAt = now;
    await rules.evaluate(db, now, context.configuration);
  }
  await notify(db, context, now);
  await summaries(db, context, now);
}

/** A context for `pass`: the settings, the log, and the server's `runTrigger`. */
function newContext(configuration, log, runTrigger) {
  return { configuration: configuration || {}, email: emailSettings(configuration), log, runTrigger, rulesAt: 0, rulesDue: true, retryAt: 0 };
}

async function start(ctx, extra) {
  const now = () => (extra && extra.now ? extra.now() : Date.now());
  const context = newContext(ctx.configuration, ctx.log, typeof ctx.runTrigger === "function" ? (name, payload) => ctx.runTrigger(name, payload) : null);
  let timer = null;
  let stopped = false;
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    try {
      await pass(ctx.db, context, now());
    } catch (e) {
      ctx.log.error(`google-ads: guidance: ${said(e)}`);
    }
    schedule(INTERVAL_MS);
  }
  if (typeof ctx.onTableChange === "function") {
    // A rule changed by a person: the rules run at the next pass, within the minute.
    await ctx.onTableChange("ga_rules", (change) => {
      if (change.own) return;
      context.rulesDue = true;
    });
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { RULES_MS, SUMMARY_HOUR, emailSettings, alertsEmail, notify, summaryWeek, summaryOf, summaries, pass, newContext, start };
