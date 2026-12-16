// The JSON the module's routes answer, as the admin API's construction
// responses had it (ui/admin/src/client.ts: GetConstructionResponse,
// SavePhasesRequest, GetMockupScreensResponse). One difference: a phase's,
// task's, mockup's, question's, feedback's and error's id is a row id of the
// module's tables, a number, where the admin API's were uuids. Ids that come
// from a URL are text, so they are compared with `sameId`.

/** A row id of the module's tables: a number in JSON, text in a URL. */
export type Id = number | string;

/** Whether two ids name the same row, whichever of them is text. */
export function sameId(
  a: Id | null | undefined,
  b: Id | null | undefined
): boolean {
  return (
    a !== null &&
    a !== undefined &&
    b !== null &&
    b !== undefined &&
    String(a) === String(b)
  );
}

export type Requirement = { text: string; priority: string };

export type ConstructionTask = {
  id: Id;
  /** The task's own name in its plan, which `depends_on` may name it by. */
  uid?: string;
  kind: string;
  title: string;
  brief: string;
  depends_on: Array<Id>;
  status: string;
  runs: Array<string>;
  summary?: string | null;
  created: Array<unknown>;
  feedback?: Id | null;
};

export type ConstructionPhase = {
  id: Id;
  title: string;
  description: string;
  requirements: Array<Requirement>;
  status: string;
  tasks: Array<ConstructionTask>;
};

export type ConstructionQuestion = {
  id: Id;
  text: string;
  answer?: string | null;
};

export type ConstructionMockup = {
  id: Id;
  round: number;
  title: string;
  rationale: string;
  screens: Array<{ name: string; file: string }>;
  status: string;
  feedback?: string | null;
};

export type ConstructionFeedback = {
  id: Id;
  /** The phase it is on; for feedback on the whole application, where it is
   * filed until its planning picks the phase. */
  phase: Id;
  whole_application?: boolean;
  title: string;
  description: string;
  requirements: Array<Requirement>;
  run?: string | null;
  planning: boolean;
  status: string;
};

export type ConstructionErrorEntry = {
  id: Id;
  construction: Id;
  at: string;
  source: string;
  phase?: Id | null;
  task?: Id | null;
  feedback?: Id | null;
  run?: string | null;
  construction_run?: Id | null;
  message: string;
  current: boolean;
};

/** When a construction builds its chosen targets. */
export type BuildWhen = "never" | "at_end" | "after_each_phase";

/** One of the application's build targets (`apps.targets`). */
export type BuildTarget = {
  name: string;
  label: string;
  /** Whether it can be built now, here or on `build_host`. */
  ready: boolean;
  /** What it lacks, one sentence each, when it is not ready. */
  missing: string[];
  build_host?: string | null;
};

/** A target's latest build, the server's: started by the construction or
 * from the sidebar. */
export type ConstructionBuild = {
  target: string;
  label: string;
  status: "queued" | "running" | "succeeded" | "failed" | string;
  store?: string | null;
  artifact?: string | null;
  log_path?: string | null;
  build_host?: string | null;
  error?: string | null;
  started_at: string;
  finished_at?: string | null;
};

export type Construction = {
  id: Id;
  application: string;
  status: string;
  specification: string;
  started_by?: string | null;
  plan_run?: string | null;
  planning: boolean;
  error?: string | null;
  until_phase?: Id | null;
  plan_only: boolean;
  designing: boolean;
  asking: boolean;
  questions: Array<ConstructionQuestion>;
  mockups: Array<ConstructionMockup>;
  feedback: Array<ConstructionFeedback>;
  errors: Array<ConstructionErrorEntry>;
  /** Which targets it builds, and when; off when left out. */
  build_when?: BuildWhen;
  targets_to_build?: string[];
  /** The application's build targets, to choose from. */
  targets?: BuildTarget[];
  /** The latest build of each target that has one. */
  builds?: ConstructionBuild[];
  updated_at?: string | null;
  phases: Array<ConstructionPhase>;
};

/** A phase as `POST …/phases` takes it: an id for a saved one, none for a new one. */
export type PhaseDraft = {
  id?: Id | null;
  title: string;
  description: string;
  requirements: Array<Requirement>;
};

/** `GET …/mockups/:mockup/screens`. */
export type MockupScreens = Array<{ name: string; file: string; html: string }>;
