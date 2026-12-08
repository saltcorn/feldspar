// The media library (GA6.5) against the fake Google and an in-memory file store: what a picture is
// from its bytes; Google's shapes for pictures and logos, and a picture that fits none refused; a
// picture and a logo uploaded as image assets through the change log, the same bytes not sent twice
// and Google's own asset used when it has them under another name; a picture Google refuses; a new
// file sending its uploads again; an account's assets and a brief's images brought in; YouTube
// videos by id or address.

import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { createRequire } from "node:module";
import { fakeGoogleAds, failure, KEY, CUSTOMER } from "./fake-google-ads.mjs";
import { fakeDb } from "./fake-db.mjs";
import { fakeFiles } from "./fake-files.mjs";
import { jpeg, png, gif, webp } from "./media-files.mjs";

const require = createRequire(import.meta.url);
const { Quota } = require("../quota.js");
const { probe, gifAnimated } = require("../probe.js");
const { check, fitFor, SHAPES } = require("../checks.js");
const { slim, describe } = require("../changes.js");
const media = require("../media.js");
const { MEDIA_STORE } = require("../tables.js");

const NOW = Date.parse("2026-12-08T09:00:00Z");
const HOUR = 60 * 60 * 1000;
const log = Object.assign(() => {}, { error: (m) => assert.fail(`logged as an error: ${m}`) });
const rn = (customer, collection, id) => `customers/${customer}/${collection}/${id}`;
const md5 = (b) => crypto.createHash("md5").update(b).digest("hex");

const BRIEFS = { name: "mk_briefs", fields: [{ name: "images", type: "json" }] };

test("what a picture is, from its bytes", () => {
  assert.deepEqual(
    (({ format, width, height, turned, animated }) => ({ format, width, height, turned, animated }))(probe(jpeg({ width: 1200, height: 628 }))),
    { format: "jpeg", width: 1200, height: 628, turned: false, animated: false },
  );
  // A photo taken on its side is as it is shown.
  const turned = probe(jpeg({ width: 1200, height: 960, orientation: 6 }));
  assert.deepEqual([turned.width, turned.height, turned.turned], [960, 1200, true]);
  assert.deepEqual([probe(png({ width: 1200, height: 300 })).format, probe(png({ width: 1200, height: 300 })).width], ["png", 1200]);
  // A GIF moves when it loops or has two frames; the frames' bytes are not taken for headers.
  assert.equal(gifAnimated(gif({ width: 600, height: 600 })), false);
  assert.equal(gifAnimated(gif({ width: 600, height: 600, loop: true })), true);
  assert.equal(gifAnimated(gif({ width: 600, height: 600, frames: 2 })), true);
  assert.equal(probe(gif({ width: 600, height: 600, frames: 2 })).animated, true);
  assert.deepEqual([probe(webp({ width: 800, height: 800 })).format, probe(webp({ width: 800, height: 800 })).width], ["webp", 800]);
  assert.equal(probe(Buffer.from("not a picture at all")).format, "unknown");
});

test("Google's shapes: a picture, a logo, and a picture that fits no shape", () => {
  const facts = (b, size) => ({ ...probe(b), size: size ?? b.length });
  // A landscape picture is a landscape one only.
  const landscape = check(facts(jpeg({ width: 1200, height: 628 })), "picture");
  assert.deepEqual(landscape.errors, []);
  assert.equal(landscape.ratio, "1.91:1");
  assert.deepEqual(landscape.fits, ["MARKETING_IMAGE"]);
  assert.match(landscape.shapes.SQUARE_MARKETING_IMAGE, /Google wants 1:1 for a square; this is 1.91:1/);
  // Within 1% of the shape is the shape: 1200 × 630 is 1.905:1.
  assert.deepEqual(check(facts(jpeg({ width: 1200, height: 630 })), "picture").fits, ["MARKETING_IMAGE"]);
  assert.deepEqual(check(facts(jpeg({ width: 960, height: 1200 })), "picture").fits, ["PORTRAIT_MARKETING_IMAGE"]);
  assert.deepEqual(check(facts(jpeg({ width: 1080, height: 1920 })), "picture").fits, ["TALL_PORTRAIT_MARKETING_IMAGE"]);
  // A square is a square picture, or a square logo when it is a logo.
  assert.deepEqual(check(facts(png({ width: 1200, height: 1200 })), "picture").fits, ["SQUARE_MARKETING_IMAGE"]);
  assert.deepEqual(check(facts(png({ width: 1200, height: 1200 })), "logo").fits, ["LOGO"]);
  assert.deepEqual(check(facts(png({ width: 1200, height: 300 })), "logo").fits, ["LANDSCAPE_LOGO"]);

  // Pictures that fit no shape of their kind are refused, saying why.
  const wide = check(facts(jpeg({ width: 1000, height: 500 })), "picture");
  assert.deepEqual(wide.fits, []);
  assert.match(wide.errors[0], /^It fits none of the shapes Google takes for a picture: landscape 1.91:1 from 600 × 314, .*this is 1000 × 500 \(2:1\)$/);
  const small = check(facts(jpeg({ width: 573, height: 300 })), "picture");
  assert.match(small.shapes.MARKETING_IMAGE, /at least 600 × 314 pixels for a landscape; this is 573 × 300/);
  assert.equal(small.errors.length, 1);
  // A 4:1 picture is a logo's shape, not a picture's.
  assert.equal(check(facts(png({ width: 1200, height: 300 })), "picture").errors.length, 1);
  assert.match(check(facts(png({ width: 100, height: 100 })), "logo").errors[0], /none of the shapes Google takes for a logo/);

  // Formats, motion and size.
  assert.match(check(facts(webp({ width: 1200, height: 1200 })), "picture").errors[0], /JPEG, PNG or GIF; this is WEBP/);
  assert.match(check(facts(gif({ width: 600, height: 600, loop: true })), "picture").errors[0], /no animated pictures/);
  assert.deepEqual(check(facts(gif({ width: 600, height: 600 })), "picture").fits, ["SQUARE_MARKETING_IMAGE"]);
  assert.match(check(facts(jpeg({ width: 1200, height: 628 }), 6_000_000), "picture").errors[0], /up to 5120 KB; this is 6000 KB/);

  // Choosing one for an ad: refused when it fits none of the shapes the ad needs, a warning when some.
  const square = check(facts(png({ width: 1200, height: 1200 })), "picture");
  assert.deepEqual(fitFor(square, ["SQUARE_MARKETING_IMAGE"]), { ok: true, refused: null, warning: null, fits: ["SQUARE_MARKETING_IMAGE"] });
  assert.match(fitFor(square, ["MARKETING_IMAGE"]).refused, /fits none of the shapes the ad needs: Google wants 1.91:1/);
  assert.match(fitFor(square, ["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE"]).warning, /^Not a landscape:/);
  assert.match(fitFor(square, ["LOGO"]).refused, /Google wants a logo for a square logo/);
  assert.equal(fitFor({ checks: wide }, ["MARKETING_IMAGE"]).ok, false);
  assert.equal(fitFor({ checks: null }, ["MARKETING_IMAGE"]).refused, "It has not been checked yet");
  assert.throws(() => fitFor(square, ["BANNER"]), /no such shape: BANNER/);
  for (const s of Object.values(SHAPES)) assert.ok(s.min_width && s.min_height && s.campaigns.length);
});

test("the change log keeps an operation without a picture's bytes", () => {
  const data = "A".repeat(500);
  assert.deepEqual(slim({ create: { name: "x", imageAsset: { data } } }), { create: { name: "x", imageAsset: { data: "[500 characters, not kept]" } } });
  assert.deepEqual(slim({ create: { name: "B".repeat(3000) } }), { create: { name: "[3000 characters, not kept]" } });
  assert.deepEqual(describe("assets", { create: {} }), { resource_type: "ASSET", operation: "CREATE" });
  assert.deepEqual(describe("campaignBudgets", { update: {} }), { resource_type: "CAMPAIGN_BUDGET", operation: "UPDATE" });
  assert.deepEqual(describe("googleAds", { adGroupAdOperation: { remove: "x" } }), { resource_type: "AD_GROUP_AD", operation: "REMOVE" });
});

test("YouTube videos by id or address", () => {
  for (const v of ["dQw4w9WgXcQ", "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3", "youtu.be/dQw4w9WgXcQ", "https://youtube.com/shorts/dQw4w9WgXcQ", "https://m.youtube.com/embed/dQw4w9WgXcQ"]) {
    assert.equal(media.youtubeId(v), "dQw4w9WgXcQ", v);
  }
  for (const v of ["", "short", "https://vimeo.com/123456789", "https://www.youtube.com/watch?v=bad"]) assert.equal(media.youtubeId(v), null, v);
});

/**
 * Google's AssetService, as far as image assets go: one asset per picture in an account, its name
 * dropped when the same bytes come again under it; under another name, `CANNOT_MODIFY_ASSET_NAME`.
 */
function assetService({ refuse } = {}) {
  const assets = new Map(); // customer:md5 -> { name, resource_name }
  let next = 700;
  const route = [
    "assets:mutate",
    (req) => {
      const customer = /customers\/(\d+)\//.exec(req.path)[1];
      const { create } = req.body.operations[0];
      assert.equal(create.type, "IMAGE");
      const bytes = Buffer.from(create.imageAsset.data, "base64");
      if (refuse) return failure(400, "INVALID_ARGUMENT", [{ errorCode: { imageError: refuse }, message: "Image format is not allowed.", location: { fieldPathElements: [{ fieldName: "operations", index: 0 }, { fieldName: "create" }, { fieldName: "image_asset" }] } }]);
      const key = `${customer}:${md5(bytes)}`;
      const have = assets.get(key);
      if (have && have.name !== create.name) {
        return failure(400, "INVALID_ARGUMENT", [{ errorCode: { assetError: "CANNOT_MODIFY_ASSET_NAME" }, message: "The asset has a name which is different from an existing duplicate that represents the same content.", location: { fieldPathElements: [{ fieldName: "operations", index: 0 }, { fieldName: "create" }, { fieldName: "name" }] } }]);
      }
      if (!have) assets.set(key, { name: create.name, resource_name: rn(customer, "assets", String(next++)) });
      return { results: [{ resourceName: assets.get(key).resource_name }] };
    },
  ];
  return { assets, route };
}

async function setup(t, { refuse, mirrored = true } = {}) {
  const google = assetService({ refuse });
  const g = await fakeGoogleAds(t, { routes: [google.route] });
  const db = fakeDb([BRIEFS]);
  const files = fakeFiles();
  const client = await db.ga_clients.insert({ name: "Bakery", currency: "GBP" });
  const other = await db.ga_clients.insert({ name: "Florist", currency: "GBP" });
  const conn = await db.ga_connections.insert({ name: "agency", credentials: JSON.stringify(KEY), google_user: KEY.client_email });
  const acct = await db.ga_accounts.insert({
    customer_id: CUSTOMER, name: "Bakery ads", client: client.id, connection: conn.id, status: "ENABLED", currency: "GBP",
    time_zone: "Europe/London", reachable: true, mirror_full_at: mirrored ? new Date(NOW - HOUR).toISOString() : null,
  });
  const extra = { quota: new Quota(), sleep: async () => {}, retry_base_ms: 1, random: () => 1, max_retries: 1, now: () => NOW };
  const context = media.newContext({ api_base_url: g.base, token_url: `${g.base}/token`, access_level: "standard" }, log, extra);
  const pass = () => media.pass(db, files, context, NOW);
  const add = async (name, bytes, more = {}) => {
    const file = files.put(MEDIA_STORE, `media/${name}`, bytes);
    return await db.ga_media.insert({ name, file, source: "upload", ...more });
  };
  return { g, google, db, files, client, other, acct, context, pass, add };
}

const uploads = (g) => g.calls.filter((c) => c.path.endsWith("assets:mutate"));

test("a picture and a logo uploaded as image assets, through the change log, and the same bytes not sent twice", async (t) => {
  const { g, db, client, other, acct, pass, add } = await setup(t);
  const banner = jpeg({ width: 1200, height: 628 });
  const p = await add("banner.jpg", banner, { client: client.id });
  const logo = await add("logo.png", png({ width: 1200, height: 300 }), { kind: "logo" });
  const twin = await add("banner copy.jpg", banner, { client: client.id });
  const wide = await add("wide.jpg", jpeg({ width: 1000, height: 500 }));
  const florist = await add("roses.jpg", jpeg({ width: 1200, height: 1200, fill: 1 }), { client: other.id });
  for (const m of [p, logo, twin, wide, florist]) await media.requestUpload(db, m.id, acct.id, NOW);

  await pass();
  const row = await db.ga_media.where({ id: p.id }).first();
  assert.deepEqual(
    [row.format, row.content_type, row.width, row.height, row.ratio, row.size, row.md5, row.fits, row.problem, row.checked_kind],
    ["jpeg", "image/jpeg", 1200, 628, "1.91:1", banner.length, md5(banner), ["MARKETING_IMAGE"], null, "picture"],
  );
  assert.deepEqual((await db.ga_media.where({ id: logo.id }).first()).fits, ["LANDSCAPE_LOGO"]);

  const up = async (m) => await db.ga_media_uploads.where({ media: m.id, account: acct.id }).first();
  const first = await up(p);
  assert.deepEqual([first.status, first.asset_resource, first.reused, first.problem], ["ready", rn(CUSTOMER, "assets", "700"), false, null]);
  assert.equal((await up(logo)).status, "ready");
  // The same bytes at the same account: Google's asset, without a call.
  const second = await up(twin);
  assert.deepEqual([second.status, second.asset_resource, second.reused], ["ready", first.asset_resource, true]);
  // A picture that fits no shape, and another client's, are not sent.
  assert.match((await up(wide)).problem, /^It cannot be used in ads: It fits none of the shapes/);
  assert.equal((await up(wide)).status, "failed");
  assert.deepEqual([(await up(florist)).status, (await up(florist)).problem], ["failed", "It is another client's file"]);

  // Two pictures sent, each whole, base64 in JSON, named with the start of its fingerprint.
  const sent = uploads(g);
  assert.equal(sent.length, 2);
  const op = sent[0].body.operations[0].create;
  assert.deepEqual(Buffer.from(op.imageAsset.data, "base64"), banner);
  assert.equal(op.name, `banner.jpg (${md5(banner).slice(0, 8)})`);
  assert.equal(sent[0].body.validateOnly, undefined);

  // Each in the change log, written before it was sent and done after, without the bytes.
  const changes = await db.ga_changes.where({ origin: "module" }).orderBy("id").rows();
  assert.equal(changes.length, 2);
  const c = changes[0];
  assert.deepEqual(
    [c.account, c.customer_id, c.service, c.resource_type, c.operation, c.status, c.who, c.object, c.answer],
    [acct.id, CUSTOMER, "assets", "ASSET", "CREATE", "done", "media service", `media ${p.id}: banner.jpg`, { resource_name: first.asset_resource }],
  );
  assert.equal(c.request.operation.create.imageAsset.data, `[${Buffer.from(banner).toString("base64").length} characters, not kept]`);
  assert.ok(!JSON.stringify(changes).includes(KEY.private_key.slice(40, 80)));

  // Once the mirror has read the asset, the upload is linked to it.
  const asset = await db.ga_assets.insert({ account: acct.id, customer_id: CUSTOMER, resource_name: first.asset_resource, google_id: "700", type: "IMAGE" });
  await pass();
  assert.equal((await up(p)).asset, asset.id);
  assert.equal((await up(twin)).asset, asset.id);
  assert.equal(uploads(g).length, 2, "nothing sent again");
});

test("Google's asset used when it has the picture under another name; a new file uploaded again", async (t) => {
  const { g, google, db, files, acct, context, pass, add } = await setup(t);
  const bytes = jpeg({ width: 1200, height: 1200 });
  // Made in Google Ads before, under its own name, and in the mirror.
  google.assets.set(`${CUSTOMER}:${md5(bytes)}`, { name: "square from the web interface", resource_name: rn(CUSTOMER, "assets", "55") });
  const asset = await db.ga_assets.insert({
    account: acct.id, customer_id: CUSTOMER, resource_name: rn(CUSTOMER, "assets", "55"), google_id: "55", type: "IMAGE",
    name: "square from the web interface", file_size: bytes.length, width: 1200, height: 1200,
  });
  const m = await add("square.jpg", bytes);
  await media.requestUpload(db, m.id, acct.id, NOW);
  await pass();
  const up = await db.ga_media_uploads.where({ media: m.id }).first();
  assert.deepEqual([up.status, up.asset_resource, up.asset, up.reused], ["ready", rn(CUSTOMER, "assets", "55"), asset.id, true]);
  assert.deepEqual(uploads(g).map((c) => c.body.operations[0].create.name), [`square.jpg (${md5(bytes).slice(0, 8)})`, "square from the web interface"]);
  // The first was refused, the second done: both in the change log.
  assert.deepEqual((await db.ga_changes.where({ origin: "module" }).orderBy("id").rows()).map((c) => c.status), ["refused", "done"]);

  // A new file: the service hears of the change, checks it again, and the account gets it.
  const next = jpeg({ width: 1200, height: 1200, fill: 7 });
  const file = files.put(MEDIA_STORE, "media/square-2.jpg", next);
  await db.ga_media.where({ id: m.id }).update({ file });
  assert.equal(media.heard(context, "ga_media", { op: "update", row: { id: m.id } }), true);
  await pass();
  const row = await db.ga_media.where({ id: m.id }).first();
  assert.deepEqual([row.checked_file, row.md5], [file, md5(next)]);
  const again = await db.ga_media_uploads.where({ media: m.id }).first();
  assert.deepEqual([again.status, again.asset_resource, again.reused], ["ready", rn(CUSTOMER, "assets", "700"), false]);
  assert.equal(uploads(g).length, 3);

  // A row whose kind is changed is checked again as that kind, and nothing is uploaded for it.
  await db.ga_media.where({ id: m.id }).update({ kind: "logo" });
  media.heard(context, "ga_media", { op: "update", row: { id: m.id } });
  await pass();
  assert.deepEqual((await db.ga_media.where({ id: m.id }).first()).fits, ["LOGO"]);
  assert.equal(uploads(g).length, 3);
});

test("a picture Google refuses fails at once; an account not reached waits", async (t) => {
  const { db, acct, pass, add, g } = await setup(t, { refuse: "FORMAT_NOT_ALLOWED" });
  const m = await add("banner.jpg", jpeg({ width: 1200, height: 628 }));
  await media.requestUpload(db, m.id, acct.id, NOW);
  await pass();
  const up = await db.ga_media_uploads.where({ media: m.id }).first();
  assert.equal(up.status, "failed");
  assert.match(up.problem, /^Google did not take it: Image format is not allowed\. \[Google Ads imageError\.FORMAT_NOT_ALLOWED/);
  assert.equal((await db.ga_changes.where({ origin: "module" }).first()).status, "refused");
  assert.equal(uploads(g).length, 1);

  // An account without a client is not uploaded to, and the row says why.
  await db.ga_accounts.where({ id: acct.id }).update({ client: null });
  const n = await add("square.jpg", jpeg({ width: 1200, height: 1200 }));
  await media.requestUpload(db, n.id, acct.id, NOW);
  await pass();
  const waiting = await db.ga_media_uploads.where({ media: n.id }).first();
  assert.deepEqual([waiting.status, waiting.problem], ["wanted", "The account is not an open client account reached by an enabled connection"]);
  assert.equal(uploads(g).length, 1);
});

test("an import: an account's image and video assets from the mirror, and a brief's images", async (t) => {
  const { g, db, files, client, acct, pass, add } = await setup(t, { mirrored: false });
  const asset = (id, more) => db.ga_assets.insert({ account: acct.id, customer_id: CUSTOMER, resource_name: rn(CUSTOMER, "assets", id), google_id: id, ...more });
  const square = await asset("61", { type: "IMAGE", name: "Shop front", width: 1200, height: 1200, file_size: 81234, mime_type: "IMAGE_JPEG", image_url: "https://tpc.googlesyndication.com/simgad/61" });
  const logo = await asset("62", { type: "IMAGE", width: 1200, height: 1200, file_size: 9000, mime_type: "IMAGE_PNG", image_url: "https://tpc.googlesyndication.com/simgad/62" });
  await asset("63", { type: "IMAGE", width: 1000, height: 500, file_size: 9000, mime_type: "IMAGE_PNG" });
  await asset("64", { type: "YOUTUBE_VIDEO", youtube_video_id: "dQw4w9WgXcQ", text: "Our bakery in a minute" });
  await asset("65", { type: "IMAGE", width: 600, height: 314, file_size: 100, mime_type: "IMAGE_JPEG", at_google: false });
  await asset("66", { type: "TEXT", text: "Fresh bread daily" });
  await db.ga_asset_links.insert({ account: acct.id, customer_id: CUSTOMER, resource_name: rn(CUSTOMER, "campaignAssets", "1~62~LOGO"), level: "campaign", asset: logo.id, field_type: "LOGO" });

  const imp = await db.ga_media_imports.insert({ account: acct.id });
  await pass();
  // Not before the mirror has read the account whole.
  assert.deepEqual([(await db.ga_media_imports.where({ id: imp.id }).first()).status, (await db.ga_media_imports.where({ id: imp.id }).first()).problem], ["wanted", "Waiting for the mirror's first whole read of the account"]);
  await db.ga_accounts.where({ id: acct.id }).update({ mirror_full_at: new Date(NOW - HOUR).toISOString() });
  await pass();
  const done = await db.ga_media_imports.where({ id: imp.id }).first();
  assert.deepEqual([done.status, done.found, done.added, done.problem], ["done", 4, 4, null]);

  const lib = await db.ga_media.where({ source: "account" }).orderBy("id").rows();
  assert.deepEqual(
    lib.map((m) => [m.name, m.kind, m.client, m.file, m.format, m.width, m.size, m.fits, m.image_url]),
    [
      ["Shop front", "picture", client.id, null, "jpeg", 1200, 81234, ["SQUARE_MARKETING_IMAGE"], "https://tpc.googlesyndication.com/simgad/61"],
      ["picture 62", "logo", client.id, null, "png", 1200, 9000, ["LOGO"], "https://tpc.googlesyndication.com/simgad/62"],
      ["picture 63", "picture", client.id, null, "png", 1000, 9000, [], null],
    ],
  );
  assert.match(lib[2].problem, /fits none of the shapes/);
  // Each ready at its account, as Google's asset.
  const ups = await db.ga_media_uploads.where({ account: acct.id }).orderBy("id").rows();
  assert.deepEqual(ups.map((u) => [u.media, u.status, u.asset_resource, u.reused]), [
    [lib[0].id, "ready", square.resource_name, true],
    [lib[1].id, "ready", logo.resource_name, true],
    [lib[2].id, "ready", rn(CUSTOMER, "assets", "63"), true],
  ]);
  const video = await db.ga_videos.where({ youtube_id: "dQw4w9WgXcQ" }).first();
  assert.deepEqual([video.title, video.client, video.source, video.thumbnail_url], ["Our bakery in a minute", client.id, "account", "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"]);

  // Brought in again: nothing new.
  const again = await db.ga_media_imports.insert({ account: acct.id });
  await pass();
  assert.deepEqual([(await db.ga_media_imports.where({ id: again.id }).first()).found, (await db.ga_media_imports.where({ id: again.id }).first()).added], [4, 0]);

  // A picture brought in without its file is not uploaded to another account.
  const acct2 = await db.ga_accounts.insert({ customer_id: "1111111111", client: client.id, connection: acct.connection, status: "ENABLED", time_zone: "Europe/London", reachable: true });
  await media.requestUpload(db, lib[0].id, acct2.id, NOW);
  await pass();
  assert.match((await db.ga_media_uploads.where({ account: acct2.id }).first()).problem, /without its file: give its row a file/);

  // A brief's images: written to the store, the same bytes kept once, then checked.
  const banner = jpeg({ width: 1200, height: 628 });
  const kept = await add("banner.jpg", banner, { client: client.id });
  const brief = await db.mk_briefs.insert({
    images: [
      { name: "hero.png", data: png({ width: 1200, height: 1200 }).toString("base64") },
      { name: "banner again.jpg", data: banner.toString("base64") },
      { name: "no data" },
    ],
  });
  const fromBrief = await db.ga_media_imports.insert({ brief: String(brief.id), client: client.id });
  await pass();
  const b = await db.ga_media_imports.where({ id: fromBrief.id }).first();
  assert.deepEqual([b.status, b.found, b.added], ["done", 2, 1]);
  const hero = await db.ga_media.where({ source: "brief" }).first();
  assert.deepEqual([hero.name, hero.client, hero.source_id, hero.kind], ["hero.png", client.id, `${brief.id}/hero.png`, "picture"]);
  assert.match(hero.file, /^media\/[0-9a-f-]{36}\/hero\.png$/);
  assert.deepEqual(files.get(MEDIA_STORE, hero.file), png({ width: 1200, height: 1200 }));
  await pass();
  assert.deepEqual((await db.ga_media.where({ id: hero.id }).first()).fits, ["SQUARE_MARKETING_IMAGE"]);
  assert.ok(kept);

  // An import that cannot be done says why.
  const bad = await db.ga_media_imports.insert({ brief: "999", client: client.id });
  const none = await db.ga_media_imports.insert({});
  const noClient = await db.ga_media_imports.insert({ brief: String(brief.id) });
  await pass();
  assert.match((await db.ga_media_imports.where({ id: bad.id }).first()).problem, /^there is no brief 999 in mk_briefs$/);
  assert.equal((await db.ga_media_imports.where({ id: none.id }).first()).problem, "Name an account or a brief to bring in");
  assert.equal((await db.ga_media_imports.where({ id: noClient.id }).first()).problem, "A brief's images need a client to belong to");
  assert.equal(uploads(g).length, 0, "an import calls Google for nothing");
});

test("YouTube videos: an address made the id, a bad one said so, and the title from the mirror", async (t) => {
  const { db, acct, context, pass } = await setup(t);
  const byAddress = await db.ga_videos.insert({ youtube_id: "https://youtu.be/aaaaaaaaaaa" });
  const bad = await db.ga_videos.insert({ youtube_id: "https://vimeo.com/1" });
  const kept = await db.ga_videos.insert({ youtube_id: "bbbbbbbbbbb" });
  const twin = await db.ga_videos.insert({ youtube_id: "https://www.youtube.com/watch?v=bbbbbbbbbbb" });
  await pass();
  const a = await db.ga_videos.where({ id: byAddress.id }).first();
  assert.deepEqual([a.youtube_id, a.source, a.problem, a.thumbnail_url, a.title], ["aaaaaaaaaaa", "added", null, "https://i.ytimg.com/vi/aaaaaaaaaaa/hqdefault.jpg", null]);
  assert.match((await db.ga_videos.where({ id: bad.id }).first()).problem, /is neither a YouTube video's id/);
  assert.equal((await db.ga_videos.where({ id: kept.id }).first()).problem, null);
  assert.equal((await db.ga_videos.where({ id: twin.id }).first()).problem, `The video bbbbbbbbbbb is in the library already (row ${kept.id})`);

  // Once an account's video asset has it, its title comes from there.
  await db.ga_assets.insert({ account: acct.id, customer_id: CUSTOMER, resource_name: rn(CUSTOMER, "assets", "80"), type: "YOUTUBE_VIDEO", youtube_video_id: "aaaaaaaaaaa", text: "Sourdough, start to finish" });
  await pass();
  assert.equal((await db.ga_videos.where({ id: byAddress.id }).first()).title, "Sourdough, start to finish");
  // A row changed by a person is checked again.
  await db.ga_videos.where({ id: bad.id }).update({ youtube_id: "ccccccccccc" });
  assert.equal(media.heard(context, "ga_videos", { op: "update", row: { id: bad.id } }), true);
  assert.equal(media.heard(context, "ga_videos", { op: "update", own: true, row: { id: bad.id } }), false);
  await pass();
  assert.equal((await db.ga_videos.where({ id: bad.id }).first()).problem, null);
});
