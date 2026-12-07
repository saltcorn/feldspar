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

import { useCallback, useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";

import { api, errorMessage } from "../api";
import { ApplyButton } from "../ApplyButton";
import { AlertBody, StatusBadge } from "../layout";
import {
  ALL_TOOLCHAINS,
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
import { SettingsFields, buildConfig, initialValues, type FieldSpec } from "../settings";
import { unsavedNames } from "../settingsSaving";
import { T, useT } from "../i18n";
import type { PanelHeading } from "../panelHeading";
import { moduleScreenPath } from "../moduleScreens";

/** The element ids of a module's card and of a bundled module's, which a
 * Settings search result scrolls to. */
export const moduleCardId = (id: string) => `module-card-${id}`;
export const bundledCardId = (id: string) => `bundled-module-${id}`;

const INSTALL_HEADING: PanelHeading = { title: (t) => t("Install a module") };
const BUNDLED_HEADING: PanelHeading = { title: (t) => t("Bundled modules") };

/** The Modules tab's own panels (`panelHeading.ts`); the modules themselves are
 * found one by one (`modulePlaces` in `Settings.tsx`). */
export const MODULES_TAB_HEADINGS: PanelHeading[] = [INSTALL_HEADING, BUNDLED_HEADING];

export function ModulesTab() {
  const { t } = useT();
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
          : `${module.name}'s permission request rejected. Grant permissions on its card when it needs them.`,
      );
      await load();
    } catch (e) {
      setError(errorMessage(e, "The module's permissions could not be saved."));
    } finally {
      setBusy(null);
    }
  };

  const blocked = installBlocked(form, tools);

  return (
    <>
      {error && (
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

      <div className="card mb-3">
        <div className="card-header">
          <h3 className="card-title">{INSTALL_HEADING.title(t)}</h3>
          <div className="card-actions">
            <Button variant="outline-secondary" size="sm" disabled={!!busy} onClick={() => void reload()}>
              <T text="Reload modules" />
            </Button>
          </div>
        </div>
        <div className="card-body">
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
            />{" "}
          </p>
          <div className="row g-2 align-items-end">
            <div className="col-md-3">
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
            <div className="col-md-7">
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
            <div className="col-md-2">
              <Button
                className="w-100"
                disabled={!!busy || blocked !== null}
                title={blocked ?? undefined}
                onClick={() => void install()}
              >
                {busy === "Installing…" ? "Installing…" : "Install"}
              </Button>
            </div>
          </div>
          {blocked && <div className="text-secondary mt-2">{blocked}</div>}
          {/* Which toolchain this server actually has, said before an admin
              types a name rather than by a failed install — and both languages'
              at once, because a server with one and not the other is ordinary. */}
          <div className="text-secondary mt-2">{toolchainSentence(tools)}</div>
        </div>
      </div>

      {bundled.length > 0 && (
        <div className="card mb-3">
          <div className="card-header">
            <h3 className="card-title">{BUNDLED_HEADING.title(t)}</h3>
          </div>
          <div className="card-body">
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
            <div className="row g-3">
              {bundled.map((entry) => (
                <BundledCard
                  key={entry.id}
                  entry={entry}
                  busy={busy}
                  blocked={bundledBlocked(entry, tools)}
                  onInstall={() => void installBundled(entry)}
                />
              ))}
            </div>
          </div>
        </div>
      )}

      {modules === null ? (
        <div className="text-secondary"><T text="Loading…" /></div>
      ) : modules.length === 0 ? (
        <div className="card">
          <div className="card-body text-secondary">
            <T text="No modules are installed. Try" /> <code>@saltcorn/mqtt</code><T text=", which supplies an action that publishes a row to an MQTT broker." />
          </div>
        </div>
      ) : (
        modules.map((module) => (
          <ModuleCard
            key={module.id}
            module={module}
            busy={!!busy}
            onRemove={() => void remove(module)}
            onConfigure={(values) => void configure(module, values)}
            onGrant={(permissions) => void grant(module, permissions)}
            onReviewRequest={() => setAsking(module)}
          />
        ))
      )}
      <PermissionRequestDialog
        module={asking}
        busy={!!busy}
        onClose={() => setAsking(null)}
        onAnswer={(module, approve) => void answerRequest(module, approve)}
      />
    </>
  );
}

/** One entry in the bundled catalog: what it is, what installing it downloads,
 * what installing it grants, and the button that does all three.
 *
 * The two sentences under the list are the reason a single click is allowed to
 * grant a permission at all. A package cannot grant itself one — that is the
 * whole permission model — but an admin can, and an admin who pressed a button
 * with "installing lets it connect to any host" written beside it has.
 */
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
  const downloads = installsSentence(entry);
  const grant = grantSentence(entry);
  const danger = unsafeSentence(entry);
  return (
    <div className="col-md-6">
      <div className="card h-100" id={bundledCardId(entry.id)}>
        <div className="card-body">
          <h4 className="card-title mb-1">
            {entry.title}{" "}
            {entry.installed && <StatusBadge tone="green"><T text="Installed" /></StatusBadge>}
            {entry.unsafe && <StatusBadge tone="red"><T text="Unsafe" /></StatusBadge>}
          </h4>
          <div className="text-secondary mb-2">{bundledSubtitle(entry)}</div>
          <p className="mb-2">{entry.description}</p>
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
              {entry.tables.map((table, i) => (
                <span key={table}>
                  {i > 0 && ", "}
                  <code>{table}</code>
                </span>
              ))}
              . <T text="Uninstalling keeps them." />
            </div>
          )}
          {entry.services.length > 0 && (
            <div className="text-secondary mb-1">
              <T text="Runs in the background and writes to its own tables" /> (
              {entry.services.map((service, i) => (
                <span key={service}>
                  {i > 0 && ", "}
                  <code>{service}</code>
                </span>
              ))}
              ).
            </div>
          )}
          {entry.webhooks.length > 0 && (
            <div className="text-secondary mb-1">
              <T text="Receives webhooks at" />{" "}
              {entry.webhooks.map((webhook, i) => (
                <span key={webhook.name}>
                  {i > 0 && ", "}
                  <code>{webhookUrl(webhook.path)}</code>
                </span>
              ))}
              .
            </div>
          )}
          {entry.page_scripts.length > 0 && (
            <div className="text-secondary mb-1">
              <T text="Supplies scripts for an application's pages, which run only where an admin switches them on" /> (
              {entry.page_scripts.map((name, i) => (
                <span key={name}>
                  {i > 0 && ", "}
                  <code>{name}</code>
                </span>
              ))}
              ).
            </div>
          )}
          {grant && <div className="text-secondary mb-1">{grant}</div>}
          {danger && <div className="text-danger mb-1">{danger}</div>}
          {blocked && <div className="text-secondary mb-1">{blocked}</div>}
        </div>
        <div className="card-footer">
          {/* Installed is **Reinstall**, not a disabled button. A bundled module
              is upgraded by the release it ships in, so after a Saltcorn upgrade
              the copy on disk is newer than the one installed — and reinstalling
              is the whole of that upgrade. A card that went grey when installed
              would leave no way to do it. */}
          <Button
            size="sm"
            variant={entry.installed ? "outline-secondary" : "primary"}
            disabled={!!busy || blocked !== null}
            title={blocked ?? undefined}
            onClick={onInstall}
          >
            {busy === `Installing ${entry.id}…`
              ? entry.installed
                ? "Reinstalling…"
                : "Installing…"
              : entry.installed
                ? "Reinstall"
                : "Install"}
          </Button>
          {entry.installed && (
            <span className="text-secondary ms-2">
              <T text="Reinstalling takes the version in this release, keeping its settings and permissions." />
            </span>
          )}
        </div>
      </div>
    </div>
  );
}

/** One installed module: what it supplies, what is wrong with it, and its own
 * settings. */
function ModuleCard({
  module,
  busy,
  onRemove,
  onConfigure,
  onGrant,
  onReviewRequest,
}: {
  module: Module;
  busy: boolean;
  onRemove: () => void;
  onConfigure: (values: Record<string, string>) => void;
  onGrant: (permissions: ModulePermissionSet) => void;
  onReviewRequest: () => void;
}) {
  const { t } = useT();
  const status = moduleStatus(module);
  const census = unsupportedSentence(module);
  const spec = module.config_spec as FieldSpec[];
  const storedConfig = configValues(module);
  const [values, setValues] = useState<Record<string, string>>(() =>
    initialValues(spec, storedConfig),
  );
  // When what is stored changes — this card's Apply landed — the form shows
  // it, as stored. Keyed on the stored text, so reloading the list for another
  // module's sake leaves an edit here alone.
  const storedKey = JSON.stringify(storedConfig);
  useEffect(() => {
    setValues(initialValues(spec, storedConfig));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [storedKey]);
  // Whether this card's Apply is the save in flight, for its spinner.
  const [applying, setApplying] = useState(false);
  useEffect(() => {
    if (!busy) setApplying(false);
  }, [busy]);
  const dirty = unsavedNames(spec, storedConfig, values).length > 0;
  const formId = `module-${module.id}-settings`;
  const [open, setOpen] = useState(false);
  const [showPermissions, setShowPermissions] = useState(false);
  const permissions = modulePermissions(module);
  const request = permissionRequest(module);

  return (
    <div className="card mb-3" id={moduleCardId(module.id)}>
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
          {open && isConfigurable(module) && (
            <ApplyButton dirty={dirty} busy={busy} applying={applying} form={formId} />
          )}
          {isConfigurable(module) && (
            <Button
              variant="outline-secondary"
              size="sm"
              onClick={() => setOpen((showing) => !showing)}
            >
              {open ? "Close settings" : "Settings"}
            </Button>
          )}
          {hasPermissions(module) && (
            <Button
              variant="outline-secondary"
              size="sm"
              onClick={() => setShowPermissions((showing) => !showing)}
            >
              {showPermissions ? "Close permissions" : "Permissions"}
            </Button>
          )}
          <Button variant="outline-danger" size="sm" disabled={busy} onClick={onRemove}>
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
            <Button variant="warning" size="sm" disabled={busy} onClick={onReviewRequest}>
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

        {module.actions.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Actions" /></div>
            <ul className="list-unstyled mb-2">
              {module.actions.map((action) => (
                <li key={action.name}>
                  <code>{action.name}</code>
                  {action.description && <span className="text-secondary"> — {action.description}</span>}
                </li>
              ))}
            </ul>
          </>
        )}

        {module.functions.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Functions" /></div>
            <ul className="list-unstyled mb-2">
              {module.functions.map((fn) => (
                <li key={fn.name}>
                  <code>
                    {fn.name}({fn.arguments.map((argument) => argument.name).join(", ")})
                  </code>
                  {fn.description && <span className="text-secondary"> — {fn.description}</span>}
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="A code body calls these with" /> <code>await</code><T text=", including the ones this module wrote synchronously; a formula calls them by name, and the call is resolved before the formula runs." />
            </div>
          </>
        )}

        {module.tables.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Tables" /></div>
            <ul className="list-unstyled mb-2">
              {module.tables.map((table) => (
                <li key={table}>
                  <code>{table}</code>
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Created by the module and kept after uninstall. You can add fields, edit rows and add triggers, but not delete the module's fields while it's installed." />
            </div>
          </>
        )}

        {module.reads.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Reads" /></div>
            <ul className="list-unstyled mb-2">
              {module.reads.map((table) => (
                <li key={table}>
                  <code>{table}</code>
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Tables of yours that its settings name. Its background services and webhooks may read them, and never write them." />
            </div>
          </>
        )}

        {module.services.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Services" /></div>
            <ul className="list-unstyled mb-2">
              {module.services.map((service) => {
                const state = serviceState(service, t);
                return (
                  <li key={service.name}>
                    <code>{service.name}</code>{" "}
                    <StatusBadge tone={state.tone}>{state.label}</StatusBadge>
                    {service.description && (
                      <span className="text-secondary"> — {service.description}</span>
                    )}
                    {state.detail && <div className="text-secondary small">{state.detail}</div>}
                  </li>
                );
              })}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Runs in the background and writes to its own tables. A service that fails is restarted, waiting longer each time." />
            </div>
          </>
        )}

        {module.webhooks.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Receives webhooks at" /></div>
            <ul className="list-unstyled mb-2">
              {module.webhooks.map((webhook) => (
                <li key={webhook.name}>
                  <WebhookUrl path={webhook.path} />
                  {webhook.description && (
                    <span className="text-secondary"> — {webhook.description}</span>
                  )}
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Give this address to the service that sends the events. It answers on this host, with no sign-in: the module checks each request itself." />
            </div>
          </>
        )}

        {module.page_scripts.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Page scripts" /></div>
            <ul className="list-unstyled mb-2">
              {module.page_scripts.map((script) => (
                <li key={script.key}>
                  <code>{script.name}</code>
                  {script.description && (
                    <span className="text-secondary"> — {script.description}</span>
                  )}
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Added to every page of an application whose Security tab switches it on, and nowhere else." />
            </div>
          </>
        )}

        {module.routes.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Serves" /></div>
            <ul className="list-unstyled mb-2">
              {module.routes.map((route) => (
                <li key={`${route.method} ${route.url}`}>
                  <span className="text-secondary">{route.method}</span>{" "}
                  <WebhookUrl path={route.path} />
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Served on this host, as whoever calls: signed in here, or with an API token." />
            </div>
          </>
        )}

        {(module.admin_screens ?? []).length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Screens" /></div>
            <ul className="list-unstyled mb-2">
              {module.admin_screens.map((screen) => (
                <li key={`${screen.scope}/${screen.name}`}>
                  {screen.scope === "admin" ? (
                    <a href={`#${moduleScreenPath(null, screen.segment, screen.name)}`}>
                      {screen.label}
                    </a>
                  ) : (
                    <>
                      {screen.label}{" "}
                      <span className="text-secondary">
                        {screen.frameworks.length > 0
                          ? t("(in the sidebar of {frameworks} applications)", {
                              frameworks: screen.frameworks.join(", "),
                            })
                          : t("(in every application's sidebar)")}
                      </span>
                    </>
                  )}
                </li>
              ))}
            </ul>
          </>
        )}

        {module.table_providers.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="Table providers" /></div>
            <ul className="list-unstyled mb-2">
              {module.table_providers.map((provider) => (
                <li key={provider}>
                  <code>{provider}</code>
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="Create a table from one under Data → Tables → New table. Saltcorn reads its rows; it does not write them." />
            </div>
          </>
        )}

        {module.view_patterns.length > 0 && (
          <>
            <div className="text-secondary mb-1"><T text="View patterns" /></div>
            <ul className="list-unstyled mb-2">
              {module.view_patterns.map((pattern) => (
                <li key={pattern}>
                  <code>{pattern}</code>
                </li>
              ))}
            </ul>
            <div className="text-secondary mb-2">
              <T text="A Saltcorn UI application offers these under Views → New view, beside Saltcorn 1's own." />
            </div>
          </>
        )}

        {census && <div className="text-secondary">{census}</div>}

        {/* What this module may reach. For JavaScript that is the allow-list and
            a form to change it; for Python there is no such thing (§10), and the
            sentence is the whole of what this screen can say — which is why it
            is said here, in the place the other language's summary is, rather
            than left to be inferred from a missing button. */}
        {hasPermissions(module) ? (
          <>
            <div className="text-secondary mt-2">{permissionSummary(permissions)}</div>
            {showPermissions && (
              <PermissionsForm
                module={module}
                busy={busy}
                permissions={permissions}
                onGrant={onGrant}
              />
            )}
          </>
        ) : (
          <>
            <Alert variant="warning" className="mt-2 mb-2">
              <AlertBody>{NO_SANDBOX}</AlertBody>
            </Alert>
            <div className="text-secondary">{PYTHON_RELOAD}</div>
          </>
        )}

        {open && isConfigurable(module) && (
          <form
            className="mt-3"
            id={formId}
            onSubmit={(e) => {
              e.preventDefault();
              if (!dirty || busy) return;
              setApplying(true);
              onConfigure(values);
            }}
          >
            {/* Through SettingsFields, so a module's headings (v1's
                `section_header`) group its settings as on other forms. */}
            <SettingsFields
              spec={module.config_spec as FieldSpec[]}
              values={values}
              idPrefix={`module-${module.id}`}
              onChange={(name, value) =>
                setValues((current) => ({ ...current, [name]: value }))
              }
            />
          </form>
        )}
      </div>
    </div>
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
