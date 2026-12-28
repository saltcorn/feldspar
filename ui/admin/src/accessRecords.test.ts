import { describe, expect, it } from "vitest";

import {
  lostReads,
  newRowsSeenFilter,
  readerLabel,
  recordsCsv,
  recordsFilename,
  rowsSeenQuery,
  wayLabel,
  type AccessRecord,
} from "./accessRecords";

const record = (over: Partial<AccessRecord> = {}): AccessRecord => ({
  user_id: "00000000-0000-4000-8000-0000000000a1",
  user_email: "ann@example.com",
  table: "notes",
  row: "3",
  way: "list",
  hour: "2026-12-28T10:00:00Z",
  first_at: "2026-12-28T10:04:00Z",
  last_at: "2026-12-28T10:40:00Z",
  reads: 2,
  route: "/api/notes",
  application_id: null,
  ...over,
});

describe("the words", () => {
  it("names each way and passes through one it does not know", () => {
    expect(wayLabel("sync")).toBe("Synced to a device");
    expect(wayLabel("something_new")).toBe("something_new");
  });

  it("names the reader by address, and by id once the account is gone", () => {
    expect(readerLabel(record())).toBe("ann@example.com");
    expect(readerLabel(record({ user_email: null }))).toBe(record().user_id);
  });
});

describe("rowsSeenQuery", () => {
  it("sends only the boxes that were filled in", () => {
    expect(rowsSeenQuery(newRowsSeenFilter())).toEqual({});
    expect(rowsSeenQuery({ table: " notes ", since: "2026-01-01", until: "" }, 500)).toEqual({
      table: "notes",
      since: "2026-01-01",
      limit: 500,
    });
  });
});

describe("recordsCsv", () => {
  it("is one line a record under a header, with missing values empty", () => {
    const csv = recordsCsv([record()]);
    const [header, line] = csv.trimEnd().split("\r\n");
    expect(header.split(",")).toContain("user_email");
    expect(line).toContain("ann@example.com,notes,3,list,2");
    expect(line.endsWith(",,")).toBe(true);
  });

  it("quotes commas and quotes, and defuses a cell a spreadsheet would run", () => {
    const csv = recordsCsv([record({ route: '/a,"b"', user_email: "=HYPERLINK(1)" })]);
    expect(csv).toContain('"/a,""b"""');
    expect(csv).toContain("'=HYPERLINK(1)");
  });
});

describe("the rest", () => {
  it("names the download after the account and the day", () => {
    expect(recordsFilename("ann@example.com", new Date("2026-12-28T12:00:00Z"))).toBe(
      "rows-seen-ann_example.com-2026-12-28.csv",
    );
  });

  it("adds up what the incomplete hours lost", () => {
    expect(lostReads([])).toBe(0);
    expect(lostReads([{ hour: "a", lost: 3 }, { hour: "b", lost: 4 }])).toBe(7);
  });
});
