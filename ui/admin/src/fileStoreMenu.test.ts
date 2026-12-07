import { describe, expect, it } from "vitest";

import type { ListFileStoreBackendsResponse } from "./client";
import {
  hasSourceControl,
  instanceOperations,
  menuOperations,
  settingsHref,
  sourceControlHref,
} from "./fileStoreMenu";

type BackendInfo = ListFileStoreBackendsResponse[number];
type OperationInfo = BackendInfo["operations"][number];

function op(name: string, scope: string, extra: Partial<OperationInfo> = {}): OperationInfo {
  return {
    name,
    label: name,
    description: "",
    scope,
    input_spec: [],
    on_create: false,
    automatic: false,
    menu: false,
    ...extra,
  };
}

const local: BackendInfo = {
  name: "local",
  config_spec: [],
  operations: [op("suggest_dir", "configure"), op("init_git", "instance", { menu: true })],
};

const git: BackendInfo = {
  name: "git",
  config_spec: [],
  operations: [
    op("generate_deploy_key", "configure"),
    op("status", "instance", { automatic: true }),
    op("pull", "instance"),
  ],
};

describe("file store menu", () => {
  it("offers a local store's menu operation and no source control screen", () => {
    expect(menuOperations(local).map((o) => o.name)).toEqual(["init_git"]);
    expect(instanceOperations(local)).toEqual([]);
    expect(hasSourceControl(local)).toBe(false);
  });

  it("gives a store with instance operations a source control screen and no menu operations", () => {
    expect(menuOperations(git)).toEqual([]);
    expect(instanceOperations(git).map((o) => o.name)).toEqual(["status", "pull"]);
    expect(hasSourceControl(git)).toBe(true);
  });

  it("leaves out a menu operation that would need input", () => {
    const asks = {
      ...local,
      operations: [
        op("init_git", "instance", {
          menu: true,
          input_spec: [{ ...({} as OperationInfo["input_spec"][number]), name: "remote" }],
        }),
      ],
    };
    expect(menuOperations(asks)).toEqual([]);
  });

  it("offers nothing for an unknown backend", () => {
    expect(menuOperations(undefined)).toEqual([]);
    expect(hasSourceControl(undefined)).toBe(false);
  });

  it("addresses the store's screens by id", () => {
    expect(settingsHref("a b")).toBe("#/file-stores/a%20b/edit");
    expect(sourceControlHref("a b")).toBe("#/file-stores/a%20b/source-control");
  });
});
