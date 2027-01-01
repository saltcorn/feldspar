// Settings → System's PDF seal card (TODO-pdf PD4.3): the certificate
// documents are sealed with (`pdf.render({ seal: true })`), the ones it
// replaced, and the two ways to replace it — a new self-signed key, or a key
// and certificate from a certificate authority as PKCS#12.
//
// A self-signed certificate is made at first use. Readers show its seal as
// made by someone they do not know until they are told to trust it, which is
// what the certificate download is for; one from an authority they trust is
// shown as known. A replaced key seals no more, but files it sealed go on
// verifying, so it stays listed.

import { useEffect, useRef, useState, type FormEvent } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Spinner from "react-bootstrap/Spinner";

import { api } from "../api";
import { readFileAsBase64 } from "../branding";
import { AlertBody } from "../layout";
import { T, useT } from "../i18n";
import {
  fingerprint,
  liveKey,
  pkcs12Problem,
  retiredKeys,
  validity,
  type SealKey,
} from "../pdfSeal";

function day(at: string): string {
  return new Date(at).toLocaleDateString();
}

function download(key: SealKey) {
  const blob = new Blob([key.pem], { type: "application/x-pem-file" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `${key.certificate.name.replace(/[^\w.-]+/g, "-")}.pem`;
  a.click();
  URL.revokeObjectURL(url);
}

export function PdfSealPanel() {
  const { t } = useT();
  const [keys, setKeys] = useState<SealKey[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [file, setFile] = useState<File | null>(null);
  const [password, setPassword] = useState("");
  const fileInput = useRef<HTMLInputElement>(null);

  const load = async () => {
    try {
      setKeys((await api.listPdfSealKeys()).keys);
    } catch (e) {
      setError(e instanceof Error ? e.message : t("Could not read the sealing keys."));
    }
  };
  useEffect(() => {
    void load();
  }, []);

  const run = async (act: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await act();
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : t("Could not change the sealing key."));
    } finally {
      setBusy(false);
    }
  };

  const upload = (e: FormEvent) => {
    e.preventDefault();
    if (!file) return;
    const problem = pkcs12Problem(file);
    if (problem) {
      setError(
        problem === "empty"
          ? t("The file is empty.")
          : t("This file is too large for a PKCS#12 key and certificate (at most 64 KiB)."),
      );
      return;
    }
    void run(async () => {
      await api.uploadPdfSealKey({ base64: await readFileAsBase64(file), password });
      setFile(null);
      setPassword("");
      if (fileInput.current) fileInput.current.value = "";
    });
  };

  const live = keys ? liveKey(keys) : undefined;
  const retired = keys ? retiredKeys(keys) : [];
  const state = live ? validity(live, new Date()) : null;

  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">
            <T text="PDF seal" />
          </h3>
          <p className="card-subtitle text-secondary mb-0">
            <T text="The certificate documents made with seal: true are signed with, so a reader can tell whether a file has changed since." />
          </p>
        </div>
      </div>
      <div className="card-body">
        {error && (
          <Alert variant="danger" onClose={() => setError(null)} dismissible>
            <AlertBody>{error}</AlertBody>
          </Alert>
        )}
        {!keys && !error && <Spinner size="sm" />}
        {keys && !live && (
          <p className="text-secondary">
            <T text="No key yet: one with a self-signed certificate is made when the first document is sealed." />
          </p>
        )}
        {live && (
          <dl className="row mb-3">
            <dt className="col-4">
              <T text="Signed as" />
            </dt>
            <dd className="col-8">{live.certificate.name}</dd>
            <dt className="col-4">
              <T text="Issued by" />
            </dt>
            <dd className="col-8">
              {live.certificate.self_signed ? (
                <span className="badge bg-yellow-lt">
                  <T text="Itself: readers show it as unknown until told to trust it" />
                </span>
              ) : (
                live.certificate.issuer
              )}
            </dd>
            <dt className="col-4">
              <T text="Valid" />
            </dt>
            <dd className="col-8">
              {day(live.certificate.not_before)} – {day(live.certificate.not_after)}
              {state === "expiring" && (
                <span className="badge bg-orange-lt ms-2">
                  <T text="Lapses soon" />
                </span>
              )}
              {state === "expired" && (
                <span className="badge bg-red-lt ms-2">
                  <T text="Lapsed: seals made now will not verify" />
                </span>
              )}
            </dd>
            <dt className="col-4">
              <T text="Key" />
            </dt>
            <dd className="col-8">{live.certificate.algorithm}</dd>
            <dt className="col-4">
              <T text="Fingerprint (SHA-256)" />
            </dt>
            <dd className="col-8">
              <code className="small text-break">{fingerprint(live.certificate.sha256)}</code>
            </dd>
          </dl>
        )}
        <div className="d-flex gap-2 mb-4">
          {live && (
            <Button variant="outline-secondary" onClick={() => download(live)}>
              <T text="Download certificate" />
            </Button>
          )}
          <Button
            variant="outline-secondary"
            disabled={busy}
            onClick={() => {
              if (window.confirm(t("Make a new key with a self-signed certificate? Documents sealed from now on are signed with it; ones already sealed go on verifying."))) {
                void run(() => api.makePdfSealKey());
              }
            }}
          >
            <T text="Make a new key" />
          </Button>
        </div>
        <Form onSubmit={upload}>
          <Form.Label htmlFor="seal-pkcs12">
            <T text="Use a certificate from a certificate authority" />
          </Form.Label>
          <div className="d-flex gap-2">
            <Form.Control
              id="seal-pkcs12"
              ref={fileInput}
              type="file"
              accept=".p12,.pfx,application/x-pkcs12"
              disabled={busy}
              onChange={(e) => setFile((e.target as HTMLInputElement).files?.[0] ?? null)}
            />
            <Form.Control
              type="password"
              autoComplete="off"
              placeholder={t("Its password")}
              aria-label={t("Its password")}
              value={password}
              disabled={busy}
              onChange={(e) => setPassword(e.target.value)}
            />
            <Button type="submit" variant="primary" disabled={busy || !file}>
              <T text="Upload" />
            </Button>
            {busy && <Spinner size="sm" />}
          </div>
          <Form.Text>
            <T text="A PKCS#12 file (.p12 or .pfx) holding the key and its certificate. Documents sealed from then on are signed with it." />
          </Form.Text>
        </Form>
        {retired.length > 0 && (
          <>
            <h4 className="mt-4">
              <T text="Replaced" />
            </h4>
            <p className="text-secondary small">
              <T text="These seal no more. Files they sealed hold their certificate and go on verifying." />
            </p>
            <ul className="list-unstyled small">
              {retired.map((k) => (
                <li key={k.id}>
                  {k.certificate.name} · {day(k.created_at)} – {day(k.retired_at ?? k.created_at)} ·{" "}
                  <code>{fingerprint(k.certificate.sha256).slice(0, 23)}…</code>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </div>
  );
}
