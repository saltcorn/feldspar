// The rows of Home's Activity card (`activity.ts`): what runs, with how long,
// where, the step it is on and its log; and what ran, with how it went and
// where its file and log are. Nothing here starts a
// build; a running target build can be cancelled.

import { useEffect, useRef, useState } from "react";
import Button from "react-bootstrap/Button";
import Spinner from "react-bootstrap/Spinner";

import { api, errorMessage } from "./api";
import { cancelTargetBuild, lastLogLine, stripAnsi, targetKey, useAppActions } from "./appActions";
import {
  activityLinks,
  activityTitle,
  isRunning,
  outcomeLabel,
  pollDelay,
  POLL_IDLE_MS,
  type ActivityItem,
} from "./activity";
import { IconCheck, IconX } from "./icons";
import { useT } from "./i18n";
import { elapsedLabel } from "./runInfo";

/** The newest `limit` activities, read again every few seconds while one
 * runs, and after a build this tab started or finished. */
export function useActivities(limit: number): {
  items: ActivityItem[] | null;
  error: string | null;
} {
  const { t } = useT();
  const { version } = useAppActions();
  const [items, setItems] = useState<ActivityItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    let timer: number | undefined;
    const load = async () => {
      let delay = POLL_IDLE_MS;
      try {
        const answer = await api.listActivities({ limit });
        if (!live) return;
        setItems(answer.activities);
        setError(null);
        delay = pollDelay(answer.activities);
      } catch (err) {
        if (!live) return;
        setError(errorMessage(err, t("Could not load the activity.")));
      }
      timer = window.setTimeout(() => void load(), delay);
    };
    void load();
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [limit, version]);
  return { items, error };
}

/** Now, every second while something runs, for the elapsed times. */
function useNow(ticking: boolean): string {
  const [now, setNow] = useState(() => new Date().toISOString());
  useEffect(() => {
    if (!ticking) return;
    const timer = window.setInterval(() => setNow(new Date().toISOString()), 1000);
    return () => window.clearInterval(timer);
  }, [ticking]);
  return now;
}

/** A list of activities, as the rows of a card. */
export function ActivityRows({ items, showApp = true }: { items: ActivityItem[]; showApp?: boolean }) {
  const now = useNow(items.some(isRunning));
  return (
    <div className="list-group list-group-flush">
      {items.map((item) =>
        isRunning(item) ? (
          <RunningRow key={item.id} item={item} now={now} showApp={showApp} />
        ) : (
          <FinishedRow key={item.id} item={item} showApp={showApp} />
        ),
      )}
    </div>
  );
}

function RunningRow({ item, now, showApp }: { item: ActivityItem; now: string; showApp: boolean }) {
  const { t } = useT();
  const actions = useAppActions();
  const [showLog, setShowLog] = useState(false);
  const facts = [
    showApp ? item.application : null,
    outcomeLabel(item, t),
    t("for {time}", { time: elapsedLabel(item.started_at, now) }),
    item.build_host ? t("on the build host {host}", { host: item.build_host }) : null,
  ].filter(Boolean);
  const step = lastLogLine(item.log ?? undefined);
  const canCancel = Boolean(item.kind === "target" && item.target && item.application_id);
  const cancelling =
    canCancel && Boolean(actions.cancelling[targetKey(item.application_id!, item.target!)]);
  const links = activityLinks(item, t);
  return (
    <div className="list-group-item">
      <div className="row align-items-center">
        <div className="col-auto">
          <Spinner size="sm" animation={item.status === "queued" ? "grow" : "border"} />
        </div>
        <div className="col text-truncate">
          <div>
            {activityTitle(item, t)}
            <span className="text-secondary small ms-2">{facts.join(" · ")}</span>
          </div>
          {step && (
            <div className="text-secondary small font-monospace text-truncate" title={step}>
              {step}
            </div>
          )}
        </div>
        {item.log != null && (
          <div className="col-auto">
            <Button variant="link" size="sm" className="px-0" onClick={() => setShowLog((shown) => !shown)}>
              {showLog ? t("Hide log") : t("Show log")}
            </Button>
          </div>
        )}
        {canCancel && (
          <div className="col-auto">
            <Button
              variant="outline-danger"
              size="sm"
              disabled={cancelling}
              onClick={() =>
                void cancelTargetBuild(
                  { id: item.application_id!, name: item.application ?? "" },
                  item.target!,
                )
              }
            >
              {cancelling ? t("Cancelling…") : t("Cancel")}
            </Button>
          </div>
        )}
      </div>
      {showLog && (
        <>
          <LogTail text={stripAnsi(item.log ?? "")} />
          {links.map((link) => (
            <a key={link.href} className="small me-3" href={link.href}>
              {link.label}
            </a>
          ))}
        </>
      )}
    </div>
  );
}

function FinishedRow({ item, showApp }: { item: ActivityItem; showApp: boolean }) {
  const { t } = useT();
  const ended = item.finished_at ?? item.started_at;
  const took = item.finished_at ? elapsedLabel(item.started_at, item.finished_at) : "";
  const facts = [
    showApp ? item.application : null,
    outcomeLabel(item, t),
    new Date(ended).toLocaleString(),
    took ? t("took {time}", { time: took }) : null,
    item.build_host ? t("on the build host {host}", { host: item.build_host }) : null,
  ].filter(Boolean);
  const links = activityLinks(item, t);
  return (
    <div className="list-group-item">
      <div className="row align-items-center">
        <div className="col-auto">
          {item.ok ? (
            <IconCheck className="text-green" />
          ) : (
            <IconX className={item.status === "incomplete" ? "text-yellow" : "text-red"} />
          )}
        </div>
        <div className="col text-truncate">
          <div>
            {activityTitle(item, t)}
            <span className="text-secondary small ms-2">{facts.join(" · ")}</span>
          </div>
          {!item.ok && item.error && (
            <div className="text-secondary small text-truncate" title={item.error}>
              {item.error}
            </div>
          )}
        </div>
        {links.map((link) => (
          <div className="col-auto" key={link.href}>
            <a className="small" href={link.href}>
              {link.label}
            </a>
          </div>
        ))}
      </div>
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
