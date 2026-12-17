// The Email tab's one act: send a message and see whether it arrives.
//
// This is the answer to a question the form cannot answer. Every other setting
// on this screen either takes effect at the next restart or is checked when it
// is saved; "is this password right, does this relay accept mail from this
// address" is a question only the network answers, and an admin who has to wait
// for a trigger to fire to hear the answer has no way to tell a wrong password
// from a wrong template.
//
// Two things about it are deliberate and would be wrong the other way:
//
// - **It sends through what is stored, not what is typed**, so the note under
//   the button says to save first. A button that tested the boxes would report
//   success on a configuration that is not the one this installation sends with.
// - **The failure is shown verbatim.** "connection refused", "authentication
//   failed" and "relay access denied" are three different problems with three
//   different fixes, and a friendlier summary would throw away the only thing
//   that makes this button worth pressing.

import { useEffect, useRef, useState, type FormEvent } from "react";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Spinner from "react-bootstrap/Spinner";

import { api, errorMessage } from "../api";
import { T, useT } from "../i18n";
import type { PanelHeading } from "../panelHeading";
import {
  isFailureStep,
  sendTestEmailLive,
  stepPrefix,
  TestEmailError,
  testEmailSocketUrl,
  type SocketLike,
  type TestEmailStep,
} from "../testEmailLive";

/** What the test-email form sends: an address, or nothing at all.
 *
 * An empty box is **omitted** rather than sent as `""`, because the server's
 * default is the signed-in admin's own address and "send it to me" is what an
 * empty box means. Sending `""` would ask the server to parse the empty string
 * as a recipient. */
export function testEmailBody(to: string): { to?: string } {
  const trimmed = to.trim();
  return trimmed === "" ? {} : { to: trimmed };
}

/** This panel's heading (`panelHeading.ts`). Its subtitle has a <strong> in it, so it stays in the panel. */
export const TEST_EMAIL_HEADING: PanelHeading = {
  title: (t) => t("Send test email"),
};

/** Where a send has got: running, or over with the address or the error. */
type Outcome = { state: "running" } | { state: "sent"; to: string } | { state: "failed"; error: string };

export function TestEmail() {
  const { t } = useT();
  const [to, setTo] = useState("");
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [steps, setSteps] = useState<TestEmailStep[]>([]);
  const busy = outcome?.state === "running";

  const send = async (e: FormEvent) => {
    e.preventDefault();
    setSteps([]);
    setOutcome({ state: "running" });
    const onStep = (step: TestEmailStep) => setSteps((s) => [...s, step]);
    try {
      const sentTo = await sendTestEmailLive(
        () => new WebSocket(testEmailSocketUrl(window.location, to)) as unknown as SocketLike,
        async () => {
          // No socket: the message still goes, without the steps.
          onStep({
            kind: "info",
            text: t("Live progress is not available here; waiting for the server's answer…"),
          });
          return (await api.sendTestEmail(testEmailBody(to))).sent_to;
        },
        onStep,
        t("The connection to the server was lost before it answered. The message may still be sent."),
      );
      setOutcome({ state: "sent", to: sentTo });
    } catch (err) {
      const error =
        err instanceof TestEmailError && err.message
          ? err.message
          : errorMessage(err, t("Could not send the test message."));
      // The socket's failure is already its last step; a fallback's is not.
      setSteps((s) =>
        s.length > 0 && s[s.length - 1].kind === "error" ? s : [...s, { kind: "error", text: error }],
      );
      setOutcome({ state: "failed", error });
    }
  };

  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">{TEST_EMAIL_HEADING.title(t)}</h3>
          <p className="card-subtitle text-secondary mb-0">
            <T text="Sends one message through the settings as they are" /> <strong><T text="stored" /></strong><T text=". Save your changes above first, or this tests the previous configuration." />
          </p>
        </div>
      </div>
      <div className="card-body">
        <form onSubmit={(e) => void send(e)}>
          <Form.Group className="mb-3" controlId="test-email-to">
            <Form.Label><T text="Send to" /></Form.Label>
            <Form.Control
              type="text"
              value={to}
              placeholder={t("your own address")}
              onChange={(e) => setTo(e.target.value)}
            />
            <Form.Text muted><T text="Leave empty to send it to your own account's address." /></Form.Text>
          </Form.Group>
          <Button type="submit" variant="outline-primary" disabled={busy}>
            {busy ? t("Sending…") : t("Send test email")}
          </Button>
        </form>
      </div>
      {outcome && (
        <TestEmailToast outcome={outcome} steps={steps} onClose={() => setOutcome(null)} />
      )}
    </div>
  );
}

/** The toast: the steps as they arrive, failures in red, then the outcome.
 * It stays until closed — the transcript is what says what to fix. Closing it
 * while the send runs hides it; the send goes on. */
function TestEmailToast({
  outcome,
  steps,
  onClose,
}: {
  outcome: Outcome;
  steps: TestEmailStep[];
  onClose: () => void;
}) {
  const { t } = useT();
  const log = useRef<HTMLDivElement>(null);
  // Follow the newest step, as a terminal does.
  useEffect(() => {
    const el = log.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [steps.length]);
  const tone = outcome.state === "running" ? "primary" : outcome.state === "sent" ? "success" : "danger";
  return (
    <div className="toast-container position-fixed top-0 end-0 p-3">
      <div
        className={`toast show app-outcome-toast test-email-toast border-${tone}`}
        role={outcome.state === "failed" ? "alert" : "status"}
        aria-live={outcome.state === "failed" ? "assertive" : "polite"}
        data-testid="test-email-progress"
      >
        <div className="toast-header">
          {outcome.state === "running" && (
            <Spinner animation="border" size="sm" className="me-2 text-primary" />
          )}
          <strong className={`me-auto text-${tone}`}>
            {outcome.state === "running"
              ? t("Sending test email…")
              : outcome.state === "sent"
                ? t("Test email sent")
                : t("Test email failed")}
          </strong>
          <button type="button" className="btn-close" aria-label={t("Close")} onClick={onClose} />
        </div>
        <div className="toast-body">
          <div ref={log} className="app-outcome-log test-email-log small">
            {steps.length === 0 && <div className="text-secondary">{t("Starting…")}</div>}
            {steps.map((step, i) => (
              <div
                key={i}
                className={
                  isFailureStep(step)
                    ? "text-danger fw-semibold"
                    : step.kind === "ok"
                      ? "text-success"
                      : step.kind === "client" || step.kind === "server"
                        ? "font-monospace text-secondary"
                        : undefined
                }
              >
                {stepPrefix(step.kind)}
                {step.text}
              </div>
            ))}
          </div>
          {outcome.state === "sent" && (
            <div className="mt-2 text-success">
              {t(
                "Sent to {address}. The mail server accepted it — whether it is delivered is now between that server and the recipient’s.",
                { address: outcome.to },
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
