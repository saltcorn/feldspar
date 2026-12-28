// Access records as the admin screens show them (design §14.13, SM10.5): who
// read a row, and which rows an account read, each as a list of records, one
// per account, row, way and hour.
//
// The screens are `RowSeenBy` (the row form's "Seen by" tab) and `RowsSeenDialog`
// (a user's "Rows seen"); what is worth testing about them is here.

import type { GetRowSeenByResponse, ListRowsSeenQuery } from "./client";

/** What `getRowSeenBy` and `listRowsSeen` answer. */
export type SeenBy = GetRowSeenByResponse;
/** One record: one account reading one row one way within one hour. */
export type AccessRecord = SeenBy["records"][number];
/** An hour some of whose records were dropped at the recorder's cap. */
export type AccessGap = SeenBy["incomplete"][number];

/** How a row was read, in a few words, in the reader's language. */
export function wayLabel(way: string, t: (text: string) => string = (text) => text): string {
  switch (way) {
    case "list":
      return t("Listed by the API");
    case "graphql":
      return t("GraphQL");
    case "view":
      return t("Shown in a view");
    case "code":
      return t("Read by code");
    case "custom_query":
      return t("Custom query");
    case "live":
      return t("Live update");
    case "export":
      return t("Exported");
    case "download":
      return t("File downloaded");
    case "admin":
      return t("Admin screens");
    case "agent":
      return t("Read by an agent");
    case "sync":
      return t("Synced to a device");
    default:
      return way;
  }
}

/** Who read the row: the account's address, or its id once it is gone. */
export function readerLabel(record: AccessRecord): string {
  return record.user_email ?? record.user_id;
}

/** "3 times", or nothing for one read. */
export function readsNote(reads: number): string | null {
  return reads > 1 ? `×${reads}` : null;
}

/** The filter boxes over a user's rows seen. */
export type RowsSeenFilterForm = { table: string; since: string; until: string };

export function newRowsSeenFilter(): RowsSeenFilterForm {
  return { table: "", since: "", until: "" };
}

/** The filters as a query: an empty box is no filter. A date box (`YYYY-MM-DD`)
 * is sent as typed: the server reads a bare date as that day's midnight UTC. */
export function rowsSeenQuery(form: RowsSeenFilterForm, limit?: number): ListRowsSeenQuery {
  const query: ListRowsSeenQuery = {};
  if (form.table.trim()) query.table = form.table.trim();
  if (form.since) query.since = form.since;
  if (form.until) query.until = form.until;
  if (limit !== undefined) query.limit = limit;
  return query;
}

const CSV_COLUMNS = [
  "hour",
  "user_id",
  "user_email",
  "table",
  "row",
  "way",
  "reads",
  "first_at",
  "last_at",
  "route",
  "application_id",
  "request_id",
] as const;

function csvCell(value: unknown): string {
  if (value === null || value === undefined) return "";
  const text = String(value);
  // A cell a spreadsheet would run as a formula gets a leading apostrophe:
  // an email or a route is typed by somebody else.
  const safe = /^[=+\-@\t\r]/.test(text) ? `'${text}` : text;
  return /[",\n\r]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
}

/** The records as a CSV file, one line each, for handing to whoever asked. */
export function recordsCsv(records: AccessRecord[]): string {
  const lines = [CSV_COLUMNS.join(",")];
  for (const r of records) {
    lines.push(CSV_COLUMNS.map((c) => csvCell((r as Record<string, unknown>)[c])).join(","));
  }
  return lines.join("\r\n") + "\r\n";
}

/** The file name a download of an account's records gets. */
export function recordsFilename(who: string, today: Date = new Date()): string {
  const safe = who.replace(/[^A-Za-z0-9._-]+/g, "_");
  return `rows-seen-${safe}-${today.toISOString().slice(0, 10)}.csv`;
}

/** The lost reads over all incomplete hours. */
export function lostReads(gaps: AccessGap[]): number {
  return gaps.reduce((n, g) => n + g.lost, 0);
}
