// @vitest-environment node
// The Builds card, rendered from a construction: the targets to choose, when they
// are built, and the builds with their links to Files.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { BuildsCard } from "./Builds";
import { buildLinks, buildOpen, filesHref, type Construction } from "./construction";

function construction(extra: Partial<Construction> = {}): Construction {
  return {
    id: 1,
    application: "a1",
    status: "done",
    specification: "A shop.",
    planning: false,
    plan_only: false,
    designing: false,
    asking: false,
    questions: [],
    mockups: [],
    feedback: [],
    errors: [],
    phases: [{ id: 7, title: "Catalog", description: "", requirements: [], status: "done", tasks: [] }],
    build_when: "at_end",
    targets_to_build: ["android"],
    targets: [
      { name: "android", label: "Android APK", ready: true, missing: [], build_host: null },
      { name: "ios", label: "iOS app", ready: false, missing: ["`xcodebuild` is not on the PATH."], build_host: null },
    ],
    builds: [],
    ...extra,
  };
}

const render = (c: Construction) =>
  renderToStaticMarkup(<BuildsCard construction={c} busy={false} onSave={() => {}} />);

describe("BuildsCard", () => {
  it("is not shown for a framework without targets", () => {
    expect(render(construction({ targets: [] }))).toBe("");
    expect(render(construction({ targets: undefined }))).toBe("");
  });

  it("offers each target and when to build, and says what a target lacks", () => {
    const html = render(construction());
    expect(html).toContain("Android APK");
    expect(html).toContain("iOS app");
    expect(html).toContain("Not set up yet, so it is skipped: `xcodebuild` is not on the PATH.");
    expect(html).toMatch(/<option value="at_end" selected="">When everything is done<\/option>/);
    expect(html).toContain("After each phase");
    // Android is chosen, iOS is not.
    expect(html).toMatch(/id="construction-build-android"[^>]*checked=""/);
    expect(html).not.toMatch(/id="construction-build-ios"[^>]*checked=""/);
  });

  it("lists each target's latest build with links to Files", () => {
    const html = render(
      construction({
        builds: [
          {
            target: "android",
            label: "Android APK",
            status: "succeeded",
            store: "apps",
            artifact: "shop/android-output/app-release.aab",
            log_path: "shop/build-logs/android-1.log",
            started_at: "2026-12-15T10:00:00Z",
            finished_at: "2026-12-15T10:04:00Z",
          },
          { target: "ios", label: "iOS app", status: "failed", store: "apps", log_path: "shop/build-logs/ios-1.log", error: "pod install failed", started_at: "2026-12-15T10:00:00Z" },
        ],
      }),
    );
    expect(html).toContain("Built");
    expect(html).toContain('href="#/files/apps/shop/android-output"');
    expect(html).toContain('href="#/files/apps/shop/build-logs"');
    expect(html).toContain("pod install failed");
  });
});

describe("build links", () => {
  it("open the folders of the file and the log; a build with no store has none", () => {
    expect(filesHref("my apps", "a b/c")).toBe("#/files/my%20apps/a%20b/c");
    expect(buildLinks({ target: "android", label: "", status: "failed", store: "apps", log_path: "x/logs/1.log", started_at: "" })).toEqual({
      artifact: null,
      log: "#/files/apps/x/logs",
    });
    expect(buildLinks({ target: "ios", label: "", status: "failed", started_at: "" })).toEqual({ artifact: null, log: null });
    expect(buildOpen({ status: "queued" })).toBe(true);
    expect(buildOpen({ status: "failed" })).toBe(false);
  });
});
