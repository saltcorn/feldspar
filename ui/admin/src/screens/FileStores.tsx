// File stores list: every store an admin has configured, plus any connected by
// the `--file-store` flag.
//
// Two states this screen exists to make visible, which the MVP could not show at
// all (there was no screen, and stores were command-line only):
//
//   - A store can be **defined but not connected** — its directory unmounted or
//     renamed since it was saved. It stays listed, with the reason, and stays
//     editable, because editing it is the repair.
//   - A store can be **connected but not defined** — supplied by `--file-store`,
//     which is ephemeral by design (§1.3). It has no row, so there is nothing to
//     edit or delete; the API reports a null id and this screen renders it
//     read-only rather than offering actions that would fail.
//
// Each saved store's row has Browse and Edit code as buttons, and the rest in
// an actions menu: Settings, Source control (a store whose backend has
// operations on a saved store — see `fileStoreMenu.ts`), any operation the
// backend offers for the menu (a local store's "Initialise git"), and Remove.

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Dropdown from "react-bootstrap/Dropdown";
import Table from "react-bootstrap/Table";

import { api, errorMessage } from "../api";
import { EmptyRow } from "../EmptyState";
import type { ListFileStoreBackendsResponse, ListFileStoresResponse } from "../client";
import { ideUrl, navigate } from "../App";
import {
  hasSourceControl,
  menuOperations,
  settingsHref,
  sourceControlHref,
  type OperationInfo,
} from "../fileStoreMenu";
import { IconDots, IconFolder, IconPlus } from "../icons";
import { PageBody, PageHeader, StatusBadge } from "../layout";
import { asString } from "../settings";
import { T, useT } from "../i18n";

type StoreItem = ListFileStoresResponse[number];
type BackendInfo = ListFileStoreBackendsResponse[number];

/** A one-line summary of where a store's data lives, from its backend config.
 * Generic on purpose: the screen knows no backend's settings, so it shows the
 * settings there are rather than reaching for a `path` that only `local` has.
 *
 * Long values are elided rather than special-cased away: a git store's public
 * key is a legitimate setting and belongs in the summary, but at full length it
 * would push everything else off the row. */
function locationSummary(store: StoreItem): string {
  const config = store.config;
  if (!config || typeof config !== "object") return "";
  return Object.entries(config as Record<string, unknown>)
    .map(([key, value]) => `${key}: ${elide(asString(value))}`)
    .join(", ");
}

/** A value shortened to fit a table cell. */
function elide(value: string, max = 60): string {
  return value.length > max ? `${value.slice(0, max)}…` : value;
}

export function FileStores() {
  const { t } = useT();
  const [stores, setStores] = useState<StoreItem[] | null>(null);
  const [backends, setBackends] = useState<BackendInfo[]>([]);
  const [error, setError] = useState<string | null>(null);
  // What the last menu operation had to say — "Initialised a git repository
  // in …" — since the row it ran on may now look different.
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = async () => {
    try {
      setStores(await api.listFileStores());
    } catch {
      setError("Could not load file stores.");
    }
  };

  useEffect(() => {
    // Only what the menus offer depends on it, so a failure leaves the list
    // usable with Settings and Remove rather than failing the screen.
    api.listFileStoreBackends().then(setBackends, () => setBackends([]));
  }, []);

  const backendOf = (store: StoreItem) => backends.find((b) => b.name === store.backend);

  const runMenuOperation = async (store: StoreItem, op: OperationInfo) => {
    if (!store.id) return;
    const question = op.description
      ? `${op.label} — "${store.name}"\n\n${op.description}`
      : `${op.label} — "${store.name}"?`;
    if (!window.confirm(question)) return;
    setError(null);
    setNotice(null);
    setBusy(true);
    try {
      const res = await api.runFileStoreOperation(store.id, op.name, { input: {} });
      setNotice(res.output);
      await load();
    } catch (err) {
      setError(errorMessage(err, t("Could not run {op}.", { op: op.label })));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const remove = async (store: StoreItem) => {
    if (!store.id) return;
    if (
      !window.confirm(
        t(
          'Remove the file store "{name}"?\n\nThis disconnects it from Saltcorn. The directory and its files are left untouched.',
          { name: store.name },
        ),
      )
    ) {
      return;
    }
    setError(null);
    try {
      await api.deleteFileStore(store.id);
      await load();
    } catch (err) {
      // Typically "still used by application X" — the server names the referent,
      // so surface its message rather than a generic failure.
      setError(errorMessage(err, "Could not remove the file store."));
    }
  };

  return (
    <>
      <PageHeader
        pretitle={t("Data")}
        title={t("File stores")}
        actions={
          <Button onClick={() => navigate("/file-stores/new")}>
            <IconPlus className="icon-2" />
            <T text="New file store" />
          </Button>
        }
      />
      <PageBody>
        {error && <Alert variant="danger">{error}</Alert>}
        {notice && (
          <Alert variant="success" dismissible onClose={() => setNotice(null)}>
            <pre className="mb-0 small text-break" style={{ whiteSpace: "pre-wrap" }}>
              {notice}
            </pre>
          </Alert>
        )}

        <div className="card">
          <Table hover responsive className="card-table table-vcenter">
            <thead>
              <tr>
                <th><T text="Name" /></th>
                <th><T text="Backend" /></th>
                <th><T text="Location" /></th>
                <th><T text="Status" /></th>
                <th className="text-end"><T text="Actions" /></th>
              </tr>
            </thead>
            <tbody>
              {stores?.length === 0 && (
                <EmptyRow
                  columns={5}
                  icon={<IconFolder />}
                  title={t("No file stores yet")}
                  actions={[{ label: t("New file store"), onClick: () => navigate("/file-stores/new") }]}
                >
                  {t("A file store is where uploaded files and application projects are kept, such as a folder on this server or a git repository.")}
                </EmptyRow>
              )}
              {stores?.map((store) => (
                <tr key={store.id ?? `flag:${store.name}`}>
                  <td>
                    {store.name}
                    {store.description && (
                      <div className="text-muted small">{store.description}</div>
                    )}
                    {store.min_role != null && (
                      <div className="text-muted small">
                        {t("Minimum role {role}", { role: store.min_role })}
                      </div>
                    )}
                  </td>
                  <td>{store.backend}</td>
                  <td className="text-break small">{locationSummary(store)}</td>
                  <td>
                    <StatusCell store={store} />
                  </td>
                  <td className="text-end">
                    <div className="btn-list justify-content-end flex-nowrap align-items-center">
                      {store.id ? (
                        <>
                          <Button
                            size="sm"
                            variant="outline-primary"
                            disabled={!store.connected}
                            href={`#/files/${encodeURIComponent(store.name)}`}
                          >
                            <T text="Browse" />
                          </Button>
                          <Button
                            size="sm"
                            variant="outline-primary"
                            disabled={!store.connected}
                            href={ideUrl(store.name)}
                            target="_blank"
                          >
                            <T text="Edit code" />
                          </Button>
                          <StoreMenu
                            store={store}
                            storeId={store.id}
                            backend={backendOf(store)}
                            busy={busy}
                            onOperation={(op) => void runMenuOperation(store, op)}
                            onRemove={() => void remove(store)}
                          />
                        </>
                      ) : (
                        <>
                          <Button
                            size="sm"
                            variant="outline-primary"
                            href={`#/files/${encodeURIComponent(store.name)}`}
                          >
                            <T text="Browse" />
                          </Button>
                          <Button
                            size="sm"
                            variant="outline-primary"
                            href={ideUrl(store.name)}
                            target="_blank"
                          >
                            <T text="Edit code" />
                          </Button>
                          {/* No row behind it, so nothing to edit or delete.
                              Saying so beats offering buttons that would 404. */}
                          <span className="text-muted small"><T text="Not editable" /></span>
                        </>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </Table>
        </div>

        {stores?.some((s) => !s.id) && (
          <p className="text-muted small mt-3">
            <T text="Stores shown as" /> <em><T text="from --file-store" /></em> <T text="were supplied on the command line. They are not saved and will be gone when the server restarts unless the flag is passed again." />
          </p>
        )}
      </PageBody>
    </>
  );
}

/** The row's actions menu for a saved store. Everything but Settings and
 * Remove is read from what the backend declares (`fileStoreMenu.ts`). */
function StoreMenu({
  store,
  storeId,
  backend,
  busy,
  onOperation,
  onRemove,
}: {
  store: StoreItem;
  storeId: string;
  backend: BackendInfo | undefined;
  busy: boolean;
  onOperation: (op: OperationInfo) => void;
  onRemove: () => void;
}) {
  const { t } = useT();
  const operations = menuOperations(backend);
  return (
    <Dropdown align="end">
      <Dropdown.Toggle
        variant="outline-secondary"
        size="sm"
        className="btn-icon"
        id={`store-menu-${storeId}`}
        disabled={busy}
        aria-label={t("More actions for {name}", { name: store.name })}
      >
        <IconDots className="icon-2" />
      </Dropdown.Toggle>
      {/* Positioned against the viewport: the table scrolls sideways on a
          narrow screen, and a menu laid out inside it would be clipped. */}
      <Dropdown.Menu renderOnMount popperConfig={{ strategy: "fixed" }}>
        <Dropdown.Item href={settingsHref(storeId)}>
          <T text="Settings" />
        </Dropdown.Item>
        {hasSourceControl(backend) && (
          <Dropdown.Item href={sourceControlHref(storeId)}>
            <T text="Source control" />
          </Dropdown.Item>
        )}
        {operations.map((op) => (
          <Dropdown.Item
            key={op.name}
            disabled={!store.connected}
            onClick={() => onOperation(op)}
          >
            {op.label}
          </Dropdown.Item>
        ))}
        <Dropdown.Divider />
        <Dropdown.Item className="text-danger" onClick={onRemove}>
          <T text="Remove" />
        </Dropdown.Item>
      </Dropdown.Menu>
    </Dropdown>
  );
}

/** Connected, or not connected with the reason — the state that makes a broken
 * store fixable instead of merely absent. */
function StatusCell({ store }: { store: StoreItem }) {
  if (!store.connected) {
    return (
      <>
        <StatusBadge tone="red"><T text="Not connected" /></StatusBadge>
        {store.error && (
          <div className="text-danger small text-break mt-1">{store.error}</div>
        )}
      </>
    );
  }
  return (
    <>
      <StatusBadge tone="green"><T text="Connected" /></StatusBadge>
      {store.is_git_repo && (
        <StatusBadge tone="secondary" className="ms-1">
          <T text="git" />
        </StatusBadge>
      )}
      {!store.id && (
        <div className="text-muted small mt-1">
          <em><T text="from --file-store" /></em>
        </div>
      )}
    </>
  );
}
