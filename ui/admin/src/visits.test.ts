import { describe, expect, it } from "vitest";

import { dashboardHref } from "./visits";

describe("the links to the visits dashboards", () => {
  it("open the dashboard filtered to the application", () => {
    const filter = [{ id: "link:site", dataset: "d", column: "site", values: ["Blog & shop?"] }];
    const href = dashboardHref({ workspace: "w1", filter });
    expect(href.startsWith("/analytics/#/w/w1?filter=")).toBe(true);
    const query = href.split("?")[1];
    expect(JSON.parse(new URLSearchParams(query).get("filter") ?? "")).toEqual(filter);
    expect(dashboardHref({ workspace: "w1", filter: [] })).toBe("/analytics/#/w/w1");
  });
});
