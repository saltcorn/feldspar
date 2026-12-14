// What runs and ran on this server (`listActivities`), as Home's Activity card
// shows it: every application's target builds, here or on a build host, and
// checklist runs. It only watches: builds are started from the sidebar. A
// running target build can be cancelled.

import { filesUrl } from "./appActions";
import { checklistRunPath } from "./checklists";
import type { ListActivitiesResponse } from "./client";
import type { Translate } from "./panelHeading";

export type ActivityItem = ListActivitiesResponse["activities"][number];

/** How many finished activities Home shows, under what is running. */
export const HOME_RECENT = 5;

/** How often the list is read again while something runs, and otherwise. */
export const POLL_RUNNING_MS = 3000;
export const POLL_IDLE_MS = 15000;

/** Whether it has still to finish: running, or waiting for a build host. */
export function isRunning(item: Pick<ActivityItem, "status">): boolean {
  return item.status === "running" || item.status === "queued";
}

/** Home's share of the list: everything running, then the newest `count`
 * that have finished. */
export function homeActivities(
  items: ActivityItem[],
  count = HOME_RECENT,
): { running: ActivityItem[]; finished: ActivityItem[] } {
  return {
    running: items.filter(isRunning),
    finished: items.filter((item) => !isRunning(item)).slice(0, count),
  };
}

/** How soon to read the list again. */
export function pollDelay(items: Pick<ActivityItem, "status">[]): number {
  return items.some(isRunning) ? POLL_RUNNING_MS : POLL_IDLE_MS;
}

/** What ran, in a few words. */
export function activityTitle(item: Pick<ActivityItem, "kind" | "label">, t: Translate): string {
  switch (item.kind) {
    case "target":
      return t("Build {target}", { target: item.label });
    case "checklist":
      return t("Checklist {name}", { name: item.label });
    default:
      return item.label;
  }
}

/** How it went, in a word. */
export function outcomeLabel(item: Pick<ActivityItem, "status">, t: Translate): string {
  switch (item.status) {
    case "queued":
      return t("Waiting for a build host");
    case "running":
      return t("Running");
    case "succeeded":
      return t("Succeeded");
    case "passed":
      return t("Passed");
    case "incomplete":
      return t("Incomplete");
    case "error":
      return t("Error");
    default:
      return t("Failed");
  }
}

/** The directory `path` is in, relative to its store. */
function dirOf(path: string): string {
  return path.split("/").slice(0, -1).join("/");
}

/** Where to look further: the artifact, the log, or the checklist run. */
export function activityLinks(
  item: Pick<ActivityItem, "kind" | "id" | "application_id" | "store" | "artifact" | "log_path">,
  t: Translate,
): { label: string; href: string }[] {
  if (item.kind === "checklist") {
    return [{ label: t("Open the run"), href: `#${checklistRunPath(item.id, item.application_id)}` }];
  }
  const links: { label: string; href: string }[] = [];
  if (item.store && item.artifact) {
    links.push({ label: t("Download it from Files"), href: filesUrl(item.store, dirOf(item.artifact)) });
  }
  if (item.store && item.log_path) {
    links.push({ label: t("Log"), href: filesUrl(item.store, dirOf(item.log_path)) });
  }
  return links;
}
