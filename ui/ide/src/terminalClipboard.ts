/**
 * Copying from a terminal program to the system clipboard (OSC 52).
 *
 * A program that draws its own selection, such as Claude Code's fullscreen mode, tmux
 * or vim with the mouse on, copies by writing an OSC 52 escape sequence. VS Code's xterm
 * hands that to the clipboard service as `writeText(text, "clipboard")`, or `"selection"`
 * for the primary selection. In the web workbench, `BrowserClipboardService` keeps any
 * text that has a type in a map inside the page and never writes it to the system
 * clipboard. Desktop VS Code doesn't have the problem, because Electron understands both
 * types. So in the browser the program clears its selection as if the copy had worked,
 * and nothing can be pasted.
 *
 * The fix: text written as `"clipboard"` also goes to the system clipboard. The map is
 * still written, so an OSC 52 read still answers from it, and the system clipboard is
 * never read on a program's request. `"selection"` stays in the page, since a browser
 * has no primary selection to write. The only caller in the workbench that passes
 * `"clipboard"` is xterm's clipboard addon.
 *
 * ## Saying when the browser refuses
 *
 * The copy arrives over the terminal's socket a moment after the mouse is released, not
 * inside the gesture, and a browser may refuse it. On plain http other than localhost
 * there is no `navigator.clipboard` at all, and the old `execCommand("copy")` is all that
 * is left. The service's own untyped `writeText` swallows every failure, so the system
 * write is done here instead, where a refusal can be seen. A refused copy shows one
 * warning per page saying how to copy instead.
 *
 * The exception is WebKit (Safari). There the service keeps a clipboard write open from
 * each click and keypress and completes it with the next `writeText`, which is the one
 * way Safari accepts a write that arrives after the gesture. Writing here would bypass
 * that, so on WebKit the copy goes through the service, and a refusal is not reported.
 */

import * as vscode from "vscode";
import { getService } from "@codingame/monaco-vscode-api";
import {
  isSafari,
  isWebkitWebView,
} from "@codingame/monaco-vscode-api/vscode/vs/base/browser/browser";
import { isMacintosh } from "@codingame/monaco-vscode-api/vscode/vs/base/common/platform";
import { IClipboardService } from "@codingame/monaco-vscode-api/vscode/vs/platform/clipboard/common/clipboardService.service";

/** The part of the clipboard service this changes. */
export interface TextClipboard {
  writeText(text: string, type?: string): Promise<void>;
}

/** How a terminal's copy reaches the system clipboard. */
export interface SystemClipboard {
  /** Write `text`; false when the browser refused. */
  write(text: string): Promise<boolean>;
  /** Called after the first refusal on the page, and not again. */
  refused(): void;
}

/**
 * Make `clipboard`'s `"clipboard"`-typed writes reach the system clipboard through
 * `system`.
 */
export function routeTypedClipboardWrites(
  clipboard: TextClipboard,
  system: SystemClipboard,
): void {
  const writeText = clipboard.writeText.bind(clipboard);
  let told = false;
  clipboard.writeText = async (text, type) => {
    await writeText(text, type);
    if (type === "clipboard" && !(await system.write(text)) && !told) {
      told = true;
      system.refused();
    }
  };
}

/**
 * How long `navigator.clipboard.writeText` may take before the copy counts as refused.
 * Chrome under test left a write that came seconds after the gesture pending, neither
 * done nor refused, and a copy that never ends must still be said.
 */
export const CLIPBOARD_WRITE_TIMEOUT_MS = 2000;

/** Whether `write` succeeds within `ms`: false if it fails or is still pending then. */
export function succeedsWithin(
  write: Promise<unknown>,
  ms: number,
): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    write.then(
      () => (clearTimeout(timer), resolve(true)),
      () => (clearTimeout(timer), resolve(false)),
    );
  });
}

/** Write `text` with `navigator.clipboard` where the page has it, else `execCommand("copy")`. */
export async function writeSystemClipboard(text: string): Promise<boolean> {
  if (window.isSecureContext && navigator.clipboard?.writeText != null) {
    const write = Promise.resolve().then(() =>
      navigator.clipboard.writeText(text),
    );
    if (await succeedsWithin(write, CLIPBOARD_WRITE_TIMEOUT_MS)) {
      return true;
    }
    // Refused or stuck, for want of focus or permission: the old way may still be allowed.
  }
  return execCommandCopy(text);
}

/** Copy `text` through a hidden textarea, giving focus back to what had it. */
function execCommandCopy(text: string): boolean {
  const focused = document.activeElement;
  const area = document.createElement("textarea");
  area.setAttribute("aria-hidden", "true");
  area.style.position = "fixed";
  area.style.top = "0";
  area.style.left = "0";
  area.style.width = "1px";
  area.style.height = "1px";
  area.style.opacity = "0";
  area.value = text;
  document.body.appendChild(area);
  let copied = false;
  try {
    area.focus();
    area.select();
    copied = document.execCommand("copy");
  } catch {
    copied = false;
  } finally {
    area.remove();
    if (focused instanceof HTMLElement) {
      focused.focus();
    }
  }
  return copied;
}

/** What a refused copy says: other ways to copy, and HTTPS where the page lacks it. */
export function refusedCopyMessage(secure: boolean, mac: boolean): string {
  const select = mac
    ? "run /tui default in Claude Code to select and copy with the terminal's own selection"
    : "hold Shift while selecting and copy with Ctrl+Shift+C, or run /tui default in Claude Code";
  const https = secure
    ? ""
    : " Copying from the terminal works when Saltcorn is served over HTTPS.";
  return `The browser did not let the terminal copy to the clipboard. To copy, ${select}.${https}`;
}

/** Apply {@link routeTypedClipboardWrites} to the workbench's clipboard service (after `initialize`). */
export async function routeTerminalClipboard(): Promise<void> {
  const clipboard = await getService(IClipboardService);
  if (isSafari || isWebkitWebView) {
    // The service's own untyped write, for its WebKit workaround (see above).
    const serviceWrite = clipboard.writeText.bind(clipboard);
    routeTypedClipboardWrites(clipboard, {
      write: async (text) => (await serviceWrite(text), true),
      refused: () => undefined,
    });
    return;
  }
  routeTypedClipboardWrites(clipboard, {
    write: writeSystemClipboard,
    refused: () => {
      void vscode.window.showWarningMessage(
        refusedCopyMessage(window.isSecureContext, isMacintosh),
      );
    },
  });
}
