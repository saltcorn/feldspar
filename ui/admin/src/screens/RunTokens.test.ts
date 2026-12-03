// Moving between a run and its token profile keeps the history straight: the
// run's own Back must not return to the profile.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { backToRun, openTokensFromRun } from "./RunTokens";

/** A window with just the hash and the history entry's state. */
function fakeWindow() {
  const win = {
    location: { hash: "" },
    history: {
      state: null as unknown,
      replaceState: vi.fn((state: unknown) => {
        win.history.state = state;
      }),
      back: vi.fn(),
    },
  };
  return win;
}

let win: ReturnType<typeof fakeWindow>;

beforeEach(() => {
  win = fakeWindow();
  vi.stubGlobal("window", win);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the run and its token profile", () => {
  it("steps back to the run when the run's page opened the profile", () => {
    openTokensFromRun("r1");
    expect(win.location.hash).toBe("/runs/r1/tokens");
    expect(win.history.state).toEqual({ tokensOf: "r1" });
    backToRun("r1");
    expect(win.history.back).toHaveBeenCalledOnce();
  });

  it("opens the run as a new page when the profile was reached another way", () => {
    win.location.hash = "/runs/r2/tokens";
    backToRun("r2");
    expect(win.history.back).not.toHaveBeenCalled();
    expect(win.location.hash).toBe("/runs/r2");
  });

  it("does not step back to another run's page", () => {
    openTokensFromRun("r1");
    backToRun("r3");
    expect(win.history.back).not.toHaveBeenCalled();
    expect(win.location.hash).toBe("/runs/r3");
  });
});
