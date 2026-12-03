// The Tables page's tabs: both are links, and only the screen showing is marked.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { TablesTabs } from "./TablesTabs";

describe("TablesTabs", () => {
  it("links both screens and marks the one showing", () => {
    const html = renderToStaticMarkup(<TablesTabs active="connections" />);
    expect(html).toContain('href="#/tables"');
    expect(html).toContain('href="#/db-connections"');
    expect(html).toMatch(/href="#\/db-connections" class="nav-link active" aria-current="page">Connections</);
    expect(html).toMatch(/href="#\/tables" class="nav-link">All</);
  });
});
