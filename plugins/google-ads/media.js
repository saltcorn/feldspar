// **The media library** (TODO-google-ads GA6): pictures and logos for ads, kept in the file store
// `google-ads-media` (`ga_media`), checked against Google's specifications when added, uploaded to an
// account as image assets when asked (`ga_media_uploads`), and brought in from an account or a brief
// (`ga_media_imports`); and YouTube videos (`ga_videos`), which are how Google Ads takes films. The
// service `media` does all of it, in passes:
//
// 1. **Checks** (GA6.2). A row whose file or kind has not been checked is read whole (Google takes
//    up to 5120 KB, so a picture fits in the worker) and what it is, and how it does against Google's
//    specifications as a picture or a logo (`checks.js`), is written on the row, with its MD5. A new
//    file sends its uploads back to `wanted`, so the accounts get the new one.
// 2. **Videos.** An id given as a YouTube address is made the id, YouTube's still is named for the
//    screens to show, and the title is taken from an account's video asset of it once the mirror has
//    one. Nothing is fetched from YouTube: the module's network permission is Google Ads' alone.
// 3. **Uploads** (GA6.3). A `wanted` upload is checked first: the file checked and without errors,
//    and of the account's client (or the agency's own). A picture with the same bytes already at the
//    account is not sent again. Otherwise it is sent whole to `AssetService` (`assets:mutate`, the
//    bytes in the request, base64 in JSON), through the change log (`changes.js`): Google answers
//    an image asset's resource name, the asset it already has when it has the same bytes (Google
//    keeps one asset per picture in an account, and drops the new name). When it has them under
//    another name (`CANNOT_MODIFY_ASSET_NAME`), the mirror's asset of the same size is asked for by
//    its own name, which Google answers with it. An upload Google refuses for the picture
//    (`imageError`, `mediaUploadError`) fails at once; one that fails for a passing reason waits a
//    quarter of an hour, and is given up after `MAX_ATTEMPTS`. Once the mirror has read the asset,
//    the upload is linked to its row (`ga_media_uploads.asset`).
// 4. **Imports** (GA6.4), from the mirror and the Marketing module's briefs, with no call to Google:
//    an account's image assets (those of its ads among them: the mirror reads every asset) come in
//    as library rows without a file, ready at that account, and checked from what Google says of
//    them (a logo is one Google uses as one); its YouTube video assets become `ga_videos`; a
//    brief's images (`mk_briefs.images`, through the module's `reads`) are written to the store.
//    Each is brought in once: an asset the account already has an upload of is skipped, and a
//    brief's picture with the same bytes as one of the client's is not kept twice. Up to
//    `IMPORT_PER_TURN` a pass.
//
// The bytes of an account's pictures are not downloaded: Google keeps them on
// `tpc.googlesyndication.com`, which is not one of the module's hosts (GA2.6). A picture brought
// in that way can be used in its own account; to use it in another, give its row a file.

"use strict";

const crypto = require("node:crypto");
const { Buffer } = require("node:buffer");
const gads = require("./gads.js");
const { probe, sniff, EXTENSION } = require("./probe.js");
const { check, SPECS, formatOfMime } = require("./checks.js");
const { changeLog } = require("./changes.js");
const { settingsOf } = require("./settings.js");
const { MEDIA_STORE, MEDIA_FOLDER } = require("./tables.js");

const MINUTE_MS = 60 * 1000;
const iso = (ms) => new Date(ms).toISOString();

/** How often the service looks for work, and how soon it goes on when some is left. */
const INTERVAL_MS = MINUTE_MS;
const SOON_MS = 2000;

/** Files checked a pass. */
const CHECKS_PER_PASS = 20;
/** The bytes read of a file too large for Google, to say what it is. */
const HEAD_BYTES = 64 * 1024;
/** Uploads sent a pass. */
const UPLOADS_PER_PASS = 20;
/** Uploads that failed for a passing reason before one is given up. */
const MAX_ATTEMPTS = 5;
/** How long an upload or import that failed for a passing reason is left alone. */
const RETRY_MS = 15 * MINUTE_MS;
/** Items brought in a pass, per import. */
const IMPORT_PER_TURN = 50;

const ROWS = 1000;

const said = (e) => (e && e.message) || String(e);
/** A failure that passes: tried again later. */
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered || e.nothing_done || e.waiting));
/** Google refused the credentials or the access: the health service's business, so this waits. */
const accessRefused = (e) => e instanceof gads.GoogleAdsError && (e.access || e.status === 401 || e.status === 403 || e.codes.some((c) => c.startsWith("authorizationError.") || c.startsWith("authenticationError.")));
/** Google refused the picture itself: sending the same bytes again would not help. */
const pictureRefused = (e) => e instanceof gads.GoogleAdsError && e.codes.some((c) => c.startsWith("imageError.") || c.startsWith("mediaUploadError.") || c.startsWith("mediaFileError."));

const chunks = (values, n = ROWS) => {
  const out = [];
  for (let i = 0; i < values.length; i += n) out.push(values.slice(i, i + n));
  return out;
};

//
// The store
//

const safeName = (name) =>
  String(name || "file")
    .replace(/[^A-Za-z0-9._-]+/g, "-")
    .replace(/^[-.]+|-+$/g, "")
    .slice(0, 80) || "file";

/** A name without the extension it may have, which the file's format gives anew. */
const bareName = (name) => safeName(name).replace(/\.[A-Za-z0-9]{2,4}$/, "") || "file";

/** A new path in the library's folder for a file called `name`. */
const newPath = (name) => `${MEDIA_FOLDER}/${crypto.randomUUID()}/${safeName(name)}`;

async function readFile(files, path, offset, length) {
  return Buffer.from(await files.read(MEDIA_STORE, path, length === undefined ? {} : { offset, length }));
}

const md5Of = (bytes) => crypto.createHash("md5").update(bytes).digest("hex");

//
// Asking for an upload (what publishing a launch does, GA11.3)
//

/** Ask for a file of the library at an account: the upload row, made `wanted` if there was none. */
async function requestUpload(db, media, account, now = Date.now()) {
  const have = await db.ga_media_uploads.where({ media, account }).first();
  if (have) return have;
  return await db.ga_media_uploads.insert({ media, account, status: "wanted", requested_at: iso(now) });
}

//
// 1. Checks
//

/** What a row says of itself, for a picture brought in without its file. */
const factsOfRow = (row) => ({ format: row.format, width: row.width, height: row.height, size: row.size, animated: !!row.animated });

/**
 * Check a row: read its file and write what it is and how it does against Google's specifications,
 * as its kind. A row without a file (brought in from an account) is checked from what Google said
 * of it. When the row had been checked with another file, its uploads are asked for again.
 */
async function inspect(db, files, row, now) {
  const done = { checked_file: row.file || null, checked_kind: row.kind, checked_at: iso(now) };
  if (!row.file) {
    const checks = check(factsOfRow(row), row.kind);
    await db.ga_media.where({ id: row.id }).update({ ...done, ratio: checks.ratio, checks, fits: checks.fits, problem: checks.errors.length ? checks.errors.join("; ") : null });
    return;
  }
  const stat = await files.stat(MEDIA_STORE, row.file);
  if (!stat) {
    await db.ga_media.where({ id: row.id }).update({ ...done, problem: "Its file is not in the store", checks: null, fits: null });
    return;
  }
  const size = stat.size;
  const whole = size <= SPECS.max_bytes;
  const bytes = whole ? await readFile(files, row.file) : await readFile(files, row.file, 0, Math.min(size, HEAD_BYTES));
  const facts = probe(bytes);
  facts.size = size;
  const checks = check(facts, row.kind);
  await db.ga_media.where({ id: row.id }).update({
    ...done,
    format: facts.format,
    content_type: facts.content_type,
    width: facts.width,
    height: facts.height,
    ratio: checks.ratio,
    size,
    animated: facts.animated,
    md5: whole ? md5Of(bytes) : null,
    checks,
    fits: checks.fits,
    problem: checks.errors.length ? checks.errors.join("; ") : null,
  });
  if (row.checked_file && row.checked_file !== row.file) {
    // A new file: the accounts get it on their next upload.
    await db.ga_media_uploads.where({ media: row.id }).update({
      status: "wanted", asset_resource: null, asset: null, reused: null, attempts: 0, problem: null, uploaded_at: null, requested_at: iso(now),
    });
  }
}

/** Whether a row's checks are of its file and kind as they are now. */
const fresh = (r) => r.checked_at && (r.checked_file || null) === (r.file || null) && r.checked_kind === r.kind;

/**
 * The rows to check: those never checked, those a change named, and, at the service's first pass,
 * every row, for files changed while it was stopped.
 */
async function unchecked(db, context) {
  const rows = new Map();
  for (const r of await db.ga_media.where({ checked_at: null }).limit(ROWS).rows()) rows.set(r.id, r);
  if (context.dirty.size) {
    for (const part of chunks([...context.dirty])) for (const r of await db.ga_media.where({ id: { in: part } }).limit(ROWS).rows()) rows.set(r.id, r);
    context.dirty.clear();
  }
  if (!context.scanned) {
    for (let after = 0; ; ) {
      const page = await db.ga_media.where({ id: { gt: after } }).orderBy("id").limit(ROWS).rows();
      for (const r of page) rows.set(r.id, r);
      if (page.length < ROWS) break;
      after = page[page.length - 1].id;
    }
    context.scanned = true;
  }
  return [...rows.values()].filter((r) => !fresh(r) && (r.file || r.source === "account"));
}

/** Check the files not checked yet, a few a pass. Answers whether more are left. */
async function checkSome(db, files, context, now) {
  const rows = await unchecked(db, context);
  for (const row of rows.slice(CHECKS_PER_PASS)) context.dirty.add(row.id);
  for (const row of rows.slice(0, CHECKS_PER_PASS)) {
    if (context.stopped()) return true;
    try {
      await inspect(db, files, row, now);
    } catch (e) {
      context.log.error(`google-ads: could not check ${row.name}: ${said(e)}`);
      await db.ga_media.where({ id: row.id }).update({ checked_file: row.file || null, checked_kind: row.kind, checked_at: iso(now), problem: `It could not be checked: ${said(e)}` });
    }
  }
  return rows.length > CHECKS_PER_PASS;
}

//
// 2. Videos
//

const YOUTUBE_ID = /^[A-Za-z0-9_-]{11}$/;

/** The id of a YouTube video given as its id or its address, or null. */
function youtubeId(value) {
  const v = String(value || "").trim();
  if (YOUTUBE_ID.test(v)) return v;
  let u;
  try {
    u = new URL(v.includes("://") ? v : `https://${v}`);
  } catch {
    return null;
  }
  const host = u.hostname.replace(/^(www|m|music)\./, "");
  let id = null;
  if (host === "youtu.be") id = u.pathname.split("/")[1];
  else if (host === "youtube.com" || host === "youtube-nocookie.com") {
    if (u.pathname === "/watch") id = u.searchParams.get("v");
    else {
      const m = /^\/(?:shorts|embed|live|v)\/([^/?#]+)/.exec(u.pathname);
      id = m && m[1];
    }
  }
  return id && YOUTUBE_ID.test(id) ? id : null;
}

/** YouTube's still of a video, for the screens to show (the browser fetches it, not the module). */
const thumbnailOf = (id) => `https://i.ytimg.com/vi/${id}/hqdefault.jpg`;

/** The titles the mirror's video assets give, by YouTube id. */
async function mirroredTitles(db, ids) {
  const titles = new Map();
  for (const part of chunks(ids)) {
    for (const a of await db.ga_assets.where({ youtube_video_id: { in: part } }).limit(ROWS).rows()) {
      if (a.text && !titles.has(a.youtube_video_id)) titles.set(a.youtube_video_id, a.text);
    }
  }
  return titles;
}

/** Check the videos not checked yet, and give those without a title the mirror's. */
async function videoSome(db, context, now) {
  const rows = new Map();
  for (const r of await db.ga_videos.where({ checked_at: null }).limit(ROWS).rows()) rows.set(r.id, r);
  if (context.dirtyVideos.size) {
    for (const part of chunks([...context.dirtyVideos])) for (const r of await db.ga_videos.where({ id: { in: part } }).limit(ROWS).rows()) rows.set(r.id, r);
    context.dirtyVideos.clear();
  }
  for (const row of rows.values()) {
    const id = youtubeId(row.youtube_id);
    if (!id) {
      await db.ga_videos.where({ id: row.id }).update({ checked_at: iso(now), problem: `${JSON.stringify(row.youtube_id)} is neither a YouTube video's id (11 letters, digits, - and _) nor its address`, thumbnail_url: null });
      continue;
    }
    const done = { checked_at: iso(now), problem: null, thumbnail_url: thumbnailOf(id) };
    if (id !== row.youtube_id) {
      const other = await db.ga_videos.where({ youtube_id: id }).first();
      if (other) {
        await db.ga_videos.where({ id: row.id }).update({ ...done, problem: `The video ${id} is in the library already (row ${other.id})` });
        continue;
      }
      done.youtube_id = id;
    }
    if (row.source === null) done.source = "added";
    await db.ga_videos.where({ id: row.id }).update(done);
  }
  const untitled = (await db.ga_videos.where({ title: null, problem: null }).limit(ROWS).rows()).filter((r) => YOUTUBE_ID.test(r.youtube_id));
  if (untitled.length) {
    const titles = await mirroredTitles(db, untitled.map((r) => r.youtube_id));
    for (const r of untitled) if (titles.has(r.youtube_id)) await db.ga_videos.where({ id: r.id }).update({ title: titles.get(r.youtube_id) });
  }
}

//
// 3. Uploads
//

/** Why a file cannot be uploaded to an account now, or null. `wait` when it is only not yet. */
function notReady(media, acct) {
  if (!media) return { problem: "The file is no longer in the media library" };
  if (!media.file) {
    return media.source === "account"
      ? { problem: "It was brought in from another account without its file: give its row a file to use it here" }
      : { problem: "It has no file" };
  }
  if (!fresh(media)) return { wait: true };
  if (media.problem) return { problem: `It cannot be used in ads: ${media.problem}` };
  if (!media.md5) return { problem: "It could not be read whole" };
  if (media.client !== null && acct.client !== null && media.client !== acct.client) return { problem: "It is another client's file" };
  return null;
}

/** The asset an account has of these bytes already, by an upload of the library: its resource name, or null. */
async function sameBytesAt(db, media, acct) {
  const twins = (await db.ga_media.where({ md5: media.md5 }).limit(ROWS).rows()).map((m) => m.id).filter((id) => id !== media.id);
  for (const part of chunks(twins)) {
    const up = await db.ga_media_uploads.where({ account: acct.id, status: "ready", media: { in: part } }).first();
    if (up && up.asset_resource) return up.asset_resource;
  }
  return null;
}

/** The name an image asset is given: the library's name and the start of its fingerprint, so names do not clash. */
const assetName = (media) => `${String(media.name).trim().slice(0, 100)} (${media.md5.slice(0, 8)})`;

/** The operation that makes an image asset of a picture: its bytes, base64 in JSON (proto3's `bytes`). */
const imageOperation = (name, bytes) => ({ create: { name, type: "IMAGE", imageAsset: { data: Buffer.from(bytes).toString("base64") } } });

/** Send a picture to an account as an image asset: its resource name. */
async function sendImage(acct, media, bytes, name, cfg) {
  const operation = imageOperation(name, bytes);
  const answer = await gads.mutate(acct.customer_id, "assets", [operation], cfg, { login: acct.login_customer_id || null, object: `media ${media.id}: ${media.name}` });
  const o = answer.operations[0];
  if (!o || !o.ok || !o.resource_name) throw new Error(`Google did not name the image asset${o && o.error ? `: ${o.error}` : ""}`);
  return o.resource_name;
}

/** One upload. */
async function uploadOne(db, files, up, acct, cfg, now) {
  const media = await db.ga_media.where({ id: up.media }).first();
  const blocked = notReady(media, acct);
  if (blocked && blocked.wait) return;
  if (blocked) {
    await db.ga_media_uploads.where({ id: up.id }).update({ status: "failed", problem: blocked.problem });
    return;
  }
  if (!up.requested_at) await db.ga_media_uploads.where({ id: up.id }).update({ requested_at: iso(now) });
  let resource = await sameBytesAt(db, media, acct);
  let reused = !!resource;
  if (!resource) {
    const bytes = await readFile(files, media.file);
    if (md5Of(bytes) !== media.md5) {
      // The file changed under the row: checked again first.
      await db.ga_media.where({ id: media.id }).update({ checked_at: null });
      return;
    }
    try {
      resource = await sendImage(acct, media, bytes, assetName(media), cfg);
    } catch (e) {
      if (!(e instanceof gads.GoogleAdsError) || !e.codes.includes("assetError.CANNOT_MODIFY_ASSET_NAME")) throw e;
      // Google has these bytes under another name: the mirror's asset of the same size, by its name.
      const twin = await db.ga_assets
        .where({ account: acct.id, type: "IMAGE", at_google: true, file_size: media.size, width: media.width, height: media.height })
        .first();
      if (!twin || !twin.name) {
        // Not an attempt: the mirror's next whole read (daily) brings the asset, and its name.
        e.message = `Google has this picture already, under another name, and the mirror has not read that asset yet: tried again after its next read. ${e.message}`;
        e.waiting = true;
        throw e;
      }
      resource = await sendImage(acct, media, await readFile(files, media.file), twin.name, cfg);
    }
    reused = reused || !!(await db.ga_assets.where({ resource_name: resource }).first()) || !!(await db.ga_media_uploads.where({ account: acct.id, asset_resource: resource }).first());
  }
  const mirrored = await db.ga_assets.where({ resource_name: resource }).first();
  await db.ga_media_uploads.where({ id: up.id }).update({
    status: "ready", asset_resource: resource, asset: mirrored ? mirrored.id : null, reused, problem: null, uploaded_at: iso(now),
  });
}

/** Link ready uploads to the mirror's asset rows, once the mirror has read them. */
async function linkAssets(db) {
  const rows = await db.ga_media_uploads.where({ status: "ready", asset: null }).limit(ROWS).rows();
  const names = rows.map((r) => r.asset_resource).filter(Boolean);
  const byName = new Map();
  for (const part of chunks(names)) for (const a of await db.ga_assets.where({ resource_name: { in: part } }).limit(ROWS).rows()) byName.set(a.resource_name, a.id);
  for (const r of rows) if (byName.has(r.asset_resource)) await db.ga_media_uploads.where({ id: r.id }).update({ asset: byName.get(r.asset_resource) });
}

/** The uploads that are wanted, a few a pass. Answers whether more are left. */
async function uploadSome(db, files, context, reach, now) {
  const rows = await db.ga_media_uploads.where({ status: "wanted" }).orderBy("id").limit(ROWS).rows();
  let sent = 0;
  let more = false;
  for (const up of rows) {
    if (context.stopped()) return true;
    const key = `upload:${up.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    if (sent >= UPLOADS_PER_PASS) {
      more = true;
      break;
    }
    const acct = reach.accounts.get(up.account);
    if (!acct) {
      const problem = "The account is not an open client account reached by an enabled connection";
      if (up.problem !== problem) await db.ga_media_uploads.where({ id: up.id }).update({ problem });
      continue;
    }
    sent += 1;
    try {
      await uploadOne(db, files, up, acct, reach.cfg(acct), now);
      context.waits.delete(key);
    } catch (e) {
      context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
      const attempts = (up.attempts || 0) + 1;
      if (passing(e) || accessRefused(e)) {
        await db.ga_media_uploads.where({ id: up.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else if (pictureRefused(e) || e.final || attempts >= MAX_ATTEMPTS) {
        await db.ga_media_uploads.where({ id: up.id }).update({ status: "failed", attempts, problem: `Google did not take it: ${said(e)}` });
      } else {
        await db.ga_media_uploads.where({ id: up.id }).update({ attempts, problem: `Will try again: ${said(e)}` });
      }
      if (!(e instanceof gads.GoogleAdsError) && !passing(e)) context.log.error(`google-ads: upload ${up.id}: ${said(e)}`);
    }
  }
  await linkAssets(db);
  return more;
}

//
// 4. Imports
//

const LOGO_FIELDS = new Set(["LOGO", "LANDSCAPE_LOGO", "BUSINESS_LOGO"]);

/** What an import of an account brings in: its image and YouTube video assets, as the mirror has them. */
async function accountItems(db, acct) {
  const assets = [];
  for (let after = 0; ; ) {
    const page = await db.ga_assets.where({ account: acct.id, at_google: true, id: { gt: after } }).orderBy("id").limit(ROWS).rows();
    for (const a of page) if (a.type === "IMAGE" || a.type === "YOUTUBE_VIDEO") assets.push(a);
    if (page.length < ROWS) break;
    after = page[page.length - 1].id;
  }
  // A picture Google uses as a logo somewhere is a logo.
  const logos = new Set();
  for (const part of chunks(assets.filter((a) => a.type === "IMAGE").map((a) => a.id))) {
    for (const l of await db.ga_asset_links.where({ asset: { in: part } }).limit(ROWS).rows()) if (LOGO_FIELDS.has(l.field_type)) logos.add(l.asset);
  }
  return assets.map((a) =>
    a.type === "IMAGE"
      ? { type: "image", asset: a, kind: logos.has(a.id) ? "logo" : "picture", name: a.name || `picture ${a.google_id}` }
      : { type: "video", asset: a, name: a.text || a.youtube_video_id },
  );
}

/** What an import of a brief brings in: its images, as the Marketing module keeps them. */
async function briefItems(db, settings, brief) {
  const table = db[settings.briefs_table];
  if (!table) throw new Error(`the briefs table ${settings.briefs_table} cannot be read: save the module's settings so it may`);
  const row = await table.where({ id: Number(brief) }).first();
  if (!row) throw new Error(`there is no brief ${brief} in ${settings.briefs_table}`);
  let images = row.images;
  if (typeof images === "string") images = JSON.parse(images);
  return (Array.isArray(images) ? images : [])
    .filter((i) => i && typeof i.data === "string")
    .map((i, n) => ({ type: "brief", name: i.name || `image ${n + 1}`, data: i.data, source_id: `${brief}/${i.name || n + 1}` }));
}

/** Bring one item into the library. Answers whether it was new. */
async function bringIn(db, files, item, acct, client, now) {
  if (item.type === "video") {
    const id = item.asset.youtube_video_id;
    if (!id || (await db.ga_videos.where({ youtube_id: id }).first())) return false;
    await db.ga_videos.insert({ youtube_id: id, client, title: item.asset.text, thumbnail_url: thumbnailOf(id), source: "account", checked_at: iso(now) });
    return true;
  }
  if (item.type === "image") {
    const a = item.asset;
    if (await db.ga_media_uploads.where({ account: acct.id, asset_resource: a.resource_name }).first()) return false;
    let media = await db.ga_media.where({ source: "account", source_id: a.resource_name }).first();
    const added = !media;
    if (!media) {
      const format = formatOfMime(a.mime_type);
      media = await db.ga_media.insert({
        name: item.name, kind: item.kind, client, format, content_type: format && format !== "unknown" ? `image/${format}` : null,
        width: a.width, height: a.height, size: a.file_size, animated: false, image_url: a.image_url, source: "account", source_id: a.resource_name,
      });
      await inspect(db, files, media, now);
    }
    await db.ga_media_uploads.insert({ media: media.id, account: acct.id, status: "ready", asset_resource: a.resource_name, asset: a.id, reused: true, requested_at: iso(now) });
    return added;
  }
  // A brief's image: kept once per client.
  if (await db.ga_media.where({ source: "brief", source_id: item.source_id, client }).first()) return false;
  const bytes = Buffer.from(item.data, "base64");
  const md5 = md5Of(bytes);
  if (await db.ga_media.where({ md5, client }).first()) return false;
  const ext = EXTENSION[sniff(bytes)] || "jpg";
  const path = await files.write(MEDIA_STORE, newPath(`${bareName(item.name)}.${ext}`), bytes);
  await db.ga_media.insert({ name: item.name, kind: "picture", file: path, client, source: "brief", source_id: item.source_id, md5 });
  return true;
}

/** A turn for each import that is wanted or under way. Answers whether more is left. */
async function importSome(db, files, context, settings, now) {
  const rows = await db.ga_media_imports.where({ status: { in: ["wanted", "running"] } }).orderBy("id").limit(ROWS).rows();
  let more = false;
  for (const imp of rows) {
    if (context.stopped()) return true;
    const key = `import:${imp.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const fail = async (problem) => {
      context.imports.delete(imp.id);
      await db.ga_media_imports.where({ id: imp.id }).update({ status: "failed", problem, done_at: iso(now) });
    };
    const acct = imp.account !== null ? await db.ga_accounts.where({ id: imp.account }).first() : null;
    if (imp.account === null && !imp.brief) {
      await fail("Name an account or a brief to bring in");
      continue;
    }
    if (imp.account !== null && !acct) {
      await fail("There is no such account");
      continue;
    }
    const client = imp.client ?? (acct ? acct.client : null);
    if (client === null) {
      await fail(acct ? "The account has no client: give it one, or name the client on the import" : "A brief's images need a client to belong to");
      continue;
    }
    if (acct && !acct.mirror_full_at) {
      const problem = "Waiting for the mirror's first whole read of the account";
      if (imp.problem !== problem) await db.ga_media_imports.where({ id: imp.id }).update({ problem });
      continue;
    }
    try {
      let job = context.imports.get(imp.id);
      if (!job) {
        const items = acct ? await accountItems(db, acct) : [];
        if (imp.brief) items.push(...(await briefItems(db, settings, imp.brief)));
        job = { items, found: items.length, added: 0, problems: [] };
        context.imports.set(imp.id, job);
        await db.ga_media_imports.where({ id: imp.id }).update({ status: "running", found: job.found, added: 0, problem: null, requested_at: imp.requested_at || iso(now) });
      }
      for (let n = 0; n < IMPORT_PER_TURN && job.items.length; n++) {
        if (context.stopped()) return true;
        const item = job.items[0];
        try {
          if (await bringIn(db, files, item, acct, client, now)) job.added += 1;
        } catch (e) {
          job.problems.push(`${item.name}: ${said(e)}`);
        }
        job.items.shift();
      }
      const problem = job.problems.length ? `${job.problems.length} could not be brought in: ${job.problems.slice(0, 5).join("; ")}${job.problems.length > 5 ? "; …" : ""}` : null;
      if (job.items.length) {
        more = true;
        await db.ga_media_imports.where({ id: imp.id }).update({ added: job.added, problem });
      } else {
        context.imports.delete(imp.id);
        await db.ga_media_imports.where({ id: imp.id }).update({ status: "done", added: job.added, problem, done_at: iso(now) });
        if (job.added) context.log(`google-ads: import ${imp.id}: ${job.added} of ${job.found} brought in`);
      }
    } catch (e) {
      await fail(said(e));
    }
  }
  return more;
}

//
// The service
//

/** The accounts uploads may go to, each with a connection whose writes go through the change log. */
async function reachOf(db, settings, context) {
  const { conns, accounts } = await require("./sync.js").mirrored(db);
  const byId = new Map(accounts.map((a) => [a.id, a]));
  const cfg = (acct) =>
    gads.connection(settings, conns.get(acct.connection).credentials, { ...context.extra, changes: changeLog(db, { who: "media service", now: context.extra.now }) });
  return { accounts: byId, cfg };
}

/** What the service keeps between passes. */
const newContext = (configuration, log, extra) => ({
  configuration,
  log,
  extra: extra || {},
  imports: new Map(),
  waits: new Map(),
  dirty: new Set(),
  dirtyVideos: new Set(),
  scanned: false,
  stopped: () => false,
});

/** A change to one of the tables the service watches, by someone else: whether it gives the service work. */
function heard(context, table, change) {
  if (change.own || change.op === "delete") return false;
  if (table === "ga_media" && change.row && change.row.id) context.dirty.add(change.row.id);
  if (table === "ga_videos" && change.row && change.row.id) context.dirtyVideos.add(change.row.id);
  return true;
}

/**
 * One pass: checks, videos, uploads, imports. Answers `{ more }`: whether something is left that
 * the next pass should come soon for.
 */
async function pass(db, files, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  let more = await checkSome(db, files, context, now);
  await videoSome(db, context, now);
  const reach = await reachOf(db, settings, context);
  more = (await uploadSome(db, files, context, reach, now)) || more;
  more = (await importSome(db, files, context, settings, now)) || more;
  return { more };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `quota`, `now`). */
async function start(ctx, extra) {
  let timer = null;
  let stopped = false;
  let running = false;
  let again = false;
  const context = newContext(ctx.configuration, ctx.log, extra);
  context.stopped = () => stopped;
  const schedule = (ms) => {
    if (stopped) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  async function run() {
    timer = null;
    running = true;
    again = false;
    let more = false;
    try {
      more = (await pass(ctx.db, ctx.files, context, context.extra.now ? context.extra.now() : Date.now())).more;
    } catch (e) {
      ctx.log.error(`google-ads: media: ${said(e)}`);
    }
    running = false;
    schedule(more || again ? SOON_MS : INTERVAL_MS);
  }
  // A new file, video, upload or import is seen to at once, not at the next pass.
  if (typeof ctx.onTableChange === "function") {
    for (const table of ["ga_media", "ga_media_uploads", "ga_media_imports", "ga_videos"]) {
      await ctx.onTableChange(table, (change) => {
        if (!heard(context, table, change)) return;
        if (running) again = true;
        else schedule(SOON_MS);
      });
    }
  }
  schedule(0);
  return async () => {
    stopped = true;
    if (timer) clearTimeout(timer);
  };
}

module.exports = { MAX_ATTEMPTS, RETRY_MS, UPLOADS_PER_PASS, youtubeId, assetName, imageOperation, requestUpload, inspect, newContext, heard, pass, start };
