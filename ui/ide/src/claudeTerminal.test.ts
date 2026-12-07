// Opening Claude Code's tab waits for the workbench to restore its editors:
// before then VS Code has nothing registered to open a `vscode-terminal:` tab,
// and takes it for a text file it cannot read.

import { describe, expect, it, vi } from "vitest";

const phase = vi.hoisted(() => {
  let reached!: () => void;
  const restored = new Promise<void>((resolve) => (reached = resolve));
  return { restored, reach: () => reached(), created: [] as unknown[] };
});

vi.mock("monaco-editor", () => ({}));
vi.mock("vscode", () => ({}));
vi.mock("@codingame/monaco-vscode-api", () => ({
  getService: async (id: { name: string }) =>
    id.name === "lifecycle"
      ? { when: () => phase.restored }
      : {
          createTerminal: async (options: unknown) => {
            phase.created.push(options);
            return { focusWhenReady: async () => undefined };
          },
        },
}));
vi.mock(
  "@codingame/monaco-vscode-api/vscode/vs/workbench/services/lifecycle/common/lifecycle.service",
  () => ({ ILifecycleService: { name: "lifecycle" } }),
);

const { openClaudeTerminal } = await import("./claudeTerminal");

describe("openClaudeTerminal", () => {
  it("opens the tab only once the workbench has restored its editors", async () => {
    const terminal = {
      override: {
        ITerminalService: { name: "terminal" },
        SimpleTerminalProcess: class {},
      },
      changes: {},
    } as unknown as Parameters<typeof openClaudeTerminal>[0];
    const opening = openClaudeTerminal(terminal, "shop", "Shop");
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(phase.created).toEqual([]);
    phase.reach();
    await opening;
    expect(phase.created).toHaveLength(1);
  });
});
