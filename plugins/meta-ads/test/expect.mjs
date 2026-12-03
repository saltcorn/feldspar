// The few jest matchers v1's tests use, over node:assert, so those tests move to node --test with
// their cases and wording unchanged (MA1.6).

import assert from "node:assert/strict";

const matchers = (actual, negate) => {
  const check = (pass, message) => assert.ok(negate ? !pass : pass, `${negate ? "not " : ""}${message}`);
  const equal = (a, b) => {
    try {
      assert.deepStrictEqual(a, b);
      return true;
    } catch {
      return false;
    }
  };
  return {
    toBe: (expected) => check(Object.is(actual, expected), `expected ${JSON.stringify(actual)} to be ${JSON.stringify(expected)}`),
    toEqual: (expected) => check(equal(actual, expected), `expected ${JSON.stringify(actual)} to equal ${JSON.stringify(expected)}`),
    toContain: (item) => check(actual.includes(item), `expected ${JSON.stringify(actual)} to contain ${JSON.stringify(item)}`),
    toHaveLength: (n) => check(actual.length === n, `expected length ${n}, got ${actual.length}`),
    toBeUndefined: () => check(actual === undefined, `expected ${JSON.stringify(actual)} to be undefined`),
    toMatch: (re) => check(re.test(actual), `expected ${JSON.stringify(actual)} to match ${re}`),
  };
};

export const expect = (actual) => ({ ...matchers(actual, false), not: matchers(actual, true) });
