// Pictures made byte by byte for the media library's tests (GA6), copied from Meta ads' and cut to
// pictures: only the headers that say what a file is, which is all `probe.js` reads, and filler
// where the picture would be.

const u16 = (n) => Buffer.from([(n >> 8) & 0xff, n & 0xff]);
const u32 = (n) => {
  const b = Buffer.alloc(4);
  b.writeUInt32BE(n >>> 0);
  return b;
};

/** A JPEG of `width` × `height` as stored, with an EXIF orientation when given, and `pad` bytes. */
export function jpeg({ width, height, orientation = null, pad = 1000, fill = 0x5a }) {
  const parts = [Buffer.from([0xff, 0xd8])];
  if (orientation) {
    // Exif, big-endian TIFF, one IFD of one entry: Orientation (0x0112), SHORT, 1.
    const tiff = Buffer.concat([Buffer.from("MM\0*", "latin1"), u32(8), u16(1), u16(0x0112), u16(3), u32(1), u16(orientation), u16(0), u32(0)]);
    const body = Buffer.concat([Buffer.from("Exif\0\0", "latin1"), tiff]);
    parts.push(Buffer.from([0xff, 0xe1]), u16(body.length + 2), body);
  }
  // A comment, so the frame header is not where a naive reader would look.
  const comment = Buffer.from("made for a test", "latin1");
  parts.push(Buffer.from([0xff, 0xfe]), u16(comment.length + 2), comment);
  // SOF0: precision, height, width, three components.
  parts.push(Buffer.from([0xff, 0xc0]), u16(17), Buffer.from([8]), u16(height), u16(width), Buffer.from([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]));
  parts.push(Buffer.from([0xff, 0xda]), u16(8), Buffer.alloc(6), Buffer.alloc(pad, fill), Buffer.from([0xff, 0xd9]));
  return Buffer.concat(parts);
}

/** A PNG of `width` × `height`. */
export function png({ width, height, pad = 200 }) {
  const ihdr = Buffer.concat([u32(width), u32(height), Buffer.from([8, 2, 0, 0, 0])]);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), u32(13), Buffer.from("IHDR"), ihdr, u32(0), Buffer.alloc(pad, 1)]);
}

/**
 * A GIF of `width` × `height`: one frame, or `frames` of them, with the looping extension when
 * `loop`. Each frame's data holds 0x21 and 0x2c bytes, which a reader that searched instead of
 * walking the blocks would take for headers.
 */
export function gif({ width, height, frames = 1, loop = false }) {
  const le16 = (n) => Buffer.from([n & 0xff, (n >> 8) & 0xff]);
  // A global colour table of two colours (flags 0x80, size 2^(0+1)).
  const parts = [Buffer.from("GIF89a", "latin1"), le16(width), le16(height), Buffer.from([0x80, 0, 0]), Buffer.from([0, 0, 0, 255, 255, 255])];
  if (loop) parts.push(Buffer.from([0x21, 0xff, 11]), Buffer.from("NETSCAPE2.0", "latin1"), Buffer.from([3, 1, 0, 0, 0]));
  for (let i = 0; i < frames; i++) {
    parts.push(Buffer.from([0x21, 0xf9, 4, 0, 10, 0, 0, 0])); // a graphic control extension
    parts.push(Buffer.from([0x2c]), le16(0), le16(0), le16(width), le16(height), Buffer.from([0]));
    parts.push(Buffer.from([2, 6, 0x2c, 0x21, 0x2c, 0x21, 0x3b, 0x00, 0]));
  }
  parts.push(Buffer.from([0x3b]));
  return Buffer.concat(parts);
}

/** A WebP (VP8X) of `width` × `height`. */
export function webp({ width, height }) {
  const b = Buffer.alloc(40);
  b.write("RIFF", 0, "latin1");
  b.writeUInt32LE(32, 4);
  b.write("WEBP", 8, "latin1");
  b.write("VP8X", 12, "latin1");
  b.writeUIntLE(width - 1, 24, 3);
  b.writeUIntLE(height - 1, 27, 3);
  return b;
}
