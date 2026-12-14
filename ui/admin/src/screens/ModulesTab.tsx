// The Settings screen's Modules tab: what is installed, and how to install
// more.
//
// A module is a plugin — an npm package or a Python distribution — and this
// version loads the **actions**, **functions** and **table providers** it
// supplies. So the list is written around the two questions an admin has about
// one: what did it give me (with its settings rendered from the module's own
// declaration), and what is wrong with it (it did not load, an action's name was
// taken, it also supplies things this version ignores).
//
// The arithmetic — what counts as a filled-in specifier, how a module's state
// reads — is in `modules.ts`, tested without a browser. What is here is the
// flow: install, configure, reload, delete, and the busy states between.
//
// **Two languages, and the screen is honest about what each one gets** (§8, §10).
// One list, one install form, one set of endpoints, because a module is a module
// to an admin. What the language changes is where the package comes from — npm
// or PyPI — and whether the permissions form exists at all: a JavaScript module
// runs on a worker with an allow-list, and a Python one runs in the server's own
// interpreter with the server's own privileges. The Python card says that in
// words, in the place the other card's form is.
//
// **And installing is not sandboxed in either language.** `npm install` and
// `pip install` both run somebody else's install scripts as the server, before
// any worker exists. That sentence is on the screen beside the Install button,
// because the presence of a permissions form would otherwise imply it had been
// solved too.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";

import { api, errorMessage } from "../api";
import { ApplyButton } from "../ApplyButton";
import { IconArrowLeft, IconChevronDown, IconChevronRight } from "../icons";
import { flash } from "../keepInView";
import { AlertBody, StatusBadge } from "../layout";
import {
  ALL_TOOLCHAINS,
  BUNDLED_LIST_ID,
  INSTALL_BUTTON_ID,
  OVERVIEW_LIMIT,
  bundledCardId,
  bundledEntryOf,
  moduleCardId,
  moduleSettingsId,
  settingGroups,
  viewFor,
  type ModuleSection,
  type ModulesView,
  DEFAULT_SCHEMA_PREFIX,
  EMPTY_INSTALL,
  INSTALL_CHOICES,
  NO_SANDBOX,
  PERMISSION_KINDS,
  PYTHON_RELOAD,
  bundledBlocked,
  unsafeSentence,
  bundledSubtitle,
  catalogOrder,
  choiceFor,
  choiceValue,
  configValues,
  grantSentence,
  hasPermissions,
  installBlocked,
  installsSentence,
  isClosed,
  isConfigurable,
  locationLabel,
  locationPlaceholder,
  modulePermissions,
  moduleStatus,
  moduleSubtitle,
  parsePermissionText,
  permissionProblems,
  permissionRequest,
  permissionSummary,
  permissionText,
  serviceState,
  suppliedSummary,
  toolchainSentence,
  unsupportedSentence,
  type BundledModule,
  type InstallForm,
  type Module,
  type ModulePermissionSet,
  type SchemaGrant,
  type Toolchains,
} from "../modules";
import { SettingsFields, buildConfig, initialValues, isShown, type FieldSpec } from "../settings";
import { unsavedNames } from "../settingsSaving";
import { T, useT } from "../i18n";
import type { PanelHeading } from "../panelHeading";
import { moduleScreenPath } from "../moduleScreens";

export { bundledCardId, moduleCardId, moduleSettingsId };

const INSTALL_HEADING: PanelHeading = { title: (t) => t("Install a module"), target: INSTALL_BUTTON_ID };
// "Available", beside "Installed": the bundled modules not installed yet. The
// subtitle says what they are, and lets a search for "bundled" find them.
const BUNDLED_HEADING: PanelHeading = {
  title: (t) => t("Available"),
  subtitle: (t) => t("Modules that ship with Saltcorn, installed with one click."),
  target: BUNDLED_LIST_ID,
};

/** The Modules tab's own panels (`panelHeading.ts`); the modules themselves are
 * found one by one (`modulePlaces` in `Settings.tsx`). */
export const MODULES_TAB_HEADINGS: PanelHeading[] = [INSTALL_HEADING, BUNDLED_HEADING];

/** `reveal`: the element a Settings search result is about to scroll to; the
 * tab switches to the view that shows it. `home`: counts clicks on the
 * Modules tab itself, each of which goes back to the installed list. */
export function ModulesTab({ reveal = null, home = 0 }: { reveal?: string | null; home?: number }) {
  const { t } = useT();
  const [view, setView] = useState<ModulesView>({ kind: "installed" });
  useEffect(() => {
    const next = viewFor(reveal);
    if (next) setView(next);
  }, [reveal]);
  // Whether the module page showing has settings not applied, so going back
  // to the list from the tab asks first, as its own back link does.
  const unsaved = useRef(false);
  const homeSeen = useRef(home);
  useEffect(() => {
    if (home === homeSeen.current) return;
    homeSeen.current = home;
    if (unsaved.current && !window.confirm(t("Leave without applying your changes to the settings?"))) return;
    unsaved.current = false;
    setView({ kind: "installed" });
  }, [home, t]);
  // Whether the dialog that installs a package by name is open.
  const [installing, setInstalling] = useState(false);
  const [modules, setModules] = useState<Module[] | null>(null);
  const [bundled, setBundled] = useState<BundledModule[]>([]);
  // Everything present until the server has answered, so the form is not
  // briefly and wrongly disabled on the way in.
  const [tools, setTools] = useState<Toolchains>(ALL_TOOLCHAINS);
  const [form, setForm] = useState<InstallForm>(EMPTY_INSTALL);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  // The module whose own permission request is being asked about: opened by
  // an install that brought one, or by the card's Review button.
  const [asking, setAsking] = useState<Module | null>(null);

  const load = useCallback(async () => {
    try {
      const response = await api.listModules();
      setModules(response.modules);
      setBundled(catalogOrder(response.bundled));
      setTools({
        npm: response.npm,
        npmTooOld: response.npm_too_old ?? null,
        node: response.node,
        python: response.python,
        pip: response.pip,
        unsafeAllowed: response.unsafe_allowed,
      });
    } catch (e) {
      setError(errorMessage(e, "Could not read the installed modules."));
      setModules([]);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const install = async () => {
    setBusy("Installing…");
    setError(null);
    setNote(null);
    try {
      const installed = await api.installModule({
        language: form.language,
        source: form.source,
        location: form.location.trim(),
      });
      setForm(EMPTY_INSTALL);
      setInstalling(false);
      setNote(
        `${installed.name} ${installed.version ?? ""} installed, supplying ${suppliedSummary(
          installed,
        )}.`,
      );
      if (permissionRequest(installed)) setAsking(installed);
      await load();
    } catch (e) {
      setError(errorMessage(e, "The module could not be installed."));
    } finally {
      setBusy(null);
    }
  };

  /** One click on a catalog card. The id is the whole request: the language,
   * the directory it is installed from and the permissions it is granted are
   * the server's answers, not this form's. */
  const installBundled = async (entry: BundledModule) => {
    setBusy(`Installing ${entry.id}…`);
    setError(null);
    setNote(null);
    try {
      const installed = await api.installModule({ source: "bundled", location: entry.id });
      setNote(
        `${installed.name} ${installed.version ?? ""} installed, supplying ${suppliedSummary(
          installed,
        )}.`,
      );
      // A first install was granted what the card said; an upgrade that asks
      // for more than that asks here.
      if (permissionRequest(installed)) setAsking(installed);
      await load();
    } catch (e) {
      setError(errorMessage(e, `${entry.title} could not be installed.`));
    } finally {
      setBusy(null);
    }
  };

  const reload = async () => {
    setBusy("Reloading…");
    setError(null);
    setNote(null);
    try {
      const { modules: count } = await api.reloadModules();
      setNote(`${count} module${count === 1 ? "" : "s"} reloaded.`);
      await load();
    } catch (e) {
      setError(errorMessage(e, "The modules could not be reloaded."));
    } finally {
      setBusy(null);
    }
  };

  const remove = async (module: Module) => {
    if (
      !window.confirm(
        t("Remove {name} and the actions it supplies?", { name: module.name }),
      )
    ) {
      return;
    }
    setBusy("Removing…");
    setError(null);
    setNote(null);
    try {
      await api.deleteModule(module.id);
      setNote(`${module.name} removed.`);
      setView({ kind: "installed" });
      await load();
    } catch (e) {
      setError(errorMessage(e, "The module could not be removed."));
    } finally {
      setBusy(null);
    }
  };

  const configure = async (module: Module, values: Record<string, string>) => {
    setBusy("Saving…");
    setError(null);
    setNote(null);
    try {
      await api.updateModule(module.id, {
        configuration: buildConfig(module.config_spec as FieldSpec[], values),
      });
      setNote(`${module.name} configured.`);
      await load();
    } catch (e) {
      setError(errorMessage(e, "The module's settings could not be saved."));
    } finally {
      setBusy(null);
    }
  };

  const grant = async (module: Module, permissions: ModulePermissionSet) => {
    setBusy("Saving…");
    setError(null);
    setNote(null);
    try {
      await api.updateModule(module.id, { permissions });
      setNote(
        isClosed(permissions)
          ? `${module.name} may now reach nothing.`
          : `${module.name}'s permissions saved. It runs on its own worker while its permissions differ from the other modules'.`,
      );
      await load();
    } catch (e) {
      setError(errorMessage(e, "The module's permissions could not be saved."));
    } finally {
      setBusy(null);
    }
  };

  /** Approve or reject what a module asked for itself. Either answer closes
   * the dialog for good: the same request is not asked again. */
  const answerRequest = async (module: Module, approve: boolean) => {
    setBusy("Saving…");
    setError(null);
    setNote(null);
    try {
      const saved = await api.updateModule(module.id, {
        permission_request: approve ? "approve" : "reject",
      });
      setAsking(null);
      setNote(
        approve
          ? `${module.name}'s requested permissions granted. ${permissionSummary(modulePermissions(saved))}`
          : `${module.name}'s permission request rejected. Grant permissions on its page when it needs them.`,
      );
      await load();
    } catch (e) {
      setError(errorMessage(e, "The module's permissions could not be saved."));
    } finally {
      setBusy(null);
    }
  };

  const blocked = installBlocked(form, tools);
  const notInstalled = bundled.filter((entry) => !entry.installed);
  const shown = view.kind === "module" ? (modules ?? []).find((m) => m.id === view.id) ?? null : null;

  return (
    <>
      {error && !installing && (
        <Alert variant="danger" dismissible onClose={() => setError(null)}>
          <AlertBody>{error}</AlertBody>
        </Alert>
      )}
      {note && (
        <Alert variant="success" dismissible onClose={() => setNote(null)}>
          <AlertBody>{note}</AlertBody>
        </Alert>
      )}
      {tools.npmTooOld && (
        <Alert variant="warning">
          <AlertBody>
            <T
              text="This server's {npm} is {version}, which can't resolve the local {packages} packages, so every install fails with {error}."
              values={{
                npm: <code>npm</code>,
                packages: <code>@saltcorn/*</code>,
                error: <code>Invalid comparator: file:…</code>,
              }}
              args={{ version: tools.npmTooOld.version }}
            />{" "}
            <T
              text="Needs npm {minimum} or newer; Debian/Ubuntu's {apt} gives 9.2.0. Install Node.js from NodeSource, or run {upgrade}."
              values={{
                apt: <code>apt install npm</code>,
                upgrade: <code>sudo npm install -g npm@latest</code>,
              }}
              args={{ minimum: tools.npmTooOld.minimum }}
            />
          </AlertBody>
        </Alert>
      )}
      {!tools.node && (
        <Alert variant="warning">
          <AlertBody>
            <T text="This server has no Node.js on its PATH. Modules" /> <em><T text="run" /></em> <T text="inside Saltcorn and do not need it — but" /> <code>npm</code> <T text="is what installs one, so no new JavaScript module can be installed until Node.js is." />
          </AlertBody>
        </Alert>
      )}

      {shown ? (
        <ModuleDetail
          key={shown.id}
          module={shown}
          entry={bundledEntryOf(shown, bundled)}
          section={view.kind === "module" ? view.section : "overview"}
          expanded={view.kind === "module" && !!view.expanded}
          busy={busy}
          onSection={(section) => setView({ kind: "module", id: shown.id, section })}
          onBack={() => setView({ kind: "installed" })}
          onDirty={(dirty) => {
            unsaved.current = dirty;
          }}
          onRemove={() => void remove(shown)}
          onReinstall={(entry) => void installBundled(entry)}
          onConfigure={(values) => void configure(shown, values)}
          onGrant={(permissions) => void grant(shown, permissions)}
          onReviewRequest={() => setAsking(shown)}
        />
      ) : (
        <>
          {/* Two lists, one at a time: what this server has, and what it can
              add with one click. Installing a package by name is rare, so it
              is a button that opens its form rather than a form on top. */}
          <div className="d-flex flex-wrap align-items-center gap-2 mb-3">
            <ul className="nav nav-underline flex-grow-1" role="tablist">
              {(
                [
                  ["installed", t("Installed"), modules?.length ?? 0],
                  ["bundled", BUNDLED_HEADING.title(t), notInstalled.length],
                ] as const
              ).map(([kind, label, count]) => (
                <li className="nav-item" key={kind} role="presentation">
                  <button
                    type="button"
                    className={`nav-link${view.kind === kind ? " active" : ""}`}
                    role="tab"
                    aria-selected={view.kind === kind}
                    onClick={() => setView({ kind })}
                  >
                    {label} <span className="badge bg-secondary-lt ms-1">{count}</span>
                  </button>
                </li>
              ))}
            </ul>
            <div className="btn-list">
              <Button variant="outline-secondary" size="sm" disabled={!!busy} onClick={() => void reload()}>
                <T text="Reload modules" />
              </Button>
              <Button id={INSTALL_BUTTON_ID} size="sm" disabled={!!busy} onClick={() => setInstalling(true)}>
                <T text="Install a package" />
              </Button>
            </div>
          </div>

          {view.kind === "bundled" ? (
            <div id={BUNDLED_LIST_ID}>
              <p className="text-secondary">
                <T text="These modules are maintained and bundled within the core Saltcorn instance, but still need to be activated before they can be used." />{" "}
                <T
                  text="Dependencies are {not_} shipped: installing fetches them from {npm} or {pypi}, the only network access."
                  values={{
                    not_: (
                      <em>
                        <T text="not" />
                      </em>
                    ),
                    npm: <code>npm</code>,
                    pypi: <code>PyPI</code>,
                  }}
                />
              </p>
              {notInstalled.length === 0 ? (
                <div className="card">
                  <div className="card-body text-secondary">
                    <T text="Every bundled module is installed. Reinstall one from its page under Installed." />
                  </div>
                </div>
              ) : (
                <div className="row g-3">
                  {notInstalled.map((entry) => (
                    <BundledCard
                      key={entry.id}
                      entry={entry}
                      busy={busy}
                      blocked={bundledBlocked(entry, tools)}
                      onInstall={() => void installBundled(entry)}
                    />
                  ))}
                </div>
              )}
            </div>
          ) : modules === null ? (
            <div className="text-secondary"><T text="Loading…" /></div>
          ) : modules.length === 0 ? (
            <div className="card">
              <div className="card-body text-secondary">
                <T text="No modules are installed. Try" /> <code>@saltcorn/mqtt</code><T text=", which supplies an action that publishes a row to an MQTT broker." />
              </div>
            </div>
          ) : (
            <div className="card">
              <div className="list-group list-group-flush">
                {modules.map((module) => (
                  <ModuleRow
                    key={module.id}
                    module={module}
                    onOpen={(section) => setView({ kind: "module", id: module.id, section })}
                  />
                ))}
              </div>
            </div>
          )}
        </>
      )}

      <Modal show={installing} onHide={() => setInstalling(false)} size="lg">
        <Modal.Header closeButton>
          <Modal.Title>{INSTALL_HEADING.title(t)}</Modal.Title>
        </Modal.Header>
        <Modal.Body>
          {error && (
            <Alert variant="danger" dismissible onClose={() => setError(null)}>
              <AlertBody>{error}</AlertBody>
            </Alert>
          )}
          <p className="text-secondary">
            <T text="A module is a Javascript npm or Python pypi package that supplies actions, tables, functions and/or frameworks." />{" "}
            <T
              text="{python} modules install into the server's Python environment and run with its privileges: no sandbox, nothing to grant."
              values={{
                python: (
                  <strong>
                    <T text="Python" />
                  </strong>
                ),
              }}
            />
          </p>
          <div className="row g-2">
            <div className="col-md-4">
              <Form.Group controlId="module-source">
                <Form.Label><T text="Type" /></Form.Label>
                <Form.Select
                  value={choiceValue(form)}
                  onChange={(e) => {
                    const { language, source } = choiceFor(e.target.value);
                    // The specifier is cleared with the choice: a distribution
                    // name is not an npm package name and a path is neither.
                    setForm({ language, source, location: "" });
                  }}
                >
                  {INSTALL_CHOICES.map((choice) => (
                    <option key={choiceValue(choice)} value={choiceValue(choice)}>
                      {choice.label}
                    </option>
                  ))}
                </Form.Select>
              </Form.Group>
            </div>
            <div className="col-md-8">
              <Form.Group controlId="module-location">
                <Form.Label>{locationLabel(form)}</Form.Label>
                <Form.Control
                  type="text"
                  value={form.location}
                  placeholder={locationPlaceholder(form)}
                  onChange={(e) => setForm({ ...form, location: e.target.value })}
                />
              </Form.Group>
            </div>
          </div>
          {blocked && <div className="text-secondary mt-2">{blocked}</div>}
          {/* Which toolchain this server actually has, said before an admin
              types a name rather than by a failed install — and both languages'
              at once, because a server with one and not the other is ordinary. */}
          <div className="text-secondary mt-2">{toolchainSentence(tools)}</div>
        </Modal.Body>
        <Modal.Footer>
          <Button variant="outline-secondary" onClick={() => setInstalling(false)}>
            <T text="Cancel" />
          </Button>
          <Button
            disabled={!!busy || blocked !== null}
            title={blocked ?? undefined}
            onClick={() => void install()}
          >
            {busy === "Installing…" ? "Installing…" : "Install"}
          </Button>
        </Modal.Footer>
      </Modal>
      <PermissionRequestDialog
        module={asking}
        busy={!!busy}
        onClose={() => setAsking(null)}
        onAnswer={(module, approve) => void answerRequest(module, approve)}
      />
    </>
  );
}

/** One installed module in the list: its name and state, what it supplies in
 * one line, and what needs the admin — a problem, a permission request. The
 * rest is on its page. */
function ModuleRow({
  module,
  onOpen,
}: {
  module: Module;
  onOpen: (section: ModuleSection) => void;
}) {
  const { t } = useT();
  const status = moduleStatus(module);
  return (
    <div className="list-group-item" id={moduleCardId(module.id)}>
      <div className="row align-items-center g-2">
        <div className="col">
          <button
            type="button"
            className="btn btn-link p-0 fw-semibold text-reset"
            onClick={() => onOpen("overview")}
          >
            {module.name}
          </button>{" "}
          <StatusBadge tone={status.tone}>{status.label}</StatusBadge>
          {permissionRequest(module) && (
            <StatusBadge tone="yellow" className="ms-1"><T text="Asks for permissions" /></StatusBadge>
          )}
          {module.issues.length > 0 && (
            <StatusBadge tone="yellow" className="ms-1">
              {t("{count} problems", { count: module.issues.length })}
            </StatusBadge>
          )}
          <div className="text-secondary small">
            {moduleSubtitle(module)} · {t("supplies {what}", { what: suppliedSummary(module) })}
          </div>
        </div>
        <div className="col-auto btn-list">
          {isConfigurable(module) && (
            <Button variant="outline-secondary" size="sm" onClick={() => onOpen("settings")}>
              <T text="Settings" />
            </Button>
          )}
          <Button variant="outline-secondary" size="sm" onClick={() => onOpen("overview")}>
            <T text="Open" />
          </Button>
        </div>
      </div>
    </div>
  );
}

/** One entry in the bundled catalog: what it is, what installing it grants,
 * and the button that does both. What else it brings (downloads, tables,
 * services, webhooks) is folded under Details.
 *
 * The grant sentence stays in view: it is the reason a single click is allowed
 * to grant a permission at all. A package cannot grant itself one — that is
 * the whole permission model — but an admin can, and an admin who pressed a
 * button with "installing lets it connect to any host" written beside it has.
 */
function BundledCard({
  entry,
  busy,
  blocked,
  onInstall,
}: {
  entry: BundledModule;
  busy: string | null;
  blocked: string | null;
  onInstall: () => void;
}) {
  const [details, setDetails] = useState(false);
  const downloads = installsSentence(entry);
  const grant = grantSentence(entry);
  const danger = unsafeSentence(entry);
  const hasDetails =
    entry.supplies.length > 0 ||
    !!downloads ||
    entry.tables.length > 0 ||
    entry.services.length > 0 ||
    entry.webhooks.length > 0 ||
    entry.page_scripts.length > 0;
  return (
    <div className="col-md-6 col-xl-4">
      <div className="card h-100" id={bundledCardId(entry.id)}>
        <div className="card-body">
          <h4 className="card-title mb-1">
            {entry.title}{" "}
            {entry.unsafe && <StatusBadge tone="red"><T text="Unsafe" /></StatusBadge>}
          </h4>
          <div className="text-secondary small mb-2">{bundledSubtitle(entry)}</div>
          <p className="mb-2">{entry.description}</p>
          {grant && <div className="text-secondary mb-1">{grant}</div>}
          {danger && <div className="text-danger mb-1">{danger}</div>}
          {blocked && <div className="text-secondary mb-1">{blocked}</div>}
          {hasDetails && (
            <Button
              variant="link"
              size="sm"
              className="px-0"
              aria-expanded={details}
              onClick={() => setDetails((open) => !open)}
            >
              {details ? <IconChevronDown className="icon-2 me-1" /> : <IconChevronRight className="icon-2 me-1" />}
              <T text="Details" />
            </Button>
          )}
          {details && (
            <div className="mt-1">
              {entry.supplies.length > 0 && (
                <ul className="text-secondary mb-2">
                  {entry.supplies.map((line) => (
                    <li key={line}>{line}</li>
                  ))}
                </ul>
              )}
              {downloads && <div className="text-secondary mb-1">{downloads}</div>}
              {entry.tables.length > 0 && (
                <div className="text-secondary mb-1">
                  <T text="Installing creates the tables" />{" "}
                  <CodeList items={entry.tables} />. <T text="Uninstalling keeps them." />
                </div>
              )}
              {entry.services.length > 0 && (
                <div className="text-secondary mb-1">
                  <T text="Runs in the background and writes to its own tables" /> (
                  <CodeList items={entry.services} />
                  ).
                </div>
              )}
              {entry.webhooks.length > 0 && (
                <div className="text-secondary mb-1">
                  <T text="Receives webhooks at" />{" "}
                  <CodeList items={entry.webhooks.map((webhook) => webhookUrl(webhook.path))} />.
                </div>
              )}
              {entry.page_scripts.length > 0 && (
                <div className="text-secondary mb-1">
                  <T text="Supplies scripts for an application's pages, which run only where an admin switches them on" /> (
                  <CodeList items={entry.page_scripts} />
                  ).
                </div>
              )}
            </div>
          )}
        </div>
        <div className="card-footer">
          <Button
            size="sm"
            disabled={!!busy || blocked !== null}
            title={blocked ?? undefined}
            onClick={onInstall}
          >
            {busy === `Installing ${entry.id}…` ? "Installing…" : "Install"}
          </Button>
        </div>
      </div>
    </div>
  );
}

/** Names in code type, separated by commas. */
function CodeList({ items }: { items: string[] }) {
  return (
    <>
      {items.map((item, i) => (
        <span key={item}>
          {i > 0 && ", "}
          <code>{item}</code>
        </span>
      ))}
    </>
  );
}

/** One entry of what a module supplies: its name, and a line under it. */
type SuppliedItem = { key: string; name: ReactNode; detail?: ReactNode };

/** One kind of thing a module supplies: a heading with the count, the
 * entries (the first few, and the rest on request), and the sentence that
 * says what they are for. */
type SuppliedKind = { title: string; note?: ReactNode; items: SuppliedItem[] };

/** The element id of one kind on a module's overview, which its count at the
 * top scrolls to. */
const kindId = (module: string, title: string) =>
  `module-${module}-supplies-${title.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;

function SuppliedGroup({ id, kind }: { id: string; kind: SuppliedKind }) {
  const { t } = useT();
  const [all, setAll] = useState(false);
  const visible = all ? kind.items : kind.items.slice(0, OVERVIEW_LIMIT);
  return (
    <div className="col-md-6" id={id}>
      <div className="fw-semibold">
        {kind.title} <span className="badge bg-secondary-lt ms-1">{kind.items.length}</span>
      </div>
      {kind.note && <div className="text-secondary small mb-2">{kind.note}</div>}
      <ul className="list-unstyled mb-1">
        {visible.map((item) => (
          <li key={item.key} className="mb-1">
            <div>{item.name}</div>
            {item.detail && <div className="text-secondary small">{item.detail}</div>}
          </li>
        ))}
      </ul>
      {kind.items.length > OVERVIEW_LIMIT && (
        <Button variant="link" size="sm" className="px-0" onClick={() => setAll((showing) => !showing)}>
          {all ? t("Show fewer") : t("Show all {count}", { count: kind.items.length })}
        </Button>
      )}
    </div>
  );
}

/** One installed module's page: its header (state, Reinstall, Remove), what
 * needs the admin, and three parts — what it supplies, its settings, and what
 * it may reach. */
function ModuleDetail({
  module,
  entry,
  section,
  expanded,
  busy,
  onSection,
  onBack,
  onDirty,
  onRemove,
  onReinstall,
  onConfigure,
  onGrant,
  onReviewRequest,
}: {
  module: Module;
  /** The catalog entry it was installed from, which makes Reinstall possible. */
  entry: BundledModule | null;
  section: ModuleSection;
  /** A search led to its settings: open every fold. */
  expanded: boolean;
  busy: string | null;
  onSection: (section: ModuleSection) => void;
  onBack: () => void;
  /** Told whether its settings have changes not applied. */
  onDirty: (dirty: boolean) => void;
  onRemove: () => void;
  onReinstall: (entry: BundledModule) => void;
  onConfigure: (values: Record<string, string>) => void;
  onGrant: (permissions: ModulePermissionSet) => void;
  onReviewRequest: () => void;
}) {
  const { t } = useT();
  const status = moduleStatus(module);
  const spec = module.config_spec as FieldSpec[];
  const storedConfig = configValues(module);
  const [values, setValues] = useState<Record<string, string>>(() =>
    initialValues(spec, storedConfig),
  );
  // When what is stored changes — Apply landed — the form shows it, as stored.
  // Keyed on the stored text, so reloading the list for another module's sake
  // leaves an edit here alone.
  const storedKey = JSON.stringify(storedConfig);
  useEffect(() => {
    setValues(initialValues(spec, storedConfig));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [storedKey]);
  // Whether this page's Apply is the save in flight, for its spinner.
  const [applying, setApplying] = useState(false);
  useEffect(() => {
    if (!busy) setApplying(false);
  }, [busy]);
  const dirty = unsavedNames(spec, storedConfig, values).length > 0;
  const formId = `module-${module.id}-settings`;
  const configurable = isConfigurable(module);
  const request = permissionRequest(module);
  const reinstalling = entry !== null && busy === `Installing ${entry.id}…`;

  const sections: [ModuleSection, string][] = [
    ["overview", t("Overview")],
    ...(configurable ? [["settings", t("Settings")] as [ModuleSection, string]] : []),
    ["permissions", t("Permissions")],
  ];
  const current = section === "settings" && !configurable ? "overview" : section;

  useEffect(() => {
    onDirty(dirty);
    return () => onDirty(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dirty]);

  /** Leaving with settings not applied asks first: they would be lost. */
  const back = () => {
    if (dirty && !window.confirm(t("Leave without applying your changes to the settings?"))) return;
    onBack();
  };

  return (
    <>
      <Button variant="link" className="px-0 mb-2" onClick={back}>
        <IconArrowLeft className="icon-2 me-1" />
        <T text="All modules" />
      </Button>
      <div className="card" id={moduleCardId(module.id)}>
        <div className="card-header">
          <div>
            <h3 className="card-title">
              {module.name} <StatusBadge tone={status.tone}>{status.label}</StatusBadge>
            </h3>
            <div className="text-secondary">{moduleSubtitle(module)}</div>
          </div>
          <div className="card-actions btn-list">
            {/* A module's settings are saved as one: the module reads them
                together, and each save reloads it. */}
            {current === "settings" && (
              <ApplyButton dirty={dirty} busy={!!busy} applying={applying} form={formId} />
            )}
            {/* A bundled module is upgraded by the release it ships in, so
                after a Saltcorn upgrade the copy on disk is newer than the one
                installed — and reinstalling is the whole of that upgrade. */}
            {entry && (
              <Button
                variant="outline-secondary"
                size="sm"
                disabled={!!busy || dirty}
                title={t("Reinstalling takes the version in this release, keeping its settings and permissions.")}
                onClick={() => onReinstall(entry)}
              >
                {reinstalling ? t("Reinstalling…") : t("Reinstall")}
              </Button>
            )}
            <Button variant="outline-danger" size="sm" disabled={!!busy} onClick={onRemove}>
              <T text="Remove" />
            </Button>
          </div>
        </div>
        <div className="card-body">
          {request && (
            <Alert variant="warning" className="d-flex align-items-center justify-content-between gap-3">
              <AlertBody>
                <T text="This module asks for permissions it has not been granted. Until they are approved it may fail to do what it is for." />
              </AlertBody>
              <Button variant="warning" size="sm" disabled={!!busy} onClick={onReviewRequest}>
                <T text="Review" />
              </Button>
            </Alert>
          )}
          {module.issues.length > 0 && (
            <Alert variant="warning">
              <AlertBody>
                <ul className="mb-0">
                  {module.issues.map((issue) => (
                    <li key={issue}>{issue}</li>
                  ))}
                </ul>
              </AlertBody>
            </Alert>
          )}

          <ul className="nav nav-underline mb-3" role="tablist">
            {sections.map(([id, label]) => (
              <li className="nav-item" key={id} role="presentation">
                <button
                  type="button"
                  className={`nav-link${current === id ? " active" : ""}`}
                  role="tab"
                  aria-selected={current === id}
                  onClick={() => onSection(id)}
                >
                  {label}
                  {id === "settings" && dirty && <span className="badge bg-primary ms-1" title={t("Not applied")} />}
                </button>
              </li>
            ))}
          </ul>

          {current === "overview" && <ModuleOverview module={module} />}
          {current === "settings" && (
            <form
              id={formId}
              onSubmit={(e) => {
                e.preventDefault();
                if (!dirty || busy) return;
                setApplying(true);
                onConfigure(values);
              }}
            >
              <ModuleSettings
                id={moduleSettingsId(module.id)}
                module={module}
                spec={spec}
                values={values}
                expanded={expanded}
                onChange={(name, value) => setValues((now) => ({ ...now, [name]: value }))}
              />
            </form>
          )}
          {current === "permissions" &&
            (hasPermissions(module) ? (
              <>
                <div className="text-secondary">{permissionSummary(modulePermissions(module))}</div>
                <PermissionsForm
                  module={module}
                  busy={!!busy}
                  permissions={modulePermissions(module)}
                  onGrant={onGrant}
                />
              </>
            ) : (
              // What this module may reach: for Python there is no allow-list
              // (§10), and the sentence is the whole of what this screen can
              // say — said where the other language's form is, rather than left
              // to be inferred from a missing one.
              <>
                <Alert variant="warning" className="mb-2">
                  <AlertBody>{NO_SANDBOX}</AlertBody>
                </Alert>
                <div className="text-secondary">{PYTHON_RELOAD}</div>
              </>
            ))}
        </div>
      </div>
    </>
  );
}

/** A module's settings, a fold per heading (v1's `section_header`): the first
 * open, the others closed, and every one open when a search led here. A fold
 * whose settings are all hidden by their conditions is not shown. */
function ModuleSettings({
  id,
  module,
  spec,
  values,
  expanded,
  onChange,
}: {
  id: string;
  module: Module;
  expanded: boolean;
  spec: FieldSpec[];
  values: Record<string, string>;
  onChange: (name: string, value: string) => void;
}) {
  const groups = settingGroups(spec).filter((group) =>
    group.fields.some((field) => isShown(field, spec, values)),
  );
  // Searched for: every fold open, since the match may be in any.
  const [open, setOpen] = useState<Set<string>>(
    () => new Set((expanded ? groups : groups.slice(0, 1)).map((g) => g.key)),
  );
  const toggle = (key: string) =>
    setOpen((now) => {
      const next = new Set(now);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  if (groups.length <= 1) {
    return (
      <div id={id}>
        <SettingsFields spec={spec} values={values} idPrefix={`module-${module.id}`} onChange={onChange} />
      </div>
    );
  }
  return (
    <div id={id}>
      {groups.map((group) => {
        const showing = open.has(group.key);
        return (
          <div className="card mb-2" key={group.key}>
            <button
              type="button"
              className="card-header btn text-start w-100 border-0"
              aria-expanded={showing}
              onClick={() => toggle(group.key)}
            >
              {showing ? <IconChevronDown className="icon-2 me-2" /> : <IconChevronRight className="icon-2 me-2" />}
              <span className="fw-semibold">{group.label ?? module.name}</span>
            </button>
            {showing && (
              <div className="card-body">
                <SettingsFields
                  spec={group.fields}
                  conditionSpec={spec}
                  values={values}
                  idPrefix={`module-${module.id}`}
                  onChange={onChange}
                />
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** How a target's requirement reads: an operating system by its usual name,
 * a program or a variable as it is spelled. */
function needName(need: string): string {
  return ({ macos: "macOS", linux: "Linux", windows: "Windows" } as Record<string, string>)[need] ?? need;
}

/** A module's overview: what it is for, in its own words, and what it
 * supplies as a line of counts; then each kind's entries, sorted into three areas — automation, data and applications —
 * each a card with a group per kind. */
function ModuleOverview({ module }: { module: Module }) {
  const { t } = useT();
  const census = unsupportedSentence(module);
  const described = (name: string, description?: string | null): SuppliedItem => ({
    key: name,
    name: <code>{name}</code>,
    detail: description || undefined,
  });
  const names = (list: string[]): SuppliedItem[] => list.map((name) => described(name));
  /** A name with the label the module gives it, when it gives one. */
  const labelled = (name: string, label?: string | null): ReactNode =>
    label && label !== name ? (
      <>
        <span className="fw-medium">{label}</span> <code className="ms-1">{name}</code>
      </>
    ) : (
      <code>{name}</code>
    );

  const areas: { title: string; subtitle: string; kinds: SuppliedKind[] }[] = [
    {
      title: t("Automation"),
      subtitle: t("For triggers, workflows and code."),
      kinds: [
        {
          title: t("Actions"),
          items: module.actions.map((action) => described(action.name, action.description)),
        },
        {
          title: t("Functions"),
          note: (
            <>
              <T text="A code body calls these with" /> <code>await</code><T text=", including the ones this module wrote synchronously; a formula calls them by name, and the call is resolved before the formula runs." />
            </>
          ),
          items: module.functions.map((fn) => ({
            key: fn.name,
            name: (
              <code>
                {fn.name}({fn.arguments.map((argument) => argument.name).join(", ")})
              </code>
            ),
            detail: fn.description || undefined,
          })),
        },
        {
          title: t("Services"),
          note: <T text="Runs in the background and writes to its own tables. A service that fails is restarted, waiting longer each time." />,
          items: module.services.map((service) => {
            const state = serviceState(service, t);
            return {
              key: service.name,
              name: (
                <>
                  <code>{service.name}</code> <StatusBadge tone={state.tone}>{state.label}</StatusBadge>
                </>
              ),
              detail:
                service.description || state.detail ? (
                  <>
                    {service.description}
                    {state.detail && <div>{state.detail}</div>}
                  </>
                ) : undefined,
            };
          }),
        },
        {
          title: t("Receives webhooks at"),
          note: <T text="Give this address to the service that sends the events. It answers on this host, with no sign-in: the module checks each request itself." />,
          items: module.webhooks.map((webhook) => ({
            key: webhook.name,
            name: <WebhookUrl path={webhook.path} />,
            detail: webhook.description || undefined,
          })),
        },
        {
          title: t("Serves"),
          note: <T text="Served on this host, as whoever calls: signed in here, or with an API token." />,
          items: module.routes.map((route) => ({
            key: `${route.method} ${route.url}`,
            name: (
              <>
                <span className="text-secondary">{route.method}</span> <WebhookUrl path={route.path} />
              </>
            ),
          })),
        },
      ],
    },
    {
      title: t("Data"),
      subtitle: t("Tables it brings, reads or connects to."),
      kinds: [
        {
          title: t("Tables"),
          note: <T text="Created by the module and kept after uninstall. You can add fields, edit rows and add triggers, but not delete the module's fields while it's installed." />,
          items: (module.table_details ?? []).map((table) => ({
            key: table.name,
            name: labelled(table.name, table.label),
            detail: table.description || undefined,
          })),
        },
        {
          title: t("Reads"),
          note: <T text="Tables of yours that its settings name. Its background services and webhooks may read them, and never write them." />,
          items: names(module.reads),
        },
        {
          title: t("Table providers"),
          note: <T text="Create a table from one under Data → Tables → New table. Saltcorn reads its rows; it does not write them." />,
          items: names(module.table_providers),
        },
        { title: t("Stream providers"), items: names(module.stream_providers) },
        { title: t("Model providers"), items: names(module.model_providers) },
      ],
    },
    {
      title: t("Applications"),
      subtitle: t("What it adds to applications, their pages and their agents."),
      kinds: [
        {
          title: t("Frameworks"),
          note: <T text="Picked when an application is created." />,
          items: (module.frameworks ?? []).map((framework) => ({
            key: framework.name,
            name: labelled(framework.name, framework.label),
            detail: framework.description || undefined,
          })),
        },
        {
          title: t("Build targets"),
          note: <T text="Builds beside the web bundle, started from an application's links in the sidebar; the file lands in its file store." />,
          items: (module.frameworks ?? []).flatMap((framework) =>
            framework.targets.map((target) => ({
              key: `${framework.name}/${target.name}`,
              name: labelled(target.name, target.label),
              detail:
                target.needs.length > 0
                  ? t("{framework} · needs {needs}", {
                      framework: framework.label,
                      needs: target.needs.map(needName).join(", "),
                    })
                  : framework.label,
            })),
          ),
        },
        {
          title: t("Screens"),
          items: (module.admin_screens ?? []).map((screen) => ({
            key: `${screen.scope}/${screen.name}`,
            name:
              screen.scope === "admin" ? (
                <a href={`#${moduleScreenPath(null, screen.segment, screen.name)}`}>{screen.label}</a>
              ) : (
                screen.label
              ),
            detail:
              screen.scope === "admin"
                ? screen.description || undefined
                : screen.frameworks.length > 0
                  ? t("In the sidebar of {frameworks} applications.", { frameworks: screen.frameworks.join(", ") })
                  : t("In every application's sidebar."),
          })),
        },
        {
          title: t("Application settings"),
          note: <T text="Shown on an application's settings." />,
          items: module.application_settings.map((setting) => ({
            key: setting.name,
            name: setting.label,
            detail: setting.description || undefined,
          })),
        },
        {
          title: t("Page scripts"),
          note: <T text="Added to every page of an application whose Security tab switches it on, and nowhere else." />,
          items: module.page_scripts.map((script) => ({
            key: script.key,
            name: <code>{script.name}</code>,
            detail: script.description || undefined,
          })),
        },
        {
          title: t("View patterns"),
          note: <T text="A Saltcorn UI application offers these under Views → New view, beside Saltcorn 1's own." />,
          items: names(module.view_patterns),
        },
        {
          title: t("Agent traits"),
          note: <T text="Offered when an agent's traits are picked." />,
          items: (module.agent_trait_details ?? []).map((trait) => ({
            key: trait.name,
            name: labelled(trait.name, trait.label),
            detail: trait.description || undefined,
          })),
        },
      ],
    },
  ]
    .map((area) => ({ ...area, kinds: area.kinds.filter((kind) => kind.items.length > 0) }))
    .filter((area) => area.kinds.length > 0);

  const description = module.description?.trim() || null;
  const kinds = areas.flatMap((area) => area.kinds);

  /** Bring a kind's list into view, and flash it so the eye finds it. */
  const jump = (title: string) => {
    const el = document.getElementById(kindId(module.id, title));
    if (!el) return;
    el.scrollIntoView({ behavior: "smooth", block: "center" });
    flash(el);
  };

  return (
    <>
      {/* What it is for in its own words, then what it supplies in one line
          of counts: each opens its list below, where every entry is described. */}
      {description && <p className="fs-3 mb-3">{description}</p>}
      {kinds.length > 0 && (
        <div className="d-flex flex-wrap align-items-center gap-2 mb-4">
          <span className="text-secondary"><T text="Supplies" /></span>
          {kinds.map((kind) => (
            <button
              type="button"
              key={kind.title}
              className="btn btn-sm btn-outline-secondary"
              onClick={() => jump(kind.title)}
            >
              {kind.title} <span className="badge bg-secondary-lt ms-1">{kind.items.length}</span>
            </button>
          ))}
        </div>
      )}
      {areas.length === 0 ? (
        <div className="text-secondary mb-2">
          <T text="This version of Saltcorn doesn't use anything from this module." />
        </div>
      ) : (
        areas.map((area) => (
          <div className="card card-sm mb-3" key={area.title}>
            <div className="card-header">
              <div>
                <h4 className="card-title mb-0">{area.title}</h4>
                <div className="text-secondary small">{area.subtitle}</div>
              </div>
            </div>
            <div className="card-body">
              <div className="row g-4">
                {area.kinds.map((kind) => (
                  <SuppliedGroup key={kind.title} id={kindId(module.id, kind.title)} kind={kind} />
                ))}
              </div>
            </div>
          </div>
        ))
      )}
      {census && <div className="text-secondary">{census}</div>}
    </>
  );
}

/** A webhook's full URL: its path on this host, which is the admin host —
 * where webhooks are served (TODO-payments P1.2). */
function webhookUrl(path: string): string {
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  return `${origin}${path}`;
}

/** A webhook's URL with a button that copies it, since it is pasted into
 * another service's settings. */
function WebhookUrl({ path }: { path: string }) {
  const [copied, setCopied] = useState(false);
  const url = webhookUrl(path);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
    } catch {
      // The address is on screen and selectable, which is the fallback.
      setCopied(false);
    }
  };
  return (
    <>
      <code>{url}</code>{" "}
      <Button size="sm" variant="outline-secondary" className="py-0" onClick={copy}>
        {copied ? <T text="Copied" /> : <T text="Copy" />}
      </Button>
    </>
  );
}

/** What a module asked for itself, asked of the admin: the request in the
 * permission screen's words, and Approve or Reject. Closing it answers nothing —
 * the card keeps a Review button until somebody does. */
function PermissionRequestDialog({
  module,
  busy,
  onClose,
  onAnswer,
}: {
  module: Module | null;
  busy: boolean;
  onClose: () => void;
  onAnswer: (module: Module, approve: boolean) => void;
}) {
  const request = module ? permissionRequest(module) : null;
  return (
    <Modal show={module !== null && request !== null} onHide={onClose}>
      {module && request && (
        <>
          <Modal.Header closeButton>
            <Modal.Title className="h4">
              <T text="{name} asks for permissions" values={{ name: <code>{module.name}</code> }} />
            </Modal.Title>
          </Modal.Header>
          <Modal.Body>
            <p>
              <T text="The module asks to be allowed to do the following. Nothing is granted until you approve." />
            </p>
            <ul>
              {request.sentences.map((sentence) => (
                <li key={sentence}>{sentence}</li>
              ))}
            </ul>
            {request.anyHost && (
              <Alert variant="warning">
                <AlertBody>
                  <T text="Any host: the module chooses where it connects after it is installed, for example from an address typed into its settings or a table." />
                </AlertBody>
              </Alert>
            )}
            <p className="text-secondary mb-0">
              <T text="Approving adds these to what the module already has. Rejecting keeps what it has. Either way you can change its permissions on its card later." />
            </p>
          </Modal.Body>
          <Modal.Footer>
            <Button variant="outline-secondary" disabled={busy} onClick={() => onAnswer(module, false)}>
              <T text="Reject" />
            </Button>
            <Button variant="primary" disabled={busy} onClick={() => onAnswer(module, true)}>
              <T text="Approve" />
            </Button>
          </Modal.Footer>
        </>
      )}
    </Modal>
  );
}

/** What one module's worker may reach, edited.
 *
 * Four textareas, one entry per line, because the entries are hosts and absolute
 * paths and both may contain a comma. The sentence about `npm install` is here
 * rather than only at the top of the tab, and it is here **because** this form
 * exists: a screen that grants permissions invites the reading that installing
 * one is sandboxed too, and it is not.
 */
function PermissionsForm({
  module,
  busy,
  permissions,
  onGrant,
}: {
  module: Module;
  busy: boolean;
  permissions: ModulePermissionSet;
  onGrant: (permissions: ModulePermissionSet) => void;
}) {
  const [text, setText] = useState<Record<string, string>>(() =>
    Object.fromEntries(
      PERMISSION_KINDS.map(({ key }) => [key, permissionText(permissions[key])]),
    ),
  );
  // The schema grant (TODO ST1.1): three switches and the prefix they reach.
  // All three off is no grant, whatever the prefix says.
  const [schema, setSchema] = useState<SchemaGrant>(
    () =>
      permissions.schema ?? { create: false, edit: false, drop: false, prefix: DEFAULT_SCHEMA_PREFIX },
  );
  const edited: ModulePermissionSet = {
    net: parsePermissionText(text.net ?? ""),
    read: parsePermissionText(text.read ?? ""),
    write: parsePermissionText(text.write ?? ""),
    env: parsePermissionText(text.env ?? ""),
    roles: parsePermissionText(text.roles ?? ""),
    agents: parsePermissionText(text.agents ?? ""),
    apps: parsePermissionText(text.apps ?? ""),
  };
  if (schema.create || schema.edit || schema.drop) {
    edited.schema = { ...schema, prefix: schema.prefix.trim() };
  }
  const problems = permissionProblems(edited);
  const switches: [keyof Omit<SchemaGrant, "prefix">, string][] = [
    ["create", "Create tables"],
    ["edit", "Change tables and their fields"],
    ["drop", "Drop tables and fields"],
  ];

  return (
    <form
      className="mt-3"
      onSubmit={(e) => {
        e.preventDefault();
        onGrant(edited);
      }}
    >
      <p className="text-secondary">
        <T text="A module can reach only what's granted here: hosts, files, environment variables. With permissions unlike the others', it runs on its own worker." />{" "}
        <T
          text="{installing} a module is not sandboxed: {npm} and the package’s own install scripts run as this server, before any of this applies."
          values={{
            installing: (
              <strong>
                <T text="Installing" />
              </strong>
            ),
            npm: <code>npm install</code>,
          }}
        />
      </p>
      {PERMISSION_KINDS.map((kind) => (
        <Form.Group className="mb-2" controlId={`module-${module.id}-${kind.key}`} key={kind.key}>
          <Form.Label>{kind.label}</Form.Label>
          <Form.Control
            as="textarea"
            rows={2}
            value={text[kind.key] ?? ""}
            placeholder={kind.placeholder}
            onChange={(e) => setText((current) => ({ ...current, [kind.key]: e.target.value }))}
          />
          <Form.Text className="text-secondary">{kind.help}</Form.Text>
        </Form.Group>
      ))}
      <fieldset className="mb-2">
        <Form.Label as="legend" className="fs-6">
          Tables it may change
        </Form.Label>
        {switches.map(([key, label]) => (
          <Form.Check
            key={key}
            type="checkbox"
            id={`module-${module.id}-schema-${key}`}
            label={label}
            checked={schema[key]}
            onChange={(e) => setSchema((current) => ({ ...current, [key]: e.target.checked }))}
          />
        ))}
        <Form.Group className="mt-1" controlId={`module-${module.id}-schema-prefix`}>
          <Form.Label>Only tables whose names start with</Form.Label>
          <Form.Control
            value={schema.prefix}
            placeholder={DEFAULT_SCHEMA_PREFIX}
            onChange={(e) => setSchema((current) => ({ ...current, prefix: e.target.value }))}
          />
        </Form.Group>
        <Form.Text className="text-secondary">
          Schema edits the module's actions may make for an application's code, checked by the
          server: only on tables whose names start with this prefix, never on this server's own
          tables. Which user may change which table is the application's to check.
        </Form.Text>
      </fieldset>
      {problems.length > 0 && (
        <Alert variant="warning">
          <AlertBody>
            <ul className="mb-0">
              {problems.map((problem) => (
                <li key={problem}>{problem}</li>
              ))}
            </ul>
          </AlertBody>
        </Alert>
      )}
      <Button type="submit" size="sm" disabled={busy || problems.length > 0}>
        <T text="Save permissions" />
      </Button>
    </form>
  );
}
