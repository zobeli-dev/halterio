// The LiveBackend against a fake edge: scripted registry and relay sockets, a clock
// driven by hand. What goes over the wire is asserted frame by frame; the same flows run
// against real engines in rig.test.ts.

import { describe, expect, test } from "bun:test";
import type { ChatConfig } from "../../model/types";
import { decodeFrame, decodeText, KIND_ECHO, KIND_RPC } from "../../protocol/frame";
import { HLC_PATTERN } from "../../protocol/hlc";
import type { KeyValueStorage } from "../../protocol/ids";
import { mergeOp, type RegistryOp, type RegistryRow } from "../../protocol/registry-replica";
import { FakeClock, FakeSocket, flush } from "../../protocol/testing";
import { staticTokenSource } from "../../protocol/token";
import { BackendError, type Backend } from "../backend";
import { UPLOAD_CHUNK_BYTES } from "./files";
import { createLiveBackend } from "./index";
import { NONE_ONLINE } from "./session";

const T0 = 1_800_000_000_000;
const CAPS = ["composer-references-v1", "message-queue-v1", "message-queue-actions-v1", "message-queue-attachments-v1", "projectless-scratch-v1"];
const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };
const HARNESSES = [{ id: "mock", name: "Mock", supportsSteering: true, steeringMode: "step-boundary", reasoningLevels: ["medium"], installed: true, enabled: true }];

function row(kind: string, id: string, fields: Record<string, unknown>, seq = 1): RegistryRow {
  const all = { id, ...fields };
  return { kind, id, seq, deleted: false, fields: all as RegistryRow["fields"], clocks: Object.fromEntries(Object.keys(all).map((k) => [k, `${String(T0 - 5_000).padStart(13, "0")}-000000-host`])) };
}

const device = (id: string, name: string, extra: Record<string, unknown> = {}) => row("devices", id, { name, platform: "macos", capabilities: CAPS, createdAt: T0 - 9e6, lastSeenAt: T0 - 9e6, version: "0.5.0", ...extra });
const space = (id: string, deviceId: string, path: string) => row("spaces", id, { deviceId, path, gitDetected: true, createdAt: T0 - 8e6 });
const chat = (id: string, deviceId: string, extra: Record<string, unknown> = {}) =>
  row("chats", id, { deviceId, archived: false, cwd: "/work/app", config: MOCK, createdAt: T0 - 7e6, lastMessageAt: T0 - 6e6, lastSeenAt: T0 - 1e6, title: `Session ${id}`, ...extra });

interface Call {
  id: number;
  method: string;
  params: Record<string, unknown>;
  ok(value: unknown): void;
  err(message: string): void;
  item(value: unknown): void;
  done(): void;
  cancelled: boolean;
}

type Handler = (call: Call) => void;

class FakeEngine {
  readonly calls: Call[] = [];
  readonly handlers = new Map<string, Handler>();
  devices: unknown[] = [];

  constructor(readonly deviceId: string) {
    this.on("ListHarnesses", (c) => c.ok(HARNESSES));
    this.on("WatchDevices", (c) => c.item(this.devices));
    for (const m of ["WatchChats", "WatchSessions", "WatchSpaces"]) this.on(m, (c) => c.item([]));
    this.on("GetCommandStatus", (c) => c.ok({ status: "pending", resolution: null }));
    // The backend reads the Cloud list once at start (which devices are Cloud computers): an account without Cloud.
    this.on("CloudComputers", (c) => c.ok({ computers: [], limit: 0, machines: [], available: false }));
  }

  on(method: string, handler: Handler): this {
    this.handlers.set(method, handler);
    return this;
  }

  /** Calls of a method, newest last. Probes and the canary are left out unless asked for by name. */
  of(method: string): Call[] {
    return this.calls.filter((c) => c.method === method);
  }

  last(method: string): Call {
    const calls = this.of(method);
    const call = calls[calls.length - 1];
    if (!call) throw new Error(`no ${method} call; saw ${[...new Set(this.calls.map((c) => c.method))].join(", ")}`);
    return call;
  }
}

class FakeEdge {
  readonly clock = new FakeClock(T0);
  readonly sockets: FakeSocket[] = [];
  readonly engines = new Map<string, FakeEngine>();
  rows: RegistryRow[] = [];
  presence: Record<string, number> = {};
  /** Registry frames the client sent. */
  readonly registryFrames: Record<string, unknown>[] = [];
  registry: FakeSocket | undefined;
  refuseRegistry = false;
  private seq = 10;

  engine(deviceId: string): FakeEngine {
    let e = this.engines.get(deviceId);
    if (!e) this.engines.set(deviceId, (e = new FakeEngine(deviceId)));
    return e;
  }

  create = (url: string): FakeSocket => {
    const socket = new FakeSocket(url);
    this.sockets.push(socket);
    const registry = /\/registry\/([^/]+)\/ws/.exec(url);
    if (registry) this.wireRegistry(socket);
    else this.wireDevice(socket, /\/device\/([^/]+)\/ws/.exec(url)?.[1] ?? "");
    void Promise.resolve().then(() => {
      if (socket.closedByClient) return;
      if (registry && this.refuseRegistry) socket.fail();
      else socket.open();
    });
    return socket;
  };

  private wireRegistry(socket: FakeSocket): void {
    socket.onSend = (data) => {
      if (typeof data !== "string") return;
      if (data === "ping") return socket.text("pong");
      const frame = JSON.parse(data) as Record<string, unknown>;
      this.registryFrames.push(frame);
      if (frame.t === "hello") {
        this.registry = socket;
        socket.json({ t: "state", seq: this.seq, full: true, gcFloor: 0, rows: this.rows, presence: this.presence });
      } else if (frame.t === "probe") socket.json({ t: "probe-ok", seq: this.seq });
      else if (frame.t === "push") {
        // The room merges, broadcasts the merged rows to everyone (the sender too), then acks.
        const touched: RegistryRow[] = [];
        for (const op of frame.ops as RegistryOp[]) {
          const at = this.rows.findIndex((r) => r.kind === op.kind && r.id === op.id);
          const merged = mergeOp(at >= 0 ? this.rows[at] : undefined, op);
          if (!merged || merged === this.rows[at]) continue;
          const next = { ...merged, seq: ++this.seq };
          if (at >= 0) this.rows[at] = next;
          else this.rows.push(next);
          touched.push(next);
        }
        if (touched.length > 0) socket.json({ t: "rows", seq: this.seq, rows: touched });
        socket.json({ t: "ack", batch: frame.batch, seq: this.seq, applied: touched.length });
      }
    };
  }

  private wireDevice(socket: FakeSocket, deviceId: string): void {
    const live = new Map<number, Call>();
    socket.onSend = (data) => {
      if (typeof data === "string") {
        if (data === "ping") socket.text("pong");
        return;
      }
      const frame = decodeFrame(data);
      const engine = this.engines.get(deviceId);
      if (!engine) return socket.relay("host_offline", frame.header.s);
      if (frame.header.k === KIND_ECHO) return socket.echo();
      if (frame.header.k !== KIND_RPC) return;
      for (const line of decodeText(frame.payload).split("\n")) {
        if (!line.trim()) continue;
        const envelope = JSON.parse(line) as { id: number; method?: string; params?: Record<string, unknown>; cancel?: boolean };
        if (envelope.cancel) {
          const call = live.get(envelope.id);
          if (call) call.cancelled = true;
          continue;
        }
        const id = envelope.id;
        const send = (body: Record<string, unknown>) => {
          if (socket.readyState === 1) socket.rpc({ id, ...body });
        };
        const call: Call = {
          id,
          method: envelope.method ?? "",
          params: envelope.params ?? {},
          ok: (value) => send({ ok: value }),
          err: (message) => send({ err: message }),
          item: (value) => send({ item: value }),
          done: () => send({ done: true }),
          cancelled: false,
        };
        live.set(id, call);
        engine.calls.push(call);
        // A real host never answers inside the client's own send.
        queueMicrotask(() => engine.handlers.get(call.method)?.(call));
      }
    };
  }

  /** Let time pass (timers run, promises settle). */
  async run(ms = 50): Promise<void> {
    await this.clock.advance(ms);
    await flush();
  }

  deviceSockets(deviceId: string): FakeSocket[] {
    return this.sockets.filter((s) => s.url.includes(`/device/${deviceId}/ws`));
  }

  pushes(): { kind: string; id: string; op: string; set?: Record<string, unknown>; hlc: string }[] {
    return this.registryFrames.filter((f) => f.t === "push").flatMap((f) => f.ops as { kind: string; id: string; op: string; set?: Record<string, unknown>; hlc: string }[]);
  }
}

function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

function boot(edge: FakeEdge, options: { directHostLinks?: boolean; fetch?: typeof fetch } = {}): Backend {
  const backend = createLiveBackend({
    tokens: staticTokenSource({ accessToken: "user@org", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "user", email: "u@example.com" }, org: { id: "org", name: "Org" } }),
    createSocket: edge.create,
    clock: edge.clock,
    storage: memoryStorage(),
    isOnline: () => true,
    deviceStatus: async (id) => (edge.engines.has(id) ? "connected" : "disconnected"),
    ...options,
  });
  backend.start();
  return backend;
}

/** One desktop online ("mac"), a phone, a project and a session on the desktop. */
function oneDesktop(): FakeEdge {
  const edge = new FakeEdge();
  edge.rows = [device("mac", "Studio"), device("phone", "Phone", { platform: "ios" }), space("sp1", "mac", "/work/app"), chat("c1", "mac", { spaceId: "sp1" })];
  edge.presence = { mac: T0 - 1_000 };
  edge.engine("mac").devices = [{ id: "mac", name: "Studio", platform: "macos", capabilities: CAPS, lastSeenAt: new Date(T0).toISOString() }];
  return edge;
}

const keepAlive = <T>(store: { subscribe(l: () => void): () => void; get(): T }) => store.subscribe(() => {});
const rejection = (p: Promise<unknown>): Promise<BackendError> =>
  p.then(
    () => {
      throw new Error("expected a rejection");
    },
    (e: unknown) => e as BackendError,
  );

describe("LiveBackend: workspace and connection", () => {
  test("signs in from the token, loads the registry, picks a home engine and never shows up as a device", async () => {
    const edge = oneDesktop();
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    expect(backend.auth.get()).toMatchObject({ status: "signedIn", user: { id: "user" }, org: { id: "org" } });
    const ws = backend.workspace.get();
    expect(ws.loaded).toBe(true);
    expect(ws.devices.map((d) => d.name)).toEqual(["Studio", "Phone"]);
    expect(ws.deviceById.get("mac")?.presence).toBe("online");
    expect(ws.byId.get("c1")?.projectName).toBe("app");
    expect(backend.connection.get()).toMatchObject({ registry: "connected", home: { deviceId: "mac", status: "connected", choices: ["mac"], pinned: false } });
    expect(backend.connection.get().links.get("mac")).toBe("connected");

    // hello with a stable web id; no presence, no beat, no devices op: the browser is not a device.
    const registryUrl = edge.registry?.url ?? "";
    expect(registryUrl).toMatch(/\/registry\/org\/ws\?token=user%40org&device=web-[0-9a-f]{8}$/);
    expect(edge.registryFrames).toEqual([{ t: "hello", cursor: null, device: expect.stringMatching(/^web-[0-9a-f]{8}$/) }]);
    // The phone cannot be a home engine and is never dialed.
    expect(edge.deviceSockets("phone").length).toBe(0);
    // The relay dial: role=client with a fresh connId, then echo and the readiness probe.
    expect(edge.deviceSockets("mac")[0]?.url).toMatch(/\/device\/mac\/ws\?role=client&connId=[0-9a-f-]{36}&token=user%40org$/);
    expect(edge.engine("mac").calls[0]).toMatchObject({ method: "ListHarnesses", params: { readinessProbe: true } });
    backend.dispose();
  });

  test("merges what the home engine reports and the registry lacks: a paired Cloud computer and its session", async () => {
    const edge = oneDesktop();
    const mac = edge.engine("mac");
    mac.devices = [
      { id: "mac", name: "Studio", platform: "macos", capabilities: CAPS, lastSeenAt: new Date(T0).toISOString() },
      { id: "cloud-1", name: "Cloud computer", platform: "cloud", capabilities: [...CAPS, "direct-link-host"], lastSeenAt: new Date(T0 - 3_600_000).toISOString() },
    ];
    mac.on("WatchChats", (c) =>
      c.item([
        { id: "c1", deviceId: "mac", title: "The engine's copy loses to the registry", archived: false, createdAt: new Date(T0 - 7e6).toISOString() },
        { id: "c9", deviceId: "cloud-1", title: "On Cloud", archived: false, cwd: "/home/user/app", config: MOCK, createdAt: new Date(T0 - 5e6).toISOString() },
      ]),
    );
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    const ws = backend.workspace.get();
    expect(ws.byId.get("c1")?.title).toBe("Session c1");
    const cloud = ws.byId.get("c9");
    expect(cloud).toMatchObject({ title: "On Cloud", onCloud: true, deviceName: "Cloud computer", devicePresence: "asleep" });
    expect(ws.deviceById.get("cloud-1")?.presence).toBe("asleep");
    // A Cloud computer is reached through the home engine, never dialed, never the home engine.
    expect(backend.connection.get().home.choices).toEqual(["mac"]);

    // Its session: the command goes to the home engine with targetDeviceId, which wakes it.
    mac.on("QueueCommand", () => {});
    const session = backend.session("c9");
    keepAlive(session.transcript);
    await edge.run(50);
    expect(mac.last("WatchDocMessages").params).toEqual({ chatId: "c9", openingTail: true, knownParts: ["hiveProposal"], targetDeviceId: "cloud-1" });
    const sent = session.send({ text: "wake up" });
    await flush();
    expect(session.transcript.get().pendingSends[0]?.state).toBe("wakingCloud");
    expect(session.transcript.get().hostWaking).toBe(true);
    mac.last("QueueCommand").ok({ commandId: "cmd-cloud" });
    await sent;
    expect(mac.last("QueueCommand").params).toMatchObject({ chatId: "c9", targetDeviceId: "cloud-1", command: { kind: "run", request: { prompt: "wake up", cwd: "/home/user/app" } } });
    expect(session.transcript.get().hostWaking).toBe(false);
    expect(edge.deviceSockets("cloud-1").length).toBe(0);

    // wakeHost: a forwarded call that asks for the wake; the computer then reads online.
    let wake: Call | undefined;
    mac.on("ListHarnesses", (c) => {
      if (c.params.wakeCloudComputer === true) wake = c;
      else c.ok(HARNESSES);
    });
    const waking = session.wakeHost();
    await edge.run(10);
    expect(wake?.params).toMatchObject({ targetDeviceId: "cloud-1", wakeCloudComputer: true });
    expect(session.transcript.get().hostWaking).toBe(true);
    wake?.ok(HARNESSES);
    await waking;
    await edge.run(10);
    expect(session.transcript.get()).toMatchObject({ hostWaking: false, hostPresence: "online", hostOffline: false });
    // Not a Cloud computer: nothing to wake.
    expect((await rejection(backend.session("c1").wakeHost())).code).toBe("unsupported");
    backend.dispose();
  });

  test("with no computer online the list still loads; seen and settled are written as registry ops; sending says why not", async () => {
    const edge = new FakeEdge();
    edge.rows = [device("mac", "Studio"), device("lin", "Tower", { platform: "linux" }), chat("c1", "mac", { lastSeenAt: undefined }), row("sessions", "c1", { chatId: "c1", deviceId: "mac", status: "idle", updatedAt: T0 - 60_000, lastCompletedTurn: "m9", lastTurnOutcome: { status: "completed", finishedAt: T0 - 60_000 } })];
    edge.presence = { mac: T0 - 3_600_000, lin: T0 - 3_600_000 };
    const backend = boot(edge);
    keepAlive(backend.workspace);
    const session = backend.session("c1");
    keepAlive(session.transcript);
    keepAlive(session.activity);
    await edge.run(100);

    expect(backend.workspace.get().byId.get("c1")).toMatchObject({ unseen: true, devicePresence: "offline", settled: false });
    expect(backend.connection.get().home).toMatchObject({ deviceId: null, status: "none", choices: [] });
    expect(edge.sockets.length).toBe(1); // the registry; no computer is dialed

    expect(session.activity.get().sendBlocked).toBe(NONE_ONLINE);
    const transcript = session.transcript.get();
    expect(transcript).toMatchObject({ phase: "unavailable", hostOffline: true, hostPresence: "offline", hostName: "Studio" });
    expect(transcript.error?.code).toBe("noComputer");

    const failed = await rejection(session.send({ text: "anyone there?" }));
    expect(failed).toBeInstanceOf(BackendError);
    expect(failed.code).toBe("noComputer");
    expect(failed.message).toBe("Couldn’t send the message because none of your computers is online.");
    expect(session.transcript.get().pendingSends).toMatchObject([{ state: "failed", error: { code: "noComputer" } }]);
    expect(backend.workspace.get().byId.get("c1")?.sendState).toBe("failed");
    const id = session.transcript.get().pendingSends[0]?.messageId ?? "";
    expect(session.discardSend(id)).toBe("anyone there?");
    expect(session.transcript.get().entries).toEqual([]);
    expect((await rejection(backend.renameSession("c1", "x"))).code).toBe("noComputer");
    expect((await rejection(backend.catalog("mac").listRepos())).message).toContain("Couldn’t list folders");

    backend.markSeen("c1");
    await backend.setSettled("c1", true);
    await edge.run(10);
    const ops = edge.pushes();
    expect(ops.map((o) => [o.kind, o.id, o.op, Object.keys(o.set ?? {})])).toEqual([
      ["chats", "c1", "update", ["lastSeenAt"]],
      ["chats", "c1", "update", ["archived"]],
    ]);
    for (const op of ops) expect(op.hlc).toMatch(HLC_PATTERN);
    expect(ops[0]?.hlc).toMatch(/-web-[0-9a-f]{8}-[0-9a-f]{4}$/);
    expect(backend.workspace.get().byId.get("c1")).toMatchObject({ unseen: false, settled: true });
    // Nothing but hello and the two pushes: no presence, no re-seed.
    expect(edge.registryFrames.map((f) => f.t)).toEqual(["hello", "push", "push"]);
    backend.dispose();
  });
});

describe("LiveBackend: a session", () => {
  const user = (id: string, text: string) => ({ id, role: "user", parts: [{ kind: "text", id: "t0", text }], createdAt: T0, deviceId: "mac", status: "complete" });
  const assistant = (id: string, text: string, status = "streaming") => ({ id, role: "assistant", parts: [{ kind: "text", id: "t1", text }], createdAt: T0 + 1, deviceId: "mac", status });

  async function open() {
    const edge = oneDesktop();
    const mac = edge.engine("mac");
    const backend = boot(edge);
    keepAlive(backend.workspace);
    const session = backend.session("c1");
    expect(backend.session("c1")).toBe(session);
    keepAlive(session.transcript);
    keepAlive(session.activity);
    keepAlive(session.queue);
    keepAlive(session.question);
    await edge.run(100);
    return { edge, mac, backend, session };
  }

  test("a session only the home engine reports loads when its row comes after routing settled", async () => {
    // Its own page, reloaded: a session on a paired Cloud computer has no registry row.
    const edge = oneDesktop();
    const mac = edge.engine("mac");
    const backend = boot(edge);
    keepAlive(backend.workspace);
    const session = backend.session("cc1");
    keepAlive(session.transcript);
    await edge.run(100);
    expect(mac.of("WatchDocMessages")).toEqual([]);

    mac.last("WatchDevices").item([...mac.devices, { id: "cc-dev", name: "Cloud computer", platform: "linux", capabilities: [...CAPS, "direct-link-host"], lastSeenAt: new Date(T0).toISOString() }]);
    mac.last("WatchChats").item([{ id: "cc1", title: "On Cloud", deviceId: "cc-dev", archived: false, createdAt: new Date(T0).toISOString() }]);
    await edge.run(500);
    expect(mac.last("WatchDocMessages").params).toMatchObject({ chatId: "cc1", targetDeviceId: "cc-dev" });
    mac.last("WatchDocMessages").item({ reset: [user("m1", "hello")], contextUsage: null });
    await flush();
    expect(session.transcript.get()).toMatchObject({ phase: "ready", hostName: "Cloud computer" });
  });

  test("transcript: opening tail, full reset, deltas with byte lengths; a desync resubscribes", async () => {
    const { edge, mac, backend, session } = await open();
    expect(session.transcript.get().phase).toBe("loading");
    const watch = mac.last("WatchDocMessages");
    expect(watch.params).toEqual({ chatId: "c1", openingTail: true, knownParts: ["hiveProposal"] });

    watch.item({ reset: [assistant("m2", "tail", "complete")], contextUsage: null, replayBaseline: { entries: { m2: { t1: 4 } } }, historyPending: true });
    await flush();
    expect(session.transcript.get()).toMatchObject({ phase: "ready", historyPending: true, hostPresence: "online", hostName: "Studio", hostOffline: false });
    const tailEntry = session.transcript.get().entries[0];
    watch.item({ reset: [user("m1", "hello"), assistant("m2", "tail", "complete")], contextUsage: { tokens: 10, window: 100 } });
    await flush();
    let t = session.transcript.get();
    expect(t.historyPending).toBe(false);
    expect(t.entries.map((e) => e.id)).toEqual(["m1", "m2"]);
    expect(t.entries[1]).toBe(tailEntry as (typeof t.entries)[number]); // unchanged entries keep identity
    expect(t.contextUsage).toEqual({ tokens: 10, window: 100 });

    watch.item({ upsert: [{ after: "m2", entry: assistant("m3", "caf") }], append: [], remove: [], count: 3, contextUsage: null });
    watch.item({ upsert: [], append: [{ entry: "m3", part: "t1", text: "é — ok", len: 12 }], remove: [], count: 3, contextUsage: null });
    await flush();
    t = session.transcript.get();
    expect(t.entries[2]?.parts[0]).toMatchObject({ text: "café — ok" });

    // A count that does not match: cancel, subscribe again, and the new reset heals.
    watch.item({ upsert: [], append: [], remove: [], count: 7, contextUsage: null });
    await flush();
    expect(watch.cancelled).toBe(true);
    const again = mac.last("WatchDocMessages");
    expect(again.id).not.toBe(watch.id);
    expect(session.transcript.get().entries.length).toBe(3); // what was loaded stays up meanwhile
    again.item({ reset: [user("m1", "hello")], contextUsage: null });
    await flush();
    expect(session.transcript.get().entries.map((e) => e.id)).toEqual(["m1"]);
    backend.dispose();
  });

  test("send: optimistic entry, the run command, command status, and the host's echo", async () => {
    const { edge, mac, backend, session } = await open();
    mac.last("WatchDocMessages").item({ reset: [], contextUsage: null });
    mac.on("QueueCommand", () => {});
    await flush();

    const sending = session.send({ text: "Fix the test", attachments: ["/up/a.png"] });
    await flush();
    let t = session.transcript.get();
    const messageId = t.pendingSends[0]?.messageId ?? "";
    expect(t.pendingSends).toEqual([{ messageId, state: "sending" }]);
    expect(t.entries.map((e) => [e.id, e.role])).toEqual([[messageId, "user"]]);
    expect(backend.workspace.get().byId.get("c1")).toMatchObject({ sendState: "pending", indicator: "working" });
    expect(session.activity.get()).toMatchObject({ busy: true, sending: true });

    const command = mac.last("QueueCommand");
    const prompt = "Fix the test\n\nAttached images (local files — open them to view):\n- /up/a.png";
    expect(command.params).toEqual({
      chatId: "c1",
      command: {
        kind: "run",
        messageId,
        request: { prompt, harness: "mock", model: null, reasoning: null, modelOptions: {}, cwd: "/work/app", sandbox: "workspace-write", autoApprove: false, resume: null, attachments: ["/up/a.png"] },
      },
    });
    expect(messageId).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
    command.ok({ commandId: "cmd-1" });
    await sending;
    expect(session.activity.get().lastCommand).toEqual({ commandId: "cmd-1", kind: "run", messageId, status: "pending" });

    // The engine that took the command is asked about it (no target: it reads its own copy).
    await edge.run(400);
    expect(mac.last("GetCommandStatus").params).toEqual({ chatId: "c1", commandId: "cmd-1" });
    mac.on("GetCommandStatus", (c) => c.ok({ status: "applied", resolution: null }));
    mac.last("WatchDocMessages").item({ upsert: [{ after: null, entry: user(messageId, prompt) }], append: [], remove: [], count: 1, contextUsage: null });
    await edge.run(1_000);
    t = session.transcript.get();
    expect(t.pendingSends).toEqual([]);
    expect(t.entries.map((e) => e.id)).toEqual([messageId]);
    expect(t.entries[0]?.status).toBe("complete");
    expect(backend.workspace.get().byId.get("c1")?.sendState).toBeUndefined();
    expect(session.activity.get()).toMatchObject({ sending: false, lastCommand: { status: "applied" } });
    const polls = mac.of("GetCommandStatus").length;
    await edge.run(30_000);
    expect(mac.of("GetCommandStatus").length).toBe(polls); // settled: no more polling
    backend.dispose();
  });

  test("a refused send stays as a failed bubble that can be retried; a command the host rejects fails it later", async () => {
    const { edge, mac, backend, session } = await open();
    mac.last("WatchDocMessages").item({ reset: [], contextUsage: null });
    mac.on("QueueCommand", (c) => c.err("unknown method: QueueCommand"));
    const error = await rejection(session.send({ text: "hello" }));
    expect(error.code).toBe("outdated");
    expect(error.message).toBe("Couldn’t send the message. Studio runs Halterio 0.5.0, which needs an update.");
    const failed = session.transcript.get().pendingSends[0];
    expect(failed).toMatchObject({ state: "failed", error: { code: "outdated" } });
    expect(backend.workspace.get().byId.get("c1")?.sendState).toBe("failed");
    expect(session.activity.get().busy).toBe(false);

    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-2" }));
    mac.on("GetCommandStatus", (c) => c.ok({ status: "rejected", resolution: "harness mock is not installed" }));
    await session.retrySend(failed?.messageId ?? "");
    expect(mac.last("QueueCommand").params).toMatchObject({ command: { messageId: failed?.messageId } });
    expect(session.transcript.get().pendingSends[0]?.state).toBe("sending");
    await edge.run(500);
    const rejected = session.transcript.get().pendingSends[0];
    expect(rejected?.state).toBe("failed");
    expect(rejected?.error?.message).toBe("Couldn’t send the message. Harness mock is not installed.");
    expect(session.activity.get().lastCommand).toMatchObject({ status: "rejected", resolution: "Harness mock is not installed." });
    backend.dispose();
  });

  test("queue, steer, stop and answer", async () => {
    const { edge, mac, backend, session } = await open();
    const input = { kind: "input", id: "req_9", requestId: "req_9", resolved: false, questions: [{ id: "q1", header: "Approve", question: "Run it?", options: ["Allow", "Deny"], multiSelect: false, multiline: false }] };
    mac.last("WatchDocMessages").item({ reset: [{ id: "m1", role: "assistant", parts: [input], createdAt: T0, deviceId: "mac", status: "streaming" }], contextUsage: null });
    mac.last("WatchQueue").item({ items: [{ id: "q_1", text: "later", issuedBy: "mac", issuedAt: T0 }] });
    await flush();
    expect(mac.last("WatchQueue").params).toEqual({ chatId: "c1" });
    expect(session.queue.get()).toMatchObject({ status: "ready", items: [{ id: "q_1" }] });
    expect(session.question.get()).toMatchObject({ entryId: "m1", requestId: "req_9", answering: false });
    expect(session.activity.get()).toMatchObject({ canQueue: true, canSteer: true });

    mac.on("QueueMessage", (c) => c.ok({ id: "q_2" }));
    expect(await session.queueMessage({ text: "next" })).toEqual({ id: "q_2" });
    expect(mac.last("QueueMessage").params).toEqual({ chatId: "c1", text: "next", holdForTurnEnd: true });

    let n = 0;
    mac.on("QueueCommand", (c) => c.ok({ commandId: `cmd-${++n}` }));
    await session.steer("use pnpm");
    expect(mac.last("QueueCommand").params).toMatchObject({ chatId: "c1", command: { kind: "steer", prompt: "use pnpm" } });
    await session.stop();
    expect(mac.last("QueueCommand").params).toEqual({ chatId: "c1", command: { kind: "interrupt" } });
    expect(session.activity.get().lastCommand).toMatchObject({ kind: "interrupt", commandId: "cmd-2" });

    await session.respond("req_9", [{ questionId: "q1", labels: ["Allow"] }]);
    expect(mac.last("QueueCommand").params).toEqual({ chatId: "c1", command: { kind: "respondInput", requestId: "req_9", answers: [{ questionId: "q1", labels: ["Allow"] }] } });
    expect(session.question.get()?.answering).toBe(true);
    await edge.run(2_100); // still unresolved after 2 s: the panel comes back
    expect(session.question.get()?.answering).toBe(false);

    for (const [call, method, params] of [
      [() => session.updateQueued("q_1", "edited"), "UpdateQueuedMessage", { chatId: "c1", id: "q_1", text: "edited" }],
      [() => session.moveQueued("q_1", 0), "MoveQueuedMessage", { chatId: "c1", id: "q_1", toIndex: 0 }],
      [() => session.removeQueued("q_1"), "RemoveQueuedMessage", { chatId: "c1", id: "q_1" }],
      [() => session.sendQueuedNow("q_1"), "SendQueuedMessageNow", { chatId: "c1", id: "q_1" }],
      [() => session.steerQueuedNow("q_1"), "SteerQueuedMessageNow", { chatId: "c1", id: "q_1" }],
      [() => session.limitResume("resumeNow"), "LimitResume", { chatId: "c1", action: "resumeNow" }],
    ] as const) {
      mac.on(method, (c) => c.ok({ ok: true }));
      await call();
      expect(mac.last(method).params).toEqual(params);
    }
    backend.dispose();
  });

  test("the host is offline: reads and sends go through the home engine, the send reads queued, host-only calls are refused", async () => {
    const edge = oneDesktop();
    edge.rows.push(device("lin", "Tower", { platform: "linux" }), chat("c2", "lin", { cwd: "/srv/app" }));
    edge.presence.lin = T0 - 600_000;
    const mac = edge.engine("mac");
    const backend = boot(edge);
    keepAlive(backend.workspace);
    const session = backend.session("c2");
    keepAlive(session.transcript);
    keepAlive(session.activity);
    await edge.run(100);

    expect(backend.workspace.get().deviceById.get("lin")?.presence).toBe("offline");
    // The home engine syncs the session's doc: no target, and the offline host is not dialed.
    expect(mac.last("WatchDocMessages").params).toEqual({ chatId: "c2", openingTail: true, knownParts: ["hiveProposal"] });
    expect(edge.deviceSockets("lin").length).toBe(0);
    mac.last("WatchDocMessages").item({ reset: [user("m1", "earlier")], contextUsage: null });
    await flush();
    expect(session.transcript.get()).toMatchObject({ phase: "ready", hostOffline: true, hostPresence: "offline", hostName: "Tower" });
    expect(session.activity.get().sendBlocked).toBeUndefined();

    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-q" }));
    await session.send({ text: "when you are back" });
    expect(mac.last("QueueCommand").params).toMatchObject({ chatId: "c2", command: { kind: "run", request: { cwd: "/srv/app" } } });
    expect("targetDeviceId" in mac.last("QueueCommand").params).toBe(false);
    expect(session.transcript.get().pendingSends).toMatchObject([{ state: "queued" }]);
    expect(backend.workspace.get().byId.get("c2")).toMatchObject({ sendState: "queued", statusLabel: "Queued" });
    expect(session.activity.get()).toMatchObject({ busy: false, sending: false });

    const before = mac.calls.length;
    for (const call of [() => session.stop(), () => session.getDiff(), () => session.getCheckout(), () => session.sendQueuedNow("q"), () => backend.catalog("lin").listRepos()]) {
      const error = await rejection(call());
      expect(error.code).toBe("deviceOffline");
      expect(error.message).toContain("because Tower is offline.");
    }
    expect(mac.calls.length).toBe(before); // nothing was forwarded to a computer known to be offline
    backend.dispose();
  });

  test("the host is online and is not the home engine: its own link carries the session", async () => {
    const edge = oneDesktop();
    edge.rows.push(device("lin", "Tower", { platform: "linux" }), space("sp2", "lin", "/srv/app"), chat("c2", "lin", { cwd: "/srv/app", spaceId: "sp2" }));
    edge.presence.lin = T0 - 2_000;
    edge.presence.mac = T0 - 500;
    const lin = edge.engine("lin");
    const mac = edge.engine("mac");
    const backend = boot(edge);
    keepAlive(backend.workspace);
    backend.setHomeEngine("mac");
    const session = backend.session("c2");
    keepAlive(session.transcript);
    await edge.run(100);
    expect(backend.connection.get().home).toMatchObject({ deviceId: "mac", pinned: true });
    expect(lin.last("WatchDocMessages").params).toEqual({ chatId: "c2", openingTail: true, knownParts: ["hiveProposal"] });
    expect(mac.of("WatchDocMessages").length).toBe(0);
    expect(backend.connection.get().links.get("lin")).toBe("connected");

    // The host goes away: the stream moves to the home engine, and what was loaded stays.
    lin.last("WatchDocMessages").item({ reset: [user("m1", "hello")], contextUsage: null });
    await flush();
    edge.engines.delete("lin");
    for (const socket of edge.deviceSockets("lin")) socket.relay("host_closed");
    await edge.run(100);
    expect(backend.workspace.get().deviceById.get("lin")?.presence).toBe("offline");
    expect(session.transcript.get()).toMatchObject({ phase: "ready", hostPresence: "offline", hostOffline: true });
    expect(session.transcript.get().entries.length).toBe(1);
    expect(mac.last("WatchDocMessages").params).toEqual({ chatId: "c2", openingTail: true, knownParts: ["hiveProposal"] });

    // With direct links off everything rides the home engine, host-only calls with a target.
    const viaHome = boot(edge, { directHostLinks: false });
    edge.engines.set("lin", lin);
    keepAlive(viaHome.workspace);
    viaHome.setHomeEngine("mac");
    await edge.run(100);
    mac.on("GetChatCheckout", (c) => c.ok({ kind: "project", path: "/srv/app", branch: "main", dirty: false, diffStat: { files: 0, insertions: 0, deletions: 0 } }));
    await viaHome.session("c2").getCheckout();
    expect(mac.last("GetChatCheckout").params).toEqual({ chatId: "c2", targetDeviceId: "lin" });
    viaHome.dispose();
    backend.dispose();
  });

  test("start after dispose dials again and a subscribed transcript picks its stream back up", async () => {
    const { edge, mac, backend, session } = await open();
    mac.last("WatchDocMessages").item({ reset: [user("m1", "hello")], contextUsage: null });
    await flush();
    const socketsBefore = edge.sockets.length;
    const watchesBefore = mac.of("WatchDocMessages").length;

    backend.dispose();
    expect(edge.sockets.every((s) => s.closedByClient)).toBe(true);
    expect(backend.workspace.get().loaded).toBe(false);
    backend.start();
    await edge.run(200);
    expect(edge.sockets.length).toBe(socketsBefore + 2); // a new registry socket and a new link
    expect(backend.workspace.get().byId.has("c1")).toBe(true);
    expect(backend.connection.get().home.status).toBe("connected");
    expect(mac.of("WatchDocMessages").length).toBe(watchesBefore + 1);
    expect(session.transcript.get().entries.length).toBe(1); // kept while the new stream loads
    mac.last("WatchDocMessages").item({ reset: [user("m1", "hello"), assistant("m2", "again", "complete")], contextUsage: null });
    await flush();
    expect(session.transcript.get().entries.length).toBe(2);
    backend.dispose();
  });
});

describe("LiveBackend: new sessions, mutations, files, Cloud", () => {
  async function ready() {
    const edge = oneDesktop();
    const mac = edge.engine("mac");
    mac.on("Mutate", (c) => c.ok({ ok: true }));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);
    return { edge, mac, backend };
  }

  test("a new session in a new worktree: createChat, then the run carries the worktree spec", async () => {
    const { edge, mac, backend } = await ready();
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-1" }));
    const steps: string[] = [];
    const result = await backend.createSession({ prompt: "Start here", config: MOCK, target: { kind: "project", spaceId: "sp1", checkout: { kind: "newWorktree", base: "main" } }, onProgress: (e) => steps.push(`${e.step}${e.done ? " done" : ""}`) });
    expect(result.deviceId).toBe("mac");
    expect(steps).toEqual(["agent", "agent done"]);
    expect(mac.last("Mutate").params).toEqual({ op: "createChat", chatId: result.chatId, config: MOCK, spaceId: "sp1", branch: "main" });
    const run = mac.last("QueueCommand").params as { chatId: string; command: { kind: string; messageId: string; request: Record<string, unknown> } };
    expect(run.chatId).toBe(result.chatId);
    expect(run.command.request).toEqual({ prompt: "Start here", harness: "mock", model: null, reasoning: null, modelOptions: {}, cwd: "/work/app", sandbox: "workspace-write", autoApprove: false, resume: null, worktree: { repoPath: "/work/app", base: "main", spaceId: "sp1" } });

    // In the workspace at once, with the first message as an optimistic entry on an empty, ready transcript.
    const view = backend.workspace.get().byId.get(result.chatId);
    expect(view).toMatchObject({ deviceId: "mac", projectName: "app", sendState: "pending", indicator: "working" });
    const session = backend.session(result.chatId);
    keepAlive(session.transcript);
    expect(session.transcript.get()).toMatchObject({ phase: "ready", pendingSends: [{ messageId: run.command.messageId, state: "sending" }] });
    expect(session.transcript.get().entries.map((e) => e.id)).toEqual([run.command.messageId]);
    await edge.run(10);
    backend.dispose();
  });

  test("a new session with no project gets a scratch folder; one whose first send fails leaves nothing behind", async () => {
    const { edge, mac, backend } = await ready();
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-1" }));
    const ok = await backend.createSession({ prompt: "No project", config: MOCK, target: { kind: "none", deviceId: "mac" }, chatId: "0b5f9a1e-7c2d-4e8a-9f10-3a4b5c6d7e8f" });
    expect(ok.chatId).toBe("0b5f9a1e-7c2d-4e8a-9f10-3a4b5c6d7e8f");
    const cwd = `~/.halterio/scratch/${new Date(T0).toISOString().slice(0, 10)}-5c6d7e8f`;
    expect(mac.last("Mutate").params).toEqual({ op: "createChat", chatId: ok.chatId, config: MOCK, deviceId: "mac", cwd });
    expect(mac.last("QueueCommand").params).toMatchObject({ command: { request: { cwd } } });

    mac.on("QueueCommand", (c) => c.err("transport: no reply from device mac for QueueCommand within 30s"));
    const error = await rejection(backend.createSession({ prompt: "Will fail", config: MOCK, target: { kind: "project", spaceId: "sp1", checkout: { kind: "current", branch: "main" } }, chatId: "doomed" }));
    expect(error.code).toBe("timeout");
    expect(error.message).toBe("Couldn’t start the session because it took too long. Try again.");
    await edge.run(10);
    expect(mac.last("Mutate").params).toEqual({ op: "deleteChat", chatId: "doomed" });
    expect(backend.workspace.get().byId.has("doomed")).toBe(false);
    expect(backend.session("doomed").transcript.get().pendingSends).toEqual([]);
    expect((await rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "project", spaceId: "nope", checkout: { kind: "current" } } }))).code).toBe("notFound");
    backend.dispose();
  });

  test("a new session on Cloud: the home engine places it and the run goes to the computer it names", async () => {
    const { mac, backend } = await ready();
    mac.on("Mutate", (c) => c.ok({ ok: true, deviceId: "cloud-7", cwd: "/home/user/app", spaceId: "sp-cloud", worktree: { repoPath: "/home/user/app", base: "main", spaceId: "sp-cloud" } }));
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-1" }));
    const steps: string[] = [];
    const result = await backend.createSession({ prompt: "On Cloud", config: MOCK, target: { kind: "cloud", spaceId: "sp1", branch: "main" }, onProgress: (e) => steps.push(`${e.step}${e.done ? " done" : ""}`) });
    expect(result.deviceId).toBe("cloud-7");
    expect(steps).toEqual(["computer", "computer done", "clone", "clone done", "agent", "agent done"]);
    expect(mac.last("Mutate").params).toEqual({ op: "createChat", chatId: result.chatId, config: MOCK, spaceId: "sp1", branch: "main", cloud: true });
    expect(mac.last("QueueCommand").params).toMatchObject({
      chatId: result.chatId,
      targetDeviceId: "cloud-7",
      command: { kind: "run", request: { cwd: "/home/user/app", worktree: { repoPath: "/home/user/app", base: "main", spaceId: "sp-cloud" } } },
    });
    expect(backend.workspace.get().byId.get(result.chatId)).toMatchObject({ deviceId: "cloud-7", onCloud: true });

    mac.on("Mutate", (c) => c.err("You don't have a Cloud computer yet. Add one in Settings → Cloud, then start the chat again."));
    const error = await rejection(backend.createSession({ prompt: "x", config: MOCK, target: { kind: "cloud" } }));
    expect(error.code).toBe("rejected");
    expect(error.message).toBe("You don’t have a Cloud computer yet. Add one in Settings → Cloud, then start the chat again.");
    backend.dispose();
  });

  test("mutations are the home engine's Mutate ops", async () => {
    const { mac, backend } = await ready();
    const cases: [() => Promise<unknown>, Record<string, unknown>][] = [
      [() => backend.renameSession("c1", "New title"), { op: "renameChat", chatId: "c1", title: "New title" }],
      [() => backend.setSnooze("c1", T0 + 60_000), { op: "setChatSnooze", chatId: "c1", until: T0 + 60_000 }],
      [() => backend.setSnooze("c1", null), { op: "setChatSnooze", chatId: "c1" }],
      [() => backend.setSessionConfig("c1", MOCK), { op: "setChatConfig", chatId: "c1", config: MOCK }],
      [() => backend.setPinned("c1", true), { op: "changeSidebarPin", change: { action: "pin", sessionId: "c1" } }],
      [() => backend.setPinned("c1", false), { op: "changeSidebarPin", change: { action: "unpin", sessionId: "c1" } }],
      [() => backend.deleteSession("c1"), { op: "deleteChat", chatId: "c1" }],
      [() => backend.renameProject("sp1", "  "), { op: "renameSpace", spaceId: "sp1", name: null }],
      [() => backend.removeProject("sp1"), { op: "deleteSpace", spaceId: "sp1" }],
      [() => backend.renameComputer("mac", " Desk "), { op: "renameDevice", deviceId: "mac", name: "Desk" }],
      [() => backend.forgetComputer("phone"), { op: "removeDevice", deviceId: "phone" }],
      [
        () => backend.dismissContinuation("c1", { chatId: "c9", deviceId: "box", deviceName: "Studio", title: "Fix login", at: T0 }),
        { op: "setChatContinuedTo", chatId: "c1", to: { chatId: "c9", deviceId: "box", deviceName: "Studio", title: "Fix login", at: new Date(T0).toISOString(), dismissedAt: expect.stringMatching(/^\d{4}-\d\d-\d\dT[\d:.]+Z$/) } },
      ],
      [() => backend.setSettled("c1", true), { op: "setChatArchived", chatId: "c1", archived: true }],
    ];
    for (const [call, params] of cases) {
      await call();
      expect(mac.last("Mutate").params).toEqual(params);
    }
    const project = await backend.createProject({ deviceId: "mac", path: "/work/new", gitDetected: true });
    expect(mac.last("Mutate").params).toEqual({ op: "createSpace", spaceId: project.spaceId, deviceId: "mac", path: "/work/new", name: null, gitDetected: true });

    mac.on("Mutate", (c) => c.err("workspace: registry write failed: Os { code: 13 }"));
    const error = await rejection(backend.renameSession("c1", "x"));
    expect(error.message).toBe("Couldn’t rename the session. Try again."); // raw text is never shown
    expect(error.raw).toContain("registry write failed");
    backend.dispose();
  });

  test("images: chunked upload with a commit, chunked download", async () => {
    const { mac, backend } = await ready();
    const chunks: { seq: number; length: number }[] = [];
    mac.on("UploadChunk", (c) => {
      chunks.push({ seq: c.params.seq as number, length: (c.params.data as string).length });
      c.ok({ ok: true });
    });
    mac.on("UploadCommit", (c) => c.ok({ path: `/uploads/${String(c.params.uploadId).slice(0, 8)}-${String(c.params.fileName)}` }));
    const bytes = new Uint8Array(UPLOAD_CHUNK_BYTES * 2 + 10).map((_, i) => i % 251);
    const { path } = await backend.uploadImage("mac", new Blob([bytes]), "shot.png");
    expect(path).toMatch(/^\/uploads\/[0-9a-f]{8}-shot\.png$/);
    expect(chunks.sort((x, y) => x.seq - y.seq)).toEqual([
      { seq: 0, length: 680_000 },
      { seq: 1, length: 680_000 },
      { seq: 2, length: 16 },
    ]);
    expect(new Set(mac.of("UploadChunk").map((c) => c.params.uploadId)).size).toBe(1);
    expect((await rejection(backend.uploadImage("mac", new Blob([new Uint8Array(32 * 1024 * 1024 - 1)]), "big.zip"))).message).toBe("Couldn’t attach the file. The file is larger than 32 MB.");
    // Any type of file goes, and goes under its own name.
    const { path: notes } = await backend.uploadImage("mac", new Blob(["# Notes\n"], { type: "text/markdown" }), "notes.md");
    expect(notes).toMatch(/^\/uploads\/[0-9a-f]{8}-notes\.md$/);
    expect(mac.of("UploadCommit").at(-1)?.params.fileName).toBe("notes.md");
    expect(atob(String(mac.of("UploadChunk").at(-1)?.params.data))).toBe("# Notes\n");

    mac.on("ReadAttachmentChunk", (c) => (c.params.offset === 0 ? c.ok({ name: "a.png", mimeType: "image/png", data: btoa("abc"), nextOffset: 3, done: false }) : c.ok({ name: "a.png", mimeType: "image/png", data: btoa("de"), nextOffset: 5, done: true })));
    const blob = await backend.readAttachment("mac", "/uploads/a.png");
    expect(blob.type).toBe("image/png");
    expect(await blob.text()).toBe("abcde");
    expect(mac.of("ReadAttachmentChunk").map((c) => c.params)).toEqual([
      { path: "/uploads/a.png", offset: 0 },
      { path: "/uploads/a.png", offset: 3 },
    ]);
    backend.dispose();
  });

  test("catalog and Cloud stores load on first use and report failures as sentences", async () => {
    const { edge, mac, backend } = await ready();
    const catalog = backend.catalog("mac");
    expect(backend.catalog("mac")).toBe(catalog);
    keepAlive(catalog.agents);
    await edge.run(10);
    // The readiness probe already asked: no second ListHarnesses.
    expect(catalog.agents.get()).toMatchObject({ status: "ready", data: [{ id: "mock" }] });
    expect(mac.of("ListHarnesses").length).toBe(1);

    mac.on("ListModels", (c) => c.ok([{ id: "mock-1", label: "Mock 1" }]));
    const models = catalog.models("mock");
    expect(catalog.models("mock")).toBe(models);
    keepAlive(models);
    await edge.run(10);
    expect(models.get().data).toEqual([{ id: "mock-1", label: "Mock 1", reasoningLevels: [], options: [] }]);
    await catalog.refreshModels("mock");
    expect(mac.last("ListModels").params).toEqual({ harness: "mock", force: true });

    mac.on("CloudComputers", (c) => c.ok({ computers: [{ id: "cc-1", name: "Cloud computer", state: "starting", machine: "default", createdAt: T0 }], limit: 1, machines: [], available: true }));
    keepAlive(backend.cloud.computers);
    await edge.run(10);
    expect(backend.cloud.computers.get()).toMatchObject({ status: "ready", data: { limit: 1, computers: [{ id: "cc-1" }] } });
    // A computer in a transitional state is polled.
    const before = mac.of("CloudComputers").length;
    await edge.run(3_100);
    expect(mac.of("CloudComputers").length).toBe(before + 1);
    mac.on("CloudComputerStart", (c) => c.ok({ ok: true }));
    await backend.cloud.startComputer("cc-1");
    expect(mac.last("CloudComputerStart").params).toEqual({ id: "cc-1" });
    backend.dispose();
  });

  test("with no computer online Cloud goes to the edge; Connect still needs an engine", async () => {
    const edge = new FakeEdge();
    edge.rows = [device("mac", "Studio"), device("cloud-1", "Cloud computer", { platform: "linux" })];
    edge.presence = { mac: T0 - 3_600_000, "cloud-1": T0 - 3_600_000 };
    const asked: string[] = [];
    let state = "stopped";
    const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
    const fetch = (async (input: string, init: RequestInit = {}) => {
      const method = init.method ?? "GET";
      asked.push(`${method} ${input} ${(init.headers as Record<string, string>).authorization ?? ""}`.trim());
      if (input === "http://edge/cloud/org/computers" && method === "GET") return reply(200, { computers: state === "gone" ? [] : [{ id: "cc-1", name: "Cloud computer", state, machine: "default", createdAt: T0, deviceId: "cloud-1" }], limit: 1, machines: [] });
      if (input === "http://edge/cloud/org/computers/cc-1" && method === "DELETE") {
        state = "gone";
        return reply(200, { id: "cc-1", state: "deleting" });
      }
      if (input === "http://edge/cloud/org/computers/cc-1/start") {
        state = "starting";
        return reply(200, { id: "cc-1", state });
      }
      if (input === "http://edge/cloud/org/providers" || input === "http://edge/cloud/org/providers/sprites") return reply(200, { providers: [{ id: "sprites", name: "Fly.io Sprites", uses: ["computers"], connect: ["key"], about: "" }], connections: method === "PUT" ? [{ id: "cx-1", provider: "sprites", account: "a", kind: "key", status: "connected" }] : [], defaults: {} });
      return reply(404, { error: "not_found" });
    }) as unknown as typeof globalThis.fetch;
    const backend = boot(edge, { fetch });
    keepAlive(backend.workspace);
    keepAlive(backend.cloud.computers);
    keepAlive(backend.cloud.providers);
    await edge.run(100);
    expect(backend.connection.get().home.deviceId).toBeNull();

    await backend.cloud.refresh();
    expect(backend.cloud.computers.get()).toMatchObject({ status: "ready", data: { available: true, limit: 1, computers: [{ id: "cc-1", state: "stopped" }] } });
    // The list names the Cloud computer's device, so the workspace knows it without an engine.
    expect(backend.workspace.get().deviceById.get("cloud-1")?.isCloud).toBe(true);
    expect(backend.workspace.get().deviceById.get("mac")?.isCloud).toBe(false);
    expect(backend.cloud.providers.get()).toMatchObject({ status: "ready", data: { available: true, connections: [] } });
    // Connecting a cloud provider needs no computer online.
    await backend.cloud.connectProvider("sprites", "k");
    expect(backend.cloud.providers.get().data?.connections).toMatchObject([{ id: "cx-1", provider: "sprites" }]);

    await backend.cloud.startComputer("cc-1");
    expect(asked).toContain("POST http://edge/cloud/org/computers/cc-1/start Bearer user@org");
    await edge.run(10);
    expect(backend.cloud.computers.get().data?.computers[0]?.state).toBe("starting");

    const before = asked.length;
    expect((await rejection(backend.cloud.connectComputer("cc-1"))).code).toBe("noComputer");
    await backend.cloud.removeComputer("cc-1");
    expect(asked.slice(before).filter((a) => !a.startsWith("GET "))).toEqual(["DELETE http://edge/cloud/org/computers/cc-1 Bearer user@org"]);
    // Gone from the list: the provider's row, which counts it, is read again at once.
    await edge.run(10);
    expect(backend.cloud.computers.get().data?.computers).toEqual([]);
    expect(asked.slice(before)).toContain("GET http://edge/cloud/org/providers Bearer user@org");
    backend.dispose();
  });

  test("with a computer online Cloud computers go through its engine; the cloud providers never do", async () => {
    const edge = oneDesktop();
    const mac = edge.engine("mac");
    const asked: string[] = [];
    const fetch = (async (input: string) => {
      asked.push(String(input));
      return new Response("{}", { status: 500 });
    }) as unknown as typeof globalThis.fetch;
    const backend = boot(edge, { fetch });
    keepAlive(backend.workspace);
    await edge.run(100);
    mac.on("CloudComputers", (c) => c.ok({ computers: [{ id: "cc-1", name: "Cloud computer", state: "ready", machine: "default", createdAt: T0 }], limit: 1, machines: [], available: true }));
    mac.on("CloudComputerStop", (c) => c.ok({ ok: true }));
    keepAlive(backend.cloud.computers);
    await edge.run(10);
    expect(backend.cloud.computers.get()).toMatchObject({ status: "ready", data: { computers: [{ id: "cc-1" }] } });
    await backend.cloud.stopComputer("cc-1");
    expect(mac.last("CloudComputerStop").params).toEqual({ id: "cc-1" });
    // The edge's `use` through the engine; an engine from before it drops it, which changes nothing.
    expect(backend.cloud.use.get()).toBeUndefined();
    const withUse = { computers: [], limit: 1000, machines: [], available: true, use: { maxRunning: 5, running: 2 } };
    mac.on("CloudComputers", (c) => c.ok(withUse));
    await backend.cloud.refresh();
    expect(backend.cloud.use.get()).toMatchObject({ maxRunning: 5, running: 2 });
    mac.on("CloudComputers", (c) => c.ok({ ...withUse, use: undefined }));
    await backend.cloud.refresh();
    expect(backend.cloud.use.get()).toMatchObject({ maxRunning: 5 });
    asked.length = 0;
    // A refusal from the engine is the answer: it isn't asked again of the edge.
    mac.on("CloudComputerStart", (c) => c.err("Boat has paused starts in this account."));
    expect((await rejection(backend.cloud.startComputer("cc-1"))).message).toContain("paused starts");
    expect(asked.filter((u) => u.includes("/cloud/"))).toEqual([]);
    // An older engine would drop the choice of provider: that add goes to the edge.
    await rejection(backend.cloud.addComputer("default", "sprites"));
    await rejection(backend.cloud.connectProvider("boat", "k"));
    expect(asked.filter((u) => u.includes("/cloud/"))).toEqual(["http://edge/cloud/org/computers", "http://edge/cloud/org/providers/boat"]);
    backend.dispose();
  });

  test("an engine that doesn't let a browser add, update or delete one: the edge does it", async () => {
    const edge = oneDesktop();
    const mac = edge.engine("mac");
    const asked: string[] = [];
    const fetch = (async (input: string, init?: RequestInit) => {
      if (String(input).includes("/cloud/")) asked.push(`${init?.method} ${String(input)}`);
      return new Response("{}", { status: 200 });
    }) as unknown as typeof globalThis.fetch;
    const backend = boot(edge, { fetch });
    keepAlive(backend.workspace);
    await edge.run(100);
    // crates/remote/src/policy.rs: these are the host's own, whatever scopes a device has.
    for (const method of ["CloudComputerAdd", "CloudComputerUpdate", "CloudComputerDelete"]) mac.on(method, (c) => c.err(`${method} is not available to paired devices`));
    await backend.cloud.addComputer("default");
    await backend.cloud.updateComputer("cc-1");
    await backend.cloud.removeComputer("cc-1");
    expect(asked).toEqual(["POST http://edge/cloud/org/computers", "POST http://edge/cloud/org/computers/cc-1/update", "DELETE http://edge/cloud/org/computers/cc-1"]);
    backend.dispose();
  });
});
