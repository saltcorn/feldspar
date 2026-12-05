// Settings screen: the values in `_fd_config`, rendered from their declarations —
// and, beside them, backup and restore.
//
// The screen is **tabbed**, and the tabs are **the sections the server declared**,
// plus Modules, Checklists, Backup and System. That is the whole of what this screen knows about how settings are
// grouped: a section arriving from the server gets a tab labelled with its own
// label, and nothing here names `ssl` or `email`. Backup is the exception because
// it is not a section at all — it is the pair of operations that produce and
// consume a file — and it keeps the end of the strip, where an admin expects it.
//
// A settings tab knows **nothing about any particular setting**. The server sends
// sections, each with a list of fields carrying the same declaration a file store's
// backend or an LLM provider sends (`settings.tsx`'s `FieldSpec`), plus a sentence
// of help; this renders whatever arrives and posts back what was edited. Adding a
// setting is a Rust declaration and a redeployed server — there is no matching
// change here, which is the point of declaring settings as data (§6.2, §13.5).
//
// What is worth naming because it is not obvious from the code:
//
// - **A setting saves as it is edited** (`settingsSaving.ts`): a checkbox or a
//   choice at once, a typed value when the admin leaves the box or presses
//   Enter. One save at a time, through the same `Autosaver` an application's
//   form uses, and each save sends only the settings it is about — the server
//   merges them over what it has stored.
// - **Except the settings the server holds for Apply** (`applied`): the TLS and
//   Email sections, which the server checks together — `custom` mode with no
//   certificate, an SMTP username with no password — so saving each box as it
//   was typed would be refused half-way through a correct edit; and the admin
//   subdomain, whose save moves the admin UI. Their card has an Apply button at
//   the top right, primary while the card holds unsaved changes and disabled
//   while it does not. The message a refusal shows is the server's own, because
//   "the certificate and private key do not match" is worth more than anything
//   this screen could invent.
// - **The values live in this component** rather than in each card, so an edit
//   waiting for Apply survives switching tabs.
// - **A secret arrives as the sentinel** and is sent back only when the admin
//   types over it, which is how the private key stays editable without ever
//   being sent to the browser (`SettingField` handles the input itself).
//
// **Search** (`settingsSearch.ts`): a box beside the tabs finds settings on
// every tab at once, by label, help or key, and shows them as editable cards in
// place of the tab, saving as the tab would. The panels and tabs that are not
// settings (Build hosts, Backup, Restart, …) are found as places to open. `/`
// focuses the box, Esc clears it, and opening a result's tab scrolls to the
// setting and flashes it.
//
// Two saves are asked about first. **Share sign-in between applications**
// (Authentication): changing it ends every session, the admin's own included,
// so the switch waits for a confirmation that says so (Cancel puts it back), and
// afterwards the screen reloads into the sign-in page rather than failing its
// next call. And **the admin subdomain**: applying a new one moves this screen
// to another host, which the confirmation names before it happens.

import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";
import Spinner from "react-bootstrap/Spinner";

import { api, errorMessage } from "../api";
import { ADMIN_SUBDOMAIN, adminMoved } from "../adminAddress";
import { ApplyButton } from "../ApplyButton";
import { Autosaver, type SaveState } from "../autosave";
import { SaveStatus } from "../SaveStatus";
import type { GetSettingsResponse, ListModulesResponse } from "../client";
import { IconSearch } from "../icons";
import { AlertBody, PageBody, PageHeader } from "../layout";
import {
  SettingField,
  buildConfig,
  initialValues,
  isShown,
  readConfig,
  type FieldSpec,
} from "../settings";
import {
  afterSave,
  appliedFields,
  autosavedFields,
  mixesModes,
  saveMode,
  unsavedNames,
  type SettingSpec,
} from "../settingsSaving";
import { Marked } from "../Marked";
import type { PanelHeading, Translate } from "../panelHeading";
import { panelId, SECTION_PANELS, type PanelContext } from "../settingsPanels";
import { matchRanges, optionTexts, queryWords, searchSettings, type SearchPlace, type SearchResult } from "../settingsSearch";
import { AdminMove } from "./AdminMove";
import { BACKUP_TAB_HEADINGS, BackupTab } from "./BackupTab";
import { bundledCardId, moduleCardId, MODULES_TAB_HEADINGS, ModulesTab } from "./ModulesTab";
import { Checklists } from "./Checklists";
import { SYSTEM_TAB_HEADINGS, SystemTab } from "./SystemTab";
import { T, useT } from "../i18n";

/** One section as the API describes it. */
type Section = GetSettingsResponse["sections"][number];

/** Every field of every section, flattened — what a field's `show_if` may
 * name, and what a save's payload is built against. */
export function allFields(sections: Section[]): SettingSpec[] {
  return sections.flatMap((section) => section.fields);
}

/** What a save sends: each setting in `spec`, with an emptied box as `null`.
 *
 * `buildConfig` drops an empty optional value, which is right where a config is
 * stored as one bag (the whole bag is replaced, so a dropped key is a cleared
 * one) and wrong here, where each setting is its own row: an omitted key would
 * mean "leave it as it was", and clearing a box would do nothing at all. `null`
 * is what the server reads as "clear this setting", returning it to its
 * declared default. */
export function settingsPayload(
  spec: FieldSpec[],
  values: Record<string, string>,
): Record<string, unknown> {
  const payload: Record<string, unknown> = { ...buildConfig(spec, values) };
  for (const field of spec) {
    if (!(field.name in payload)) payload[field.name] = null;
  }
  return payload;
}

/** The setting whose change signs everyone out
 * (`sc_config::SHARED_SESSION_COOKIE`): a session cookie already in a browser
 * keeps the scope it was given, so the server ends every session when the
 * scope changes. */
export const SHARED_SESSION_COOKIE = "shared_session_cookie";

/** Whether saving `values` over what is `stored` changes whether the session
 * cookie is shared, and so signs everyone out — the admin saving it included.
 * A checkbox never saved reads as its default, off. */
export function signsEveryoneOut(
  stored: Record<string, string>,
  values: Record<string, string>,
): boolean {
  const on = (v: string | undefined) => v === "true";
  return on(stored[SHARED_SESSION_COOKIE]) !== on(values[SHARED_SESSION_COOKIE]);
}

/** The Backup tab's identity: one of the two tabs that are not declared
 * sections, and therefore one of the two names this screen still has to hold. */
export const BACKUP_TAB = "backup";

/** The Modules tab's identity — the other one.
 *
 * Not a settings section because it is not a bag of values: it is a list of
 * installed things, each with its own settings form read from the module's own
 * declaration. It sits beside Backup for the same reason Backup does — it is
 * about the *installation* rather than about anything in it. */
export const MODULES_TAB = "modules";

/** The Checklists tab's identity: the Data Layer's checklists, the ones with
 * no application (TODO-checklists C1.16). A list of records, like Modules, not
 * a bag of values; an application's checklists stay under that application. */
export const CHECKLISTS_TAB = "checklists";

/** The System tab's identity: which build this is, what the process is doing
 * to the machine, and the two acts on the whole installation — Restart and
 * Clear all. Facts about the running server, not settings; last in the strip. */
export const SYSTEM_TAB = "system";

/** Which tab is showing: a section's `name`, or {@link BACKUP_TAB}. */
export type SettingsTab = string;

/** One entry in the tab strip. */
export type TabSpec = { id: SettingsTab; label: string };

/** The tabs this screen has, in the order they are shown: one per declared
 * section, then Modules, Checklists, Backup and System.
 *
 * A pure function of the sections, so what an admin sees is exactly what the
 * server declared — a section with no tab, or a tab with no section, cannot
 * happen because there is nowhere for either to come from. */
export function settingsTabs(sections: Section[]): TabSpec[] {
  return [
    ...sections.map((section) => ({ id: section.name, label: section.label })),
    { id: MODULES_TAB, label: "Modules" },
    { id: CHECKLISTS_TAB, label: "Checklists" },
    { id: BACKUP_TAB, label: "Backup" },
    { id: SYSTEM_TAB, label: "System" },
  ];
}

/** Which tab a freshly loaded screen opens on: the first settings section, and
 * Backup only when the server declared no sections at all. */
export function initialTab(sections: Section[], requested?: string | null): SettingsTab {
  if (requested && settingsTabs(sections).some((entry) => entry.id === requested)) {
    return requested;
  }
  return sections.length > 0 ? sections[0].name : MODULES_TAB;
}

/** The tab a `/settings/<tab>` route asks for, or `null` for plain `/settings`.
 * What a screen elsewhere links to when "back" means one tab of this one — the
 * checklist screens' way back to the Checklists tab. */
export function settingsTabFromPath(path: string): string | null {
  const match = path.match(/^\/settings\/([^/]+)$/);
  return match ? decodeURIComponent(match[1]) : null;
}

/** The route that opens this screen on `tab`. */
export function settingsTabPath(tab: SettingsTab): string {
  return `/settings/${encodeURIComponent(tab)}`;
}

/** One save of the settings that save as they are edited: the payload, and the
 * form's text it was built from, so the answer can tell which boxes the admin
 * has typed into since. */
type AutosaveBody = { values: Record<string, unknown>; form: Record<string, string> };

/** What the autosaver is handed for the form showing `values`: every setting
 * that saves as it is edited, as the form holds it. Compared against the last
 * save by the autosaver, so a commit that changed nothing sends nothing. */
function autosaveBody(spec: SettingSpec[], values: Record<string, string>): AutosaveBody {
  const fields = autosavedFields(spec);
  const form: Record<string, string> = {};
  for (const field of fields) form[field.name] = values[field.name] ?? "";
  return { values: settingsPayload(fields, values), form };
}

/** A question the screen is asking before a save. */
type Confirming = { kind: "sign-out" } | { kind: "move"; section: string } | null;

export function Settings({ requestedTab = null }: { requestedTab?: string | null }) {
  const { t } = useT();
  // The sections are loaded *here* rather than inside a panel because the tab
  // strip is derived from them: a screen whose panels fetched their own could
  // not name its own tabs.
  const [sections, setSections] = useState<Section[] | null>(null);
  // What the form shows, and what the server last said is *stored*. Mirrored
  // in refs because a save's answer and the handlers that start one must read
  // the newest of both, not the render they were created in.
  const [values, setValues] = useState<Record<string, string>>({});
  const [stored, setStored] = useState<Record<string, string>>({});
  const valuesRef = useRef(values);
  const storedRef = useRef(stored);
  const sectionsRef = useRef<Section[]>([]);
  // The keys this host's `feldspar.toml` pins: shown, never editable.
  const [hostKeys, setHostKeys] = useState<string[]>([]);
  const [tab, setTab] = useState<SettingsTab>(BACKUP_TAB);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveState, setSaveState] = useState<SaveState>({ kind: "idle" });
  // The card whose Apply is in flight, the last one applied, and why one was
  // refused — each shown in that card.
  const [applying, setApplying] = useState<string | null>(null);
  const [applied, setApplied] = useState<string | null>(null);
  const [applyError, setApplyError] = useState<{ section: string; message: string } | null>(
    null,
  );
  // Whether the last save moved the admin UI to another host, which opens the
  // dialog that waits for the new address and then goes there.
  const [moving, setMoving] = useState(false);
  const [confirming, setConfirming] = useState<Confirming>(null);
  // What the search box holds, and the element (a setting, a module's card) to
  // scroll to once the tab a search result opened is showing.
  const [query, setQuery] = useState("");
  const [focusTarget, setFocusTarget] = useState<string | null>(null);
  // The modules, for the search: read when a search starts, once.
  const [moduleList, setModuleList] = useState<ListModulesResponse | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);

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

  // A result's tab is showing: bring its element into view and flash it. The
  // Modules tab reads its list after it mounts, so the card may come a moment
  // later; it is looked for for three seconds. Once found it is kept in view
  // while the tab settles — the panels above it read their state from the
  // server and grow, which would push it down — until the admin scrolls.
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
      // Not stopped by this effect's cleanup, which clearing the target runs
      // at once: it stops itself.
      keepInView(el);
      // A panel's own card, rather than the box around it, which the card's
      // background would hide.
      const flashed = el.querySelector<HTMLElement>(".card") ?? el;
      flashed.classList.add("settings-field-flash");
      window.setTimeout(() => flashed.classList.remove("settings-field-flash"), 2000);
    };
    find();
    return () => window.clearTimeout(timer);
  }, [focusTarget, tab]);

  const searchStarted = query.trim() !== "";
  useEffect(() => {
    if (!searchStarted || moduleList) return;
    api.listModules().then(setModuleList, () => {
      // Search the settings without them.
    });
  }, [searchStarted, moduleList]);

  /** Open `tab`, leaving the search, and scroll to the element `target`. */
  const openTab = (next: SettingsTab, target?: string) => {
    setQuery("");
    setTab(next);
    setFocusTarget(target ?? null);
  };

  const show = (next: Record<string, string>) => {
    valuesRef.current = next;
    setValues(next);
  };

  /** Take a save's answer: what is stored now, and the saved boxes as stored. */
  const land = (
    response: GetSettingsResponse,
    names: string[],
    sent: Record<string, string>,
  ): boolean => {
    const before = storedRef.current;
    const after = readConfig(response.values);
    // The session this screen runs on has ended: reloading is what shows the
    // sign-in page, and there is nothing left to follow a move with.
    if (signsEveryoneOut(before, after)) {
      window.location.reload();
      return false;
    }
    // Compared as stored, before and after: the server has already moved the
    // admin UI by the time this answer arrives.
    if (adminMoved(before, after)) setMoving(true);
    storedRef.current = after;
    sectionsRef.current = response.sections;
    setStored(after);
    setSections(response.sections);
    setHostKeys(response.host_keys);
    const fresh = initialValues(allFields(response.sections), after);
    show(afterSave(names, sent, valuesRef.current, fresh));
    return true;
  };

  const saverRef = useRef<Autosaver<AutosaveBody> | null>(null);
  if (!saverRef.current) {
    saverRef.current = new Autosaver<AutosaveBody>(
      async (body) => {
        const response = await api.updateSettings({ values: body.values });
        land(response, Object.keys(body.form), body.form);
      },
      setSaveState,
      (err) => errorMessage(err, t("Could not save the settings.")),
    );
  }

  useEffect(() => {
    void (async () => {
      try {
        const response = await api.getSettings();
        const config = readConfig(response.values);
        const spec = allFields(response.sections);
        const initial = initialValues(spec, config);
        storedRef.current = config;
        sectionsRef.current = response.sections;
        setSections(response.sections);
        setStored(config);
        setHostKeys(response.host_keys);
        show(initial);
        setTab(initialTab(response.sections, requestedTab));
        // What was loaded is stored: not a change to save.
        saverRef.current?.baseline(autosaveBody(spec, initial));
      } catch {
        setLoadError(t("Could not load the settings."));
      }
    })();
    // Leaving the screen saves what is waiting.
    return () => {
      void saverRef.current?.flush();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** Save the settings that save as they are edited, as `next` has them. */
  const autosave = (next: Record<string, string>) => {
    saverRef.current?.change(autosaveBody(allFields(sectionsRef.current), next), 0);
  };

  const onChange = (field: SettingSpec, value: string) => {
    const next = { ...valuesRef.current, [field.name]: value };
    show(next);
    if (applied) setApplied(null);
    if (saveMode(field) !== "change") return;
    // The one switch that signs everyone out asks first; Cancel puts it back.
    if (signsEveryoneOut(storedRef.current, next)) setConfirming({ kind: "sign-out" });
    else autosave(next);
  };

  const onCommit = (field: SettingSpec, value: string) => {
    if (saveMode(field) !== "commit") return;
    const next = { ...valuesRef.current, [field.name]: value };
    show(next);
    autosave(next);
  };

  /** Apply one card's held settings: the ones the admin has changed. */
  const apply = async (section: Section, confirmed = false) => {
    const held = appliedFields(section.fields);
    const names = unsavedNames(held, storedRef.current, valuesRef.current);
    if (names.length === 0) return;
    // Applying a new admin subdomain moves this screen: said before it does.
    if (
      !confirmed &&
      names.includes(ADMIN_SUBDOMAIN) &&
      adminMoved(storedRef.current, valuesRef.current)
    ) {
      setConfirming({ kind: "move", section: section.name });
      return;
    }
    setConfirming(null);
    setApplying(section.name);
    setApplyError(null);
    setApplied(null);
    try {
      // After whatever is still autosaving, so the two never race.
      await saverRef.current?.flush();
      const sent = valuesRef.current;
      const response = await api.updateSettings({
        values: settingsPayload(
          held.filter((field) => names.includes(field.name)),
          sent,
        ),
      });
      if (land(response, names, sent)) setApplied(section.name);
    } catch (e) {
      setApplyError({
        section: section.name,
        message: errorMessage(e, t("Could not save the settings.")),
      });
    } finally {
      setApplying(null);
    }
  };

  const confirmSignOut = () => {
    setConfirming(null);
    autosave(valuesRef.current);
  };

  const cancelSignOut = () => {
    setConfirming(null);
    const saved = initialValues(allFields(sectionsRef.current), storedRef.current);
    show({ ...valuesRef.current, [SHARED_SESSION_COOKIE]: saved[SHARED_SESSION_COOKIE] ?? "" });
  };

  if (!sections) {
    return (
      <>
        <PageHeader pretitle={t("Administration")} title={t("Settings")} />
        <PageBody>
          {loadError ? (
            <Alert variant="danger">{loadError}</Alert>
          ) : (
            <Spinner animation="border" role="status" />
          )}
        </PageBody>
      </>
    );
  }

  const spec = allFields(sections);
  const searching = query.trim() !== "";
  const onSettingsTab = searching || sections.some((section) => section.name === tab);
  const results = searching
    ? searchSettings(sections, query, [
        ...settingsPlaces(sections, t, { values, stored }),
        ...modulePlaces(moduleList, t),
      ])
    : null;
  const movingTo = (values[ADMIN_SUBDOMAIN] ?? "").trim().toLowerCase();

  return (
    <>
      <PageHeader
        pretitle={t("Administration")}
        title={t("Settings")}
        actions={onSettingsTab ? <SaveStatus state={saveState} /> : undefined}
      />
      <PageBody>
        {/* Hand-built rather than react-bootstrap's `Tabs`, for the reason the
            multi-select is hand-built: the admin SPA is served under a strict CSP
            with no inline styles, and these are Tabler's own `.nav-underline` classes
            with nothing but classes doing the work. Each panel is mounted only
            while it is showing, which is what makes the Backup tab's first render
            the thing that loads its options. */}
        <div className="d-flex flex-wrap align-items-center gap-2 mb-3">
          <ul className="nav nav-underline flex-grow-1" role="tablist">
            {settingsTabs(sections).map((entry) => (
              <li className="nav-item" key={entry.id} role="presentation">
                <button
                  type="button"
                  id={`settings-tab-${entry.id}`}
                  className={`nav-link${!searching && tab === entry.id ? " active" : ""}`}
                  role="tab"
                  aria-selected={!searching && tab === entry.id}
                  onClick={() => openTab(entry.id)}
                >
                  {entry.label}
                </button>
              </li>
            ))}
          </ul>
          <div className="file-search settings-search">
            <span className="file-search-icon text-muted">
              <IconSearch className="icon-2" />
            </span>
            <Form.Control
              ref={searchRef}
              type="search"
              className="file-search-input"
              value={query}
              placeholder={t("Search settings")}
              aria-label={t("Search settings")}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setQuery("");
              }}
            />
          </div>
        </div>

        {results && (
          <SearchResults
            query={query}
            results={results}
            saveError={saveState.kind === "error" ? saveState.message : null}
            onOpen={openTab}
            card={(section, fields) => (
              <SectionCard
                section={section as Section}
                spec={spec}
                values={values}
                stored={stored}
                hostKeys={hostKeys}
                applying={applying === section.name}
                busy={applying !== null}
                applied={applied === section.name}
                applyError={applyError?.section === section.name ? applyError.message : null}
                onDismissApplied={() => setApplied(null)}
                onChange={onChange}
                onCommit={onCommit}
                onApply={() => void apply(section as Section)}
                only={fields}
                marks={queryWords(query)}
                onOpen={() => openTab(section.name, fields?.[0] && `settings-field-${fields[0]}`)}
              />
            )}
          />
        )}

        {!searching && sections.map((section) => (
          <TabPanel id={section.name} showing={tab} key={section.name}>
            {saveState.kind === "error" && (
              <Alert variant="danger">
                <AlertBody>{t("Not saved: {reason}", { reason: saveState.message })}</AlertBody>
              </Alert>
            )}
            <SectionCard
              section={section}
              spec={spec}
              values={values}
              stored={stored}
              hostKeys={hostKeys}
              applying={applying === section.name}
              busy={applying !== null}
              applied={applied === section.name}
              applyError={applyError?.section === section.name ? applyError.message : null}
              onDismissApplied={() => setApplied(null)}
              onChange={onChange}
              onCommit={onCommit}
              onApply={() => void apply(section)}
            />
            {/* Whatever this section has beyond its fields — the Email tab's
                test message. Outside the card on purpose: it is a different
                verb, and it acts on what is *stored*. */}
            <SectionExtra name={section.name} stored={stored} values={values} />
          </TabPanel>
        ))}
        <TabPanel id={MODULES_TAB} showing={searching ? "" : tab}>
          <ModulesTab />
        </TabPanel>
        <TabPanel id={CHECKLISTS_TAB} showing={searching ? "" : tab}>
          <Checklists appId={null} />
        </TabPanel>
        <TabPanel id={BACKUP_TAB} showing={searching ? "" : tab}>
          <BackupTab />
        </TabPanel>
        <TabPanel id={SYSTEM_TAB} showing={searching ? "" : tab}>
          {/* Clear all is at the bottom of this tab, with Restart: the acts on
              the whole installation rather than on anything in it. */}
          <SystemTab />
        </TabPanel>
        {moving && <AdminMove onClose={() => setMoving(false)} />}
        <Modal show={confirming?.kind === "sign-out"} onHide={cancelSignOut} centered>
          <Modal.Header closeButton>
            <Modal.Title>
              <T text="You will be signed out" />
            </Modal.Title>
          </Modal.Header>
          <Modal.Body>
            <p className="mb-0">
              <T text="Changing whether applications share a sign-in ends every session, yours included. Everyone, you as well, will need to sign in again." />
            </p>
          </Modal.Body>
          <Modal.Footer>
            <Button variant="secondary" onClick={cancelSignOut}>
              <T text="Cancel" />
            </Button>
            <Button onClick={confirmSignOut}>
              <T text="Save and sign out" />
            </Button>
          </Modal.Footer>
        </Modal>
        <Modal show={confirming?.kind === "move"} onHide={() => setConfirming(null)} centered>
          <Modal.Header closeButton>
            <Modal.Title>
              <T text="Move the admin UI?" />
            </Modal.Title>
          </Modal.Header>
          <Modal.Body>
            <p className="mb-0">
              {movingTo ? (
                <T
                  text="The admin UI will be served on the subdomain {subdomain} from now on. This page waits for the new address to answer, then takes you there."
                  values={{ subdomain: <code>{movingTo}</code> }}
                />
              ) : (
                <T text="The admin UI will be served on the base domain from now on. This page waits for the new address to answer, then takes you there." />
              )}
            </p>
          </Modal.Body>
          <Modal.Footer>
            <Button variant="secondary" onClick={() => setConfirming(null)}>
              <T text="Cancel" />
            </Button>
            <Button
              onClick={() => {
                const section = sections.find(
                  (s) => confirming?.kind === "move" && s.name === confirming.section,
                );
                if (section) void apply(section, true);
              }}
            >
              <T text="Move" />
            </Button>
          </Modal.Footer>
        </Modal>
      </PageBody>
    </>
  );
}

/** One tab's contents, rendered only while its tab is the one selected. */
function TabPanel({
  id,
  showing,
  children,
}: {
  id: SettingsTab;
  showing: SettingsTab;
  children: ReactNode;
}) {
  if (id !== showing) return null;
  return (
    <div role="tabpanel" aria-labelledby={`settings-tab-${id}`}>
      {children}
    </div>
  );
}

/** One section's heading, explanation and controls — with, when it holds
 * settings for Apply, the Apply button at the right of its title row. */
function SectionCard({
  section,
  spec,
  values,
  stored,
  hostKeys,
  applying,
  busy,
  applied,
  applyError,
  onDismissApplied,
  onChange,
  onCommit,
  onApply,
  only,
  marks,
  onOpen,
}: {
  section: Section;
  /** Every section's fields: what a field's `show_if` may name. */
  spec: SettingSpec[];
  values: Record<string, string>;
  stored: Record<string, string>;
  hostKeys: string[];
  applying: boolean;
  busy: boolean;
  applied: boolean;
  applyError: string | null;
  onDismissApplied: () => void;
  onChange: (field: SettingSpec, value: string) => void;
  onCommit: (field: SettingSpec, value: string) => void;
  onApply: () => void;
  /** A search result: only these fields, by name (all when absent). */
  only?: string[];
  /** A search result: the query's words, marked where they are found. */
  marks?: string[];
  /** A search result's way to its tab. */
  onOpen?: () => void;
}) {
  const { t } = useT();
  const pinned = t(
    "Set in this server's feldspar.toml, which wins over this screen. Change it there and restart the server.",
  );
  const fields: SettingSpec[] = section.fields;
  const held = appliedFields(fields);
  const dirty = unsavedNames(held, stored, values).length > 0;
  const mixed = mixesModes(fields);
  const formId = `settings-${section.name}-apply`;
  // A search result lists only the settings it found, and says which of those
  // another setting's value hides rather than leaving them out.
  const listed = only ? fields.filter((field) => only.includes(field.name)) : fields;
  const shown = listed.filter((field) => isShown(field, spec, values));
  const hidden = only ? listed.filter((field) => !isShown(field, spec, values)) : [];
  const submit = (e: FormEvent) => {
    e.preventDefault();
    onApply();
  };
  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">
            <Marked text={section.label} words={marks} />
          </h3>
          <p className="card-subtitle text-secondary mb-0">
            <Marked text={section.description} words={marks} />
          </p>
        </div>
        {(held.length > 0 || onOpen) && (
          <div className="card-actions d-flex gap-2">
            {onOpen && (
              <Button variant="outline-secondary" size="sm" onClick={onOpen}>
                <T text="Open the tab" />
              </Button>
            )}
            {held.length > 0 && <ApplyButton dirty={dirty} busy={busy} applying={applying} form={formId} />}
          </div>
        )}
      </div>
      {/* The form the title row's Apply button submits: Enter in one of the
          card's held boxes applies the card, and a box that saves on its own
          catches its Enter itself (`SettingField`'s `onCommit`), so a card
          with nothing held never submits anything. */}
      <form className="card-body" id={formId} onSubmit={submit}>
        {applyError && (
          <Alert variant="danger">
            <AlertBody>{applyError}</AlertBody>
          </Alert>
        )}
        {applied && (
          <Alert variant="success" dismissible onClose={onDismissApplied}>
            <AlertBody>
              <T text="Applied." />
            </AlertBody>
          </Alert>
        )}
        {/* A field whose `show_if` does not hold for what the form shows now
            is hidden, as the admin edits — MCP from this machine only, while
            the MCP server is unticked. */}
        {shown.map((field) => (
          <div key={field.name} id={`settings-field-${field.name}`}>
            <SettingField
              field={field}
              value={values[field.name] ?? ""}
              onChange={(v) => onChange(field, v)}
              onCommit={(v) => onCommit(field, v)}
              idPrefix={`setting-${section.name}`}
              pinned={hostKeys.includes(field.name) ? pinned : undefined}
              labelText={marks ? <Marked text={field.label} words={marks} /> : undefined}
            />
            {/* A dropdown cannot mark inside its options, so the options the
                search found are named under it. */}
            {marks && <MatchedOptions field={field} words={marks} />}
            {/* The help sits under the control rather than in the label:
                these are sentences, and a label is a name. */}
            {field.help && (
              <div className="form-hint mt-n2 mb-3 text-secondary">{field.help}</div>
            )}
            {/* In a card where everything else saves at once, a setting that
                waits says so. */}
            {mixed && field.applied && (
              <div className="form-hint mt-n2 mb-3 text-secondary">
                <T text="Saved when you press Apply." />
              </div>
            )}
          </div>
        ))}
        {hidden.map((field) => (
          <div className="form-hint mb-3 text-secondary" key={field.name}>
            <T
              text="{label} is hidden by another setting's current value."
              values={{ label: <Marked text={field.label} words={marks} /> }}
            />
          </div>
        ))}
      </form>
    </div>
  );
}

/** The options of a search result's dropdown that hold a word of the query,
 * with the word marked: a native `<select>` cannot show that itself. */
function MatchedOptions({ field, words }: { field: SettingSpec; words: string[] }) {
  const found = optionTexts(field).filter((text) => matchRanges(text, words).length > 0);
  if (found.length === 0) return null;
  return (
    <div className="form-hint mt-n2 mb-3 text-secondary">
      <T text="Options:" />{" "}
      {found.map((text, i) => (
        <span key={text}>
          {i > 0 && ", "}
          <Marked text={text} words={words} />
        </span>
      ))}
    </div>
  );
}

/** The parts of the screen that are not settings, for the search, each found
 * by the heading it renders (`panelHeading.ts`): the panels of each declared
 * section that show for the form as it is (`settingsPanels.tsx`), and the
 * tabs that are not sections, with the panels on them. */
export function settingsPlaces(
  sections: { name: string; label: string }[],
  t: Translate,
  context: PanelContext = { values: {}, stored: {} },
): SearchPlace[] {
  const place = (tab: string, tabLabel: string, heading: PanelHeading, target?: string): SearchPlace => ({
    tab,
    tabLabel,
    title: heading.title(t),
    subtitle: heading.subtitle?.(t),
    target,
  });
  const places: SearchPlace[] = [];
  for (const section of sections) {
    (SECTION_PANELS[section.name] ?? []).forEach((panel, i) => {
      if (panel.shown && !panel.shown(context)) return;
      for (const heading of panel.headings) places.push(place(section.name, section.label, heading, panelId(section.name, i)));
    });
  }
  // The tab strip's own labels are not translated; the search's are.
  const fixed: [string, string, PanelHeading[]][] = [
    [MODULES_TAB, t("Modules"), MODULES_TAB_HEADINGS],
    [CHECKLISTS_TAB, t("Checklists"), []],
    [BACKUP_TAB, t("Backup"), BACKUP_TAB_HEADINGS],
    [SYSTEM_TAB, t("System"), SYSTEM_TAB_HEADINGS],
  ];
  for (const [tab, tabLabel, headings] of fixed) {
    places.push({ tab, tabLabel, title: tabLabel });
    for (const heading of headings) {
      if (heading.title(t) !== tabLabel) places.push(place(tab, tabLabel, heading));
    }
  }
  return places;
}

/** The modules, for the search: each installed one, found by its name, its
 * package and what it supplies (its settings, actions, functions, screens), and
 * each bundled one not installed yet, by its title and description. Each opens
 * the Modules tab on its card. */
export function modulePlaces(list: ListModulesResponse | null, t: (text: string) => string): SearchPlace[] {
  if (!list) return [];
  const tabLabel = t("Modules");
  const installed = list.modules.map((module) => ({
    tab: MODULES_TAB,
    tabLabel,
    title: module.name,
    keywords: [
      module.location,
      ...module.config_spec.flatMap((field) => [field.label, ...(field.option_labels ?? [])]),
      ...module.actions.flatMap((action) => [action.name, action.description]),
      ...module.functions.map((fn) => fn.name),
      ...module.admin_screens.map((screen) => screen.label),
      ...module.application_settings.map((setting) => setting.label),
      ...module.agent_traits,
    ].join(" "),
    target: moduleCardId(module.id),
  }));
  const available = list.bundled
    .filter((entry) => !entry.installed)
    .map((entry) => ({
      tab: MODULES_TAB,
      tabLabel,
      title: entry.title,
      keywords: [entry.name, entry.description, ...entry.supplies].join(" "),
      detail: t("Not installed"),
      target: bundledCardId(entry.id),
    }));
  return [...installed, ...available];
}

/** What a search found: a card per section with the settings it matched, then
 * the other places, each a way to its tab. */
function SearchResults({
  query,
  results,
  saveError,
  onOpen,
  card,
}: {
  query: string;
  results: SearchResult;
  saveError: string | null;
  onOpen: (tab: SettingsTab, target?: string) => void;
  card: (section: SearchResult["sections"][number]["section"], fields: string[] | undefined) => ReactNode;
}) {
  const words = queryWords(query);
  const { t } = useT();
  if (results.sections.length === 0 && results.places.length === 0) {
    return <p className="text-secondary">{t("No setting matches “{query}”.", { query: query.trim() })}</p>;
  }
  return (
    <>
      {saveError && (
        <Alert variant="danger">
          <AlertBody>{t("Not saved: {reason}", { reason: saveError })}</AlertBody>
        </Alert>
      )}
      {results.sections.map((hit) => (
        <div key={hit.section.name}>{card(hit.section, hit.all ? undefined : hit.fields)}</div>
      ))}
      {results.places.length > 0 && (
        <div className="card mb-4">
          <div className="card-header">
            <h3 className="card-title">
              <T text="Elsewhere in Settings" />
            </h3>
          </div>
          <div className="list-group list-group-flush">
            {results.places.map((place) => (
              <button
                type="button"
                key={`${place.tab}/${place.target ?? ""}/${place.title}`}
                className="list-group-item list-group-item-action"
                onClick={() => onOpen(place.tab, place.target)}
              >
                <span className="text-secondary">
                  <Marked text={place.tabLabel} words={words} /> ›{" "}
                </span>
                <Marked text={place.title} words={words} />
                {place.subtitle && matchRanges(place.subtitle, words).length > 0 && (
                  <div className="small text-secondary">
                    <Marked text={place.subtitle} words={words} />
                  </div>
                )}
                {place.detail && <span className="text-secondary"> · {place.detail}</span>}
              </button>
            ))}
          </div>
        </div>
      )}
    </>
  );
}

/** Scroll `el` into view, and keep it there for two seconds while what is
 * above it changes size, unless the admin scrolls, clicks or types first. A
 * short element is centred; a tall one (a panel) is put at the top, so its
 * heading shows. */
function keepInView(el: HTMLElement): void {
  const place = () =>
    el.scrollIntoView({ block: el.offsetHeight > window.innerHeight / 2 ? "start" : "center" });
  place();
  // Whatever grows above it grows its tab, and the page.
  const observer = new ResizeObserver(place);
  observer.observe(document.body);
  const tab = el.closest<HTMLElement>('[role="tabpanel"]');
  if (tab) observer.observe(tab);
  const events = ["wheel", "touchstart", "keydown", "mousedown"] as const;
  const stop = () => {
    observer.disconnect();
    window.clearTimeout(timer);
    for (const name of events) window.removeEventListener(name, stop);
  };
  const timer = window.setTimeout(stop, 2000);
  for (const name of events) window.addEventListener(name, stop, { passive: true });
}

/** A section's panels (`settingsPanels.tsx`): what a section may have besides
 * its fields — an act, a reading, a list of records — none of which can be
 * declared as a `FormField`. Each is wrapped in an element a search result can
 * scroll to. */
function SectionExtra({
  name,
  stored,
  values,
}: {
  name: string;
  stored: Record<string, string>;
  values: Record<string, string>;
}) {
  const context = { values, stored };
  return (
    <>
      {(SECTION_PANELS[name] ?? []).map((panel, i) =>
        panel.shown && !panel.shown(context) ? null : (
          <div key={i} id={panelId(name, i)}>
            {panel.render(context)}
          </div>
        ),
      )}
    </>
  );
}
