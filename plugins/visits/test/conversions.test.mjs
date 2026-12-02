// Conversions (TODO-web-analytics WA3.1–WA3.4): Record conversion from a trigger's row, its
// attribution and consent, deliveries queued per mapped destination, visitors linked to users, and
// conversions from a page's track(), over an in-memory db with beacons from the real webhook.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { fakeDb } from "./fake-db.mjs";

const require = createRequire(import.meta.url);
const { collect } = require("../collect.js");
const {
  PLATFORMS,
  normalEmail,
  googleEmail,
  normalPhone,
  hashIdentifiers,
  recordConversion,
  linkVisitor,
} = require("../conversions.js");
const { actionsFor, inputsOf } = require("../actions.js");
const plugin = require("../index.js");

const SHOP = { name: "shop", id: "1", url: "https://shop.example.com", scripts: ["v"] };
const UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const VISITOR = "b".repeat(32);
const DAY = 86400000;
const JANE = "7a1b2c3d-0000-4000-8000-000000000007";
const OTHER = "7a1b2c3d-0000-4000-8000-000000000008";
const sha = (t) => createHash("sha256").update(t).digest("hex");

/** A beacon's request, as the server hands it to the webhook. */
function request(body, { visitor = null, cookies = {}, country = "BR", ip = "203.0.113.5", newVisitor = VISITOR } = {}) {
  const raw = Buffer.from(JSON.stringify(body));
  return {
    method: "POST",
    headers: { origin: "https://shop.example.com", "user-agent": UA },
    query: {},
    rest: "",
    app: SHOP,
    ip,
    hosts: ["shop.example.com"],
    country,
    region: null,
    visitor,
    newVisitor: visitor ? null : newVisitor,
    cookies,
    rawBody: raw,
    text: () => raw.toString("utf8"),
    json: () => JSON.parse(raw.toString("utf8")),
  };
}

let pages = 0;
const pageview = (url, extra = {}) => ({ kind: "pageview", id: `pv-${String(++pages).padStart(6, "0")}`, url, referrer: "", title: "T", ...extra });

const LANDING = "https://shop.example.com/offer?utm_source=google&utm_medium=cpc&utm_campaign=spring&gclid=Cj0KCQabc&fbclid=IwAR2xyz";

/** A db with a Meta and a Google destination, `purchase` mapped to both. */
async function withDestinations() {
  const db = fakeDb();
  const meta = await db.vc_destinations.insert({ name: "meta", platform: "meta", enabled: true });
  const google = await db.vc_destinations.insert({ name: "google", platform: "google", enabled: true });
  await db.vc_mappings.insert({ event: "purchase", destination: meta.id, platform_event: "Purchase", send_value: true });
  await db.vc_mappings.insert({ event: "purchase", destination: google.id, platform_event: "123456", send_value: true });
  return { db, meta, google };
}

/** Record conversion, as a trigger on `orders` runs it. */
function runRecord(db, configuration, { row, user = null, visitor = null, payload = null, settings = {} }) {
  return actionsFor(settings).record_conversion.run({ db, row, user, visitor, payload, configuration, table: { name: "orders" } });
}

const ORDER_SETTINGS = { name: "purchase", value: "total", currency: "currency", order_ref: "id", email: "email" };

test("the module declares its actions and the conversion settings", () => {
  const actions = plugin.actions({});
  assert.deepEqual(Object.keys(actions), ["record_conversion", "link_visitor", "retract_conversion"]);
  assert.ok(actions.record_conversion.configFields.find((f) => f.name === "name").required);
  const steps = plugin.configuration_workflow().steps.map((s) => s.name);
  assert.equal(steps.at(-1), "Conversions");
});

test("emails and phones are normalised as each platform asks before they are hashed", () => {
  assert.equal(normalEmail("  Jane.Doe@Example.COM "), "jane.doe@example.com");
  assert.equal(normalEmail("nope"), null);
  assert.equal(googleEmail("jane.doe@gmail.com"), "janedoe@gmail.com");
  assert.equal(googleEmail("jane.doe+shop@gmail.com"), "janedoe@gmail.com");
  assert.equal(googleEmail("jane.doe+shop@example.com"), "jane.doe+shop@example.com");
  assert.equal(normalPhone("+44 7700 900123"), "+447700900123");
  assert.equal(normalPhone("0044 7700 900123"), "+447700900123");
  assert.equal(normalPhone("07700 900123", "44"), "+447700900123");
  assert.equal(normalPhone("(415) 555-2671", "+1"), "+14155552671");
  assert.equal(normalPhone("12"), null);
  const hashed = hashIdentifiers({ email: "Jane.Doe@gmail.com", phone: "+1 415 555 2671", externalId: "user:7" }, {});
  assert.deepEqual(hashed, {
    meta: { em: sha("jane.doe@gmail.com"), ph: sha("14155552671"), external_id: sha("user:7") },
    google: { email: sha("janedoe@gmail.com"), phone: sha("+14155552671") },
  });
  assert.equal(hashIdentifiers({}, {}), null);
});

test("a setting is a field of the row or a value; identifying ones only a field; the payload wins", () => {
  const row = { id: 12, total: 49.9, currency: "EUR", email: "a@b.co" };
  assert.deepEqual(inputsOf({ configuration: { ...ORDER_SETTINGS, phone: "+15555550100", user: "7" }, row }), {
    name: "purchase",
    value: 49.9,
    currency: "EUR",
    order_ref: 12,
    email: "a@b.co",
  });
  assert.deepEqual(inputsOf({ configuration: { name: "lead", value: "10", currency: "GBP", order_ref: "id" }, row: null }), {
    name: "lead",
    value: "10",
    currency: "GBP",
  });
  assert.equal(inputsOf({ configuration: ORDER_SETTINGS, row, payload: { value: 5, order_ref: "x" } }).value, 5);
});

test("an order from a visitor who landed from a Google and a Meta ad: one conversion, attributed to both, one delivery each", async () => {
  const { db } = await withDestinations();
  const ctx = { db, configuration: {} };
  const t = Date.now() - 2 * DAY;
  const landed = await collect(request(pageview(LANDING)), ctx, t);
  assert.equal(landed.status, 200);
  await collect(request(pageview("https://shop.example.com/checkout"), { visitor: VISITOR, ip: "198.51.100.7" }), ctx, t + 60000);
  const [visitorRow] = db.data.vc_visitors;
  assert.equal(visitorRow.last_ip, "198.51.100.7", "kept for a conversion the server records later");
  assert.equal(visitorRow.last_user_agent, UA);

  // The REST insert's request carried the visitor cookie: the action's argument has it.
  const row = { id: 501, total: 49.9, currency: "eur", email: " Jane@Example.com" };
  const result = await runRecord(db, ORDER_SETTINGS, { row, visitor: VISITOR });
  assert.equal(result.duplicate, false);
  assert.equal(result.visitor, true);
  assert.deepEqual(result.attributed.sort(), ["google", "meta"]);
  assert.equal(result.deliveries, 2);

  const [conversion] = db.data.vc_conversions;
  assert.equal(conversion.name, "purchase");
  assert.equal(conversion.value, 49.9);
  assert.equal(conversion.currency, "EUR");
  assert.equal(conversion.order_ref, "501");
  assert.equal(conversion.visitor, VISITOR);
  assert.equal(conversion.session, landed.body.session);
  assert.equal(conversion.site, "shop");
  assert.equal(conversion.via, "server");
  assert.deepEqual(conversion.consent, { regime: "none", analytics: true, advertising: true });
  assert.equal(conversion.source.clicks.google.click_id, "Cj0KCQabc");
  assert.equal(conversion.source.clicks.google.kind, "gclid");
  assert.equal(conversion.source.clicks.meta.fbc, `fb.1.${t}.IwAR2xyz`);
  assert.equal(conversion.source.session.campaign, "spring");
  assert.equal(conversion.source.first.campaign, "spring");
  assert.equal(conversion.source.fbp, visitorRow.fbp);
  assert.equal(conversion.ip, "198.51.100.7");
  assert.equal(conversion.user_agent, UA);
  assert.equal(conversion.hashed.meta.em, sha("jane@example.com"));
  assert.deepEqual(
    db.data.vc_deliveries.map((d) => [d.conversion, d.status, d.attempts]),
    [
      [conversion.id, "pending", 0],
      [conversion.id, "pending", 0],
    ],
  );

  // The trigger runs again for the same order (an update, a retry): ignored.
  const again = await runRecord(db, ORDER_SETTINGS, { row: { ...row, total: 60 }, visitor: VISITOR });
  assert.equal(again.duplicate, true);
  assert.equal(again.conversion, conversion.id);
  assert.equal(db.data.vc_conversions.length, 1);
  assert.equal(db.data.vc_deliveries.length, 2);
  // A conversion of another name for the same order is another conversion.
  await db.vc_mappings.insert({ event: "first_order", destination: db.data.vc_destinations[0].id });
  await runRecord(db, { ...ORDER_SETTINGS, name: "first_order" }, { row, visitor: VISITOR });
  assert.equal(db.data.vc_conversions.length, 2);
});

test("the visitor is found from the row's field, and clicks outside a platform's window are not attributed", async () => {
  const { db } = await withDestinations();
  const ctx = { db, configuration: {} };
  // Landed ten days ago: past Meta's 7-day click window, within Google's 90.
  await collect(request(pageview(LANDING)), ctx, Date.now() - 10 * DAY);
  const result = await runRecord(db, ORDER_SETTINGS, { row: { id: 1, total: 10, visitor: VISITOR } });
  assert.equal(result.visitor, true, "read from the row's visitor field");
  assert.deepEqual(result.attributed, ["google"]);
  assert.equal(db.data.vc_conversions[0].currency, "USD", "the default currency");
  assert.equal(PLATFORMS.meta.window, 7);
  // Meta matches without a click of its own; still queued.
  assert.equal(db.data.vc_deliveries.filter((d) => d.status === "pending").length, 2);
});

test("a destination that needs its own click is skipped without one, and a disabled one is not queued", async () => {
  const { db, meta } = await withDestinations();
  const ctx = { db, configuration: {} };
  await collect(request(pageview("https://shop.example.com/?utm_source=newsletter")), ctx, Date.now() - DAY);
  await runRecord(db, ORDER_SETTINGS, { row: { id: 1, total: 10 }, visitor: VISITOR });
  const byDestination = Object.fromEntries(db.data.vc_deliveries.map((d) => [d.destination, d]));
  assert.equal(byDestination[meta.id].status, "pending");
  const google = Object.values(byDestination).find((d) => d.destination !== meta.id);
  assert.equal(google.status, "skipped");
  assert.match(google.last_error, /no google ad click/);

  await db.vc_destinations.where({ id: meta.id }).update({ enabled: false });
  await runRecord(db, ORDER_SETTINGS, { row: { id: 2, total: 10 }, visitor: VISITOR });
  assert.equal(db.data.vc_deliveries.filter((d) => d.conversion === db.data.vc_conversions[1].id).length, 1);
});

test("an opt_in visitor without advertising consent: recorded, unattributed, no deliveries, no matching data", async () => {
  const { db } = await withDestinations();
  const ctx = { db, configuration: {} };
  const t = Date.now() - DAY;
  // In Germany; accepts analytics only, on the landing page.
  await collect(request(pageview(LANDING), { country: "DE" }), ctx, t);
  const accepted = await collect(
    request({ kind: "consent", analytics: true, advertising: false, method: "banner", url: LANDING }, { country: "DE" }),
    ctx,
    t + 1000,
  );
  assert.equal(accepted.visitor, "keep");
  await collect(request(pageview("https://shop.example.com/cart"), { country: "DE", visitor: VISITOR, cookies: { vc_consent: "a1d0" } }), ctx, t + 2000);
  assert.equal(db.data.vc_clicks.length, 0);
  assert.equal(db.data.vc_visitors[0].last_ip, null, "no address kept without advertising");

  const result = await runRecord(db, ORDER_SETTINGS, { row: { id: 9, total: 20, email: "a@b.co" }, visitor: VISITOR });
  assert.equal(result.deliveries, 0);
  assert.deepEqual(result.attributed, []);
  const [conversion] = db.data.vc_conversions;
  assert.deepEqual(conversion.consent, { regime: "opt_in", analytics: true, advertising: false });
  assert.equal(conversion.source.session.campaign, null, "the cart page's session had no landing campaign stored");
  assert.equal(conversion.ip, null);
  assert.equal(conversion.hashed, null);
  assert.equal(db.data.vc_deliveries.length, 0);

  // After accepting advertising too, the next order is sent.
  await collect(
    request({ kind: "consent", analytics: true, advertising: true, method: "banner", url: LANDING }, { country: "DE", visitor: VISITOR }),
    ctx,
    t + 3000,
  );
  const later = await runRecord(db, ORDER_SETTINGS, { row: { id: 10, total: 20 }, visitor: VISITOR });
  assert.deepEqual(later.attributed.sort(), ["google", "meta"]);
  assert.equal(later.deliveries, 2);
});

test("an opt_out visitor with Global Privacy Control: recorded and not sent", async () => {
  const { db } = await withDestinations();
  const ctx = { db, configuration: {} };
  const req = request(pageview(LANDING), { country: "US", ip: "192.0.2.1" });
  req.region = "US-CA";
  req.headers["sec-gpc"] = "1";
  await collect(req, ctx, Date.now() - DAY);
  const result = await runRecord(db, ORDER_SETTINGS, { row: { id: 1, total: 5 }, visitor: VISITOR });
  assert.equal(result.deliveries, 0);
  assert.deepEqual(db.data.vc_conversions[0].consent, { regime: "opt_out", analytics: true, advertising: false });
});

test("a visitor seen with a user is linked, and a later conversion for the user alone finds the click", async () => {
  const { db } = await withDestinations();
  const ctx = { db, configuration: {} };
  await collect(request(pageview(LANDING)), ctx, Date.now() - 3 * DAY);
  // Signed in on a later visit: a trigger runs Link visitor.
  const linked = await actionsFor({}).link_visitor.run({ db, user: { id: JANE, email: "Jane@example.com" }, visitor: VISITOR });
  assert.deepEqual(linked, { linked: true });
  assert.equal(db.data.vc_visitors[0].user_id, JANE);
  assert.equal(await linkVisitor(db, "c".repeat(32), JANE), false, "an unknown visitor is linked to nobody");

  // Fourteen days on, the subscription renews from the provider's webhook: no request, no
  // visitor, only the user.
  const result = await runRecord(db, { name: "purchase", value: "amount", order_ref: "ref", user: "user_id" }, {
    row: { ref: "sub_1", amount: 30, user_id: JANE },
  });
  assert.equal(result.visitor, true);
  assert.deepEqual(result.attributed.sort(), ["google", "meta"]);
  const [conversion] = db.data.vc_conversions;
  assert.equal(conversion.user_id, JANE);
  assert.equal(conversion.visitor, VISITOR);
  assert.equal(conversion.hashed.meta.external_id, sha(`user:${JANE}`));
  // A user id is a UUID: a number is nobody's.
  assert.equal(await linkVisitor(db, VISITOR, 7), false);

  // Record conversion with both, as a sign-up from the browser does, links them too.
  await collect(request(pageview("https://shop.example.com/"), { newVisitor: "d".repeat(32) }), ctx, Date.now() - DAY);
  await runRecord(db, { name: "sign_up" }, { row: { id: 3 }, user: { id: OTHER, email: "x@y.co" }, visitor: "d".repeat(32) });
  assert.equal(db.data.vc_visitors.find((v) => v.visitor === "d".repeat(32)).user_id, OTHER);
});

test("a conversion with no visitor at all is still recorded, under the unknown region's regime", async () => {
  const { db } = await withDestinations();
  const result = await recordConversion(db, {}, { name: "purchase", value: 3, order_ref: "x1" });
  assert.equal(result.visitor, false);
  assert.equal(result.deliveries, 0, "an unknown region is opt_in by default");
  const open = await recordConversion(db, { unknown_region: "none" }, { name: "purchase", value: 3, order_ref: "x2", email: "a@b.co" });
  assert.equal(open.deliveries, 1, "Meta, by email; Google has no click");
  await assert.rejects(recordConversion(db, {}, { name: "" }), /name/);
});

test("a page's track('purchase') is a conversion, from the browser; so is a mapped event; others are not", async () => {
  const { db } = await withDestinations();
  await db.vc_mappings.insert({ event: "lead", destination: db.data.vc_destinations[0].id, platform_event: "Lead" });
  const ctx = { db, configuration: {} };
  const t = Date.now() - 60000;
  const pv = pageview(LANDING);
  await collect(request(pv, { ip: "198.51.100.9" }), ctx, t);
  const track = (name, props) => request({ kind: "event", page: pv.id, name, props, value: props.value, currency: props.currency }, { visitor: VISITOR, ip: "198.51.100.9" });
  assert.equal((await collect(track("purchase", { value: 25, currency: "gbp", order: "A-1" }), ctx, t + 1000)).status, 204);
  await collect(track("purchase", { value: 25, currency: "gbp", order: "A-1" }), ctx, t + 2000);
  await collect(track("lead", {}), ctx, t + 3000);
  await collect(track("add_to_cart", { value: 5 }), ctx, t + 4000);
  assert.equal(db.data.vc_events.length, 4, "every event is an event");
  assert.deepEqual(db.data.vc_conversions.map((c) => [c.name, c.via, c.order_ref, c.value, c.currency]), [
    ["purchase", "browser", "A-1", 25, "GBP"],
    ["lead", "browser", null, null, null],
  ]);
  const [purchase] = db.data.vc_conversions;
  assert.equal(purchase.ip, "198.51.100.9", "the request's own address");
  assert.equal(purchase.session, db.data.vc_pageviews[0].session);
  assert.deepEqual(purchase.consent, { regime: "none", analytics: true, advertising: true });
  assert.deepEqual(Object.keys(purchase.source.clicks).sort(), ["google", "meta"]);

  // The server records the same order afterwards: the browser's stands.
  const server = await runRecord(db, ORDER_SETTINGS, { row: { id: "A-1", total: 25 }, visitor: VISITOR });
  assert.equal(server.duplicate, true);
});
