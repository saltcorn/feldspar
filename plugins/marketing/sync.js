// **The service `sync`** (TODO-web-analytics WA10.7): sends briefs, reads their status, fetches
// results. Each property is handled on its own, so one that is offline does not hold up the others.
// A brief stays ticked until it was taken, and days of results are asked for again each time, so
// nothing is lost while a property is away.

"use strict";

const link = require("./link.js");

const DAY_MS = 86400 * 1000;

/** How often the service looks for something to send, and asks for statuses. */
const INTERVAL_MS = 60 * 1000;
const SOON_MS = 2000;
const STATUS_MS = 5 * 60 * 1000;

/** How often results are fetched, and the days of one call: what the property allows. */
const RESULTS_MS = 6 * 3600 * 1000;
const DAYS_PER_CALL = 31;

/** How long a property that could not be reached is left alone. */
const OFFLINE_MS = 5 * 60 * 1000;

const ROWS = 500;

const SYNC_FIELDS = [
  {
    name: "refetch_days",
    label: "Fetch results again for (days)",
    type: "Integer",
    required: true,
    default: 35,
    attributes: { min: 1, max: 365 },
    sublabel: "Refunds and late sales change past days. Every fetch replaces the totals of this many days",
  },
];

function refetchDays(configuration) {
  const n = Number((configuration || {}).refetch_days);
  return Number.isInteger(n) && n >= 1 && n <= 365 ? n : 35;
}

const iso = (ms) => new Date(ms).toISOString();
const dayOf = (ms) => iso(ms).slice(0, 10);
const str = (value) => (typeof value === "string" ? value.slice(0, 1000) : "");
const count = (value) => (Number.isFinite(value) ? Math.round(value) : 0);

/** A JSON field's value, parsed when it is text. */
function json(value) {
  if (typeof value !== "string") return value;
  try {
    return JSON.parse(value);
  } catch (_) {
    return null;
  }
}

/** A date field's value, as `YYYY-MM-DD`. */
const day = (value) => (value instanceof Date ? value.toISOString() : value || "").slice(0, 10) || null;

/** A timestamp field's value, as a time with its offset, or `null`. */
function time(value) {
  if (value === null || value === undefined || value === "") return null;
  const ms = value instanceof Date ? value.getTime() : Date.parse(value);
  return Number.isFinite(ms) ? iso(ms) : null;
}

const listOf = (value) => (Array.isArray(json(value)) ? json(value) : []);
const objectOf = (value) => (value && typeof value === "object" && !Array.isArray(value) ? value : null);

const idOf = (row) => `brief-${row.id}`;

/** Refused before it is sent: the property would not understand it. */
function lacking(property, feature, what) {
  if (!listOf(property.features).includes(feature)) {
    throw new Error(`the property does not take ${what}: it runs an older Feldspar, or its link does not allow it`);
  }
}

/** A brief as the property takes it. What only a newer property understands is sent where it is. */
function bodyOf(row, property) {
  const known = json(property.applications) || [];
  const wanted = String(row.application || "").trim();
  const app = known.find((a) => a.name === wanted || a.id === wanted);
  if (!app) {
    const names = known.map((a) => a.name).join(", ") || "none";
    throw new Error(`the link takes no briefs for the application "${wanted}"; it takes them for: ${names}`);
  }
  const body = {
    application: app.id,
    title: row.title,
    text: row.text,
    path: row.path,
    goal: row.goal || "",
    images: json(row.images) || [],
    ads: json(row.ads) || [],
    starts_on: day(row.starts_on),
    ends_on: day(row.ends_on),
    after_end: row.after_end || null,
  };
  const kind = String(row.kind || "").trim() || "page";
  if (kind === "variant") {
    lacking(property, "brief:variant", "variant briefs");
    Object.assign(body, { kind, experiment: row.experiment || null, variants: listOf(row.variants) });
  } else if (kind !== "page") {
    throw new Error(`"${kind}" is not a kind of brief: page, or variant`);
  }
  const at = time(row.publish_at);
  if (at) {
    lacking(property, "publish_at", "a time to publish at");
    body.publish_at = at;
  }
  return body;
}

/** Send what is ticked. */
async function sendBriefs(db, property, options) {
  let sent = 0;
  for (const row of await db.mk_briefs.where({ property: property.id, send: true }).limit(ROWS).rows()) {
    try {
      const answer = await link.call(property, "PUT", `/briefs/${idOf(row)}`, bodyOf(row, property), options);
      await db.mk_briefs.where({ id: row.id }).update({ send: false, sent_at: iso(Date.now()), status: str(answer.status), problem: null });
      sent += 1;
    } catch (e) {
      if (e.offline || e.denied) throw e;
      await db.mk_briefs.where({ id: row.id }).update({ send: false, problem: e.message });
    }
  }
  for (const row of await db.mk_briefs.where({ property: property.id, retire: true }).limit(ROWS).rows()) {
    try {
      await link.call(property, "POST", `/briefs/${idOf(row)}/retire`, {}, options);
      await db.mk_briefs.where({ id: row.id }).update({ retire: false, status: "retired", problem: null });
    } catch (e) {
      if (e.offline || e.denied) throw e;
      await db.mk_briefs.where({ id: row.id }).update({ retire: false, problem: e.message });
    }
  }
  return sent;
}

/** Only a link a browser may follow: it is shown to people. */
const address = (value) => (typeof value === "string" && /^https?:\/\//.test(value) ? value.slice(0, 1000) : null);

/** Read what became of the briefs. */
async function readStatuses(db, property, options) {
  const { briefs } = await link.call(property, "GET", "/briefs", null, options);
  for (const said of Array.isArray(briefs) ? briefs : []) {
    const id = /^brief-(.+)$/.exec(str(said.id));
    const row = id ? await db.mk_briefs.where({ property: property.id }).where({ id: /^\d+$/.test(id[1]) ? Number(id[1]) : id[1] }).first() : null;
    if (!row) continue;
    const now = {
      status: str(said.status),
      reason: str(said.reason) || null,
      live_url: address(said.live_url),
      preview_url: address(said.preview_url),
      preview_until: str(said.preview_until) || null,
      scheduled_for: str(said.scheduled_for) || null,
    };
    const times = ["preview_until", "scheduled_for"];
    const same = Object.keys(now).every((k) => times.includes(k) ? Date.parse(row[k] || 0) === Date.parse(now[k] || 0) : (row[k] || null) === now[k]);
    if (!same) await db.mk_briefs.where({ id: row.id }).update(now);
  }
}

/** Delete `table`'s rows of a property's days. */
async function forget(table, property, from, to) {
  for (;;) {
    const rows = await table.where({ property: property.id, day: { gte: from, lte: to } }).limit(ROWS).rows();
    if (!rows.length) return;
    await table.where({ id: { in: rows.map((r) => r.id) } }).delete();
  }
}

/** A result's rows: one, or one per currency with the counts and stages on the first. */
function rowsOf(said, property, keys, counts) {
  const base = { property: property.id, day: str(said.day), merged: said.merged === true };
  for (const key of keys) base[key] = str(said[key]);
  const params = objectOf(said.params);
  if (params) base.params = params;
  const money = Object.entries(said.revenue || {}).filter(([, value]) => Number.isFinite(value));
  if (!money.length) money.push([null, 0]);
  return money.map(([currency, value], i) => {
    const row = { ...base, currency, revenue: value, by_conversion: i === 0 ? objectOf(said.by_conversion) : null };
    for (const key of counts) row[key] = i === 0 ? count(said[key]) : 0;
    return row;
  });
}

/** Whether the property breaks its results down by URL parameters too. */
const byParams = (property) => listOf(property.features).includes("results:params") && listOf(property.report_params).length > 0;

const ORIGIN = ["platform", "campaign", "campaign_id", "ad_set", "ad"];

/** Fetch the totals of the last `days` days, replacing what there is of them. */
async function fetchResults(db, property, days, options, now = Date.now()) {
  for (let back = 1; back <= days; back += DAYS_PER_CALL) {
    const to = dayOf(now - back * DAY_MS);
    const from = dayOf(now - Math.min(days, back + DAYS_PER_CALL - 1) * DAY_MS);
    const answer = await link.call(property, "GET", `/results?from=${from}&to=${to}`, null, options);
    const covered = answer.covered;
    // Older days are no longer known there. What was fetched of them before stays.
    if (!covered) break;
    const within = (said, first) => str(said.day) >= first && str(said.day) >= from && str(said.day) <= to;
    await forget(db.mk_results, property, covered.from, covered.to);
    for (const said of answer.traffic || []) {
      if (!within(said, covered.from)) continue;
      for (const row of rowsOf(said, property, ["application", "landing_page", ...ORIGIN], ["visits", "visitors", "conversions"])) await db.mk_results.insert(row);
    }
    if (answer.tests_from <= covered.to) {
      await forget(db.mk_test_results, property, answer.tests_from, covered.to);
      for (const said of answer.tests || []) {
        if (!within(said, answer.tests_from)) continue;
        for (const row of rowsOf(said, property, ["application", "experiment", "variant", ...ORIGIN], ["visitors", "conversions"])) await db.mk_test_results.insert(row);
      }
    }
    if (byParams(property)) {
      const by = await link.call(property, "GET", `/results?from=${from}&to=${to}&by=params`, null, options);
      if (by.covered) {
        await forget(db.mk_param_results, property, by.covered.from, by.covered.to);
        for (const said of by.traffic || []) {
          if (!within(said, by.covered.from)) continue;
          for (const row of rowsOf(said, property, ["application", "landing_page", ...ORIGIN], ["visits", "visitors", "conversions"])) await db.mk_param_results.insert(row);
        }
      }
    }
  }
  await db.mk_properties.where({ id: property.id }).update({ results_at: iso(now) });
}

/** Everything there is to do with one property now. `seen` is what the service remembers of it. */
async function syncProperty(db, property, { configuration, options, log, seen }, now = Date.now()) {
  if (seen.notBefore > now && seen.token === property.token && seen.address === property.address) return;
  seen.token = property.token;
  seen.address = property.address;
  try {
    const status = await link.call(property, "GET", "/status", null, options);
    const permissions = Array.isArray(status.permissions) ? status.permissions : [];
    const applications = (Array.isArray(status.applications) ? status.applications : []).map((a) => ({ id: str(a.id), name: str(a.name) }));
    // An older property says neither: it takes what it took.
    const features = (Array.isArray(status.features) ? status.features : []).map(str);
    const report_params = (Array.isArray(status.report_params) ? status.report_params : []).map(str);
    const known = { ...property, permissions, applications, features, report_params };
    await db.mk_properties.where({ id: property.id }).update({
      permissions,
      applications,
      features,
      report_params,
      expires_at: str(status.expires_at) || null,
      contacted_at: iso(now),
      problem: null,
    });
    if (permissions.includes("briefs")) await sendBriefs(db, known, options);
    if (permissions.includes("status") && now - (seen.statusAt || 0) >= STATUS_MS) {
      await readStatuses(db, known, options);
      seen.statusAt = now;
    }
    const fetched = property.results_at ? Date.parse(property.results_at) : 0;
    if (permissions.includes("results") && now - fetched >= RESULTS_MS) {
      await fetchResults(db, known, refetchDays(configuration), options, now);
    }
    seen.notBefore = 0;
  } catch (e) {
    seen.notBefore = now + OFFLINE_MS;
    const problem = (e && e.message) || String(e);
    if (problem !== property.problem) {
      log.error(`marketing: ${property.name}: ${problem}`);
      await db.mk_properties.where({ id: property.id }).update({ problem });
    }
  }
}

/** One sweep over the properties. It asks nothing of a property with nothing due. */
async function sweep(db, context, now = Date.now()) {
  for (const property of await db.mk_properties.where({ enabled: true }).limit(ROWS).rows()) {
    const seen = context.seen.get(property.id) || {};
    context.seen.set(property.id, seen);
    const waiting = (await db.mk_briefs.where({ property: property.id, send: true }).first()) || (await db.mk_briefs.where({ property: property.id, retire: true }).first());
    const changed = seen.token !== property.token || seen.address !== property.address;
    if (!waiting && !changed && now - (seen.askedAt || 0) < STATUS_MS) continue;
    seen.askedAt = now;
    await syncProperty(db, property, { ...context, seen }, now);
  }
}

/** The service's `start`. */
async function start(ctx, { fetch } = {}) {
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = { configuration: ctx.configuration, log: ctx.log, options: fetch ? { fetch } : {}, seen: new Map() };
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    try {
      await sweep(ctx.db, context);
    } catch (e) {
      ctx.log.error(`marketing: ${(e && e.stack) || e}`);
    }
    running = false;
    schedule(again ? SOON_MS : INTERVAL_MS);
  }
  const soon = () => {
    if (running) again = true;
    else schedule(SOON_MS);
  };
  if (typeof ctx.onTableChange === "function") {
    await ctx.onTableChange("mk_briefs", (change) => {
      if (!change.own && change.row && (change.row.send === true || change.row.retire === true)) soon();
    });
    await ctx.onTableChange("mk_properties", (change) => {
      if (!change.own && change.op !== "delete") soon();
    });
  }
  // In the background: a property may be slow, and the module must load without it.
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { SYNC_FIELDS, bodyOf, fetchResults, readStatuses, sendBriefs, start, sweep, syncProperty };
