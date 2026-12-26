import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "..";
import { BUSY_SHARDS, RUN, SHARD_COMMANDS } from "../fixtures/sandboxes";
import { S } from "../data";

async function until<T>(read: () => T | undefined): Promise<T> {
  for (let i = 0; i < 200; i++) {
    const v = read();
    if (v !== undefined) return v;
    await new Promise((r) => setTimeout(r, 5));
  }
  throw new Error("never");
}

describe("the demo's sandboxes", () => {
  test("every state can be seeded on the benchmark session", () => {
    for (const state of ["creating", "starting", "syncing", "running", "background", "idle", "stopped", "error", "held", "deleted"] as const) {
      const backend = createDemoBackend({ speed: 0, sandboxState: state });
      const record = backend.workspace.get().byId.get(S.bench)?.sandbox;
      expect(record?.state).toBe(state === "background" || state === "held" ? "running" : state);
      if (state === "background") expect(record?.liveRuns).toBe(2);
      if (state === "held") expect(record?.heldPatch?.files).toHaveLength(3);
      backend.dispose();
    }
  });

  test("runs, a page of output from the end, and an ended run's stream", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const runs = await backend.sandbox.runs(S.bench);
    expect(runs.runs[0]?.id).toBe(RUN.benchLive);
    const verbose = runs.runs.find((r) => r.id === RUN.verbose);
    expect(verbose?.outputBytes).toBeGreaterThan(5_000_000);
    const page = await backend.sandbox.output(S.bench, RUN.verbose, (verbose?.outputBytes ?? 0) - 65_536, 65_536);
    expect(page.done).toBe(true);
    expect(page.nextOffset).toBe(verbose?.outputBytes ?? -1);
    const got: string[] = [];
    let ended = false;
    backend.sandbox.watchRun(S.bench, RUN.testIngest, () => 0, { onOutput: (_, d) => got.push(d), onEnd: () => (ended = true) });
    await until(() => (ended ? true : undefined));
    expect(got.join("")).toContain("FAILED");
    backend.dispose();
  });

  test("Stop ends the live run and the record follows", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const run = await backend.sandbox.stopRun(S.bench, RUN.benchLive);
    expect(run.stopped).toBe(true);
    expect(run.endedAt).toBeDefined();
    expect(backend.workspace.get().byId.get(S.bench)?.sandbox?.state).toBe("idle");
    backend.dispose();
  });

  test("held changes apply, or fail and stay", async () => {
    const failing = createDemoBackend({ speed: 0, fail: ["sandboxPatch"] });
    await expect(failing.sandbox.patch(S.bench, "apply")).rejects.toThrow("no longer apply");
    expect(failing.workspace.get().byId.get(S.bench)?.sandbox?.heldPatch).toBeDefined();
    failing.dispose();
    const backend = createDemoBackend({ speed: 0 });
    expect((await backend.sandbox.patch(S.bench, "apply")).files).toHaveLength(3);
    expect(backend.workspace.get().byId.get(S.bench)?.sandbox?.heldPatch).toBeUndefined();
    backend.dispose();
  });

  test("release stops (dropping its ports); delete leaves a record that says so", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const before = backend.workspace.get().byId.get(S.bench)?.sandbox;
    expect(before?.ports).toHaveLength(1);
    await backend.sandbox.release(S.bench);
    const stopped = backend.workspace.get().byId.get(S.bench)?.sandbox;
    expect(stopped?.state).toBe("stopped");
    expect(stopped?.ports).toEqual([]);
    const left = await backend.sandbox.release(S.bench, { delete: true });
    const record = backend.workspace.get().byId.get(S.bench)?.sandbox;
    expect(left?.state).toBe("deleted");
    expect(record).toMatchObject({ state: "deleted", sandboxId: before?.sandboxId, message: "The sandbox was deleted. The next run makes a new one.", ports: [] });
    expect(record?.heldPatch).toBeUndefined();
    // Its runs stay; their output went with it.
    expect((await backend.sandbox.runs(S.bench)).runs.length).toBeGreaterThan(0);
    expect((await backend.sandbox.output(S.bench, RUN.testIngest, "end")).total).toBe(0);
    backend.dispose();
  });

  test("output from the end starts on a whole character and says where", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const runs = await backend.sandbox.runs(S.bench);
    const verbose = runs.runs.find((r) => r.id === RUN.verbose);
    const page = await backend.sandbox.output(S.bench, RUN.verbose, "end", 65_536);
    expect(page.offset).toBe((verbose?.outputBytes ?? 0) - 65_536);
    expect(page.nextOffset).toBe(verbose?.outputBytes ?? -1);
    expect(page.done).toBe(true);
    const short = await backend.sandbox.output(S.bench, RUN.testIngest, "end", 65_536);
    expect(short.offset).toBe(0);
  });

  test("the stream's items say where the next starts", async () => {
    const backend = createDemoBackend({ speed: 0 });
    const items: [number, number | undefined][] = [];
    let ended = false;
    backend.sandbox.watchRun(S.bench, RUN.verbose, () => 0, { onOutput: (offset, _d, next) => items.push([offset, next]), onEnd: () => (ended = true) });
    await until(() => (ended ? true : undefined));
    for (let i = 1; i < items.length; i++) expect(items[i]?.[0]).toBe(items[i - 1]?.[1] ?? -1);
    backend.dispose();
  });

  test("the account's count agrees with its rows in every seed and state", async () => {
    const seeds: { sandbox?: "busy"; sandboxState?: "creating" | "error" | "deleted" | "stopped" }[] = [{}, { sandbox: "busy" }, { sandboxState: "creating" }, { sandboxState: "error" }, { sandboxState: "deleted" }, { sandboxState: "stopped" }];
    for (const seed of seeds) {
      const backend = createDemoBackend({ speed: 0, ...seed });
      const off = backend.sandbox.list.subscribe(() => {});
      const list = await until(() => backend.sandbox.list.get().data);
      const awake = list.sandboxes.filter((s) => s.state === "provisioning" || s.state === "starting" || s.state === "ready").length;
      expect(list.running).toBe(awake);
      expect(list.running).toBeLessThanOrEqual(list.limit);
      // A deleted sandbox isn't the edge's any more.
      if (seed.sandboxState === "deleted") expect(list.sandboxes.some((s) => s.sessionId === S.bench)).toBe(false);
      off();
      backend.dispose();
    }
  });

  test("an asleep host can't be asked; the list still comes from the edge", async () => {
    const backend = createDemoBackend({ speed: 0, cloud: "asleep" });
    await expect(backend.sandbox.runs(S.bench)).rejects.toMatchObject({ code: "deviceOffline" });
    const off = backend.sandbox.list.subscribe(() => {});
    const list = await until(() => backend.sandbox.list.get().data);
    expect(list.sandboxes.length).toBeGreaterThan(0);
    const bench = list.sandboxes.find((s) => s.sessionId === S.bench);
    await backend.sandbox.stop(bench?.id ?? "");
    expect(backend.workspace.get().byId.get(S.bench)?.sandbox?.state).toBe("stopped");
    off();
    backend.dispose();
  });

  test("an edge without the routes shows nothing", async () => {
    const backend = createDemoBackend({ speed: 0, fail: ["sandboxNoRoute"] });
    const off = backend.sandbox.list.subscribe(() => {});
    const list = await until(() => backend.sandbox.list.get().data);
    expect(list.available).toBe(false);
    off();
    backend.dispose();
  });
});

describe("the demo's session with several sandboxes", () => {
  test("each sandbox's runs, stop and delete act on that one; the list names them", async () => {
    const backend = createDemoBackend({ speed: 0, sandbox: "busy" });
    const record = () => backend.workspace.get().byId.get(BUSY_SHARDS)?.sandbox;
    expect(record()?.others?.map((o) => o.name)).toEqual(["shard-3", "shard-4"]);
    const first = await backend.sandbox.runs(BUSY_SHARDS);
    expect(first.runs[0]?.command).toBe(SHARD_COMMANDS.first);
    expect(first.others.map((o) => o.name)).toEqual(["shard-3", "shard-4"]);
    expect(first.sessionLimit).toBeUndefined();
    const third = await backend.sandbox.runs(BUSY_SHARDS, "shard-3");
    expect(third.sandbox?.name).toBe("shard-3");
    expect(third.runs.map((r) => r.id)).toEqual([RUN.shard3]);
    expect(third.others).toEqual([]);
    // A run is found in whichever sandbox ran it.
    await backend.sandbox.stopRun(BUSY_SHARDS, RUN.shard3);
    expect(record()?.others?.[0]?.run?.stopped).toBe(true);
    expect(record()?.run?.endedAt).toBeUndefined();
    await backend.sandbox.release(BUSY_SHARDS, { sandbox: "shard-4", delete: true });
    expect(record()?.others?.[1]?.state).toBe("deleted");
    expect(record()?.state).toBe("running");
    const off = backend.sandbox.list.subscribe(() => {});
    const list = await until(() => backend.sandbox.list.get().data);
    off();
    expect(list.sandboxes.filter((s) => s.sessionId === BUSY_SHARDS).map((s) => s.name)).toEqual([undefined, "shard-3"]);
    expect(list).toMatchObject({ limit: 1000, sessionLimit: 1000 });
    backend.dispose();
  });
});
