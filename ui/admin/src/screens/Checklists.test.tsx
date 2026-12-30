import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ListChecklistsResponse } from "../client";
import type { ChecklistDetail } from "../checklists";
import { PendingQueue } from "./ChecklistDetail";
import { ChecklistTable, Checklists } from "./Checklists";

const nothing = () => {};

function item(id: string, application: string | null): ListChecklistsResponse[number] {
  return {
    id,
    name: `list ${id}`,
    description: "",
    application,
    run_as: null,
    enabled: true,
    mutates: false,
    attributes: {},
    steps: 2,
    pending: 0,
    last_run: { id: `run-${id}`, status: "passed", finished_at: "2026-12-01T00:00:00Z" },
  };
}

function table(
  items: ListChecklistsResponse | null,
  appNames: Record<string, string> | null,
): string {
  return renderToStaticMarkup(
    <ChecklistTable
      items={items}
      appNames={appNames}
      busy={false}
      onRun={nothing}
      onCreate={nothing}
    />,
  );
}

describe("ChecklistTable", () => {
  it("names each checklist's application in the list of them all", () => {
    const html = table([item("c1", "a1"), item("c2", null), item("c3", "gone")], { a1: "Shop" });
    expect(html).toContain("<th>Application</th>");
    expect(html).toContain('<a href="#/applications/a1/checklists">Shop</a>');
    // One whose application's name is not known is still told apart.
    expect(html).toContain('<a href="#/applications/gone/checklists">gone</a>');
  });

  it("opens an application's checklist and its runs under the application", () => {
    const html = table([item("c1", "a1"), item("c2", null)], { a1: "Shop" });
    expect(html).toContain('href="#/applications/a1/checklists/c1"');
    expect(html).toContain('href="#/applications/a1/checklists/runs/run-c1"');
    expect(html).toContain('href="#/checklists/c2"');
    expect(html).toContain('href="#/checklist-runs/run-c2"');
  });

  it("has no Application column in one application's list", () => {
    expect(table([item("c1", "a1")], null)).not.toContain("Application");
  });

  it("offers New checklist once, in the empty list", () => {
    expect(table([], {}).match(/New checklist/g)).toHaveLength(1);
    expect(table([], {})).toContain('colSpan="8"');
    expect(table([], null)).toContain('colSpan="7"');
  });
});

describe("Checklists", () => {
  it("has no buttons above the list until there is something in it", () => {
    const html = renderToStaticMarkup(<Checklists appId={null} />);
    expect(html).not.toContain("Run all");
    expect(html).not.toContain("New checklist");
  });
});

describe("PendingQueue", () => {
  it("offers Approve all and Reject all in its title", () => {
    const html = renderToStaticMarkup(
      <PendingQueue
        detail={{ proposals: [], runs: [] } as unknown as ChecklistDetail}
        steps={[]}
        unaccepted={[]}
        users={[]}
        busy={false}
        onAcceptProposal={nothing}
        onRejectProposal={nothing}
        onAcceptStep={nothing}
        onRejectStep={nothing}
        onApproveAll={nothing}
        onRejectAll={nothing}
      />,
    );
    expect(html).toMatch(/card-header.*Waiting for review.*card-actions.*Approve all.*Reject all.*card-body/s);
  });
});
