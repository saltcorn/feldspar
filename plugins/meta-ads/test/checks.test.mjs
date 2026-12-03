// What a picture or film is (`probe.js`) and how it does against Meta's specifications
// (`checks.js`, MA5.2): formats, sizes, shapes per placement and length, and whether a file can go
// in an ad shown in some placements.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { jpeg, png, gif, mp4 } from "./media-files.mjs";

const require = createRequire(import.meta.url);
const { probe, sniff } = require("../probe.js");
const { check, fitFor, ratioName } = require("../checks.js");

/** Probe bytes as the service does: a head, and parts read on demand, counted. */
async function facts(bytes, head = 64 * 1024) {
  const reads = [];
  const readAt = async (offset, length) => {
    reads.push({ offset, length });
    return bytes.subarray(offset, offset + length);
  };
  const f = await probe(bytes.subarray(0, head), readAt, bytes.length);
  return { ...f, size: bytes.length, reads };
}

test("pictures: format and size in pixels, turned by the EXIF orientation", async () => {
  const p = await facts(jpeg({ width: 1080, height: 1350 }));
  assert.deepEqual([p.format, p.kind, p.content_type, p.width, p.height, p.turned], ["jpeg", "image", "image/jpeg", 1080, 1350, false]);

  // A phone's portrait photo, stored landscape with orientation 6 (a quarter turn).
  const turned = await facts(jpeg({ width: 1920, height: 1080, orientation: 6 }));
  assert.deepEqual([turned.width, turned.height, turned.turned], [1080, 1920, true]);
  const upright = await facts(jpeg({ width: 1920, height: 1080, orientation: 1 }));
  assert.deepEqual([upright.width, upright.height], [1920, 1080]);

  const q = await facts(png({ width: 1200, height: 628 }));
  assert.deepEqual([q.format, q.width, q.height], ["png", 1200, 628]);
  const g = await facts(gif({ width: 600, height: 600 }));
  assert.deepEqual([g.format, g.kind, g.width], ["gif", "image", 600]);

  assert.equal(sniff(Buffer.from("not a picture at all")), "unknown");
});

test("films: length and size from the movie box, wherever it is, read in parts", async () => {
  const film = mp4({ width: 1080, height: 1920, seconds: 14.5, frames: 300000 });
  const f = await facts(film, 4096);
  assert.deepEqual([f.format, f.kind, f.content_type, f.width, f.height, f.length], ["mp4", "video", "video/mp4", 1080, 1920, 14.5]);

  // A camera's: moov after 300 kB of frames, portrait stored landscape with a quarter turn.
  const camera = mp4({ width: 1920, height: 1080, seconds: 30, turned: true, moovLast: true, frames: 300000, brand: "qt  " });
  const c = await facts(camera, 4096);
  assert.deepEqual([c.format, c.content_type, c.width, c.height, c.turned, c.length], ["mov", "video/quicktime", 1080, 1920, true, 30]);
  // Only box headers and the movie box were read, never the frames.
  assert.ok(c.reads.every((r) => r.length < 2000), JSON.stringify(c.reads));

  // A film cut short, with no movie box.
  const cut = await facts(camera.subarray(0, 200000), 4096);
  assert.match(cut.problem, /no movie box/);
});

test("the checks: a picture for the feeds, one for stories, and what Meta does not take", async () => {
  const feed = check(await facts(jpeg({ width: 1080, height: 1350 })));
  assert.deepEqual(feed.errors, []);
  assert.equal(feed.ratio, "4:5");
  assert.deepEqual(feed.fits, ["feed"]);
  assert.equal(feed.placements.feed, null);
  assert.equal(feed.placements.stories, "Meta wants 9:16 in stories; this is 4:5");
  assert.equal(feed.placements.right_column, "Meta wants 1:1 or 1.91:1 in Facebook's right column; this is 4:5");

  const square = check(await facts(png({ width: 1080, height: 1080 })));
  assert.deepEqual(square.fits, ["feed", "right_column", "search"]);
  const wide = check(await facts(png({ width: 1200, height: 628 })));
  assert.equal(wide.ratio, "1.91:1");
  assert.deepEqual(wide.fits, ["feed", "right_column", "search"]);

  const story = check(await facts(jpeg({ width: 1080, height: 1920 })));
  assert.deepEqual(story.fits, ["stories", "reels"]);
  assert.match(story.placements.feed, /Meta wants shapes from 4:5 to 1.91:1 in feeds; this is 9:16/);

  const tiny = check(await facts(jpeg({ width: 400, height: 400 })));
  assert.deepEqual(tiny.errors, ["Meta needs pictures of at least 600 × 600 pixels; this is 400 × 400"]);
  assert.deepEqual(tiny.fits, []);
  assert.deepEqual(check(await facts(gif({ width: 800, height: 800 }))).errors, ["Meta's ads take JPEG or PNG pictures; this is GIF"]);
  assert.match(check(await facts(Buffer.from("plain text, called .jpg"))).errors[0], /JPEG or PNG pictures and MP4 or MOV films; this is neither/);
  assert.deepEqual(check({ ...(await facts(png({ width: 1080, height: 1080 }))), size: 31 * 1024 * 1024 }).errors, ["Meta takes pictures of up to 30 MB; this is 31 MB"]);
});

test("the checks of films: length overall and per placement", async () => {
  const reel = check(await facts(mp4({ width: 1080, height: 1920, seconds: 75 })));
  assert.deepEqual(reel.errors, []);
  assert.deepEqual(reel.fits, ["reels"], "too long for stories");
  assert.equal(reel.placements.stories, "Meta takes films of up to 60 seconds in stories; this is 75 seconds");
  assert.equal(reel.placements.right_column, "Meta shows no films in Facebook's right column");

  const blink = check(await facts(mp4({ width: 1080, height: 1080, seconds: 0.5 })));
  assert.deepEqual(blink.errors, ["Meta takes films of at least 1 second; this is 0.5 seconds"]);
  const epic = check(await facts(mp4({ width: 1920, height: 1080, seconds: 5 * 3600 })));
  assert.deepEqual(epic.errors, ["Meta takes films of up to 241 minutes; this is 300 minutes"]);
  assert.equal(ratioName(1920, 1080), "16:9");
  assert.equal(ratioName(1000, 3000), "1:3");
});

test("fitFor: refused when it fits none of the ad's placements, a warning when it misses some", async () => {
  const media = { checks: check(await facts(jpeg({ width: 1080, height: 1350 }))) };
  assert.deepEqual(fitFor(media, ["feed"]), { ok: true, refused: null, warning: null });
  // Advantage+ placements: all of them.
  const all = fitFor(media, []);
  assert.equal(all.ok, true);
  assert.match(all.warning, /^Not shown well in stories, reels, Facebook's right column, search results: Meta wants 9:16 in stories; this is 4:5/);
  const some = fitFor(media, ["feed", "stories"]);
  assert.equal(some.warning, "Not shown well in stories: Meta wants 9:16 in stories; this is 4:5");
  const none = fitFor(media, ["stories", "reels"]);
  assert.equal(none.ok, false);
  assert.equal(none.refused, "It fits none of the ad's placements: Meta wants 9:16 in stories; this is 4:5; Meta wants 9:16 in reels; this is 4:5");

  const bad = { checks: check(await facts(gif({ width: 800, height: 800 }))) };
  assert.deepEqual(fitFor(bad, ["feed"]), { ok: false, refused: "Meta's ads take JPEG or PNG pictures; this is GIF", warning: null });
  assert.equal(fitFor({ checks: null }, ["feed"]).refused, "It has not been checked yet");
  assert.throws(() => fitFor(media, ["billboard"]), /no such placement: billboard/);
});
