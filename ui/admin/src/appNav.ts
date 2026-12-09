// The Applications section of the sidebar, as data.
//
// The sidebar has two halves. **Data Layer** is the installation's shared
// furniture — tables, triggers, files, models, agents, users, settings — and is
// the same for everyone. **Applications** is about *one* application at a time:
// the admin picks the current one in the sidebar, and under the picker come the
// links for working on it, which depend on its framework the way the actions on
// its row in the applications list do. This module decides which links those are
// and when one is "here"; `AppSidebar.tsx` draws them.

import { claudeUrl, ideUrl } from "./App";
import { appUrl } from "./adminAddress";
import type { ListAgentsResponse, ListApplicationsResponse } from "./client";
import { applicationScreens, moduleScreenPath, type ModuleScreenRef } from "./moduleScreens";

type AppItem = ListApplicationsResponse[number];
type AgentItem = ListAgentsResponse[number];

/** The trait a builder agent carries, and its key naming the subdomain it checks
 * and builds (`sc_app::TRAIT_CODING` / `TRAIT_CFG_APPLICATION`). */
const BUILD_TRAIT = "coding";
const BUILD_TRAIT_APPLICATION = "application";

/** One link under the application picker. */
export type AppNavLink = {
  id:
  | "app-link"
  | "module"
  | "edit-code"
  | "claude"
  | "build"
  | "target"
  | "chat"
  | "views"
  | "pages"
  | "library"
  | "translations"
  | "checklists"
  | "settings"
  | "actions";
  label: string;
  /** Where it goes. Absent for the links that *do* something (build, build a
   * target) rather than go somewhere. */
  href?: string;
  /** Opens in a new tab (the application itself and the IDE are separate
   * pages). */
  external?: boolean;
  /** Route prefixes that light it up. */
  matches: string[];
  /** The build target a `target` link builds, and whether this server can
   * build it now (a state, not part of the target). */
  target?: TargetLink;
  /** What a module's screen is for, as its module says. */
  description?: string;
  /** Why the link cannot be followed now, shown as its tooltip; the link is
   * drawn disabled. */
  unavailable?: string;
};

/** A build target as its button needs it: what it is, and whether this server
 * can build it now. */
export type TargetLink = {
  name: string;
  label: string;
  readiness: {
    ready: boolean;
    missing: string[];
    from_environment?: string[];
    build_host?: string | null;
  };
};

/** A link's key among its siblings: an application has one link of each kind,
 * except `target`, of which it has one per target. */
export function linkKey(link: Pick<AppNavLink, "id" | "target" | "href">): string {
  if (link.target) return `${link.id}:${link.target.name}`;
  // A module's screens are one kind of link, told apart by where they go.
  if (link.id === "module") return `${link.id}:${link.href ?? ""}`;
  return link.id;
}

/** Where the admin itself is served: what an application's subdomain sits on. */
export type AdminLocation = Pick<Location, "protocol" | "host">;

// Where an app is served is the base domain's business, not the admin's own
// host's — the two part company once the admin UI moves to a subdomain.
export { appHost, appUrl, setServedBaseDomain } from "./adminAddress";

/** The coding agent that builds `app`, by name, if there is one.
 *
 * Found the way the server finds it when it deletes one: by a `coding` trait
 * naming the application, not by the name. An agent an admin made under the
 * conventional name for another job is not this application's builder, and one
 * they renamed still is. */
export function builderAgentFor(
  app: Pick<AppItem, "subdomain">,
  agents: Pick<AgentItem, "name" | "traits">[],
): string | null {
  const subdomain = app.subdomain.trim();
  const agent = agents.find((a) =>
    a.traits.some((t) => {
      if (t.trait !== BUILD_TRAIT) return false;
      const config = t.config as Record<string, unknown> | null;
      const target = config?.[BUILD_TRAIT_APPLICATION];
      return typeof target === "string" && target.trim() === subdomain;
    }),
  );
  return agent?.name ?? null;
}

/**
 * The links for working on `app`, in sidebar order.
 *
 * - **The application itself comes first**, on its own subdomain, in a new
 *   tab: it is what all the other links are for.
 * - The **screens modules add** for its framework follow it: Plan & build, the
 *   bundled App Constructor module's, on a React application.
 * - An application that is **built** from a source tree (React, code) gets the
 *   loop an admin works in: edit the code, build. A build rewrites the
 *   generated client first, so there is no separate link for that. One with no
 *   framework has a directory but no build, so it gets only the first.
 * - One that is **constructed** from views and pages (Saltcorn UI) gets those,
 *   and the library its views and pages place.
 * - Either gets **one** "Coding agent" link, when it has a coding agent of
 *   either kind (`codingAgentLink`).
 * - **Every application has checklists** (TODO-checklists C1.16): what is
 *   checked about it does not depend on how it is made.
 * - **Settings is always there, and always last**; deleting is not a sidebar
 *   action at all — it stays on the applications list, beside the rest of the
 *   rows, where it cannot be clicked on the way to something else.
 */
export function appNavLinks(
  app: Pick<
    AppItem,
    | "id"
    | "name"
    | "subdomain"
    | "builds"
    | "has_views"
    | "source"
    | "targets"
    | "claude"
    | "attributes"
  > & { framework: { name: string } },
  agent: string | null,
  admin: AdminLocation,
  /** The screens modules add (TODO-app-constructor AC12.4): an application's,
   * for its framework, are links right after the application link. */
  screens: ModuleScreenRef[] = [],
): AppNavLink[] {
  const base = `/applications/${encodeURIComponent(app.id)}`;
  const links: AppNavLink[] = [
    {
      id: "app-link",
      label: "Application link",
      href: appUrl(app.subdomain, admin),
      external: true,
      matches: [],
    },
  ];
  for (const screen of applicationScreens(screens, app.framework.name)) {
    const path = moduleScreenPath(app.id, screen.segment, screen.name);
    links.push({
      id: "module",
      label: screen.label,
      description: screen.description || undefined,
      href: `#${path}`,
      matches: [path],
    });
  }
  // Any application with a directory of its own — built from it, or (with no
  // framework) serving it as it is — can have it opened in the IDE.
  if (app.source) {
    links.push({
      id: "edit-code",
      label: "Edit code",
      href: ideUrl(app.source.store),
      external: true,
      matches: [],
    });
  }
  if (app.builds) {
    links.push({ id: "build", label: "Build", matches: [] });
    // The builds the framework offers beside the web bundle, each its own
    // button right under Build — an Android APK is built from the same project.
    for (const target of app.targets) {
      links.push({ id: "target", label: `Build ${target.label}`, matches: [], target });
    }
  }
  if (app.has_views) {
    links.push({ id: "views", label: "Views", href: `#${base}/views`, matches: [`${base}/views`] });
    links.push({ id: "pages", label: "Pages", href: `#${base}/pages`, matches: [`${base}/pages`] });
    links.push({
      id: "library",
      label: "Library",
      href: `#${base}/library`,
      matches: [`${base}/library`],
    });
  }
  const coding = codingAgentLink(app, agent);
  if (coding) links.push(coding);
  links.push({
    id: "checklists",
    label: "Checklists",
    href: `#${base}/checklists`,
    matches: [`${base}/checklists`],
  });
  links.push({
    id: "settings",
    // The application's settings; the installation's own Settings entry is
    // in another section of the same sidebar.
    label: "Settings",
    href: `#${base}/edit`,
    matches: [`${base}/edit`, `${base}/app-settings`],
  });
  return links;
}

/** The links that *do* something with an application, or open something
 * beside it — open it, edit its code, start its coding agent, build it, check
 * it, a module's screen for it — rather than being one of its parts. They are on its
 * Actions screen (`screens/ApplicationActions.tsx`), not in the sidebar, which
 * would grow with every target and every module's screen. */
export const ACTION_LINK_IDS: ReadonlySet<AppNavLink["id"]> = new Set<AppNavLink["id"]>([
  "app-link",
  "module",
  "edit-code",
  "claude",
  "chat",
  "build",
  "target",
  "checklists",
]);

/** The links on an application's Actions screen, out of {@link appNavLinks}. */
export function actionLinks(links: AppNavLink[]): AppNavLink[] {
  return links.filter((link) => ACTION_LINK_IDS.has(link.id));
}

/** The sidebar's links for an application: its Actions screen first, then its
 * parts. Actions lights up on the screen itself and on the screens its actions
 * open here: a module's screen, and the checklists. */
export function sidebarLinks(appId: string, links: AppNavLink[]): AppNavLink[] {
  const base = `/applications/${encodeURIComponent(appId)}`;
  return [
    {
      id: "actions",
      label: "Actions",
      href: `#${base}/actions`,
      // `/tools` is the screen's old address, still served for old links.
      matches: [`${base}/actions`, `${base}/tools`, `${base}/m`, `${base}/checklists`],
    },
    ...links.filter((link) => !ACTION_LINK_IDS.has(link.id)),
  ];
}

/** Whether a link is the current screen. A prefix must end at a path segment, so
 * `…/views` lights up for a view's editor but not for a sibling that merely
 * starts with the same letters. */
export function linkActive(link: Pick<AppNavLink, "matches">, path: string): boolean {
  return link.matches.some((prefix) => path === prefix || path.startsWith(`${prefix}/`));
}

/** The application a route is about, if it is about one — which makes it the
 * current application, so following a link to an app's screen from anywhere
 * (the list, a notice) brings the sidebar along with it. */
export function appIdFromRoute(path: string): string | null {
  const match = path.match(/^\/applications\/([^/]+)\//);
  return match ? decodeURIComponent(match[1]) : null;
}

/** Whether a route is the applications list itself (or creating one), which is
 * what the picker's own "All applications" entry stands for. */
export function onApplicationsList(path: string): boolean {
  return path === "/applications" || path === "/applications/new";
}

/** The application attribute naming which coding agent its sidebar link opens
 * (UX1.5). Read by the admin UI only: the server stores it with the rest of
 * the bag and does nothing with it. */
export const CODING_AGENT_ATTRIBUTE = "coding_agent";

/** The coding agents an application's link can open: Claude Code in the IDE's
 * terminal, in the application's directory, or the built-in coding agent's
 * chat. */
export type CodingAgentChoice = "claude" | "agent";

/** The choice stored on an application, or `null` when none is (or what is
 * stored is not one). */
export function storedCodingAgent(attributes: unknown): CodingAgentChoice | null {
  if (!attributes || typeof attributes !== "object" || Array.isArray(attributes)) return null;
  const value = (attributes as Record<string, unknown>)[CODING_AGENT_ATTRIBUTE];
  return value === "claude" || value === "agent" ? value : null;
}

/** `attributes` with the coding-agent choice written in. `null` (there was
 * nothing to choose from) leaves what is stored as it was. */
export function withCodingAgent(
  attributes: Record<string, unknown>,
  choice: CodingAgentChoice | null,
): Record<string, unknown> {
  return choice ? { ...attributes, [CODING_AGENT_ATTRIBUTE]: choice } : attributes;
}

/** Whether Claude Code can start for `app` now: it needs a directory, and the
 * server's say-so. */
export function claudeAvailable(app: Pick<AppItem, "source" | "claude">): boolean {
  return !!app.source && app.claude.available;
}

/** Which coding agent the application's one link opens.
 *
 * The stored choice, when it can be followed. Otherwise — nothing chosen, or
 * the chosen one is not there (Claude Code switched off, the agent deleted) —
 * Claude Code where it can start, else the built-in agent. An application
 * with a directory but neither gets the Claude Code link disabled, with the
 * server's reason: it teaches what to change. */
export function codingAgentTarget(
  app: Pick<AppItem, "source" | "claude" | "attributes">,
  agent: string | null,
): CodingAgentChoice | null {
  const claude = claudeAvailable(app);
  const chosen = storedCodingAgent(app.attributes);
  if (chosen === "agent" && agent) return "agent";
  if (chosen === "claude" && claude) return "claude";
  if (claude) return "claude";
  if (agent) return "agent";
  return app.source ? "claude" : null;
}

/** What the settings' coding-agent selector starts on: the one the link opens
 * now — the stored choice, or Claude Code where it can start, else the
 * built-in agent — so it always names an agent rather than "Default". `null`
 * when neither can be chosen. */
export function selectedCodingAgent(
  app: Pick<AppItem, "source" | "claude" | "attributes">,
  agent: string | null,
): CodingAgentChoice | null {
  const target = codingAgentTarget(app, agent);
  if (target === "claude") return claudeAvailable(app) ? "claude" : null;
  return target;
}

/** The sidebar's one "Coding agent" link for `app`, or `null` when it has no
 * coding agent of either kind. */
export function codingAgentLink(
  app: Pick<AppItem, "name" | "source" | "claude" | "attributes">,
  agent: string | null,
): AppNavLink | null {
  const target = codingAgentTarget(app, agent);
  if (target === "agent" && agent) {
    return {
      id: "chat",
      label: "Coding agent",
      href: `#/agents/${encodeURIComponent(agent)}/chat`,
      // A new chat is a thing to start, not a place to be: the chat screen
      // belongs to Agents, which is what lights up once it is open.
      matches: [],
    };
  }
  if (target === "claude" && app.source) {
    // The application's directory with Claude Code already running in it.
    return {
      id: "claude",
      label: "Coding agent",
      href: claudeUrl(app.source.store, app.name),
      external: true,
      matches: [],
      unavailable: app.claude.available
        ? undefined
        : (app.claude.reason ?? "Claude Code cannot start here"),
    };
  }
  return null;
}
