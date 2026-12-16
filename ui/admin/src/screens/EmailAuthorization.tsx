// Settings → Email → Authorize sending: the consent the two OAuth 2.0 sending
// methods (`smtp_auth_method` `oauth2` and `microsoft_graph`) send with.
//
// An OAuth method has no password to type: the provider grants a token when an
// administrator consents in their browser, and the server keeps it and renews
// it. This card starts that consent. The server builds the flow from the
// **stored** settings (`authorizeEmail`), so the card says to save first, as
// the test message does; the browser goes to the provider and comes back here,
// with `?oauth_error=…` when it failed.

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";

import { api } from "../api";
import { AlertBody } from "../layout";
import { T, useT } from "../i18n";
import { callbackUrl, oauthErrorFrom } from "../oauthProviders";
import type { PanelHeading } from "../panelHeading";

/** This panel's heading (`panelHeading.ts`). Its subtitle has a <strong> in it, so it stays in the panel. */
export const EMAIL_AUTHORIZATION_HEADING: PanelHeading = {
  title: (t) => t("Authorize sending"),
};

/** The sending methods that authorize with OAuth 2.0. */
export const OAUTH_EMAIL_METHODS = ["oauth2", "microsoft_graph"];

/** Where every provider sends the browser back: the server's one OAuth
 * callback (`sc_server::oauth::CALLBACK_ROUTE`), on the admin UI's host. */
export const OAUTH_CALLBACK_PATH = "/_feldspar/oauth/callback";

/** Whether `method` (a `smtp_auth_method`) is authorized by consent. */
export function isOAuthEmailMethod(method: string | undefined): boolean {
  return OAUTH_EMAIL_METHODS.includes(method ?? "");
}

/** The path the provider's answer comes back to: this page, on this host. */
export function authorizeReturnTo(pathname: string, hash: string): string {
  return `${pathname || "/"}${hash}`;
}

type Status = { method: string; authorized: boolean; authorized_at?: string | null };

export function EmailAuthorization({ method }: { method: string }) {
  const { t } = useT();
  const [status, setStatus] = useState<Status | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(() =>
    typeof window === "undefined" ? null : oauthErrorFrom(window.location.search),
  );

  useEffect(() => {
    // The failure is shown once: a reload should not show it again.
    if (typeof window !== "undefined" && oauthErrorFrom(window.location.search)) {
      window.history.replaceState(null, "", window.location.pathname + window.location.hash);
    }
    void api
      .getEmailStatus()
      .then(setStatus)
      .catch(() => setStatus(null));
  }, [method]);

  const authorize = async () => {
    setBusy(true);
    setError(null);
    try {
      const { url } = await api.authorizeEmail({
        return_to: authorizeReturnTo(window.location.pathname, window.location.hash),
      });
      window.location.assign(url);
    } catch (e) {
      setError(e instanceof Error ? e.message : t("Could not start authorizing."));
      setBusy(false);
    }
  };

  const origin = typeof window === "undefined" ? "" : window.location.origin;
  const saved = status?.method === method;

  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">{EMAIL_AUTHORIZATION_HEADING.title(t)}</h3>
          <p className="card-subtitle text-secondary mb-0">
            <T text="Sign in at the provider as the mailbox that sends, and consent. Uses the settings as they are" /> <strong><T text="stored" /></strong><T text=": save your changes above first." />
          </p>
        </div>
      </div>
      <div className="card-body">
        {error && (
          <Alert variant="danger" dismissible onClose={() => setError(null)}>
            <AlertBody>{error}</AlertBody>
          </Alert>
        )}
        <p>
          <T text="Register this address as the application's redirect URI with the provider:" />{" "}
          <code>{callbackUrl(origin, OAUTH_CALLBACK_PATH)}</code>
        </p>
        {saved && status?.authorized ? (
          <p className="text-success" data-testid="email-authorized">
            {status.authorized_at
              ? t("Authorized on {date}.", { date: new Date(status.authorized_at).toLocaleString() })
              : t("Authorized.")}
          </p>
        ) : (
          <p className="text-secondary" data-testid="email-not-authorized">
            {saved
              ? t("Not authorized yet: no mail is sent until an administrator authorizes.")
              : t("Save the settings above, then authorize.")}
          </p>
        )}
        <Button variant="outline-primary" disabled={busy || !saved} onClick={() => void authorize()}>
          {busy ? t("Opening…") : saved && status?.authorized ? t("Authorize again") : t("Authorize")}
        </Button>
      </div>
    </div>
  );
}
