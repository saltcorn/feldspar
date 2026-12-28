// The Settings screen's Backup tab: take a backup, restore one, or have the
// server take them on a schedule, to a directory, an SFTP server or an S3
// bucket (the Automated backups card, at the end).
//
// Two buttons and one dialog, twice. The dialog is the same component both times
// (`IncludeDialog`) because the two questions are the same question asked of two
// sources: "of everything here, what should this cover?" — where *here* is this
// installation when backing up, and an uploaded file when restoring. The server
// describes both in one shape, so this screen never asks which it is looking at.
//
// The arithmetic of the selection — that rows cannot be included without their
// table, what "everything" means, what the summary line says — is in `backup.ts`,
// where it is tested without a browser. What is left here is the flow: the
// buttons, the busy states, and what the admin is told afterwards.

import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";
import Spinner from "react-bootstrap/Spinner";
import Table from "react-bootstrap/Table";

import { api, createBackup, errorMessage, uploadBackup, type UploadedBackup } from "../api";
import {
  NO_CONTENTS,
  choices,
  dataChoices,
  hasAnalytics,
  isEmpty,
  summarise,
  withAnalytics,
  withTableData,
  withTables,
  type BackupContents,
  type BackupSelection,
} from "../backup";
import {
  DEFAULT_SFTP_PORT,
  DESTINATION_KINDS,
  FREQUENCIES,
  MAX_RETENTION_DAYS,
  destinationKindLabel,
  editScheduleForm,
  failureEmailNote,
  failureEmailOptions,
  frequencyLabel,
  includeAllNote,
  isStoredSecret,
  newScheduleForm,
  scheduleBody,
  scheduleFormErrors,
  scheduleStatus,
  type BackupSchedule,
  type DestinationKind,
  type Frequency,
  type IncludeAll,
  type ScheduleField,
  type ScheduleForm,
} from "../backupSchedules";
import { SECRET_SENTINEL } from "../dbConnection";
import { IconDownload, IconPencil, IconPlus, IconTrash, IconUpload } from "../icons";
import { AlertBody } from "../layout";
import { MultiSelect } from "../multiSelect";
import type { RestoreBackupResponse } from "../client";
import { T, useT } from "../i18n";
import type { PanelHeading } from "../panelHeading";

/** What the restore flow is doing: nothing, waiting for the password of a
 * protected file, holding an uploaded file's contents, or showing what a
 * finished restore did. */
type Restore =
  | { stage: "idle" }
  | { stage: "password"; id: string; password: string; error: string | null }
  | { stage: "choosing"; uploaded: UploadedBackup; selection: BackupSelection }
  | { stage: "done"; report: RestoreBackupResponse };

/** The optional password a backup is protected with, typed twice. */
type BackupPassword = { password: string; repeat: string };

const NO_PASSWORD: BackupPassword = { password: "", repeat: "" };

const BACKUP_HEADING: PanelHeading = { title: (t) => t("Backup") };
const RESTORE_HEADING: PanelHeading = { title: (t) => t("Restore") };
const AUTOMATED_BACKUPS_HEADING: PanelHeading = {
  title: (t) => t("Automated backups"),
  subtitle: (t) =>
    t(
      "Scheduled backups to a directory on the server, an SFTP server or an S3-compatible bucket, with a set retention period.",
    ),
};

/** Every panel on the Backup tab (`panelHeading.ts`), which the panels render
 * and Search in Settings finds. */
export const BACKUP_TAB_HEADINGS: PanelHeading[] = [BACKUP_HEADING, RESTORE_HEADING, AUTOMATED_BACKUPS_HEADING];

export function BackupTab() {
  const { t } = useT();
  const [contents, setContents] = useState<BackupContents>(NO_CONTENTS);
  const [selection, setSelection] = useState<BackupSelection | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [taken, setTaken] = useState(false);
  const [restore, setRestore] = useState<Restore>({ stage: "idle" });
  const [password, setPassword] = useState<BackupPassword>(NO_PASSWORD);
  const fileInput = useRef<HTMLInputElement>(null);

  /** What this server has, and the selection the admin last backed up with. */
  const load = useCallback(async () => {
    try {
      const options = await api.getBackupOptions();
      setContents(options.available);
      setSelection(options.include);
    } catch (e) {
      setError(errorMessage(e, "Could not read what there is to back up."));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const takeBackup = async (include: BackupSelection) => {
    setBusy("Building the backup…");
    setError(null);
    setTaken(false);
    try {
      await createBackup(include, password.password);
      setChoosing(false);
      // Not kept for the next backup: each one is protected only if asked.
      setPassword(NO_PASSWORD);
      setTaken(true);
      // The server remembers the selection as part of taking the backup, so the
      // options are read back: the next dialog opens on what was just used.
      await load();
    } catch (e) {
      setError(errorMessage(e, "Could not build the backup."));
    } finally {
      setBusy(null);
    }
  };

  const readFile = async (file: File | undefined) => {
    if (!file) return;
    setBusy("Reading the backup…");
    setError(null);
    setRestore({ stage: "idle" });
    try {
      const uploaded = await uploadBackup(file);
      if (uploaded.locked)
        setRestore({ stage: "password", id: uploaded.id, password: "", error: null });
      else setRestore({ stage: "choosing", uploaded, selection: uploaded.include });
    } catch (e) {
      setError(errorMessage(e, "That file could not be read as a backup."));
    } finally {
      setBusy(null);
    }
  };

  /** Give the server the password of the protected file it holds; on the
   * right one, go on to what to restore. A wrong one is said in the modal,
   * which stays open to try again. */
  const unlock = async (id: string, typed: string) => {
    setBusy("Reading the backup…");
    try {
      const uploaded = (await api.unlockBackup({ id, password: typed })) as UploadedBackup;
      setRestore({ stage: "choosing", uploaded, selection: uploaded.include });
    } catch (e) {
      setRestore({
        stage: "password",
        id,
        password: "",
        error: errorMessage(e, "That password does not open the backup."),
      });
    } finally {
      setBusy(null);
    }
  };

  const runRestore = async (uploaded: UploadedBackup, include: BackupSelection) => {
    setBusy("Restoring…");
    setError(null);
    try {
      const report = await api.restoreBackup({ id: uploaded.id, include });
      setRestore({ stage: "done", report });
      // A restore can add tables, stores and applications: what there is to back
      // up has changed.
      await load();
    } catch (e) {
      setError(errorMessage(e, "The restore failed."));
      setRestore({ stage: "idle" });
    } finally {
      setBusy(null);
    }
  };

  return (
    <>
      {error && (
        <Alert variant="danger" dismissible onClose={() => setError(null)}>
          <AlertBody>{error}</AlertBody>
        </Alert>
      )}
      {taken && (
        <Alert variant="success" dismissible onClose={() => setTaken(false)}>
          <AlertBody>
            <T text="The backup has been downloaded." />
          </AlertBody>
        </Alert>
      )}

      {/* Backup and Restore side by side, the automated backups beneath them:
          the two things done now, then the one that happens on its own. */}
      <div className="row row-cards mb-4">
        <div className="col-md-6">
          <div className="card h-100">
            <div className="card-header">
              <div>
                <h3 className="card-title">{BACKUP_HEADING.title(t)}</h3>
              </div>
            </div>
            <div className="card-body">
              {selection === null ? (
                <Spinner animation="border" role="status" size="sm" />
              ) : (
                <>                  
                  <div className="btn-list">
                    <Button onClick={() => setChoosing(true)} disabled={busy !== null}>
                      <IconDownload /> <T text="Backup now" />
                    </Button>
                  </div>
                  {/* Said where the choice is made, not in a footnote: a backup carries
                      password hashes, a file store's credentials and the TLS private
                      key, so the file is exactly as sensitive as the database. */}
                  <p className="form-hint mt-3 mb-0 text-secondary">
                    <T text="Backups include password hashes, file-store credentials and the SSL private key. Store them as securely as a database dump." />
                  </p>
                </>
              )}
            </div>
          </div>
        </div>
        <div className="col-md-6">
          <div className="card h-100">
            <div className="card-header">
              <div>
                <h3 className="card-title">{RESTORE_HEADING.title(t)}</h3>
              </div>
            </div>
            <div className="card-body">
              <div className="btn-list">
                <Button
                  variant="outline-primary"
                  disabled={busy !== null}
                  onClick={() => fileInput.current?.click()}
                >
                  <IconUpload /> <T text="Restore" />
                </Button>
              </div>
              <input
                ref={fileInput}
                type="file"
                accept=".zip,application/zip"
                className="d-none"
                onChange={(e) => {
                  void readFile(e.target.files?.[0]);
                  // Cleared so choosing the same file twice fires a change both times.
                  e.target.value = "";
                }}
              />
              <p className="form-hint mt-3 mb-0 text-secondary">
                <T text="Restore a Feldspar or Saltcorn v1.x backup file to this instance." />
              </p>
              {restore.stage === "done" && (
                <div className="mt-3">
                  <RestoreReport report={restore.report} />
                </div>
              )}
            </div>
          </div>
        </div>
      </div>

      {busy !== null && (
        <div className="mb-4 text-secondary" role="status">
          <Spinner animation="border" size="sm" className="me-2" />
          {busy}
        </div>
      )}

      <AutomatedBackups contents={contents} cardSelection={selection} />

      {selection !== null && (
        <IncludeDialog
          show={choosing}
          title={t("What should the backup include?")}
          confirm="Backup now"
          busy={busy}
          contents={contents}
          selection={selection}
          onChange={setSelection}
          password={password}
          onPasswordChange={setPassword}
          onCancel={() => setChoosing(false)}
          onConfirm={() => void takeBackup(selection)}
        />
      )}

      {restore.stage === "password" && (
        <PasswordDialog
          busy={busy}
          password={restore.password}
          error={restore.error}
          onChange={(typed) => setRestore({ ...restore, password: typed })}
          onCancel={() => setRestore({ stage: "idle" })}
          onConfirm={() => void unlock(restore.id, restore.password)}
        />
      )}

      {restore.stage === "choosing" && (
        <IncludeDialog
          show
          title={t("What should be restored?")}
          subtitle={restoreSubtitle(restore.uploaded)}
          confirm="Restore"
          busy={busy}
          contents={restore.uploaded.available}
          selection={restore.selection}
          onChange={(selection) => setRestore({ ...restore, selection })}
          onCancel={() => setRestore({ stage: "idle" })}
          onConfirm={() => void runRestore(restore.uploaded, restore.selection)}
        />
      )}
    </>
  );
}

/** What the restore dialog says above the tick boxes: when the backup was taken
 * and what wrote it.
 *
 * The source is worth a line of its own because one answer to it is "Saltcorn
 * 1.7.0, imported" — a file this server translated, which carries tables, rows,
 * files, users and actions and leaves v1's views and pages behind. An admin
 * should see that before they press Restore, not afterwards in the report. */
function restoreSubtitle(uploaded: UploadedBackup): string | undefined {
  const parts: string[] = [];
  if (uploaded.created_at)
    parts.push(`Backup taken ${new Date(uploaded.created_at).toLocaleString()}.`);
  if (uploaded.source) parts.push(`From ${uploaded.source}.`);
  return parts.length > 0 ? parts.join(" ") : undefined;
}

/** Asks for the password of an uploaded backup that is protected by one,
 * before the restore dialog can say what is in it. */
function PasswordDialog({
  busy,
  password,
  error,
  onChange,
  onCancel,
  onConfirm,
}: {
  busy: string | null;
  password: string;
  error: string | null;
  onChange: (password: string) => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const { t } = useT();
  return (
    <Modal show onHide={onCancel}>
      <Form
        onSubmit={(e) => {
          e.preventDefault();
          if (password !== "") onConfirm();
        }}
      >
        <Modal.Header closeButton>
          <Modal.Title className="h4">
            <T text="This backup is protected by a password" />
          </Modal.Title>
        </Modal.Header>
        <Modal.Body>
          {error && (
            <Alert variant="danger">
              <AlertBody>{error}</AlertBody>
            </Alert>
          )}
          <Form.Group controlId="restore-password">
            <Form.Label><T text="Backup password" /></Form.Label>
            <Form.Control
              type="password"
              autoComplete="off"
              autoFocus
              value={password}
              onChange={(e) => onChange(e.target.value)}
            />
            <Form.Text muted>
              <T text="Enter the password the backup was protected with to see what it contains." />
            </Form.Text>
          </Form.Group>
        </Modal.Body>
        <Modal.Footer>
          <Button variant="secondary" type="button" onClick={onCancel}>
            <T text="Cancel" />
          </Button>
          <Button type="submit" disabled={busy !== null || password === ""}>
            {busy !== null ? t("Working…") : t("Continue")}
          </Button>
        </Modal.Footer>
      </Form>
    </Modal>
  );
}

/** The optional password boxes, typed twice, of a backup and of an automated
 * backup. `stored` is for a schedule whose password is kept on the server: the
 * box holds the mask, is cleared on focus so typing replaces it, and gets the
 * mask back on blur if nothing was typed — so tabbing through keeps it, and
 * only `onRemove` (the Remove link) takes it away. */
function PasswordFields({
  idPrefix,
  value,
  onChange,
  stored = false,
  onRemove,
}: {
  idPrefix: string;
  value: BackupPassword;
  onChange: (value: BackupPassword) => void;
  stored?: boolean;
  onRemove?: () => void;
}) {
  const { t } = useT();
  const mismatch = backupPasswordMismatch(value);
  return (
    <>
      <h4 className="mb-1"><T text="Password protection" /></h4>
      <p className="text-secondary small mb-3">
        <T text="Optional. AES-256 encryption that 7-Zip and standard zip tools can open. A lost password cannot be recovered." />
      </p>
      <div className="row">
        <Form.Group className="col-sm-6 mb-3" controlId={`${idPrefix}-password`}>
          <Form.Label><T text="Password" /></Form.Label>
          <Form.Control
            type="password"
            autoComplete="new-password"
            value={value.password}
            placeholder={t("No password")}
            onChange={(e) => onChange({ ...value, password: e.target.value })}
            onFocus={() => stored && isStoredSecret(value.password) && onChange(NO_PASSWORD)}
            onBlur={() =>
              stored &&
              value.password === "" &&
              onChange({ password: SECRET_SENTINEL, repeat: "" })
            }
          />
          {stored && (
            <Form.Text muted>
              <T text="Stored. Type to replace it." />{" "}
              {onRemove && (
                <Button variant="link" size="sm" className="p-0 align-baseline" onClick={onRemove}>
                  <T text="Remove password" />
                </Button>
              )}
            </Form.Text>
          )}
        </Form.Group>
        {value.password !== "" && !isStoredSecret(value.password) && (
          <Form.Group className="col-sm-6 mb-3" controlId={`${idPrefix}-password-repeat`}>
            <Form.Label><T text="Repeat password" /></Form.Label>
            <Form.Control
              type="password"
              autoComplete="new-password"
              value={value.repeat}
              isInvalid={mismatch && value.repeat !== ""}
              onChange={(e) => onChange({ ...value, repeat: e.target.value })}
            />
            <Form.Control.Feedback type="invalid">
              <T text="The passwords do not match." />
            </Form.Control.Feedback>
          </Form.Group>
        )}
      </div>
    </>
  );
}

/** Whether a typed password still needs its repeat to match. A stored one
 * (the mask) and none at all need nothing. */
function backupPasswordMismatch(value: BackupPassword): boolean {
  return value.password !== "" && !isStoredSecret(value.password) && value.password !== value.repeat;
}

/** The backup and restore dialog: a title, the tick boxes and pickers, and a
 * button — and, for a backup, the optional password. */
function IncludeDialog({
  show,
  title,
  subtitle,
  confirm,
  busy,
  contents,
  selection,
  onChange,
  password,
  onPasswordChange,
  onCancel,
  onConfirm,
}: {
  show: boolean;
  title: string;
  subtitle?: string;
  confirm: string;
  busy: string | null;
  contents: BackupContents;
  selection: BackupSelection;
  onChange: (selection: BackupSelection) => void;
  password?: BackupPassword;
  onPasswordChange?: (password: BackupPassword) => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const nothing = isEmpty(selection);
  const mismatch = password !== undefined && backupPasswordMismatch(password);
  return (
    <Modal show={show} onHide={onCancel} size="lg" scrollable>
      <Modal.Header closeButton>
        <Modal.Title className="h4">{title}</Modal.Title>
      </Modal.Header>
      <Modal.Body>
        {subtitle && <p className="text-secondary">{subtitle}</p>}

        <IncludeFields
          idPrefix="backup"
          contents={contents}
          selection={selection}
          onChange={onChange}
        />

        {password !== undefined && onPasswordChange && (
          <div className="mt-4">
            <PasswordFields idPrefix="backup" value={password} onChange={onPasswordChange} />
          </div>
        )}
      </Modal.Body>
      <Modal.Footer>
        <Button variant="secondary" type="button" onClick={onCancel}>
          <T text="Cancel" />
        </Button>
        <Button
          type="button"
          disabled={busy !== null || nothing || mismatch}
          onClick={onConfirm}
        >
          {busy !== null ? "Working…" : confirm}
        </Button>
      </Modal.Footer>
    </Modal>
  );
}

/** The tick boxes and pickers, over whatever is on offer.
 *
 * Every row is conditional on the offering holding something of that kind, which
 * is what lets one set of fields serve three places: a backup, a restore (where
 * a file with no applications in it simply has no applications row to untick),
 * and an automated backup's dialog. `idPrefix` keeps the controls' ids apart
 * between them. */
function IncludeFields({
  idPrefix,
  contents,
  selection,
  onChange,
  includeAll,
  onIncludeAllChange,
}: {
  idPrefix: string;
  contents: BackupContents;
  selection: BackupSelection;
  onChange: (selection: BackupSelection) => void;
  /** An automated backup's "all" choices: given, each kind gets an "All …"
   * box, and its pickers are hidden while that box is ticked. Shown even when
   * there is nothing of the kind yet, since what it covers may come later. */
  includeAll?: IncludeAll;
  onIncludeAllChange?: (includeAll: IncludeAll) => void;
}) {
  const { t } = useT();
  const allBox = (kind: keyof IncludeAll, label: string, help: string) =>
    includeAll &&
    onIncludeAllChange && (
      <Form.Check
        type="checkbox"
        id={`${idPrefix}-all-${kind}`}
        className="mb-3"
        checked={includeAll[kind]}
        onChange={(e) => onIncludeAllChange({ ...includeAll, [kind]: e.target.checked })}
        label={
          <>
            <span className="fw-semibold">{label}</span>
            <div className="text-muted small">{help}</div>
          </>
        }
      />
    );
  return (
    <>
      {allBox(
        "tables",
        t("All tables, definitions and data"),
        t("Every table there is when the backup runs, including tables created later."),
      )}
      {!includeAll?.tables && contents.tables.length > 0 && (
        <>
          <Form.Group className="mb-3" controlId={`${idPrefix}-tables`}>
            <Form.Label><T text="Table definitions" /></Form.Label>
            <MultiSelect
              id={`${idPrefix}-tables`}
              options={choices(contents.tables, "row")}
              selected={selection.tables}
              onChange={(tables) => onChange(withTables(selection, tables))}
              placeholder={t("No tables")}
            />
            <Form.Text muted>
              <T text="A table's columns, its access rules and its ownership formula." />
            </Form.Text>
          </Form.Group>

          <Form.Group className="mb-3" controlId={`${idPrefix}-table-data`}>
            <Form.Label><T text="Table data" /></Form.Label>
            <MultiSelect
              id={`${idPrefix}-table-data`}
              options={dataChoices(contents, selection)}
              selected={selection.table_data}
              onChange={(data) => onChange(withTableData(selection, data))}
              placeholder={t("No rows")}
              emptyText="Choose a table above first."
            />
            {/* The rule, where it applies: the picker above is the list this one
                offers, so unticking a table takes its rows with it. */}
            <Form.Text muted>
              <T text="The rows themselves. Only a table whose definition is included can have its rows included." />
            </Form.Text>
          </Form.Group>
        </>
      )}

      {allBox(
        "applications",
        t("All applications"),
        t("Every application there is when the backup runs, including applications created later."),
      )}
      {!includeAll?.applications && contents.applications.length > 0 && (
        <Form.Group className="mb-3" controlId={`${idPrefix}-applications`}>
          <Form.Label><T text="Applications" /></Form.Label>
          <MultiSelect
            id={`${idPrefix}-applications`}
            options={choices(contents.applications, "")}
            selected={selection.applications}
            onChange={(applications) => onChange({ ...selection, applications })}
            placeholder={t("No applications")}
          />
          <Form.Text muted>
            <T text="An application's definition." />
          </Form.Text>
        </Form.Group>
      )}

      {allBox(
        "file_stores",
        t("All files"),
        t("Every file store there is when the backup runs, including file stores created later."),
      )}
      {!includeAll?.file_stores && contents.file_stores.length > 0 && (
        <Form.Group className="mb-3" controlId={`${idPrefix}-file-stores`}>
          <Form.Label><T text="Files" /></Form.Label>
          <MultiSelect
            id={`${idPrefix}-file-stores`}
            options={choices(contents.file_stores, "file")}
            selected={selection.file_stores}
            onChange={(file_stores) => onChange({ ...selection, file_stores })}
            placeholder={t("No file stores")}
          />
          <Form.Text muted>
            <T text="Each store's definition, every file in it, and each file's access rules." />
          </Form.Text>
        </Form.Group>
      )}

      <div className="mb-2">
        {contents.users > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-users`}
            className="mb-2"
            checked={selection.users}
            onChange={(e) => onChange({ ...selection, users: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Users and roles" /></span>
                <div className="text-muted small">
                  {/* One message with a plural form, not a ternary over two
                    English words: which forms a language needs is CLDR's
                    answer and not this file's. */}
                  {t(
                    "{count} accounts, with their password hashes and the roles they hold.",
                    { count: contents.users },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.modules > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-modules`}
            className="mb-2"
            checked={selection.modules}
            onChange={(e) => onChange({ ...selection, modules: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Modules" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} modules with settings and permissions. Restoring reinstalls them from their sources, so it needs npm or pip.",
                    { count: contents.modules },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.db_connections > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-db-connections`}
            className="mb-2"
            checked={selection.db_connections}
            onChange={(e) => onChange({ ...selection, db_connections: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Database connections" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} connections to other databases, with their passwords. Their tables stay in those databases and are not copied into the backup.",
                    { count: contents.db_connections },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.streams > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-streams`}
            className="mb-2"
            checked={selection.streams}
            onChange={(e) => onChange({ ...selection, streams: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Streams" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} streams, with their connection settings and secrets. What they have delivered is not included.",
                    { count: contents.streams },
                  )}
                </div>
              </>
            }
          />
        )}
        {hasAnalytics(contents) && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-analytics`}
            className="mb-2"
            checked={selection.analytics}
            onChange={(e) => onChange(withAnalytics(selection, e.target.checked))}
            label={
              <>
                <span className="fw-semibold"><T text="Analytics" /></span>
                <div className="text-muted small">
                  {t("Datasets: {datasets}. Models: {models}. Workspaces: {workspaces}.", {
                    datasets: contents.datasets,
                    models: contents.models,
                    workspaces: contents.workspaces,
                  })}
                </div>
              </>
            }
          />
        )}
        {contents.fits > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-fits`}
            className="mb-2"
            checked={selection.fits}
            disabled={!selection.analytics}
            onChange={(e) => onChange({ ...selection, fits: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Model fits" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} fitted models with output frames and posterior draws. Can be large; without them, models must be refitted.",
                    { count: contents.fits },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.llm_providers > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-llm-providers`}
            className="mb-2"
            checked={selection.llm_providers}
            onChange={(e) => onChange({ ...selection, llm_providers: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="LLM providers and MCP servers" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} LLM providers and MCP servers, with their models, API keys and headers. An agent is only restored if the provider it uses is.",
                    { count: contents.llm_providers },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.agents > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-agents`}
            className="mb-2"
            checked={selection.agents}
            onChange={(e) => onChange({ ...selection, agents: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Agents" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} agents, with their prompts and enabled traits. Their runs are not included.",
                    { count: contents.agents },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.code_libraries > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-code-libraries`}
            className="mb-2"
            checked={selection.code_libraries}
            onChange={(e) => onChange({ ...selection, code_libraries: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Code libraries" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} code libraries. One that belongs to an application needs that application restored too.",
                    { count: contents.code_libraries },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.triggers > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-triggers`}
            className="mb-2"
            checked={selection.triggers}
            onChange={(e) => onChange({ ...selection, triggers: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Triggers" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} triggers. A trigger that fires on a table whose definition is not included is left out with it.",
                    { count: contents.triggers },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.views > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-views`}
            className="mb-2"
            checked={selection.views}
            disabled={selection.applications.length === 0}
            onChange={(e) => onChange({ ...selection, views: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Views" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} Saltcorn UI views, in the applications chosen above. Restored, they replace the views the application has.",
                    { count: contents.views },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.pages > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-pages`}
            className="mb-2"
            checked={selection.pages}
            disabled={selection.applications.length === 0}
            onChange={(e) => onChange({ ...selection, pages: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Pages" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} Saltcorn UI pages, in the applications chosen above. Restored, they replace the pages the application has.",
                    { count: contents.pages },
                  )}
                </div>
              </>
            }
          />
        )}
        {contents.ssl && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-ssl`}
            className="mb-2"
            checked={selection.ssl}
            onChange={(e) => onChange({ ...selection, ssl: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="SSL settings" /></span>
                <div className="text-muted small">
                  <T text="The certificate source and, in" /> <code>custom</code> <T text="mode, the certificate and its private key." />
                </div>
              </>
            }
          />
        )}
        {contents.settings && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-settings`}
            className="mb-2"
            checked={selection.settings}
            onChange={(e) => onChange({ ...selection, settings: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Other settings" /></span>
                <div className="text-muted small">
                  <T text="Email, localisation and development settings, including the SMTP password." />
                </div>
              </>
            }
          />
        )}
        {(contents.access_records ?? 0) > 0 && (
          <Form.Check
            type="checkbox"
            id={`${idPrefix}-access-records`}
            className="mb-2"
            checked={selection.access_records ?? false}
            onChange={(e) => onChange({ ...selection, access_records: e.target.checked })}
            label={
              <>
                <span className="fw-semibold"><T text="Access records" /></span>
                <div className="text-muted small">
                  {t(
                    "{count} records of who read which row. Personal data: left out unless ticked.",
                    { count: contents.access_records ?? 0 },
                  )}
                </div>
              </>
            }
          />
        )}
      </div>
    </>
  );
}

/** What a finished restore did and did not do.
 *
 * Both lists, always: a restore that skipped an account already on the server has
 * not failed, and reporting only the successes would hide the one thing the admin
 * needs to know. */
function RestoreReport({ report }: { report: RestoreBackupResponse }) {
  return (
    <>
      <Alert variant={report.warnings.length > 0 ? "warning" : "success"}>
        <AlertBody>
          <strong>
            {report.restored.length === 0
              ? "Nothing was restored."
              : `Restored ${report.restored.length} ${report.restored.length === 1 ? "thing" : "things"
              }.`}
          </strong>
          {report.warnings.length > 0 && (
            <>
              <div className="mt-2">Skipped:</div>
              <ul className="mb-0">
                {report.warnings.map((warning, i) => (
                  <li key={i}>{warning}</li>
                ))}
              </ul>
            </>
          )}
        </AlertBody>
      </Alert>
      {report.restored.length > 0 && (
        <details>
          <summary className="text-secondary"><T text="What was restored" /></summary>
          <ul className="mt-2 text-secondary">
            {report.restored.map((line, i) => (
              <li key={i}>{line}</li>
            ))}
          </ul>
        </details>
      )}
    </>
  );
}

/** The Automated backups card: the recurring backups, one line each, with an
 * Add button and an Edit/Delete pair per line, edited in a modal.
 *
 * Each schedule has its own selection, edited with the same fields as the
 * backup dialog (`IncludeFields`). What there is to choose from is the Backup
 * card's `contents`, and a new schedule starts from the card's current
 * selection (`cardSelection`) — the choice the admin has already made once. */
function AutomatedBackups({
  contents,
  cardSelection,
}: {
  contents: BackupContents;
  cardSelection: BackupSelection | null;
}) {
  const { t } = useT();
  const [schedules, setSchedules] = useState<BackupSchedule[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<ScheduleForm | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [submitted, setSubmitted] = useState(false);
  const [saving, setSaving] = useState(false);
  // Whether the installation sends mail, and the administrators a failure
  // can be emailed to. Null until read, or if it could not be: the dropdown
  // is then not shown, and a stored choice is sent back as it was.
  const [recipients, setRecipients] = useState<{
    email_configured: boolean;
    admins: string[];
  } | null>(null);

  const load = useCallback(async () => {
    try {
      setSchedules(await api.listBackupSchedules());
    } catch (e) {
      setError(errorMessage(e, "Could not read the automated backups."));
    }
  }, []);

  // Read again when what there is to back up changes (a restore, a backup just
  // taken): each schedule's selection comes back resolved against it.
  useEffect(() => {
    void load();
  }, [load, contents]);

  const open = (form: ScheduleForm) => {
    setEditing(form);
    setFormError(null);
    setSubmitted(false);
    // Read each time the dialog opens: an administrator added, or email set
    // up, since the screen was loaded is offered.
    api.getBackupFailureRecipients().then(setRecipients, () => setRecipients(null));
  };

  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!editing) return;
    setSubmitted(true);
    if (Object.keys(scheduleFormErrors(editing)).length > 0) return;
    setSaving(true);
    setFormError(null);
    try {
      const body = scheduleBody(editing);
      if (editing.id) await api.updateBackupSchedule(editing.id, body);
      else await api.createBackupSchedule(body);
      setEditing(null);
      await load();
    } catch (err) {
      // Shown in the dialog, not behind it: the server's refusals — a
      // directory it cannot write, a password the SFTP server refused, a
      // bucket another schedule already uses — are about what was just typed.
      setFormError(errorMessage(err, "Could not save the automated backup."));
    } finally {
      setSaving(false);
    }
  };

  const remove = async (schedule: BackupSchedule) => {
    if (
      !window.confirm(
        t("Stop the automated backup to {destination}? The backups already there are kept.", {
          destination: schedule.location,
        }),
      )
    )
      return;
    setError(null);
    try {
      await api.deleteBackupSchedule(schedule.id);
      await load();
    } catch (e) {
      setError(errorMessage(e, "Could not delete the automated backup."));
    }
  };

  const errors = editing && submitted ? scheduleFormErrors(editing, t) : {};

  return (
    <div className="card">
      <div className="card-header">
        <div>
          <h3 className="card-title">{AUTOMATED_BACKUPS_HEADING.title(t)}</h3>
          <p className="card-subtitle text-secondary mb-0">{AUTOMATED_BACKUPS_HEADING.subtitle?.(t)}</p>
        </div>
        <div className="card-actions">
          <Button
            disabled={cardSelection === null}
            onClick={() => cardSelection && open(newScheduleForm(cardSelection))}
          >
            <IconPlus /> <T text="Add" />
          </Button>
        </div>
      </div>
      {error && (
        <div className="card-body pb-0">
          <Alert variant="danger" dismissible onClose={() => setError(null)}>
            <AlertBody>{error}</AlertBody>
          </Alert>
        </div>
      )}
      {schedules === null ? (
        <div className="card-body">
          <Spinner animation="border" role="status" size="sm" />
        </div>
      ) : schedules.length === 0 ? (
        <div className="card-body">
          <p className="text-secondary mb-0">
            <T text="No automated backups. Add one to have this server back itself up every day or every week." />
          </p>
        </div>
      ) : (
        <Table responsive className="card-table table-vcenter mb-0">
          <thead>
            <tr>
              <th><T text="Destination" /></th>
              <th><T text="Frequency" /></th>
              <th><T text="Retention" /></th>
              <th><T text="Status" /></th>
              <th />
            </tr>
          </thead>
          <tbody>
            {schedules.map((schedule) => {
              const status = scheduleStatus(schedule);
              return (
                <tr key={schedule.id}>
                  <td>
                    <div>
                      <span className="badge bg-secondary-lt me-2">
                        {destinationKindLabel(schedule.destination.kind, t)}
                      </span>
                      <span className="font-monospace">{schedule.location}</span>
                    </div>
                    {schedule.destination.host_key && (
                      <div className="small text-secondary">
                        {t("Host key {fingerprint}", {
                          fingerprint: schedule.destination.host_key,
                        })}
                      </div>
                    )}
                    <div className="small text-secondary">
                      {t("Includes: {summary}", {
                        summary: summarise(schedule.include, contents),
                      })}
                      {includeAllNote(schedule.include_all) && (
                        <span className="ms-1">{includeAllNote(schedule.include_all)}</span>
                      )}
                      {schedule.password && (
                        <span className="ms-2">· <T text="Password protected" /></span>
                      )}
                      {failureEmailNote(schedule.failure_email, t) && (
                        <span className="ms-2">· {failureEmailNote(schedule.failure_email, t)}</span>
                      )}
                    </div>
                  </td>
                  <td>{frequencyLabel(schedule.frequency, t)}</td>
                  <td>
                    {schedule.never_delete
                      ? t("Never deleted")
                      : t("{count} days", { count: schedule.retention_days })}
                  </td>
                  <td className={status.failed ? "text-danger small" : "text-secondary small"}>
                    {status.text}
                  </td>
                  <td className="text-end">
                    <div className="btn-list flex-nowrap justify-content-end">
                      <Button
                        size="sm"
                        variant="outline-secondary"
                        aria-label={t("Edit")}
                        onClick={() => open(editScheduleForm(schedule))}
                      >
                        <IconPencil className="icon-2" /> <T text="Edit" />
                      </Button>
                      <Button
                        size="sm"
                        variant="outline-danger"
                        aria-label={t("Delete")}
                        onClick={() => void remove(schedule)}
                      >
                        <IconTrash className="icon-2" /> <T text="Delete" />
                      </Button>
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </Table>
      )}

      <Modal show={editing !== null} onHide={() => setEditing(null)} size="lg" scrollable>
        {editing && (
          <Form onSubmit={(e) => void save(e)} noValidate>
            <Modal.Header closeButton>
              <Modal.Title className="h4">
                {editing.id ? t("Edit automated backup") : t("Add automated backup")}
              </Modal.Title>
            </Modal.Header>
            <Modal.Body>
              {formError && (
                <Alert variant="danger">
                  <AlertBody>{formError}</AlertBody>
                </Alert>
              )}
              <DestinationFields
                form={editing}
                errors={errors}
                onChange={(change) => setEditing({ ...editing, ...change })}
              />
              <Form.Group className="mb-3" controlId="schedule-frequency">
                <Form.Label><T text="Frequency" /></Form.Label>
                <Form.Select
                  value={editing.frequency}
                  onChange={(e) =>
                    setEditing({ ...editing, frequency: e.target.value as Frequency })
                  }
                >
                  {FREQUENCIES.map((f) => (
                    <option key={f} value={f}>
                      {frequencyLabel(f, t)}
                    </option>
                  ))}
                </Form.Select>
              </Form.Group>
              <Form.Group className="mb-4" controlId="schedule-retention">
                <Form.Label><T text="Retention (days)" /></Form.Label>
                <Form.Control
                  type="number"
                  min={1}
                  max={MAX_RETENTION_DAYS}
                  step={1}
                  value={editing.retention}
                  disabled={editing.neverDelete}
                  isInvalid={errors.retention !== undefined}
                  onChange={(e) => setEditing({ ...editing, retention: e.target.value })}
                />
                <Form.Control.Feedback type="invalid">
                  {errors.retention}
                </Form.Control.Feedback>
                <Form.Text muted>
                  <T text="Backups at the destination older than this are deleted after each new backup." />
                </Form.Text>
                <Form.Check
                  className="mt-2"
                  id="schedule-never-delete"
                  label={t("Never delete backups at the destination")}
                  checked={editing.neverDelete}
                  onChange={(e) => setEditing({ ...editing, neverDelete: e.target.checked })}
                />
                <Form.Text muted>
                  <T text="Feldspar then only writes there, so its credentials can be write-only and a compromised server cannot delete the copies. Set retention in the bucket's lifecycle rules or object lock instead." />
                </Form.Text>
              </Form.Group>
              {recipients?.email_configured && (
                <Form.Group className="mb-4" controlId="schedule-failure-email">
                  <Form.Label><T text="Email on failure" /></Form.Label>
                  <Form.Select
                    value={editing.failureEmail}
                    onChange={(e) => setEditing({ ...editing, failureEmail: e.target.value })}
                  >
                    {failureEmailOptions(recipients.admins, editing.failureEmail, t).map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </Form.Select>
                  <Form.Text muted>
                    <T text="Sent on the first failure, not on each hourly retry, until a backup succeeds again." />
                  </Form.Text>
                </Form.Group>
              )}

              <h4 className="mb-1"><T text="What each backup includes" /></h4>
              <p className="text-secondary small mb-3">
                <T text="An All box includes everything of that kind, now and later. Without it, untick what to leave out." />
              </p>
              {errors.include && (
                <Alert variant="danger">
                  <AlertBody>{errors.include}</AlertBody>
                </Alert>
              )}
              <IncludeFields
                idPrefix="schedule-include"
                contents={contents}
                selection={editing.include}
                onChange={(include) => setEditing({ ...editing, include })}
                includeAll={editing.includeAll}
                onIncludeAllChange={(includeAll) => setEditing({ ...editing, includeAll })}
              />

              <div className="mt-4">
                <PasswordFields
                  idPrefix="schedule"
                  stored={editing.backupPasswordStored}
                  onRemove={() =>
                    setEditing({
                      ...editing,
                      backupPasswordStored: false,
                      backupPassword: "",
                      backupPasswordRepeat: "",
                    })
                  }
                  value={{
                    password: editing.backupPassword,
                    repeat: editing.backupPasswordRepeat,
                  }}
                  onChange={(value) =>
                    setEditing({
                      ...editing,
                      backupPassword: value.password,
                      backupPasswordRepeat: value.repeat,
                    })
                  }
                />
                {errors.backupPassword && (
                  <div className="text-danger small">{errors.backupPassword}</div>
                )}
              </div>
            </Modal.Body>
            <Modal.Footer>
              <Button variant="secondary" type="button" onClick={() => setEditing(null)}>
                <T text="Cancel" />
              </Button>
              <Button type="submit" disabled={saving}>
                {saving ? t("Saving…") : t("Save")}
              </Button>
            </Modal.Footer>
          </Form>
        )}
      </Modal>
    </div>
  );
}

/** The top of the schedule dialog: where the backups go — local files, an
 * SFTP server or an S3-compatible bucket — and that kind's own fields. */
function DestinationFields({
  form,
  errors,
  onChange,
}: {
  form: ScheduleForm;
  errors: Partial<Record<ScheduleField, string>>;
  onChange: (change: Partial<ScheduleForm>) => void;
}) {
  const { t } = useT();
  /** A text box for one of the form's fields, with its error. */
  const field = (
    name: ScheduleField & keyof ScheduleForm,
    label: string,
    options: {
      placeholder?: string;
      help?: string;
      required?: boolean;
      monospace?: boolean;
      type?: string;
    } = {},
  ) => (
    <Form.Group className="mb-3" controlId={`schedule-${name}`}>
      <Form.Label>
        {label}
        {options.required && <span className="text-danger"> *</span>}
      </Form.Label>
      <Form.Control
        className={options.monospace ? "font-monospace" : undefined}
        type={options.type ?? "text"}
        placeholder={options.placeholder}
        value={String(form[name] ?? "")}
        isInvalid={errors[name] !== undefined}
        onChange={(e) => onChange({ [name]: e.target.value })}
      />
      <Form.Control.Feedback type="invalid">{errors[name]}</Form.Control.Feedback>
      {options.help && <Form.Text muted>{options.help}</Form.Text>}
    </Form.Group>
  );
  /** A password box holding a stored secret as the mask: cleared on focus so
   * typing replaces it rather than appending to it, and put back on blur if
   * nothing was typed, so tabbing through the form keeps the stored one. */
  const secret = (name: "password" | "secretKey", label: string) => (
    <Form.Group className="mb-3" controlId={`schedule-${name}`}>
      <Form.Label>
        {label}
        <span className="text-danger"> *</span>
      </Form.Label>
      <Form.Control
        type="password"
        autoComplete="new-password"
        value={form[name]}
        isInvalid={errors[name] !== undefined}
        onChange={(e) => onChange({ [name]: e.target.value })}
        onFocus={() => form.id && isStoredSecret(form[name]) && onChange({ [name]: "" })}
        onBlur={() => form.id && form[name] === "" && onChange({ [name]: SECRET_SENTINEL })}
      />
      <Form.Control.Feedback type="invalid">{errors[name]}</Form.Control.Feedback>
      {isStoredSecret(form[name]) && (
        <Form.Text muted><T text="Stored. Type to replace it." /></Form.Text>
      )}
    </Form.Group>
  );

  return (
    <>
      <Form.Group className="mb-3" controlId="schedule-kind">
        <Form.Label><T text="Destination" /></Form.Label>
        <Form.Select
          value={form.kind}
          onChange={(e) => onChange({ kind: e.target.value as DestinationKind })}
        >
          {DESTINATION_KINDS.map((kind) => (
            <option key={kind} value={kind}>
              {destinationKindLabel(kind, t)}
            </option>
          ))}
        </Form.Select>
      </Form.Group>

      {form.kind === "local" &&
        field("directory", t("Directory"), {
          required: true,
          monospace: true,
          placeholder: "/var/backups/feldspar",
          help: t(
            "An absolute path to a directory on the server. It is created if it does not exist, and no other automated backup may use it.",
          ),
        })}

      {form.kind === "sftp" && (
        <>
          <div className="row">
            <div className="col-sm-8">
              {field("host", t("Host"), {
                required: true,
                monospace: true,
                placeholder: "backup.example.com",
              })}
            </div>
            <div className="col-sm-4">
              {field("port", t("Port"), {
                type: "number",
                placeholder: String(DEFAULT_SFTP_PORT),
              })}
            </div>
          </div>
          <div className="row">
            <div className="col-sm-6">{field("username", t("User name"), { required: true })}</div>
            <div className="col-sm-6">{secret("password", t("Password"))}</div>
          </div>
          {field("remoteDirectory", t("Directory"), {
            monospace: true,
            placeholder: "backups/feldspar",
            help: t(
              "Absolute, or relative to where the login starts; empty for that directory itself. It is created if it does not exist.",
            ),
          })}
          {form.hostKey ? (
            <p className="small text-secondary">
              {t(
                "Host key {fingerprint}, recorded when this was last saved. Saving again accepts the key the server presents now.",
                { fingerprint: form.hostKey },
              )}
            </p>
          ) : (
            <p className="small text-secondary">
              <T text="Saving logs in to check the server and records its host key. A later backup is refused if the server presents a different key." />
            </p>
          )}
        </>
      )}

      {form.kind === "s3" && (
        <>
          {field("endpoint", t("Endpoint"), {
            monospace: true,
            placeholder: "https://s3.eu-west-1.amazonaws.com",
            help: t(
              "The URL of any S3-compatible service, such as MinIO, Cloudflare R2 or Backblaze B2. Leave it empty for Amazon S3.",
            ),
          })}
          <div className="row">
            <div className="col-sm-6">
              {field("bucket", t("Bucket"), { required: true, monospace: true })}
            </div>
            <div className="col-sm-6">
              {field("region", t("Region"), { monospace: true, placeholder: "us-east-1" })}
            </div>
          </div>
          <div className="row">
            <div className="col-sm-6">
              {field("accessKey", t("Access key"), { required: true, monospace: true })}
            </div>
            <div className="col-sm-6">{secret("secretKey", t("Secret key"))}</div>
          </div>
          <p className="small text-secondary">
            <T text="Saving writes and deletes a test object to check the keys. No other automated backup may use the same bucket." />
          </p>
        </>
      )}
    </>
  );
}
