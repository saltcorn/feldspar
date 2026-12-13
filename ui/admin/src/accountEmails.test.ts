/** The account emails' editor model (Settings → Email → Account emails). */

import { describe, expect, it } from "vitest";

import {
  INSTANCE_SCOPE,
  draftBody,
  localeOptions,
  placeholderTokens,
  senderOf,
  textSource,
} from "./accountEmails";
import type { GetAccountEmailsResponse } from "./client";

const data: GetAccountEmailsResponse = {
  kinds: [],
  templates: [
    { app: null, kind: "invitation", locale: "fr", subject: "x", text: "{{link}}" },
    { app: "a1", kind: "invitation", locale: "de", subject: "y", text: "{{link}}" },
  ],
  senders: [{ app: "a1", from: "Support <s@example.com>" }],
  builtin_locales: ["en", "de"],
  default_locale: "de",
  enabled_locales: ["de", "nl"],
};

describe("localeOptions", () => {
  it("lists the default first, then enabled, built-in and stored ones, once each", () => {
    expect(localeOptions(data)).toEqual(["de", "nl", "en", "fr"]);
  });
});

describe("draftBody", () => {
  it("sends the instance scope as no application and blank bodies as absent", () => {
    expect(
      draftBody(INSTANCE_SCOPE, "password_reset", "en", { subject: "S", text: "T {{link}}", html: "  " }),
    ).toEqual({ app: null, kind: "password_reset", locale: "en", subject: "S", text: "T {{link}}", html: null });
    expect(draftBody("a1", "invitation", "de", { subject: "S", text: "", html: "<p>{{link}}</p>" }).app).toBe("a1");
  });
});

describe("textSource", () => {
  it("says whose text is in use", () => {
    expect(textSource(INSTANCE_SCOPE, true, "instance")).toBe("own_instance");
    expect(textSource("a1", true, "app")).toBe("own_app");
    expect(textSource("a1", false, "instance")).toBe("instance");
    expect(textSource("a1", false, "builtin")).toBe("builtin");
    expect(textSource(INSTANCE_SCOPE, false, "something new")).toBe("builtin");
  });
});

describe("placeholders and senders", () => {
  it("writes placeholders as typed and finds an application's sender", () => {
    expect(placeholderTokens(["link", "email"])).toEqual(["{{link}}", "{{email}}"]);
    expect(senderOf(data, "a1")).toBe("Support <s@example.com>");
    expect(senderOf(data, "zz")).toBe("");
  });
});
