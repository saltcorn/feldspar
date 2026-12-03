// **What a picture or film is** (TODO-meta-ads MA5.2): its format, its size in pixels as it is
// shown, and a film's length, read from its bytes without decoding it, so the media library can
// check it against Meta's specifications (`checks.js`) before anything is uploaded.
//
// - Pictures: JPEG (with the EXIF orientation, so a portrait photo taken on its side is portrait),
//   PNG, GIF and WebP. The whole file is in hand: Meta takes pictures up to 30 MB.
// - Films: MP4 and QuickTime (ISO base media files). A film can be larger than the worker's heap,
//   so it is read in parts (`readAt(offset, length)`): the box headers at the top level, then the
//   `moov` box, wherever it is (a camera writes it at the end). The length is the movie header's,
//   the size the first video track's, turned by the track's matrix (a phone's portrait film is
//   stored landscape with a quarter turn).
// - Anything else is named when it can be (`webm`, `avi`, …) and otherwise `unknown`.

"use strict";

const ascii = (b, at, n) => String.fromCharCode(...b.subarray(at, at + n));

/** The format a file's first bytes say it is. */
function sniff(b) {
  if (b.length >= 3 && b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff) return "jpeg";
  if (b.length >= 8 && b[0] === 0x89 && ascii(b, 1, 3) === "PNG") return "png";
  if (b.length >= 6 && ascii(b, 0, 4) === "GIF8") return "gif";
  if (b.length >= 12 && ascii(b, 0, 4) === "RIFF" && ascii(b, 8, 4) === "WEBP") return "webp";
  if (b.length >= 12 && ascii(b, 0, 4) === "RIFF" && ascii(b, 8, 4) === "AVI ") return "avi";
  if (b.length >= 4 && b[0] === 0x1a && b[1] === 0x45 && b[2] === 0xdf && b[3] === 0xa3) return "webm";
  if (b.length >= 12 && ascii(b, 4, 4) === "ftyp") return ascii(b, 8, 4) === "qt  " ? "mov" : "mp4";
  // An old QuickTime file starts with its boxes and no `ftyp`.
  if (b.length >= 8 && ["moov", "mdat", "wide", "free", "skip"].includes(ascii(b, 4, 4))) return "mov";
  if (b.length >= 4 && (ascii(b, 0, 4) === "II*\0" || ascii(b, 0, 4) === "MM\0*")) return "tiff";
  if (b.length >= 2 && ascii(b, 0, 2) === "BM") return "bmp";
  return "unknown";
}

const KIND = { jpeg: "image", png: "image", gif: "image", webp: "image", tiff: "image", bmp: "image", mp4: "video", mov: "video", avi: "video", webm: "video" };
const CONTENT_TYPE = {
  jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp", tiff: "image/tiff", bmp: "image/bmp",
  mp4: "video/mp4", mov: "video/quicktime", avi: "video/x-msvideo", webm: "video/webm",
};
const EXTENSION = { jpeg: "jpg", png: "png", gif: "gif", webp: "webp", tiff: "tif", bmp: "bmp", mp4: "mp4", mov: "mov", avi: "avi", webm: "webm" };

//
// Pictures
//

/** The EXIF orientation (1–8) in a JPEG's APP1 segment, or 1. */
function exifOrientation(seg) {
  if (seg.length < 14 || ascii(seg, 0, 6) !== "Exif\0\0") return 1;
  const t = seg.subarray(6);
  const le = ascii(t, 0, 2) === "II";
  const u16 = (at) => (at + 2 <= t.length ? (le ? t[at] | (t[at + 1] << 8) : (t[at] << 8) | t[at + 1]) : 0);
  const u32 = (at) => (at + 4 <= t.length ? (le ? u16(at) + u16(at + 2) * 65536 : u16(at) * 65536 + u16(at + 2)) : 0);
  const ifd = u32(4);
  const n = u16(ifd);
  for (let i = 0; i < n; i++) {
    const entry = ifd + 2 + i * 12;
    if (entry + 12 > t.length) break;
    if (u16(entry) === 0x0112) return u16(entry + 8) || 1;
  }
  return 1;
}

/** A JPEG's size, from its frame header, turned by its EXIF orientation. */
function jpegSize(b) {
  let orientation = 1;
  let at = 2;
  while (at + 4 <= b.length) {
    if (b[at] !== 0xff) return null;
    const marker = b[at + 1];
    if (marker === 0xff) {
      at += 1;
      continue;
    }
    if (marker === 0xd8 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      at += 2;
      continue;
    }
    const len = (b[at + 2] << 8) | b[at + 3];
    if (marker === 0xe1) orientation = Math.max(orientation, exifOrientation(b.subarray(at + 4, at + 2 + len)));
    // The start of a frame: every SOF but the DHT (C4), JPG (C8) and DAC (CC) markers.
    if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
      if (at + 9 > b.length) return null;
      const height = (b[at + 5] << 8) | b[at + 6];
      const width = (b[at + 7] << 8) | b[at + 8];
      return orientation >= 5 ? { width: height, height: width, turned: true } : { width, height };
    }
    if (marker === 0xda || marker === 0xd9) return null;
    at += 2 + len;
  }
  return null;
}

function webpSize(b) {
  const chunk = ascii(b, 12, 4);
  if (chunk === "VP8X" && b.length >= 30) return { width: 1 + (b[24] | (b[25] << 8) | (b[26] << 16)), height: 1 + (b[27] | (b[28] << 8) | (b[29] << 16)) };
  if (chunk === "VP8 " && b.length >= 30) return { width: (b[26] | (b[27] << 8)) & 0x3fff, height: (b[28] | (b[29] << 8)) & 0x3fff };
  if (chunk === "VP8L" && b.length >= 25) {
    const bits = b[21] | (b[22] << 8) | (b[23] << 16) | (b[24] << 24);
    return { width: (bits & 0x3fff) + 1, height: ((bits >> 14) & 0x3fff) + 1 };
  }
  return null;
}

/** A picture's size in pixels as shown, or null when its bytes do not say. */
function imageSize(b, format) {
  if (format === "png" && b.length >= 24) return { width: b.readUInt32BE(16), height: b.readUInt32BE(20) };
  if (format === "gif" && b.length >= 10) return { width: b.readUInt16LE(6), height: b.readUInt16LE(8) };
  if (format === "jpeg") return jpegSize(b);
  if (format === "webp") return webpSize(b);
  return null;
}

//
// Films (ISO base media: MP4, QuickTime)
//

/** How much of a `moov` box is read at most. A long film's sample tables are some megabytes. */
const MOOV_MAX = 64 * 1024 * 1024;

/** The boxes inside `b`, from `at` to `end`: `{ type, start (of the content), end }`. */
function* boxes(b, at = 0, end = b.length) {
  while (at + 8 <= end) {
    let size = b.readUInt32BE(at);
    let head = 8;
    if (size === 1) {
      if (at + 16 > end) return;
      size = Number(b.readBigUInt64BE(at + 8));
      head = 16;
    } else if (size === 0) size = end - at;
    if (size < head) return;
    yield { type: ascii(b, at + 4, 4), start: at + head, end: Math.min(at + size, end) };
    at += size;
  }
}

const child = (b, box, type) => {
  for (const c of boxes(b, box.start, box.end)) if (c.type === type) return c;
  return null;
};

/** 16.16 fixed point. */
const fixed = (b, at) => b.readInt32BE(at) / 65536;

/** A track's header: its size, turned by its matrix. */
function trackHeader(b, tkhd) {
  const v = b[tkhd.start];
  const m = tkhd.start + (v === 1 ? 52 : 40);
  if (m + 44 > tkhd.end) return null;
  const a = fixed(b, m);
  const d = fixed(b, m + 16);
  const width = Math.round(fixed(b, m + 36));
  const height = Math.round(fixed(b, m + 40));
  // A quarter turn either way leaves a and d at nought.
  const turned = Math.abs(a) < 0.01 && Math.abs(d) < 0.01;
  return turned ? { width: height, height: width, turned } : { width, height };
}

/** What a `moov` box says: the length, and the first video track's size. */
function movieFacts(b) {
  const out = {};
  const moov = { start: 0, end: b.length };
  const mvhd = child(b, moov, "mvhd");
  if (mvhd) {
    const v = b[mvhd.start];
    const timescale = v === 1 ? b.readUInt32BE(mvhd.start + 20) : b.readUInt32BE(mvhd.start + 12);
    const duration = v === 1 ? Number(b.readBigUInt64BE(mvhd.start + 24)) : b.readUInt32BE(mvhd.start + 16);
    if (timescale > 0) out.length = Math.round((duration / timescale) * 1000) / 1000;
  }
  let fallback = null;
  for (const trak of boxes(b, moov.start, moov.end)) {
    if (trak.type !== "trak") continue;
    const tkhd = child(b, trak, "tkhd");
    const mdia = child(b, trak, "mdia");
    const hdlr = mdia && child(b, mdia, "hdlr");
    const handler = hdlr ? ascii(b, hdlr.start + 8, 4) : null;
    const size = tkhd && trackHeader(b, tkhd);
    if (!size || !size.width) continue;
    if (handler === "vide") return { ...out, ...size };
    fallback = fallback || size;
  }
  return { ...out, ...(fallback || {}) };
}

/**
 * A film's facts, reading it a part at a time: `readAt(offset, length)` answers those bytes (or
 * fewer, at the end). Answers `{ length, width, height, turned }`, with what was not found left
 * out, and `problem` when the file has no movie box.
 */
async function filmFacts(readAt, size) {
  let at = 0;
  while (at + 8 <= size) {
    const head = await readAt(at, 16);
    if (head.length < 8) break;
    let boxSize = head.readUInt32BE(0);
    let headLen = 8;
    if (boxSize === 1) {
      if (head.length < 16) break;
      boxSize = Number(head.readBigUInt64BE(8));
      headLen = 16;
    } else if (boxSize === 0) boxSize = size - at;
    if (boxSize < headLen) break;
    if (ascii(head, 4, 4) === "moov") {
      const length = boxSize - headLen;
      if (length > MOOV_MAX) return { problem: "its movie box is too large to read" };
      return movieFacts(await readAt(at + headLen, length));
    }
    at += boxSize;
  }
  return { problem: "it has no movie box (moov): it is not a whole MP4 or QuickTime file" };
}

/**
 * What a file is, from its first bytes (and, for a film, `readAt` for the rest). Answers
 * `{ format, kind, content_type, extension, width, height, length, turned }`; what could not be
 * found is null, and `problem` says why.
 */
async function probe(head, readAt, size) {
  const format = sniff(head);
  const out = { format, kind: KIND[format] || null, content_type: CONTENT_TYPE[format] || null, extension: EXTENSION[format] || null, width: null, height: null, length: null, turned: false };
  if (out.kind === "image") {
    const s = imageSize(head, format);
    if (s) Object.assign(out, s);
    else out.problem = "its size in pixels could not be read";
  } else if (format === "mp4" || format === "mov") {
    const f = await filmFacts(readAt, size);
    Object.assign(out, f);
    if (!f.problem && !f.width) out.problem = "it has no video track";
  }
  out.turned = !!out.turned;
  return out;
}

module.exports = { sniff, imageSize, filmFacts, probe, CONTENT_TYPE, EXTENSION };
