// Send test email, each step of the SMTP conversation shown as it happens.
//
// The button opens a socket rather than `POST /api/settings/email/test`
// (which answers only when the mail server has accepted the message or refused
// it, and not at all while a server that accepted the connection says
// nothing): the server sends the message on the socket's connection and pushes
// a `step` frame for each thing it does and each line the mail server says
// (`crates/sc-server/src/test_email_live.rs`), then `finished` or `failed`.
// A socket that cannot be opened at all (an older server, a proxy that drops
// upgrades) falls back to the `POST`: the message is still sent, without the
// steps.

/** The socket's path (the server's `TEST_EMAIL_LIVE_ROUTE`). */
export const TEST_EMAIL_LIVE_ROUTE = "/api/settings/email/test/live";

/** What a step line is, which is how the toast colours it. */
export type StepKind = "info" | "ok" | "error" | "client" | "server";

/** One line of the account of a send. */
export type TestEmailStep = { kind: StepKind; text: string };

/** The socket URL that sends a test message to `to` (empty: the admin's own
 * address), on this page's host. */
export function testEmailSocketUrl(location: { protocol: string; host: string }, to: string): string {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  const trimmed = to.trim();
  const query = trimmed === "" ? "" : `?to=${encodeURIComponent(trimmed)}`;
  return `${scheme}//${location.host}${TEST_EMAIL_LIVE_ROUTE}${query}`;
}

/** One frame from the socket, or `null` for one this page does not know. */
export type TestEmailFrame =
  | { type: "step"; step: TestEmailStep }
  | { type: "finished"; sent_to: string }
  | { type: "failed"; error: string };

const KINDS: ReadonlySet<string> = new Set(["info", "ok", "error", "client", "server"]);

export function readTestEmailFrame(text: string): TestEmailFrame | null {
  let frame: unknown;
  try {
    frame = JSON.parse(text);
  } catch {
    return null;
  }
  if (!frame || typeof frame !== "object") return null;
  const f = frame as Record<string, unknown>;
  if (f.type === "step") {
    const kind = typeof f.kind === "string" && KINDS.has(f.kind) ? (f.kind as StepKind) : "info";
    return { type: "step", step: { kind, text: String(f.text ?? "") } };
  }
  if (f.type === "finished") return { type: "finished", sent_to: String(f.sent_to ?? "") };
  if (f.type === "failed") return { type: "failed", error: String(f.error ?? "") };
  return null;
}

/** Whether a step reads as a failure: an error, or a mail server's reply in
 * the 4xx/5xx range ("535 authentication failed"). */
export function isFailureStep(step: TestEmailStep): boolean {
  if (step.kind === "error") return true;
  return step.kind === "server" && /^[45]\d\d[ -]/.test(step.text);
}

/** The prefix a conversation line is shown with: what this server said (`C:`)
 * and what the mail server said (`S:`), as an SMTP transcript is written. */
export function stepPrefix(kind: StepKind): string {
  return kind === "client" ? "C: " : kind === "server" ? "S: " : "";
}

/** A send that the server reported failing, or whose socket went before it
 * answered. */
export class TestEmailError extends Error {}

/** A socket, as much of one as [`sendTestEmailLive`] uses (so a test can
 * script it). */
export type SocketLike = {
  onopen: (() => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
  close: () => void;
};

/** Send over `open()`'s socket, telling `onStep` each step; resolves to the
 * address it went to. The `POST` (`fallback`) when the socket never opens.
 * `lost` is the message for a socket that goes after it opened but before the
 * answer — the send carries on, on the server, so nothing is sent again. */
export function sendTestEmailLive(
  open: () => SocketLike,
  fallback: () => Promise<string>,
  onStep: (step: TestEmailStep) => void,
  lost: string,
): Promise<string> {
  return new Promise((resolve, reject) => {
    let socket: SocketLike;
    try {
      socket = open();
    } catch {
      fallback().then(resolve, reject);
      return;
    }
    let opened = false;
    let settled = false;
    socket.onopen = () => {
      opened = true;
    };
    socket.onmessage = (event) => {
      opened = true;
      const frame = readTestEmailFrame(String(event.data));
      if (!frame || settled) return;
      if (frame.type === "step") onStep(frame.step);
      else {
        settled = true;
        if (frame.type === "finished") resolve(frame.sent_to);
        else reject(new TestEmailError(frame.error));
        socket.close();
      }
    };
    socket.onclose = () => {
      if (settled) return;
      settled = true;
      if (!opened) fallback().then(resolve, reject);
      else reject(new TestEmailError(lost));
    };
  });
}
