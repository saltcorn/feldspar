// "Application from a description" (TODO-app-constructor AC5.1): which agent
// the dialog starts on.

import { describe, expect, it } from "vitest";

import type { ListAgentsResponse } from "../client";
import { initialAgent } from "./FromDescription";

const agent = (name: string, traits: string[]) =>
  ({ id: name, name, traits: traits.map((trait) => ({ trait, config: {} })) }) as ListAgentsResponse[number];

describe("initialAgent", () => {
  it("is the first with the Plan & build skill, else none", () => {
    expect(initialAgent([agent("chat", ["memory"]), agent("planner", ["constructor", "data_model"])])).toBe("planner");
    expect(initialAgent([agent("chat", ["memory"])])).toBe("");
    expect(initialAgent([])).toBe("");
  });
});
