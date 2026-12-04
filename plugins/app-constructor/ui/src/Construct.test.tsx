// @vitest-environment node
// Static renders, as the admin's tests were: no DOM, so react-bootstrap's
// modals render nothing. The screen in a DOM is Screen.test.tsx's.
// The Plan & build screen's activity and phases, rendered from a construction
// (TODO-app-constructor AC4.4; ported with the screen to the module in
// AC13.5). Ids are numbers, as the module's routes answer them.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { LinksProvider } from "./bits";
import type { Construction } from "./construction";
import type { ActivityFold } from "./Construct";
import {
  Construct,
  FeedbackCard,
  PhaseDetail,
  PhasesCard,
  ActivityCard,
  MockupsCard,
  QuestionsCard,
  SpecificationCard,
  StepTabs,
  AgentSettingsCard,
  AgentProblemAlert,
} from "./Construct";

/** Links within the screen as the admin's host makes them. */
const links = {
  href: (path: string) =>
    `#/applications/a1/m/app-constructor/construct${path}`,
};

/** A static render, with the screen's links. */
const render = (element: ReactElement) =>
  renderToStaticMarkup(<LinksProvider value={links}>{element}</LinksProvider>);

function construction(status: string, taskStatus: string): Construction {
  return {
    id: 1,
    application: "a1",
    status,
    specification: "A shop.",
    started_by: null,
    plan_run: null,
    planning: false,
    error:
      status === "failed" ? "task `Books list` failed: the build is red" : null,
    until_phase: null,
    plan_only: false,
    designing: false,
    asking: false,
    questions: [],
    mockups: [],
    feedback: [],
    errors: [],
    updated_at: null,
    phases: [
      {
        id: 1,
        title: "Data model",
        description: "",
        requirements: [{ text: "books and authors", priority: "must" }],
        status: taskStatus === "failed" ? "failed" : "running",
        tasks: [
          {
            id: 1,
            kind: "feature",
            title: "Books list",
            brief: "",
            depends_on: [],
            status: taskStatus,
            runs: ["r1", "r2"],
            summary: "the build is red",
            created: [],
          },
        ],
      },
      {
        id: 2,
        title: "Checkout",
        description: "",
        requirements: [],
        status: "unplanned",
        tasks: [],
      },
    ],
  };
}

const noop = () => {};

describe("Construct", () => {
  it("renders before anything has loaded", () => {
    const html = render(
      <Construct
        host={{
          app: {
            id: "a1",
            name: "Shop",
            subdomain: "shop",
            description: "",
            framework: { name: "react" },
          },
          fetch: () => new Promise<Response>(() => {}),
          json: () => new Promise<unknown>(() => {}),
        }}
      />
    );
    expect(html).toContain("Plan &amp; build");
  });
});

describe("the activity", () => {
  const all = { now: true, errors: true, phases: true };
  const activity = (c: Construction, opened: Partial<ActivityFold> = all) =>
    render(
      <ActivityCard
        construction={c}
        busy={false}
        onRetry={noop}
        onSkip={noop}
        opened={opened}
      />
    );

  it("opens only Now at first, each card saying in its header what it holds", () => {
    const html = activity(construction("failed", "failed"), {});
    expect(html).toContain(">Now<");
    expect(html).toContain("Nothing is running");
    // The current error is in Now, which is open, though Errors is closed.
    expect(html).toContain('class="fade alert alert-danger show"');
    expect(html).toContain("failed: the build is red");
    expect(html).toContain(">Errors<");
    expect(html).toContain("0 of 2 phases done");
    expect(html.match(/aria-expanded="true"/g)).toHaveLength(1);
    expect(html.indexOf('aria-expanded="true"')).toBeLessThan(
      html.indexOf(">Errors<")
    );
    // Closed: none of their contents.
    expect(html).not.toContain("Retry");
    expect(html).not.toContain("activity-error-current");
  });

  it("shows its cards with nothing in them yet, too", () => {
    const html = activity({ ...construction("draft", "todo"), phases: [] });
    expect(html).toContain("No errors so far.");
    expect(html).toContain("No phases yet.");
    expect(html).toContain("0 of 0 phases done");
  });

  it("shows a failed task with Retry and Skip, its runs, and the error", () => {
    const html = activity(construction("failed", "failed"));
    expect(html).toContain("Retry");
    expect(html).toContain("Skip");
    expect(html).toContain('href="#/runs/r1"');
    expect(html).toContain('href="#/runs/r2"');
    expect(html).toContain("Its tasks are planned when the phase is reached.");
  });

  it("offers neither while the construction runs", () => {
    const html = activity(construction("running", "running"));
    expect(html).not.toContain("Retry");
    expect(html).not.toContain(">Skip<");
    expect(html).toContain("Working");
    expect(html).not.toContain("alert-danger");
  });

  const logged = (n: number) =>
    Array.from({ length: n }, (_, i) => ({
      id: n - i,
      construction: 1,
      at: "2026-11-20T10:00:00Z",
      source: i === 0 ? "task" : "mockups",
      phase: i === 0 ? 1 : null,
      task: i === 0 ? 1 : null,
      run: i === 0 ? "r2" : null,
      message:
        i === 0
          ? "task `Books list` failed: the build is red"
          : `mockups failed ${i}`,
      current: i === 0,
    }));

  it("lists the errors newest first, the current one marked, with their runs", () => {
    const html = activity({
      ...construction("failed", "failed"),
      errors: logged(2),
    });
    expect(html).toContain("Task “Books list”");
    expect(html).toContain("Proposing mockups");
    expect(html).toContain("Current");
    expect(html).toContain("Open the run");
    // Shown in Now, as nothing runs, and in the list (the code span is
    // rendered as such).
    expect(
      html.split("</code><span> failed: the build is red").length - 1
    ).toBe(2);
    expect(html.indexOf("Task “Books list”")).toBeLessThan(
      html.indexOf("Proposing mockups")
    );
  });

  it("shows five errors, and the rest on request", () => {
    const html = activity({
      ...construction("failed", "failed"),
      errors: logged(7),
    });
    expect(html).toContain("Show all 7");
    expect(html).not.toContain("mockups failed 6");
  });

  it("says what the construction agent is doing, before the build has started", () => {
    const html = activity({
      ...construction("draft", "todo"),
      asking: true,
      phases: [],
    });
    expect(html).toContain("Asking questions about the specification.");
  });
});

describe("the phases", () => {
  it("lists each phase with its Run, and locks them while running", () => {
    const stopped = render(
      <PhasesCard
        construction={construction("stopped", "todo")}
        busy={false}
        onSave={noop}
        onRun={noop}
        onReplan={noop}
      />
    );
    expect(stopped).toContain('value="Data model"');
    expect(stopped).toContain('value="Checkout"');
    expect(stopped).toMatch(/<\/svg>Run<\/button>/);
    expect(stopped).toContain("Add phase");

    const running = render(
      <PhasesCard
        construction={construction("running", "running")}
        busy={false}
        onSave={noop}
        onRun={noop}
        onReplan={noop}
      />
    );
    // Each saved phase opens its own page.
    expect(stopped).toContain(
      'href="#/applications/a1/m/app-constructor/construct/phases/1"'
    );
    expect(stopped).toContain("Details");
    expect(running).not.toContain("Add phase");
    expect(running).toMatch(/<input[^>]*disabled[^>]*value="Data model"/);
  });

  it("offers to plan the phases again, but not while the construction runs", () => {
    const replan = (c: Construction) =>
      render(
        <PhasesCard
          construction={c}
          busy={false}
          onSave={noop}
          onRun={noop}
          onReplan={noop}
        />
      ).match(
        /<button[^>]*>(?:(?!<\/button>).)*Plan phases again<\/button>/
      )?.[0];
    expect(replan(construction("stopped", "todo"))).not.toContain("disabled");
    expect(replan(construction("running", "running"))).toContain("disabled");
    // Nothing to plan again before the first plan.
    expect(
      replan({ ...construction("draft", "todo"), phases: [] })
    ).toBeUndefined();
  });

  it("marks the phase the run is on, with what it is doing", () => {
    const working = render(
      <PhasesCard
        construction={construction("running", "running")}
        busy={false}
        onSave={noop}
        onRun={noop}
        onReplan={noop}
      />
    );
    expect(working.match(/phase-working/g)).toHaveLength(1);
    expect(working).toContain("Working on “Books list”");

    // The phase reached with no tasks yet is having them planned.
    const reached = construction("running", "done");
    reached.phases[0].status = "done";
    const planning = render(
      <PhasesCard
        construction={reached}
        busy={false}
        onSave={noop}
        onRun={noop}
        onReplan={noop}
      />
    );
    expect(planning).toMatch(
      /phase phase-running phase-working[\s\S]*value="Checkout"/
    );
    expect(planning).toContain("Planning its tasks…");

    const stopped = render(
      <PhasesCard
        construction={construction("stopped", "todo")}
        busy={false}
        onSave={noop}
        onRun={noop}
        onReplan={noop}
      />
    );
    expect(stopped).not.toContain("phase-working");
  });
});

describe("the specification", () => {
  it("says why the last plan failed, with a link to its run", () => {
    const failed = {
      ...construction("draft", "todo"),
      phases: [],
      plan_run: "r9",
      error: "planning the phases failed: invalid x-api-key",
    };
    const html = render(
      <SpecificationCard
        construction={failed}
        busy={false}
        onPlan={noop}
        onResearch={noop}
        onSave={noop}
      />
    );
    expect(html).toContain("planning the phases failed: invalid x-api-key");
    expect(html).toContain('href="#/runs/r9"');
    expect(html).toContain("See the planning run");
  });
});

describe("the tabs", () => {
  it("numbers the steps, marks the current one and locks the ones not reached", () => {
    const draft = { ...construction("draft", "todo"), phases: [] };
    const html = render(
      <StepTabs construction={draft} tab="specification" onPick={noop} />
    );
    expect(html).toMatch(/bg-primary[^"]*">1<\/span>Specification/);
    expect(html).toMatch(/bg-secondary-lt">2<\/span>Research/);
    // The research opens once there is a specification to research.
    expect(html).not.toMatch(/disabled[^>]*>(?:(?!<\/a>).)*2<\/span>Research/);
    const empty = render(
      <StepTabs
        construction={{ ...draft, specification: "" }}
        tab="specification"
        onPick={noop}
      />
    );
    expect(empty).toMatch(/disabled[^>]*>.*2<\/span>Research/);
    expect(html).toMatch(/bg-secondary-lt">3<\/span>Phases/);
    expect(html).toMatch(/disabled[^>]*>.*3<\/span>Phases/);
    expect(html).toMatch(/disabled[^>]*>.*5<\/span>Activity/);
    expect(html).not.toMatch(/disabled[^>]*>.*1<\/span>Specification/);
  });
});

describe("a phase's own page", () => {
  it("shows each task in full, with the requirements folded under them", () => {
    const c = construction("stopped", "done");
    const [first] = c.phases;
    const phase = {
      ...first,
      description: "The tables.",
      tasks: [
        {
          ...first.tasks[0],
          id: 10,
          title: "Tables `books`",
          brief: "Create `books` and `authors`.",
          summary: "Done.",
          created: [
            { kind: "table", name: "books" },
            { kind: "query", name: "listBooks" },
          ],
        },
        {
          ...first.tasks[0],
          status: "todo",
          runs: [],
          brief: "List the `books` newest first. Then the authors.",
          summary: null,
          depends_on: [10],
        },
      ],
    };
    const html = render(
      <PhaseDetail
        construction={c}
        phase={phase}
        busy={false}
        onRetry={noop}
        onSkip={noop}
        onPlan={noop}
      />
    );
    expect(html).toContain("run shows what it was told and what it answered.");
    // The requirements are there to check against, folded under the tasks.
    expect(html.indexOf("Books list")).toBeLessThan(
      html.indexOf("What the phase was asked for")
    );
    expect(html).toMatch(/<details class="card run-context">/);
    expect(html).toContain("books and authors");
    expect(html).toMatch(/Tables <\/span><code>books<\/code>/);
    // Each task scans as one line of what came of it — the summary's first
    // sentence, else the brief's — with what it made and what it waits for.
    expect(html).toMatch(/pd-task-gist"><span>Done\.<\/span>/);
    expect(html).toMatch(
      /pd-task-gist"><span>List the <\/span><code>books<\/code><span> newest first\.<\/span><\/div>/
    );
    // What it created: the new table as a link to it, the new query by name.
    expect(html).toMatch(
      /<a class="pd-created" href="#\/tables\/books" title="New table books"><svg[^]*?<\/svg>books<\/a>/
    );
    expect(html).toMatch(
      /<span class="pd-created" title="New query listBooks"><svg[^]*?<\/svg>listBooks<\/span>/
    );
    expect(html).toContain("after Tables books");
    // Its brief and summary are on its run's page; only the task not run yet
    // offers its brief here.
    expect(html.match(/>Brief<\/button>/g)).toHaveLength(1);
    // A finished task is edged green, one not run yet grey.
    expect(html).toContain('class="pd-task build-task-done"');
    expect(html).toContain("1 of 2 tasks");
  });

  it("says when a phase's tasks are not planned yet", () => {
    const c = construction("planned", "todo");
    const html = render(
      <PhaseDetail
        construction={c}
        phase={c.phases[1]}
        busy={false}
        onRetry={noop}
        onSkip={noop}
        onPlan={noop}
      />
    );
    expect(html).toContain("Not planned yet");
    // Planned against what the phase before it makes, so not before that.
    expect(html).not.toContain("Plan tasks");
  });

  it("offers to plan the next phase's tasks, and to plan them again before they run", () => {
    const c = construction("planned", "todo");
    const next = { ...c, phases: [c.phases[1]] };
    const html = render(
      <PhaseDetail
        construction={next}
        phase={next.phases[0]}
        busy={false}
        onRetry={noop}
        onSkip={noop}
        onPlan={noop}
      />
    );
    expect(html).toContain("Plan tasks");
    expect(html).toContain("stops before they run");

    const planned = {
      ...c,
      phases: [
        {
          ...c.phases[0],
          status: "planned",
          tasks: [{ ...c.phases[0].tasks[0], runs: [] }],
        },
      ],
    };
    const again = render(
      <PhaseDetail
        construction={planned}
        phase={planned.phases[0]}
        busy={false}
        onRetry={noop}
        onSkip={noop}
        onPlan={noop}
      />
    );
    expect(again).toContain("Plan again");
    // Not once a task has run: what ran stays recorded.
    const ran = render(
      <PhaseDetail
        construction={c}
        phase={c.phases[0]}
        busy={false}
        onRetry={noop}
        onSkip={noop}
        onPlan={noop}
      />
    );
    expect(ran).not.toContain("Plan again");
  });
});

describe("the mockups", () => {
  const screens = () => [
    { name: "Orders list", file: "orders-list.html" },
    { name: "Order form", file: "order-form.html" },
  ];
  // The screens' HTML is fetched after the first render, which is all a
  // static render shows.
  const loadScreens = async () => [{ html: "<p></p>" }, { html: "<p></p>" }];
  const withMockups = {
    ...construction("draft", "todo"),
    phases: [],
    mockups: [
      {
        id: 1,
        round: 1,
        title: "Table",
        rationale: "Rows.",
        screens: screens(),
        status: "chosen",
        feedback: "denser",
      },
      {
        id: 2,
        round: 2,
        title: "Cards",
        rationale: "A card per order.",
        screens: screens(),
        status: "proposed",
        feedback: null,
      },
      {
        id: 3,
        round: 2,
        title: "Split view",
        rationale: "",
        screens: screens(),
        status: "proposed",
        feedback: null,
      },
    ],
  };

  it("shows the last round's screens in frames that run nothing", () => {
    const html = render(
      <MockupsCard
        construction={withMockups}
        busy={false}
        onRevise={noop}
        onChoose={noop}
        onPlan={noop}
        onPropose={noop}
        loadScreens={loadScreens}
      />
    );
    expect(html).toContain("Cards");
    expect(html).toContain("Split view");
    // The two are alternatives, numbered as such, with a way to each.
    expect(html).toContain("2 alternatives");
    expect(html).toContain("Mockup 1 of 2");
    expect(html).toContain("Mockup 2 of 2");
    expect(html).toMatch(/class="mockup-number"[^>]*>2</);
    expect(html).toContain('id="mockup-3"');
    // The screens' HTML comes after, by mockup: until then, its place.
    expect(html).toContain("mockup-frame-loading");
    // Every screen of a mockup is in view as a miniature, the first picked.
    expect(html.match(/class="mockup-thumb( active)?"/g)?.length).toBe(4);
    expect(html).toMatch(/class="mockup-thumb active"[^>]*>.*?Orders list/);
    expect(html).toContain("Screen 1 of 2");
    expect(html).toContain("2 screens");
    expect(html).toContain('aria-label="Next screen"');
    // The first round is listed below, with the chosen one marked.
    expect(html).toContain("Earlier rounds (1)");
    expect(html).toContain("from an earlier round");
    expect(html).toMatch(/>Plan phases<\/button>/);
    // Both widths, once there is something to show at them.
    expect(html).toContain(">Phone</button>");
    // A new round comes from revising, not from proposing again.
    expect(html).not.toContain("Propose mockups</button>");
  });

  it("offers the same planning when no mockup is chosen, asked to confirm", () => {
    const none = {
      ...withMockups,
      mockups: withMockups.mockups.map((m) => ({ ...m, status: "proposed" })),
    };
    const html = render(
      <MockupsCard
        construction={none}
        busy={false}
        onRevise={noop}
        onChoose={noop}
        onPlan={noop}
        onPropose={noop}
        loadScreens={loadScreens}
      />
    );
    expect(html).toMatch(/>Plan phases<\/button>/);
    expect(html).toContain("Choose mockup 1");
    expect(html).toContain("Choose mockup 2");
  });

  it("offers planning again once the phases are planned", () => {
    const planned = {
      ...withMockups,
      status: "planned",
      phases: construction("planned", "todo").phases,
    };
    const html = render(
      <MockupsCard
        construction={planned}
        busy={false}
        onRevise={noop}
        onChoose={noop}
        onPlan={noop}
        onPropose={noop}
        loadScreens={loadScreens}
      />
    );
    expect(html).toMatch(/>Plan phases again<\/button>/);
    // Choosing another stays possible.
    const button = html.match(
      /<button[^>]*>(?:(?!<\/button>).)*Choose mockup 1<\/button>/
    )?.[0];
    expect(button).toBeDefined();
    expect(button).not.toContain("disabled");
  });

  it("offers only the research or planning on the specification", () => {
    const draft = { ...construction("draft", "todo"), phases: [] };
    const html = render(
      <SpecificationCard
        construction={draft}
        busy={false}
        onPlan={noop}
        onResearch={noop}
        onSave={noop}
      />
    );
    expect(html).toMatch(
      /btn-primary[^>]*>(?:(?!<\/button>).)*Continue to research/
    );
    expect(html).toContain("Plan phases");
    expect(html).not.toContain("Ask questions");
    expect(html).not.toContain("Propose mockups");
    expect(html).toContain("Research is optional");
    // Once there are phases, planning them again is the suggested step.
    const planned = { ...construction("planned", "todo") };
    const again = render(
      <SpecificationCard
        construction={planned}
        busy={false}
        onPlan={noop}
        onResearch={noop}
        onSave={noop}
      />
    );
    expect(again).toMatch(
      /btn-primary[^>]*>(?:(?!<\/button>).)*Plan phases again/
    );
  });

  it("offers a first round when there are none yet", () => {
    const none = { ...withMockups, mockups: [] };
    const html = render(
      <MockupsCard
        construction={none}
        busy={false}
        onRevise={noop}
        onChoose={noop}
        onPlan={noop}
        onPropose={noop}
        loadScreens={loadScreens}
      />
    );
    expect(html).toContain("Propose mockups");
    expect(html).not.toContain("alternatives");
    // The second part of the research, after the questions.
    expect(html).toMatch(/mockup-number-sm me-2">2<\/span>Mockups/);
    expect(html).toContain("Ask the questions first");
    // No widths to pick before there is anything to show.
    expect(html).not.toContain(">Phone</button>");
    // Proposing is the card's action, planning comes under it.
    expect(html.indexOf("Propose mockups</button>")).toBeGreaterThan(0);
    expect(html.indexOf("Propose mockups</button>")).toBeLessThan(
      html.indexOf("card-body")
    );
    expect(html).toMatch(
      /<\/div><div class="research-plan"><button[^>]*>.*Plan phases<\/button>/
    );
  });
});

describe("the questions", () => {
  const draft = { ...construction("draft", "todo"), phases: [] };

  it("offers to ask when none are asked yet", () => {
    const html = render(
      <QuestionsCard
        construction={draft}
        busy={false}
        onAsk={noop}
        onAnswer={noop}
      />
    );
    expect(html).toMatch(/btn-primary[^>]*>(?:(?!<\/button>).)*Ask questions/);
    expect(html).toContain("leaves open");
    expect(html).toMatch(/mockup-number-sm me-2">1<\/span>Questions/);
  });

  it("numbers the questions, shows the saved answers and how many are answered", () => {
    const asked = {
      ...draft,
      questions: [
        { id: 1, text: "Who takes the orders?", answer: "The sales team" },
        { id: 2, text: "Which currency?", answer: null },
      ],
    };
    const html = render(
      <QuestionsCard
        construction={asked}
        busy={false}
        onAsk={noop}
        onAnswer={noop}
      />
    );
    expect(html).toMatch(/class="mockup-number mockup-number-sm"[^>]*>2</);
    expect(html).toContain("Who takes the orders?");
    expect(html).toContain("The sales team</textarea>");
    expect(html).toContain('id="question-2"');
    expect(html).toContain("1 of 2 answered");
    expect(html).toContain("Ask again");
    // Nothing changed yet: nothing to save.
    const save = html.match(
      /<button[^>]*>(?:(?!<\/button>).)*Save answers<\/button>/
    )?.[0];
    expect(save).toContain("disabled");
  });

  it("says the agent is writing them, and locks them meanwhile", () => {
    const asking = {
      ...draft,
      asking: true,
      questions: [{ id: 1, text: "Who?", answer: null }],
    };
    const html = render(
      <QuestionsCard
        construction={asking}
        busy={false}
        onAsk={noop}
        onAnswer={noop}
      />
    );
    expect(html).toContain("writing its questions");
    expect(html).toMatch(/<textarea[^>]*disabled/);
    // The header says so too, for a closed card.
    expect(html).toContain("Working");
  });

  it("folds like the activity's cards: open at first, closed as the admin left it", () => {
    const asked = {
      ...draft,
      questions: [
        { id: 1, text: "Who takes the orders?", answer: "The sales team" },
        { id: 2, text: "Which currency?", answer: null },
      ],
    };
    const card = () =>
      render(
        <QuestionsCard
          construction={asked}
          busy={false}
          onAsk={noop}
          onAnswer={noop}
        />
      );
    expect(card()).toContain('aria-expanded="true"');

    vi.stubGlobal("window", {
      localStorage: { getItem: () => "false", setItem: () => undefined },
    });
    try {
      const closed = card();
      expect(closed).toContain('aria-expanded="false"');
      // The header still says how far it is and can ask again, outside the
      // toggle; the questions are not shown.
      expect(closed).toContain("1 of 2 answered");
      expect(closed).toMatch(/fold-card-actions[^>]*>.*Ask again/);
      expect(closed).not.toContain("Who takes the orders?");

      const closedMockups = render(
        <MockupsCard
          construction={{
            ...draft,
            mockups: [
              {
                id: 1,
                round: 1,
                title: "Table",
                rationale: "Rows.",
                screens: [],
                status: "chosen",
                feedback: null,
              },
            ],
          }}
          busy={false}
          onRevise={noop}
          onChoose={noop}
          onPlan={noop}
          onPropose={noop}
          loadScreens={async () => []}
        />
      );
      expect(closedMockups).toContain('aria-expanded="false"');
      expect(closedMockups).toMatch(/Chosen<\/span>Table/);
      expect(closedMockups).not.toContain("mockup-frame");
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("the feedback", () => {
  // Phase p1's task is done: it can take feedback; p2 has built nothing.
  const built = construction("done", "done");
  const give = async () => true;
  const card = (c: Construction, initialPhase: string | number | null = null) =>
    render(
      <FeedbackCard
        construction={c}
        busy={false}
        initialPhase={initialPhase}
        onGive={give}
        onPlan={noop}
        onDelete={noop}
        onRun={noop}
      />
    );
  const feedback = {
    id: 1,
    phase: 1,
    title: "Sorting",
    description: "Sort the books by title",
    requirements: [{ text: "Books are sorted by title", priority: "must" }],
    run: "r9",
    planning: false,
    status: "planned",
  };

  it("is given on a phase that built something", () => {
    // The phase a path names, as text.
    const html = card(built, "1");
    expect(html).toContain("Give feedback");
    expect(html).toMatch(/<option[^>]*value="1"[^>]*>Data model<\/option>/);
    expect(html).not.toContain(">Checkout</option>");
    expect(html).toMatch(/>Give feedback<\/button>/);
  });

  it("picks the phase a path names, else the whole application", () => {
    const both = {
      ...built,
      phases: built.phases.map((p) => ({
        ...p,
        status: "done",
        tasks: [
          {
            ...built.phases[0].tasks[0],
            id: Number(p.id) * 10,
            status: "done",
          },
        ],
      })),
    };
    expect(card(both)).toMatch(
      /<option value="" selected="">The whole application<\/option>/
    );
    expect(card(both, "1")).toMatch(
      /<option value="1" selected="">Data model<\/option>/
    );
  });

  it("on the whole application says so until it is planned on a phase", () => {
    const whole = { ...feedback, whole_application: true, run: null, status: "given", requirements: [] };
    expect(card({ ...built, feedback: [whole] })).toMatch(
      /<span class="text-secondary small">The whole application<\/span>/
    );
  });

  it("can be given while the construction runs", () => {
    const html = card({ ...built, status: "running" }, 1);
    expect(html).not.toMatch(/<select[^>]*disabled/);
  });

  it("waits for approval once given, and can be approved or declined", () => {
    const given = { ...feedback, run: null, status: "given", requirements: [] };
    const html = card({ ...built, feedback: [given] });
    expect(html).toContain("Awaiting approval");
    expect(html).toMatch(/>Approve<\/button>/);
    expect(html).toMatch(/>Decline<\/button>/);
    expect(html).not.toContain("Plan again");
    expect(html).not.toContain("did not plan it");
    // Approving starts the agent, not while the construction runs; declining
    // touches nothing a run uses.
    const running = card({ ...built, status: "running", feedback: [given] });
    expect(running).toMatch(
      /<button[^>]*disabled=""[^>]*>(?:(?!<\/button>).)*Approve<\/button>/
    );
    expect(running).not.toMatch(
      /<button[^>]*disabled=""[^>]*>(?:(?!<\/button>).)*Decline<\/button>/
    );
  });

  it("asks for a run first when no phase built anything", () => {
    const html = card(construction("planned", "todo"));
    expect(html).toContain("run a phase first");
    expect(html).not.toContain("<select");
  });

  it("lists what was given, with its plan and a way to run or delete it", () => {
    const withTask = {
      ...built,
      feedback: [feedback],
      phases: built.phases.map((p) =>
        p.id === 1
          ? {
              ...p,
              tasks: [
                ...p.tasks,
                {
                  ...p.tasks[0],
                  id: 9,
                  title: "Sort the list",
                  status: "todo",
                  runs: [],
                  feedback: 1,
                },
              ],
            }
          : p
      ),
    };
    const html = card(withTask);
    expect(html).toContain("Feedback given");
    expect(html).toContain("Sort the books by title");
    expect(html).toContain("Books are sorted by title");
    expect(html).toContain("Sort the list");
    expect(html).toMatch(/>Run<\/button>/);
    expect(html).toMatch(/>Delete<\/button>/);
  });

  it("says when its planning ended without tasks, and offers to plan it again", () => {
    const html = card({
      ...built,
      error:
        "the construction agent finished without planning the feedback; see its run",
      feedback: [{ ...feedback, status: "open", requirements: [] }],
    });
    expect(html).toContain("did not plan it");
    expect(html).toContain("finished without planning the feedback");
    expect(html).toContain("Plan again");
  });
});

describe("Settings", () => {
  const base = { description: "", provider: "house", model: "big", missing: [] as string[], has_coding: false, coding: null as string | null };
  const planner = { ...base, id: "7", name: "planner", description: "Plans" };
  const helper = { ...base, id: "8", name: "helper", missing: ["constructor", "data_model"] };
  const coder = { ...base, id: "9", name: "coder", missing: ["constructor", "data_model"], has_coding: true, coding: "crm" };
  const shop = { ...coder, id: "10", name: "shop-coder", coding: "shop" };
  const card = (agent: string | null, task_agent: string | null = "coder") =>
    render(
      <AgentSettingsCard
        settings={{ agent, task_agent, coding: "crm", agents: [coder, helper, planner, shop] }}
        busy={false}
        onChoose={() => {}}
        onAddTools={() => {}}
        onCreateTask={() => {}}
      />,
    );

  it("shows both agents, the chosen one's provider and model, and a link to its page", () => {
    const html = card("planner");
    expect(html).toContain("Plan &amp; build agent");
    expect(html).toContain("Task agent");
    expect(html).toContain("Provider house, model big.");
    expect(html).toContain('href="#/agents/7/edit"');
    expect(html).toContain('href="#/agents/9/edit"');
    expect(html).toContain("The agent has the tools it needs.");
    expect(html).toContain("helper (lacks the tools)");
    expect(html).toContain("shop-coder (edits another application)");
    expect(html).toContain("Create a Task agent");
  });

  it("offers to add the tools an agent lacks, saying what they are", () => {
    const html = card("helper");
    expect(html).toContain("The Plan &amp; build agent helper lacks constructor, data_model.");
    expect(html).toContain("Add the tools");
  });

  it("says when the Task agent edits another application's code", () => {
    const html = card("planner", "shop-coder");
    expect(html).toContain("The Task agent shop-coder edits the code of shop, not of this application");
    expect(html).not.toContain("Add the tools");
  });

  it("asks for an agent when none is chosen", () => {
    expect(card(null)).toContain("Choose an agent to plan this application.");
  });

  it("is pointed to from every tab while no usable agent is chosen", () => {
    const html = render(
      <AgentProblemAlert problem={{ kind: "none", role: "agent" }} busy={false} onOpen={() => {}} onAddTools={() => {}} onCreateTask={() => {}} />
    );
    expect(html).toContain("No Plan &amp; build agent is chosen for this application.");
    expect(html).toContain("Open Settings");
    expect(html).not.toContain("Add the tools");
    expect(html).not.toContain("Create a Task agent");
  });

  it("creates a Task agent right there when none is chosen", () => {
    const html = render(
      <AgentProblemAlert problem={{ kind: "none", role: "task_agent" }} busy={false} onOpen={() => {}} onAddTools={() => {}} onCreateTask={() => {}} />
    );
    expect(html).toContain("No Task agent is chosen for this application.");
    expect(html).toContain("Create a Task agent");
  });

  it("adds the tools right there when the agent only lacks them", () => {
    const html = render(
      <AgentProblemAlert
        problem={{ kind: "tools", role: "task_agent", agent: "helper", missing: ["coding"] }}
        busy={false}
        onOpen={() => {}}
        onAddTools={() => {}}
        onCreateTask={() => {}}
      />
    );
    expect(html).toContain("The Task agent helper lacks coding.");
    expect(html).toContain("Add the tools");
  });

  it("is a tab beside the steps", () => {
    const html = render(<StepTabs construction={construction("draft", "todo")} tab="settings" onPick={() => {}} />);
    expect(html).toContain("Settings");
  });
});
