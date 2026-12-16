import { describe, expect, it } from "vitest";

import {
  isFailureStep,
  readTestEmailFrame,
  sendTestEmailLive,
  stepPrefix,
  TestEmailError,
  testEmailSocketUrl,
  type SocketLike,
  type TestEmailStep,
} from "./testEmailLive";

/** A socket the test drives by hand. */
function scripted() {
  const socket: SocketLike & { closed: boolean } = {
    onopen: null,
    onmessage: null,
    onclose: null,
    closed: false,
    close() {
      this.closed = true;
    },
  };
  const frame = (f: unknown) => socket.onmessage?.({ data: JSON.stringify(f) });
  return { socket, frame };
}

describe("the socket URL", () => {
  it("follows the page's scheme and leaves an empty address out", () => {
    expect(testEmailSocketUrl({ protocol: "https:", host: "a.test" }, "  ")).toBe(
      "wss://a.test/api/settings/email/test/live",
    );
    expect(testEmailSocketUrl({ protocol: "http:", host: "a.test" }, " ada+x@example.com ")).toBe(
      "ws://a.test/api/settings/email/test/live?to=ada%2Bx%40example.com",
    );
  });
});

describe("a frame", () => {
  it("reads steps, the result and the failure, and ignores the rest", () => {
    expect(readTestEmailFrame('{"type":"step","kind":"server","text":"220 hi"}')).toEqual({
      type: "step",
      step: { kind: "server", text: "220 hi" },
    });
    expect(readTestEmailFrame('{"type":"step","kind":"weird","text":"x"}')).toEqual({
      type: "step",
      step: { kind: "info", text: "x" },
    });
    expect(readTestEmailFrame('{"type":"finished","sent_to":"a@b.c"}')).toEqual({
      type: "finished",
      sent_to: "a@b.c",
    });
    expect(readTestEmailFrame('{"type":"failed","error":"no"}')).toEqual({ type: "failed", error: "no" });
    expect(readTestEmailFrame("not json")).toBeNull();
    expect(readTestEmailFrame('{"type":"other"}')).toBeNull();
  });
});

describe("a step's colour", () => {
  it("is red for an error and for a mail server's 4xx/5xx reply", () => {
    expect(isFailureStep({ kind: "error", text: "x" })).toBe(true);
    expect(isFailureStep({ kind: "server", text: "535 5.7.8 authentication failed" })).toBe(true);
    expect(isFailureStep({ kind: "server", text: "421-busy" })).toBe(true);
    expect(isFailureStep({ kind: "server", text: "250 Ok" })).toBe(false);
    expect(isFailureStep({ kind: "client", text: "500 is not a reply here" })).toBe(false);
    expect(stepPrefix("client")).toBe("C: ");
    expect(stepPrefix("server")).toBe("S: ");
    expect(stepPrefix("ok")).toBe("");
  });
});

describe("sending over the socket", () => {
  it("tells each step as it comes, then resolves to the address", async () => {
    const { socket, frame } = scripted();
    const steps: TestEmailStep[] = [];
    const sent = sendTestEmailLive(() => socket, () => Promise.reject(new Error("no POST")), (s) => steps.push(s), "lost");
    socket.onopen?.();
    frame({ type: "step", kind: "info", text: "Connecting…" });
    expect(steps).toEqual([{ kind: "info", text: "Connecting…" }]);
    frame({ type: "step", kind: "server", text: "220 ready" });
    frame({ type: "finished", sent_to: "ada@example.com" });
    await expect(sent).resolves.toBe("ada@example.com");
    expect(steps).toHaveLength(2);
    expect(socket.closed).toBe(true);
  });

  it("rejects with the server's error when the send fails", async () => {
    const { socket, frame } = scripted();
    const sent = sendTestEmailLive(() => socket, () => Promise.resolve("x"), () => {}, "lost");
    socket.onopen?.();
    frame({ type: "failed", error: "signing in failed: 535" });
    await expect(sent).rejects.toEqual(new TestEmailError("signing in failed: 535"));
  });

  it("falls back to the POST when the socket never opens, and says so when it goes midway", async () => {
    const never = scripted();
    const viaPost = sendTestEmailLive(() => never.socket, () => Promise.resolve("me@example.com"), () => {}, "lost");
    never.socket.onclose?.();
    await expect(viaPost).resolves.toBe("me@example.com");

    const midway = scripted();
    const lost = sendTestEmailLive(() => midway.socket, () => Promise.resolve("x"), () => {}, "the connection went");
    midway.socket.onopen?.();
    midway.socket.onclose?.();
    await expect(lost).rejects.toEqual(new TestEmailError("the connection went"));
  });
});
