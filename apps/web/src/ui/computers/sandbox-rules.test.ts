import { describe, expect, test } from "bun:test";
import type { AccountSandbox, AccountSandboxes } from "../../lib/backend/apis/sandbox";
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import { BUSY_SHARDS, WORKSTATION } from "../../lib/backend/demo/fixtures/sandboxes";
import { parseSessionSandbox } from "../../lib/model/cloud-sandbox";
import { agentStatus, cloudPicture, edgeActions, modelShortName, sandboxRow, runningText } from "./sandbox-rules";

const edge = (over: Partial<AccountSandbox>): AccountSandbox => ({
  id: "sb-1",
  sessionId: "s1",
  hostDeviceId: "h",
  state: "ready",
  machine: "large",
  size: { id: "large", vcpu: 8, memoryGb: 16 },
  clamped: false,
  createdAt: 0,
  seconds: 5400,
  ports: [],
  ...over,
});

async function settled<T>(read: () => T | undefined): Promise<T> {
  for (let i = 0; i < 100; i++) {
    const v = read();
    if (v !== undefined) return v;
    await new Promise((r) => setTimeout(r, 10));
  }
  throw new Error("never settled");
}

describe("words", () => {
  test("model names", () => {
    expect(modelShortName("claude-opus-4-5")).toBe("Opus 4.5");
    expect(modelShortName("claude-sonnet-4-5")).toBe("Sonnet 4.5");
    expect(modelShortName("gpt-5.1-codex")).toBe("GPT-5.1 Codex");
    expect(modelShortName("composer-1")).toBe("Composer 1");
    expect(modelShortName(null)).toBeUndefined();
  });

  test("actions follow the edge's state", () => {
    expect(edgeActions(edge({ state: "ready" }))).toEqual(["stop", "delete"]);
    expect(edgeActions(edge({ state: "stopped" }))).toEqual(["start", "delete"]);
    expect(edgeActions(edge({ state: "error" }))).toEqual(["start", "delete"]);
    expect(edgeActions(edge({ state: "stopping" }))).toEqual([]);
    expect(edgeActions(undefined)).toEqual([]);
  });

  test("a row reads the record, and the edge while it moves", () => {
    const record = parseSessionSandbox("s1", { hostDeviceId: "h", state: "running", sandboxId: "sb-1", cores: 8, memoryGb: 16, seconds: 3600, run: { id: "r", command: "cargo test", startedAt: 1 } });
    expect(sandboxRow(record, edge({}))).toMatchObject({ state: "Running", running: "cargo test", busy: true, tone: "running", size: "8 cores, 16 GB", awake: "Awake 1 h 30 min in total", actions: ["stop", "delete"] });
    expect(sandboxRow(record, edge({ state: "stopping" }))).toMatchObject({ state: "Stopping sandbox…", busy: true, actions: [] });
    expect(sandboxRow(undefined, edge({ state: "stopped", seconds: 0 }))).toMatchObject({ state: "Stopped", busy: false, actions: ["start", "delete"] });
    // Stopped (then started) from this page: the session's host hasn't written it down yet.
    const at = (state: string) => parseSessionSandbox("s1", { hostDeviceId: "h", state, sandboxId: "sb-1", cores: 8, memoryGb: 16, seconds: 3600 });
    expect(sandboxRow(at("idle"), edge({ state: "stopped" }))).toMatchObject({ state: "Stopped", busy: false, actions: ["start", "delete"] });
    expect(sandboxRow(at("stopped"), edge({}))).toMatchObject({ state: "Ready", busy: false, actions: ["stop", "delete"] });
    const failed = parseSessionSandbox("s1", { hostDeviceId: "h", state: "error", message: "No GPU machines are available yet." });
    expect(sandboxRow(failed, undefined)).toMatchObject({ state: "Couldn’t run", tone: "error", error: "No GPU machines are available yet.", actions: [] });
  });
});

describe("the picture", () => {
  test("one Cloud computer and a workstation, thirteen sandboxes; several for one session; orphans last", async () => {
    const backend = createDemoBackend({ speed: 0, sandbox: "busy" });
    const off = backend.sandbox.list.subscribe(() => {});
    const list = await settled(() => backend.sandbox.list.get().data);
    off();
    const ws = backend.workspace.get();
    const cloud = new Set(ws.devices.filter((d) => d.isCloud).map((d) => d.id));
    expect(cloud.size).toBe(1);
    const use = backend.cloud.use.get();
    const picture = cloudPicture({ sessions: ws.sessions, cloud, sandboxes: list, ...(use ? { use } : {}), now: ws.now });
    const onCloud = [...cloud].flatMap((id) => picture.agents.get(id) ?? []);
    expect(onCloud).toHaveLength(5);
    expect(onCloud.filter((a) => a.sandboxes.length > 0)).toHaveLength(4);
    // The workstation lists only its sessions with a sandbox.
    expect(picture.agents.get(WORKSTATION)?.map((a) => a.session.title)).toEqual(["Load test the ingest API", "Port the importer to Arrow", "Flaky snapshot tests", "Nightly fuzzing of the parser"]);
    const rows = [...[...picture.agents.values()].flat().flatMap((a) => a.sandboxes), ...picture.others];
    expect(rows).toHaveLength(13);
    expect(picture.others).toHaveLength(1);
    expect(picture.others[0]).toMatchObject({ title: "Profile the parser", hostName: "Studio", state: "Running", running: "cargo flamegraph --bench parse" });
    // The sharded session: its first, then its named ones in order, each with the edge's id.
    const shards = onCloud.find((a) => a.session.id === BUSY_SHARDS);
    expect(shards?.sandboxes.map((s) => [s.name, s.state])).toEqual([
      [undefined, "Running"],
      ["shard-3", "Running"],
      ["shard-4", "Stopped"],
    ]);
    expect(new Set(shards?.sandboxes.map((s) => s.id)).size).toBe(3);
    // The count agrees with the rows: the awake ones (Running, Ready, Creating, Syncing).
    const awake = rows.filter((r) => r.state === "Running" || r.state === "Ready" || r.state === "Creating sandbox…" || r.state === "Syncing files…").length;
    expect(awake).toBe(8);
    expect(picture.summary).toBe("8 sandboxes running");
    // Newest activity first.
    for (const rows of picture.agents.values()) {
      for (let i = 1; i < rows.length; i++) expect((rows[i - 1] as { session: { sortAt: number } }).session.sortAt).toBeGreaterThanOrEqual((rows[i] as { session: { sortAt: number } }).session.sortAt);
    }
    backend.dispose();
  });

  test("an orphan the session added by name says so beside its title", () => {
    const picture = cloudPicture({ sessions: [], cloud: new Set(), sandboxes: { sandboxes: [edge({ name: "arm", sessionTitle: "Fix CI", hostName: "Studio" })], limit: 8, running: 1, sessionLimit: 4, machines: [], gpu: false, available: true }, now: 0 });
    expect(picture.others[0]).toMatchObject({ title: "Fix CI · arm", hostName: "Studio", name: "arm" });
  });

  test("own computers list only sessions with sandboxes; nothing running reads empty", async () => {
    const backend = createDemoBackend({ speed: 0, sandbox: "none" });
    const ws = backend.workspace.get();
    const cloud = new Set(ws.devices.filter((d) => d.isCloud).map((d) => d.id));
    const none: AccountSandboxes = { sandboxes: [], limit: 8, running: 0, sessionLimit: 4, machines: [], gpu: false, available: true };
    const picture = cloudPicture({ sessions: ws.sessions, cloud, sandboxes: none, now: ws.now });
    expect([...cloud].flatMap((id) => picture.agents.get(id) ?? [])).toHaveLength(0);
    // The Mac has working sessions, but none with a sandbox.
    expect(picture.agents.get("mac-4c1d9e7a")).toBeUndefined();
    expect(picture.summary).toBe("0 of 8 sandboxes running");
    backend.dispose();
  });

  test("a deleted sandbox's record is left out; the edge's row shows while it deletes", () => {
    const backend = createDemoBackend({ speed: 0, sandboxState: "deleted" });
    const ws = backend.workspace.get();
    const cloud = new Set(ws.devices.filter((d) => d.isCloud).map((d) => d.id));
    const none: AccountSandboxes = { sandboxes: [], limit: 8, running: 0, sessionLimit: 4, machines: [], gpu: false, available: true };
    const bench = (p: ReturnType<typeof cloudPicture>) => [...p.agents.values()].flat().find((a) => a.session.id === S.bench);
    // Working on a Cloud computer, so the agent shows; its deleted sandbox doesn't.
    expect(bench(cloudPicture({ sessions: ws.sessions, cloud, sandboxes: none, now: ws.now }))?.sandboxes).toEqual([]);
    const record = ws.byId.get(S.bench)?.sandbox;
    const deleting: AccountSandboxes = { ...none, sandboxes: [{ id: record?.sandboxId ?? "", sessionId: S.bench, hostDeviceId: "x", state: "deleting", machine: "large", size: { id: "large", vcpu: 8, memoryGb: 16 }, clamped: false, createdAt: 0, seconds: 0, ports: [] }] };
    expect(bench(cloudPicture({ sessions: ws.sessions, cloud, sandboxes: deleting, now: ws.now }))?.sandboxes).toMatchObject([{ state: "Deleting sandbox…", actions: [] }]);
    backend.dispose();
  });

  test("a sandbox at rest that the edge no longer has is gone, once the edge answered", () => {
    const backend = createDemoBackend({ speed: 0 });
    const ws = backend.workspace.get();
    const session = ws.sessions.find((s) => s.sandbox?.state === "stopped" && s.sandbox.sandboxId !== undefined)!;
    const none: AccountSandboxes = { sandboxes: [], limit: 1000, running: 0, sessionLimit: 1000, machines: [], gpu: false, available: true };
    const rows = (sandboxes?: AccountSandboxes, state = "stopped") => {
      const picture = cloudPicture({ sessions: [{ ...session, sandbox: { ...session.sandbox!, state } as typeof session.sandbox }], cloud: new Set(), ...(sandboxes ? { sandboxes } : {}), now: ws.now });
      return [...picture.agents.values()].flat().flatMap((a) => a.sandboxes);
    };
    expect(rows()).toMatchObject([{ state: "Stopped" }]);
    expect(rows({ ...none, available: false })).toHaveLength(1);
    // Nothing connected and no machine left: that is an answer too.
    expect(rows({ ...none, available: false, nothingLeft: true })).toHaveLength(0);
    for (const state of ["stopped", "idle", "error"]) expect(rows(none, state)).toEqual([]);
    // One being made isn't in the edge's last answer yet.
    expect(rows(none, "creating")).toHaveLength(1);
    backend.dispose();
  });

  test("the count is plain; an older edge's cap stays in it", () => {
    const states = (...all: string[]) => all.map((state) => ({ state }));
    // `running` has the machines of Cloud sessions in it.
    expect(runningText({ running: 2, limit: 1000, sandboxes: states("stopped", "stopping", "error") }, { maxRunning: null })).toBe("No sandboxes running");
    expect(runningText({ running: 2, limit: 5, sandboxes: states("ready", "stopped") }, { maxRunning: 5 })).toBe("1 sandbox running");
    expect(runningText({ running: 4, limit: 5, sandboxes: states("ready", "starting", "provisioning") }, { maxRunning: 5 })).toBe("3 sandboxes running");
    expect(runningText({ running: 3, limit: 16, sandboxes: [] })).toBe("3 of 16 sandboxes running");
  });

  test("an edge without sandboxes shows no count", () => {
    const picture = cloudPicture({ sessions: [], cloud: new Set(), sandboxes: { sandboxes: [], limit: 0, running: 0, sessionLimit: 0, machines: [], gpu: false, available: false }, now: 0 });
    expect(picture.summary).toBeUndefined();
    expect(picture.others).toEqual([]);
  });

  test("status words", () => {
    const base = { session: { startedAt: 0 } } as never;
    expect(agentStatus({ ...(base as object), nativeIndicator: "working" } as never, 4 * 60_000 + 3_000)).toMatchObject({ status: "Working 4 min", working: true });
    expect(agentStatus({ nativeIndicator: "awaitingInput" } as never, 0).status).toBe("Waiting on you");
    expect(agentStatus({ nativeIndicator: "completed" } as never, 0).status).toBe("Done");
  });
});
