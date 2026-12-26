import { describe, expect, it } from "vitest";
import {
  CHUNK_CHARS,
  DELIVERY_RETRY_MS,
  MAX_HOOK_BODY,
  OUTCOME_NO_HOOK,
  OUTCOME_OUTDATED,
  deliveryCommands,
  deliveryId,
  handedHeaders,
  hookHeaders,
  hookUrl,
  hooksOn,
  readDelivery,
  retryDelay,
  shellQuote
} from "./hooks";

const HOOK = `whk_${"a1".repeat(16)}`;

describe("outside calls (hooks.ts)", () => {
  it("are off unless the switch says on", () => {
    expect(hooksOn({})).toBe(false);
    expect(hooksOn({ HOOKS_INTAKE: "" })).toBe(false);
    expect(hooksOn({ HOOKS_INTAKE: "true" })).toBe(false);
    expect(hooksOn({ HOOKS_INTAKE: "1" })).toBe(false);
    expect(hooksOn({ HOOKS_INTAKE: "on" })).toBe(true);
    expect(hooksOn({ HOOKS_INTAKE: " on\n" })).toBe(true);
  });

  it("give every call a delivery id the engine accepts, so a retried hand-over is one event", () => {
    const call = "0123456789abcdef0123456789abcdef";
    // The sender's own id is kept as it is.
    const github: [string, string][] = [["X-GitHub-Delivery", "gh-1"], ["Content-Type", "application/json"]];
    expect(handedHeaders(call, github)).toEqual(github);
    expect(handedHeaders(call, [["X-Halterio-Delivery", "mine.1"]])).toEqual([["X-Halterio-Delivery", "mine.1"]]);
    // None: the call's id.
    const none = handedHeaders(call, [["Content-Type", "text/plain"]]);
    expect(none).toEqual([["Content-Type", "text/plain"], ["X-Halterio-Delivery", call]]);
    expect(deliveryId(none)).toBe(call);
    // One the engine would ignore is replaced, not doubled.
    const bad = handedHeaders(call, [["X-Halterio-Delivery", "has spaces"]]);
    expect(bad).toEqual([["X-Halterio-Delivery", call]]);
    expect(deliveryId(bad)).toBe(call);
  });

  it("pass on only the run's headers and the two signatures, one line each", () => {
    const headers = new Headers({
      authorization: "Bearer secret",
      cookie: "a=b",
      "x-forwarded-for": "1.2.3.4",
      "x-hub-signature-256": "sha256=abc",
      "x-halterio-signature-256": "sha256=def",
      "x-github-event": "issue_comment",
      "x-github-delivery": "d-1",
      "content-type": "application/json",
      "user-agent": "GitHub-Hookshot/1\tx"
    });
    expect(hookHeaders(headers)).toEqual([
      ["Content-Type", "application/json"],
      ["User-Agent", "GitHub-Hookshot/1 x"],
      ["X-GitHub-Event", "issue_comment"],
      ["X-GitHub-Delivery", "d-1"],
      ["X-Halterio-Signature-256", "sha256=def"],
      ["X-Hub-Signature-256", "sha256=abc"]
    ]);
    expect(hookHeaders(new Headers({ "user-agent": "x".repeat(1000) }))[0]![1]).toHaveLength(256);
  });

  it("name a call by the sender's delivery id when it is a plain short name", () => {
    expect(deliveryId([["X-GitHub-Delivery", "72d3162e-cc78-11e3"]])).toBe("72d3162e-cc78-11e3");
    expect(deliveryId([["x-halterio-delivery", "run.7_a"]])).toBe("run.7_a");
    expect(deliveryId([["X-GitHub-Delivery", "has space"], ["X-Halterio-Delivery", "ok"]])).toBe("ok");
    expect(deliveryId([["X-GitHub-Delivery", "x".repeat(129)]])).toBeUndefined();
    expect(deliveryId([])).toBeUndefined();
  });

  it("quote for the shell", () => {
    expect(shellQuote("a b")).toBe("'a b'");
    expect(shellQuote("it's $(x)")).toBe(`'it'\\''s $(x)'`);
  });

  it("hand a body over in pieces no command could choke on", () => {
    const body = new Uint8Array(MAX_HOOK_BODY).map((_, i) => (i * 7) % 256);
    const commands = deliveryCommands("c1", HOOK, body, [["X-GitHub-Event", "push"]]);
    expect(commands.length).toBe(Math.ceil(Math.ceil((MAX_HOOK_BODY * 4) / 3) / CHUNK_CHARS));
    for (const command of commands) expect(command.length).toBeLessThan(CHUNK_CHARS + 1024);
    // Only the last one delivers, and it always cleans up.
    expect(commands.filter((c) => c.includes("halterio automations deliver"))).toHaveLength(1);
    expect(commands.at(-1)).toContain(`halterio automations deliver ${HOOK} --body-file "$d/body" --header 'X-GitHub-Event: push'`);
    expect(commands.at(-1)).toMatch(/; s=\$\?; rm -rf "\$d"; exit \$s$/);
    // An empty body is one command.
    expect(deliveryCommands("c2", HOOK, new Uint8Array(0), [])).toHaveLength(1);
    expect(() => deliveryCommands("c;3", HOOK, body, [])).toThrow();
    expect(() => deliveryCommands("c3", "whk_x; rm -rf /", body, [])).toThrow();
  });

  it("read what the computer made of a call", () => {
    const ran = (stdout: string, exitCode = 0, stderr = "") => readDelivery({ exitCode, stdout, stderr });
    expect(ran("Ran: run r_1\n")).toEqual({ final: true, ok: true, outcome: "Ran: run r_1" });
    expect(ran("Skipped: hit the hourly run limit\n", 1)).toEqual({ final: true, ok: false, outcome: "Skipped: hit the hourly run limit" });
    expect(ran("Already received\n")).toMatchObject({ final: true, ok: true });
    expect(ran("Refused: the signature doesn’t match\n", 1)).toEqual({
      final: true,
      ok: false,
      outcome: "Refused: the signature doesn’t match"
    });
    expect(ran("Ignored: the automation is off\n", 1)).toMatchObject({ final: true, ok: false });
    expect(ran("", 1, "Error: DeliverAutomationWebhook failed: No automation has that webhook")).toEqual({
      final: true,
      ok: false,
      outcome: OUTCOME_NO_HOOK
    });
    expect(ran("", 2, "error: unrecognized subcommand 'deliver'")).toEqual({ final: true, ok: false, outcome: OUTCOME_OUTDATED });
    // The engine not up yet, or the machine not answering: tried again.
    expect(ran("", 1, "Error: no engine listening on 127.0.0.1:27640")).toMatchObject({ final: false });
    expect(readDelivery({ exitCode: null, stdout: "", stderr: "", timedOut: true })).toEqual({ final: false, why: "timed out" });
  });

  it("wait longer after each failed hand-over", () => {
    expect(retryDelay(1)).toBe(DELIVERY_RETRY_MS[0]);
    expect(retryDelay(2)).toBe(DELIVERY_RETRY_MS[1]);
    expect(retryDelay(99)).toBe(DELIVERY_RETRY_MS.at(-1));
  });

  it("have a URL on the edge", () => {
    expect(hookUrl("https://api.halterio.com/", HOOK)).toBe(`https://api.halterio.com/hooks/${HOOK}`);
  });
});
