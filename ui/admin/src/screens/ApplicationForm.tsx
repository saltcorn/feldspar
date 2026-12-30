// Create / edit an application. The point this screen proves: **no screen knows
// a specific framework's settings**. The admin picks a framework and the form
// renders whatever settings that framework's `config_spec` declares (design
// §13.2/§13.3) — there is no `code`-framework-specific code here. `ui/form-runtime`
// is out of MVP scope, so the spec is rendered with a plain form.
//
// The rest of the form covers the other pieces of an application record: its
// subdomain, its table and file-store subsets, its enabled APIs, its static
// directories, its roles and its CSP.
//
// **Tabs** (TODO UX2.1): the record is shown in the framework's settings tabs,
// each holding named parts of it ("groups") — a React app's Framework, Data,
// Triggers & Streams, API, Security and Development; a Saltcorn UI app's Site,
// Data, Users & Security and Advanced. The server sends the layout, so this
// screen still knows no framework; `settingsTabs.ts` has the arithmetic.
//
// **Autosave** (TODO UX2.2): an existing application has no Save button; each
// change is saved as it is made (`autosave.ts`). A new application is created
// from its first tab, with the rest at their defaults.

import { useEffect, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Card from "react-bootstrap/Card";
import Col from "react-bootstrap/Col";
import Form from "react-bootstrap/Form";
import Row from "react-bootstrap/Row";
import Spinner from "react-bootstrap/Spinner";

import { api, downloadUrl, errorMessage } from "../api";
import type {
  CreateApplicationRequest,
  ListApiProvidersResponse,
  ListApplicationsResponse,
  ListFileStoresResponse,
  ListFrameworksResponse,
  ListModulesResponse,
  ListStreamsResponse,
  ListTablesResponse,
  ListTriggersResponse,
} from "../client";
import { navigate } from "../App";
import {
  builderAgentFor,
  claudeAvailable,
  selectedCodingAgent,
  withCodingAgent,
  type CodingAgentChoice,
} from "../appNav";
import { IconArrowLeft, IconPlus, IconSearch } from "../icons";
import { applicationsCrumbs } from "../breadcrumbs";
import { PageBody, PageHeader, PublicBadge } from "../layout";
import { isPublic, roleName, roleOptions, useRoles } from "../roles";
import { OptionalRoleSelect, RoleSelect } from "../roleSelect";
import { setNotice } from "../notice";
import {
  SettingsFields,
  asString,
  buildConfig,
  isShown,
  readConfig,
  type FieldSpec,
} from "../settings";
import {
  apiRowsFromApp,
  apiRowsToRequest,
  blankApiRow,
  specFor,
  supportsCustomQueries,
  type ApiRow,
} from "../apiRows";
import { MultiSelect } from "../multiSelect";
import { createdStoresText, newStoreOptions } from "../newFileStore";
import {
  fileOptions,
  storeNameOf,
  splitTargetSettings,
  type FileSetting,
  type TargetOperationDecl,
} from "../targetSettings";
import {
  blankStaticRow,
  staticDirsToRequest,
  storeOptions,
  type StaticRow,
} from "../staticDirs";
import {
  blankUploadRow,
  uploadRowsFromApp,
  uploadRowsToRequest,
  type UploadRow,
} from "../uploadSlots";
import {
  agentOptions,
  agentRowsFromApp,
  agentRowsToRequest,
  blankAgentRow,
  type AgentRow,
} from "../agentExposures";
import { CustomQueries } from "./CustomQueries";
import { VisitsLinks } from "./VisitsLinks";
import { VISITS_SCRIPT } from "../visits";
import { ApplicationTabs } from "./ApplicationViews";
import { ApplicationTranslations } from "./Translations";
import { IdentityProviderPanel } from "./IdentityProvider";
import { ApplicationApiTokensPanel } from "./ApplicationApiTokens";
import { Autosaver, TYPING_DELAY_MS, type SaveState } from "../autosave";
import { SaveStatus } from "../SaveStatus";
import { AppRevision, changedElsewhere } from "../appRevision";
import {
  fieldsOnTab,
  formTab,
  GROUP_TRANSLATIONS,
  groupsToRender,
  isFormTab,
  settingsTabLabel,
  settingsTabLinks,
  type SettingsTab,
} from "../settingsTabs";
import { foundIn, holdsAll, queryWords, searchSettings } from "../settingsSearch";
import { clearFound, fieldsOf, isHeading, markFound, nameRanges, setHidden, shownNames } from "../domSearch";
import { flash, keepInView } from "../keepInView";
import { T, useT } from "../i18n";

type FrameworkInfo = ListFrameworksResponse[number];
type AppItem = ListApplicationsResponse[number];
type TriggerItem = ListTriggersResponse[number];
type StreamItem = ListStreamsResponse[number];
type ApiProviderInfo = ListApiProvidersResponse[number];
type TableItem = ListTablesResponse[number];
type FileStoreItem = ListFileStoresResponse[number];
/** A `{ mount, store, path }` static-directory row. */

/** Render a CSP object as `directive: src1 src2` lines for the textarea. */
/** A content-security suggestion of an installed module (TODO-payments P1.4). */
type CspSuggestion = ListModulesResponse["modules"][number]["csp_sources"][number] & {
  module: string;
};

/** A page script of an installed module (TODO-web-analytics WA1.3). */
type PageScript = ListModulesResponse["modules"][number]["page_scripts"][number] & {
  module: string;
};

/** Every installed module's page scripts. */
function pageScriptsOf(listing: ListModulesResponse): PageScript[] {
  return listing.modules.flatMap((m) =>
    m.page_scripts.map((s) => ({ ...s, module: m.name })),
  );
}

/** The page scripts switched on for an application, from its attributes. */
function enabledPageScriptsOf(attributes: unknown): string[] {
  const raw = attributesOf(attributes).page_scripts;
  return Array.isArray(raw) ? raw.filter((k): k is string => typeof k === "string") : [];
}

/** Every installed module's content-security suggestions. */
function cspSuggestionsOf(listing: ListModulesResponse): CspSuggestion[] {
  return listing.modules.flatMap((m) =>
    m.csp_sources.map((s) => ({ ...s, module: m.name })),
  );
}

/** The page scripts an application was saved with. */
function storedPageScripts(app: AppItem): string[] {
  const keys = attributesOf(app.attributes).page_scripts;
  return Array.isArray(keys) ? keys.filter((k): k is string => typeof k === "string") : [];
}

/** A field a module adds to an application's settings (TODO-app-constructor
 * AC12.9), stored as the application's attribute `name`. */
export type ModuleSetting = ListModulesResponse["modules"][number]["application_settings"][number] & {
  module: string;
};

/** Every module's application settings. */
function moduleSettingsOf(listing: ListModulesResponse): ModuleSetting[] {
  return listing.modules.flatMap((m) =>
    (m.application_settings ?? []).map((s) => ({ ...s, module: m.name })),
  );
}

/** An application's attributes as an object, whatever was stored. */
function attributesOf(attributes: unknown): Record<string, unknown> {
  return attributes && typeof attributes === "object" && !Array.isArray(attributes)
    ? (attributes as Record<string, unknown>)
    : {};
}

/** The suggestions switched on for an application, from its attributes. */
function cspSourcesOf(attributes: unknown): string[] {
  const raw = attributesOf(attributes).csp_sources;
  return Array.isArray(raw) ? raw.filter((k): k is string => typeof k === "string") : [];
}

/** `keys` with `key` in or out. */
function toggled(keys: string[], key: string, on: boolean): string[] {
  const without = keys.filter((k) => k !== key);
  return on ? [...without, key] : without;
}

/** A suggestion's sources as one line: `script-src https://js.stripe.com; …`. */
function sourcesText(sources: unknown): string {
  if (!sources || typeof sources !== "object") return "";
  return Object.entries(sources as Record<string, unknown>)
    .map(([d, list]) => `${d} ${Array.isArray(list) ? list.join(" ") : ""}`)
    .join("; ");
}

function cspToText(csp: unknown): string {
  if (!csp || typeof csp !== "object") return "";
  return Object.entries(csp as Record<string, unknown>)
    .map(([name, sources]) => {
      const list = Array.isArray(sources) ? sources.map(asString) : [];
      return `${name}: ${list.join(" ")}`.trimEnd();
    })
    .join("\n");
}

/** Parse `directive: src1 src2` lines back into a CSP object. */
function textToCsp(text: string): Record<string, string[]> {
  const csp: Record<string, string[]> = {};
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    const name = (colon === -1 ? trimmed : trimmed.slice(0, colon)).trim();
    const rest = colon === -1 ? "" : trimmed.slice(colon + 1);
    if (name) csp[name] = rest.split(/\s+/).filter((s) => s.length > 0);
  }
  return csp;
}

/** No file pickers: one shared empty list, so a framework without any does
 * not hand the effect that loads the pickers' files a new array on every
 * render. */
const NO_FILE_PICKERS: FileSetting[] = [];

export function ApplicationForm({
  appId,
  tab,
}: {
  appId?: string;
  /** Which of the application's settings tabs is open, by id; the first when
   * unset. Every tab is this one form over the whole record, so switching
   * tabs keeps what the others hold. */
  tab?: string;
}) {
  const { t } = useT();
  const [frameworks, setFrameworks] = useState<FrameworkInfo[] | null>(null);
  // The server's triggers, so the exposed subset is *picked* rather than typed:
  // a name that does not resolve is an application that will not mount, and the
  // list is right here to choose from. The tables and the file stores are here
  // for the same reason, and were the last two subsets an admin had to type from
  // memory as a comma-separated list.
  const [allTriggers, setAllTriggers] = useState<TriggerItem[]>([]);
  // …and the server's streams, for the same reason and with the same rule: a
  // stream is reachable from outside only because an app named it.
  const [allStreams, setAllStreams] = useState<StreamItem[]>([]);
  const [allTables, setAllTables] = useState<TableItem[]>([]);
  const [allFileStores, setAllFileStores] = useState<FileStoreItem[]>([]);
  // …and the server's agents, so an exposed agent is picked from the ones
  // there are (§11.7).
  const [allAgents, setAllAgents] = useState<string[]>([]);
  // …with their traits, for a module's `agent` setting that asks for some.
  const [agentTraits, setAgentTraits] = useState<AgentTraits[]>([]);
  /** Create an agent that builds the application (a module setting's "Create
   * an agent"), and list it with the others so the setting offers it. */
  const createAgentFor = async (id: string): Promise<string> => {
    const { name } = await api.createApplicationAgent(id);
    const agentList = await api.listAgents().catch(() => null);
    if (agentList) {
      setAllAgents(agentList.map((a) => a.name));
      setAgentTraits(agentList.map(toAgentTraits));
    }
    return name;
  };
  // The API providers this server registers, for the same reason: a provider name
  // is the one field of an application whose typo survives the save and turns up
  // later as "unknown API provider" from a mount that failed.
  const [allProviders, setAllProviders] = useState<ApiProviderInfo[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The stored application being edited, for the tabs above the form: an
  // application whose source is views and pages has two more screens.
  const [stored, setStored] = useState<AppItem | null>(null);

  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [subdomain, setSubdomain] = useState("");
  // The subdomain as last committed (on leaving its box): what an existing
  // application saves.
  const [committedSubdomain, setCommittedSubdomain] = useState("");
  const [frameworkName, setFrameworkName] = useState("");
  const [config, setConfig] = useState<Record<string, string>>({});
  const [tables, setTables] = useState<string[]>([]);
  // The connected tables whose generic row API the app serves: none for a new
  // application, and each one ticked deliberately — its data is otherwise
  // reached through custom queries.
  const [apiTables, setApiTables] = useState<string[]>([]);
  const [fileStores, setFileStores] = useState<string[]>([]);
  const [triggers, setTriggers] = useState<string[]>([]);
  const [streams, setStreams] = useState<string[]>([]);
  // A new application starts with REST at `/api`. An app with no API has no
  // endpoints, which for a React app means a generated client with no methods and
  // a project that cannot compile — and for any app means a UI that cannot reach
  // its data. It is a row like any other, so removing it stays one click.
  const [apis, setApis] = useState<ApiRow[]>([
    { ...blankApiRow(), provider: "rest", mount: "/api" },
  ]);
  const [staticDirs, setStaticDirs] = useState<StaticRow[]>([]);
  const [uploads, setUploads] = useState<UploadRow[]>([]);
  const [agents, setAgents] = useState<AgentRow[]>([]);
  // Empty by default: a new app takes its framework's policy (§2.2) unless the
  // admin states one. Editing an app fills this in from what was stored.
  const [csp, setCsp] = useState("");
  // The content-security sources installed modules suggest (TODO-payments
  // P1.4), and the ones switched on for this application, by key. Nothing a
  // module suggests is allowed until it is switched on here.
  const [cspSuggestions, setCspSuggestions] = useState<CspSuggestion[]>([]);
  // The settings modules add, and this application's values for them.
  const [moduleSettings, setModuleSettings] = useState<ModuleSetting[]>([]);
  const [moduleValues, setModuleValues] = useState<Record<string, unknown>>({});
  const [cspSources, setCspSources] = useState<string[]>([]);
  const [availablePageScripts, setAvailablePageScripts] = useState<PageScript[]>([]);
  const [pageScripts, setPageScripts] = useState<string[]>([]);
  // Who may use the application at all (TODO F9). The defaults let everybody
  // in as they are, which is what an application without them did.
  const roles = useRoles();
  const [minRole, setMinRole] = useState(100);
  const [maxRole, setMaxRole] = useState(1);
  const [accessIf, setAccessIf] = useState("");
  // Whether it is an OpenID Connect identity provider (TODO IP1.8).
  const [identityProvider, setIdentityProvider] = useState(false);
  // Guest sessions (TODO-payments P1.5): off unless switched on, and how long
  // one lasts — its cookie's age — in days.
  const [guestSessions, setGuestSessions] = useState(false);
  // Its users' API tokens (TODO AT1): the switch, and the least privileged
  // role that may create one (`null`: any signed-in user).
  const [apiTokens, setApiTokens] = useState(false);
  const [apiTokenMinRole, setApiTokenMinRole] = useState<number | null>(null);
  const [guestDays, setGuestDays] = useState("30");
  // Run the application's checklists after each build (TODO-checklists C4.3).
  const [checkAfterBuild, setCheckAfterBuild] = useState(false);
  const [llmProviders, setLlmProviders] = useState<string[]>([]);
  // Which coding agent the sidebar's "Coding agent" link opens (UX1.5): always
  // a named one, starting on the one the link opens now; `null` when neither
  // can be chosen.
  const [codingAgent, setCodingAgent] = useState<CodingAgentChoice | null>(null);
  // The application's built-in coding agent, by name, if it has one.
  const [builderAgent, setBuilderAgent] = useState<string | null>(null);

  // Load the frameworks (always) and, when editing, the app to prefill.
  useEffect(() => {
    let cancelled = false;
    const run = async () => {
      try {
        const fws = await api.listFrameworks();
        // A server with no triggers, or one that cannot list them, still edits
        // applications: the picker is simply empty, and an app that already
        // names a trigger keeps naming it.
        const trigs = await api.listTriggers().catch(() => [] as TriggerItem[]);
        // A server built without stream support answers this with an error, and
        // the picker is simply empty: an app that already names a stream keeps
        // naming it.
        const strms = await api.listStreams().catch(() => [] as StreamItem[]);
        // Likewise: a server that cannot list its providers still edits
        // applications, with the provider box falling back to free text.
        const provs = await api
          .listApiProviders()
          .catch(() => [] as ApiProviderInfo[]);
        // And likewise for the two subsets: a listing that fails leaves an empty
        // picker holding whatever the application already names, rather than a
        // screen that will not open.
        const tbls = await api.listTables().catch(() => [] as TableItem[]);
        const stores = await api
          .listFileStores()
          .catch(() => [] as FileStoreItem[]);
        // A server that cannot list its modules offers no suggestions, and an
        // application keeps the ones it has switched on.
        const listing = await api.listModules().catch(() => null);
        const suggestions = listing ? cspSuggestionsOf(listing) : [];
        const scripts = listing ? pageScriptsOf(listing) : [];
        const fromModules = listing ? moduleSettingsOf(listing) : [];
        // A server without agents answers with an error: the picker is empty,
        // and an application that already exposes one keeps it.
        const agentList = await api.listAgents().catch(() => []);
        const agentNames = agentList.map((a) => a.name);
        const llmProviderNames = await api
          .listLlmProviders()
          .then((list) => list.map((p) => p.name))
          .catch(() => [] as string[]);
        let existing: AppItem | undefined;
        if (appId) {
          existing = (await api.listApplications()).find((a) => a.id === appId);
          if (!existing) {
            if (!cancelled) setLoadError("That application no longer exists.");
            return;
          }
        }
        if (cancelled) return;
        setFrameworks(fws);
        setAllTriggers(trigs);
        setAllStreams(strms);
        setAllProviders(provs);
        setAllTables(tbls);
        setAllFileStores(stores);
        setCspSuggestions(suggestions);
        setAvailablePageScripts(scripts);
        setModuleSettings(fromModules);
        setAllAgents(agentNames);
        setAgentTraits(agentList.map(toAgentTraits));
        setLlmProviders(llmProviderNames);
        if (existing) {
          setStored(existing);
          revisionRef.current.loaded(existing.revision);
          setName(existing.name);
          setDescription(existing.description);
          setSubdomain(existing.subdomain);
          setCommittedSubdomain(existing.subdomain);
          setFrameworkName(existing.framework.name);
          setConfig(readConfig(existing.framework.config));
          setTables(existing.tables);
          setApiTables(existing.api_tables);
          setFileStores(existing.file_stores);
          setTriggers(existing.triggers);
          setStreams(existing.streams);
          setApis(apiRowsFromApp(existing.apis));
          setStaticDirs(
            existing.static_dirs.map((d) => ({
              mount: d.mount,
              store: d.store,
              path: d.path,
            })),
          );
          setUploads(uploadRowsFromApp(existing.uploads));
          setAgents(agentRowsFromApp(existing.agents));
          setCsp(cspToText(existing.csp));
          setCspSources(cspSourcesOf(existing.attributes));
          setPageScripts(enabledPageScriptsOf(existing.attributes));
          const attributes = attributesOf(existing.attributes);
          setGuestSessions(attributes.guest_sessions === true);
          setApiTokens(attributes.api_tokens === true);
          setApiTokenMinRole(
            typeof attributes.api_token_min_role === "number" ? attributes.api_token_min_role : null,
          );
          setCheckAfterBuild(attributes.check_after_build === true);
          setModuleValues(
            Object.fromEntries(
              fromModules
                .filter((m) => attributes[m.name] !== undefined)
                .map((m) => [m.name, attributes[m.name]]),
            ),
          );
          const builder = builderAgentFor(existing, agentList);
          setBuilderAgent(builder);
          setCodingAgent(selectedCodingAgent(existing, builder));
          if (typeof attributes.guest_session_days === "number") {
            setGuestDays(String(attributes.guest_session_days));
          }
          setMinRole(existing.min_role);
          setMaxRole(existing.max_role);
          setAccessIf(existing.access_if);
          setIdentityProvider(existing.identity_provider);
        } else {
          setFrameworkName(fws[0]?.name ?? "");
        }
      } catch {
        if (!cancelled) setLoadError("Could not load the framework list.");
      }
    };
    void run();
    return () => {
      cancelled = true;
    };
  }, [appId]);

  // The framework picked in the form (e.g. React Native), as the server
  // describes it: its label, settings, build targets and file pickers.
  const selectedFramework = frameworks?.find((f) => f.name === frameworkName);
  // Its settings tabs (TODO UX2.1): the framework says which there are and
  // what each holds, and this screen renders the one open. A new application
  // is created from the first tab alone; the rest take their defaults.
  const layout: SettingsTab[] =
    selectedFramework?.settings_tabs ?? stored?.settings_tabs ?? [];
  const current = formTab(layout, appId ? tab : undefined);
  // A framework whose applications have views and pages has settings that are
  // the running application's — its menu, login form and languages — which
  // nobody can fill in before the views they name exist. A new application
  // takes their defaults; they are on its tabs once it is created.
  const deferSettings = !appId && Boolean(selectedFramework?.has_views);
  // The framework's settings, and each build target's own (an APK's build
  // type and signing), which get a card of their own below the framework's.
  const settings = splitTargetSettings(
    selectedFramework?.config_spec ?? [],
    selectedFramework?.targets ?? [],
  );
  const tabSettings = current ? fieldsOnTab(settings.general, layout, current.id) : [];
  // Load the matching files from the app's store for each file picker (icon,
  // keystore); if listing fails, its choices just stay empty. `filePickers`
  // comes from state, so it is a stable dependency.
  const filePickers = selectedFramework?.file_settings ?? NO_FILE_PICKERS;
  const storeName = storeNameOf(selectedFramework?.file_store_settings ?? [], config);
  const [found, setFound] = useState<Record<string, string[]>>({});
  useEffect(() => {
    if (!storeName || filePickers.length === 0) {
      setFound({});
      return;
    }
    let cancelled = false;
    void Promise.all(
      filePickers.map(({ name, extensions }) =>
        api
          .listStoreFiles(storeName, { extensions: extensions.join(",") })
          .then((r) => [name, r.paths] as const, () => [name, []] as const),
      ),
    ).then((pairs) => {
      if (!cancelled) setFound(Object.fromEntries(pairs));
    });
    return () => {
      cancelled = true;
    };
  }, [storeName, filePickers]);
  const fileExtraOptions = fileOptions(filePickers, found, config);
  // A file picker is a drop-down even with nothing in it, saying why.
  const filePickerHints = Object.fromEntries(
    filePickers.map(({ name, extensions }) => [
      name,
      storeName
        ? t(
            "File store “{store}” has no {kinds} files yet. Upload one under Files, then reopen this form.",
            { store: storeName, kinds: extensions.map((e) => `.${e}`).join(", ") },
          )
        : t("Choose the application's file store first; its files are offered here."),
    ]),
  );

  // The whole record, as the form holds it. An existing application's
  // subdomain is the one last committed (on leaving the box), not the one
  // being typed: a new subdomain moves the application and its builder agent,
  // so `my` on the way to `myapp` must not be saved.
  const body: CreateApplicationRequest = {
    name: name.trim(),
    description: description.trim(),
    subdomain: (appId ? committedSubdomain : subdomain).trim(),
    framework: {
      name: frameworkName,
      config: buildConfig(selectedFramework?.config_spec ?? [], config),
    },
    extra_frameworks: [],
    tables,
    // Only connected tables can serve a row API; one unticked drops out.
    api_tables: apiTables.filter((t) => tables.includes(t)),
    file_stores: fileStores,
    triggers,
    streams,
    apis: apiRowsToRequest(apis, allProviders),
    static_dirs: staticDirsToRequest(staticDirs),
    uploads: uploadRowsToRequest(uploads),
    agents: agentRowsToRequest(agents),
    // An empty box means "no opinion", and is sent as no field at all so the
    // *framework's* default policy applies (§2.2) — a React app gets the one
    // fitted to what Vite emits. Sending `default-src 'self'` because a
    // textarea was pre-filled would silently overrule that.
    csp: csp.trim() ? textToCsp(csp) : undefined,
    // What is stored is kept — the form edits one attribute of the bag —
    // with the content-security suggestions switched on.
    attributes: withCodingAgent(
      {
        ...attributesOf(stored?.attributes),
        // The modules' settings, under the form's own: a module cannot
        // overwrite what the form writes.
        ...moduleValues,
        csp_sources: cspSources,
        page_scripts: pageScripts,
        guest_sessions: guestSessions,
        guest_session_days: Number.parseInt(guestDays, 10) || 30,
        api_tokens: apiTokens,
        api_token_min_role: apiTokenMinRole,
        check_after_build: checkAfterBuild,
      },
      codingAgent,
    ),
    min_role: minRole,
    max_role: maxRole,
    access_if: accessIf.trim(),
    identity_provider: identityProvider,
  };
  const bodyKey = JSON.stringify(body);

  // Autosave (TODO UX2.2): an existing application is saved as it is edited —
  // a switch, a choice or a button at once, typing after a pause — one save at
  // a time (`Autosaver`). The `stored` row follows each save, so the tabs
  // follow a change of framework.
  const [saveState, setSaveState] = useState<SaveState>({ kind: "idle" });
  // What the framework warns about the saved settings (its `check_settings`):
  // asked after loading and after each save. Never blocks a save.
  const [settingsWarnings, setSettingsWarnings] = useState<string[]>([]);
  const loadSettingsWarnings = (id: string) =>
    api.applicationSettingsWarnings(id).then(
      (answer) => setSettingsWarnings(answer.warnings),
      () => setSettingsWarnings([]),
    );
  // Which version of the record the form holds, so that a save does not undo a
  // change made elsewhere since (`appRevision.ts`).
  const revisionRef = useRef(new AppRevision());
  const [outdated, setOutdated] = useState(false);
  const saverRef = useRef<Autosaver<CreateApplicationRequest> | null>(null);
  if (appId && !saverRef.current) {
    saverRef.current = new Autosaver<CreateApplicationRequest>(
      async (b) => {
        const saved = await api.updateApplication(appId, revisionRef.current.sent(b)).catch((err: unknown) => {
          setOutdated(changedElsewhere(err));
          throw err;
        });
        revisionRef.current.loaded(saved.revision);
        setOutdated(false);
        // The listing's extras (Claude Code's availability) are not in the
        // answer, and have not changed.
        setStored((prev) => (prev ? { ...prev, ...saved } : prev));
        void loadSettingsWarnings(appId);
      },
      setSaveState,
      (err) => errorMessage(err, "Could not save the application."),
    );
  }
  const storedId = stored?.id;
  useEffect(() => {
    if (appId && storedId) void loadSettingsWarnings(appId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appId, storedId]);
  // How soon the change just made is saved: set by the event that made it.
  const delayRef = useRef(TYPING_DELAY_MS);
  const baselined = useRef(false);
  useEffect(() => {
    const saver = saverRef.current;
    if (!saver || !stored) return;
    if (!baselined.current) {
      // The first body after loading is the stored application: not a change.
      saver.baseline(body);
      baselined.current = true;
      return;
    }
    saver.change(body, delayRef.current);
    delayRef.current = TYPING_DELAY_MS;
    // `body` is a new object every render; its JSON is what changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bodyKey, stored !== null]);
  // Leaving the screen saves what is waiting.
  useEffect(
    () => () => {
      void saverRef.current?.flush();
    },
    [],
  );

  // Search (an existing application's): the box beside the tabs, and the
  // part of the form to scroll to once the tab a result opened is showing.
  const [query, setQuery] = useState("");
  const [focusTarget, setFocusTarget] = useState<string | null>(null);
  const [foundAny, setFoundAny] = useState(true);
  const searchRef = useRef<HTMLInputElement>(null);
  const resultsRef = useRef<HTMLDivElement>(null);
  const words = queryWords(query);
  const searching = stored !== null && words.length > 0;

  // `/` focuses the search box, unless the admin is typing somewhere.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey) return;
      const target = e.target as HTMLElement | null;
      if (target && (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName))) return;
      e.preventDefault();
      searchRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // The results are every form tab with all its parts, and this hides the
  // parts that do not match, by what each shows (`domSearch.ts`): a part is
  // found when its names hold a word of the query and, with its tab's label,
  // every word; a tab whose label holds every word shows whole. Parts load
  // and change on their own (a panel's list, a switch that shows more), so
  // it runs again when the results' content changes. Before paint, so what
  // does not match never flashes up.
  useLayoutEffect(() => {
    const root = resultsRef.current;
    if (!searching || !root) return;
    let frame = 0;
    const run = () => {
      frame = 0;
      const ranges: Range[] = [];
      let any = false;
      for (const section of root.querySelectorAll<HTMLElement>("[data-search-tab]")) {
        const heading = section.querySelector<HTMLElement>("[data-search-heading]");
        const context = [heading?.textContent ?? ""];
        const whole = holdsAll(words, context);
        let shown = false;
        for (const unit of section.querySelectorAll<HTMLElement>("[data-search-unit]")) {
          const names = shownNames(unit);
          let hit = names.length > 0 && (whole || foundIn(words, names, context));
          // A part of several fields (the coding agent and the modules'
          // agents) shows only the fields that match, unless its heading does.
          const fields = fieldsOf(unit);
          const found = (el: HTMLElement) => foundIn(words, shownNames(el), context);
          if (hit && !whole && fields && !fields.some((f) => isHeading(f) && found(f))) {
            for (const child of unit.children) {
              setHidden(child, !(fields.includes(child as HTMLElement) && found(child as HTMLElement)));
            }
            hit = fields.some((f) => !f.hidden);
          } else {
            for (const child of unit.children) setHidden(child, false);
          }
          unit.hidden = !hit;
          if (hit) {
            shown = true;
            ranges.push(...nameRanges([unit], words));
          }
        }
        section.hidden = !shown;
        if (shown && heading) ranges.push(...nameRanges([heading], words));
        any ||= shown;
      }
      const places = [...root.querySelectorAll<HTMLElement>("[data-search-name]")];
      ranges.push(...nameRanges(places, words));
      markFound(ranges);
      setFoundAny(any || places.length > 0);
    };
    run();
    // Hiding a part changes an attribute, which is not watched: no loop.
    const observer = new MutationObserver(() => {
      if (!frame) frame = requestAnimationFrame(run);
    });
    observer.observe(root, { childList: true, subtree: true, characterData: true });
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      clearFound();
    };
    // `words` follows `query`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searching, query]);

  // A result's tab is showing: bring the part into view and flash it. Looked
  // for for three seconds, since the tab renders after the route changes.
  useEffect(() => {
    if (!focusTarget) return;
    let tries = 0;
    let timer = 0;
    const find = () => {
      const el = document.getElementById(focusTarget);
      if (!el) {
        if (++tries < 30) timer = window.setTimeout(find, 100);
        else setFocusTarget(null);
        return;
      }
      setFocusTarget(null);
      keepInView(el);
      flash(el);
    };
    find();
    return () => window.clearTimeout(timer);
  }, [focusTarget, tab]);
  /** A switch, a choice or a click is saved at once; typing waits. */
  const noteChange = (target: EventTarget) => {
    if (target instanceof HTMLSelectElement) delayRef.current = 0;
    else if (target instanceof HTMLButtonElement) delayRef.current = 0;
    else if (
      target instanceof HTMLInputElement &&
      (target.type === "checkbox" || target.type === "radio")
    ) {
      delayRef.current = 0;
    }
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (appId) {
      // Enter in a box: commit what it holds and save it now.
      setCommittedSubdomain(subdomain);
      delayRef.current = 0;
      void saverRef.current?.flush();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const created = await api.createApplication(body);
      // Creating a React application also creates its project on the server
      // (§2.3), and creating any application creates the agent that builds it
      // (§13.3). Both are news the admin should see, and so is either one being
      // refused — on an application that was still created, because the row is
      // valid either way. The list screen owns the banner, so the message is
      // handed to it rather than shown here on a screen about to unmount.
      const done: string[] = [];
      const refused: string[] = [];
      const stores = createdStoresText(created.created_file_stores);
      if (stores) done.push(stores);
      if (created.scaffolded) done.push(created.scaffolded);
      // The server starts the first build itself, so the application serves on
      // its subdomain without anybody pressing anything — the Build button is
      // for the build after that, and for one that failed.
      if (created.building) {
        done.push(
          "Its first build has started; it serves on its subdomain when that finishes.",
        );
      }
      if (created.scaffold_error) refused.push(created.scaffold_error);
      if (created.agent) {
        done.push(`Its builder agent, ${created.agent}, is ready to chat with.`);
      }
      if (created.agent_error) refused.push(created.agent_error);
      if (done.length || refused.length) {
        setNotice({
          ok: refused.length === 0,
          title: refused.length
            ? `Application created, but not everything with it — ${created.name}`
            : `Application created — ${created.name}`,
          text: [...refused, ...done].join(" "),
        });
      }
      navigate("/applications");
    } catch (err) {
      setError(errorMessage(err, "Could not create the application."));
    } finally {
      setBusy(false);
    }
  };

  if (loadError) {
    return (
      <PageBody>
        <Alert variant="danger">{loadError}</Alert>
      </PageBody>
    );
  }
  if (!frameworks) {
    return (
      <PageBody>
        <div className="text-center py-5">
          <Spinner animation="border" role="status" />
        </div>
      </PageBody>
    );
  }

  const setSetting = (name: string, v: string) => setConfig((c) => ({ ...c, [name]: v }));
  const storeChoices = (value: string) =>
    storeOptions(fileStores, value).map((o) => ({
      value: o.value,
      label: o.declared ? o.value : t("{name} (not a declared store)", { name: o.value }),
    }));

  /** While searching, the declared settings of a card on `onTab` titled
   * `title` that the query finds, by the rule Settings uses (label and
   * options, the card's title and tab as context); all of them otherwise. */
  const searched = (spec: FieldSpec[], onTab: SettingsTab, title: string): FieldSpec[] => {
    if (!searching) return spec;
    const label = `${settingsTabLabel(onTab.label, t)} ${title}`;
    const hit = searchSettings([{ name: onTab.id, label, description: "", fields: spec }], query).sections[0];
    return hit ? spec.filter((field) => hit.fields.includes(field.name)) : [];
  };

  /** Each part of the form, by the group id a settings tab names it with, as
   * it shows on tab `onTab`. */
  const renderGroup = (group: string, onTab: SettingsTab): ReactNode => {
    switch (group) {
      case "identity":
        return (
          <>
            <Row>
              <Col md={6}>
                <Form.Group className="mb-3" controlId="appName">
                  <Form.Label><T text="Name" /></Form.Label>
                  <Form.Control
                    value={name}
                    required
                    onChange={(e) => setName(e.target.value)}
                  />
                </Form.Group>
              </Col>
              <Col md={6}>
                <Form.Group className="mb-3" controlId="appSubdomain">
                  <Form.Label><T text="Subdomain" /></Form.Label>
                  <Form.Control
                    value={subdomain}
                    required
                    onChange={(e) => setSubdomain(e.target.value)}
                    onBlur={() => setCommittedSubdomain(subdomain)}
                  />
                  <Form.Text muted>
                    {subdomain.trim() === "@"
                      ? t(
                          "Served on the base domain itself. Allowed once the admin UI has moved to a subdomain of its own (Settings → Development).",
                        )
                      : t("Served at {subdomain}.your-domain.", {
                          subdomain: subdomain || "<subdomain>",
                        })}
                  </Form.Text>
                </Form.Group>
              </Col>
            </Row>
            <Form.Group className="mb-3" controlId="appDescription">
              <Form.Label><T text="Description" /></Form.Label>
              <Form.Control
                value={description}
                onChange={(e) => setDescription(e.target.value)}
              />
            </Form.Group>
          </>
        );
      case "framework":
        return (
          <Card className="mb-3">
            <Card.Header><T text="Framework" /></Card.Header>
            <Card.Body>
              {/* One choice per framework, each with the name and sentence the
                *server* supplied. Two frameworks are not two equal names in a
                dropdown — one creates the project for you and the other hands you
                the paths — and that difference has to reach the admin. It does so
                as data: the label, the description and the order all come from
                the registry (§2.2/§2.4), so this screen presents the distinction
                without knowing which framework is which. The first offered is the
                one an admin should take, and is what a new application starts on. */}
              <fieldset>
                <legend className="visually-hidden"><T text="Framework" /></legend>
                {frameworks.map((f) => (
                  <Form.Check
                    key={f.name}
                    type="radio"
                    name="framework"
                    id={`framework-${f.name}`}
                    className="mb-2"
                    checked={f.name === frameworkName}
                    onChange={() => setFrameworkName(f.name)}
                    label={
                      <>
                        <span className="fw-semibold">{f.label || f.name}</span>
                        {f.description && (
                          <div className="text-muted small">{f.description}</div>
                        )}
                      </>
                    }
                  />
                ))}
              </fieldset>
              {deferSettings && (
                <Form.Text muted>
                  <T text="Its menu, login form, languages and other settings are on the application’s tabs, once it is created." />
                </Form.Text>
              )}
            </Card.Body>
          </Card>
        );
      case "settings": {
        // The framework's own settings for this tab, rendered from its
        // config_spec — no framework-specific code lives here. Picking the
        // first framework shows its two settings and picking the other shows
        // five, with no branch in this file: the spec is the branch.
        const title = t("{framework} settings", {
          framework: selectedFramework?.label || frameworkName,
        });
        const fields = searched(fieldsOnTab(settings.general, layout, onTab.id), onTab, title);
        if (deferSettings || fields.length === 0) return null;
        return (
          <Card className="mb-3">
            <Card.Header>{title}</Card.Header>
            <Card.Body>
              <SettingsFields
                spec={fields}
                values={config}
                onChange={setSetting}
                // A setting on one tab may depend on one on another.
                conditionSpec={selectedFramework?.config_spec ?? []}
                // A new application's store picker ends with "create one":
                // the server names it after the subdomain and puts it in
                // the directory "Suggest a directory" would pick. A file
                // picker here (an app icon both platforms share) offers
                // the store's files, as a target's do.
                extraOptions={{
                  ...fileExtraOptions,
                  ...newStoreOptions(
                    selectedFramework?.file_store_settings ?? [],
                    !appId,
                    t("Create a new local file store"),
                  ),
                }}
                pickerHints={filePickerHints}
              />
            </Card.Body>
          </Card>
        );
      }
      case "targets":
        // Each build target's own settings, as the framework declared them —
        // no target-specific code here either. They are saved with the
        // application and used by the target's next build; its link in the sidebar
        // only starts it.
        if (deferSettings) return null;
        return settings.targets.map((target) => {
          const fields = searched(target.spec, onTab, target.label);
          // A target with no settings still has its operations, unless searching.
          if (searching && fields.length === 0) return null;
          return (
          <Card className="mb-3" key={target.name}>
            <Card.Header>{target.label}</Card.Header>
            <Card.Body>
              <SettingsFields
                spec={fields}
                values={config}
                idPrefix={`target-${target.name}`}
                onChange={setSetting}
                extraOptions={fileExtraOptions}
                pickerHints={filePickerHints}
                // A target's settings may depend on the framework's.
                conditionSpec={selectedFramework?.config_spec ?? []}
              />
              <TargetOperationButtons
                appId={appId}
                target={target.name}
                operations={target.operations}
                spec={selectedFramework?.config_spec ?? []}
                values={config}
                onSettings={(changed) => setConfig((c) => ({ ...c, ...changed }))}
                onSaved={(before, after) => revisionRef.current.moved(before, after)}
              />
            </Card.Body>
          </Card>
          );
        });
      case "tables":
        return (
          <Form.Group className="mb-3">
            <Form.Label htmlFor="appTables"><T text="Tables" /></Form.Label>
            {/* The catalog, ticked — not a comma-separated list typed from
              memory. A table's label is worth showing beside its name for
              the same reason the tables screen shows it: the name is what
              the app addresses and the label is what it is. */}
            <MultiSelect
              id="appTables"
              options={allTables.map((table) => ({
                value: table.name,
                description:
                  table.label && table.label !== table.name ? table.label : table.description,
              }))}
              selected={tables}
              onChange={setTables}
              emptyText="This server has no tables yet."
            />
            <Form.Text muted>
              <T text="Limit the application to accessing these tables. API access is set under API" />
            </Form.Text>
          </Form.Group>
        );
      case "row_api":
        return (
          <Form.Group className="mb-3">
            <Form.Label htmlFor="appApiTables"><T text="Tables with a row API" /></Form.Label>
            <MultiSelect
              id="appApiTables"
              options={tables.map((table) => ({ value: table }))}
              selected={apiTables.filter((t) => tables.includes(t))}
              onChange={setApiTables}
              emptyText="Connect a table to the application first."
            />
            <Form.Text muted>
              <T text="Generic CRUD routes for these tables. Usually unneeded, since custom queries expose only what pages use." />
            </Form.Text>
          </Form.Group>
        );
      case "file_stores":
        return (
          <Form.Group className="mb-3">
            <Form.Label htmlFor="appFileStores"><T text="File stores" /></Form.Label>
            <MultiSelect
              id="appFileStores"
              options={allFileStores.map((s) => ({
                value: s.name,
                // A store that is configured but unreachable is still a
                // legitimate choice — the app names it, and the connection is
                // the store's own problem to fix — so it is offered with the
                // fact attached rather than withheld.
                description: s.connected
                  ? s.description
                  : [s.description, "not connected"].filter(Boolean).join(" — "),
              }))}
              selected={fileStores}
              onChange={setFileStores}
              emptyText="This server has no file stores yet."
            />
            <Form.Text muted>
              <T text="The file stores this app may access." />
            </Form.Text>
          </Form.Group>
        );
      case "triggers":
        return (
          <Card className="mb-3">
            <Card.Header><T text="Triggers" /></Card.Header>
            <Card.Body>
              {allTriggers.length === 0 && (
                <div className="text-muted">
                  <T text="No triggers are configured on this server." />
                </div>
              )}
              {allTriggers.map((trigger) => (
                <Form.Check
                  key={trigger.id}
                  type="checkbox"
                  id={`trigger-${trigger.id}`}
                  className="mb-2"
                  checked={triggers.includes(trigger.name)}
                  onChange={(e) =>
                    setTriggers((current) =>
                      e.target.checked
                        ? [...current, trigger.name]
                        : current.filter((n) => n !== trigger.name),
                    )
                  }
                  label={
                    <>
                      <span className="fw-semibold">{trigger.name}</span>
                      {isPublic(trigger.min_role) && <PublicBadge className="ms-2" />}
                      <div className="text-muted small">
                        {/* A workflow body has no action to name (§10.3). */}
                        {t("{body} · on {event} · {access}", {
                          body: trigger.action ?? "workflow",
                          event: trigger.when,
                          // Same vocabulary the trigger form uses: 1 is admin,
                          // 100 is public, and no role set means admins only.
                          access:
                            trigger.min_role == null
                              ? t("admins only (no minimum role set)")
                              : t("minimum role {role}", { role: trigger.min_role }),
                        })}
                      </div>
                    </>
                  }
                />
              ))}
              {/* An app that names a trigger the server no longer has will not
                mount, so a stale selection is shown rather than dropped on the
                floor by a picker that only knows about triggers that exist. */}
              {triggers
                .filter((name) => !allTriggers.some((t) => t.name === name))
                .map((name) => (
                  <div key={name} className="text-danger small mb-2">
                    <span className="fw-semibold">{name}</span> <T text="— no trigger of that name exists here, so this application will not mount until it is removed or the trigger is recreated." />
                    <Button
                      size="sm"
                      variant="outline-danger"
                      className="ms-2"
                      onClick={() => setTriggers((current) => current.filter((n) => n !== name))}
                    >
                      <T text="Remove" />
                    </Button>
                  </div>
                ))}
              <Form.Text muted>
                <T
                  text="Each ticked trigger is exposed as {route} on this app, guarded by the trigger’s own minimum role."
                  values={{
                    route: <code>POST {"{api mount}"}/actions/{"{name}"}</code>,
                  }}
                />
              </Form.Text>
            </Card.Body>
          </Card>
        );
      case "streams":
        return (
          <Card className="mb-3">
            <Card.Header><T text="Streams" /></Card.Header>
            <Card.Body>
              {allStreams.length === 0 && (
                <div className="text-muted">
                  <T text="No streams are configured on this server." />
                </div>
              )}
              {allStreams.map((s) => (
                <Form.Check
                  key={s.id}
                  type="checkbox"
                  id={`stream-${s.id}`}
                  className="mb-2"
                  checked={streams.includes(s.name)}
                  onChange={(e) =>
                    setStreams((current) =>
                      e.target.checked
                        ? [...current, s.name]
                        : current.filter((n) => n !== s.name),
                    )
                  }
                  label={
                    <>
                      <span className="fw-semibold">{s.name}</span>
                      {isPublic(s.min_role) && <PublicBadge className="ms-2" />}
                      <div className="text-muted small">
                        {s.provider}
                        {s.enabled ? "" : " · disabled"} ·{" "}
                        {/* The stream's own floor, in the vocabulary the rest
                          of the admin UI uses: no role set means admins. */}
                        {s.min_role == null
                          ? "admins only (no minimum role set)"
                          : `minimum role ${s.min_role}`}
                      </div>
                    </>
                  }
                />
              ))}
              {/* A named stream that is gone is shown rather than dropped, for
                the reason a stale trigger is: the app keeps naming it until
                somebody decides otherwise. */}
              {streams
                .filter((name) => !allStreams.some((s) => s.name === name))
                .map((name) => (
                  <div key={name} className="text-danger small mb-2">
                    <span className="fw-semibold">{name}</span> <T text="— no stream of that name exists here, so this application cannot observe it until it is removed or the stream is recreated." />
                    <Button
                      size="sm"
                      variant="outline-danger"
                      className="ms-2"
                      onClick={() => setStreams((current) => current.filter((n) => n !== name))}
                    >
                      <T text="Remove" />
                    </Button>
                  </div>
                ))}
              <Form.Text muted>
                <T
                  text="Pages subscribe over the live socket at {route}, subject to each stream's minimum role, via {call} in the generated client."
                  values={{
                    route: <code>{"{api mount}"}/live</code>,
                    call: <code>client.live.{"{name}"}.subscribe()</code>,
                  }}
                />
              </Form.Text>
            </Card.Body>
          </Card>
        );
      case "apis":
        return (
          <ApiRows rows={apis} providers={allProviders} tables={tables} onChange={setApis} />
        );
      case "static_dirs":
        return (
          <>
            <RepeatableRows
              title={t("Static directories")}
              rows={staticDirs}
              columns={[
                { key: "mount", label: t("Mount"), placeholder: "/docs" },
                {
                  key: "store",
                  label: t("Store"),
                  // The stores *this application* declares rather than the
                  // server's full list: the server refuses a static directory
                  // outside the subset, so anything else here would be a
                  // choice that cannot be saved.
                  options: storeChoices,
                  emptyText: t(
                    "Add a file store to the application to serve a directory from it.",
                  ),
                },
                { key: "path", label: t("Path"), placeholder: "handbook" },
              ]}
              onChange={setStaticDirs}
              blank={blankStaticRow()}
            />
            <Form.Text muted className="d-block mb-3">
              <T text="Serves a directory at a sub-path: the store's `handbook/guide.png` at `/docs/guide.png`. Files keep their read access, so mounting doesn't make them public." />
            </Form.Text>
          </>
        );
      case "uploads":
        return (
          <>
            <RepeatableRows
              title={t("Upload slots")}
              rows={uploads}
              columns={[
                { key: "name", label: t("Name"), placeholder: "drop" },
                {
                  key: "store",
                  label: t("Store"),
                  // The application's own stores, for the static directories'
                  // reason: the server refuses a slot outside the subset.
                  options: storeChoices,
                  emptyText: t("Add a file store to the application to upload into it."),
                },
                { key: "folder", label: t("Folder"), placeholder: "drops" },
                { key: "min_role", label: t("Min role"), placeholder: "1" },
                {
                  key: "read_role",
                  label: t("Readers"),
                  // Who reads a finished file (UP1): the uploader always, and
                  // the role chosen; or, a slot from before the setting, the
                  // folder's readers.
                  options: (value) => [
                    ...roleOptions(value === "" ? null : Number(value), roles).map((r) => ({
                      value: String(r.role),
                      label:
                        r.role === 1
                          ? t("Uploader and admins")
                          : t("Uploader and {role}", { role: roleName(r.role, roles) }),
                    })),
                    { value: "", label: t("The folder's readers") },
                  ],
                },
                { key: "max_bytes", label: t("Max size"), placeholder: "1G" },
                {
                  key: "mime_allow",
                  label: t("Types"),
                  placeholder: "video/mp4, image/png",
                },
                { key: "hook", label: t("Hook query"), placeholder: "beforeUpload" },
              ]}
              onChange={setUploads}
              blank={blankUploadRow()}
            />
            <Form.Text muted className="d-block mb-3">
              <T
                text="Resumable (tus) uploads to {route}. A file belongs to its uploader. Readers: who else may read it; the folder's readers means everyone the store's and folder's access lets in, at every static directory (or Saltcorn UI /files/serve) that serves the folder. Empty size: server limit. Empty types: any. The hook, a code query, is called first with the file's name, size and type, and may refuse it, choose the path, or narrow the readers."
                values={{
                  route: <code>{"{api mount}"}/_upload/{"{name}"}</code>,
                }}
              />
            </Form.Text>
          </>
        );
      case "agents":
        return (
          <>
            <RepeatableRows
              title={t("Agents")}
              rows={agents}
              columns={[
                {
                  key: "name",
                  label: t("Agent"),
                  options: (value) =>
                    agentOptions(allAgents, value).map((o) => ({
                      value: o.value,
                      label: o.known ? o.value : t("{name} (no such agent)", { name: o.value }),
                    })),
                  emptyText: t("There are no agents yet. Create one under Agents."),
                },
                {
                  key: "use",
                  label: t("Use"),
                  options: () => [
                    { value: "both", label: t("Chat and prompts") },
                    { value: "chat", label: t("Chat") },
                    { value: "prompt", label: t("Prompts") },
                  ],
                },
                {
                  key: "anonymous",
                  label: t("Signed out"),
                  options: () => [
                    { value: "no", label: t("Not allowed") },
                    { value: "yes", label: t("Allowed") },
                  ],
                },
                {
                  key: "tools",
                  label: t("Tools shown"),
                  options: () => [
                    { value: "names", label: t("Names") },
                    { value: "none", label: t("None") },
                    { value: "full", label: t("In full") },
                  ],
                },
                {
                  key: "prompt_template",
                  label: t("Prompt template"),
                  placeholder: "Summarise order {{order}}",
                },
              ]}
              onChange={setAgents}
              blank={blankAgentRow()}
            />
            <Form.Text muted className="d-block mb-3">
              <T
                text="Pages talk to an agent at {route}, by conversation (streamed, kept per person) or single prompt. Access follows the agent's minimum role (public for signed-out use), and tools run as the user. A prompt template fills its {placeholder} placeholders instead of taking free text."
                values={{
                  route: <code>{"{api mount}"}/_agents/{"{name}"}</code>,
                  placeholder: <code>{"{{key}}"}</code>,
                }}
              />
            </Form.Text>
          </>
        );
      case "csp":
        return (
          <>
            <Form.Group className="mb-3" controlId="appCsp">
              <Form.Label>Content-Security-Policy</Form.Label>
              <Form.Control
                as="textarea"
                rows={3}
                value={csp}
                onChange={(e) => setCsp(e.target.value)}
              />
              <Form.Text muted>
                <T text="One directive per line, e.g. `default-src: 'self'`. Leave empty to use the framework's own default policy." />
              </Form.Text>
            </Form.Group>
            {(cspSuggestions.length > 0 || cspSources.length > 0) && (
              <Form.Group className="mb-3">
                <Form.Label>
                  <T text="Sources suggested by modules" />
                </Form.Label>
                {cspSuggestions.map((suggestion) => (
                  <Form.Check
                    key={suggestion.key}
                    type="switch"
                    id={`csp-${suggestion.key}`}
                    checked={cspSources.includes(suggestion.key)}
                    onChange={(e) =>
                      setCspSources(toggled(cspSources, suggestion.key, e.target.checked))
                    }
                    label={
                      <>
                        <strong>{suggestion.module}</strong>: {suggestion.description || suggestion.name}{" "}
                        <span className="text-secondary small">
                          {sourcesText(suggestion.sources)}
                        </span>
                      </>
                    }
                  />
                ))}
                {cspSources
                  .filter((key) => !cspSuggestions.some((s) => s.key === key))
                  .map((key) => (
                    <Form.Check
                      key={key}
                      type="switch"
                      id={`csp-${key}`}
                      checked
                      onChange={() => setCspSources(toggled(cspSources, key, false))}
                      label={
                        <>
                          <code>{key}</code>{" "}
                          <span className="text-secondary small">
                            <T text="(its module is not installed, so it adds nothing)" />
                          </span>
                        </>
                      }
                    />
                  ))}
                <Form.Text muted>
                  <T text="Allow a module's external scripts, frames or API (e.g. a payment form) in this app's content policy." />
                </Form.Text>
              </Form.Group>
            )}
            {(availablePageScripts.length > 0 || pageScripts.length > 0) && (
              <Form.Group className="mb-3">
                <Form.Label>
                  <T text="Page scripts" />
                </Form.Label>
                {availablePageScripts.map((script) => (
                  <Form.Check
                    key={script.key}
                    type="switch"
                    id={`page-script-${script.key}`}
                    checked={pageScripts.includes(script.key)}
                    onChange={(e) =>
                      setPageScripts(toggled(pageScripts, script.key, e.target.checked))
                    }
                    label={
                      <>
                        <strong>{script.module}</strong>: {script.description || script.name}{" "}
                        <span className="text-secondary small">
                          <code>{script.name}</code>
                        </span>
                      </>
                    }
                  />
                ))}
                {pageScripts
                  .filter((key) => !availablePageScripts.some((s) => s.key === key))
                  .map((key) => (
                    <Form.Check
                      key={key}
                      type="switch"
                      id={`page-script-${key}`}
                      checked
                      onChange={() => setPageScripts(toggled(pageScripts, key, false))}
                      label={
                        <>
                          <code>{key}</code>{" "}
                          <span className="text-secondary small">
                            <T text="(its module is not installed, so it adds nothing)" />
                          </span>
                        </>
                      }
                    />
                  ))}
                <Form.Text muted>
                  <T text="Run a module's script on every page of this app (e.g. visit counting or a consent banner). It is served from this server, so the content policy needs no change." />
                </Form.Text>
              </Form.Group>
            )}
            {stored && storedPageScripts(stored).includes(VISITS_SCRIPT) && (
              <VisitsLinks app={stored.id} />
            )}
          </>
        );
      case "access":
        return (
          <>
            <h5 className="mt-2">
              <T text="Who may use this application" />
            </h5>
            <Row>
              <Col md={6}>
                <RoleSelect
                  id="appMinRole"
                  label={t("Minimum role")}
                  value={minRole}
                  roles={roles}
                  onChange={setMinRole}
                >
                  <Form.Text muted>
                    <T text="A user with a less privileged role cannot sign in to this application or call any of its endpoints. Public lets everybody in." />
                  </Form.Text>
                </RoleSelect>
              </Col>
              <Col md={6}>
                <RoleSelect
                  id="appMaxRole"
                  label={t("Maximum role")}
                  value={maxRole}
                  roles={roles}
                  onChange={setMaxRole}
                >
                  <Form.Text muted>
                    <T text="Nobody holds a more privileged role while using this application: an admin is served as this role. Admin caps nobody." />
                  </Form.Text>
                </RoleSelect>
              </Col>
            </Row>
            <Form.Group className="mb-3" controlId="appAccessIf">
              <Form.Label>
                <T text="Access condition" />
              </Form.Label>
              <Form.Control
                as="textarea"
                rows={2}
                className="font-monospace"
                value={accessIf}
                placeholder={t("Example: user.department === \"Finance\"")}
                onChange={(e) => setAccessIf(e.target.value)}
              />
              <Form.Text muted>
                <T
                  text="A formula that must hold for anyone to use this app, with {user} in scope ({null} when signed out), or a time condition. Uses the user's own role, before the maximum above. Blank: no condition."
                  values={{ user: <code>user</code>, null: <code>null</code> }}
                />
              </Form.Text>
            </Form.Group>
          </>
        );
      case "identity_provider":
        return (
          <Form.Group className="mb-3" controlId="appIdentityProvider">
            <h5 className="mt-2">
              <T text="Identity provider" />
            </h5>
            <Form.Check
              type="switch"
              checked={identityProvider}
              onChange={(e) => setIdentityProvider(e.target.checked)}
              label={t("Let other services sign people in with this application's users (OpenID Connect)")}
            />
            <Form.Text muted>
              <T text="Registered services send people here to sign in, and get their identity back. Who may sign in is what this application's access settings allow." />
            </Form.Text>
          </Form.Group>
        );
      case "guest_sessions":
        return (
          <Form.Group className="mb-3" controlId="appGuestSessions">
            <Form.Check
              type="switch"
              checked={guestSessions}
              onChange={(e) => setGuestSessions(e.target.checked)}
              label={t("Guest sessions: visitors who are not signed in may keep rows of their own")}
            />
            {guestSessions && (
              <Row className="mt-2">
                <Col md={4}>
                  <Form.Label>
                    <T text="A guest session lasts (days)" />
                  </Form.Label>
                  <Form.Control
                    type="number"
                    min={1}
                    max={3650}
                    value={guestDays}
                    onChange={(e) => setGuestDays(e.target.value)}
                  />
                </Col>
              </Row>
            )}
            <Form.Text muted>
              <T
                text="Started by calling {start} when a visitor first needs one (e.g. a basket's first item). Tables own their rows with {formula}. Signing in ends it, and the login event names it so a trigger can move the rows."
                values={{
                  start: <code>api.startGuestSession()</code>,
                  formula: <code>session_id === session.id</code>,
                }}
              />
            </Form.Text>
          </Form.Group>
        );
      case "api_tokens":
        return (
          <Form.Group className="mb-3" controlId="appApiTokens">
            <h5 className="mt-2">
              <T text="API tokens" />
            </h5>
            <Form.Check
              type="switch"
              checked={apiTokens}
              onChange={(e) => setApiTokens(e.target.checked)}
              label={t("Users may create API tokens to call this application's API from a script, as themselves")}
            />
            {apiTokens && (
              <Row className="mt-2">
                <Col md={6}>
                  <OptionalRoleSelect
                    id="appApiTokenMinRole"
                    label={t("Who may create one")}
                    value={apiTokenMinRole}
                    blank={t("Any signed-in user")}
                    roles={roles}
                    onChange={setApiTokenMinRole}
                  />
                </Col>
              </Row>
            )}
            <Form.Text muted>
              <T
                text="A script sends the token as {header}. It can do what its user can do here, no more: the access settings above and each table's rules still decide."
                values={{ header: <code>Authorization: Bearer fsat_…</code> }}
              />
            </Form.Text>
          </Form.Group>
        );
      case "coding_agent":
        // Plan & build's provider sits with the coding agent: both choose what
        // builds the application.
        return (
          <>
            {stored && codingAgent && (
              <Form.Group className="mb-3" controlId="appCodingAgent">
                <Form.Label>{t("Coding agent")}</Form.Label>
                <Form.Select
                  value={codingAgent}
                  onChange={(e) => setCodingAgent(e.target.value as CodingAgentChoice)}
                >
                  <option value="claude" disabled={!claudeAvailable(stored)}>
                    {claudeAvailable(stored)
                      ? t("Claude Code")
                      : t("Claude Code (cannot start here)")}
                  </option>
                  <option value="agent" disabled={!builderAgent}>
                    {builderAgent
                      ? t("Built-in coding agent ({name})", { name: builderAgent })
                      : t("Built-in coding agent (none yet)")}
                  </option>
                </Form.Select>
                <Form.Text muted>
                  <T text="What Coding agent, under this application in the sidebar, opens: Claude Code in the IDE's terminal, in this application's directory, or a new chat with the application's built-in coding agent." />
                  {!claudeAvailable(stored) && stored.claude.reason && (
                    <> {t("Claude Code: {reason}.", { reason: stored.claude.reason })}</>
                  )}
                </Form.Text>
              </Form.Group>
            )}
            {moduleSettings
              .filter((m) => m.frameworks.length === 0 || m.frameworks.includes(frameworkName))
              .map((m) => (
                <ModuleSettingField
                  key={`${m.module}/${m.name}`}
                  setting={m}
                  value={moduleValues[m.name]}
                  llmProviders={llmProviders}
                  agents={agentTraits}
                  onChange={(value) =>
                    setModuleValues((values) => ({ ...values, [m.name]: value }))
                  }
                  onCreateAgent={stored ? () => createAgentFor(stored.id) : undefined}
                  application={stored?.subdomain}
                />
              ))}
          </>
        );
      case "checklists":
        return (
          <Form.Group className="mb-3" controlId="appCheckAfterBuild">
            <Form.Check
              type="switch"
              checked={checkAfterBuild}
              onChange={(e) => setCheckAfterBuild(e.target.checked)}
              label={t("Run this application's checklists after each build")}
            />
            <Form.Text muted>
              <T text="Every enabled checklist runs after a full build, and the build reports how they went. Mail, webhooks and payment calls made during a run are kept on the run instead of sent." />
            </Form.Text>
          </Form.Group>
        );
      default:
        // The screens (views, pages, library) are routes of their own, and
        // the translations editor is shown after the form.
        return null;
    }
  };

  // A new application is created from its first tab, and its tables: a
  // scaffolded project is generated against the tables it has when it is
  // created, so they are chosen here rather than after.
  const groups = current
    ? createGroups(groupsToRender(current, tabSettings.length > 0), !appId)
    : [];
  // The translations editor has its own form and Save, so it goes after this
  // one rather than inside it.
  const showTranslations = Boolean(appId) && groups.includes("translations");
  // So is the identity provider's clients panel: its actions are requests of
  // their own, not fields of the application.
  const showIdentityProvider = Boolean(appId) && groups.includes("identity_provider");
  // And the users' API tokens, which an admin revokes one at a time.
  const showApiTokens = Boolean(appId) && groups.includes("api_tokens");

  /** Open tab `onTab`, leaving the search, at the first part it found there. */
  const openTab = (onTab: SettingsTab, section: HTMLElement | null) => {
    const first = section?.querySelector<HTMLElement>("[data-search-unit]:not([hidden])");
    const link = stored && settingsTabLinks(stored.id, layout).find((l) => l.id === onTab.id);
    setQuery("");
    setFocusTarget(first?.id ?? null);
    if (link) navigate(link.href.slice(1));
  };

  const searchBox = stored && (
    <div className="file-search settings-search">
      <span className="file-search-icon text-muted">
        <IconSearch className="icon-2" />
      </span>
      <Form.Control
        ref={searchRef}
        type="search"
        className="file-search-input"
        value={query}
        placeholder={t("Search application settings")}
        aria-label={t("Search application settings")}
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") setQuery("");
        }}
      />
    </div>
  );

  // What a search finds besides the form: the tabs that are a screen of their
  // own (Views, Pages, Library, Translations), by their label, and the
  // translations editor a form tab holds.
  const elsewhere = stored
    ? settingsTabLinks(stored.id, layout).filter((link, i) => {
        const tabHere = layout[i];
        if (isFormTab(tabHere)) return false;
        return holdsAll(words, [settingsTabLabel(link.label, t)]);
      })
    : [];
  if (
    stored &&
    layout.some((tabHere) => isFormTab(tabHere) && tabHere.groups.includes(GROUP_TRANSLATIONS)) &&
    holdsAll(words, [t("Translations")])
  ) {
    elsewhere.push({
      id: GROUP_TRANSLATIONS,
      label: "Translations",
      href: `#/applications/${encodeURIComponent(stored.id)}/translations`,
    });
  }

  const formProps = {
    onSubmit: submit,
    onChangeCapture: (e: FormEvent) => noteChange(e.target),
    onClickCapture: (e: { target: EventTarget }) => noteChange(e.target),
  };

  return (
    <>
      <PageHeader
        crumbs={applicationsCrumbs(t)}
        title={appId ? stored?.name || t("Edit application") : t("New application")}
        actions={
          <div className="d-flex align-items-center gap-3">
            {appId && <SaveStatus state={saveState} />}
            <Button variant="outline-secondary" onClick={() => navigate("/applications")}>
              <IconArrowLeft className="icon-2" />
              <T text="Back" />
            </Button>
          </div>
        }
      />
      <PageBody>
        {stored && (
          <ApplicationTabs
            app={{ id: stored.id, settings_tabs: layout }}
            active={searching ? "" : (current?.id ?? "")}
            search={searchBox}
            onSelect={() => setQuery("")}
          />
        )}
        {stored && <UnknownFrameworkAlert app={stored} />}
        {error && <Alert variant="danger">{error}</Alert>}
        {saveState.kind === "error" && (
          <Alert variant="danger">
            {t("Not saved: {reason}", { reason: saveState.message })}
            {outdated && (
              <div className="mt-2">
                <Button size="sm" variant="outline-danger" onClick={() => window.location.reload()}>
                  <T text="Reload" />
                </Button>
              </div>
            )}
          </Alert>
        )}
        {settingsWarnings.map((warning) => (
          <Alert key={warning} variant="warning">
            {warning}
          </Alert>
        ))}

        {searching ? (
          // Every form tab, each part editable as on its tab; the search
          // effect above hides what does not match.
          <div ref={resultsRef}>
            {layout.filter(isFormTab).map((tabHere) => (
              <section key={tabHere.id} className="mb-4" data-search-tab>
                <div className="d-flex align-items-center justify-content-between gap-2 mb-2">
                  <h3 className="mb-0" data-search-heading>
                    {settingsTabLabel(tabHere.label, t)}
                  </h3>
                  <Button
                    variant="outline-secondary"
                    size="sm"
                    onClick={(e) => openTab(tabHere, e.currentTarget.closest("section"))}
                  >
                    <T text="Open the tab" />
                  </Button>
                </div>
                <Form {...formProps}>
                  {groupsToRender(
                    tabHere,
                    fieldsOnTab(settings.general, layout, tabHere.id).length > 0,
                  ).map((group) => (
                    <div key={group} id={groupId(group)} data-search-unit>
                      {renderGroup(group, tabHere)}
                    </div>
                  ))}
                </Form>
              </section>
            ))}
            {elsewhere.length > 0 && (
              <div className="card mb-4">
                <div className="card-header">
                  <h3 className="card-title">
                    <T text="Other tabs" />
                  </h3>
                </div>
                <div className="list-group list-group-flush">
                  {elsewhere.map((link) => (
                    <a
                      key={link.id}
                      className="list-group-item list-group-item-action"
                      href={link.href}
                      onClick={() => setQuery("")}
                    >
                      <span data-search-name>{settingsTabLabel(link.label, t)}</span>
                    </a>
                  ))}
                </div>
              </div>
            )}
            {!foundAny && (
              <p className="text-secondary">
                {t("No setting matches “{query}”.", { query: query.trim() })}
              </p>
            )}
          </div>
        ) : (
          <>
            <Form {...formProps}>
              {groups.map((group) => (
                <div key={group} id={groupId(group)}>
                  {current && renderGroup(group, current)}
                </div>
              ))}

              {!appId && (
                <Button type="submit" disabled={busy}>
                  {busy ? t("Creating…") : t("Create application")}
                </Button>
              )}
            </Form>

            {showIdentityProvider && appId && stored && (
              <IdentityProviderPanel
                appId={appId}
                subdomain={stored.subdomain}
                enabled={identityProvider}
              />
            )}
            {showApiTokens && appId && stored && (
              <ApplicationApiTokensPanel
                appId={appId}
                subdomain={stored.subdomain}
                enabled={apiTokens}
              />
            )}
            {showTranslations && appId && <ApplicationTranslations appId={appId} embedded />}
          </>
        )}
      </PageBody>
    </>
  );
}

/** The element a part of the form is in, for a search result to scroll to. */
function groupId(group: string): string {
  return `app-settings-${group}`;
}

/** The groups a tab shows: for a new application, its tables too. */
function createGroups(groups: string[], creating: boolean): string[] {
  return creating && !groups.includes("tables") ? [...groups, "tables"] : groups;
}


/** The APIs list: one card per enabled provider — its name, its mount, and the
 * settings *that provider declares*, rendered by the same `SettingsFields` a
 * framework's are (§13.3).
 *
 * Its own control rather than a `RepeatableRows` row, because an API row is no
 * longer uniform strings: two providers on one application show different
 * settings, and the difference comes from the server. There is still no
 * provider-specific code here — enabling GraphQL shows its aggregation switch
 * and its four bounds because that is what its `config_spec` says. */
function ApiRows({
  rows,
  providers,
  tables,
  onChange,
}: {
  rows: ApiRow[];
  providers: ApiProviderInfo[];
  /** The application's declared tables, sent with a custom query's check so the
   * server can refuse a name or path this app's own table routes already hold. */
  tables: string[];
  onChange: (rows: ApiRow[]) => void;
}) {
  const { t } = useT();
  const setRow = (index: number, next: ApiRow) =>
    onChange(rows.map((r, i) => (i === index ? next : r)));
  return (
    <Card className="mb-3">
      <Card.Header className="d-flex justify-content-between align-items-center">
        <span><T text="APIs" /></span>
        <Button
          size="sm"
          variant="outline-primary"
          onClick={() => onChange([...rows, blankApiRow()])}
        >
          <T text="Add" />
        </Button>
      </Card.Header>
      <Card.Body>
        {rows.length === 0 && <div className="text-muted">None.</div>}
        {rows.map((row, index) => {
          const spec = specFor(providers, row.provider);
          return (
            <div
              key={index}
              className={index > 0 ? "border-top pt-3 mt-3" : undefined}
            >
              <Row className="mb-2 align-items-end">
                <Col>
                  <Form.Label className="small mb-1"><T text="Provider" /></Form.Label>
                  {/* The registered names, from the server. An empty list — a
                      server that could not list them — leaves this the text box
                      it was: a picker that cannot be populated should not become
                      a field that cannot be filled in. */}
                  {providers.length > 0 ? (
                    <Form.Select
                      value={row.provider}
                      onChange={(e) => {
                        const provider = e.target.value;
                        setRow(index, {
                          ...row,
                          provider,
                          // Picking a provider fills an *empty* mount with that
                          // provider's usual sub-path, so the common case is one
                          // click. An admin who has typed a mount keeps it.
                          mount: row.mount.trim()
                            ? row.mount
                            : (providers.find((p) => p.name === provider)
                                ?.default_mount ?? ""),
                        });
                      }}
                    >
                      <option value=""><T text="Choose…" /></option>
                      {providers.map((p) => (
                        <option key={p.name} value={p.name}>
                          {p.label}
                        </option>
                      ))}
                      {/* A stored value this server does not register — a
                          provider from a plugin that is gone, or an older name.
                          Kept as an option so opening the form does not silently
                          change it. */}
                      {row.provider &&
                        !providers.some((p) => p.name === row.provider) && (
                          <option value={row.provider}>
                            {t("{name} (not registered)", {
                              name: row.provider,
                            })}
                          </option>
                        )}
                    </Form.Select>
                  ) : (
                    <Form.Control
                      value={row.provider}
                      placeholder={t("rest")}
                      onChange={(e) =>
                        setRow(index, { ...row, provider: e.target.value })
                      }
                    />
                  )}
                </Col>
                <Col>
                  <Form.Label className="small mb-1"><T text="Mount" /></Form.Label>
                  <Form.Control
                    value={row.mount}
                    placeholder="/api"
                    onChange={(e) =>
                      setRow(index, { ...row, mount: e.target.value })
                    }
                  />
                </Col>
                <Col xs="auto">
                  <Button
                    variant="outline-danger"
                    onClick={() => onChange(rows.filter((_, i) => i !== index))}
                  >
                    <T text="Remove" />
                  </Button>
                </Col>
              </Row>
              {spec.length > 0 && (
                <div className="ps-1">
                  <SettingsFields
                    spec={spec}
                    values={row.config}
                    idPrefix={`api-${index}`}
                    onChange={(name, v) =>
                      setRow(index, {
                        ...row,
                        config: { ...row.config, [name]: v },
                      })
                    }
                  />
                </div>
              )}
              {/* …and its custom SQL queries, when the provider serves them.
                  Offered on the provider's own say-so (`supports_custom_queries`),
                  so this screen still knows nothing about which provider REST is. */}
              {supportsCustomQueries(providers, row.provider) && (
                <CustomQueries
                  queries={row.queries}
                  tables={tables}
                  idPrefix={`api-${index}`}
                  onChange={(queries) => setRow(index, { ...row, queries })}
                />
              )}
            </div>
          );
        })}
        {providers.length > 0 && (
          <Form.Text muted>
            {providers.map((p) => (
              <div key={p.name}>
                <code>{p.name}</code> — {p.description}
              </div>
            ))}
            <div className="mt-1">
              <T text="Each provider is mounted on its own sub-path; two on the same one is refused, because a request resolves to only one of them." />
            </div>
          </Form.Text>
        )}
      </Card.Body>
    </Card>
  );
}

/** One column of a {@link RepeatableRows} list. A plain text box, unless it
 * declares `options` — then a drop-down over them, computed from the row's
 * current value so a stored value the list no longer offers can be kept and
 * shown rather than silently dropped. */
type RepeatableColumn<T> = {
  key: keyof T & string;
  label: string;
  placeholder?: string;
  /** The drop-down's options for a cell currently holding `value`. */
  options?: (value: string) => { value: string; label: string }[];
  /** Shown under a drop-down that offers nothing, saying where to fix it. */
  emptyText?: string;
};

/** A repeatable list of uniform string-field rows (static dirs), with
 * add/remove. Generic over the row shape. */
function RepeatableRows<T extends Record<string, string>>({
  title,
  rows,
  columns,
  blank,
  onChange,
}: {
  title: string;
  rows: T[];
  columns: RepeatableColumn<T>[];
  blank: T;
  onChange: (rows: T[]) => void;
}) {
  const { t } = useT();
  const setCell = (index: number, key: keyof T & string, value: string) => {
    onChange(
      rows.map((r, i) => (i === index ? ({ ...r, [key]: value } as T) : r)),
    );
  };
  return (
    <Card className="mb-3">
      <Card.Header className="d-flex justify-content-between align-items-center">
        <span>{title}</span>
        <Button
          size="sm"
          variant="outline-primary"
          onClick={() => onChange([...rows, { ...blank }])}
        >
          <T text="Add" />
        </Button>
      </Card.Header>
      <Card.Body>
        {rows.length === 0 && <div className="text-muted">None.</div>}
        {rows.map((row, index) => (
          <Row key={index} className="mb-2 align-items-end">
            {columns.map((col) => {
              // A column with `options` is a drop-down: the set is short, known
              // and already on the screen, so typing one of its members into a
              // box is asking a question whose answer is visible.
              const options = col.options?.(row[col.key]);
              return (
                <Col key={col.key}>
                  <Form.Label className="small mb-1">{col.label}</Form.Label>
                  {options ? (
                    <>
                      <Form.Select
                        value={row[col.key]}
                        onChange={(e) => setCell(index, col.key, e.target.value)}
                      >
                        <option value="">{t("Choose…")}</option>
                        {options.map((o) => (
                          <option key={o.value} value={o.value}>
                            {o.label}
                          </option>
                        ))}
                      </Form.Select>
                      {options.length === 0 && col.emptyText && (
                        <Form.Text muted>{col.emptyText}</Form.Text>
                      )}
                    </>
                  ) : (
                    <Form.Control
                      value={row[col.key]}
                      placeholder={col.placeholder}
                      onChange={(e) => setCell(index, col.key, e.target.value)}
                    />
                  )}
                </Col>
              );
            })}
            <Col xs="auto">
              <Button
                variant="outline-danger"
                onClick={() => onChange(rows.filter((_, i) => i !== index))}
              >
                <T text="Remove" />
              </Button>
            </Col>
          </Row>
        ))}
      </Card.Body>
    </Card>
  );
}

/** The buttons under a target's settings, e.g. "Generate a keystore", each
 * shown while its `show_if` holds. Pressing one sends the form's current
 * settings to the server, which runs the module's code, writes its files into
 * the store and saves the settings it returns; the form then shows them too.
 * On a new application the buttons are shown but disabled, with a note that
 * they work once it is saved: before that there is no store to write into and
 * nothing to save the settings on. */
function TargetOperationButtons({
  appId,
  target,
  operations,
  spec,
  values,
  onSettings,
  onSaved,
}: {
  appId?: string;
  target: string;
  operations: TargetOperationDecl[];
  spec: FieldSpec[];
  values: Record<string, string>;
  onSettings: (changed: Record<string, string>) => void;
  onSaved: (before: string, after: string) => void;
}) {
  const { t } = useT();
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<{
    message: string;
    store: string;
    files: string[];
    git_repo: boolean;
  } | null>(null);

  const shown = operations.filter((op) => isShown(op, spec, values));
  if (shown.length === 0) return null;

  const run = async (operation: string) => {
    if (!appId) return;
    setBusy(operation);
    setError(null);
    setResult(null);
    try {
      const done = await api.runApplicationTargetOperation(appId, target, operation, {
        config: buildConfig(spec, values),
      });
      onSaved(done.revision_before, done.revision);
      onSettings(readConfig(done.settings));
      setResult(done);
    } catch (err) {
      setError(errorMessage(err, "The operation failed."));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="border-top pt-3">
      {shown.map((op) => (
        <div key={op.name} className="mb-2">
          <Button
            variant="outline-primary"
            disabled={!appId || busy !== null}
            onClick={() => void run(op.name)}
          >
            {busy === op.name ? t("Working…") : op.label}
          </Button>
          <Form.Text muted className="d-block">
            {op.description}
          </Form.Text>
          {!appId && (
            <Form.Text className="d-block text-warning-emphasis">
              {t("Available once the application is saved: reopen it after saving to use this.")}
            </Form.Text>
          )}
        </div>
      ))}
      {error && <Alert variant="danger">{error}</Alert>}
      {result && (
        <Alert variant="success" className="mt-2">
          <div style={{ whiteSpace: "pre-wrap" }}>{result.message}</div>
          {result.files.map((path) => (
            <div key={path}>
              <a href={downloadUrl(result.store, path)} download>
                {t("Download {file}", { file: path })}
              </a>
            </div>
          ))}
          {result.git_repo && result.files.length > 0 && (
            <div className="mt-2 text-warning-emphasis">
              {t(
                "“{store}” is a git repository: {files} will be committed and pushed. Keep it out of any repository others can read.",
                { store: result.store, files: result.files.join(", ") },
              )}
            </div>
          )}
        </Alert>
      )}
    </div>
  );
}

/** The red box on an application's settings when this server does not have
 * its framework — one switched off in this release, or a module's that was
 * uninstalled. The server keeps the application but does not serve or build
 * it; nothing is shown for one whose framework it knows. */
export function UnknownFrameworkAlert({
  app,
}: {
  app: Pick<AppItem, "framework" | "framework_known">;
}) {
  const { t } = useT();
  if (app.framework_known !== false) return null;
  return (
    <Alert variant="danger" data-testid="unknown-framework">
      <Alert.Heading as="h4">
        <T text="Unknown framework" />
      </Alert.Heading>
      {t(
        "This application uses the framework “{framework}”, which this server does not have. It is not served or built until the framework is available again. You can still delete it.",
        { framework: app.framework.name },
      )}
    </Alert>
  );
}

/** One field a module adds to an application's settings (TODO-app-constructor
 * AC12.9): a text, a switch, or a choice of LLM provider or of agent. An empty
 * text or choice is stored as nothing. */
/** An agent, by name, with the traits it has and, when one is `coding`, the
 * application (by subdomain) whose project that edits, or `null` for none. */
export type AgentTraits = { name: string; traits: string[]; edits?: string | null };

/** An agent from the server as `AgentTraits`: its `coding` trait names the
 * application it edits in `config.application`. */
export function toAgentTraits(agent: { name: string; traits: Array<{ trait: string; config: unknown }> }): AgentTraits {
  const coding = agent.traits.find((tr) => tr.trait === "coding");
  const config = coding && typeof coding.config === "object" && coding.config ? coding.config : {};
  const application = (config as { application?: unknown }).application;
  return {
    name: agent.name,
    traits: agent.traits.map((tr) => tr.trait),
    edits: coding ? (typeof application === "string" && application ? application : null) : undefined,
  };
}

/** The agents a module's `agent` setting offers: those with every trait it
 * asks for (`traits`), or all of them when it asks for none. */
export function agentsFor(setting: ModuleSetting, agents: AgentTraits[]): AgentTraits[] {
  const wanted = setting.traits ?? [];
  return agents.filter((a) => wanted.every((t) => a.traits.includes(t)));
}

export function ModuleSettingField({
  setting,
  value,
  llmProviders,
  agents,
  onChange,
  onCreateAgent,
  application,
}: {
  setting: ModuleSetting;
  value: unknown;
  llmProviders: string[];
  /** Every agent; an `agent` setting offers those `agentsFor` allows. */
  agents: AgentTraits[];
  onChange: (value: unknown) => void;
  /** Creates an agent that builds the application and answers its name: the
   * button beside an `agent` setting that declares `create`. Absent until the
   * application is saved, since there is no application to build yet. */
  onCreateAgent?: () => Promise<string>;
  /** The saved application's subdomain. A setting that asks for the `coding`
   * trait marks the agents whose `coding` edits another application, or none. */
  application?: string;
}) {
  const { t } = useT();
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<string | null>(null);
  const [createError, setCreateError] = useState<string | null>(null);
  const create = async () => {
    if (!onCreateAgent) return;
    setCreating(true);
    setCreateError(null);
    try {
      const name = await onCreateAgent();
      setCreated(name);
      onChange(name);
    } catch (err) {
      setCreateError(errorMessage(err, t("Could not create the agent.")));
    } finally {
      setCreating(false);
    }
  };
  const offersCreate = setting.kind === "agent" && setting.create && onCreateAgent !== undefined;
  const id = `moduleSetting-${setting.module}-${setting.name}`;
  const help = setting.description ? (
    <Form.Text muted>
      {setting.description} {t("(from the module {module})", { module: setting.module })}
    </Form.Text>
  ) : (
    <Form.Text muted>{t("(from the module {module})", { module: setting.module })}</Form.Text>
  );
  if (setting.kind === "switch") {
    return (
      <Form.Group className="mb-3" controlId={id}>
        <Form.Check
          type="switch"
          label={setting.label}
          checked={value === true}
          onChange={(e) => onChange(e.target.checked)}
        />
        {help}
      </Form.Group>
    );
  }
  const text = typeof value === "string" ? value : "";
  const choices = setting.kind === "agent" ? agentsFor(setting, agents).map((a) => a.name) : llmProviders;
  // An offered agent as shown: marked when the setting wants an agent that
  // edits this application and its `coding` edits another, or none.
  const marksCoding = setting.kind === "agent" && (setting.traits ?? []).includes("coding") && !!application;
  const labelOf = (name: string): string => {
    const edits = marksCoding ? agents.find((a) => a.name === name)?.edits : undefined;
    if (edits === undefined || edits === application) return name;
    return edits === null
      ? t("{agent} (edits no application)", { agent: name })
      : t("{agent} (edits another application)", { agent: name });
  };
  // The value stored, when it is not offered: an agent without the traits, or
  // one gone. Shown as it is, so opening the form does not change it.
  const unoffered =
    !text || choices.includes(text)
      ? null
      : setting.kind === "agent" && agents.some((a) => a.name === text)
        ? t("{agent} (lacks the traits this needs)", { agent: text })
        : text;
  return (
    <Form.Group className="mb-3" controlId={id}>
      <Form.Label>{setting.label}</Form.Label>
      {setting.kind === "llm_provider" || setting.kind === "agent" ? (
        <div className="d-flex align-items-center gap-2">
          <Form.Select value={text} onChange={(e) => onChange(e.target.value || undefined)}>
            <option value="">{t("None chosen")}</option>
            {unoffered === null ? null : <option value={text}>{unoffered}</option>}
            {choices.map((name) => (
              <option key={name} value={name}>
                {labelOf(name)}
              </option>
            ))}
          </Form.Select>
          {offersCreate && (
            <Button
              variant="outline-primary"
              size="sm"
              className="flex-shrink-0 text-nowrap"
              disabled={creating}
              onClick={() => void create()}
            >
              <IconPlus className="icon-2" />
              <T text="Create an agent" />
            </Button>
          )}
        </div>
      ) : (
        <Form.Control value={text} onChange={(e) => onChange(e.target.value || undefined)} />
      )}
      {help}
      {created && text === created && (
        <Form.Text className="d-block text-success">
          {t("Created {agent}, which builds this application. Save to keep it chosen.", { agent: created })}
        </Form.Text>
      )}
      {createError && <Form.Text className="d-block text-danger">{createError}</Form.Text>}
    </Form.Group>
  );
}
