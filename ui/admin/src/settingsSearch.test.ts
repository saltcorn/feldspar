// Search in Settings: what a query finds among the declared sections and the
// screen's other places.

import { describe, expect, it } from "vitest";

import { foundIn, matchRanges, normalize, queryWords, searchSettings, type SearchSection } from "./settingsSearch";
import { MCP_ENABLED } from "./mcpTokens";
import { modulePlaces, settingsPlaces } from "./screens/Settings";
import { panelId } from "./settingsPanels";
import type { ListModulesResponse } from "./client";
import { format } from "./i18n";
import type { SettingSpec } from "./settingsSaving";

const field = (name: string, label: string, extra: Partial<SettingSpec> = {}): SettingSpec => ({
  name,
  label,
  type: "String",
  required: false,
  options: [],
  multiline: false,
  ...extra,
});

const sections: SearchSection[] = [
  {
    name: "email",
    label: "Email",
    description: "How this server sends mail.",
    fields: [
      field("smtp_host", "SMTP host", { help: "The mail server outgoing email goes through." }),
      field("smtp_port", "Port"),
      field("email_from", "From address"),
    ],
  },
  {
    name: "development",
    label: "Development",
    description: "Building applications, and Claude Code in the IDE.",
    fields: [
      field("ide_claude_code", "Claude Code in the IDE"),
      field("base_domain", "Base domain", { help: "Applications are served on its subdomains." }),
      field("log_level", "Log level", { options: ["warn"], option_labels: ["Warnings and errors"] }),
    ],
  },
];

const identity = (text: string) => text;

describe("queryWords", () => {
  it("splits on spaces, lower-cases and drops accents", () => {
    expect(queryWords("  Mail   Hôst ")).toEqual(["mail", "host"]);
    expect(normalize("Übersetzungen")).toBe("ubersetzungen");
  });
});

describe("searchSettings", () => {
  it("finds nothing for an empty query", () => {
    expect(searchSettings(sections, "   ")).toEqual({ sections: [], places: [] });
  });

  it("finds a setting by what the screen shows of it, its label, not its key or help", () => {
    const byLabel = searchSettings(sections, "port");
    expect(byLabel.sections.map((h) => [h.section.name, h.all, h.fields])).toEqual([["email", false, ["smtp_port"]]]);
    expect(searchSettings(sections, "base dom").sections[0].fields).toEqual(["base_domain"]);
    // Anywhere in a word.
    expect(searchSettings(sections, "ddress").sections[0].fields).toEqual(["email_from"]);
    expect(searchSettings(sections, "subdomains").sections).toEqual([]);
    expect(searchSettings(sections, "email_from").sections).toEqual([]);
  });

  it("finds a setting by the label of one of its options", () => {
    expect(searchSettings(sections, "warnings").sections[0].fields).toEqual(["log_level"]);
  });

  it("needs every word, which may come from the setting's section", () => {
    // "mail" is in the section's label and "host" in the setting's.
    expect(searchSettings(sections, "mail host").sections[0].fields).toEqual(["smtp_host"]);
    expect(searchSettings(sections, "port domain").sections).toEqual([]);
  });

  it("finds a whole section by its label, or by its description when no setting has a word of the query", () => {
    expect(searchSettings(sections, "email").sections[0].all).toBe(true);
    const hit = searchSettings(sections, "sends how").sections[0];
    expect(hit.all).toBe(true);
    expect(hit.fields).toEqual(["smtp_host", "smtp_port", "email_from"]);
  });

  it("does not find a setting by its key", () => {
    // "i" is in the key `email_from`, which the screen does not show, and not
    // in "From address". "Port" shows no "smtp" either: only its key had it.
    expect(searchSettings(sections, "smtp i").sections[0].fields).toEqual(["smtp_host"]);
  });

  it("takes words from the section's description, for a setting with a word of its own", () => {
    // "smtp" is in the label "SMTP host", "server" only in the description:
    // found, and still found once "server" is typed out.
    const fields = (query: string) => searchSettings(sections, query).sections[0].fields;
    expect(fields("smtp serv")).toEqual(["smtp_host"]);
    expect(fields("smtp server")).toEqual(["smtp_host"]);
  });

  it("shows only the settings that hold the words, though the description holds them too", () => {
    const hit = searchSettings(sections, "claude").sections[0];
    expect([hit.section.name, hit.all, hit.fields]).toEqual(["development", false, ["ide_claude_code"]]);
    expect(searchSettings(sections, "development").sections[0].all).toBe(true);
  });
});

describe("settingsPlaces", () => {
  const places = settingsPlaces(sections, identity);
  const titles = (query: string, from = places) => searchSettings(sections, query, from).places.map((p) => p.title);

  it("finds a section's panels by the heading they render, title or subtitle", () => {
    expect(searchSettings(sections, "build hosts", places).places).toEqual([
      {
        tab: "development",
        tabLabel: "Development",
        title: "Build hosts",
        subtitle: expect.stringContaining("Machines that build native apps"),
        target: panelId("development", 4),
      },
    ]);
    // "Mac" is in its subtitle only.
    expect(titles("mac for ios")).toEqual(["Build hosts"]);
  });

  it("lists a panel only while it shows for the form as it is", () => {
    expect(titles("mcp tokens")).toEqual([]);
    const enabled = settingsPlaces(sections, identity, { values: { [MCP_ENABLED]: "true" }, stored: {} });
    expect(titles("mcp tokens", enabled)).toEqual(["Administration MCP tokens"]);
  });

  it("finds the tabs that are not sections, and the panels on them", () => {
    expect(searchSettings(sections, "restart", places).places.map((p) => [p.tab, p.title])).toEqual([
      ["system", "Restart"],
    ]);
    expect(searchSettings(sections, "restore", places).places.map((p) => p.tab)).toEqual(["backup"]);
    expect(titles("automated")).toEqual(["Automated backups"]);
    expect(titles("checklists")).toEqual(["Checklists"]);
    // The tab, once, not again for its panel of the same name.
    expect(titles("backup").filter((title) => title === "Backup")).toHaveLength(1);
  });

  it("lists no panel of a section the server did not declare", () => {
    expect(places.some((p) => p.tab === "authentication")).toBe(false);
  });
});

describe("modulePlaces", () => {
  const list = {
    modules: [
      {
        id: "m1",
        name: "app-constructor",
        location: "@feldspar/app-constructor",
        config_spec: [field("model", "Planning model", { section: "Models" })],
        actions: [{ name: "publish_mqtt", description: "Publishes a row" }],
        functions: [],
        admin_screens: [{ label: "Plan & build" }],
        application_settings: [],
        agent_traits: ["constructor"],
      },
    ],
    bundled: [
      { id: "b1", name: "@saltcorn/mqtt", title: "MQTT", description: "Talks to a broker.", supplies: [], installed: false },
      { id: "b2", name: "@feldspar/app-constructor", title: "App Constructor", description: "", supplies: [], installed: true },
    ],
  } as unknown as ListModulesResponse;
  const places = modulePlaces(list, format);
  const find = (query: string) => searchSettings([], query, places).places.map((p) => [p.title, p.detail, p.target]);

  it("finds an installed module by its name, package or what it supplies", () => {
    const hit = ["app-constructor", undefined, "module-card-m1"];
    expect(find("publish mqtt")).toEqual([hit]);
    expect(find("plan build")).toEqual([hit]);
    // Its name is in both titles: the module, and its settings.
    expect(find("constructor")).toEqual([hit, ["app-constructor settings", undefined, "module-settings-m1"]]);
  });

  it("finds a module's settings by their labels and headings, and opens them", () => {
    const settings = [["app-constructor settings", undefined, "module-settings-m1"]];
    expect(find("planning model")).toEqual(settings);
    expect(find("models")).toEqual(settings);
  });

  it("finds a bundled module not installed yet, and says so", () => {
    expect(find("broker")).toEqual([["MQTT", "Not installed", "bundled-module-b1"]]);
    // An installed bundled module is found once, as the installed module.
    expect(places.filter((p) => p.title === "App Constructor")).toEqual([]);
  });

  it("finds nothing before the list has come", () => {
    expect(modulePlaces(null, format)).toEqual([]);
  });
});

describe("foundIn", () => {
  it("needs a word of the part's own and every word with its place", () => {
    // A part of an application's settings, on its tab.
    expect(foundIn(["guest"], ["Guest sessions: visitors who are not signed in…"], ["Users & Security"])).toBe(true);
    expect(foundIn(["security", "guest"], ["Guest sessions"], ["Users & Security"])).toBe(true);
    // The tab alone is not enough: the part must hold a word itself.
    expect(foundIn(["security"], ["Guest sessions"], ["Users & Security"])).toBe(false);
    expect(foundIn(["guest", "token"], ["Guest sessions"], ["Users & Security"])).toBe(false);
  });
});

describe("matchRanges", () => {
  it("finds every word, case and accents ignored, as ranges of the text itself", () => {
    expect(matchRanges("SMTP host", ["smtp", "os"])).toEqual([[0, 4], [6, 8]]);
    expect(matchRanges("Übersetzung", ["uber"])).toEqual([[0, 4]]);
    // A decomposed accent is part of the character it marks.
    expect(matchRanges("cafe\u0301 au lait", ["cafe"])).toEqual([[0, 5]]);
  });

  it("merges ranges that overlap or touch", () => {
    expect(matchRanges("instance", ["inst", "stan"])).toEqual([[0, 6]]);
    expect(matchRanges("abab", ["ab"])).toEqual([[0, 4]]);
  });

  it("finds nothing for no words", () => {
    expect(matchRanges("anything", [])).toEqual([]);
  });
});
