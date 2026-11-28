// What the routes and the runner share in this worker (TODO-app-constructor AC13.3, AC13.4):
// the Rust kept it in process-wide maps (`BUSY` in constructions.rs, `RUNNERS` in
// construction_runner.rs), and one worker runs this module, so module-level maps do the same.
//
// A route's asks stop working once it has answered, so a route never waits on a run: it starts
// the run, notes it here and answers; the service (`runner.js`) waits on it and finishes it.
// Nothing here is stored: a worker that restarts forgets it, as a server restart forgot `BUSY`.
// The runner picks running constructions up again from the tables; what a planning run was
// doing is lost with it, and the admin can start another (a run left `running` then reads idle).

"use strict";

/** A map keyed by row id. An id can come as a number or as a string, and a plain `Map` tells
 * `1` and `"1"` apart, so this one keys by the id as a string. */
class ById extends Map {
  get(id) {
    return super.get(String(id));
  }
  set(id, value) {
    return super.set(String(id), value);
  }
  has(id) {
    return super.has(String(id));
  }
  delete(id) {
    return super.delete(String(id));
  }
}

/** What the construction agent is busy with, by construction id: one launch at a time, as the
 * phases are not edited under a plan run and a mockup run reads the answers. Each is
 * `{ activity, construction, application, run, during, purpose, round, known, feedback }`:
 * `activity` is `planning`, `designing`, `asking` or `feedback`, `run` the agent run, `during`
 * its `ac_runs` row, and the rest what the end of the run is judged by. The runner removes it
 * once it has recorded how the run ended. */
const busy = new ById();

/** Why another run, or an edit, has to wait while the agent is busy with `entry`. */
function busyMessage(entry) {
  const what = {
    planning: "planning the phases",
    designing: "proposing mockups",
    asking: "asking its questions",
    feedback: "planning feedback",
  }[entry.activity];
  return `the construction agent is ${what}; wait for it to finish`;
}

/** The driver of each construction, by id, as `{ stop, run, owner }`. The stop route sets `stop`
 * and aborts `run`, the agent run the driver waits on. A driver whose `owner` signal is aborted
 * no longer counts. */
const drivers = new ById();

/** The driver of construction `id`, if a live service drives it. */
function driverOf(id) {
  const slot = drivers.get(id);
  return slot && !slot.owner.signal.aborted ? slot : null;
}

/** The run a route started to plan a phase's tasks, by construction id: `{ phase, run }`. The
 * runner waits on it instead of starting a second one. */
const pendingPlans = new ById();

/** Constructions a route marked running, for the runner to drive, by id. */
const wanted = new Set();

/** Lets a route wake the runner as soon as there is new work, instead of the runner waiting
 * for its next scan. If the runner is busy and not sleeping, the wake is remembered and its
 * next sleep ends at once. */
class Waker {
  constructor() {
    this.reset();
  }

  /** Tell the runner there is work: a launch to follow or a construction to drive. */
  wake() {
    if (!this.sleepers.length) {
      this.woken = true;
      return;
    }
    const waiting = this.sleepers;
    this.sleepers = [];
    for (const resolve of waiting) resolve();
  }

  /** Wait until `wake`, `ms` or `signal`, whichever comes first. Ends at once if a wake came
   * while nobody was sleeping. */
  sleep(ms, signal) {
    return new Promise((resolve) => {
      if (this.woken || (signal && signal.aborted)) {
        this.woken = false;
        return resolve();
      }
      const done = () => {
        clearTimeout(timer);
        if (signal) signal.removeEventListener("abort", done);
        this.sleepers = this.sleepers.filter((w) => w !== done);
        resolve();
      };
      const timer = setTimeout(done, ms);
      if (signal) signal.addEventListener("abort", done, { once: true });
      this.sleepers.push(done);
    });
  }

  /** Forget the sleepers and a kept wake. */
  reset() {
    /** The resolvers of the sleeps under way. */
    this.sleepers = [];
    /** Set when `wake` is called while nobody sleeps (the runner is busy scanning). */
    this.woken = false;
  }
}

/** The runner's waker, which the routes wake once they have noted work for it. */
const waker = new Waker();

/** Forget everything: for tests, which share one module between cases. */
function reset() {
  busy.clear();
  drivers.clear();
  pendingPlans.clear();
  wanted.clear();
  waker.reset();
}

module.exports = {
  busy,
  busyMessage,
  drivers,
  driverOf,
  pendingPlans,
  wanted,
  waker,
  reset,
};
