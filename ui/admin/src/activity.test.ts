/**
 * Home's Activity card: what is running, what it shows of what ran, how each
 * is named, and where to look further.
 */

import { describe, expect, it } from "vitest";

import {
  HOME_RECENT,
  POLL_IDLE_MS,
  POLL_RUNNING_MS,
  activityLinks,
  activityTitle,
  homeActivities,
  isRunning,
  outcomeLabel,
  pollDelay,
  type ActivityItem,
} from "./activity";

const t = (text: string, values?: Record<string, unknown>) =>
  text.replace(/\{(\w+)\}/g, (_, key: string) => String(values?.[key] ?? ""));

function item(overrides: Partial<ActivityItem>): ActivityItem {
  return {
    id: "x",
    kind: "target",
    application_id: "a1",
    application: "Todo",
    label: "Android APK",
    status: "succeeded",
    ok: true,
    started_at: "2026-12-14T10:00:00Z",
    finished_at: "2026-12-14T10:01:00Z",
    ...overrides,
  };
}

describe("activity", () => {
  it("counts a build waiting for a build host as running", () => {
    expect(isRunning(item({ status: "queued" }))).toBe(true);
    expect(isRunning(item({ status: "running" }))).toBe(true);
    expect(isRunning(item({ status: "failed" }))).toBe(false);
    expect(isRunning(item({ status: "passed" }))).toBe(false);
  });

  it("shows on Home what runs, then only the newest that finished", () => {
    const finished = Array.from({ length: 8 }, (_, n) => item({ id: `f${n}` }));
    const running = item({ id: "r", status: "running", ok: false, finished_at: null });
    const { running: now, finished: recent } = homeActivities([running, ...finished]);
    expect(now.map((a) => a.id)).toEqual(["r"]);
    expect(recent.map((a) => a.id)).toEqual(finished.slice(0, HOME_RECENT).map((a) => a.id));
  });

  it("reads the list again sooner while something runs", () => {
    expect(pollDelay([item({ status: "running" }), item({ status: "failed" })])).toBe(POLL_RUNNING_MS);
    expect(pollDelay([item({ status: "succeeded" })])).toBe(POLL_IDLE_MS);
    expect(pollDelay([])).toBe(POLL_IDLE_MS);
  });

  it("names each kind of activity", () => {
    expect(activityTitle(item({ kind: "target", label: "Android APK" }), t)).toBe("Build Android APK");
    expect(activityTitle(item({ kind: "checklist", label: "Sign in" }), t)).toBe("Checklist Sign in");
    expect(outcomeLabel(item({ status: "queued" }), t)).toBe("Waiting for a build host");
    expect(outcomeLabel(item({ status: "incomplete" }), t)).toBe("Incomplete");
  });

  it("links a build to its file and log, and a checklist run to its run", () => {
    const android = item({
      kind: "target",
      store: "apps",
      artifact: "todo/android-output/app-release.aab",
      log_path: "todo/build-logs/android-1.log",
    });
    expect(activityLinks(android, t)).toEqual([
      { label: "Download it from Files", href: "#/files/apps/todo/android-output" },
      { label: "Log", href: "#/files/apps/todo/build-logs" },
    ]);
    // A failed build has a log but no file.
    expect(activityLinks({ ...android, artifact: null }, t).map((l) => l.label)).toEqual(["Log"]);
    // A build that ended before it wrote anything has nothing to link to.
    expect(activityLinks(item({}), t)).toEqual([]);
    expect(activityLinks(item({ kind: "checklist", id: "run1" }), t)).toEqual([
      { label: "Open the run", href: "#/applications/a1/checklists/runs/run1" },
    ]);
    expect(activityLinks(item({ kind: "checklist", id: "run1", application_id: null }), t)[0].href).toBe(
      "#/checklist-runs/run1",
    );
  });
});
