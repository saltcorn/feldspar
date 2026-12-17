// Settings → Email → Account emails: the wording of the mails sent about a
// user's account — the initial password, the invitation to set one, the
// password reset.
//
// One editor for one message at a time: pick the application (or every
// application), the message and the language, and the editor shows the text a
// recipient in that language gets now — the admin's own if there is one, or
// what it falls back to (the instance's, then the built-in text). Saving stores
// it for exactly that scope and language; "Reset to default" removes it again.
//
// The preview and the test message use what is **typed**, not what is stored,
// filled with example values: the admin's own address, the application's name,
// an example link and password. The test goes to the admin's own address only.

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Badge from "react-bootstrap/Badge";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Spinner from "react-bootstrap/Spinner";

import { api, errorMessage } from "../api";
import type {
  GetAccountEmailsResponse,
  ListApplicationsResponse,
  PreviewAccountEmailResponse,
} from "../client";
import { AlertBody } from "../layout";
import { T, useT } from "../i18n";
import type { PanelHeading } from "../panelHeading";
import {
  INSTANCE_SCOPE,
  draftBody,
  localeOptions,
  placeholderTokens,
  senderOf,
  textSource,
  type AccountEmailDraft,
  type TextSource,
} from "../accountEmails";

const EMPTY: AccountEmailDraft = { subject: "", text: "", html: "" };

/** The panel's heading, which Search in Settings finds it by. */
export const ACCOUNT_EMAILS_HEADING: PanelHeading = {
  title: (t) => t("Account emails"),
  subtitle: (t) =>
    t("The wording of the mails sent about a user's account, per language, for every application or for one."),
};

export function AccountEmails() {
  const { t } = useT();
  const [data, setData] = useState<GetAccountEmailsResponse | null>(null);
  const [apps, setApps] = useState<ListApplicationsResponse>([]);
  const [scope, setScope] = useState(INSTANCE_SCOPE);
  const [kind, setKind] = useState("invitation");
  const [locale, setLocale] = useState("en");
  const [draft, setDraft] = useState<AccountEmailDraft>(EMPTY);
  const [source, setSource] = useState<TextSource | null>(null);
  const [sourceLocale, setSourceLocale] = useState("");
  const [sender, setSender] = useState("");
  const [preview, setPreview] = useState<PreviewAccountEmailResponse | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // Bumped after a save or a reset, so the editor reloads what is in effect.
  const [generation, setGeneration] = useState(0);

  const reload = async () => {
    const fresh = await api.getAccountEmails();
    setData(fresh);
    return fresh;
  };

  useEffect(() => {
    void (async () => {
      try {
        const fresh = await reload();
        setLocale(fresh.default_locale);
        setApps(await api.listApplications().catch(() => []));
      } catch (e) {
        setError(errorMessage(e, t("Could not load the account emails.")));
      }
    })();
  }, []);

  useEffect(() => {
    if (!data) return;
    setSender(scope === INSTANCE_SCOPE ? "" : senderOf(data, scope));
  }, [data, scope]);

  useEffect(() => {
    if (!data) return;
    let live = true;
    setPreview(null);
    void (async () => {
      try {
        const effective = await api.getEffectiveAccountEmail({
          kind,
          locale,
          app: scope === INSTANCE_SCOPE ? undefined : scope,
        });
        if (!live) return;
        setDraft({
          subject: effective.subject,
          text: effective.text ?? "",
          html: effective.html ?? "",
        });
        setSource(textSource(scope, effective.stored, effective.source));
        setSourceLocale(effective.locale);
      } catch (e) {
        if (live) setError(errorMessage(e, t("Could not load the message.")));
      }
    })();
    return () => {
      live = false;
    };
  }, [data !== null, scope, kind, locale, generation]);

  if (!data) {
    return (
      <div className="card mb-4">
        <div className="card-body">
          {error ? (
            <Alert variant="danger">
              <AlertBody>{error}</AlertBody>
            </Alert>
          ) : (
            <Spinner animation="border" size="sm" />
          )}
        </div>
      </div>
    );
  }

  const kindInfo = data.kinds.find((k) => k.kind === kind);
  const body = () => draftBody(scope, kind, locale, draft);
  const run = async (act: () => Promise<string | null>) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      setNotice(await act());
    } catch (e) {
      setError(errorMessage(e, t("That did not work.")));
    } finally {
      setBusy(false);
    }
  };

  const save = () =>
    run(async () => {
      await api.saveAccountEmail(body());
      await reload();
      setGeneration((g) => g + 1);
      return t("Saved.");
    });
  const reset = () =>
    run(async () => {
      await api.resetAccountEmail({
        app: scope === INSTANCE_SCOPE ? null : scope,
        kind,
        locale,
      });
      await reload();
      setGeneration((g) => g + 1);
      return t("Reset to the default text.");
    });
  const showPreview = () =>
    run(async () => {
      setPreview(await api.previewAccountEmail(body()));
      return null;
    });
  const sendTest = () =>
    run(async () => {
      const sent = await api.sendTestAccountEmail(body());
      return t("Test message sent to {address}.", { address: sent.sent_to });
    });
  const saveSender = () =>
    run(async () => {
      await api.setAccountEmailSender({ app: scope, from: sender.trim() || null });
      await reload();
      return t("Sender saved.");
    });

  const set = (field: keyof AccountEmailDraft) => (value: string) =>
    setDraft((d) => ({ ...d, [field]: value }));

  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">{ACCOUNT_EMAILS_HEADING.title(t)}</h3>
          <p className="card-subtitle text-secondary mb-0">{ACCOUNT_EMAILS_HEADING.subtitle?.(t)}</p>
        </div>
      </div>
      <div className="card-body">
        {error && (
          <Alert variant="danger" dismissible onClose={() => setError(null)}>
            <AlertBody>{error}</AlertBody>
          </Alert>
        )}
        {notice && (
          <Alert variant="success" dismissible onClose={() => setNotice(null)}>
            <AlertBody>{notice}</AlertBody>
          </Alert>
        )}
        <div className="row g-3 mb-3">
          <Form.Group className="col-md-4" controlId="account-email-scope">
            <Form.Label>
              <T text="Application" />
            </Form.Label>
            <Form.Select value={scope} onChange={(e) => setScope(e.target.value)}>
              <option value={INSTANCE_SCOPE}>{t("Every application")}</option>
              {apps.map((app) => (
                <option key={app.id} value={app.id}>
                  {app.name}
                </option>
              ))}
            </Form.Select>
          </Form.Group>
          <Form.Group className="col-md-4" controlId="account-email-kind">
            <Form.Label>
              <T text="Message" />
            </Form.Label>
            <Form.Select value={kind} onChange={(e) => setKind(e.target.value)}>
              {data.kinds.map((k) => (
                <option key={k.kind} value={k.kind}>
                  {kindLabel(k.kind, t)}
                </option>
              ))}
            </Form.Select>
          </Form.Group>
          <Form.Group className="col-md-4" controlId="account-email-locale">
            <Form.Label>
              <T text="Language" />
            </Form.Label>
            <Form.Select value={locale} onChange={(e) => setLocale(e.target.value)}>
              {localeOptions(data).map((tag) => (
                <option key={tag} value={tag}>
                  {tag}
                </option>
              ))}
            </Form.Select>
          </Form.Group>
        </div>

        {source && (
          <p className="mb-3">
            <Badge bg={source.startsWith("own") ? "primary" : "secondary"} className="me-2">
              {source.startsWith("own") ? t("Customised") : t("Default")}
            </Badge>
            <SourceText source={source} locale={sourceLocale} />
          </p>
        )}

        <Form.Group className="mb-3" controlId="account-email-subject">
          <Form.Label>
            <T text="Subject" />
          </Form.Label>
          <Form.Control value={draft.subject} onChange={(e) => set("subject")(e.target.value)} />
        </Form.Group>
        <Form.Group className="mb-3" controlId="account-email-text">
          <Form.Label>
            <T text="Text body" />
          </Form.Label>
          <Form.Control
            as="textarea"
            rows={8}
            className="font-monospace"
            value={draft.text}
            onChange={(e) => set("text")(e.target.value)}
          />
        </Form.Group>
        <Form.Group className="mb-3" controlId="account-email-html">
          <Form.Label>
            <T text="HTML body (optional)" />
          </Form.Label>
          <Form.Control
            as="textarea"
            rows={6}
            className="font-monospace"
            value={draft.html}
            onChange={(e) => set("html")(e.target.value)}
          />
          {kindInfo && (
            <Form.Text muted>
              {t("Placeholders: {list}. The message must contain {required}.", {
                list: placeholderTokens(kindInfo.placeholders).join(", "),
                required: `{{${kindInfo.required}}}`,
              })}
            </Form.Text>
          )}
        </Form.Group>

        <div className="d-flex flex-wrap gap-2 mb-3">
          <Button variant="primary" disabled={busy} onClick={() => void save()}>
            <T text="Save" />
          </Button>
          <Button variant="outline-secondary" disabled={busy} onClick={() => void showPreview()}>
            <T text="Preview" />
          </Button>
          <Button variant="outline-secondary" disabled={busy} onClick={() => void sendTest()}>
            <T text="Send test mail to me" />
          </Button>
          <Button
            variant="outline-danger"
            disabled={busy || !source?.startsWith("own")}
            onClick={() => void reset()}
          >
            <T text="Reset to default" />
          </Button>
        </div>

        {preview && (
          <div className="border rounded p-3 mb-3">
            <div className="small text-secondary">
              {t("From")}: {preview.from}
              <br />
              {t("To")}: {preview.to}
            </div>
            <div className="fw-bold my-2">{preview.subject}</div>
            {preview.text && <pre className="mb-2 text-wrap">{preview.text}</pre>}
            {preview.html && (
              // Sandboxed with no permissions: the admin's own HTML, shown as
              // a mail client would show it, with no script and no navigation.
              <iframe
                title={t("HTML preview")}
                sandbox=""
                srcDoc={preview.html}
                className="w-100 border rounded"
                style={{ minHeight: "16rem" }}
              />
            )}
          </div>
        )}

        {scope !== INSTANCE_SCOPE && (
          <Form.Group controlId="account-email-sender">
            <Form.Label>
              <T text="Sender for this application" />
            </Form.Label>
            <div className="d-flex gap-2">
              <Form.Control
                value={sender}
                placeholder={t("the From address in the email settings above")}
                onChange={(e) => setSender(e.target.value)}
              />
              <Button variant="outline-primary" disabled={busy} onClick={() => void saveSender()}>
                <T text="Save sender" />
              </Button>
            </div>
            <Form.Text muted>
              <T text="A name and an address, e.g. Example Support <support@example.com>. Empty: the From address above." />
            </Form.Text>
          </Form.Group>
        )}
      </div>
    </div>
  );
}

/** The message names, as literal strings for the catalogue. */
function kindLabel(kind: string, t: (text: string) => string): string {
  switch (kind) {
    case "initial_password":
      return t("Initial password");
    case "invitation":
      return t("Invitation (set a password)");
    case "password_reset":
      return t("Password reset");
    default:
      return kind;
  }
}

function SourceText({ source, locale }: { source: TextSource; locale: string }) {
  const { t } = useT();
  switch (source) {
    case "own_instance":
      return <>{t("Your own text, for every application.")}</>;
    case "own_app":
      return <>{t("Your own text, for this application.")}</>;
    case "app":
      return <>{t("This application's own text in {locale} is used.", { locale })}</>;
    case "instance":
      return <>{t("The text for every application in {locale} is used.", { locale })}</>;
    case "builtin":
      return <>{t("The built-in text in {locale} is used.", { locale })}</>;
  }
}
