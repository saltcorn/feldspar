/**
 * TypeScript semantics: the language client half (design §12.1, phase 4).
 *
 * Errors, completions and go-to-definition come from a real
 * `typescript-language-server` running **on the server**, in the store's own
 * directory, against the `node_modules` and the `tsconfig.json` that are already
 * there. This module is the browser end of that: one WebSocket to
 * `/ide/lsp/<store>`, wrapped in a language client that registers itself with the
 * workbench through the ordinary `vscode` API.
 *
 * ## Why not `monaco-languageclient`
 *
 * That package is the obvious dependency and it is the wrong one *here*. Its job
 * is a thin subclass of `vscode-languageclient`'s `BaseLanguageClient` that takes
 * a ready-made transport — but it also pins the whole `@codingame/monaco-vscode-*`
 * family, at `^35` in its unreleased line and `^25` in its released one, against
 * the `36` this workbench is built on. npm would install a second copy, and two
 * copies of `@codingame/monaco-vscode-api` are two service registries: the client
 * would register its providers with a workbench nobody is looking at. §12.1
 * rejected `@typefox/monaco-editor-react` for exactly this reason, and the same
 * reasoning applies one layer down.
 *
 * So the transport-carrying subclass is written here — it is the twenty lines
 * below — and `vscode-languageclient` itself, the actual implementation of the
 * protocol, is used directly. Nothing is reimplemented: what is skipped is a shim
 * whose only other content is a version conflict.
 */

import * as vscode from "vscode";
import {
  BaseLanguageClient,
  CloseAction,
  ErrorAction,
  type CloseHandlerResult,
  type ErrorHandlerResult,
  type LanguageClientOptions,
  type MessageTransports,
} from "vscode-languageclient";
import {
  toSocket,
  WebSocketMessageReader,
  WebSocketMessageWriter,
} from "vscode-ws-jsonrpc";

import {
  closeMessage,
  languageServerUrl,
  registersFeature,
} from "./languageServer";
import { storeFolderUri } from "./workspace";

/**
 * The languages a React project is written in. `json` is deliberately absent:
 * VS Code's own JSON language service is already in the workbench, and a second
 * provider would only duplicate its diagnostics.
 */
const LANGUAGES = [
  "typescript",
  "typescriptreact",
  "javascript",
  "javascriptreact",
];

/**
 * A language client whose connection is already open.
 *
 * `BaseLanguageClient` has exactly one abstract member — where its messages go —
 * and everything else about it (the capabilities, the document synchronisation,
 * the provider registration, the diagnostics) is the real client's own code.
 */
class SocketLanguageClient extends BaseLanguageClient {
  /**
   * Whether the `initialize` handshake has completed. Until it has, a failure
   * is the server refusing (or the socket going), and `registerLanguageClient`
   * tells the admin that once, in the server's own words.
   */
  initialized = false;

  constructor(
    id: string,
    name: string,
    options: LanguageClientOptions,
    private readonly transports: MessageTransports,
  ) {
    super(id, name, options);
  }

  /**
   * Register every client feature but formatting, which is prettier's
   * (`registersFeature`). `BaseLanguageClient` registers its built-in features
   * through this from its own constructor, so it must not read this class's
   * fields: they are not assigned yet.
   */
  override registerFeature(
    feature: Parameters<BaseLanguageClient["registerFeature"]>[0],
  ): void {
    if (
      registersFeature(feature as { registrationType?: { method: string } })
    ) {
      super.registerFeature(feature);
    }
  }

  protected createMessageTransports(): Promise<MessageTransports> {
    return Promise.resolve(this.transports);
  }

  /**
   * Log the client's own errors, but before initialization never as a
   * notification. A refused socket would otherwise surface as three of them —
   * "connection to server is erroring", "Server initialization failed", "couldn't
   * create connection" — each forced past `revealOutputChannelOn`, and none
   * saying what the server said. They stay in the output channel.
   */
  override error(
    message: string,
    data?: unknown,
    showNotification: boolean | "force" = true,
  ): void {
    super.error(message, data, this.initialized ? showNotification : false);
  }
}

/**
 * Start the language client for `store`, and return what stops it.
 *
 * Nothing is awaited: the workbench must come up whether or not the store can be
 * type-checked, and a store that cannot is *told*, not stalled. The three ways
 * this ends are all end states — the socket refused, the socket lost, the client
 * failed — and none of them retries, because the failure that matters (a store
 * with no local path, a project with no dependencies) does not get better by
 * being asked again. Reconnecting is a page reload.
 */
export function registerLanguageClient(store: string): vscode.Disposable {
  const socket = new WebSocket(languageServerUrl(window.location, store));
  // `{ log: true }`: the client writes levelled records, and a plain output
  // channel would drop the levels on the floor. Created here rather than in
  // `clientOptions` so that stopping the client takes its channel with it — a
  // restart (a branch switch) would otherwise leave one behind per switch.
  const output = vscode.window.createOutputChannel("TypeScript (Saltcorn)", {
    log: true,
  });
  let client: SocketLanguageClient | null = null;
  // One notification per socket, whichever of the close frame and the failed
  // start arrives first.
  let told = false;
  const tell = (message: string): void => {
    if (told) return;
    told = true;
    void vscode.window.showWarningMessage(message);
  };

  socket.addEventListener("open", () => {
    const connection = toSocket(socket);
    client = new SocketLanguageClient(
      "saltcorn-typescript",
      "TypeScript (Saltcorn)",
      clientOptions(store, output),
      {
        reader: new WebSocketMessageReader(connection),
        writer: new WebSocketMessageWriter(connection),
      },
    );
    const started = client;
    client.start().then(
      () => {
        started.initialized = true;
      },
      (err: unknown) => {
        // A socket that is closing has a reason on its way in the close frame,
        // and that reason is the better sentence: the close handler tells it.
        if (socket.readyState !== WebSocket.OPEN) return;
        tell(
          `No TypeScript semantics: the language server would not start (${describe(err)}).`,
        );
      },
    );
  });

  // The server's refusals arrive here, in the close frame's reason: a store with
  // no local path, a project whose dependencies have never been installed, no
  // language server installed, a machine already running its maximum. Each is a
  // sentence written for an admin to read, so it is shown as it was sent — once,
  // and not as an error, because nothing is broken: this store simply has
  // editing, formatting and grammars without semantics (§12.1).
  //
  // A refusal upgrades the socket first (a browser cannot read a failed
  // handshake), so `open` has fired and the client has begun `initialize` by the
  // time the frame arrives: "before initialization", not "before open", is what
  // makes a close a refusal.
  socket.addEventListener("close", (event) => {
    const message = closeMessage(
      client?.initialized ?? false,
      store,
      event.reason,
    );
    if (message !== null) tell(message);
    void client?.stop().catch(() => undefined);
    client = null;
  });

  const disposable = new vscode.Disposable(() => {
    void client?.stop();
    socket.close();
    output.dispose();
  });
  current = disposable;
  return disposable;
}

/**
 * The client this page is running, so that something which invalidates the
 * server's whole view of the project can replace it.
 *
 * One page edits one store (§12.1, decision 3), so one client is the whole of
 * the state there is to keep.
 */
let current: vscode.Disposable | null = null;

/**
 * Stop the language client and start a fresh one.
 *
 * What this is for is a **branch switch**: the working copy's every file may
 * have changed at once, and the server holds an in-memory project built from the
 * old ones. Restarting is one process (§12.1) and is cheaper — in reasoning as
 * much as in milliseconds — than working out which of its beliefs survived.
 * Nothing else needs it: an ordinary save is synchronised by the protocol, and a
 * pull's changes are on the disk the server is reading from.
 */
export function restartLanguageClient(store: string): void {
  current?.dispose();
  current = null;
  registerLanguageClient(store);
}

/** What the client tells the server about the workspace it is opening. */
function clientOptions(
  store: string,
  output: vscode.LogOutputChannel,
): LanguageClientOptions {
  return {
    // Scheme-qualified: the store's files are `file:` URIs served by the
    // filesystem provider (§12.1), and nothing else in the workbench — VS Code's
    // own in-memory settings files, an untitled buffer — is the store's to
    // type-check.
    documentSelector: LANGUAGES.map((language) => ({
      scheme: "file",
      language,
    })),
    // The root the server is told about. It matches the folder the workbench
    // opened, which is the whole of the URI contract: the bridge on the server
    // translates between this and the store's real directory, and neither end
    // ever sees the other's paths.
    workspaceFolder: { uri: storeFolderUri(store), name: store, index: 0 },
    outputChannel: output,
    // A dead socket cannot be revived by restarting the client on top of it, and
    // a client that keeps trying turns one honest failure into a stream of
    // notifications. The `close` handler above has already said what happened.
    errorHandler: {
      error: (): ErrorHandlerResult => ({ action: ErrorAction.Shutdown }),
      closed: (): CloseHandlerResult => ({ action: CloseAction.DoNotRestart }),
    },
    // Without this the client shows the failed `initialize` request's own
    // message ("Pending response rejected since connection got disposed") as an
    // error notification of its own; the close handler has the real reason.
    initializationFailedHandler: () => false,
    initializationOptions: {
      hostInfo: "saltcorn",
    },
  };
}

/** A thrown value as a sentence. */
function describe(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
