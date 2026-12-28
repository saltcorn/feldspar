import { describe, expect, it } from "vitest";

import { switchDetail, switchSummary, undoBody, type AppSwitchEntry } from "./appSwitches";

const t = (text: string, values?: Record<string, unknown>) =>
  text.replace(/\{(\w+)\}/g, (_, key: string) => String(values?.[key] ?? ""));

const entry = (overrides: Partial<AppSwitchEntry>): AppSwitchEntry => ({
  app: "0b7e…",
  subdomain: "shop",
  name: "Shop",
  switch: "disabled",
  route: null,
  reason: null,
  at: "2026-12-28T10:00:00Z",
  by: null,
  ...overrides,
});

describe("app switch notices", () => {
  it("names what is off and on which application", () => {
    expect(switchSummary(entry({}), t)).toContain("Shop is disabled");
    expect(switchSummary(entry({ switch: "read_only", name: null }), t)).toContain(
      "shop is read-only",
    );
    expect(switchSummary(entry({ switch: "route", route: "/export" }), t)).toBe(
      "/export on Shop is disabled.",
    );
  });

  it("shows the reason and who, when given", () => {
    const detail = switchDetail(entry({ reason: "incident 42", by: "ops@example.com" }), t);
    expect(detail).toContain("Reason: incident 42");
    expect(detail).toContain("by ops@example.com");
    expect(switchDetail(entry({}), t)).not.toContain("Reason");
  });

  it("undoes exactly the switch it lists", () => {
    expect(undoBody(entry({ switch: "route", route: "/export" }))).toEqual({
      app: "0b7e…",
      switch: "route",
      route: "/export",
      on: false,
      reason: null,
    });
  });
});
