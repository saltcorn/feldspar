// **The media library** (TODO-meta-ads MA5): pictures and films for ads, kept in the file store
// `meta-ads-media` (`ma_media`), checked against Meta's specifications when added, uploaded to an ad
// account when asked (`ma_media_uploads`), and brought in from an ad account or a brief
// (`ma_media_imports`). The service `media` does all of it, in passes:
//
// 1. **Checks** (MA5.2). A row whose file has not been checked (a new row, or a new file) is read:
//    a picture whole (Meta takes up to 30 MB), a film a part at a time (`probe.js`), so a film
//    larger than the worker's heap is never in it. What it is and how it does against Meta's
//    specifications (`checks.js`) is written on the row. A new file sends its uploads back to
//    `wanted`, so ad accounts get the new one.
// 2. **Uploads** (MA5.3, MA5.4). A `wanted` upload is checked first: the file checked and without
//    errors, and of the ad account's client (or the agency's own). A picture is sent whole to
//    `/act_<id>/adimages` and is ready with its hash. A film goes by Meta's chunked upload to
//    `/act_<id>/advideos` on the video host: a session is started, parts are sent as Meta asks for
//    them, up to `PARTS_PER_TURN` a pass so other uploads and accounts go on, and the session is
//    finished. Where it has got to is on the row (`upload_session`, `sent_bytes`, `chunk_end`), so
//    it goes on after a restart. A part that fails is sent again, up to `PART_TRIES` times, from
//    where Meta says when it says; an upload that fails part way is tried again a quarter of an
//    hour later, from the start of a new session, and given up after `MAX_ATTEMPTS`. The session's
//    start and finish are changes in `ma_changes`, like the picture's upload.
// 3. **Processing** (MA5.4). A film Meta is processing is asked about every minute, fifty to a
//    call, until it is ready (its stills kept, and the preferred one downloaded as the row's
//    thumbnail) or failed (with Meta's reasons, and an alert). A day is long enough to wait.
// 4. **Imports** (MA5.5). An ad account's pictures and films at Meta, the media of its ads in the
//    mirror (MA3.4) that the library does not have yet (a boosted post's picture, a film of a
//    page), or a brief's images (`mk_briefs.images`, through the module's `reads`), each brought
//    in once: a picture or film the ad account already has an upload row for is not downloaded
//    again, and a picture with the same bytes as one of the client's is not kept twice. Up to
//    `IMPORT_PER_TURN` files a pass.
//
// Whenever an ad account's image hash or video id becomes known, the mirror's creative media of
// that account with the same hash or id is linked to the library's row (`ma_creative_media.media`).
//
// Downloads are from Meta's CDN only (`*.fbcdn.net`), and never carry the token.

"use strict";

const crypto = require("node:crypto");
const { Buffer } = require("node:buffer");
const graph = require("./graph.js");
const { probe, sniff, EXTENSION } = require("./probe.js");
const { check, SPECS } = require("./checks.js");
const { changeLog } = require("./changes.js");
const { settingsOf } = require("./settings.js");
const alerts = require("./alerts.js");
const { MEDIA_STORE, MEDIA_FOLDER, THUMBNAIL_FOLDER } = require("./tables.js");

const MINUTE_MS = 60 * 1000;
const iso = (ms) => new Date(ms).toISOString();

/** How often the service looks for work, and how soon it goes on when some is left. */
const INTERVAL_MS = MINUTE_MS;
const SOON_MS = 2000;

/** Files checked a pass. */
const CHECKS_PER_PASS = 20;
/** The first bytes read of a file, to say what it is. */
const HEAD_BYTES = 64 * 1024;

/** Parts of a film sent a pass, per upload, and how often one part is tried. */
const PARTS_PER_TURN = 16;
const PART_TRIES = 3;
/** Uploads that failed part way before one is given up. */
const MAX_ATTEMPTS = 5;
/** How long an upload or import that failed for a passing reason is left alone. */
const RETRY_MS = 15 * MINUTE_MS;

/** How often a film being processed is asked about, and for how long. */
const POLL_MS = MINUTE_MS;
const PROCESSING_MAX_MS = 24 * 60 * MINUTE_MS;

/** Files brought in a pass, per import, and how many pages of an account's library are listed. */
const IMPORT_PER_TURN = 20;
const LIST_PAGES = 100;

const ROWS = 1000;

/** Meta says the token itself is no good; the health service deals with it. */
const tokenRefused = (e) => +e?.code === 190 || +e?.code === 102;
/** A failure that passes: tried again later, going on from where it stopped. */
const passing = (e) => !!(e?.rate || e?.rate_limited || e?.transient || e?.unanswered);
const said = (e) => (e && e.message) || String(e);

//
// The store
//

/** A part of a file of the store. */
async function readPart(files, path, offset, length) {
  return Buffer.from(await files.read(MEDIA_STORE, path, { offset, length }));
}

const safeName = (name) =>
  String(name || "file")
    .replace(/[^A-Za-z0-9._-]+/g, "-")
    .replace(/^[-.]+|-+$/g, "")
    .slice(0, 80) || "file";

/** A name without the extension it may have, which the file's format gives anew. */
const bareName = (name) => safeName(name).replace(/\.[A-Za-z0-9]{2,4}$/, "") || "file";

/** A new path in the library's folder for a file called `name`. */
const newPath = (folder, name) => `${folder}/${crypto.randomUUID()}/${safeName(name)}`;

//
// Downloads from Meta's CDN
//

/**
 * Whether `url` may be downloaded from: Meta's CDN, over https, or the Graph address of the
 * settings when that is this machine (a test's fake Graph server). Nothing else: an address Meta
 * gives is still only followed to Meta.
 */
function downloadable(url, settings) {
  let u;
  try {
    u = new URL(url);
  } catch {
    return false;
  }
  if (u.protocol === "http:" && u.origin === settings.graph_base_url) return true;
  return u.protocol === "https:" && (u.hostname.endsWith(".fbcdn.net") || u.hostname === "fbcdn.net");
}

/** Count what passes through, and stop at `max` bytes. */
async function* capped(stream, max, what) {
  let n = 0;
  for await (const chunk of stream) {
    n += chunk.length;
    if (n > max) throw new Error(`${what} is larger than Meta's ${Math.round(max / (1024 * 1024))} MB`);
    yield chunk;
  }
}

/** Fetch a file from Meta's CDN, without a token: the response. */
async function download(url, settings, extra) {
  if (!downloadable(url, settings)) throw new Error(`will not download from ${new URL(url).host}: not Meta's CDN`);
  const response = await (extra.fetch || fetch)(url, { signal: AbortSignal.timeout(10 * MINUTE_MS) });
  if (!response.ok) throw new Error(`Meta's CDN answered HTTP ${response.status}`);
  return response;
}

/** A picture from Meta's CDN, as bytes. */
async function downloadBytes(url, settings, extra) {
  const response = await download(url, settings, extra);
  const length = Number(response.headers.get("content-length"));
  if (length > SPECS.image.max_bytes) throw new Error("the picture is larger than Meta's 30 MB");
  return Buffer.from(await response.arrayBuffer());
}

//
// The mirror's creative media, linked to the library (MA5.1)
//

/** The library's row for what an ad account knows as `image_hash` or `video_id`, or null. */
async function libraryMedia(db, account, { image_hash, video_id }) {
  const where = image_hash ? { account, image_hash } : video_id ? { account, video_id } : null;
  if (!where) return null;
  const up = await db.ma_media_uploads.where(where).first();
  return up ? up.media : null;
}

/** Link the mirror's creative media of `account` that show `image_hash` or `video_id` to `media`. */
async function linkCreativeMedia(db, account, { image_hash, video_id }, media) {
  if (image_hash) await db.ma_creative_media.where({ account, image_hash, media: null }).update({ media });
  if (video_id) await db.ma_creative_media.where({ account, video_id, media: null }).update({ media });
}

/**
 * Ask for a file of the library at an ad account (what publishing a launch does, MA7.3): the
 * upload row, made `wanted` if there was none. Answers the row.
 */
async function requestUpload(db, media, account, now = Date.now()) {
  const have = await db.ma_media_uploads.where({ media, account }).first();
  if (have) return have;
  return await db.ma_media_uploads.insert({ media, account, status: "wanted", requested_at: iso(now) });
}

//
// 1. Checks
//

/**
 * Read a row's file and write what it is and how it does against Meta's specifications. A file
 * that is not there is said so. When the row had been checked with another file, its uploads are
 * asked for again.
 */
async function inspect(db, files, row, now) {
  const done = { checked_file: row.file, checked_at: iso(now) };
  const stat = await files.stat(MEDIA_STORE, row.file);
  if (!stat) {
    await db.ma_media.where({ id: row.id }).update({ ...done, problem: "Its file is not in the store", checks: null, fits: null });
    return;
  }
  const size = stat.size;
  const head = await readPart(files, row.file, 0, Math.min(size, HEAD_BYTES));
  const image = ["jpeg", "png", "gif", "webp", "tiff", "bmp"].includes(sniff(head));
  // A picture is read whole when Meta would take it: its size may be after a long EXIF block, and
  // its bytes give the fingerprint.
  const whole = image && size <= SPECS.image.max_bytes && size > head.length ? await readPart(files, row.file, 0, size) : head;
  const facts = await probe(whole, (offset, length) => readPart(files, row.file, offset, length), size);
  facts.size = size;
  const checks = check(facts);
  await db.ma_media.where({ id: row.id }).update({
    ...done,
    kind: facts.kind,
    format: facts.format,
    content_type: facts.content_type,
    width: facts.width,
    height: facts.height,
    ratio: checks.ratio,
    length: facts.length,
    size,
    md5: image && whole.length === size ? crypto.createHash("md5").update(whole).digest("hex") : null,
    checks,
    fits: checks.fits,
    problem: checks.errors.length ? checks.errors.join("; ") : null,
  });
  if (row.checked_file && row.checked_file !== row.file) {
    // A new file: the ad accounts get it on their next upload.
    await db.ma_media_uploads.where({ media: row.id }).update({
      status: "wanted", image_hash: null, video_id: null, url: null, upload_session: null, sent_bytes: null, chunk_end: null,
      attempts: 0, problem: null, thumbnails: null, uploaded_at: null, ready_at: null, requested_at: iso(now),
    });
  }
}

/**
 * The rows whose file has not been checked: those never checked, those a change named (a new
 * file), and, at the service's first pass, every row, for files changed while it was stopped.
 */
async function unchecked(db, context) {
  const rows = new Map();
  for (const r of await db.ma_media.where({ checked_at: null }).limit(ROWS).rows()) rows.set(r.id, r);
  if (context.dirty.size) {
    for (const r of await db.ma_media.where({ id: { in: [...context.dirty] } }).limit(ROWS).rows()) rows.set(r.id, r);
    context.dirty.clear();
  }
  if (!context.scanned) {
    for (let after = 0; ; ) {
      const page = await db.ma_media.where({ id: { gt: after } }).orderBy("id").limit(ROWS).rows();
      for (const r of page) rows.set(r.id, r);
      if (page.length < ROWS) break;
      after = page[page.length - 1].id;
    }
    context.scanned = true;
  }
  return [...rows.values()].filter((r) => r.file && r.checked_file !== r.file);
}

/** Check the files not checked yet, a few a pass. Answers whether more are left. */
async function checkSome(db, files, context, now) {
  const rows = await unchecked(db, context);
  // Those left for the next pass are named again.
  for (const row of rows.slice(CHECKS_PER_PASS)) context.dirty.add(row.id);
  for (const row of rows.slice(0, CHECKS_PER_PASS)) {
    if (context.stopped()) return true;
    try {
      await inspect(db, files, row, now);
    } catch (e) {
      context.log.error(`meta-ads: could not check ${row.name}: ${said(e)}`);
      await db.ma_media.where({ id: row.id }).update({ checked_file: row.file, checked_at: iso(now), problem: `It could not be checked: ${said(e)}` });
    }
  }
  return rows.length > CHECKS_PER_PASS;
}

//
// 2. Uploads
//

/** Where Meta says a film's upload should go on from, after a part it refused. */
function resumeAt(e) {
  let data = e?.error_data;
  if (typeof data === "string") {
    try {
      data = JSON.parse(data);
    } catch {
      return null;
    }
  }
  const start = Number(data?.start_offset);
  const end = Number(data?.end_offset);
  return Number.isFinite(start) && Number.isFinite(end) && end > start ? { start, end } : null;
}

/** One part of a film, sent until Meta has it, or `PART_TRIES` times. Answers Meta's next part. */
async function sendPart(files, media, account, session, part, cfg) {
  const sleep = cfg.sleep || ((ms) => new Promise((r) => setTimeout(r, ms)));
  for (let attempt = 1; ; attempt++) {
    const chunk = await readPart(files, media.file, part.start, part.end - part.start);
    try {
      const next = await graph.transferVideoChunk(account, session, part.start, chunk, cfg);
      return { start: Number(next.start_offset), end: Number(next.end_offset) };
    } catch (e) {
      if (tokenRefused(e) || attempt >= PART_TRIES) throw e;
      const where = resumeAt(e);
      if (where) part = where;
      else if (!passing(e) && !(e.status >= 500)) throw e;
      await sleep(1000 * Math.pow(2, attempt - 1));
    }
  }
}

/** A turn of a film's upload: start, some parts, finish. Answers whether it has more to send. */
async function filmTurn(db, files, up, media, acct, cfg, now) {
  let session = up.upload_session;
  let part = session ? { start: up.sent_bytes || 0, end: up.chunk_end || 0 } : null;
  if (!session) {
    const started = await graph.startVideoUpload(acct.meta_id, media.size, cfg, { object: `media ${media.id}: ${media.name}` });
    session = String(started.upload_session_id);
    part = { start: Number(started.start_offset), end: Number(started.end_offset) };
    await db.ma_media_uploads.where({ id: up.id }).update({
      status: "uploading", upload_session: session, video_id: String(started.video_id), sent_bytes: part.start, chunk_end: part.end, problem: null,
    });
  }
  for (let n = 0; n < PARTS_PER_TURN && part.start < media.size; n++) {
    part = await sendPart(files, media, acct.meta_id, session, part, cfg);
    await db.ma_media_uploads.where({ id: up.id }).update({ sent_bytes: part.start, chunk_end: part.end });
  }
  if (part.start < media.size) return true;
  await graph.finishVideoUpload(acct.meta_id, session, media.name, cfg, { object: `media ${media.id}: ${media.name}` });
  await db.ma_media_uploads.where({ id: up.id }).update({
    status: "processing", upload_session: null, sent_bytes: media.size, chunk_end: null, uploaded_at: iso(now), polled_at: null, problem: null,
  });
  return false;
}

/** Why a file cannot be uploaded to an account now, or null. `wait` when it is only not yet. */
function notReady(media, acct) {
  if (!media) return { problem: "The file is no longer in the media library" };
  if (!media.file) return { problem: "It has no file" };
  if (media.checked_file !== media.file) return { wait: true };
  if (media.problem) return { problem: `It cannot be used in ads: ${media.problem}` };
  if (media.client !== null && acct.client !== null && media.client !== acct.client) return { problem: "It is another client's file" };
  return null;
}

/** One turn of an upload. Answers whether it has more to send. */
async function uploadTurn(db, files, up, acct, cfg, now) {
  const media = await db.ma_media.where({ id: up.media }).first();
  const blocked = notReady(media, acct);
  if (blocked?.wait) return false;
  if (blocked) {
    await db.ma_media_uploads.where({ id: up.id }).update({ status: "failed", problem: blocked.problem });
    return false;
  }
  if (!up.requested_at) await db.ma_media_uploads.where({ id: up.id }).update({ requested_at: iso(now) });
  if (media.kind === "image") {
    const bytes = await readPart(files, media.file, 0, media.size);
    let image;
    try {
      image = await graph.uploadImage(acct.meta_id, bytes, `${bareName(media.name)}.${EXTENSION[media.format] || "jpg"}`, cfg, { object: `media ${media.id}: ${media.name}` });
    } catch (e) {
      // Meta refusing a picture refuses these bytes: sending them again would not help.
      if (e instanceof graph.MetaError && !passing(e) && !tokenRefused(e)) e.final = true;
      throw e;
    }
    await db.ma_media_uploads.where({ id: up.id }).update({
      status: "ready", image_hash: String(image.hash), url: image.url || null, uploaded_at: iso(now), ready_at: iso(now), problem: null,
    });
    await linkCreativeMedia(db, acct.id, { image_hash: String(image.hash) }, media.id);
    return false;
  }
  return await filmTurn(db, files, up, media, acct, cfg, now);
}

/** A turn for each upload that is wanted or under way. Answers whether more is left. */
async function uploadSome(db, files, context, reach, now) {
  const rows = await db.ma_media_uploads.where({ status: { in: ["wanted", "uploading"] } }).orderBy("id").limit(ROWS).rows();
  let more = false;
  for (const up of rows) {
    if (context.stopped()) return true;
    const key = `upload:${up.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const acct = reach.accounts.get(up.account);
    if (!acct) {
      const problem = "The ad account is not reached by an enabled connection";
      if (up.problem !== problem) await db.ma_media_uploads.where({ id: up.id }).update({ problem });
      continue;
    }
    try {
      more = (await uploadTurn(db, files, up, acct, reach.cfg(acct), now)) || more;
      context.waits.delete(key);
    } catch (e) {
      context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
      const attempts = (up.attempts || 0) + 1;
      if (passing(e) || tokenRefused(e)) {
        // Meta asked to wait or did not answer, or the token is refused (the health service's
        // business): it goes on from where it was, and that is not an attempt.
        await db.ma_media_uploads.where({ id: up.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else if (e.final || attempts >= MAX_ATTEMPTS) {
        await db.ma_media_uploads.where({ id: up.id }).update({ status: "failed", attempts, problem: `Meta did not take it: ${said(e)}`, upload_session: null });
      } else {
        // Tried again later, a film from the start of a new session.
        await db.ma_media_uploads.where({ id: up.id }).update({
          status: "wanted", attempts, problem: `Will try again: ${said(e)}`, upload_session: null, sent_bytes: null, chunk_end: null,
        });
      }
      if (!(e instanceof graph.MetaError) && !passing(e)) context.log.error(`meta-ads: upload ${up.id}: ${said(e)}`);
    }
  }
  return more;
}

//
// 3. Processing
//

/** The still Meta prefers of a film's, or its first. */
const preferred = (thumbnails) => thumbnails.find((t) => t.is_preferred) || thumbnails[0] || null;

/** Keep the still Meta made as the row's thumbnail, if it has none. A failure is only logged. */
async function keepThumbnail(db, files, media, thumbnails, settings, context) {
  const still = preferred(thumbnails);
  if (!media || media.thumbnail || !still?.uri) return;
  try {
    const response = await download(still.uri, settings, context.extra);
    const path = await files.write(MEDIA_STORE, newPath(THUMBNAIL_FOLDER, `${bareName(media.name)}.jpg`), capped(response.body, SPECS.image.max_bytes, "the still"), {
      contentType: response.headers.get("content-type") || "image/jpeg",
    });
    await db.ma_media.where({ id: media.id }).update({ thumbnail: path });
  } catch (e) {
    context.log(`meta-ads: could not keep the still of ${media.name}: ${said(e)}`);
  }
}

/** Ask Meta about the films it is processing. */
async function pollSome(db, files, context, reach, settings, now) {
  const rows = (await db.ma_media_uploads.where({ status: "processing" }).limit(ROWS).rows()).filter(
    (r) => r.video_id && (!r.polled_at || now - Date.parse(r.polled_at) >= POLL_MS) && reach.accounts.has(r.account),
  );
  const byAccount = new Map();
  for (const r of rows) byAccount.set(r.account, [...(byAccount.get(r.account) || []), r]);
  for (const [account, ups] of byAccount) {
    if (context.stopped()) return;
    const acct = reach.accounts.get(account);
    let answers;
    try {
      answers = await graph.getObjects(ups.map((u) => u.video_id), { fields: graph.VIDEO_STATUS_FIELDS }, reach.cfg(acct), { account: acct.meta_id });
    } catch (e) {
      context.log(`meta-ads: could not ask about films being processed in act_${acct.meta_id}: ${said(e)}`);
      continue;
    }
    for (const up of ups) {
      const answer = answers[up.video_id];
      const alert = { kind: "media_failed", object: `upload ${up.id}`, account: acct.id, client: acct.client };
      if (!answer.ok) {
        if (passing(answer.error) || tokenRefused(answer.error)) continue;
        await db.ma_media_uploads.where({ id: up.id }).update({ status: "failed", polled_at: iso(now), problem: `Meta no longer has the film: ${said(answer.error)}` });
        continue;
      }
      const v = answer.body;
      const status = v.status?.video_status;
      if (status === "ready") {
        const thumbnails = Array.isArray(v.thumbnails?.data) ? v.thumbnails.data : [];
        await db.ma_media_uploads.where({ id: up.id }).update({ status: "ready", ready_at: iso(now), polled_at: iso(now), thumbnails, problem: null });
        const media = await db.ma_media.where({ id: up.media }).first();
        if (media && media.length === null && typeof v.length === "number") await db.ma_media.where({ id: media.id }).update({ length: v.length });
        await keepThumbnail(db, files, media, thumbnails, settings, context);
        await linkCreativeMedia(db, acct.id, { video_id: up.video_id }, up.media);
        await alerts.resolve(db, alert.kind, alert.object, now);
      } else if (status === "error") {
        const reasons = (v.status?.processing_phase?.errors || []).map((x) => x?.message).filter(Boolean);
        const problem = `Meta could not process the film${reasons.length ? `: ${reasons.join("; ")}` : ""}`;
        await db.ma_media_uploads.where({ id: up.id }).update({ status: "failed", polled_at: iso(now), problem });
        const media = await db.ma_media.where({ id: up.media }).first();
        await alerts.raise(db, { ...alert, message: `${media?.name || "A film"}, uploaded to ${acct.name || `act_${acct.meta_id}`}: ${problem}`, details: { video_id: up.video_id, media: up.media } }, now);
      } else if (up.uploaded_at && now - Date.parse(up.uploaded_at) > PROCESSING_MAX_MS) {
        await db.ma_media_uploads.where({ id: up.id }).update({ status: "failed", polled_at: iso(now), problem: "Meta had not processed the film a day after it was uploaded" });
      } else {
        await db.ma_media_uploads.where({ id: up.id }).update({ polled_at: iso(now) });
      }
    }
  }
}

//
// 4. Imports
//

/** What an import of an ad account brings in: its library at Meta, then its ads' media. */
async function accountItems(db, acct, cfg) {
  const items = [];
  const seen = new Set();
  const images = await graph.getAllPages(`/act_${acct.meta_id}/adimages`, { fields: "hash,name,url,width,height,status", limit: 100 }, cfg, { max_pages: LIST_PAGES });
  for (const i of images) {
    if (!i?.hash || (i.status && i.status !== "ACTIVE") || seen.has(`i:${i.hash}`)) continue;
    seen.add(`i:${i.hash}`);
    items.push({ kind: "image", image_hash: String(i.hash), name: i.name || i.hash, url: i.url, source: "account" });
  }
  const videos = await graph.getAllPages(`/act_${acct.meta_id}/advideos`, { fields: "id,title,source,length", limit: 100 }, cfg, { max_pages: LIST_PAGES });
  for (const v of videos) {
    if (!v?.id || seen.has(`v:${v.id}`)) continue;
    seen.add(`v:${v.id}`);
    items.push({ kind: "video", video_id: String(v.id), name: v.title || `film ${v.id}`, url: v.source, source: "account" });
  }
  // The mirror's creative media the library does not have: what the account's library did not
  // list (a film of the page, a boosted post's picture).
  const loose = await db.ma_creative_media.where({ account: acct.id, media: null }).limit(ROWS).rows();
  for (const m of loose) {
    const key = m.image_hash ? `i:${m.image_hash}` : m.video_id ? `v:${m.video_id}` : `u:${m.url}`;
    if (seen.has(key)) continue;
    seen.add(key);
    if (!m.image_hash && !m.video_id && !m.url) continue;
    items.push({ kind: m.kind, image_hash: m.image_hash, video_id: m.video_id, url: m.url, name: `${m.kind === "video" ? "film" : "picture"} of an ad`, source: "ad", creative_media: m.id });
  }
  return items;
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
    .map((i, n) => ({ kind: "image", name: i.name || `image ${n + 1}`, data: i.data, source: "brief", source_id: `${brief}/${i.name || n + 1}` }));
}

/** Whether the library has an item already: the library's row, or null. */
async function known(db, item, acct, client) {
  if (acct && (item.image_hash || item.video_id)) {
    const media = await libraryMedia(db, acct.id, item);
    if (media) return media;
  }
  if (item.source_id) {
    const row = await db.ma_media.where({ source: item.source, source_id: item.source_id, client }).first();
    if (row) return row.id;
  }
  return null;
}

/** Bring one item into the library. Answers whether it was new. */
async function bringIn(db, files, item, acct, client, settings, context, cfg, now) {
  let media = await known(db, item, acct, client);
  let added = false;
  if (!media) {
    let bytes = null;
    let url = item.url;
    if (item.data) bytes = Buffer.from(item.data, "base64");
    else if (!url && item.video_id) {
      // A film the listing gave no address for: asked for by id (it may be the page's).
      const v = await graph.graphFetch(`/${item.video_id}`, { query: { fields: "source,title" }, account: acct.meta_id }, cfg);
      url = v?.source;
      if (v?.title && item.source === "ad") item.name = v.title;
    }
    if (!bytes && !url) throw new Error("Meta gave no address to download it from");
    let path;
    let md5 = null;
    if (item.kind === "image") {
      bytes = bytes || (await downloadBytes(url, settings, context.extra));
      md5 = crypto.createHash("md5").update(bytes).digest("hex");
      const same = await db.ma_media.where({ md5, client }).first();
      if (same) media = same.id;
      else {
        const ext = EXTENSION[sniff(bytes)] || "jpg";
        path = await files.write(MEDIA_STORE, newPath(MEDIA_FOLDER, `${bareName(item.name)}.${ext}`), bytes);
      }
    } else {
      const response = await download(url, settings, context.extra);
      path = await files.write(MEDIA_STORE, newPath(MEDIA_FOLDER, `${bareName(item.name)}.mp4`), capped(response.body, SPECS.video.max_bytes, "the film"), {
        contentType: response.headers.get("content-type") || "video/mp4",
      });
    }
    if (!media) {
      const row = await db.ma_media.insert({ name: item.name, file: path, client, source: item.source, source_id: item.source_id || item.image_hash || item.video_id || null, md5 });
      media = row.id;
      added = true;
    }
  }
  if (acct && (item.image_hash || item.video_id)) {
    const up = await db.ma_media_uploads.where({ media, account: acct.id }).first();
    const ids = item.image_hash ? { image_hash: item.image_hash } : { video_id: item.video_id };
    if (!up) {
      await db.ma_media_uploads.insert({ media, account: acct.id, status: "ready", ...ids, url: item.kind === "image" ? item.url || null : null, requested_at: iso(now), ready_at: iso(now) });
    }
    await linkCreativeMedia(db, acct.id, item, media);
  }
  if (item.creative_media) await db.ma_creative_media.where({ id: item.creative_media, media: null }).update({ media });
  return added;
}

/** A turn for each import that is wanted or under way. Answers whether more is left. */
async function importSome(db, files, context, reach, settings, now) {
  const rows = await db.ma_media_imports.where({ status: { in: ["wanted", "running"] } }).orderBy("id").limit(ROWS).rows();
  let more = false;
  for (const imp of rows) {
    if (context.stopped()) return true;
    const key = `import:${imp.id}`;
    if ((context.waits.get(key) || 0) > now) continue;
    const fail = async (problem) => {
      context.imports.delete(imp.id);
      await db.ma_media_imports.where({ id: imp.id }).update({ status: "failed", problem, done_at: iso(now) });
    };
    const acct = imp.account !== null ? reach.accounts.get(imp.account) : null;
    if (imp.account !== null && !acct) {
      const problem = "The ad account is not reached by an enabled connection";
      if (imp.problem !== problem) await db.ma_media_imports.where({ id: imp.id }).update({ problem });
      continue;
    }
    if (imp.account === null && !imp.brief) {
      await fail("Name an ad account or a brief to bring in");
      continue;
    }
    const client = imp.client ?? acct?.client ?? null;
    if (imp.brief && client === null) {
      await fail("A brief's images need a client to belong to");
      continue;
    }
    const cfg = acct ? reach.cfg(acct) : null;
    try {
      let job = context.imports.get(imp.id);
      if (!job) {
        const items = acct ? await accountItems(db, acct, cfg) : [];
        if (imp.brief) items.push(...(await briefItems(db, settings, imp.brief)));
        job = { items, found: items.length, added: 0, problems: [] };
        context.imports.set(imp.id, job);
        await db.ma_media_imports.where({ id: imp.id }).update({ status: "running", found: job.found, added: 0, problem: null, requested_at: imp.requested_at || iso(now) });
      }
      for (let n = 0; n < IMPORT_PER_TURN && job.items.length; n++) {
        if (context.stopped()) return true;
        const item = job.items[0];
        try {
          if (await bringIn(db, files, item, acct, client, settings, context, cfg, now)) job.added += 1;
        } catch (e) {
          if (tokenRefused(e) || passing(e)) throw e;
          job.problems.push(`${item.name}: ${said(e)}`);
        }
        job.items.shift();
      }
      const problem = job.problems.length ? `${job.problems.length} could not be brought in: ${job.problems.slice(0, 5).join("; ")}${job.problems.length > 5 ? "; …" : ""}` : null;
      if (job.items.length) {
        more = true;
        await db.ma_media_imports.where({ id: imp.id }).update({ added: job.added, problem });
      } else {
        context.imports.delete(imp.id);
        await db.ma_media_imports.where({ id: imp.id }).update({ status: "done", added: job.added, problem, done_at: iso(now) });
        if (job.added) context.log(`meta-ads: import ${imp.id}: ${job.added} of ${job.found} brought in`);
      }
    } catch (e) {
      if (passing(e) || tokenRefused(e)) {
        context.waits.set(key, Math.max(Number(e.retry_at) || 0, now + RETRY_MS));
        await db.ma_media_imports.where({ id: imp.id }).update({ problem: `Waiting to go on: ${said(e)}` });
      } else await fail(said(e));
    }
  }
  return more;
}

//
// The service
//

/**
 * The ad accounts the service may reach, each by its connection, and a connection for one that
 * writes through the change log.
 */
async function reachOf(db, settings, context, now) {
  const conns = new Map();
  for (const c of await db.ma_connections.where({ enabled: true }).limit(ROWS).rows()) if (c.token) conns.set(c.id, c);
  const accounts = new Map();
  for (const a of await db.ma_accounts.where({ reachable: true }).limit(ROWS).rows()) if (conns.has(a.connection)) accounts.set(a.id, a);
  const cfg = (acct) =>
    graph.connection(settings, conns.get(acct.connection).token, { ...context.extra, changes: changeLog(db, { who: "media service", now: context.extra.now }) });
  return { accounts, cfg };
}

/** What the service keeps between passes. */
const newContext = (configuration, log, extra) => ({
  configuration,
  log,
  extra: extra || {},
  imports: new Map(),
  waits: new Map(),
  dirty: new Set(),
  scanned: false,
  stopped: () => false,
});

/**
 * A change to one of the tables the service watches, by someone else: whether it gives the
 * service work. A file of the library changed is checked at the next pass.
 */
function heard(context, table, change) {
  if (change.own || change.op === "delete") return false;
  if (table === "ma_media" && change.row?.id) context.dirty.add(change.row.id);
  return true;
}

/**
 * One pass: checks, uploads, processing, imports. Answers `{ more }`: whether something is left
 * that the next pass should come soon for. `context` keeps, between passes, the imports under way
 * (`imports`) and how long an upload or import is left alone (`waits`).
 */
async function pass(db, files, context, now = Date.now()) {
  const settings = settingsOf(context.configuration);
  let more = await checkSome(db, files, context, now);
  const reach = await reachOf(db, settings, context, now);
  more = (await uploadSome(db, files, context, reach, now)) || more;
  await pollSome(db, files, context, reach, settings, now);
  more = (await importSome(db, files, context, reach, settings, now)) || more;
  return { more };
}

/** The service's `start`. `extra` is passed to every connection (tests: `fetch`, `sleep`, `now`). */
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
      ctx.log.error(`meta-ads: media: ${said(e)}`);
    }
    running = false;
    schedule(more || again ? SOON_MS : INTERVAL_MS);
  }
  // A new file, upload or import is seen to at once, not at the next pass.
  if (typeof ctx.onTableChange === "function") {
    for (const table of ["ma_media", "ma_media_uploads", "ma_media_imports"]) {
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

module.exports = { PARTS_PER_TURN, PART_TRIES, MAX_ATTEMPTS, POLL_MS, RETRY_MS, downloadable, libraryMedia, linkCreativeMedia, requestUpload, inspect, newContext, heard, pass, start };
