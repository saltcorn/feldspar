// **Meta's specifications for pictures and films** (TODO-meta-ads MA5.2), and whether a file of the
// media library meets them: its format, its size in bytes and pixels, a film's length, and the
// placements its shape fits.
//
// The numbers are in one place, `SPECS` and `PLACEMENTS`, after Meta's Ads Guide. They were not
// checked against a live copy of it when written: that is a hand check, and so is keeping them up
// to date — change them here when Meta does. They are what Meta asks for, not only what it
// accepts: a landscape picture *can* run in stories, letterboxed, and that is what the warning is
// for.
//
// Two answers come out of it:
//
// - `check(facts)`, when a file is added: what is wrong with it anywhere (`errors`: a format Meta
//   does not take, too large, too small, a film too short or long), and per placement whether it
//   fits and why not. Kept on the `ma_media` row.
// - `fitFor(media, placements)`, when a file is chosen for an ad (the launch builder, MA6): refused
//   if it fits none of the ad's placements, a warning naming those it does not fit when it fits
//   some, and fine when it fits all of them.

"use strict";

const MB = 1024 * 1024;

const SPECS = {
  image: { formats: ["jpeg", "png"], label: "JPEG or PNG", max_bytes: 30 * MB, min_width: 600, min_height: 600 },
  video: { formats: ["mp4", "mov"], label: "MP4 or MOV", max_bytes: 4 * 1024 * MB, min_width: 120, min_height: 120, min_length: 1, max_length: 241 * 60 },
};

/** The shapes Meta names, as width over height. */
const RATIOS = { "1:1": 1, "4:5": 4 / 5, "9:16": 9 / 16, "1.91:1": 1.91, "16:9": 16 / 9 };

/** How far from a shape a file may be and still be that shape: Meta allows 3%. */
const TOLERANCE = 0.03;

/**
 * The placements, grouped as Meta's Ads Guide groups their shapes. `ratios` are the shapes a
 * placement takes; `range` is a span of shapes it takes all of (the feeds take anything from 4:5
 * to 1.91:1). A film's length is checked per placement too.
 */
const PLACEMENTS = {
  feed: { label: "feeds", range: ["4:5", "1.91:1"], kinds: ["image", "video"], max_length: 241 * 60 },
  stories: { label: "stories", ratios: ["9:16"], kinds: ["image", "video"], max_length: 60, min_width: 500 },
  reels: { label: "reels", ratios: ["9:16"], kinds: ["image", "video"], max_length: 15 * 60, min_width: 500 },
  right_column: { label: "Facebook's right column", ratios: ["1:1", "1.91:1"], kinds: ["image"] },
  search: { label: "search results", ratios: ["1:1", "1.91:1"], kinds: ["image", "video"] },
};

const ALL = Object.keys(PLACEMENTS);

const within = (r, target) => Math.abs(r - target) / target <= TOLERANCE;

/** The name of the shape `width` × `height` is, or `w:h` rounded, for saying what it is. */
function ratioName(width, height) {
  if (!width || !height) return null;
  const r = width / height;
  for (const [name, value] of Object.entries(RATIOS)) if (within(r, value)) return name;
  return r >= 1 ? `${(Math.round(r * 100) / 100).toString()}:1` : `1:${(Math.round((1 / r) * 100) / 100).toString()}`;
}

const bytes = (n) => (n >= 1024 * MB ? `${Math.round((n / (1024 * MB)) * 10) / 10} GB` : `${Math.round((n / MB) * 10) / 10} MB`);
const seconds = (s) => (s >= 120 ? `${Math.round(s / 6) / 10} minutes` : s === 1 ? "1 second" : `${Math.round(s * 10) / 10} seconds`);

/** Why a file does not fit a placement, or null when it does. */
function placementProblem(f, name) {
  const p = PLACEMENTS[name];
  if (!p.kinds.includes(f.kind)) return `Meta shows no ${f.kind === "video" ? "films" : "pictures"} in ${p.label}`;
  const r = f.width / f.height;
  const shape = ratioName(f.width, f.height);
  if (p.range) {
    const [lo, hi] = p.range.map((n) => RATIOS[n]);
    if (r < lo * (1 - TOLERANCE) || r > hi * (1 + TOLERANCE)) return `Meta wants shapes from ${p.range[0]} to ${p.range[1]} in ${p.label}; this is ${shape}`;
  } else if (!p.ratios.some((n) => within(r, RATIOS[n]))) {
    return `Meta wants ${p.ratios.join(" or ")} in ${p.label}; this is ${shape}`;
  }
  if (p.min_width && f.width < p.min_width) return `Meta wants at least ${p.min_width} pixels across in ${p.label}; this has ${f.width}`;
  if (f.kind === "video" && p.max_length && f.length > p.max_length) return `Meta takes films of up to ${seconds(p.max_length)} in ${p.label}; this is ${seconds(f.length)}`;
  return null;
}

/**
 * Check a file's facts (`probe.js`: `kind`, `format`, `width`, `height`, `length`, and `size` in
 * bytes) against Meta's specifications. Answers `{ errors, ratio, placements: { name: null |
 * "why not" }, fits: [names] }`: an error means it can be used nowhere.
 */
function check(f) {
  const errors = [];
  const spec = SPECS[f.kind];
  if (!spec) {
    errors.push(`Meta's ads take JPEG or PNG pictures and MP4 or MOV films; this is ${f.format && f.format !== "unknown" ? f.format.toUpperCase() : "neither"}`);
  } else {
    const kind = f.kind === "video" ? "films" : "pictures";
    if (!spec.formats.includes(f.format)) errors.push(`Meta's ads take ${spec.label} ${kind}; this is ${f.format.toUpperCase()}`);
    if (f.problem) errors.push(`It could not be read: ${f.problem}`);
    if (typeof f.size === "number" && f.size > spec.max_bytes) errors.push(`Meta takes ${kind} of up to ${bytes(spec.max_bytes)}; this is ${bytes(f.size)}`);
    if (f.width && f.height && (f.width < spec.min_width || f.height < spec.min_height)) {
      errors.push(`Meta needs ${kind} of at least ${spec.min_width} × ${spec.min_height} pixels; this is ${f.width} × ${f.height}`);
    }
    if (f.kind === "video" && typeof f.length === "number") {
      if (f.length < spec.min_length) errors.push(`Meta takes films of at least ${seconds(spec.min_length)}; this is ${seconds(f.length)}`);
      if (f.length > spec.max_length) errors.push(`Meta takes films of up to ${seconds(spec.max_length)}; this is ${seconds(f.length)}`);
    } else if (f.kind === "video" && !f.problem) errors.push("Its length could not be read");
  }
  const placements = {};
  const fits = [];
  if (!errors.length && f.width && f.height) {
    for (const name of ALL) {
      placements[name] = placementProblem(f, name);
      if (!placements[name]) fits.push(name);
    }
  }
  return { errors, ratio: ratioName(f.width, f.height), placements, fits };
}

/**
 * Whether a file of the library can go in an ad shown in `placements` (names of `PLACEMENTS`;
 * none or empty is Advantage+ placements, which is all of them). `media` is an `ma_media` row
 * (its `checks`) or the answer of `check`. Answers `{ ok, refused, warning }`: refused, with why,
 * when it fits none of them (or cannot be used at all, or has not been checked yet); otherwise a
 * warning naming the placements it does not fit, if any.
 */
function fitFor(media, placements) {
  const checks = media && "errors" in media ? media : media?.checks;
  if (!checks) return { ok: false, refused: "It has not been checked yet", warning: null };
  if (checks.errors?.length) return { ok: false, refused: checks.errors.join("; "), warning: null };
  const wanted = placements && placements.length ? placements : ALL;
  const unknown = wanted.filter((p) => !PLACEMENTS[p]);
  if (unknown.length) throw new Error(`no such placement: ${unknown.join(", ")}`);
  const misses = wanted.filter((p) => checks.placements?.[p] !== null && checks.placements?.[p] !== undefined);
  const unchecked = wanted.filter((p) => checks.placements?.[p] === undefined);
  if (unchecked.length === wanted.length) return { ok: false, refused: "It has not been checked yet", warning: null };
  if (misses.length + unchecked.length === wanted.length) {
    return { ok: false, refused: `It fits none of the ad's placements: ${misses.map((p) => checks.placements[p]).join("; ")}`, warning: null };
  }
  if (!misses.length) return { ok: true, refused: null, warning: null };
  return { ok: true, refused: null, warning: `Not shown well in ${misses.map((p) => PLACEMENTS[p].label).join(", ")}: ${misses.map((p) => checks.placements[p]).join("; ")}` };
}

module.exports = { SPECS, RATIOS, PLACEMENTS, TOLERANCE, ratioName, check, fitFor };
