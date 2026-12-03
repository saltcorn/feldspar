// A field a module adds to an application's settings form: an `agent` field is
// a choice of the server's agents, only those with the traits it asks for.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { agentsFor, ModuleSettingField, toAgentTraits, type AgentTraits, type ModuleSetting } from "./ApplicationForm";

const setting = (kind: string, traits: string[] = [], create = false): ModuleSetting => ({
  name: "constructor_agent",
  label: "Plan & build agent",
  description: "",
  kind,
  frameworks: [],
  traits,
  create,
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

  it("offers to create an agent beside a setting that declares `create`, once the application is saved", () => {
    const create = setting("agent", ["coding"], true);
    const saved = renderToStaticMarkup(
      <ModuleSettingField
        setting={create}
        value=""
        llmProviders={[]}
        agents={agents}
        onChange={() => {}}
        onCreateAgent={async () => "build-crm"}
      />,
    );
    expect(saved).toContain("Create an agent");
    const unsaved = renderToStaticMarkup(
      <ModuleSettingField setting={create} value="" llmProviders={[]} agents={agents} onChange={() => {}} />,
    );
    expect(unsaved).not.toContain("Create an agent");
    const plain = renderToStaticMarkup(
      <ModuleSettingField
        setting={setting("agent")}
        value=""
        llmProviders={[]}
        agents={agents}
        onChange={() => {}}
        onCreateAgent={async () => "build-crm"}
      />,
    );
    expect(plain).not.toContain("Create an agent");
  });

  it("marks the agents whose `coding` edits another application, or none", () => {
    const coders = [
      toAgentTraits({ name: "build-crm", traits: [{ trait: "coding", config: { application: "crm" } }] }),
      toAgentTraits({ name: "build-shop", traits: [{ trait: "coding", config: { application: "shop" } }] }),
      toAgentTraits({ name: "loose", traits: [{ trait: "coding", config: {} }] }),
    ];
    expect(coders.map((a) => a.edits)).toEqual(["crm", "shop", null]);
    const field = (application?: string) =>
      renderToStaticMarkup(
        <ModuleSettingField
          setting={setting("agent", ["coding"], true)}
          value=""
          llmProviders={[]}
          agents={coders}
          onChange={() => {}}
          application={application}
        />,
      );
    const html = field("crm");
    expect(html).toContain('<option value="build-crm">build-crm</option>');
    expect(html).toContain('<option value="build-shop">build-shop (edits another application)</option>');
    expect(html).toContain('<option value="loose">loose (edits no application)</option>');
    // Unsaved, there is no application to compare with.
    expect(field()).toContain('<option value="build-shop">build-shop</option>');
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
