// The launch the tests of launches (MA6) and of publishing them (MA7) start from: a client with its
// limits, its ad account, page, Instagram account and dataset, a published brief and an unpublished
// one, two pictures in the library, and a valid sales launch of one ad set and one ad, against the
// fake Graph server and the in-memory tables.

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fakeGraph, APP_ID, APP_SECRET } from "./fake-graph.mjs";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const { check } = require("../checks.js");
const { newContext, heard, pass } = require("../launches.js");

export const T0 = Date.parse("2027-04-10T09:00:00Z");
export const DAY = 24 * 60 * 60 * 1000;

/** The Marketing module's briefs, as it declares them (the part read here). */
export const BRIEFS = {
  name: "mk_briefs",
  fields: [{ name: "title", type: "text" }, { name: "status", type: "text" }, { name: "live_url", type: "text" }, { name: "images", type: "json" }],
};

/** What the media service writes on a picture of `width` × `height`. */
export const picture = (name, width, height, client) => {
  const checks = check({ kind: "image", format: "jpeg", width, height, size: 200000 });
  return { name, file: `media/${name}`, client, kind: "image", format: "jpeg", width, height, size: 200000, checks, fits: checks.fits, checked_file: `media/${name}`, checked_at: new Date(T0).toISOString() };
};

/**
 * A client with its limits, its ad account, page, Instagram account and dataset, a published brief
 * and an unpublished one, two pictures in the library, and a valid sales launch of one ad set and
 * one ad.
 */
export async function setup(t, { routes = [] } = {}) {
  const g = await fakeGraph(t);
  g.serve(routes);
  const db = fakeDb([BRIEFS]);
  const conn = await db.ma_connections.insert({ name: "agency", token: "EAAsystemuserfortests" });
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR", daily_budget_limit: 10000, monthly_spend_limit: 300000 });
  const other = await db.ma_clients.insert({ name: "Other Ltd", currency: "EUR" });
  const acct = await db.ma_accounts.insert({ meta_id: "111", name: "Account 111", client: client.id, connection: conn.id, currency: "EUR", timezone: "Europe/Copenhagen", status: "active", status_code: 1, reachable: true });
  const page = await db.ma_assets.insert({ kind: "page", meta_id: "501", name: "Client page", client: client.id, connection: conn.id });
  const ig = await db.ma_assets.insert({ kind: "instagram", meta_id: "601", name: "client_ig", client: client.id, connection: conn.id });
  const dataset = await db.ma_assets.insert({ kind: "dataset", meta_id: "701", name: "Client dataset", client: client.id, connection: conn.id });
  const otherDataset = await db.ma_assets.insert({ kind: "dataset", meta_id: "702", name: "Other dataset", client: other.id, connection: conn.id });
  const live = await db.mk_briefs.insert({ title: "Spring sale", status: "published", live_url: "https://shop.example.com/landing/spring" });
  const building = await db.mk_briefs.insert({ title: "Summer", status: "building", live_url: null });
  const square = await db.ma_media.insert(picture("square.jpg", 1080, 1080, client.id));
  const tall = await db.ma_media.insert(picture("tall.jpg", 1080, 1920, client.id));
  const launch = await db.ma_launches.insert({
    name: "Spring sale", client: client.id, account: acct.id, objective: "OUTCOME_SALES", budget_level: "adset",
    start_time: new Date(T0 + 2 * DAY).toISOString(), end_time: new Date(T0 + 12 * DAY).toISOString(),
  });
  const adset = await db.ma_launch_adsets.insert({
    launch: launch.id, name: "Denmark 25-54", locations: { countries: ["DK"] }, age_min: 25, age_max: 54,
    interests: [{ id: "6003107902433", name: "Football" }], dataset: dataset.id, conversion_event: "PURCHASE", daily_budget: 5000,
  });
  const ad = await db.ma_launch_ads.insert({
    launch: launch.id, adset: adset.id, name: "Spring 1", media: [square.id], primary_texts: ["Everything 20% off this week"],
    headlines: ["Spring sale"], descriptions: [], call_to_action: "SHOP_NOW", page: page.id, instagram: ig.id, brief: String(live.id),
  });
  const logged = [];
  const log = Object.assign(() => {}, { error: (line) => logged.push(line) });
  t.after(() => assert.deepEqual(logged, [], "nothing was logged as an error"));
  const configuration = { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: APP_SECRET };
  const context = newContext(configuration, log, { limiter: new Limiter(), sleep: async () => {}, now: () => T0 });
  const run = async (at = T0) => await pass(db, context, at);
  const changed = (table, row) => heard(context, table, { table, op: "update", row, own: false });
  /** The launch's pictures, ready at the ad account as the media service leaves them. */
  const uploaded = async () => {
    await db.ma_media_uploads.insert({ media: square.id, account: acct.id, status: "ready", image_hash: "hash-square" });
    await db.ma_media_uploads.insert({ media: tall.id, account: acct.id, status: "ready", image_hash: "hash-tall" });
  };
  const get = async (table, id) => await db[table].where({ id }).first();
  return { g, db, conn, client, other, acct, page, ig, dataset, otherDataset, live, building, square, tall, launch, adset, ad, run, changed, uploaded, get, context, configuration, logged };
}

/** Meta, answering everything a check sends as it would a valid launch. */
export const VALID = [
  [(r) => r.method === "POST" && r.path === "/v27.0/act_111/campaigns", { success: true }],
  [(r) => r.method === "POST" && r.path === "/v27.0/act_111/adcreatives", { success: true }],
  [(r) => r.path === "/v27.0/act_111/delivery_estimate", { data: [{ estimate_mau_lower_bound: 310000, estimate_mau_upper_bound: 365000, estimate_ready: true }] }],
  [(r) => r.path === "/v27.0/act_111/generatepreviews", (r) => ({ data: [{ body: `<iframe src="https://www.facebook.com/ads/api/preview_iframe.php?f=${r.query.ad_format}"></iframe>` }] })],
];
