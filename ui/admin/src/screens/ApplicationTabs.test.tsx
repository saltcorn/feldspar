// An application's settings tabs are an underlined nav (Tabler's
// `.nav-underline`), the same strip the global Settings screen uses, rather
// than pills, which barely stand out from the page under Tabler.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ApplicationTabs } from "./ApplicationViews";

describe("ApplicationTabs", () => {
  it("renders as an underlined nav with the current tab active", () => {
    const html = renderToStaticMarkup(
      <ApplicationTabs
        app={{
          id: "a1",
          settings_tabs: [
            { id: "site", label: "Site", groups: ["identity"] },
            { id: "views", label: "Views", groups: ["views"] },
          ],
        }}
        active="views"
      />,
    );
    expect(html).toMatch(/^<ul class="nav nav-underline mb-3">/);
    expect(html).not.toContain("nav-pills");
    expect(html).toMatch(/class="nav-link active" aria-current="page" href="#\/applications\/a1\/views"/);
  });

  it("puts a search box at the end of the row, with no tab active while searching", () => {
    const tabs = [
      { id: "site", label: "Site", groups: ["identity"] },
      { id: "views", label: "Views", groups: ["views"] },
    ];
    const html = renderToStaticMarkup(
      <ApplicationTabs app={{ id: "a1", settings_tabs: tabs }} active="" search={<input type="search" />} />,
    );
    expect(html).toMatch(/^<div class="d-flex flex-wrap-reverse align-items-center gap-2 mb-3"><ul class="nav nav-underline flex-grow-1">/);
    expect(html).toMatch(/<\/ul><input type="search"\/><\/div>$/);
    expect(html).not.toContain("active");
    // A single tab has no strip, and keeps its search box.
    const alone = renderToStaticMarkup(
      <ApplicationTabs app={{ id: "a1", settings_tabs: tabs.slice(0, 1) }} active="site" search={<input />} />,
    );
    expect(alone).toBe('<div class="d-flex justify-content-end mb-3"><input/></div>');
  });
});
