// Pictures and films made byte by byte for the media library's tests (MA5): only the headers that
// say what a file is, which is all `probe.js` reads, and filler where the picture or the frames
// would be.

const u16 = (n) => Buffer.from([(n >> 8) & 0xff, n & 0xff]);
const u32 = (n) => {
  const b = Buffer.alloc(4);
  b.writeUInt32BE(n >>> 0);
  return b;
};
const i32 = (n) => {
  const b = Buffer.alloc(4);
  b.writeInt32BE(n);
  return b;
};

/** A JPEG of `width` × `height` as stored, with an EXIF orientation when given, and `pad` bytes. */
export function jpeg({ width, height, orientation = null, pad = 1000 }) {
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
  parts.push(Buffer.from([0xff, 0xda]), u16(8), Buffer.alloc(6), Buffer.alloc(pad, 0x5a), Buffer.from([0xff, 0xd9]));
  return Buffer.concat(parts);
}

/** A PNG of `width` × `height`. */
export function png({ width, height, pad = 200 }) {
  const ihdr = Buffer.concat([u32(width), u32(height), Buffer.from([8, 2, 0, 0, 0])]);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), u32(13), Buffer.from("IHDR"), ihdr, u32(0), Buffer.alloc(pad, 1)]);
}

/** A GIF of `width` × `height`. */
export const gif = ({ width, height }) => {
  const b = Buffer.alloc(32);
  b.write("GIF89a", 0, "latin1");
  b.writeUInt16LE(width, 6);
  b.writeUInt16LE(height, 8);
  return b;
};

const box = (type, ...parts) => {
  const body = Buffer.concat(parts);
  return Buffer.concat([u32(body.length + 8), Buffer.from(type, "latin1"), body]);
};

const IDENTITY = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000];
// A quarter turn: a = 0, b = 1, c = -1, d = 0.
const QUARTER = [0, 0x10000, 0, -0x10000, 0, 0, 0, 0, 0x40000000];

const tkhd = (width, height, matrix) =>
  box("tkhd", Buffer.alloc(4), u32(0), u32(0), u32(1), u32(0), u32(0), Buffer.alloc(8), Buffer.alloc(8), Buffer.concat(matrix.map(i32)), u32(width * 65536), u32(height * 65536));
const hdlr = (handler) => box("hdlr", Buffer.alloc(4), u32(0), Buffer.from(handler, "latin1"), Buffer.alloc(12), Buffer.from([0]));
const trak = (handler, width, height, matrix = IDENTITY) => box("trak", tkhd(width, height, matrix), box("mdia", hdlr(handler)));

/**
 * An MP4 (or, with `brand: "qt  "`, a QuickTime film) of `width` × `height` as stored, `seconds`
 * long, a quarter turn when `turned`, with `frames` bytes of filler in its `mdat`, and its `moov`
 * at the end when `moovLast` (as a camera writes it). A sound track comes first, so the video
 * track has to be found.
 */
export function mp4({ width, height, seconds, turned = false, frames = 4000, moovLast = false, brand = "isom" }) {
  const ftyp = box("ftyp", Buffer.from(brand, "latin1"), u32(0x200), Buffer.from("isomiso2mp41", "latin1"));
  const mvhd = box("mvhd", Buffer.alloc(4), u32(0), u32(0), u32(1000), u32(Math.round(seconds * 1000)), Buffer.alloc(80));
  const moov = box("moov", mvhd, trak("soun", 0, 0), trak("vide", width, height, turned ? QUARTER : IDENTITY));
  const filler = Buffer.alloc(frames);
  for (let i = 0; i < frames; i++) filler[i] = (i * 7 + 3) & 0xff;
  const mdat = box("mdat", filler);
  return Buffer.concat(moovLast ? [ftyp, mdat, moov] : [ftyp, moov, mdat]);
}
