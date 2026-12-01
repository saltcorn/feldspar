// Where a run's tokens went, read from its stored loop state: per model call
// from the ledger (what the provider reported), and per tool call from the
// stats the loop kept beside the transcript (`call_stats`, estimates: the
// provider reports tokens per model call only).
//
// A tool call costs tokens twice. The model writes its arguments, which is
// output of the call that asked for it. Its result is then input to every
// later model call that carries it in full, until it is elided or summarised.
// That second cost is usually the large one, and most of it is cache reads.

/** What the loop measured about one tool call (`sc_agent::CallStats`). */
export type CallStats = {
  step?: number;
  elapsed_ms?: number;
  args_tokens?: number;
  result_tokens?: number;
  reads?: number;
};

export type ProfileCall = {
  id: string;
  name: string;
  /** The model call that asked for it. */
  step: number;
  ms: number | null;
  argsTokens: number;
  resultTokens: number;
  /** Model calls that read the result in full, the first one included. */
  reads: number;
  /** The result's size times its reads: what it cost as input. */
  readTokens: number;
};

/** The calls to one tool, added up. */
export type ProfileTool = {
  name: string;
  calls: number;
  argsTokens: number;
  resultTokens: number;
  readTokens: number;
  ms: number | null;
};

/** One model call, as the provider reported it. */
export type ProfileStep = {
  step: number;
  model: string;
  input: number;
  cached: number;
  output: number;
  ms: number;
  compacted: boolean;
  /** The tool calls it asked for, and their arguments' estimated tokens. */
  calls: number;
  argsTokens: number;
};

export type TokenProfile = {
  steps: ProfileStep[];
  /** Heaviest first, by what their results cost as input. */
  tools: ProfileTool[];
  calls: ProfileCall[];
  input: number;
  cached: number;
  output: number;
  argsTokens: number;
  readTokens: number;
  /** Whether the run measured its tool calls; runs from before did not. */
  measured: boolean;
};

type Message = {
  role?: string;
  tool_calls?: { id: string; name: string }[];
};
type Step = {
  step?: number;
  model?: string;
  usage?: { input_tokens?: number; output_tokens?: number; cached_input_tokens?: number };
  elapsed_ms?: number;
  compacted?: boolean;
};

const num = (n: unknown): number => (typeof n === "number" && Number.isFinite(n) ? n : 0);

/** The heaviest first: by input cost, then by size. */
function heavier<T extends { readTokens: number; resultTokens: number }>(a: T, b: T): number {
  return b.readTokens - a.readTokens || b.resultTokens - a.resultTokens;
}

/** The profile of the run whose loop state is `context`. */
export function tokenProfile(context: unknown): TokenProfile {
  const state = (context ?? {}) as {
    messages?: Message[];
    call_stats?: Record<string, CallStats>;
    ledger?: { steps?: Step[] };
  };
  const stats = state.call_stats ?? {};
  const names = new Map<string, string>();
  for (const message of state.messages ?? []) {
    for (const call of message.tool_calls ?? []) names.set(call.id, call.name);
  }

  const calls: ProfileCall[] = Object.entries(stats).map(([id, s]) => ({
    id,
    name: names.get(id) ?? "?",
    step: num(s.step),
    ms: typeof s.elapsed_ms === "number" ? s.elapsed_ms : null,
    argsTokens: num(s.args_tokens),
    resultTokens: num(s.result_tokens),
    reads: num(s.reads),
    readTokens: num(s.result_tokens) * num(s.reads),
  }));
  calls.sort(heavier);

  const byName = new Map<string, ProfileTool>();
  for (const call of calls) {
    const tool = byName.get(call.name) ?? {
      name: call.name,
      calls: 0,
      argsTokens: 0,
      resultTokens: 0,
      readTokens: 0,
      ms: null,
    };
    tool.calls += 1;
    tool.argsTokens += call.argsTokens;
    tool.resultTokens += call.resultTokens;
    tool.readTokens += call.readTokens;
    if (call.ms !== null) tool.ms = (tool.ms ?? 0) + call.ms;
    byName.set(call.name, tool);
  }
  const tools = [...byName.values()].sort(heavier);

  const steps: ProfileStep[] = (state.ledger?.steps ?? []).map((s) => {
    const step = num(s.step);
    const asked = calls.filter((c) => c.step === step);
    return {
      step,
      model: s.model ?? "",
      input: num(s.usage?.input_tokens),
      cached: num(s.usage?.cached_input_tokens),
      output: num(s.usage?.output_tokens),
      ms: num(s.elapsed_ms),
      compacted: s.compacted === true,
      calls: asked.length,
      argsTokens: asked.reduce((sum, c) => sum + c.argsTokens, 0),
    };
  });

  return {
    steps,
    tools,
    calls,
    input: steps.reduce((sum, s) => sum + s.input, 0),
    cached: steps.reduce((sum, s) => sum + s.cached, 0),
    output: steps.reduce((sum, s) => sum + s.output, 0),
    argsTokens: calls.reduce((sum, c) => sum + c.argsTokens, 0),
    readTokens: calls.reduce((sum, c) => sum + c.readTokens, 0),
    measured: calls.length > 0,
  };
}

/** `part` as a whole percentage of `whole`, or `null` when there is no whole. */
export function share(part: number, whole: number): number | null {
  return whole > 0 ? Math.round((100 * part) / whole) : null;
}
