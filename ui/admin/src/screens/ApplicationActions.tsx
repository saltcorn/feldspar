// An application's Actions: everything one can *do* with it, or open beside it,
// rather than one of its parts — open it, edit its code, start its coding
// agent, build it and each of its targets, check it, and the screens modules
// add for it.
// The screen starts with what is running for the application (`ActivityCard`).
//
// These used to be sidebar links, which grew with every build target and every
// module's screen; the sidebar now has one link here (`sidebarLinks` in
// `appNav.ts`). Which actions an application has is still `appNavLinks`'s answer,
// so this screen and the old links cannot disagree.

import { useEffect, useRef, useState, type ReactNode } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Spinner from "react-bootstrap/Spinner";

import { api, errorMessage } from "../api";
import {
  appActivity,
  buildApplication,
  buildApplicationTarget,
  buildStatus,
  cancelTargetBuild,
  filesUrl,
  lastLogLine,
  resumeTargetBuilds,
  showAppOutcome,
  targetBuilding,
  stripAnsi,
  targetNotReadyNotice,
  useAppActions,
  type Activity,
} from "../appActions";
import { appNavLinks, builderAgentFor, linkKey, actionLinks, type AppNavLink } from "../appNav";
import { LINK_ICONS } from "../AppSidebar";
import { applicationCrumbs } from "../breadcrumbs";
import type { ListAgentsResponse, ListApplicationsResponse } from "../client";
import { IconAlertTriangle, IconChevronRight, IconExternalLink } from "../icons";
import { AlertBody, PageBody, PageHeader } from "../layout";
import { moduleScreensOf, type ModuleScreenRef } from "../moduleScreens";
import { T, useT } from "../i18n";
import type { Translate } from "../panelHeading";
import { elapsedLabel } from "../runInfo";

type AppItem = ListApplicationsResponse[number];
type AgentItem = ListAgentsResponse[number];

/** The groups the actions are shown in, in order, by the kinds of link in each. */
const GROUPS: { title: (t: Translate) => string; ids: AppNavLink["id"][] }[] = [
  { title: (t) => t("Open and edit"), ids: ["app-link", "edit-code", "claude", "chat"] },
  { title: (t) => t("Build"), ids: ["build", "target"] },
  { title: (t) => t("Check"), ids: ["checklists"] },
  { title: (t) => t("From modules"), ids: ["module"] },
];

export function ApplicationActions({ appId }: { appId: string }) {
  const { t } = useT();
  const actions = useAppActions();
  const [app, setApp] = useState<AppItem | null>(null);
  const [agents, setAgents] = useState<AgentItem[]>([]);
  const [screens, setScreens] = useState<ModuleScreenRef[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);

  // Read again after a build (`actions.version`): a build can change what the
  // application offers.
  useEffect(() => {
    let live = true;
    Promise.all([
      api.listApplications(),
      // A server without agents or modules simply offers fewer actions.
      api.listAgents().catch(() => [] as AgentItem[]),
      api
        .listModules()
        .then(moduleScreensOf)
        .catch(() => [] as ModuleScreenRef[]),
    ])
      .then(([apps, foundAgents, foundScreens]) => {
        if (!live) return;
        const found = apps.find((a) => a.id === appId) ?? null;
        setApp(found);
        setAgents(foundAgents);
        setScreens(foundScreens);
        setLoadError(found ? null : t("That application no longer exists."));
      })
      .catch((err) => live && setLoadError(errorMessage(err, t("Could not load the application."))));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appId, actions.version]);

  // A target build still running on the server is picked up, so its button
  // says it is building.
  const appKey = app ? `${app.id}:${app.targets.map((target) => target.name).join(",")}` : "";
  useEffect(() => {
    if (app) void resumeTargetBuilds(app);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appKey]);

  const links = app ? actionLinks(appNavLinks(app, builderAgentFor(app, agents), window.location, screens)) : [];

  return (
    <>
      <PageHeader crumbs={applicationCrumbs(t, appId, app?.name ?? null)} title={t("Actions")} />
      <PageBody>
        <p className="text-secondary">
          <T text="What you can do with this application: open it, edit its code, build and check it, and the screens modules add for it." />
        </p>
        {loadError && (
          <Alert variant="danger">
            <AlertBody>{loadError}</AlertBody>
          </Alert>
        )}
        {!app && !loadError && <Spinner animation="border" role="status" />}
        {app && <ActivityCard app={app} items={appActivity(actions, app.id)} />}
        {app &&
          GROUPS.map((group) => {
            const inGroup = links.filter((link) => group.ids.includes(link.id));
            if (inGroup.length === 0) return null;
            return (
              <div className="card mb-4" key={group.ids[0]}>
                <div className="card-header">
                  <h3 className="card-title">{group.title(t)}</h3>
                </div>
                <div className="list-group list-group-flush">
                  {inGroup.map((link) => (
                    <ToolRow
                      key={linkKey(link)}
                      app={app}
                      link={link}
                      busy={
                        link.id === "build"
                          ? buildStatus(actions, app.id) === "building"
                          : link.target
                            ? targetBuilding(actions, app.id, link.target.name)
                            : false
                      }
                    />
                  ))}
                </div>
              </div>
            );
          })}
      </PageBody>
    </>
  );
}

/** What runs for the application right now: each build, how long it has run,
 * where, and the step it is on, with its log on request; a target build can be
 * cancelled. The news when one ends comes as a toast, as before. */
function ActivityCard({ app, items }: { app: AppItem; items: Activity[] }) {
  const { t } = useT();
  const running = items.length > 0;
  // The clock the elapsed times count on, ticking only while something runs.
  const [now, setNow] = useState(() => new Date().toISOString());
  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => setNow(new Date().toISOString()), 1000);
    return () => window.clearInterval(timer);
  }, [running]);
  return (
    <div className="card mb-4" aria-live="polite">
      <div className="card-header">
        <h3 className="card-title">{t("Activity")}</h3>
      </div>
      {running ? (
        <div className="list-group list-group-flush">
          {items.map((item) => (
            <ActivityRow
              key={item.key}
              item={item}
              now={now}
              onCancel={item.target ? () => void cancelTargetBuild(app, item.target!) : undefined}
            />
          ))}
        </div>
      ) : (
        <div className="card-body text-secondary">
          {t("Nothing is running. Builds started below show their progress here.")}
        </div>
      )}
    </div>
  );
}

function ActivityRow({ item, now, onCancel }: { item: Activity; now: string; onCancel?: () => void }) {
  const { t } = useT();
  const [showLog, setShowLog] = useState(false);
  const label =
    item.key === "build" ? t("Build") : item.key === "update" ? t("Rewriting the generated code") : item.label;
  const facts = [
    item.status === "queued" ? t("waiting for a build host") : null,
    item.since ? t("for {time}", { time: elapsedLabel(item.since, now) }) : null,
    item.host ? t("on the build host {host}", { host: item.host }) : null,
  ].filter(Boolean);
  const step = lastLogLine(item.log);
  const logDir = item.logPath?.split("/").slice(0, -1).join("/");
  return (
    <div className="list-group-item">
      <div className="row align-items-center">
        <div className="col-auto">
          <Spinner size="sm" animation={item.status === "queued" ? "grow" : "border"} />
        </div>
        <div className="col text-truncate">
          <div>
            {label}
            {facts.length > 0 && <span className="text-secondary small ms-2">{facts.join(" · ")}</span>}
          </div>
          {step && (
            <div className="text-secondary small font-monospace text-truncate" title={step}>
              {step}
            </div>
          )}
        </div>
        {item.log !== undefined && (
          <div className="col-auto">
            <Button variant="link" size="sm" className="px-0" onClick={() => setShowLog((shown) => !shown)}>
              {showLog ? t("Hide log") : t("Show log")}
            </Button>
          </div>
        )}
        {onCancel && (
          <div className="col-auto">
            <Button variant="outline-danger" size="sm" disabled={item.cancelling} onClick={onCancel}>
              {item.cancelling ? t("Cancelling…") : t("Cancel")}
            </Button>
          </div>
        )}
      </div>
      {showLog && (
        <>
          <LogTail text={stripAnsi(item.log ?? "")} />
          {item.store && logDir && (
            <a className="small" href={filesUrl(item.store, logDir)}>
              {t("The whole log is in Files")}
            </a>
          )}
        </>
      )}
    </div>
  );
}

/** The end of a log, kept scrolled to its newest line unless the admin has
 * scrolled up to read. */
function LogTail({ text }: { text: string }) {
  const ref = useRef<HTMLPreElement>(null);
  const following = useRef(true);
  useEffect(() => {
    const pre = ref.current;
    if (pre && following.current) pre.scrollTop = pre.scrollHeight;
  }, [text]);
  return (
    <pre
      ref={ref}
      className="app-outcome-log mt-2 mb-1 text-pre-wrap text-break"
      onScroll={(event) => {
        const pre = event.currentTarget;
        following.current = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 8;
      }}
    >
      {text.trim()}
    </pre>
  );
}

/** One action: its icon, name and what it does, and the button that does it. */
function ToolRow({ app, link, busy }: { app: AppItem; link: AppNavLink; busy: boolean }) {
  const { t } = useT();
  // A target this server cannot build yet: it says what is missing, and its
  // button shows that again rather than building.
  const missing = link.target?.readiness.missing ?? [];
  const description = actionDescription(link, t);
  const run = () =>
    void (link.target
      ? missing.length
        ? showAppOutcome(targetNotReadyNotice(app, link.target))
        : buildApplicationTarget(app, link.target)
      : buildApplication(app));

  // The whole row is clickable. On the right, an icon shows whether a link opens
  // a new tab or stays in the admin; a running build shows a spinner instead.
  // Build rows get no icon, since they start a build rather than open a page.
  let end: ReactNode = null;
  if (busy) {
    end = (
      <span className="text-secondary small">
        <Spinner size="sm" className="me-2" />
        {t("Building…")}
      </span>
    );
  } else if (link.href && !link.unavailable) {
    end = link.external ? <IconExternalLink className="icon-2" /> : <IconChevronRight className="icon-2" />;
  }

  const content = (
    <div className="row align-items-center">
      <div className="col-auto text-secondary">{LINK_ICONS[link.id]}</div>
      <div className="col">
        <div>
          {link.label}
          {missing.length > 0 && (
            <span className="ms-2 text-warning" aria-label={t("setup needed")}>
              <IconAlertTriangle className="icon-2" />
            </span>
          )}
        </div>
        {description && <div className="text-secondary small">{description}</div>}
        {link.unavailable && <div className="text-secondary small">{link.unavailable}</div>}
      </div>
      {end && <div className="col-auto text-secondary">{end}</div>}
    </div>
  );

  // Cannot be used now: drawn disabled, with the reason in the row.
  if (link.unavailable) {
    return (
      <div className="list-group-item disabled" aria-disabled="true">
        {content}
      </div>
    );
  }
  if (link.href) {
    return (
      <a
        className="list-group-item list-group-item-action"
        href={link.href}
        target={link.external ? "_blank" : undefined}
        rel={link.external ? "noreferrer" : undefined}
      >
        {content}
      </a>
    );
  }
  // Build and the build targets: the row starts the build.
  return (
    <button type="button" className="list-group-item list-group-item-action" disabled={busy} onClick={run}>
      {content}
    </button>
  );
}

/** What an action does, in a sentence; for a build target, what it still needs or
 * where it builds. */
export function actionDescription(link: AppNavLink, t: Translate): string | undefined {
  switch (link.id) {
    case "app-link":
      return t("The running application, in a new tab.");
    case "edit-code":
      return t("The application's files in the IDE, in a new tab.");
    case "claude":
      return t("Claude Code in the IDE's terminal, in the application's directory.");
    case "chat":
      return t("A new chat with the agent that builds this application.");
    case "build":
      return t(
        "Rewrite this application's generated client, hooks and schema from its current definition, then build it",
      );
    case "target": {
      const readiness = link.target?.readiness;
      if (readiness?.missing.length) return readiness.missing.join(" ");
      if (readiness?.build_host) return t("Builds on the build host {host}", { host: readiness.build_host });
      if (readiness?.from_environment?.length) return readiness.from_environment.join(" ");
      return undefined;
    }
    case "checklists":
      return t("Steps that check the application works, run by hand or after each build.");
    case "module":
      // The module's own sentence; the general one for a module that has none.
      return link.description ?? t("A screen a module adds for this application.");
    default:
      return undefined;
  }
}
