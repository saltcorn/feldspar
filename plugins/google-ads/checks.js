// **Google's specifications for pictures and logos** (TODO-google-ads GA6.2), and whether a file of
// the media library meets them: its format, its size in bytes and pixels, and the shapes it fits.
//
// The numbers are in one place, `SPECS` and `SHAPES`, as Google gave them on 8 December 2026:
//
// - The Performance Max asset requirements of the Google Ads API (image field types, minimum sizes,
//   5120 KB), the Ads policy page on image asset formats, and the Demand Gen image specifications
//   (Help Center answer 17140672), which add the tall 9:16 picture.
// - The shapes are Google's `AssetFieldType`s. Responsive display ads take landscape and square
//   pictures, square logos and 4:1 logos. Performance Max takes those and portrait (4:5) pictures.
//   Demand Gen takes landscape, square, portrait and tall (9:16) pictures, and square logos.
// - A shape is within 1% of its ratio, as Google's reference says of responsive display ads
//   ("1.91:1 (+-1%)"). Google checks the shape when a picture is linked to an ad, not when it is
//   uploaded (`ASPECT_RATIO_NOT_ALLOWED`); this module checks it before either.
// - Formats are JPEG, PNG and GIF; an animated GIF is refused (`ANIMATED_NOT_ALLOWED`). The largest
//   file is 5120 KB, taken as 5,120,000 bytes, as Google's own sample query does.
// - Demand Gen's specifications give a square logo's minimum as 128 × 128 in one table and 144 × 144
//   in another; 128 is used, as Performance Max's.
//
// Change them here when Google does. Two answers come out of it:
//
// - `check(facts)`, when a file is added: what is wrong with it anywhere (`errors`), and for each
//   shape of its kind (a picture's or a logo's) whether it fits and why not. A picture that fits no
//   shape of its kind is an error: no ad could use it. Kept on the `ga_media` row.
// - `fitFor(media, shapes)`, when a file is chosen for an ad (GA9, GA10): refused when it fits none
//   of the shapes the ad needs, and a warning naming those it does not fit when it fits some.

"use strict";

const SPECS = {
  formats: ["jpeg", "png", "gif"],
  label: "JPEG, PNG or GIF",
  max_bytes: 5120 * 1000,
  max_label: "5120 KB",
};

/** The shapes, by Google's names (`AssetFieldType`): the ratio, the minimum size, the campaign types. */
const SHAPES = {
  MARKETING_IMAGE: { kind: "picture", label: "landscape", ratio: 1.91, ratio_name: "1.91:1", min_width: 600, min_height: 314, campaigns: ["display", "performance_max", "demand_gen"] },
  SQUARE_MARKETING_IMAGE: { kind: "picture", label: "square", ratio: 1, ratio_name: "1:1", min_width: 300, min_height: 300, campaigns: ["display", "performance_max", "demand_gen"] },
  PORTRAIT_MARKETING_IMAGE: { kind: "picture", label: "portrait", ratio: 4 / 5, ratio_name: "4:5", min_width: 480, min_height: 600, campaigns: ["performance_max", "demand_gen"] },
  TALL_PORTRAIT_MARKETING_IMAGE: { kind: "picture", label: "tall portrait", ratio: 9 / 16, ratio_name: "9:16", min_width: 600, min_height: 1067, campaigns: ["demand_gen"] },
  LOGO: { kind: "logo", label: "square logo", ratio: 1, ratio_name: "1:1", min_width: 128, min_height: 128, campaigns: ["display", "performance_max", "demand_gen"] },
  LANDSCAPE_LOGO: { kind: "logo", label: "landscape logo", ratio: 4, ratio_name: "4:1", min_width: 512, min_height: 128, campaigns: ["display", "performance_max"] },
};

/** What a library file is for (`ga_media.kind`). */
const KINDS = ["picture", "logo"];

/** How far from a shape's ratio a file may be: Google allows 1%. */
const TOLERANCE = 0.01;

const within = (r, target) => Math.abs(r - target) / target <= TOLERANCE;

/** The name of the shape `width` × `height` is, or `w:h` rounded, for saying what it is. */
function ratioName(width, height) {
  if (!width || !height) return null;
  const r = width / height;
  for (const s of Object.values(SHAPES)) if (within(r, s.ratio)) return s.ratio_name;
  return r >= 1 ? `${Math.round(r * 100) / 100}:1` : `1:${Math.round((1 / r) * 100) / 100}`;
}

const kb = (n) => `${Math.round(n / 1000)} KB`;

/** Google's MIME type of an image asset (`IMAGE_JPEG`) as a format (`jpeg`). */
const formatOfMime = (mime) => ({ IMAGE_JPEG: "jpeg", IMAGE_PNG: "png", IMAGE_GIF: "gif" })[mime] || (mime ? String(mime).toLowerCase() : null);

/** Why a file does not fit a shape, or null when it does. */
function shapeProblem(f, name) {
  const s = SHAPES[name];
  if (!within(f.width / f.height, s.ratio)) return `Google wants ${s.ratio_name} for a ${s.label}; this is ${ratioName(f.width, f.height)}`;
  if (f.width < s.min_width || f.height < s.min_height) {
    return `Google wants at least ${s.min_width} × ${s.min_height} pixels for a ${s.label}; this is ${f.width} × ${f.height}`;
  }
  return null;
}

/**
 * Check a file's facts (`probe.js`: `format`, `width`, `height`, `animated`, `problem`, and `size`
 * in bytes) as a picture or a logo (`kind`). Answers `{ errors, ratio, shapes: { name: null | "why
 * not" }, fits: [names] }`: an error means it can be used in no ad.
 */
function check(f, kind = "picture") {
  const errors = [];
  if (!KINDS.includes(kind)) errors.push(`It must be a picture or a logo, not ${JSON.stringify(kind)}`);
  if (!SPECS.formats.includes(f.format)) {
    errors.push(`Google's image assets are ${SPECS.label}; this is ${f.format && f.format !== "unknown" ? f.format.toUpperCase() : "none of them"}`);
  } else {
    if (f.problem) errors.push(`It could not be read: ${f.problem}`);
    if (f.animated) errors.push("Google takes no animated pictures as image assets; this GIF moves");
  }
  if (typeof f.size === "number" && f.size > SPECS.max_bytes) errors.push(`Google takes pictures of up to ${SPECS.max_label}; this is ${kb(f.size)}`);
  const shapes = {};
  const fits = [];
  if (!errors.length && f.width && f.height) {
    for (const [name, s] of Object.entries(SHAPES)) {
      if (s.kind !== kind) continue;
      shapes[name] = shapeProblem(f, name);
      if (!shapes[name]) fits.push(name);
    }
    if (!fits.length) {
      const which = Object.values(SHAPES).filter((s) => s.kind === kind);
      errors.push(
        `It fits none of the shapes Google takes for a ${kind}: ${which.map((s) => `${s.label} ${s.ratio_name} from ${s.min_width} × ${s.min_height}`).join(", ")}; this is ${f.width} × ${f.height} (${ratioName(f.width, f.height)})`,
      );
    }
  }
  return { errors, ratio: ratioName(f.width, f.height), shapes, fits };
}

/**
 * Whether a file of the library can be one of an ad's pictures or logos, in the shapes it needs
 * (names of `SHAPES`, such as `["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE"]`). `media` is a
 * `ga_media` row (its `checks`) or the answer of `check`. Answers `{ ok, refused, warning, fits }`:
 * refused, with why, when it fits none of them (or cannot be used at all, or has not been checked
 * yet); otherwise a warning naming the shapes it does not fit, if any, and the shapes it fits.
 */
function fitFor(media, shapes) {
  const checks = media && "errors" in media ? media : media?.checks;
  const unknown = (shapes || []).filter((s) => !SHAPES[s]);
  if (unknown.length) throw new Error(`no such shape: ${unknown.join(", ")}`);
  if (!checks) return { ok: false, refused: "It has not been checked yet", warning: null, fits: [] };
  if (checks.errors?.length) return { ok: false, refused: checks.errors.join("; "), warning: null, fits: [] };
  const wanted = shapes && shapes.length ? shapes : Object.keys(checks.shapes || {});
  const fits = wanted.filter((s) => checks.shapes?.[s] === null);
  const misses = wanted.filter((s) => checks.shapes?.[s] !== null);
  const why = (s) => checks.shapes?.[s] ?? `Google wants a ${SHAPES[s].kind === "logo" ? "logo" : "picture"} for a ${SHAPES[s].label}`;
  if (!fits.length) return { ok: false, refused: `It fits none of the shapes the ad needs: ${misses.map(why).join("; ")}`, warning: null, fits };
  if (!misses.length) return { ok: true, refused: null, warning: null, fits };
  return { ok: true, refused: null, warning: `Not a ${misses.map((s) => SHAPES[s].label).join(" or ")}: ${misses.map(why).join("; ")}`, fits };
}

module.exports = { SPECS, SHAPES, KINDS, TOLERANCE, ratioName, formatOfMime, check, fitFor };
