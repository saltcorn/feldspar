// The Checklists tab (TODO-checklists C1.16, CHECKLISTS.md §5): one
// application's checklists, or — with no application — every checklist there
// is, with the application each one belongs to. That list is a tab of Settings
// rather than a page of its own, so it renders without a page header there.
//
// Each row is what an admin scans for: did it pass last time, when, and is an
// agent waiting for somebody to look at a step it wrote or a change it
// proposed. Run and Run all are here because "is it still green after what I
// just did" is the question this screen is opened to answer; everything else
// about a checklist is on its own screen.
//
// An application's tab also shows the starter checklists its framework offers
// and it does not have yet (C3.6). Nothing is created until the admin clicks.

import { useEffect, useState, type FormEvent } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Card from "react-bootstrap/Card";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";
import Table from "react-bootstrap/Table";

import { api, errorMessage } from "../api";
import { EmptyRow } from "../EmptyState";
import { navigate } from "../App";
import { checklistPath, checklistRunPath, checklistsPath, runTone } from "../checklists";
import type { ListChecklistStartersResponse, ListChecklistsResponse } from "../client";
import { runErrorMessage, useChecklistProgress } from "../checklistProgress";
import { IconListCheck, IconPlus } from "../icons";
import { applicationCrumbs } from "../breadcrumbs";
import { PageBody, PageHeader, StatusBadge } from "../layout";
import { when } from "./WorkflowRuns";
import { T, useT } from "../i18n";

type ChecklistItem = ListChecklistsResponse[number];
type Starter = ListChecklistStartersResponse[number];

/** A run's status in the admin's words. Shared with the detail and run screens. */
export function RunStatus({ status, title }: { status: string; title?: string }) {
  const { t } = useT();
  const label =
    status === "passed"
      ? t("Passed")
      : status === "failed"
        ? t("Failed")
        : status === "error"
          ? t("Error")
          : status === "incomplete"
            ? t("Incomplete")
            : status === "running"
              ? t("Running")
              : status;
  return (
    <StatusBadge tone={runTone(status)} title={title}>
      {label}
    </StatusBadge>
  );
}

export function Checklists({ appId }: { appId: string | null }) {
  const { t } = useT();
  // By id; `null` until they are read, `{}` when they could not be.
  const [appNames, setAppNames] = useState<Record<string, string> | null>(null);
  const appName = appId && appNames ? (appNames[appId] ?? appId) : null;
  const [items, setItems] = useState<ChecklistItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const progress = useChecklistProgress();
  const [creating, setCreating] = useState(false);
  const [starters, setStarters] = useState<Starter[]>([]);

  const load = async () => {
    try {
      setItems(await api.listChecklists(appId ? { application: appId } : {}));
      setError(null);
    } catch (err) {
      setError(errorMessage(err, t("Could not load the checklists.")));
    }
    // The offer is a suggestion: failing to read it is not worth an error.
    if (appId) {
      setStarters(await api.listChecklistStarters({ application: appId }).catch(() => []));
    } else {
      setStarters([]);
    }
  };

  /** Create one starter checklist and open it, as "New checklist" does. */
  const createStarter = async (starter: Starter) => {
    if (!appId) return;
    setBusy(true);
    setError(null);
    try {
      const created = await api.createChecklistStarter({ application: appId, name: starter.name });
      navigate(checklistPath(created.id, appId));
    } catch (err) {
      setError(errorMessage(err, t("Could not create the checklist.")));
      setBusy(false);
    }
  };

  useEffect(() => {
    setItems(null);
    void load();
    api
      .listApplications()
      .then((apps) => setAppNames(Object.fromEntries(apps.map((a) => [a.id, a.name]))))
      .catch(() => setAppNames({}));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appId]);

  /** Run one checklist and open its result: what the admin pressed Run to see. */
  const runOne = async (item: ChecklistItem) => {
    setBusy(true);
    setError(null);
    try {
      const [run] = await progress.run({ checklist: item.id });
      navigate(checklistRunPath(run.id, item.application));
    } catch (err) {
      setError(runErrorMessage(err, t("Could not run the checklist.")));
      setBusy(false);
    }
  };

  /** Run every enabled checklist here; the rows' last results are the report. */
  const runAll = async () => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const runs = await progress.run({ application: appId });
      const passed = runs.filter((r) => r.status === "passed").length;
      setNotice(t("{passed} of {count} checklists passed.", { passed, count: runs.length }));
      await load();
    } catch (err) {
      setError(runErrorMessage(err, t("Could not run the checklists.")));
    } finally {
      setBusy(false);
    }
  };

  // An empty list offers its own New checklist, and has nothing to run.
  const actions = items !== null && items.length > 0 && (
    <>
      <Button variant="outline-primary" disabled={busy} onClick={() => void runAll()}>
        <T text="Run all" />
      </Button>
      <Button onClick={() => setCreating(true)}>
        <IconPlus className="icon-2" />
        <T text="New checklist" />
      </Button>
    </>
  );

  const body = (
    <>
      {error && (
        <Alert variant="danger" dismissible onClose={() => setError(null)}>
          {error}
        </Alert>
      )}
      {notice && (
        <Alert variant="info" dismissible onClose={() => setNotice(null)}>
          {notice}
        </Alert>
      )}
      {!appId && (
        <p className="text-secondary">
          <T text="Every checklist, whichever application it belongs to. A checklist created here has no application and checks data only: rows, triggers and the API. To create one for an application, open Checklists under that application in the sidebar." />
        </p>
      )}

      <Card>
        <ChecklistTable
          // Not before the names, so that no id shows for a moment instead.
          items={appId || appNames ? items : null}
          appNames={appId ? null : (appNames ?? {})}
          busy={busy}
          onRun={(item) => void runOne(item)}
          onCreate={() => setCreating(true)}
        />
      </Card>

      {starters.length > 0 && (
        <Card className="mt-3">
          <Card.Header>
            <Card.Title><T text="Suggested checklists" /></Card.Title>
          </Card.Header>
          <Card.Body>
            <p className="text-secondary">
              <T text="This application's framework offers these as a start. Nothing is created until you choose one." />
            </p>
            {starters.map((starter) => (
              <div
                key={starter.name}
                className="d-flex justify-content-between align-items-start gap-3 py-2 border-top"
              >
                <div>
                  <div className="fw-medium">{starter.name}</div>
                  <div className="small text-secondary">{starter.description}</div>
                  <ol className="small mb-0 mt-1">
                    {starter.steps.map((step, i) => (
                      <li key={i}>
                        {step.label || step.type} <code className="ms-1">{step.type}</code>
                      </li>
                    ))}
                  </ol>
                </div>
                <Button
                  size="sm"
                  variant="outline-primary"
                  disabled={busy}
                  onClick={() => void createStarter(starter)}
                >
                  <T text="Create" />
                </Button>
              </div>
            ))}
          </Card.Body>
        </Card>
      )}

      <NewChecklistDialog
        show={creating}
        appId={appId}
        onClose={() => setCreating(false)}
      />
    </>
  );

  // Settings → Checklists: the screen's header is Settings'; the actions head
  // the tab instead.
  if (!appId) {
    return (
      <>
        {progress.toast}
        {actions && <div className="btn-list justify-content-end mb-3">{actions}</div>}
        {body}
      </>
    );
  }

  return (
    <>
      <PageHeader
        crumbs={applicationCrumbs(t, appId, appName)}
        title={t("Checklists")}
        docTitle={appName ? `${appName} · ${t("Checklists")}` : t("Checklists")}
        actions={actions}
      />
      {progress.toast}
      <PageBody>{body}</PageBody>
    </>
  );
}

/** The checklists, one row each. `appNames` (by id) adds the Application
 * column, for the list that is not one application's; `items` is `null` until
 * the list has loaded. */
export function ChecklistTable({
  items,
  appNames,
  busy,
  onRun,
  onCreate,
}: {
  items: ChecklistItem[] | null;
  appNames: Record<string, string> | null;
  busy: boolean;
  onRun: (item: ChecklistItem) => void;
  onCreate: () => void;
}) {
  const { t } = useT();
  return (
    <Table hover responsive className="card-table table-vcenter">
      <thead>
        <tr>
          <th><T text="Name" /></th>
          {appNames && <th><T text="Application" /></th>}
          <th><T text="Steps" /></th>
          <th><T text="Last result" /></th>
          <th><T text="Last run" /></th>
          <th><T text="Pending" /></th>
          <th><T text="Status" /></th>
          <th className="w-1" />
        </tr>
      </thead>
      <tbody>
        {items?.length === 0 && (
          <EmptyRow
            columns={appNames ? 8 : 7}
            icon={<IconListCheck />}
            title={t("No checklists yet")}
            actions={[{ label: t("New checklist"), onClick: onCreate }]}
          >
            {t("A checklist writes down what “working” means: steps that open a page, insert a row or call an endpoint, and what each should then show. Run it after any change.")}
          </EmptyRow>
        )}
        {items?.map((item) => (
          <tr key={item.id}>
            <td>
              <a href={`#${checklistPath(item.id, item.application)}`}>{item.name}</a>
              {item.description && (
                <div className="small text-secondary">{item.description}</div>
              )}
            </td>
            {appNames && (
              <td>
                {item.application ? (
                  <a href={`#${checklistsPath(item.application)}`}>
                    {appNames[item.application] ?? item.application}
                  </a>
                ) : (
                  "—"
                )}
              </td>
            )}
            <td>{item.steps}</td>
            <td>
              {item.last_run ? (
                <a href={`#${checklistRunPath(item.last_run.id, item.application)}`}>
                  <RunStatus status={item.last_run.status} />
                </a>
              ) : (
                <span className="text-secondary"><T text="Never run" /></span>
              )}
            </td>
            <td className="small text-nowrap">{when(item.last_run?.finished_at)}</td>
            <td>
              {item.pending > 0 ? (
                <StatusBadge
                  tone="yellow"
                  title={t("Agent steps and proposals waiting for a person")}
                >
                  {item.pending}
                </StatusBadge>
              ) : (
                "—"
              )}
            </td>
            <td>
              <div className="d-flex gap-1 flex-wrap">
                {item.enabled ? (
                  <StatusBadge tone="green"><T text="Enabled" /></StatusBadge>
                ) : (
                  <StatusBadge tone="secondary"><T text="Disabled" /></StatusBadge>
                )}
                {item.mutates && (
                  <StatusBadge tone="blue" title={t("At least one step writes data")}>
                    <T text="Writes data" />
                  </StatusBadge>
                )}
              </div>
            </td>
            <td>
              <div className="btn-list justify-content-end flex-nowrap">
                <Button
                  size="sm"
                  variant="outline-primary"
                  disabled={busy}
                  onClick={() => onRun(item)}
                >
                  <T text="Run" />
                </Button>
                <Button
                  size="sm"
                  variant="outline-secondary"
                  href={`#${checklistPath(item.id, item.application)}`}
                >
                  <T text="Open" />
                </Button>
              </div>
            </td>
          </tr>
        ))}
      </tbody>
    </Table>
  );
}

/** A name and a description is all a new checklist needs; its steps and its
 * user are set on its own screen, which is where this lands. */
function NewChecklistDialog({
  show,
  appId,
  onClose,
}: {
  show: boolean;
  appId: string | null;
  onClose: () => void;
}) {
  const { t } = useT();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (show) {
      setName("");
      setDescription("");
      setError(null);
    }
  }, [show]);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const created = await api.createChecklist({
        name: name.trim(),
        description: description.trim() || undefined,
        application: appId,
      });
      onClose();
      navigate(checklistPath(created.id, appId));
    } catch (err) {
      setError(errorMessage(err, t("Could not create the checklist.")));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal show={show} onHide={onClose}>
      <Form onSubmit={(e) => void submit(e)}>
        <Modal.Header closeButton>
          <Modal.Title><T text="New checklist" /></Modal.Title>
        </Modal.Header>
        <Modal.Body>
          {error && <Alert variant="danger">{error}</Alert>}
          <Form.Group className="mb-3" controlId="newChecklistName">
            <Form.Label><T text="Name" /></Form.Label>
            <Form.Control
              value={name}
              required
              autoFocus
              onChange={(e) => setName(e.target.value)}
            />
          </Form.Group>
          <Form.Group className="mb-3" controlId="newChecklistDescription">
            <Form.Label><T text="Description" /></Form.Label>
            <Form.Control
              as="textarea"
              rows={2}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </Form.Group>
        </Modal.Body>
        <Modal.Footer>
          <Button variant="secondary" type="button" onClick={onClose}>
            <T text="Cancel" />
          </Button>
          <Button type="submit" disabled={busy || name.trim() === ""}>
            <T text="Create checklist" />
          </Button>
        </Modal.Footer>
      </Form>
    </Modal>
  );
}
