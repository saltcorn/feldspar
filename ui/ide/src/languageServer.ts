/**
 * What the IDE knows about the language server *before* it has one (design
 * §12.1, phase 4): where its socket is, and what to say when there is not going
 * to be one.
 *
 * Split from `languageClient.ts` for the same reason `storeFiles.ts` is split
 * from `fileSystemProvider.ts`: these are decisions, not plumbing, and a decision
 * that can be tested without booting a workbench should be.
 */

/** The part of `window.location` the socket URL is derived from. */
export interface Origin {
  readonly protocol: string;
  readonly host: string;
}

/**
 * The socket URL for a store's language server.
 *
 * Same origin as the page — which is what the IDE's `connect-src 'self'` allows,
 * and what carries the session cookie the route authenticates with — and `wss:`
 * wherever the page itself is served over TLS, because a plain-`ws:` socket from
 * an `https:` page is blocked as mixed content.
 *
 * The path is `sc-server`'s `LSP_ROUTE`; `ide_language_server.rs` asserts the two
 * spellings agree, because nothing else would notice them diverging.
 */
export function languageServerUrl(origin: Origin, store: string): string {
  const scheme = origin.protocol === "https:" ? "wss:" : "ws:";
  return `${scheme}//${origin.host}/ide/lsp/${encodeURIComponent(store)}`;
}

/**
 * What to tell the admin when the socket closes before the client ever started.
 *
 * The server's refusals are sentences written to be read — "`assets` has no local
 * path, so it can be edited but not type-checked" — and they arrive in the close
 * frame, so the reason is shown exactly as it was sent. A socket that closed with
 * *no* reason is a different event (a proxy, a restart, a network); it gets a
 * sentence of its own rather than an empty notification.
 */
export function noSemanticsMessage(store: string, reason: string): string {
  const given = reason.trim();
  return given === ""
    ? `No TypeScript semantics for ${store}: the language server is not available.`
    : given;
}

/**
 * What to tell the admin when the socket closes, or `null` for nothing.
 *
 * A refusal upgrades the socket and then closes it (a browser cannot read the
 * body of a failed handshake), so by the time the frame arrives the socket has
 * opened and the language client has begun its `initialize` request. What makes
 * a close a refusal is therefore that the client had not *finished*
 * initializing — not that the socket never opened. A close after that is the
 * client's own to report, through its error handler.
 */
export function closeMessage(initialized: boolean, store: string, reason: string): string | null {
  return initialized ? null : noSemanticsMessage(store, reason);
}

/**
 * The LSP methods whose client features the IDE does not register: formatting,
 * in all three forms.
 *
 * Prettier is this workspace's formatter (`formatter.ts`), and it is the
 * project's own configuration that it follows. `typescript-language-server`
 * advertises formatting too, with tsserver's different rules, and two formatters
 * for one language is not a choice VS Code makes quietly: Format Document opens
 * a "Configure Default Formatter" dialog, and format-on-save does nothing but
 * post a notification. Not registering the features keeps Prettier the only
 * formatter, whether or not the store has a language server.
 */
export const UNREGISTERED_METHODS: ReadonlySet<string> = new Set([
  "textDocument/formatting",
  "textDocument/rangeFormatting",
  "textDocument/onTypeFormatting",
]);

/** Whether the language client should register `feature` (a client feature). */
export function registersFeature(feature: { registrationType?: { method: string } }): boolean {
  const method = feature.registrationType?.method;
  return method === undefined || !UNREGISTERED_METHODS.has(method);
}
