// **What a picture is** (TODO-google-ads GA6.2): its format, its size in pixels as it is shown, and
// whether it moves, read from its bytes without decoding it, so the media library can check it
// against Google's specifications (`checks.js`) before anything is uploaded. Copied from Meta ads'
// `probe.js` and cut to pictures: Google Ads takes films only as YouTube videos.
//
// - JPEG (with the EXIF orientation, so a portrait photo taken on its side is portrait), PNG, GIF
//   and WebP. Google takes pictures of up to 5120 KB, so the whole file is in hand.
// - A GIF that loops or has more than one frame is animated, which Google refuses for image assets
//   (`ANIMATED_NOT_ALLOWED`).
// - Anything else is named when it can be (`tiff`, `bmp`, a film) and otherwise `unknown`.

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
  if (b.length >= 4 && (ascii(b, 0, 4) === "II*\0" || ascii(b, 0, 4) === "MM\0*")) return "tiff";
  if (b.length >= 2 && ascii(b, 0, 2) === "BM") return "bmp";
  return "unknown";
}

const KIND = { jpeg: "image", png: "image", gif: "image", webp: "image", tiff: "image", bmp: "image", mp4: "video", mov: "video", avi: "video", webm: "video" };
const CONTENT_TYPE = { jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp", tiff: "image/tiff", bmp: "image/bmp" };
const EXTENSION = { jpeg: "jpg", png: "png", gif: "gif", webp: "webp", tiff: "tif", bmp: "bmp" };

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

/**
 * Whether a GIF moves: it has a looping extension (`NETSCAPE2.0` or `ANIMEXTS1.0`), or more than
 * one frame. The blocks are walked, not searched, so a frame's bytes are never taken for a header.
 */
function gifAnimated(b) {
  if (b.length < 13) return false;
  let at = 13;
  if (b[10] & 0x80) at += 3 * (1 << ((b[10] & 0x07) + 1));
  const skipBlocks = () => {
    while (at < b.length && b[at] !== 0) at += b[at] + 1;
    at += 1;
  };
  let frames = 0;
  while (at < b.length) {
    const block = b[at];
    if (block === 0x3b) break;
    if (block === 0x21) {
      const label = b[at + 1];
      if (label === 0xff && at + 14 <= b.length) {
        const app = ascii(b, at + 3, 11);
        if (app === "NETSCAPE2.0" || app === "ANIMEXTS1.0") return true;
      }
      at += 2;
      skipBlocks();
    } else if (block === 0x2c) {
      frames += 1;
      if (frames > 1) return true;
      if (at + 10 > b.length) break;
      const flags = b[at + 9];
      at += 10;
      if (flags & 0x80) at += 3 * (1 << ((flags & 0x07) + 1));
      at += 1; // the LZW minimum code size
      skipBlocks();
    } else break;
  }
  return false;
}

/**
 * What a file is, from its bytes. Answers `{ format, kind, content_type, extension, width, height,
 * turned, animated }`; what could not be found is null, and `problem` says why.
 */
function probe(bytes) {
  const format = sniff(bytes);
  const out = { format, kind: KIND[format] || null, content_type: CONTENT_TYPE[format] || null, extension: EXTENSION[format] || null, width: null, height: null, turned: false, animated: false };
  if (out.kind === "image") {
    const s = imageSize(bytes, format);
    if (s) Object.assign(out, s);
    else out.problem = "its size in pixels could not be read";
    if (format === "gif") out.animated = gifAnimated(bytes);
  }
  out.turned = !!out.turned;
  return out;
}

module.exports = { sniff, imageSize, gifAnimated, probe, CONTENT_TYPE, EXTENSION };
