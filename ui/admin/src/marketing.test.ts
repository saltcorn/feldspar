import { describe, expect, it } from "vitest";

import {
  NEW_LINK,
  type MarketingBrief,
  type MarketingLink,
  briefActions,
  briefBadge,
  diffLine,
  linkBadge,
  linkBody,
  linkComplete,
  linkForm,
  localTimeInput,
  timeFromInput,
  toggled,
} from "./marketing";

const t = (text: string) => text;
const brief = (more: Partial<MarketingBrief>) =>
  ({ status: "ready", has_draft: true, ended: false, ...more }) as MarketingBrief;

describe("a marketing link's form", () => {
  it("needs a name, a permission, and applications for briefs", () => {
    const form = { ...NEW_LINK, name: "Head office", permissions: ["results"] };
    expect(linkComplete(NEW_LINK, true)).toBe(false);
    expect(linkComplete(form, true)).toBe(true);
    expect(linkComplete({ ...form, permissions: ["briefs"] }, true)).toBe(false);
    expect(linkComplete({ ...form, permissions: ["briefs"], applications: ["a"] }, true)).toBe(true);
    expect(linkComplete({ ...form, min_group: "1" }, true)).toBe(false);
    expect(linkComplete({ ...form, days: "" }, true)).toBe(false);
    expect(linkComplete({ ...form, days: "" }, false)).toBe(true);
  });

  it("publishes nothing by itself unless a directory is given", () => {
    expect(NEW_LINK.auto_build).toBe(false);
    expect(linkBody({ ...NEW_LINK, publish_dir: "  " }).publish_dir).toBeNull();
    const link = { publish_dir: null, min_group: 12, permissions: [], applications: [] };
    expect(linkForm(link as unknown as MarketingLink).min_group).toBe("12");
  });

  it("reports only the URL parameters it names", () => {
    expect(linkBody(NEW_LINK).report_params).toEqual([]);
    expect(linkBody({ ...NEW_LINK, report_params: "assetgroup, campaign\n\n" }).report_params).toEqual([
      "assetgroup",
      "campaign",
    ]);
    const link = { report_params: ["assetgroup", "x"], min_group: 10, permissions: [], applications: [] };
    expect(linkForm(link as unknown as MarketingLink).report_params).toBe("assetgroup\nx");
    // A link from before the setting.
    const older = { min_group: 10, permissions: [], applications: [] };
    expect(linkForm(older as unknown as MarketingLink).report_params).toBe("");
  });

  it("ticks and unticks", () => {
    expect(toggled(["a"], "b", true)).toEqual(["a", "b"]);
    expect(toggled(["a", "b"], "a", false)).toEqual(["b"]);
  });
});

describe("a brief", () => {
  it("is published only when there is a draft to look at", () => {
    expect(briefActions(brief({}))).toContain("publish");
    expect(briefActions(brief({ has_draft: false }))).not.toContain("publish");
    expect(briefActions(brief({ status: "received" }))).toEqual(["build", "refuse", "retire"]);
    expect(briefActions(brief({ status: "published" }))).not.toContain("refuse");
    expect(briefActions(brief({ status: "retired" }))).toEqual([]);
  });

  it("can be published now or later, and a schedule taken back", () => {
    const scheduled = briefActions(brief({ status: "scheduled" }));
    expect(scheduled).toContain("publish");
    expect(scheduled).toContain("unschedule");
    expect(briefActions(brief({}))).not.toContain("unschedule");
    expect(briefBadge(t, brief({ status: "scheduled" })).label).toBe("Scheduled");
    const at = "2027-03-01T08:30:00.000Z";
    expect(timeFromInput(localTimeInput(at))).toBe(at);
    expect(localTimeInput(null)).toBe("");
    expect(timeFromInput("  ")).toBeNull();
    expect(timeFromInput("not a time")).toBeNull();
  });

  it("says where it is", () => {
    expect(briefBadge(t, brief({})).label).toBe("Ready to review");
    expect(briefBadge(t, brief({ status: "published", ended: true })).label).toBe("Ended");
    expect(linkBadge(t, { state: "revoked" } as MarketingLink).label).toBe("Revoked");
  });
});

it("tells a difference's lines apart", () => {
  expect(["@@ -1 +1 @@", "+a", "-b", " c"].map(diffLine)).toEqual(["place", "added", "removed", "same"]);
});
