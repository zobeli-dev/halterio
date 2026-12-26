import { describe, expect, test } from "bun:test";
import { NO_SANDBOXES, edgeSandboxBusy, parseAccountSandboxes, parseOutputPage, parseSandboxRun, parseSandboxRuns, parseSettings, parseWatchItem } from "./sandbox";

describe("the host's answers (§10.4)", () => {
  test("CloudSandboxRuns: the record, hours and runs newest first", () => {
    const reply = parseSandboxRuns(
      {
        sandbox: { sessionId: "c1", hostDeviceId: "mac", state: "idle", cores: 4, memoryGb: 8, seconds: 60 },
        hoursUsed: 1.5,
        runs: [
          { id: "r-old", command: "make", startedAt: 1, endedAt: 2, exitCode: 0, outputBytes: 10, tail: "ok\n", changedFiles: [{ path: "dist/app.js", change: "modified" }, { path: "logo.png", change: "added", binary: true }], patch: "applied", cores: 4 },
          { id: "r-new", command: "cargo test", startedAt: 5, outputBytes: 0, tail: "" },
          { nope: 1 },
        ],
      },
      "c1",
    );
    expect(reply.sandbox?.state).toBe("idle");
    expect(reply.hoursUsed).toBe(1.5);
    expect(reply.runs.map((r) => r.id)).toEqual(["r-new", "r-old"]);
    expect(reply.runs[1]?.changedFiles).toEqual([
      { path: "dist/app.js", change: "modified", binary: false },
      { path: "logo.png", change: "added", binary: true },
    ]);
    expect(parseSandboxRuns({ sandbox: null, hoursUsed: null, runs: [] }, "c1")).toEqual({ sandbox: null, hoursUsed: null, runs: [], others: [] });
  });

  test("CloudSandboxRuns without `sandbox`: the session's named ones and the per-session cap", () => {
    const reply = parseSandboxRuns(
      {
        sandbox: { hostDeviceId: "mac", state: "running" },
        hoursUsed: 0.5,
        runs: [],
        others: [{ hostDeviceId: "mac", state: "idle", name: "shard-3" }, { hostDeviceId: "mac", state: "idle" }],
        sessionLimit: 4,
      },
      "c1",
    );
    // One without a name isn't one of the others.
    expect(reply.others.map((o) => o.name)).toEqual(["shard-3"]);
    expect(reply.sessionLimit).toBe(4);
    expect(parseSandboxRuns({ sandbox: null, runs: [] }, "c1").sessionLimit).toBeUndefined();
  });

  test("a run's flags", () => {
    expect(parseSandboxRun({ id: "r", command: "x", startedAt: 1, timedOut: true, background: true, stopped: true })).toMatchObject({ timedOut: true, background: true, stopped: true, outputBytes: 0, tail: "" });
    expect(parseSandboxRun({ id: "r" })).toBeUndefined();
  });

  test("additions after HC20: held reason, safety, executables, leftovers; absent from an older host", () => {
    const run = parseSandboxRun({ id: "r", command: "x", startedAt: 1, endedAt: 2, patch: "held", heldReason: " The folder changed while it ran. ", heldForSafety: true, executables: ["run.sh", 3, ""], stoppedLeftovers: true });
    expect(run).toMatchObject({ heldReason: "The folder changed while it ran.", heldForSafety: true, executables: ["run.sh"], stoppedLeftovers: true });
    const old = parseSandboxRun({ id: "r", command: "x", startedAt: 1 });
    expect(old).toMatchObject({ heldForSafety: false, executables: [], stoppedLeftovers: false });
    expect(old?.heldReason).toBeUndefined();
  });

  test("CloudSandboxOutput and the stream's items", () => {
    expect(parseOutputPage({ runId: "r", data: "abc", offset: 0, nextOffset: 3, total: 3, outputBytes: 3, done: true, exitCode: 0, live: false }, "r", 0)).toEqual({ runId: "r", data: "abc", offset: 0, nextOffset: 3, total: 3, done: true, exitCode: 0, live: false });
    // An older host sends no `nextOffset`; a newer one does.
    expect(parseWatchItem({ event: "output", offset: 7, data: "x\n" })).toEqual({ event: "output", offset: 7, data: "x\n" });
    expect(parseWatchItem({ event: "output", offset: 7, nextOffset: 9, data: "x\n" })).toEqual({ event: "output", offset: 7, nextOffset: 9, data: "x\n" });
    expect(parseWatchItem({ event: "output", offset: 7, nextOffset: 2, data: "x\n" })).toEqual({ event: "output", offset: 7, data: "x\n" });
    expect(parseWatchItem({ event: "end", run: { id: "r", command: "x", startedAt: 1, endedAt: 2 } })).toMatchObject({ event: "end", run: { id: "r" } });
    expect(parseWatchItem({ event: "end", run: null })).toEqual({ event: "end", run: undefined });
    expect(parseWatchItem({ event: "noise" })).toBeUndefined();
  });

  test("settings default to on, local sessions off", () => {
    expect(parseSettings({})).toEqual({ enabled: true, localSessions: false });
    expect(parseSettings({ enabled: false, localSessions: true })).toEqual({ enabled: false, localSessions: true });
  });
});

describe("the account's sandboxes (§9, §10.5)", () => {
  test("the edge's list", () => {
    const list = parseAccountSandboxes({ sandboxes: [{ id: "sb-1", sessionId: "c1", state: "stopping", seconds: 9, size: { id: "small", vcpu: 2, memoryGb: 4 } }, { id: "x" }], limit: 2, running: 1, gpu: false, machines: [] });
    expect(list.available).toBe(true);
    expect(list.sandboxes).toHaveLength(1);
    expect(list.sandboxes[0]).toMatchObject({ id: "sb-1", state: "stopping", size: { vcpu: 2 }, ports: [] });
    expect(list.sandboxes[0]?.name).toBeUndefined();
    // An edge from before several per session says no `sessionLimit`.
    expect(list.sessionLimit).toBe(0);
    expect(edgeSandboxBusy("stopping")).toBe(true);
    expect(edgeSandboxBusy("ready")).toBe(false);
  });

  test("a named sandbox's row and the per-session cap", () => {
    const list = parseAccountSandboxes({ sandboxes: [{ id: "sb-2", sessionId: "c1", name: "shard-3", state: "ready" }], limit: 8, running: 1, sessionLimit: 4 });
    expect(list.sandboxes[0]?.name).toBe("shard-3");
    expect(list).toMatchObject({ limit: 8, sessionLimit: 4 });
  });

  test("the engine's `available: false` shows nothing", () => {
    expect(parseAccountSandboxes({ sandboxes: [], limit: 0, running: 0, available: false }).available).toBe(false);
    expect(parseAccountSandboxes(null)).toEqual(NO_SANDBOXES);
  });
});
