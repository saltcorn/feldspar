// A terminal program's OSC 52 copy ("clipboard") reaches the system clipboard, and a
// copy the browser refuses is said once. The browser clipboard service on its own keeps
// a typed write in the page and swallows every failure.

import { describe, expect, it, vi } from "vitest";

vi.mock("vscode", () => ({}));
vi.mock("@codingame/monaco-vscode-api", () => ({
  getService: async () => ({}),
}));
vi.mock("@codingame/monaco-vscode-api/vscode/vs/base/browser/browser", () => ({
  isSafari: false,
  isWebkitWebView: false,
}));
vi.mock("@codingame/monaco-vscode-api/vscode/vs/base/common/platform", () => ({
  isMacintosh: false,
}));
vi.mock(
  "@codingame/monaco-vscode-api/vscode/vs/platform/clipboard/common/clipboardService.service",
  () => ({ IClipboardService: {} }),
);

const { routeTypedClipboardWrites, refusedCopyMessage, succeedsWithin } =
  await import("./terminalClipboard");

/** Like `BrowserClipboardService`: a typed write goes to a map, an untyped one to the system. */
function fakeClipboard() {
  const serviceSystem: string[] = [];
  const typed = new Map<string, string>();
  const clipboard = {
    async writeText(text: string, type?: string) {
      if (type) {
        typed.set(type, text);
        return;
      }
      serviceSystem.push(text);
    },
  };
  return { clipboard, serviceSystem, typed };
}

/** A system clipboard that accepts, or refuses, every write. */
function fakeSystem(accepts: boolean) {
  const written: string[] = [];
  let refusals = 0;
  return {
    written,
    refusals: () => refusals,
    system: {
      async write(text: string) {
        if (accepts) written.push(text);
        return accepts;
      },
      refused: () => {
        refusals += 1;
      },
    },
  };
}

describe("routeTypedClipboardWrites", () => {
  it("sends an OSC 52 clipboard write to the system clipboard and keeps it in the map", async () => {
    const { clipboard, typed } = fakeClipboard();
    const sys = fakeSystem(true);
    routeTypedClipboardWrites(clipboard, sys.system);
    await clipboard.writeText("copied from claude", "clipboard");
    expect(sys.written).toEqual(["copied from claude"]);
    expect(typed.get("clipboard")).toBe("copied from claude");
    expect(sys.refusals()).toBe(0);
  });

  it("keeps the primary selection in the page", async () => {
    const { clipboard, typed } = fakeClipboard();
    const sys = fakeSystem(true);
    routeTypedClipboardWrites(clipboard, sys.system);
    await clipboard.writeText("selected", "selection");
    expect(sys.written).toEqual([]);
    expect(typed.get("selection")).toBe("selected");
  });

  it("leaves an untyped write to the service", async () => {
    const { clipboard, serviceSystem } = fakeClipboard();
    const sys = fakeSystem(true);
    routeTypedClipboardWrites(clipboard, sys.system);
    await clipboard.writeText("editor copy");
    expect(serviceSystem).toEqual(["editor copy"]);
    expect(sys.written).toEqual([]);
  });

  it("says a refused copy once per page, and keeps the text in the map", async () => {
    const { clipboard, typed } = fakeClipboard();
    const sys = fakeSystem(false);
    routeTypedClipboardWrites(clipboard, sys.system);
    await clipboard.writeText("one", "clipboard");
    await clipboard.writeText("two", "clipboard");
    expect(sys.refusals()).toBe(1);
    expect(typed.get("clipboard")).toBe("two");
  });
});

describe("succeedsWithin", () => {
  it("is true for a write that succeeds and false for one that fails", async () => {
    expect(await succeedsWithin(Promise.resolve(), 1000)).toBe(true);
    expect(
      await succeedsWithin(Promise.reject(new Error("NotAllowedError")), 1000),
    ).toBe(false);
  });

  it("is false for a write still pending at the deadline", async () => {
    vi.useFakeTimers();
    try {
      const result = succeedsWithin(new Promise(() => undefined), 2000);
      await vi.advanceTimersByTimeAsync(2000);
      expect(await result).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("refusedCopyMessage", () => {
  it("suggests HTTPS only on an insecure page", () => {
    expect(refusedCopyMessage(false, false)).toContain("HTTPS");
    expect(refusedCopyMessage(true, false)).not.toContain("HTTPS");
  });

  it("suggests Shift-select except on macOS, where xterm does not honour it", () => {
    expect(refusedCopyMessage(true, false)).toContain("Shift");
    expect(refusedCopyMessage(true, true)).not.toContain("Shift");
    expect(refusedCopyMessage(true, true)).toContain("/tui default");
  });
});
