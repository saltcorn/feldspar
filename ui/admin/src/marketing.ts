// Settings → Visitors (TODO-web-analytics WA10): the pure half of the marketing panels, so it is testable.

import type { ListMarketingBriefsResponse, ListMarketingLinksResponse } from "./client";

export type MarketingLink = ListMarketingLinksResponse[number];
export type MarketingBrief = ListMarketingBriefsResponse[number];

type Translate = (text: string) => string;

/** What an admin fills in about a link. */
export type LinkForm = {
  name: string;
  permissions: string[];
  applications: string[];
  auto_build: boolean;
  publish_dir: string;
  min_group: string;
  /** The URL parameters its totals may be broken down by: one per line or comma. */
  report_params: string;
  days: string;
};

export const NEW_LINK: LinkForm = {
  name: "",
  permissions: [],
  applications: [],
  auto_build: false,
  publish_dir: "",
  min_group: "10",
  report_params: "",
  days: "365",
};

/** The form of a link there is. Its end cannot be changed. */
export function linkForm(link: MarketingLink): LinkForm {
  return {
    name: link.name,
    permissions: link.permissions,
    applications: link.applications,
    auto_build: link.auto_build,
    publish_dir: link.publish_dir ?? "",
    min_group: String(link.min_group),
    report_params: (link.report_params ?? []).join("\n"),
    days: "",
  };
}

/** What the server takes for a form. */
export function linkBody(form: LinkForm) {
  return {
    name: form.name.trim(),
    permissions: form.permissions,
    applications: form.applications,
    auto_build: form.auto_build,
    publish_dir: form.publish_dir.trim() || null,
    min_group: Number(form.min_group),
    report_params: paramNames(form.report_params),
  };
}

/** The names in a list typed one per line or with commas. */
export function paramNames(text: string): string[] {
  return text
    .split(/[\n,]/)
    .map((name) => name.trim())
    .filter((name) => name !== "");
}

/** What a brief asks for, as the list shows it. */
export function briefKind(t: Translate, brief: MarketingBrief): string | null {
  return brief.kind === "variant" ? t("New variants of a test") : null;
}

/** Whether a form can be saved. */
export function linkComplete(form: LinkForm, isNew: boolean): boolean {
  const whole = (text: string, min: number) => /^\d+$/.test(text.trim()) && Number(text) >= min;
  return (
    form.name.trim() !== "" &&
    form.permissions.length > 0 &&
    (!form.permissions.includes("briefs") || form.applications.length > 0) &&
    whole(form.min_group, 2) &&
    (!isNew || whole(form.days, 1))
  );
}

/** `list` with or without `value`. */
export function toggled(list: string[], value: string, on: boolean): string[] {
  const rest = list.filter((v) => v !== value);
  return on ? [...rest, value] : rest;
}

/** The permissions, each with what it allows. */
export function permissionChoices(t: Translate): Array<{ name: string; label: string }> {
  return [
    { name: "briefs", label: t("Send briefs: ask for pages") },
    { name: "status", label: t("Read what became of its briefs") },
    { name: "results", label: t("Read totals of visits and conversions") },
  ];
}

export function linkBadge(t: Translate, link: MarketingLink): { label: string; tone: string } {
  if (link.state === "live") return { label: t("Active"), tone: "bg-green-lt" };
  if (link.state === "revoked") return { label: t("Revoked"), tone: "bg-red-lt" };
  return { label: t("Expired"), tone: "bg-secondary-lt" };
}

export function briefBadge(t: Translate, brief: MarketingBrief): { label: string; tone: string } {
  switch (brief.status) {
    case "building":
      return { label: t("Building"), tone: "bg-blue-lt" };
    case "ready":
      return { label: t("Ready to review"), tone: "bg-yellow-lt" };
    case "scheduled":
      return { label: t("Scheduled"), tone: "bg-purple-lt" };
    case "published":
      return brief.ended
        ? { label: t("Ended"), tone: "bg-secondary-lt" }
        : { label: t("Published"), tone: "bg-green-lt" };
    case "refused":
      return { label: t("Refused"), tone: "bg-red-lt" };
    case "retired":
      return { label: t("Retired"), tone: "bg-secondary-lt" };
    default:
      return { label: t("Received"), tone: "bg-azure-lt" };
  }
}

/** What can be done with a brief now. */
export function briefActions(brief: MarketingBrief): string[] {
  const waiting = brief.status === "ready" || brief.status === "scheduled";
  const draft = brief.has_draft && waiting ? ["preview", "share", "publish"] : [];
  switch (brief.status) {
    case "received":
      return ["build", "refuse", "retire"];
    case "building":
      return ["refuse", "retire"];
    case "ready":
      return [...draft, "build", "refuse", "retire"];
    case "scheduled":
      return [...draft, "unschedule", "build", "refuse", "retire"];
    case "published":
      return ["build", "retire"];
    case "refused":
      return ["build", "retire"];
    default:
      return [];
  }
}

/** A time as a `datetime-local` input shows it, in this browser's time zone: `2027-03-01T09:00`. */
export function localTimeInput(iso: string | null | undefined): string {
  if (!iso) return "";
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const two = (n: number) => String(n).padStart(2, "0");
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}T${two(at.getHours())}:${two(at.getMinutes())}`;
}

/** What a `datetime-local` input holds, as a time to send: `null` for none, or one that is no time. */
export function timeFromInput(value: string): string | null {
  if (!value.trim()) return null;
  const at = new Date(value);
  return Number.isNaN(at.getTime()) ? null : at.toISOString();
}

/** A path of this server as a whole address, to send to somebody. */
export function wholeAddress(origin: string, path: string): string {
  return `${origin}${path}`;
}

/** The kind of one line of a difference. */
export function diffLine(line: string): "added" | "removed" | "place" | "same" {
  if (line.startsWith("@@")) return "place";
  if (line.startsWith("+")) return "added";
  if (line.startsWith("-")) return "removed";
  return "same";
}
