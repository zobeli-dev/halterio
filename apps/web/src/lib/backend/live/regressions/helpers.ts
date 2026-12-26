// Copied from apps/web/src/lib/backend/live/live.test.ts (FakeEdge, FakeEngine, boot, fixtures), exported for review tests.
import type { ChatConfig } from "../../../model/types";
import { decodeFrame, decodeText, KIND_ECHO, KIND_RPC } from "../../../protocol/frame";
import type { KeyValueStorage } from "../../../protocol/ids";
import { mergeOp, type RegistryOp, type RegistryRow } from "../../../protocol/registry-replica";
import { FakeClock, FakeSocket, flush } from "../../../protocol/testing";
import { staticTokenSource } from "../../../protocol/token";
import { BackendError, type Backend } from "../../../backend/backend";
import { createLiveBackend } from "../../../backend/live/index";
export { FakeClock, FakeSocket, flush };
export const T0 = 1_800_000_000_000;
export const CAPS = ["composer-references-v1", "message-queue-v1", "message-queue-actions-v1", "message-queue-attachments-v1", "projectless-scratch-v1"];
export const MOCK: ChatConfig = { harness: "mock", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };
export const HARNESSES = [{ id: "mock", name: "Mock", supportsSteering: true, steeringMode: "step-boundary", reasoningLevels: ["medium"], installed: true, enabled: true }];

export function row(kind: string, id: string, fields: Record<string, unknown>, seq = 1): RegistryRow {
  const all = { id, ...fields };
  return { kind, id, seq, deleted: false, fields: all as RegistryRow["fields"], clocks: Object.fromEntries(Object.keys(all).map((k) => [k, `${String(T0 - 5_000).padStart(13, "0")}-000000-host`])) };
}

export const device = (id: string, name: string, extra: Record<string, unknown> = {}) => row("devices", id, { name, platform: "macos", capabilities: CAPS, createdAt: T0 - 9e6, lastSeenAt: T0 - 9e6, version: "0.5.0", ...extra });
export const space = (id: string, deviceId: string, path: string) => row("spaces", id, { deviceId, path, gitDetected: true, createdAt: T0 - 8e6 });
export const chat = (id: string, deviceId: string, extra: Record<string, unknown> = {}) =>
  row("chats", id, { deviceId, archived: false, cwd: "/work/app", config: MOCK, createdAt: T0 - 7e6, lastMessageAt: T0 - 6e6, lastSeenAt: T0 - 1e6, title: `Session ${id}`, ...extra });

export interface Call {
  id: number;
  method: string;
  params: Record<string, unknown>;
  ok(value: unknown): void;
  err(message: string): void;
  item(value: unknown): void;
  done(): void;
  cancelled: boolean;
}

export type Handler = (call: Call) => void;

export class FakeEngine {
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

export class FakeEdge {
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

export function memoryStorage(): KeyValueStorage {
  const map = new Map<string, string>();
  return { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v), removeItem: (k) => void map.delete(k) };
}

export function boot(edge: FakeEdge, options: { directHostLinks?: boolean } = {}): Backend {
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
export function oneDesktop(): FakeEdge {
  const edge = new FakeEdge();
  edge.rows = [device("mac", "Studio"), device("phone", "Phone", { platform: "ios" }), space("sp1", "mac", "/work/app"), chat("c1", "mac", { spaceId: "sp1" })];
  edge.presence = { mac: T0 - 1_000 };
  edge.engine("mac").devices = [{ id: "mac", name: "Studio", platform: "macos", capabilities: CAPS, lastSeenAt: new Date(T0).toISOString() }];
  return edge;
}

export const keepAlive = <T>(store: { subscribe(l: () => void): () => void; get(): T }) => store.subscribe(() => {});
export const rejection = (p: Promise<unknown>): Promise<BackendError> =>
  p.then(
    () => {
      throw new Error("expected a rejection");
    },
    (e: unknown) => e as BackendError,
  );

/** A real engine re-emits WatchDevices at least every 15 s; the copied FakeEngine emits once, so its link drops after 45 s. */
export function steadyCanary(edge: FakeEdge, deviceId: string): FakeEngine {
  const engine = edge.engine(deviceId);
  engine.on("WatchDevices", (c) => {
    const tick = () => {
      if (c.cancelled) return;
      c.item(engine.devices);
      edge.clock.setTimeout(tick, 10_000);
    };
    tick();
  });
  return engine;
}
