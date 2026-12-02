import { afterEach, describe, expect, it, vi } from "vitest";

import { observeUrl, throttled } from "./live";

afterEach(() => vi.useRealTimers());

describe("live tiles (WA6.2)", () => {
  it("are drawn at once, then no more often than the interval, and once after the last", () => {
    vi.useFakeTimers();
    let drawn = 0;
    const redraws = throttled(() => (drawn += 1), 1000);
    for (let i = 0; i < 5; i++) redraws.ask();
    expect(drawn).toBe(1);
    vi.advanceTimersByTime(1000);
    expect(drawn).toBe(2);
    vi.advanceTimersByTime(5000);
    expect(drawn).toBe(2);
    redraws.ask();
    expect(drawn).toBe(3);
    redraws.ask();
    redraws.stop();
    vi.advanceTimersByTime(5000);
    expect(drawn).toBe(3);
  });

  it("watch the stream's observe socket", () => {
    expect(observeUrl("s1", { protocol: "https:", host: "admin.example.com" })).toBe("wss://admin.example.com/api/streams/s1/observe");
  });
});
