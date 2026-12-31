import { describe, expect, it } from "vitest";

import { fingerprint, liveKey, pkcs12Problem, retiredKeys, validity, type SealKey } from "./pdfSeal";

function key(id: string, created: string, retired: string | null, notAfter = "2056-01-01T00:00:00Z"): SealKey {
  const certificate = {
    subject: `CN=${id}`,
    name: id,
    issuer: `CN=${id}`,
    serial: "01",
    not_before: "2026-01-01T00:00:00Z",
    not_after: notAfter,
    sha256: id,
    self_signed: true,
    algorithm: "RSA-2048",
  };
  return { id, certificate, chain: [], pem: "", origin: "made", created_at: created, retired_at: retired };
}

describe("the PDF seal card", () => {
  it("names the newest live key as the one that seals", () => {
    const keys = [
      key("a", "2026-01-01T00:00:00Z", "2026-02-01T00:00:00Z"),
      key("b", "2026-02-01T00:00:00Z", null),
      key("c", "2026-03-01T00:00:00Z", "2026-04-01T00:00:00Z"),
    ];
    expect(liveKey(keys)?.id).toBe("b");
    expect(retiredKeys(keys).map((k) => k.id)).toEqual(["c", "a"]);
    expect(liveKey([])).toBeUndefined();
  });

  it("says when a certificate is lapsing or has lapsed", () => {
    const now = new Date("2026-12-31T00:00:00Z");
    expect(validity(key("a", "", null), now)).toBe("valid");
    expect(validity(key("a", "", null, "2027-01-15T00:00:00Z"), now)).toBe("expiring");
    expect(validity(key("a", "", null, "2026-12-01T00:00:00Z"), now)).toBe("expired");
  });

  it("writes a fingerprint as readers do", () => {
    expect(fingerprint("ab01ff")).toBe("AB:01:FF");
  });

  it("refuses an empty or oversized file before sending it", () => {
    expect(pkcs12Problem({ name: "k.p12", size: 0 })).toMatch(/empty/);
    expect(pkcs12Problem({ name: "k.p12", size: 100_000 })).toMatch(/too large/);
    expect(pkcs12Problem({ name: "k.p12", size: 3000 })).toBeNull();
  });
});
