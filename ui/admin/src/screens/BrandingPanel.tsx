// Settings → System's Branding card: the name and icon the admin UI shows in
// its sidebar and on its sign-in page, in place of Saltcorn Feldspar's
// (`branding.tsx`). Each change is saved as it is made, and the answer is handed
// to `setBranding`, so the sidebar changes with it.

import { useEffect, useRef, useState, type FormEvent } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Spinner from "react-bootstrap/Spinner";

import { api } from "../api";
import {
  BrandIcon,
  ICON_ACCEPT,
  MAX_NAME_CHARS,
  iconFileProblem,
  readFileAsBase64,
  useBranding,
} from "../branding";
import { AlertBody } from "../layout";
import { T, useT } from "../i18n";

export function BrandingPanel() {
  const { t } = useT();
  const { branding, setBranding } = useBranding();
  const [name, setName] = useState(branding.name ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);

  useEffect(() => setName(branding.name ?? ""), [branding.name]);

  const run = async (act: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setSaved(false);
    try {
      await act();
      setSaved(true);
    } catch (e) {
      setError(e instanceof Error ? e.message : t("Could not save the branding."));
    } finally {
      setBusy(false);
    }
  };

  const saveName = (e: FormEvent) => {
    e.preventDefault();
    void run(async () => setBranding(await api.setBrandName({ name: name.trim() || null })));
  };

  const upload = (file: File | undefined) => {
    if (!file) return;
    const problem = iconFileProblem(file);
    if (problem) {
      setError(t(problem.message, problem.args));
      return;
    }
    void run(async () => {
      setBranding(await api.setBrandIcon({ base64: await readFileAsBase64(file) }));
    });
    if (fileInput.current) fileInput.current.value = "";
  };

  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">
            <T text="Branding" />
          </h3>
          <p className="card-subtitle text-secondary mb-0">
            <T text="The name and icon at the top of the sidebar and on the sign-in page. Leave them unset for Saltcorn Feldspar's." />
          </p>
        </div>
      </div>
      <div className="card-body">
        {error && (
          <Alert variant="danger" onClose={() => setError(null)} dismissible>
            <AlertBody>{error}</AlertBody>
          </Alert>
        )}
        <Form onSubmit={saveName} className="mb-4">
          <Form.Label htmlFor="brand-name">
            <T text="Name" />
          </Form.Label>
          <div className="d-flex gap-2">
            <Form.Control
              id="brand-name"
              value={name}
              maxLength={MAX_NAME_CHARS}
              placeholder="Saltcorn Feldspar"
              onChange={(e) => setName(e.target.value)}
            />
            <Button
              type="submit"
              variant="primary"
              disabled={busy || name.trim() === (branding.name ?? "")}
            >
              <T text="Save" />
            </Button>
          </div>
        </Form>
        <Form.Label htmlFor="brand-icon">
          <T text="Icon" />
        </Form.Label>
        <div className="d-flex align-items-center gap-3">
          <span className="avatar avatar-md bg-transparent">
            <BrandIcon branding={branding} className="brand-icon-preview" />
          </span>
          <Form.Control
            id="brand-icon"
            ref={fileInput}
            type="file"
            accept={ICON_ACCEPT}
            disabled={busy}
            onChange={(e) => upload((e.target as HTMLInputElement).files?.[0])}
          />
          {branding.icon_url && (
            <Button
              variant="outline-secondary"
              disabled={busy}
              onClick={() => void run(async () => setBranding(await api.deleteBrandIcon()))}
            >
              <T text="Remove" />
            </Button>
          )}
          {busy && <Spinner size="sm" />}
        </div>
        <Form.Text>
          <T text="A PNG, JPEG, GIF, WebP or SVG image of at most 256 KiB; a square one fits best." />
        </Form.Text>
        {saved && !busy && !error && (
          <div className="text-success mt-2">
            <T text="Saved." />
          </div>
        )}
      </div>
    </div>
  );
}
