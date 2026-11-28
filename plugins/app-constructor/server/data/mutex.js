// A lock per key, for the store's read-then-write changes (TODO-app-constructor AC13.1).
//
// The Rust store locked rows with `SELECT … FOR UPDATE`, so that a phase was never deleted
// while a task was being added to it. A module's `db` has no row locks, and `db.atomically`
// only writes, so a change has to read first and write after. This lock keeps other changes
// out between the two. Only one worker runs the module and nothing else writes its tables, so
// a lock in this process is enough.

"use strict";

/** A lock per key. `run(key, fn)` runs `fn` once every earlier `run` of the same key has
 * finished, and resolves to what `fn` resolved to. Different keys do not wait for each other. */
function keyedMutex() {
  // The last change queued per key, which the next one waits for. A failed change counts as done.
  const tails = new Map();
  const run = (key, fn) => {
    const before = tails.get(key) || Promise.resolve();
    const result = before.then(() => fn());
    const tail = result.then(
      () => {},
      () => {}
    );
    tails.set(key, tail);
    // Forget a key once nothing waits on it, so the map holds only keys in use.
    tail.then(() => {
      if (tails.get(key) === tail) tails.delete(key);
    });
    return result;
  };
  return { run, held: () => tails.size };
}

module.exports = { keyedMutex };
