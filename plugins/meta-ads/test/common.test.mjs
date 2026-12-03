// Meta's values as rows (MA1.6): v1's `tests/common.test.js` of @saltcorn/meta-marketing-api,
// moved to node --test. The cases of the parts carried over are unchanged, with the kind of object
// named as graph.js names it (`campaign`, `insights`) rather than as v1's table provider did
// ("Campaigns", "Insights"). The table provider's cases (column types guessed from a sample,
// insights row ids, filtering in memory, push-down) went with it.

import { describe, it } from "node:test";
import { createRequire } from "node:module";
import { expect } from "./expect.mjs";

const require = createRequire(import.meta.url);
const { flattenRow, fieldType, coerceValue, buildQuery, fieldsFor } = require("../common.js");

describe("flattening Graph API rows", () => {
  it("flattens nested objects into underscored names", () => {
    const flat = flattenRow({
      id: "1",
      name: "An ad",
      creative: { id: "2", thumbnail_url: "http://x/y.png" },
    });
    expect(flat).toEqual({
      id: "1",
      name: "An ad",
      creative_id: "2",
      creative_thumbnail_url: "http://x/y.png",
    });
  });
  it("keeps arrays whole", () => {
    const flat = flattenRow({
      id: "1",
      actions: [{ action_type: "link_click", value: "5" }],
    });
    expect(flat.actions).toEqual([{ action_type: "link_click", value: "5" }]);
  });
});
describe("coercion to column types", () => {
  it("converts the strings Meta returns", () => {
    expect(coerceValue("1000", "Integer")).toBe(1000);
    expect(coerceValue("12.34", "Float")).toBe(12.34);
    expect(coerceValue("true", "Bool")).toBe(true);
    expect(coerceValue("2026-01-01", "Date")).toEqual(new Date("2026-01-01"));
  });
  it("returns null rather than NaN for missing numbers", () => {
    expect(coerceValue(undefined, "Integer")).toBe(null);
    expect(coerceValue("", "Float")).toBe(null);
  });
});

describe("building the API query", () => {
  it("uses the default fields of the object type", () => {
    const q = buildQuery("campaign", {});
    expect(q.fields).toContain("objective");
  });
  it("sends statuses as a JSON array", () => {
    const q = buildQuery("ad", { effective_status: "ACTIVE, PAUSED" });
    expect(q.effective_status).toBe('["ACTIVE","PAUSED"]');
  });
  it("prefers an explicit date range over the preset", () => {
    const q = buildQuery("insights", {
      date_preset: "last_7d",
      since: "2026-01-01",
      until: "2026-01-31",
    });
    expect(q.time_range).toEqual({
      since: "2026-01-01",
      until: "2026-01-31",
    });
    expect(q.date_preset).toBeUndefined();
  });
  it("takes the level into account when choosing fields", () => {
    expect(buildQuery("insights", { level: "adset" }).fields).toContain(
      "adset_name"
    );
  });
  it("splits comma separated settings", () => {
    const q = buildQuery("insights", { breakdowns: "age, gender" });
    expect(q.breakdowns).toEqual(["age", "gender"]);
  });
  it("accepts explicit fields", () => {
    expect(fieldsFor("campaign", { fields: "id,name" })).toEqual([
      "id",
      "name",
    ]);
  });
});

describe("the type a field is kept as", () => {
  it("treats budgets and spend as whole numbers of cents", () => {
    expect(fieldType("daily_budget")).toBe("Integer");
    expect(fieldType("budget_remaining")).toBe("Integer");
    expect(fieldType("amount_spent")).toBe("Integer");
  });
  it("treats insights metrics as numbers", () => {
    expect(fieldType("spend")).toBe("Float");
    expect(fieldType("ctr")).toBe("Float");
    expect(fieldType("impressions")).toBe("Integer");
  });
  it("knows nothing of other fields", () => {
    expect(fieldType("name")).toBe(null);
  });
});
