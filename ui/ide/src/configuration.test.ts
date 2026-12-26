/** The settings the workbench starts with (`user/configuration.json`). */

import { describe, expect, it } from "vitest";

import configuration from "./user/configuration.json?raw";

describe("the default settings", () => {
  const settings = JSON.parse(configuration) as Record<string, unknown>;

  it("hide the minimap and wrap long lines", () => {
    expect(settings["editor.minimap.enabled"]).toBe(false);
    expect(settings["editor.wordWrap"]).toBe("on");
  });
});
