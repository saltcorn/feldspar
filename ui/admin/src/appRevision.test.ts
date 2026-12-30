import { describe, expect, it } from "vitest";

import { AppRevision, changedElsewhere } from "./appRevision";
import { ClientError } from "./helper";

describe("AppRevision", () => {
  it("is sent with a save once the form is loaded, and follows the form's saves", () => {
    const revision = new AppRevision();
    expect(revision.sent({ name: "Blog" })).toEqual({ name: "Blog" });
    revision.loaded("a");
    expect(revision.sent({ name: "Blog" })).toEqual({ name: "Blog", revision: "a" });
    revision.loaded("b");
    expect(revision.sent({ name: "Blog" }).revision).toBe("b");
  });

  it("follows an operation only from the revision the form holds", () => {
    const revision = new AppRevision();
    revision.loaded("a");
    revision.moved("a", "b");
    expect(revision.sent({}).revision).toBe("b");
    // Somebody else changed it to `c` before the operation: not seen here.
    revision.moved("c", "d");
    expect(revision.sent({}).revision).toBe("b");
  });
});

describe("changedElsewhere", () => {
  it("is a 409, and no other refusal", () => {
    expect(changedElsewhere(new ClientError("updateApplication failed: 409: changed", 409, null))).toBe(true);
    expect(changedElsewhere(new ClientError("updateApplication failed: 400: no", 400, null))).toBe(false);
    expect(changedElsewhere("409")).toBe(false);
  });
});
