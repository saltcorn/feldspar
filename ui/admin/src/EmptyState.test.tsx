// An empty list's explanation: its title, what the thing is, and its first
// steps, the first of them the primary button.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { EmptyRow, EmptyState } from "./EmptyState";

describe("EmptyState", () => {
  it("says what the thing is and offers the first steps, the first one primary", () => {
    const html = renderToStaticMarkup(
      <EmptyState
        title="No tables yet"
        actions={[
          { label: "New table", onClick: () => {} },
          { label: "Import a CSV file", onClick: () => {} },
        ]}
      >
        Tables hold your data.
      </EmptyState>,
    );
    expect(html).toContain('<p class="empty-title">No tables yet</p>');
    expect(html).toContain("Tables hold your data.");
    expect(html).toMatch(/btn-primary[^>]*>New table</);
    expect(html).toMatch(/btn-outline-secondary[^>]*>Import a CSV file</);
  });

  it("leaves out what it was not given", () => {
    const html = renderToStaticMarkup(<EmptyState title="Nothing" />);
    expect(html).not.toContain("empty-subtitle");
    expect(html).not.toContain("empty-action");
    expect(html).not.toContain("empty-icon");
  });

  it("fills a table's whole width as its one row", () => {
    const html = renderToStaticMarkup(
      <table>
        <tbody>
          <EmptyRow columns={4} title="No tables yet" />
        </tbody>
      </table>,
    );
    expect(html).toContain('<td colSpan="4" class="p-0"><div class="empty">');
  });
});
