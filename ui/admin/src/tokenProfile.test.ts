import { describe, expect, it } from "vitest";

import { share, tokenProfile } from "./tokenProfile";

const context = {
  messages: [
    { role: "user", content: "Build it." },
    {
      role: "assistant",
      content: "",
      tool_calls: [
        { id: "a", name: "read_file", arguments: {} },
        { id: "b", name: "read_file", arguments: {} },
      ],
    },
    { role: "assistant", content: "", tool_calls: [{ id: "c", name: "edit_schema", arguments: {} }] },
  ],
  call_stats: {
    a: { step: 1, elapsed_ms: 40, args_tokens: 10, result_tokens: 2000, reads: 3 },
    b: { step: 1, elapsed_ms: 60, args_tokens: 12, result_tokens: 500, reads: 1 },
    c: { step: 2, args_tokens: 300, result_tokens: 50, reads: 2 },
  },
  ledger: {
    steps: [
      { step: 1, model: "m", usage: { input_tokens: 1000, output_tokens: 40 }, elapsed_ms: 900 },
      {
        step: 2,
        model: "m",
        usage: { input_tokens: 4000, cached_input_tokens: 3000, output_tokens: 320 },
        elapsed_ms: 2100,
        compacted: true,
      },
    ],
  },
};

describe("a run's token profile", () => {
  it("costs each call its result times the model calls that read it, heaviest first", () => {
    const profile = tokenProfile(context);
    expect(profile.calls.map((c) => [c.id, c.readTokens])).toEqual([
      ["a", 6000],
      ["b", 500],
      ["c", 100],
    ]);
    expect(profile.readTokens).toBe(6600);
    expect(profile.argsTokens).toBe(322);
    expect(profile.measured).toBe(true);
  });

  it("adds up the calls to each tool, and their time only where it was measured", () => {
    const [read, edit] = tokenProfile(context).tools;
    expect(read).toMatchObject({ name: "read_file", calls: 2, resultTokens: 2500, readTokens: 6500, ms: 100 });
    expect(edit).toMatchObject({ name: "edit_schema", calls: 1, argsTokens: 300, ms: null });
  });

  it("lists the model calls as reported, with the tool calls each asked for", () => {
    const profile = tokenProfile(context);
    expect(profile.steps).toEqual([
      { step: 1, model: "m", input: 1000, cached: 0, output: 40, ms: 900, compacted: false, calls: 2, argsTokens: 22 },
      { step: 2, model: "m", input: 4000, cached: 3000, output: 320, ms: 2100, compacted: true, calls: 1, argsTokens: 300 },
    ]);
    expect([profile.input, profile.cached, profile.output]).toEqual([5000, 3000, 360]);
  });

  it("is unmeasured for a run stored before tool calls were profiled", () => {
    const profile = tokenProfile({ ...context, call_stats: undefined });
    expect(profile.measured).toBe(false);
    expect(profile.tools).toEqual([]);
    expect(profile.steps).toHaveLength(2);
    expect(tokenProfile(null).steps).toEqual([]);
  });

  it("says a share as a whole percentage, and nothing of nothing", () => {
    expect(share(1, 3)).toBe(33);
    expect(share(5, 0)).toBeNull();
  });
});
