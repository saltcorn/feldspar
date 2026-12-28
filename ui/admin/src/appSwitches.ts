// The applications, writes and routes an operator switched off (TODO-bus
// B1.4): how each is described in the notice above every admin screen. The
// switch itself is set by `feldspar app disable|read-only` and `feldspar route
// disable` (or undone here) and applies on every server.

import type { ListAppSwitchesResponse } from "./client";

export type AppSwitchEntry = ListAppSwitchesResponse[number];

type Translate = (text: string, args?: Record<string, string | number>) => string;

/** The entry's one line: what is off, on which application. */
export function switchSummary(entry: AppSwitchEntry, t: Translate): string {
  const app = entry.name ?? entry.subdomain ?? entry.app;
  switch (entry.switch) {
    case "disabled":
      return t("{app} is disabled: it answers every request with 503.", { app });
    case "read_only":
      return t("{app} is read-only: it refuses every write.", { app });
    default:
      return t("{route} on {app} is disabled.", { app, route: entry.route ?? "" });
  }
}

/** Who switched it and why, when those were given. */
export function switchDetail(entry: AppSwitchEntry, t: Translate): string {
  const parts: string[] = [];
  if (entry.reason) parts.push(t("Reason: {reason}", { reason: entry.reason }));
  if (entry.by) parts.push(t("by {by}", { by: entry.by }));
  parts.push(t("since {at}", { at: new Date(entry.at).toLocaleString() }));
  return parts.join(" · ");
}

/** The body that undoes `entry`. */
export function undoBody(entry: AppSwitchEntry) {
  return {
    app: entry.app,
    switch: entry.switch,
    route: entry.route ?? null,
    on: false,
    reason: null,
  };
}
