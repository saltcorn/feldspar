// A field a module adds to an application's settings form: an `agent` field is
// a choice of the server's agents, only those with the traits it asks for.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { agentsFor, ModuleSettingField, type AgentTraits, type ModuleSetting } from "./ApplicationForm";

const setting = (kind: string, traits: string[] = []): ModuleSetting => ({
  name: "constructor_agent",
  label: "Agent for Plan & build",
  description: "",
  kind,
  frameworks: [],
  traits,
  module: "app-constructor",
});

const agents: AgentTraits[] = [
  { name: "planner", traits: ["constructor", "data_model", "bash"] },
  { name: "builder", traits: ["bash"] },
];

describe("ModuleSettingField", () => {
  it("offers the agents for an agent setting, and keeps one that is gone", () => {
    const html = renderToStaticMarkup(
      <ModuleSettingField
        setting={setting("agent")}
        value="retired"
        llmProviders={["house"]}
        agents={agents}
        onChange={() => {}}
      />,
    );
    expect(html).toContain('<option value="planner">planner</option>');
    expect(html).toContain('<option value="builder">builder</option>');
    expect(html).toContain('<option value="retired" selected="">retired</option>');
    expect(html).not.toContain(">house<");
  });

  it("offers only the agents with every trait the setting asks for", () => {
    const wanted = setting("agent", ["constructor", "data_model"]);
    expect(agentsFor(wanted, agents).map((a) => a.name)).toEqual(["planner"]);
    const html = renderToStaticMarkup(
      <ModuleSettingField setting={wanted} value="" llmProviders={[]} agents={agents} onChange={() => {}} />,
    );
    expect(html).toContain('<option value="planner">planner</option>');
    expect(html).not.toContain('value="builder"');
  });

  it("keeps a chosen agent that lacks the traits, saying so", () => {
    const html = renderToStaticMarkup(
      <ModuleSettingField
        setting={setting("agent", ["constructor"])}
        value="builder"
        llmProviders={[]}
        agents={agents}
        onChange={() => {}}
      />,
    );
    expect(html).toContain('<option value="builder" selected="">builder (lacks the traits this needs)</option>');
  });

  it("offers the providers for a provider setting", () => {
    const html = renderToStaticMarkup(
      <ModuleSettingField
        setting={setting("llm_provider")}
        value=""
        llmProviders={["house"]}
        agents={agents}
        onChange={() => {}}
      />,
    );
    expect(html).toContain('<option value="house">house</option>');
    expect(html).not.toContain(">planner<");
  });
});
