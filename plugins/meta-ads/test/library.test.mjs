// The media library (MA5.6) against the fake Graph server, the in-memory tables and file store: a
// picture checked and uploaded, a film sent in several parts with a failed part sent again, a film
// that goes on after a restart, a film Meta fails to process, files that fail the checks, and
// imports from an ad account, its ads and a brief, with the mirror's creative media linked.

import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { createRequire } from "node:module";
import { fakeGraph, APP_ID, APP_SECRET } from "./fake-graph.mjs";
import { fakeDb } from "./fake-db.mjs";
import { fakeFiles } from "./fake-files.mjs";
import { jpeg, png, gif, mp4 } from "./media-files.mjs";

const require = createRequire(import.meta.url);
const { Limiter } = require("../ratelimit.js");
const { start, pass, newContext, heard, requestUpload, libraryMedia, downloadable, RETRY_MS, POLL_MS, PART_TRIES } = require("../media.js");
const { KEEP_CHARS } = require("../changes.js");
const { settingsOf } = require("../settings.js");

const T0 = Date.parse("2027-04-01T09:00:00Z");
const STORE = "meta-ads-media";
const md5 = (b) => crypto.createHash("md5").update(b).digest("hex");

/** The Marketing module's briefs, as it declares them (the part read here). */
const BRIEFS = { name: "mk_briefs", fields: [{ name: "title", type: "text" }, { name: "images", type: "json" }] };

/**
 * A fake Meta that takes pictures and films for ad account 111: pictures hashed by their bytes,
 * films in parts of `part` bytes, and a film's processing as `processing` says.
 */
function fakeMeta(g, { part = 1024 * 1024 } = {}) {
  const meta = { images: new Map(), films: new Map(), sessions: new Map(), transfers: [], failNext: [], processing: "ready", library: { images: [], videos: [] }, cdn: new Map() };
  meta.reply = (req) => {
    if (req.url.endsWith("#batch")) return {};
    if (req.path.startsWith("/cdn/")) return meta.cdn.get(req.path) ?? { status: 404, body: { error: { message: "not found" } } };
    if (req.method === "POST" && req.path === "/v27.0/act_111/adimages") {
      const bytes = Buffer.from(req.form.bytes, "base64");
      const hash = md5(bytes);
      meta.images.set(hash, bytes);
      return { images: { bytes: { hash, url: `${g.url}/cdn/i/${hash}.jpg`, width: 1080, height: 1350 } } };
    }
    if (req.method === "POST" && req.path === "/v27.0/act_111/advideos") {
      const f = req.form;
      if (f.upload_phase === "start") {
        const id = String(5000 + meta.sessions.size + 1);
        const session = { id, size: Number(f.file_size), bytes: Buffer.alloc(0), finished: false };
        meta.sessions.set(`s${id}`, session);
        return { video_id: id, upload_session_id: `s${id}`, start_offset: "0", end_offset: String(Math.min(part, session.size)) };
      }
      const session = meta.sessions.get(f.upload_session_id);
      if (!session) return { error: { code: 6000, message: "There was a problem uploading your video file. Please try again.", type: "OAuthException" } };
      if (f.upload_phase === "transfer") {
        const at = Number(f.start_offset);
        meta.transfers.push({ session: f.upload_session_id, at, size: req.files.video_file_chunk.bytes.length });
        const fail = meta.failNext.shift();
        if (fail) return fail;
        assert.equal(at, session.bytes.length, "a part is sent from where Meta asked");
        session.bytes = Buffer.concat([session.bytes, req.files.video_file_chunk.bytes]);
        const next = session.bytes.length;
        return { start_offset: String(next), end_offset: String(Math.min(next + part, session.size)) };
      }
      if (f.upload_phase === "finish") {
        assert.equal(session.bytes.length, session.size, "finished only once Meta has it all");
        session.finished = true;
        meta.films.set(session.id, { bytes: session.bytes, title: f.title });
        return { success: true };
      }
    }
    const one = /^\/v27\.0\/(\d+)$/.exec(req.path);
    if (one && meta.films.has(one[1])) {
      const status = meta.processing === "error"
        ? { video_status: "error", processing_phase: { status: "error", errors: [{ code: 1363008, message: "The video file you selected is in a format that we don't support." }] } }
        : { video_status: meta.processing };
      return { id: one[1], status, length: 14.5, thumbnails: { data: [{ uri: `${g.url}/cdn/t/${one[1]}-a.jpg`, width: 1080, height: 1920, is_preferred: false }, { uri: `${g.url}/cdn/t/${one[1]}-b.jpg`, width: 1080, height: 1920, is_preferred: true }] } };
    }
    if (req.path === "/v27.0/act_111/adimages") return { data: meta.library.images };
    if (req.path === "/v27.0/act_111/advideos") return { data: meta.library.videos };
    const film = /^\/v27\.0\/(\d+)$/.exec(req.path);
    if (film && meta.library.byId?.[film[1]]) return meta.library.byId[film[1]];
    return { error: { code: 100, error_subcode: 33, message: `Unsupported request: ${req.method} ${req.path}`, type: "GraphMethodException" } };
  };
  return meta;
}

async function setup(t, options = {}) {
  const g = await fakeGraph(t);
  const meta = fakeMeta(g, options);
  g.serve([[() => true, meta.reply]]);
  const db = fakeDb([BRIEFS]);
  const files = fakeFiles();
  const conn = await db.ma_connections.insert({ name: "agency", token: "EAAsystemuserfortests" });
  const client = await db.ma_clients.insert({ name: "Client Ltd", currency: "EUR" });
  const other = await db.ma_clients.insert({ name: "Other Ltd", currency: "EUR" });
  const acct = await db.ma_accounts.insert({ meta_id: "111", name: "Account 111", client: client.id, connection: conn.id, currency: "EUR", timezone: "Europe/Copenhagen", reachable: true });
  const errors = [];
  const log = Object.assign(() => {}, { error: (line) => errors.push(line) });
  t.after(() => assert.deepEqual(errors, [], "nothing was logged as an error"));
  let clock = T0;
  const sleeps = [];
  const configuration = { graph_base_url: g.url, video_base_url: g.url, app_id: APP_ID, app_secret: APP_SECRET };
  const fresh = () => newContext(configuration, log, { limiter: new Limiter(), sleep: async (ms) => sleeps.push(ms), now: () => clock });
  let context = fresh();
  const run = async (at = clock) => {
    clock = at;
    return await pass(db, files, context, at);
  };
  /** A change to a table the service watches, as its subscription hears it. */
  const changed = (table, row) => heard(context, table, { table, op: "update", row, own: false });
  /** The service stopped and started again: what it kept in memory is gone. */
  const restart = () => {
    context = fresh();
  };
  /** A file of the library, as an admin's upload would leave it. */
  const add = async (name, bytes, more = {}) => {
    const file = files.put(STORE, `media/upload/${name}`, bytes);
    return await db.ma_media.insert({ name, file, client: client.id, source: "upload", ...more });
  };
  return { g, meta, db, files, conn, client, other, acct, run, restart, changed, add, sleeps, configuration };
}

const row = (db, table, id) => db.data[table].find((r) => r.id === id);
const calls = (g, phase) => g.calls.filter((c) => c.path === "/v27.0/act_111/advideos" && c.method === "POST" && (!phase || c.form?.upload_phase === phase));

test("a picture is checked when added, uploaded when asked, and its ads in the mirror linked", async (t) => {
  const { g, meta, db, files, acct, run, add, changed } = await setup(t);
  const bytes = jpeg({ width: 1080, height: 1350, pad: 5000 });
  const m = await add("spring.jpg", bytes);

  // MA5.1, MA5.2: what it is, and how it does against Meta's specifications.
  await run();
  const checked = row(db, "ma_media", m.id);
  assert.deepEqual(
    [checked.kind, checked.format, checked.content_type, checked.width, checked.height, checked.ratio, checked.size, checked.md5, checked.problem],
    ["image", "jpeg", "image/jpeg", 1080, 1350, "4:5", bytes.length, md5(bytes), null],
  );
  assert.deepEqual(checked.fits, ["feed"]);
  assert.equal(checked.checks.placements.stories, "Meta wants 9:16 in stories; this is 4:5");
  assert.equal(checked.checked_file, checked.file);
  assert.equal(g.calls.length, 0, "checking a file asks Meta nothing");

  // The mirror already has an ad of account 111 showing that picture, and one of another hash.
  const creative = await db.ma_creatives.insert({ meta_id: "901", account: acct.id });
  const shown = await db.ma_creative_media.insert({ creative: creative.id, account: acct.id, position: 0, kind: "image", image_hash: md5(bytes) });
  const other = await db.ma_creative_media.insert({ creative: creative.id, account: acct.id, position: 1, kind: "image", image_hash: "someotherhash" });

  // MA5.3: asked for at the account, uploaded, ready with its hash.
  const up = await requestUpload(db, m.id, acct.id, T0);
  assert.equal((await requestUpload(db, m.id, acct.id, T0)).id, up.id, "asking twice is one upload");
  await run(T0 + 1000);
  const done = row(db, "ma_media_uploads", up.id);
  assert.deepEqual([done.status, done.image_hash, done.problem], ["ready", md5(bytes), null]);
  assert.equal(done.url, `${g.url}/cdn/i/${md5(bytes)}.jpg`);
  assert.deepEqual(meta.images.get(md5(bytes)), bytes, "Meta got the picture's bytes");
  const [post] = g.calls.filter((c) => c.method === "POST");
  assert.equal(post.form.name, "spring.jpg", "named by its format, not twice");

  // Logged before it was sent and completed after, without the bytes.
  assert.equal(db.data.ma_changes.length, 1);
  const change = db.data.ma_changes[0];
  assert.deepEqual([change.method, change.path, change.account_meta_id, change.status, change.who], ["POST", "/act_111/adimages", "111", "done", "media service"]);
  assert.match(change.request.bytes, /^\[\d+ characters, not kept\]$/);
  assert.ok(Buffer.from(bytes).toString("base64").length > KEEP_CHARS);
  assert.equal(change.object, `media ${m.id}: spring.jpg`);
  assert.equal(change.request.access_token, undefined);

  // MA5.1: the mirror's creative media of that hash point at the library's file; the other does not.
  assert.equal(row(db, "ma_creative_media", shown.id).media, m.id);
  assert.equal(row(db, "ma_creative_media", other.id).media, null);
  // And a creative the mirror reads later finds it the same way.
  assert.equal(await libraryMedia(db, acct.id, { image_hash: md5(bytes) }), m.id);
  assert.equal(await libraryMedia(db, acct.id, { image_hash: "someotherhash" }), null);

  // A new file in the row: checked again, and the account's upload asked for again.
  const next = png({ width: 1080, height: 1080 });
  const file = files.put(STORE, "media/upload/square.png", next);
  await db.ma_media.where({ id: m.id }).update({ file });
  await run(T0 + 2000);
  assert.equal(row(db, "ma_media", m.id).ratio, "4:5", "not noticed without the change");
  changed("ma_media", row(db, "ma_media", m.id));
  await run(T0 + 3000);
  const again = row(db, "ma_media_uploads", up.id);
  assert.equal(row(db, "ma_media", m.id).ratio, "1:1");
  assert.deepEqual([again.status, again.image_hash], ["ready", md5(next)], "the new picture was uploaded in the same pass");
});

test("a film is sent in parts, a failed part sent again, then processed, with Meta's still kept", async (t) => {
  const PART = 256 * 1024;
  const { g, meta, db, files, acct, run, add, sleeps } = await setup(t, { part: PART });
  const film = mp4({ width: 1080, height: 1920, seconds: 14.5, frames: 3 * PART + 5000 });
  const m = await add("launch.mp4", film);
  const creative = await db.ma_creatives.insert({ meta_id: "902", account: acct.id });
  const shown = await db.ma_creative_media.insert({ creative: creative.id, account: acct.id, position: 0, kind: "video", video_id: "5001" });
  meta.cdn.set("/cdn/t/5001-b.jpg", jpeg({ width: 1080, height: 1920 }));

  // The second part fails once, as Meta's transient error; then once more by a dropped connection.
  meta.failNext = [null, { status: 500, body: { error: { code: 2, message: "Service temporarily unavailable", is_transient: true } } }, { destroy: true }];
  const up = await requestUpload(db, m.id, acct.id, T0);
  meta.processing = "processing";
  await run();
  assert.equal(row(db, "ma_media", m.id).length, 14.5);
  assert.deepEqual(row(db, "ma_media", m.id).fits, ["stories", "reels"]);

  const sent = meta.transfers.map((x) => x.at);
  assert.deepEqual(sent, [0, PART, PART, PART, 2 * PART, 3 * PART], "each part from where Meta asked, the failed one sent again");
  assert.deepEqual(meta.transfers.map((x) => x.size), [PART, PART, PART, PART, PART, film.length - 3 * PART]);
  assert.equal(sleeps.length, 2, "a wait before each part sent again");
  assert.deepEqual(meta.films.get("5001").bytes, film, "Meta has the whole film, once");
  assert.equal(meta.films.get("5001").title, "launch.mp4");
  // The film was never read whole: a part at a time.
  assert.ok(files.reads.every((r) => r.length <= PART), JSON.stringify(files.reads.filter((r) => r.length > PART)));
  // Every part went to the video host, as a file part of a multipart request.
  assert.ok(calls(g, "transfer").every((c) => c.files.video_file_chunk.filename === "chunk"));

  // The start and the finish are changes; the parts are not.
  assert.deepEqual(db.data.ma_changes.map((c) => [c.request.upload_phase, c.status, c.meta_id]), [["start", "done", "5001"], ["finish", "done", null]]);
  const uploaded = row(db, "ma_media_uploads", up.id);
  assert.deepEqual([uploaded.status, uploaded.video_id, uploaded.sent_bytes, uploaded.upload_session], ["processing", "5001", film.length, null]);
  assert.equal(row(db, "ma_creative_media", shown.id).media, null, "not linked until Meta has processed it");

  // MA5.4: asked about until processed: at once, and then every minute.
  assert.equal(g.calls.filter((c) => c.path === "/v27.0/5001").length, 1);
  await run(T0 + POLL_MS);
  assert.equal(row(db, "ma_media_uploads", up.id).status, "processing");
  await run(T0 + POLL_MS + 1000);
  assert.equal(g.calls.filter((c) => c.path === "/v27.0/5001").length, 2, "not asked again within the minute");
  meta.processing = "ready";
  await run(T0 + 2 * POLL_MS);
  const ready = row(db, "ma_media_uploads", up.id);
  assert.equal(ready.status, "ready");
  assert.equal(ready.thumbnails.length, 2);
  const media = row(db, "ma_media", m.id);
  assert.match(media.thumbnail, /^thumbnails\//);
  assert.deepEqual(files.get(STORE, media.thumbnail), meta.cdn.get("/cdn/t/5001-b.jpg"), "the still Meta prefers is kept");
  assert.equal(row(db, "ma_creative_media", shown.id).media, m.id);
});

test("a film goes on after a restart from where Meta had it, and Meta may say where to go on from", async (t) => {
  const PART = 100 * 1024;
  const { meta, db, run, restart, add } = await setup(t, { part: PART });
  const film = mp4({ width: 1920, height: 1080, seconds: 20, frames: 20 * PART });
  const m = await add("long.mov", film);
  const up = await requestUpload(db, m.id, acct(db), T0);

  // A turn sends sixteen parts, and the next turn's first part fails on every try.
  meta.failNext = [...Array(16).fill(null), ...Array(PART_TRIES).fill({ destroy: true })];
  const first = await run();
  assert.equal(first.more, true, "more to send: the next pass comes soon");
  assert.equal(row(db, "ma_media_uploads", up.id).sent_bytes, 16 * PART);
  await run(T0 + 2000);
  let u = row(db, "ma_media_uploads", up.id);
  assert.deepEqual([u.status, u.sent_bytes, u.upload_session], ["uploading", 16 * PART, "s5001"]);
  assert.match(u.problem, /^Waiting to go on: Meta: no answer/);

  // The service restarts; too soon, nothing happens. Then it goes on in the same session.
  await run(T0 + 3000);
  assert.equal(meta.transfers.length, 16 + PART_TRIES, "an upload waiting for Meta is left alone");
  restart();
  // Meta lost a part, and says so: where to go on from.
  meta.failNext = [{ error: { code: 6001, error_subcode: 1363037, message: "Your video upload timed out before it could be completed.", error_data: JSON.stringify({ start_offset: String(15 * PART), end_offset: String(16 * PART) }) } }];
  const session = meta.sessions.get("s5001");
  session.bytes = session.bytes.subarray(0, 15 * PART);
  await run(T0 + RETRY_MS + 1);
  u = row(db, "ma_media_uploads", up.id);
  assert.deepEqual([u.status, u.video_id, u.problem], ["ready", "5001", null], "finished, and processed at once by this Meta");
  assert.deepEqual(meta.films.get("5001").bytes, film);
  assert.equal(meta.sessions.size, 1, "one session, not a second film");
});

function acct(db) {
  return db.data.ma_accounts[0].id;
}

test("a film Meta fails to process: failed, with Meta's reason, and an alert", async (t) => {
  const { meta, db, add, run } = await setup(t);
  const m = await add("odd.mp4", mp4({ width: 1080, height: 1080, seconds: 6 }));
  const up = await requestUpload(db, m.id, acct(db), T0);
  meta.processing = "error";
  await run();
  await run(T0 + POLL_MS);
  const u = row(db, "ma_media_uploads", up.id);
  assert.equal(u.status, "failed");
  assert.equal(u.problem, "Meta could not process the film: The video file you selected is in a format that we don't support.");
  const [alert] = db.data.ma_alerts;
  assert.deepEqual([alert.kind, alert.object, alert.account, alert.client], ["media_failed", `upload ${up.id}`, acct(db), db.data.ma_clients[0].id]);
  assert.match(alert.message, /^odd\.mp4, uploaded to Account 111: Meta could not process the film/);
  // A failed upload is not tried again by itself.
  const before = meta.transfers.length;
  await run(T0 + 10 * RETRY_MS);
  assert.equal(meta.transfers.length, before);
});

test("files that fail the checks, or are another client's, are never sent to Meta", async (t) => {
  const { g, db, add, run, other } = await setup(t);
  const small = await add("small.jpg", jpeg({ width: 300, height: 300 }));
  const moving = await add("moving.gif", gif({ width: 800, height: 800 }));
  const text = await add("notes.mp4", Buffer.from("not a film at all, whatever its name says"));
  const theirs = await add("theirs.png", png({ width: 1080, height: 1080 }), { client: other.id });
  const ups = [];
  for (const m of [small, moving, text, theirs]) ups.push(await requestUpload(db, m.id, acct(db), T0));
  await run();

  assert.equal(row(db, "ma_media", small.id).problem, "Meta needs pictures of at least 600 × 600 pixels; this is 300 × 300");
  assert.equal(row(db, "ma_media", moving.id).problem, "Meta's ads take JPEG or PNG pictures; this is GIF");
  assert.match(row(db, "ma_media", text.id).problem, /MP4 or MOV films; this is neither/);
  assert.equal(row(db, "ma_media", theirs.id).problem, null);
  const status = ups.map((u) => [row(db, "ma_media_uploads", u.id).status, row(db, "ma_media_uploads", u.id).problem]);
  assert.deepEqual(status.map((s) => s[0]), ["failed", "failed", "failed", "failed"]);
  assert.match(status[0][1], /^It cannot be used in ads: Meta needs pictures of at least 600/);
  assert.equal(status[3][1], "It is another client's file");
  assert.equal(g.calls.length, 0, "Meta was asked nothing");
  assert.equal(db.data.ma_changes.length, 0);
});

test("a picture Meta refuses is failed at once; one Meta did not answer is tried again", async (t) => {
  const { g, meta, db, add, run } = await setup(t);
  const m = await add("a.jpg", jpeg({ width: 1080, height: 1080 }));
  const up = await requestUpload(db, m.id, acct(db), T0);
  g.serve([[(req) => req.method === "POST", { destroy: true }], [() => true, meta.reply]]);
  await run();
  let u = row(db, "ma_media_uploads", up.id);
  assert.equal(u.status, "wanted");
  assert.match(u.problem, /^Waiting to go on/);
  assert.deepEqual(db.data.ma_changes.map((c) => c.status), ["unknown"], "a write with no answer may have been done");

  g.serve([[(req) => req.method === "POST", { error: { code: 100, error_subcode: 1487242, message: "Invalid parameter", error_user_title: "Image Too Small", error_user_msg: "The image is too small." } }], [() => true, meta.reply]]);
  await run(T0 + RETRY_MS + 1);
  u = row(db, "ma_media_uploads", up.id);
  assert.equal(u.status, "failed");
  assert.match(u.problem, /^Meta did not take it: Image Too Small: The image is too small\./);
  assert.deepEqual(db.data.ma_changes.map((c) => c.status), ["unknown", "refused"]);
  assert.equal(db.data.ma_changes[1].error.error_user_title, "Image Too Small");
});

test("importing an ad account: its pictures and films, and its ads' media, each once", async (t) => {
  const { g, meta, db, files, client, add, run } = await setup(t);
  const a = jpeg({ width: 1080, height: 1080, pad: 100 });
  const b = png({ width: 1200, height: 628 });
  const post = jpeg({ width: 1080, height: 1350, pad: 300 });
  const film = mp4({ width: 1080, height: 1920, seconds: 9, frames: 5000 });
  const pageFilm = mp4({ width: 1080, height: 1080, seconds: 4, frames: 3000 });
  for (const [path, bytes] of [["/cdn/a.jpg", a], ["/cdn/b.png", b], ["/cdn/post.jpg", post], ["/cdn/film.mp4", film], ["/cdn/page.mp4", pageFilm]]) meta.cdn.set(path, bytes);
  meta.library.images = [
    { hash: md5(a), name: "a.jpg", url: `${g.url}/cdn/a.jpg`, status: "ACTIVE" },
    { hash: md5(b), name: "b.png", url: `${g.url}/cdn/b.png`, status: "ACTIVE" },
    { hash: "gone", name: "deleted.jpg", url: `${g.url}/cdn/gone.jpg`, status: "DELETED" },
    // Somewhere Meta should never send the module.
    { hash: "elsewhere", name: "elsewhere.jpg", url: "https://example.com/x.jpg", status: "ACTIVE" },
  ];
  meta.library.videos = [{ id: "7001", title: "Brand film", source: `${g.url}/cdn/film.mp4`, length: 9 }];
  meta.library.byId = { 7002: { source: `${g.url}/cdn/page.mp4`, title: "From the page" } };

  // The library has picture b already, uploaded; the mirror has ads showing a, a boosted post's
  // picture (no hash: only its address) and a film of the page that the account's library lacks.
  const have = await add("b.png", b);
  await db.ma_media_uploads.insert({ media: have.id, account: acct(db), status: "ready", image_hash: md5(b) });
  const creative = await db.ma_creatives.insert({ meta_id: "901", account: acct(db) });
  const cm = async (more) => (await db.ma_creative_media.insert({ creative: creative.id, account: acct(db), position: 0, ...more })).id;
  const showsA = await cm({ kind: "image", image_hash: md5(a) });
  const showsPost = await cm({ kind: "image", url: `${g.url}/cdn/post.jpg` });
  const showsPageFilm = await cm({ kind: "video", video_id: "7002" });

  const imp = await db.ma_media_imports.insert({ account: acct(db), requested_at: new Date(T0).toISOString() });
  await run();
  const done = row(db, "ma_media_imports", imp.id);
  assert.equal(done.status, "done");
  assert.deepEqual([done.found, done.added], [6, 4]);
  assert.equal(done.problem, "1 could not be brought in: elsewhere.jpg: will not download from example.com: not Meta's CDN");

  const bySource = Object.fromEntries(db.data.ma_media.map((m) => [m.source_id || m.name, m]));
  assert.equal(db.data.ma_media.length, 5, "b was not brought in again");
  assert.deepEqual(files.get(STORE, bySource[md5(a)].file), a);
  assert.deepEqual(files.get(STORE, bySource["7001"].file), film);
  assert.deepEqual(files.get(STORE, bySource["7002"].file), pageFilm);
  assert.equal(bySource["7002"].name, "From the page");
  for (const m of db.data.ma_media) assert.equal(m.client, client.id);
  assert.deepEqual(db.data.ma_media.map((m) => m.source).sort(), ["account", "account", "ad", "ad", "upload"]);
  // Each, at this account, as Meta knows it: ready, nothing uploaded.
  const ups = db.data.ma_media_uploads.map((u) => [u.status, u.image_hash || u.video_id]).sort();
  assert.deepEqual(ups, [["ready", "7001"], ["ready", "7002"], ["ready", md5(a)], ["ready", md5(b)]].sort());
  assert.equal(db.data.ma_changes.length, 0, "an import writes nothing to Meta");
  // The mirror's media are linked, the post's picture by its address.
  assert.equal(row(db, "ma_creative_media", showsA).media, bySource[md5(a)].id);
  assert.equal(row(db, "ma_creative_media", showsPageFilm).media, bySource["7002"].id);
  const postMedia = row(db, "ma_creative_media", showsPost).media;
  assert.ok(postMedia);
  assert.deepEqual(files.get(STORE, row(db, "ma_media", postMedia).file), post);

  // Checked in the same way as an upload, in the next pass.
  await run(T0 + 1000);
  assert.ok(db.data.ma_media.every((m) => m.checked_file === m.file));
  assert.equal(row(db, "ma_media", bySource["7001"].id).length, 9);

  // Again: nothing new.
  const cdnCalls = g.calls.filter((c) => c.path.startsWith("/cdn/")).length;
  const again = await db.ma_media_imports.insert({ account: acct(db) });
  await run(T0 + 2000);
  assert.deepEqual([row(db, "ma_media_imports", again.id).status, row(db, "ma_media_imports", again.id).added], ["done", 0]);
  assert.equal(g.calls.filter((c) => c.path.startsWith("/cdn/")).length, cdnCalls, "nothing downloaded again");
});

test("importing a brief's images: for a client, once", async (t) => {
  const { db, files, client, run } = await setup(t);
  const hero = png({ width: 1200, height: 628 });
  const square = jpeg({ width: 1080, height: 1080 });
  const brief = await db.mk_briefs.insert({ title: "Spring", images: [{ name: "hero.png", data: hero.toString("base64") }, { name: "square.jpg", data: square.toString("base64") }] });

  const noClient = await db.ma_media_imports.insert({ brief: String(brief.id) });
  const imp = await db.ma_media_imports.insert({ brief: String(brief.id), client: client.id });
  const missing = await db.ma_media_imports.insert({ brief: "999", client: client.id });
  await run();
  assert.deepEqual([row(db, "ma_media_imports", noClient.id).status, row(db, "ma_media_imports", noClient.id).problem], ["failed", "A brief's images need a client to belong to"]);
  assert.deepEqual([row(db, "ma_media_imports", imp.id).status, row(db, "ma_media_imports", imp.id).added], ["done", 2]);
  assert.deepEqual([row(db, "ma_media_imports", missing.id).status, row(db, "ma_media_imports", missing.id).problem], ["failed", "there is no brief 999 in mk_briefs"]);

  const media = db.data.ma_media;
  assert.deepEqual(media.map((m) => [m.name, m.source, m.source_id, m.client]), [["hero.png", "brief", `${brief.id}/hero.png`, client.id], ["square.jpg", "brief", `${brief.id}/square.jpg`, client.id]]);
  assert.deepEqual(files.get(STORE, media[0].file), hero);
  assert.match(media[0].file, /^media\/[0-9a-f-]+\/hero\.png$/);

  const again = await db.ma_media_imports.insert({ brief: String(brief.id), client: client.id });
  await run(T0 + 1000);
  assert.equal(row(db, "ma_media_imports", again.id).added, 0);
  assert.equal(db.data.ma_media.length, 2);
});

test("downloads: Meta's CDN over https only", () => {
  const settings = settingsOf({});
  assert.equal(downloadable("https://scontent-cph2-1.xx.fbcdn.net/v/t45/abc.jpg?oh=1", settings), true);
  assert.equal(downloadable("https://video.xx.fbcdn.net/v/abc.mp4", settings), true);
  assert.equal(downloadable("http://scontent.xx.fbcdn.net/abc.jpg", settings), false);
  assert.equal(downloadable("https://fbcdn.net.example.com/abc.jpg", settings), false);
  assert.equal(downloadable("https://graph.facebook.com/v27.0/me", settings), false);
  assert.equal(downloadable("not an address", settings), false);
  // A test's fake server, over http to this machine, as the settings name it.
  const local = settingsOf({ graph_base_url: "http://127.0.0.1:9999" });
  assert.equal(downloadable("http://127.0.0.1:9999/cdn/a.jpg", local), true);
  assert.equal(downloadable("http://127.0.0.1:9998/cdn/a.jpg", local), false);
});

test("the service starts, checks what is waiting, listens to its three tables, and stops", async (t) => {
  const { db, files, add, configuration } = await setup(t);
  const m = await add("first.png", png({ width: 1080, height: 1080 }));
  const heardOn = [];
  const ctx = {
    db,
    files,
    configuration,
    log: Object.assign(() => {}, { error: () => {} }),
    onTableChange: async (table) => heardOn.push(table),
  };
  const stop = await start(ctx, { limiter: new Limiter() });
  for (let i = 0; i < 100 && !row(db, "ma_media", m.id).checked_at; i++) await new Promise((r) => setTimeout(r, 10));
  await stop();
  assert.equal(row(db, "ma_media", m.id).ratio, "1:1");
  assert.deepEqual(heardOn, ["ma_media", "ma_media_uploads", "ma_media_imports"]);
});
