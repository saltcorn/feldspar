// Top-level admin app: bootstraps auth state and gates the three top-level
// states the design calls for — create-first-user, login, and the authenticated
// admin shell, which opens over itself the first-run onboarding dialogs the
// first time an admin arrives (`onboarding/`) — then routes between the admin screens with a tiny hash router
// (no router dependency, and no inline styles, so the strict CSP holds).
//
// The shell is Tabler's **vertical layout**: a dark sidebar holding the brand
// and the section links, and a `.page-wrapper` beside it in which each screen
// renders its own `PageHeader` + `PageBody` (see `layout.tsx`). On wide screens
// a button at the foot of the sidebar folds it to a rail of icons (Tabler's
// `navbar-folded`) and back; the collapse on narrow screens is React state
// toggling Bootstrap's `show` class rather than Bootstrap's own JS — the SPA
// already owns the DOM, so vendoring a second script to add one class would buy
// nothing.

import {
  Fragment,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import Spinner from "react-bootstrap/Spinner";

import { api } from "./api";
import { setServedBaseDomain } from "./adminAddress";
import { splitRoute, stepParam } from "./builder";
import { AdminNotices } from "./AdminNotices";
import { PoppedChats } from "./PoppedChats";
import { useChatWindows } from "./chatWindows";
import type { AuthStatusResponse } from "./client";
import {
  BrandIcon,
  BrandName,
  BrandingProvider,
  applyBrandingTitle,
  normaliseBranding,
  useBranding,
  type Branding,
} from "./branding";
import { showAppOutcome } from "./appActions";
import { AppOutcomeToast, ApplicationsNav } from "./AppSidebar";
import {
  IconBolt,
  IconBroadcast,
  IconChartHistogram,
  IconChevronLeft,
  IconChevronRight,
  IconFolder,
  IconGitBranch,
  IconList,
  IconLogout,
  IconMoon,
  IconRobot,
  IconSettings,
  IconShieldLock,
  IconSun,
  IconTable,
  IconUsers,
} from "./icons";
import { I18nProvider } from "./i18n";
import { useFoldedSidebar, useTheme } from "./layout";
import { LocalePicker } from "./screens/LocalePicker";
import { AgentChat } from "./screens/AgentChat";
import { AgentForm } from "./screens/AgentForm";
import { Entities } from "./screens/Entities";
import { Home } from "./screens/Home";
import { AgentRuns } from "./screens/AgentRuns";
import { AgentMemory } from "./screens/AgentMemory";
import { Agents } from "./screens/Agents";
import { Applications } from "./screens/Applications";
import { ApplicationForm } from "./screens/ApplicationForm";
import { ApplicationLibrary } from "./screens/ApplicationLibrary";
import { ApplicationActions } from "./screens/ApplicationActions";
import { ApplicationTranslations } from "./screens/Translations";
import { ApplicationViews } from "./screens/ApplicationViews";
import { ChecklistDetail } from "./screens/ChecklistDetail";
import { ChecklistRun } from "./screens/ChecklistRun";
import { Checklists } from "./screens/Checklists";
import { ModuleScreen } from "./screens/ModuleScreen";
import { moduleScreenRoute } from "./moduleScreens";
import { PageProperties } from "./screens/PageProperties";
import { ViewEditor } from "./screens/ViewEditor";
import { DbConnections } from "./screens/DbConnections";
import { FileManager } from "./screens/FileManager";
import { FileStores } from "./screens/FileStores";
import { FileStoreSourceControl } from "./screens/FileStoreSourceControl";
import { FileStoreForm } from "./screens/FileStoreForm";
import { FirstUser } from "./screens/FirstUser";
import { GraphqlExplorer } from "./screens/GraphqlExplorer";
import { LlmProviders } from "./screens/LlmProviders";
import { LlmProviderForm } from "./screens/LlmProviderForm";
import { McpServers } from "./screens/McpServers";
import { Login } from "./screens/Login";
import { Roles } from "./screens/Roles";
import { AccountSecurity } from "./screens/SecondFactor";
import { Settings, settingsTabFromPath } from "./screens/Settings";
import { SourceControlPage, sourceControlPageKey } from "./screens/SourceControlPage";
import { CodeLibraries } from "./screens/CodeLibraries";
import { SharedTranslations } from "./screens/SharedTranslations";
import { StreamForm } from "./screens/StreamForm";
import { StreamObserve } from "./screens/StreamObserve";
import { Streams } from "./screens/Streams";
import { Tables } from "./screens/Tables";
import { TableData } from "./screens/TableData";
import { ChangesetDetail, Changesets } from "./screens/Changesets";
import { TableDetail } from "./screens/TableDetail";
import { RunDetail } from "./screens/RunDetail";
import { RunTokens } from "./screens/RunTokens";
import { Triggers } from "./screens/Triggers";
import { TriggerForm } from "./screens/TriggerForm";
import { Users } from "./screens/Users";
import { WorkflowEditor } from "./screens/WorkflowEditor";
import { WorkflowRuns } from "./screens/WorkflowRuns";
import { T, useT, type Translator } from "./i18n";
import { modelRedirect } from "./modelRedirect";
import { Onboarding } from "./onboarding/Onboarding";

/** The authenticated user, as reported by `authStatus` / `login`. */
export type CurrentUser = NonNullable<AuthStatusResponse["current_user"]>;

/** Subscribe to `location.hash`, normalised to a path like `/tables`. */
function useHashRoute(): string {
  const read = () => window.location.hash.replace(/^#/, "") || "/home";
  const [route, setRoute] = useState(read);
  useEffect(() => {
    const onChange = () => setRoute(read());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return route;
}

/** Navigate by updating the hash (the router above reacts to it). */
export function navigate(path: string): void {
  window.location.hash = path;
}

/**
 * Where a file store is edited as code: the IDE (design §12.1).
 *
 * Not a hash route — the IDE is a **separate page** with its own bundle, served
 * at `/ide/`, because VS Code initializes once per page. So this is an ordinary
 * link that leaves the SPA, and the browser's Back button is what comes back.
 */
export function ideUrl(store: string, path?: string): string {
  const base = `/ide/?store=${encodeURIComponent(store)}`;
  // A file to open once the workbench is up — a model's program (Stan TODO §18).
  return path && path.trim() !== ""
    ? `${base}&path=${encodeURIComponent(path.trim())}`
    : base;
}

/** The IDE on `store` with Claude Code open in application `app`'s source
 * directory (design §12.1): the IDE reads `claude=1&app=` once it is up. */
export function claudeUrl(store: string, app: string): string {
  return `${ideUrl(store)}&claude=1&app=${encodeURIComponent(app)}`;
}

export function App() {
  const [status, setStatus] = useState<AuthStatusResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The admin UI's name and icon: from `authStatus`, then from the Branding
  // card when an admin changes them (Settings → System).
  const [branding, setBrandingState] = useState<Branding>(normaliseBranding(null));
  const setBranding = useCallback((next: Branding) => {
    const branding = normaliseBranding(next);
    applyBrandingTitle(branding);
    setBrandingState(branding);
  }, []);

  // Returns what it read (`null` when it could not), for the sign-in screen to
  // check that the session it just started is the one the server now sees.
  const refresh = useCallback(async (): Promise<AuthStatusResponse | null> => {
    try {
      const next = await api.authStatus();
      setBranding(normaliseBranding(next.branding));
      setStatus(next);
      setError(null);
      return next;
    } catch {
      setError("Could not reach the server. Is it running?");
      return null;
    }
  }, [setBranding]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  if (error) {
    return (
      <div className="page page-center">
        <div className="container container-tight py-4">
          <div className="alert alert-danger">{error}</div>
        </div>
      </div>
    );
  }

  if (!status) {
    return (
      <div className="page page-center">
        <div className="container container-tight py-4 text-center">
          <Spinner animation="border" role="status" />
        </div>
      </div>
    );
  }

  // The locale the *server* negotiated for this request (§16.1, D8), which is
  // the one it has already promised in `Content-Language`. The provider is
  // outside the three top-level states on purpose: the sign-in page is a page
  // too, and it has a language.
  return (
    <I18nProvider locale={status.locales?.current ?? "en"}>
      <BrandingProvider value={{ branding, setBranding }}>
      {!status.any_user_exists ? (
        <FirstUser
          tokenRequired={status.first_user_token_required}
          onCreated={refresh}
        />
      ) : !status.current_user ? (
        <Login onLoggedIn={refresh} />
      ) : (
        <Shell
          user={status.current_user}
          locales={status.locales}
          onboarding={status.onboarding_pending}
          onLogout={refresh}
        />
      )}
      </BrandingProvider>
    </I18nProvider>
  );
}

/** One entry in the sidebar: where it goes, what it is called, and which routes
 * count as "here" (a detail screen is still its section). */
type NavItem = {
  href: string;
  label: string;
  /** The sidebar heading it sits under; entries of one group are adjacent. */
  group: NavGroup;
  icon: ReactNode;
  /** Route prefixes that light this entry up. */
  matches: string[];
  /** Opens in a new tab: an application of its own rather than a screen of
   * this one. */
  newTab?: boolean;
};

/** The headings the installation's entries are grouped under, in sidebar
 * order. They are also the pre-titles of the screens in each group, so the
 * header says where a screen is in the sidebar. */
export type NavGroup = "Data" | "Automation" | "Insights" | "Administration";

/** Whether the sidebar links to the Analytics UI. Off for the first release:
 * the rest of the admin UI is ready and Analytics is not yet. The `/analytics/`
 * bundle and the old `#/models/…` redirects into it are unchanged; set this to
 * `true` to bring back the entry and its Insights heading (the server's
 * `ANALYTICS_FRAMEWORK_ENABLED` turns the application framework back on). */
export const ANALYTICS_IN_SIDEBAR: boolean = true;

/** The sidebar entry for the Analytics UI, kept for when it returns. */
export const ANALYTICS_NAV_ITEM: NavItem = {
  // The Analytics UI: its own bundle under `/analytics/` (analytics TODO
  // A1.14), a full navigation rather than a hash route. Datasets, models and
  // workspaces live there; it replaced *Predictive models* in A3, and the old
  // `#/models/…` links redirect into its model editor (`modelRedirect.ts`).
  // Beside Agents rather than under Tables: a model is a question asked *of*
  // a table, and the section it belongs to is the one about answering
  // questions rather than the one about storing rows. A different
  // application, so it opens in a tab of its own and the admin UI stays put.
  href: "/analytics/",
  newTab: true,
  group: "Insights",
  label: "Analytics",
  icon: <IconChartHistogram />,
  matches: [],
};

/** The installation's entries in the sidebar: its shared furniture, under
 * their group headings. Applications are the other section, and are not
 * entries here — that section is about one application at a time, picked in
 * the sidebar (`AppSidebar.tsx`). */
export const NAV: NavItem[] = [
  // No Home entry: the logo at the top of the sidebar is the way home, and an
  // entry for it would be one more row in a sidebar that is already tall.
  {
    // The index of everything, Saltcorn 1's start page; Home is now the start.
    // First of Data, as the list of everything the other entries hold.
    href: "#/entities",
    group: "Data",
    label: "All entities",
    icon: <IconList />,
    matches: ["/entities"],
  },
  {
    href: "#/tables",
    group: "Data",
    label: "Tables",
    icon: <IconTable />,
    // The database connections list is part of this section rather than one of
    // its own, the way LLM providers hang off Agents: a connection exists to put
    // tables in the tables list, and the way to it is a tab on that screen.
    // And so is the changeset browser: row history is a property of tables,
    // reached from the tables list and a table's data.
    matches: ["/tables", "/db-connections", "/changesets"],
  },
  {
    href: "#/file-stores",
    group: "Data",
    label: "Files",
    icon: <IconFolder />,
    matches: ["/file-stores", "/files"],
  },
  {
    href: "#/streams",
    group: "Data",
    label: "Streams",
    icon: <IconBroadcast />,
    // Last of Data, directly above Triggers, and that is the argument (§9): a
    // stream is a *source of events*, so it sits next to the thing that listens
    // to them. Everything above it in Data is at rest — a table has rows, a
    // file has bytes — and a stream is the one entry that moves on its own.
    matches: ["/streams"],
  },
  {
    href: "#/triggers",
    group: "Automation",
    label: "Triggers",
    icon: <IconBolt />,
    matches: ["/triggers"],
  },
  {
    href: "#/agents",
    group: "Automation",
    label: "Agents",
    icon: <IconRobot />,
    // The providers list is part of this section rather than one of its own: an
    // LLM provider exists to be pointed at by an agent, and nothing else in the
    // admin UI has any use for one. The same goes for an MCP server.
    matches: ["/agents", "/llm-providers", "/mcp-servers"],
  },
  // The Analytics entry, under its own Insights heading, goes here while
  // `ANALYTICS_IN_SIDEBAR` is on.
  ...(ANALYTICS_IN_SIDEBAR ? [ANALYTICS_NAV_ITEM] : []),
  {
    href: "#/users",
    group: "Administration",
    label: "Users",
    icon: <IconUsers />,
    // Roles hang off this section rather than standing beside it, the way LLM
    // providers hang off Agents: a role exists to be held by a user, and the
    // way to the list is a button on the Users screen.
    matches: ["/users", "/roles"],
  },
  {
    // The installation's structure as JSON, one file at a time (the registry
    // editor, APP_SYNC_PROPOSAL §7.6), and — once the installation can be
    // linked to a repository — committing and deploying it. In the sidebar
    // whether or not there is a link (§7.5).
    href: "#/source-control",
    group: "Administration",
    label: "Source control",
    icon: <IconGitBranch />,
    matches: ["/source-control"],
  },
  {
    href: "#/settings",
    group: "Administration",
    label: "Settings",
    icon: <IconSettings />,
    // Last, and one entry however many sections it grows: settings are about
    // the *installation* rather than about anything in it, and an admin looks
    // for them in one place rather than under whichever thing they configure.
    // The data-only checklists (TODO-checklists C1.16) are its Checklists tab,
    // so a checklist's own screen and its runs light it up as well. An
    // application's checklists are under that application instead.
    matches: [
      "/settings",
      "/code-libraries",
      "/translations",
      "/checklists",
      "/checklist-runs",
    ],
  },
];

/** A group heading in the reader's language. Spelled out so the extractor
 * sees each literal. */
export function groupLabel(group: NavGroup, t: Translator["t"]): string {
  switch (group) {
    case "Data":
      return t("Data");
    case "Automation":
      return t("Automation");
    case "Insights":
      return t("Insights");
    case "Administration":
      return t("Administration");
  }
}

/** An entry's label in the reader's language, for the same reason. */
function navLabel(label: string, t: Translator["t"]): string {
  switch (label) {
    case "All entities":
      return t("All entities");
    case "Tables":
      return t("Tables");
    case "Files":
      return t("Files");
    case "Streams":
      return t("Streams");
    case "Triggers":
      return t("Triggers");
    case "Agents":
      return t("Agents");
    case "Analytics":
      return t("Analytics");
    case "Users":
      return t("Users");
    case "Settings":
      return t("Settings");
    case "Source control":
      return t("Source control");
    default:
      return label;
  }
}

/** The authenticated admin shell: Tabler's vertical layout around the screen. */
function Shell({
  user,
  locales,
  onboarding,
  onLogout,
}: {
  user: CurrentUser;
  locales: AuthStatusResponse["locales"];
  /** Show the first-run onboarding dialogs (`onboarding/script.ts`). */
  onboarding: boolean;
  onLogout: () => void;
}) {
  const { t } = useT();
  const route = useHashRoute();
  // Held here rather than read from `onboarding` each render: closing the
  // dialogs is immediate, and the server's record of it is not re-fetched.
  const [onboardingOpen, setOnboardingOpen] = useState(onboarding);
  const [menuOpen, setMenuOpen] = useState(false);
  const [theme, toggleTheme] = useTheme();
  const [folded, toggleFolded] = useFoldedSidebar();
  const { branding } = useBranding();
  // A docked chat covers the bottom-right corner of whatever is underneath it.
  // For most screens that is an overlay doing what an overlay does; for the
  // chat *screen* it would be a window sitting on the send button of the page's
  // own composer, so the page is told how much of the corner is taken and keeps
  // clear of it (`admin.css`). Minimized windows are two rows of pixels along
  // the very bottom and are not worth narrowing a transcript for.
  const docked = useChatWindows().filter(
    (chat) => chat.mode === "docked",
  ).length;
  const corner =
    docked === 0 ? "" : ` chat-corner-taken chat-corner-${Math.min(docked, 3)}`;

  // A tap on a sidebar link should close the sidebar it was in; on a wide
  // screen the collapse is not rendered as a drawer, so this is a no-op there.
  useEffect(() => setMenuOpen(false), [route]);

  // The applications list shows a build's news in its own banner, and the shell
  // shows it as a toast everywhere else — so news already read on the list is
  // cleared on the way out rather than following the admin to the next screen.
  // A build still running then reports when it finishes, wherever that is.
  // Where applications are served, for the links to them: the base domain,
  // which stops being this page's own host once the admin UI moves to a
  // subdomain of its own (Settings → Development). Held in state as well so
  // the screens re-render with the right links once it arrives.
  const [, setBaseDomain] = useState<string | null>(null);
  useEffect(() => {
    void api
      .getAdminAddress()
      .then((address) => {
        setServedBaseDomain(address.base_domain ?? null);
        setBaseDomain(address.base_domain ?? null);
      })
      .catch(() => {});
  }, []);

  const { path } = splitRoute(route);
  const previousPath = useRef(path);
  useEffect(() => {
    if (previousPath.current === "/applications" && path !== "/applications") {
      showAppOutcome(null);
    }
    previousPath.current = path;
  }, [path]);

  const logout = async () => {
    try {
      await api.logout();
    } finally {
      onLogout();
    }
  };

  return (
    <div className={`page${corner}`}>
      {/* `navbar-folded` is Tabler's own folded sidebar: the rail is
          `--tblr-sidebar-folded-width` wide with the link titles collapsed, and
          the page wrapper beside it takes the same offset. It stays folded
          until the button at the foot unfolds it — not `navbar-folded-hover`,
          which springs open under a passing pointer. Tabler owns both numbers,
          which is why nothing here (or in `admin.css`) restates the geometry. */}
      <aside
        className={`navbar navbar-vertical navbar-expand-lg${
          folded ? " navbar-folded" : ""
        }`}
        data-bs-theme="dark"
      >
        <div className="container-fluid">
          <button
            className="navbar-toggler"
            type="button"
            aria-controls="sidebar-menu"
            aria-expanded={menuOpen}
            aria-label={t("Toggle navigation")}
            onClick={() => setMenuOpen((open) => !open)}
          >
            <span className="navbar-toggler-icon" />
          </button>
          {/* No `navbar-brand-autodark` here: that class flips a monochrome
              logo to white for a dark sidebar, and this one has its own
              colours to keep. */}
          {/* The fold switch sits beside the logo, at the top, so it is on
              screen however long the sidebar grows: at its foot it was below
              the fold of a folded sidebar, which then had no visible way back.
              Folded, the rail is too narrow for the two side by side, so they
              stack. It is only offered on `lg` and up: below that the sidebar
              is a drawer, which has no width to give back. It is deliberately
              *not* Tabler's `sidebar-folded` toggle button: Tabler styles that
              one as the pin of a hover-unfolding rail, hiding it outright in a
              `navbar-folded` sidebar. */}
          <div
            className={`navbar-brand d-flex align-items-center ${
              folded
                ? "flex-lg-column gap-2"
                : "justify-content-between"
            }`}
          >
            <a
              href="#/home"
              className="d-flex align-items-center gap-2"
              // The sidebar has no Home entry: this is the way home, and says so.
              aria-label={t("Home")}
              title={t("Home")}
            >
              <div className="d-flex">
                <BrandIcon branding={branding} />
                {/* The wordmark is the widest thing in the sidebar; folded, the
                    rail is the logo mark's width and Tabler would crop this to
                    the stems of its first two letters. */}
                <div className="ms-2 sidebar-wide-only">
                  <BrandName branding={branding} />
                </div>
              </div>
            </a>
            <button
              type="button"
              className="btn btn-icon btn-ghost-secondary d-none d-lg-inline-flex"
              onClick={toggleFolded}
              aria-pressed={folded}
              aria-label={
                folded ? t("Expand the sidebar") : t("Fold the sidebar")
              }
              title={folded ? t("Expand the sidebar") : t("Fold the sidebar")}
            >
              {folded ? (
                <IconChevronRight className="icon-2" />
              ) : (
                <IconChevronLeft className="icon-2" />
              )}
            </button>
          </div>
          {/* On a narrow screen the collapse is shut by default, so the account
              controls sit in this always-visible row instead of at the foot of
              the menu (where the wide layout keeps them). */}
          <div className="navbar-nav flex-row d-lg-none">
            <ThemeToggle theme={theme} onToggle={toggleTheme} />
            <div className="nav-item ms-2">
              <a
                className="nav-link px-0"
                href="#/account/security"
                aria-label={t("Two-factor authentication")}
                title={t("Two-factor authentication")}
              >
                <IconShieldLock className="icon-1" />
              </a>
            </div>
            <div className="nav-item ms-2">
              <button
                type="button"
                className="nav-link px-0"
                onClick={() => void logout()}
                aria-label={t("Log out")}
                title={`Log out (${user.email})`}
              >
                <IconLogout className="icon-1" />
              </button>
            </div>
          </div>
          <div
            className={
              menuOpen
                ? "collapse navbar-collapse show"
                : "collapse navbar-collapse"
            }
            id="sidebar-menu"
          >
            <ul className="navbar-nav pt-lg-3">
              {/* Tabler's section titles: folded to a rail, each becomes a short
                  rule between the groups of icons. */}
              {NAV.map((item, n) => (
                <Fragment key={item.href}>
                  {item.group !== NAV[n - 1]?.group && (
                    <li className="nav-section-title">
                      {groupLabel(item.group, t)}
                    </li>
                  )}
                  <NavLink item={item} route={route} folded={folded} />
                </Fragment>
              ))}
              <li className="nav-section-title">
                <T text="Applications" />
              </li>
              <ApplicationsNav route={route} folded={folded} />
            </ul>
            {/* The nav list above is `flex-grow: 1` in a column collapse, so
                everything below it settles at the bottom of the sidebar. */}
            <div
              className={`d-none d-lg-block py-3 border-top ${
                folded ? "px-0" : "px-3"
              }`}
            >
              {/* Folded there is no room for an address, so the email moves
                  into the log-out button's tooltip (see `admin.css`). */}
              <div className="text-secondary text-truncate mb-2 sidebar-wide-only">
                {user.email}
              </div>
              <div className="d-flex align-items-center gap-2 flex-wrap">
                <button
                  type="button"
                  className="btn btn-outline-secondary btn-sm"
                  onClick={() => void logout()}
                  title={`Log out (${user.email})`}
                >
                  <IconLogout className="icon-2" />
                  <span className="sidebar-wide-only">
                    <T text="Log out" />
                  </span>
                </button>
                <ThemeToggle theme={theme} onToggle={toggleTheme} />
                {/* The admin's own account: two-factor authentication. */}
                <a
                  className="btn btn-icon btn-ghost-secondary"
                  href="#/account/security"
                  aria-label={t("Two-factor authentication")}
                  title={t("Two-factor authentication")}
                >
                  <IconShieldLock className="icon-2" />
                </a>
                {/* Nothing at all on an installation that serves one language
                    (D11): i18n is a thing an admin turns on, not a control
                    every installation grows. */}
                <LocalePicker user={user} locales={locales} folded={folded} />
              </div>
            </div>
          </div>
        </div>
      </aside>

      <div className="page-wrapper">
        <AdminNotices />
        <Screen route={route} user={user} />
        <footer className="footer footer-transparent d-print-none">
          <div className="container-xl">
            <div className="row text-center align-items-center flex-row-reverse">
              <div className="col-12 col-lg-auto mt-3 mt-lg-0">
                <span className="text-secondary">
                  <T text="Saltcorn" />
                </span>
              </div>
            </div>
          </div>
        </footer>
      </div>

      {/* Outside the routed screen, and outside the page wrapper: a popped-out
          chat is furniture of the whole admin, and it stays in the corner while
          everything above changes underneath it (`PoppedChats.tsx`). */}
      <PoppedChats />
      {/* A build started from the sidebar finishes wherever the admin has got
          to by then; the applications list has its own banner for the news. */}
      {path !== "/applications" && <AppOutcomeToast />}
      {onboardingOpen && (
        <Onboarding onClose={() => setOnboardingOpen(false)} />
      )}
    </div>
  );
}

/** One sidebar link, lit up when the route is one of the item's. */
function NavLink({
  item,
  route,
  folded,
}: {
  item: NavItem;
  route: string;
  folded: boolean;
}) {
  const { t } = useT();
  const active = item.matches.some((prefix) => route.startsWith(prefix));
  const label = navLabel(item.label, t);
  return (
    <li className={active ? "nav-item active" : "nav-item"}>
      <a
        className={active ? "nav-link active" : "nav-link"}
        href={item.href}
        aria-current={active ? "page" : undefined}
        target={item.newTab ? "_blank" : undefined}
        rel={item.newTab ? "noopener" : undefined}
        // Folded, the icon is all there is to go on, so the name becomes the
        // hover label. Unfolded it is already on screen and a tooltip would
        // only repeat it.
        title={folded ? label : undefined}
      >
        <span className="nav-link-icon d-md-none d-lg-inline-block">
          {item.icon}
        </span>
        <span className="nav-link-title">{label}</span>
      </a>
    </li>
  );
}

/** Light/dark switch. One button that shows the scheme it would switch *to*,
 * which is how Tabler's own header reads (it swaps two links; we swap an icon). */
function ThemeToggle({
  theme,
  onToggle,
}: {
  theme: string;
  onToggle: () => void;
}) {
  const dark = theme === "dark";
  return (
    <div className="nav-item">
      <button
        type="button"
        className="nav-link px-0"
        onClick={onToggle}
        title={dark ? "Enable light mode" : "Enable dark mode"}
        aria-label={dark ? "Enable light mode" : "Enable dark mode"}
      >
        {dark ? (
          <IconSun className="icon-1" />
        ) : (
          <IconMoon className="icon-1" />
        )}
      </button>
    </div>
  );
}

/** Resolve the current hash route to a screen.
 *
 * `user` reaches only the screens that are *about* the signed-in admin rather
 * than about a record — today the GraphQL explorer, which runs its queries under
 * that admin's own authority and has to say whose. */
/** Leave for another page — a model link that now lives in the Analytics UI.
 * `replace`, so Back does not return to a hash that only redirects again. */
function Redirect({ to }: { to: string }) {
  useEffect(() => {
    window.location.replace(to);
  }, [to]);
  return null;
}

function Screen({ route, user }: { route: string; user: CurrentUser }) {
  // Routes are matched on their path; a query is what a screen is opened with
  // (the builder's way back to `views/:name?step=n`).
  const { path, query } = splitRoute(route);
  // `#/` as well as no hash: both are the start page.
  if (path === "/home" || path === "/") {
    return <Home />;
  }
  if (path === "/entities") {
    return <Entities />;
  }
  const tableDataMatch = path.match(/^\/tables\/([^/]+)\/data$/);
  if (tableDataMatch) {
    return <TableData table={decodeURIComponent(tableDataMatch[1])} />;
  }
  const changesetMatch = path.match(/^\/changesets\/([^/]+)$/);
  if (changesetMatch) {
    return (
      <ChangesetDetail key={route} id={decodeURIComponent(changesetMatch[1])} />
    );
  }
  if (path === "/changesets") {
    return (
      <Changesets key={route} initialTable={query.get("table") ?? undefined} />
    );
  }
  const tableMatch = path.match(/^\/tables\/([^/]+)$/);
  if (tableMatch) {
    return <TableDetail table={decodeURIComponent(tableMatch[1])} />;
  }
  if (path === "/applications/new") {
    return <ApplicationForm />;
  }
  const graphqlMatch = path.match(/^\/applications\/([^/]+)\/graphql$/);
  if (graphqlMatch) {
    return (
      <GraphqlExplorer
        appId={decodeURIComponent(graphqlMatch[1])}
        user={user}
      />
    );
  }
  const viewEditMatch = path.match(/^\/applications\/([^/]+)\/views\/([^/]+)$/);
  if (viewEditMatch) {
    return (
      <ViewEditor
        key={route}
        appId={decodeURIComponent(viewEditMatch[1])}
        name={decodeURIComponent(viewEditMatch[2])}
        initialStep={stepParam(query)}
      />
    );
  }
  // `pages/new` before `pages/:name/properties`; a page named "new" has its
  // properties at `pages/new/properties`, so the two never meet.
  const newPageMatch = path.match(/^\/applications\/([^/]+)\/pages\/new$/);
  if (newPageMatch) {
    return (
      <PageProperties
        key={path}
        appId={decodeURIComponent(newPageMatch[1])}
        name={null}
      />
    );
  }
  const pagePropertiesMatch = path.match(
    /^\/applications\/([^/]+)\/pages\/([^/]+)\/properties$/,
  );
  if (pagePropertiesMatch) {
    return (
      <PageProperties
        key={path}
        appId={decodeURIComponent(pagePropertiesMatch[1])}
        name={decodeURIComponent(pagePropertiesMatch[2])}
      />
    );
  }
  const translationsMatch = path.match(
    /^\/applications\/([^/]+)\/translations$/,
  );
  if (translationsMatch) {
    return (
      <ApplicationTranslations
        appId={decodeURIComponent(translationsMatch[1])}
      />
    );
  }
  // A screen a module adds (TODO-app-constructor AC12.4), an application's or
  // the admin's.
  const moduleScreenAt = moduleScreenRoute(path);
  if (moduleScreenAt) {
    return <ModuleScreen route={moduleScreenAt} />;
  }
  // An application's checklists (TODO-checklists C1.16) live under its own
  // route, so the sidebar keeps it current; the data-only ones are below.
  const appChecklistRunMatch = path.match(
    /^\/applications\/([^/]+)\/checklists\/runs\/([^/]+)$/,
  );
  if (appChecklistRunMatch) {
    return (
      <ChecklistRun
        key={path}
        appId={decodeURIComponent(appChecklistRunMatch[1])}
        runId={decodeURIComponent(appChecklistRunMatch[2])}
      />
    );
  }
  const appChecklistMatch = path.match(
    /^\/applications\/([^/]+)\/checklists\/([^/]+)$/,
  );
  if (appChecklistMatch) {
    return (
      <ChecklistDetail
        key={path}
        appId={decodeURIComponent(appChecklistMatch[1])}
        checklistId={decodeURIComponent(appChecklistMatch[2])}
      />
    );
  }
  const appChecklistsMatch = path.match(
    /^\/applications\/([^/]+)\/checklists$/,
  );
  if (appChecklistsMatch) {
    return (
      <Checklists
        key={path}
        appId={decodeURIComponent(appChecklistsMatch[1])}
      />
    );
  }
  // `/tools` is the Actions screen's old address, kept for old links.
  const actionsMatch = path.match(/^\/applications\/([^/]+)\/(?:actions|tools)$/);
  if (actionsMatch) {
    return <ApplicationActions appId={decodeURIComponent(actionsMatch[1])} />;
  }
  const libraryMatch = path.match(/^\/applications\/([^/]+)\/library$/);
  if (libraryMatch) {
    return <ApplicationLibrary appId={decodeURIComponent(libraryMatch[1])} />;
  }
  const viewsMatch = path.match(/^\/applications\/([^/]+)\/(views|pages)$/);
  if (viewsMatch) {
    return (
      <ApplicationViews
        appId={decodeURIComponent(viewsMatch[1])}
        tab={viewsMatch[2] as "views" | "pages"}
      />
    );
  }
  // `edit` is the first settings tab and `edit/<id>` another (TODO UX2.1);
  // `app-settings`, where a Saltcorn UI application's settings used to be,
  // opens the first tab, which is where its site settings are now.
  const editMatch = path.match(
    /^\/applications\/([^/]+)\/(?:edit(?:\/([^/]+))?|app-settings)$/,
  );
  if (editMatch) {
    return (
      <ApplicationForm
        appId={decodeURIComponent(editMatch[1])}
        tab={editMatch[2] ? decodeURIComponent(editMatch[2]) : undefined}
      />
    );
  }
  if (path.startsWith("/applications")) {
    return <Applications />;
  }
  if (path === "/triggers/new") {
    return <TriggerForm />;
  }
  // "Create trigger" on a table's own page: the same form, with that table
  // already chosen as the one the trigger fires on.
  const triggerForTableMatch = path.match(/^\/triggers\/new\/([^/]+)$/);
  if (triggerForTableMatch) {
    return <TriggerForm table={decodeURIComponent(triggerForTableMatch[1])} />;
  }
  const triggerEditMatch = path.match(/^\/triggers\/([^/]+)\/edit$/);
  if (triggerEditMatch) {
    return <TriggerForm triggerId={decodeURIComponent(triggerEditMatch[1])} />;
  }
  // A workflow is a trigger **body** (§10.3, decision 1), so its editor and its
  // runs hang off the trigger's id rather than standing beside it as an entity
  // of their own — there is no `/workflows/…` because there is no workflow to
  // address without a trigger.
  const workflowMatch = path.match(/^\/triggers\/([^/]+)\/workflow$/);
  if (workflowMatch) {
    return <WorkflowEditor triggerId={decodeURIComponent(workflowMatch[1])} />;
  }
  const workflowRunsMatch = path.match(/^\/triggers\/([^/]+)\/runs$/);
  if (workflowRunsMatch) {
    return (
      <WorkflowRuns triggerId={decodeURIComponent(workflowRunsMatch[1])} />
    );
  }
  if (path.startsWith("/triggers")) {
    return <Triggers />;
  }
  if (path === "/streams/new") {
    return <StreamForm />;
  }
  const streamEditMatch = path.match(/^\/streams\/([^/]+)\/edit$/);
  if (streamEditMatch) {
    return <StreamForm streamId={decodeURIComponent(streamEditMatch[1])} />;
  }
  // Observe is keyed on the route, so switching between two streams' sockets
  // builds a new screen rather than feeding one stream's elements into the
  // other's tail.
  const streamObserveMatch = path.match(/^\/streams\/([^/]+)\/observe$/);
  if (streamObserveMatch) {
    return (
      <StreamObserve
        key={path}
        streamId={decodeURIComponent(streamObserveMatch[1])}
      />
    );
  }
  if (path.startsWith("/streams")) {
    return <Streams />;
  }
  if (path === "/file-stores/new") {
    return <FileStoreForm />;
  }
  const storeEditMatch = path.match(/^\/file-stores\/([^/]+)\/edit$/);
  if (storeEditMatch) {
    return <FileStoreForm storeId={decodeURIComponent(storeEditMatch[1])} />;
  }
  const storeScmMatch = path.match(/^\/file-stores\/([^/]+)\/source-control$/);
  if (storeScmMatch) {
    return <FileStoreSourceControl storeId={decodeURIComponent(storeScmMatch[1])} />;
  }
  if (path.startsWith("/file-stores")) {
    return <FileStores />;
  }
  // `/files/<store>` opens at the root; `/files/<store>/<dir>` opens in a
  // directory, which is what an application row links to (§2.4).
  const filesMatch = path.match(/^\/files\/([^/]+)(?:\/(.*))?$/);
  if (filesMatch) {
    const dir = (filesMatch[2] ?? "")
      .split("/")
      .filter((s) => s.length > 0)
      .map(decodeURIComponent)
      .join("/");
    return (
      <FileManager store={decodeURIComponent(filesMatch[1])} initialDir={dir} />
    );
  }
  // The form's tabs: `new` and `edit` are its first, `new/<tab>` and
  // `edit/<tab>` the others (`agentForm.ts` AGENT_TABS). Only those names
  // after `new`, so an agent called "new" keeps its chat, runs and memory.
  const newAgentMatch = path.match(/^\/agents\/new(?:\/(instructions|traits|limits))?$/);
  if (newAgentMatch) {
    return <AgentForm tab={newAgentMatch[1]} />;
  }
  // A chat is addressed by the agent's **name**, not its id: it is what the run
  // history is keyed by (§11.4) and what the socket's `start` carries, so a
  // bookmarked chat URL says which agent it is.
  const agentChatMatch = path.match(/^\/agents\/([^/]+)\/chat$/);
  if (agentChatMatch) {
    return <AgentChat agent={decodeURIComponent(agentChatMatch[1])} />;
  }
  // Runs are keyed by the agent's name too (the run's `subject`).
  const agentRunsMatch = path.match(/^\/agents\/([^/]+)\/runs$/);
  if (agentRunsMatch) {
    return <AgentRuns agent={decodeURIComponent(agentRunsMatch[1])} />;
  }
  // What an agent remembers (AS8.3), keyed by its name as the memories are.
  const agentMemoryMatch = path.match(/^\/agents\/([^/]+)\/memory$/);
  if (agentMemoryMatch) {
    return <AgentMemory agent={decodeURIComponent(agentMemoryMatch[1])} />;
  }
  const agentEditMatch = path.match(/^\/agents\/([^/]+)\/edit(?:\/([^/]+))?$/);
  if (agentEditMatch) {
    return (
      <AgentForm
        agentId={decodeURIComponent(agentEditMatch[1])}
        tab={agentEditMatch[2]}
      />
    );
  }
  if (path.startsWith("/agents")) {
    return <Agents />;
  }
  if (path === "/llm-providers/new") {
    return <LlmProviderForm />;
  }
  const providerEditMatch = path.match(/^\/llm-providers\/([^/]+)\/edit$/);
  if (providerEditMatch) {
    return (
      <LlmProviderForm providerId={decodeURIComponent(providerEditMatch[1])} />
    );
  }
  if (path.startsWith("/llm-providers")) {
    return <LlmProviders />;
  }
  if (path.startsWith("/mcp-servers")) {
    return <McpServers />;
  }
  if (path.startsWith("/db-connections")) {
    return <DbConnections />;
  }
  // The model screens moved to the Analytics UI's model editor (analytics
  // TODO A3.8); a bookmark to one of them lands there.
  const moved = modelRedirect(path);
  if (moved) {
    return <Redirect to={moved} />;
  }
  // A run is addressed by its own id, as `getRun` is: which workflow it is of is
  // the server's answer, not the URL's.
  const runMatch = path.match(/^\/runs\/([^/]+)$/);
  if (runMatch) {
    return <RunDetail runId={decodeURIComponent(runMatch[1])} />;
  }
  const tokensMatch = path.match(/^\/runs\/([^/]+)\/tokens$/);
  if (tokensMatch) {
    return <RunTokens runId={decodeURIComponent(tokensMatch[1])} />;
  }
  const checklistRunMatch = path.match(/^\/checklist-runs\/([^/]+)$/);
  if (checklistRunMatch) {
    return (
      <ChecklistRun
        key={path}
        appId={null}
        runId={decodeURIComponent(checklistRunMatch[1])}
      />
    );
  }
  const checklistMatch = path.match(/^\/checklists\/([^/]+)$/);
  if (checklistMatch) {
    return (
      <ChecklistDetail
        key={path}
        appId={null}
        checklistId={decodeURIComponent(checklistMatch[1])}
      />
    );
  }
  if (path.startsWith("/users")) {
    return <Users />;
  }
  if (path.startsWith("/roles")) {
    return <Roles />;
  }
  if (path.startsWith("/settings")) {
    return <Settings key={path} requestedTab={settingsTabFromPath(path)} />;
  }
  if (path === "/source-control") {
    return (
      <SourceControlPage
        key={sourceControlPageKey(route)}
        initialPath={query.get("path") ?? undefined}
        initialTab={query.get("tab") ?? undefined}
        merge={query.get("merge") === "1"}
      />
    );
  }
  // Settings → Development → Code library (TODO F3.3).
  if (path.startsWith("/code-libraries")) {
    return <CodeLibraries />;
  }
  // Settings → Translations (shared) (TODO F6).
  if (path === "/translations") {
    return <SharedTranslations />;
  }
  // The signed-in admin's own two-factor authentication (design §7.2).
  if (path === "/account/security") {
    return <AccountSecurity />;
  }
  return <Tables />;
}
