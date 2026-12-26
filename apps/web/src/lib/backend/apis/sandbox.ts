// Cloud sandboxes' calls (docs/design/cloud-sandboxes.md §10): a session's sandbox on its
// host engine (runs, output, stop, held changes, release), a computer's sandbox switches,
// and the account's sandboxes (list, start, stop, delete).
//
// Where each goes (§10.1):
//   - A session's: its record's `hostDeviceId` (the session's computer), straight or
//     through the home engine with `targetDeviceId` (all forwardable).
//   - A computer's switches: that computer's engine.
//   - The account's: the edge (`/cloud/{org}/sandboxes`), through the app server's proxy.
//     The engine's `CloudSandboxes` / `…Start` / `…Stop` / `…Delete` are IPC only
//     (crates/remote/src/policy.rs `LocalOnly`), so the web app never asks an engine.
//
// Nothing here needs the sandbox itself to be awake: output comes from the host's mirror.

import type { ReadableStore } from "../../store";
import {
  parseChangedFile,
  parsePort,
  parseSessionSandbox,
  type ChangedFile,
  type PatchOutcome,
  type SandboxPort,
  type SessionSandbox,
} from "../../model/cloud-sandbox";
import type { MachineSize } from "../../model/types";
import type { BackendError } from "../errors";
import type { Loadable } from "../backend";

/** Action phrases ("Couldn’t …"). */
export const SANDBOX_ACTION = {
  runs: "load the sandbox’s runs",
  output: "load the run’s output",
  watch: "follow the run’s output",
  stopRun: "stop the run",
  apply: "apply the sandbox’s changes",
  drop: "drop the sandbox’s changes",
  stop: "stop the sandbox",
  delete: "delete the sandbox",
  start: "start the sandbox",
  list: "load your sandboxes",
  settings: "load the sandbox settings",
  setSettings: "change the sandbox settings",
} as const;

/** A run as the host keeps it (`SandboxRun`, §10.4). Newest first in lists. */
export interface SandboxRun {
  id: string;
  command: string;
  cwd: string;
  background: boolean;
  startedAt: number;
  endedAt?: number;
  exitCode?: number;
  timedOut: boolean;
  stopped: boolean;
  durationMs?: number;
  /** All of its output, in bytes. */
  outputBytes: number;
  /** The last 16 KB of its output. */
  tail: string;
  changedFiles: ChangedFile[];
  patch?: PatchOutcome;
  cores?: number;
  /** Why its changes weren't put in the folder (held, or skipped for a Read only session). */
  heldReason?: string;
  /** Held for safety: Apply refuses them. */
  heldForSafety: boolean;
  /** Files its changes made executable. */
  executables: string[];
  /** A blocking run left processes running; they were stopped with it. */
  stoppedLeftovers: boolean;
}

/** `CloudSandboxRuns`. */
export interface SandboxRuns {
  /** The sandbox asked about (without `sandbox`: the session's first; none: null). */
  sandbox: SessionSandbox | null;
  /** Hours it has been awake, freshly read from the edge; null when the host couldn't ask. */
  hoursUsed: number | null;
  runs: SandboxRun[];
  /** Asked without `sandbox`: the session's named sandboxes, as records without runs. */
  others: SessionSandbox[];
  /** How many sandboxes one session may have, when the host knows. */
  sessionLimit?: number;
}

/** `CloudSandboxOutput`: one page of a run's output. Offsets are bytes. */
export interface SandboxOutputPage {
  runId: string;
  /** Lossy UTF-8. */
  data: string;
  offset: number;
  nextOffset: number;
  /** Bytes there are now. */
  total: number;
  done: boolean;
  exitCode: number | null;
  live: boolean;
}

export interface SandboxWatchHandlers {
  /** A stream is starting (the first, or again after the link dropped). */
  onOpen?(): void;
  /**
   * Output from byte `offset`; the next starts at `nextOffset` (bytes, the host's own
   * count; absent from an older host, which leaves it to the caller to count).
   */
  onOutput(offset: number, data: string, nextOffset?: number): void;
  /** The run ended (or had ended): its record. The stream is over. */
  onEnd(run: SandboxRun | undefined): void;
  /** The stream stopped. `willRetry`: it comes back from `offset()` when the computer can be reached. */
  onDown?(error: BackendError, willRetry: boolean): void;
}

/** A computer's sandbox switches (`GetCloudSandboxSettings`). */
export interface SandboxSettings {
  /** Off: no session on that computer gets sandboxes. */
  enabled: boolean;
  /** Sessions on the person's own computer get them. A Cloud computer ignores it. */
  localSessions: boolean;
}

/** One of the account's sandboxes as the edge lists it (`SandboxView`, §10.5). */
export interface AccountSandbox {
  id: string;
  sessionId: string;
  sessionTitle?: string;
  /** Set for a sandbox its session added beside its first one. */
  name?: string;
  hostDeviceId: string;
  hostName?: string;
  /** The edge's: provisioning, ready, stopping, stopped, starting, deleting, error. */
  state: string;
  machine: string;
  size: MachineSize;
  clamped: boolean;
  createdAt: number;
  error?: string;
  failedAction?: string;
  awakeSince?: number;
  stoppedAt?: number;
  /** Seconds it has been awake. */
  seconds: number;
  /** The cloud provider it runs at. Absent from an older edge. */
  provider?: string;
  run?: { id: string; command: string; startedAt: number; endedAt?: number; exitCode?: number };
  ports: SandboxPort[];
}

/** The account's sandboxes (`GET /cloud/{org}/sandboxes`). */
export interface AccountSandboxes {
  sandboxes: AccountSandbox[];
  /** How many may run at once, on an edge from before `use` (CloudApi.use). */
  limit: number;
  /** How many run now (`provisioning`, `starting`, `ready`). */
  running: number;
  /** The same for one session, stopped ones counted. 0: an edge from before several per session (one each). */
  sessionLimit: number;
  machines: MachineSize[];
  gpu: boolean;
  /** False: no cloud provider for sandboxes, or an edge without them. Show nothing. */
  available: boolean;
  /** Beside `available: false`: no cloud provider is connected and no machine is left, so a sandbox a session still knows is gone. */
  nothingLeft?: boolean;
}

export const NO_SANDBOXES: AccountSandboxes = { sandboxes: [], limit: 0, running: 0, sessionLimit: 0, machines: [], gpu: false, available: false };

/**
 * A session has a first sandbox and may add more by name (§3, "Several sandboxes"). The
 * calls below that take `sandbox` (its name; undefined: the session's first) act on that
 * one; the ones that name a run find it in whichever sandbox ran it, and pass `sandbox`
 * along only so the host needn't look.
 */
export interface SandboxApi {
  /**
   * One of the session's sandboxes, fresh from the edge, and its last 20 runs, newest
   * first. RPC: `CloudSandboxRuns {chatId, sandbox?}` (the record's host).
   */
  runs(chatId: string, sandbox?: string): Promise<SandboxRuns>;
  /**
   * A page of a run's output, from the host's mirror: from byte `at`, or its last `limit`
   * bytes (`"end"`; the page's `offset` says where they start). An older host that reads
   * from 0 instead is asked again from the end. RPC: `CloudSandboxOutput {chatId, runId,
   * offset, limit, fromEnd}` (host).
   */
  output(chatId: string, runId: string, at: number | "end", limit?: number, sandbox?: string): Promise<SandboxOutputPage>;
  /**
   * A run's output from `offset()`, live, then its end. After a dropped link it resumes
   * from the last item's `nextOffset` (the host's byte count), else from `offset()`. RPC:
   * `WatchCloudSandboxRun {chatId, runId, offset}` (host, a stream).
   */
  watchRun(chatId: string, runId: string, offset: () => number, handlers: SandboxWatchHandlers, sandbox?: string): { stop(): void };
  /** Stop a run's whole process group. RPC: `CloudSandboxStopRun {chatId, runId}` (host). */
  stopRun(chatId: string, runId: string, sandbox?: string): Promise<SandboxRun>;
  /** Apply or drop a sandbox's held changes. RPC: `CloudSandboxPatch {chatId, sandbox?, action}` (host). */
  patch(chatId: string, action: "apply" | "drop", sandbox?: string): Promise<{ applied: boolean; files: ChangedFile[] }>;
  /**
   * Stop a sandbox now (it wakes on the next run), or delete it. The answer is the session's
   * record after (null once its last sandbox was deleted). RPC: `CloudSandboxRelease {chatId,
   * sandbox?, delete}` (host).
   */
  release(chatId: string, options?: { delete?: boolean; sandbox?: string }): Promise<SessionSandbox | null>;

  /** RPC: `GetCloudSandboxSettings` on `deviceId`. */
  settings(deviceId: string): Promise<SandboxSettings>;
  /** RPC: `SetCloudSandboxSettings {enabled?, localSessions?}` on `deviceId` (scope admin). */
  setSettings(deviceId: string, patch: Partial<SandboxSettings>): Promise<SandboxSettings>;

  /**
   * The account's sandboxes, polled while subscribed: every 3 s while one is
   * transitional, else 30 s, and not while the page is hidden. An edge without the route
   * reads `available: false`. `GET /cloud/{org}/sandboxes` (edge).
   */
  readonly list: ReadableStore<Loadable<AccountSandboxes>>;
  refresh(): Promise<void>;
  /** `POST /cloud/{org}/sandboxes/{id}/start` (edge). Works while the host sleeps. */
  start(id: string): Promise<void>;
  /** `POST /cloud/{org}/sandboxes/{id}/stop` (edge). */
  stop(id: string): Promise<void>;
  /** `DELETE /cloud/{org}/sandboxes/{id}` (edge). */
  remove(id: string): Promise<void>;
}

// ───────────────────────────── edge states ─────────────────────────────

const EDGE_TRANSITIONAL = new Set(["provisioning", "starting", "stopping", "deleting"]);
/** A lifecycle runs at the edge: poll at the busy rate. */
export const edgeSandboxBusy = (state: string): boolean => EDGE_TRANSITIONAL.has(state);

// ───────────────────────────── parsing ─────────────────────────────

type Fields = Record<string, unknown>;
const obj = (v: unknown): Fields | undefined => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Fields) : undefined);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const PATCHES = ["none", "applied", "held", "skipped"];

export function parseSandboxRun(raw: unknown): SandboxRun | undefined {
  const r = obj(raw);
  const id = str(r?.id);
  const startedAt = num(r?.startedAt);
  if (!r || id === undefined || startedAt === undefined) return undefined;
  const run: SandboxRun = {
    id,
    command: typeof r.command === "string" ? r.command : "",
    cwd: typeof r.cwd === "string" ? r.cwd : "",
    background: r.background === true,
    startedAt,
    timedOut: r.timedOut === true,
    stopped: r.stopped === true,
    outputBytes: Math.max(0, num(r.outputBytes) ?? 0),
    tail: typeof r.tail === "string" ? r.tail : "",
    changedFiles: arr(r.changedFiles).flatMap((f) => parseChangedFile(f) ?? []),
    heldForSafety: r.heldForSafety === true,
    executables: arr(r.executables).flatMap((x) => (typeof x === "string" && x.trim() !== "" ? [x] : [])),
    stoppedLeftovers: r.stoppedLeftovers === true,
  };
  const heldReason = typeof r.heldReason === "string" ? r.heldReason.trim() : "";
  if (heldReason !== "") run.heldReason = heldReason;
  const endedAt = num(r.endedAt);
  if (endedAt !== undefined) run.endedAt = endedAt;
  const exitCode = num(r.exitCode);
  if (exitCode !== undefined) run.exitCode = exitCode;
  const durationMs = num(r.durationMs);
  if (durationMs !== undefined && durationMs >= 0) run.durationMs = durationMs;
  if (PATCHES.includes(r.patch as string)) run.patch = r.patch as PatchOutcome;
  const cores = num(r.cores);
  if (cores !== undefined && cores > 0) run.cores = cores;
  return run;
}

/** `CloudSandboxRuns`' answer. The record inside it is the §10.2 object (with `sessionId`). */
export function parseSandboxRuns(raw: unknown, chatId: string): SandboxRuns {
  const r = obj(raw);
  const sandbox = parseSessionSandbox(chatId, obj(r?.sandbox));
  const hours = num(r?.hoursUsed);
  const sessionLimit = num(r?.sessionLimit);
  return {
    sandbox: sandbox ?? null,
    hoursUsed: hours !== undefined && hours >= 0 ? hours : null,
    runs: arr(r?.runs)
      .flatMap((x) => parseSandboxRun(x) ?? [])
      .sort((a, b) => b.startedAt - a.startedAt),
    others: arr(r?.others).flatMap((x) => {
      const other = parseSessionSandbox(chatId, x);
      return other?.name !== undefined ? [other] : [];
    }),
    ...(sessionLimit !== undefined && sessionLimit > 0 ? { sessionLimit: Math.floor(sessionLimit) } : {}),
  };
}

export function parseOutputPage(raw: unknown, runId: string, asked: number): SandboxOutputPage {
  const r = obj(raw);
  const offset = num(r?.offset) ?? asked;
  const data = typeof r?.data === "string" ? r.data : "";
  const exit = num(r?.exitCode);
  return {
    runId: str(r?.runId) ?? runId,
    data,
    offset,
    nextOffset: num(r?.nextOffset) ?? offset,
    total: num(r?.total) ?? num(r?.outputBytes) ?? 0,
    done: r?.done === true,
    exitCode: exit ?? null,
    live: r?.live === true,
  };
}

/** One `WatchCloudSandboxRun` item, or undefined when it isn't one. `nextOffset` only from hosts that send it. */
export function parseWatchItem(raw: unknown): { event: "output"; offset: number; data: string; nextOffset?: number } | { event: "end"; run: SandboxRun | undefined } | undefined {
  const r = obj(raw);
  if (r?.event === "output" && typeof r.data === "string") {
    const offset = num(r.offset) ?? 0;
    const next = num(r.nextOffset);
    return { event: "output", offset, data: r.data, ...(next !== undefined && next >= offset ? { nextOffset: next } : {}) };
  }
  if (r?.event === "end") return { event: "end", run: parseSandboxRun(r.run) };
  return undefined;
}

export function parseSettings(raw: unknown): SandboxSettings {
  const r = obj(raw);
  return { enabled: r?.enabled !== false, localSessions: r?.localSessions === true };
}

function parseSize(raw: unknown): MachineSize | undefined {
  const s = obj(raw);
  const id = str(s?.id);
  if (id === undefined) return undefined;
  return { id, vcpu: num(s?.vcpu) ?? 0, memoryGb: num(s?.memoryGb) ?? 0 };
}

export function parseAccountSandbox(raw: unknown): AccountSandbox | undefined {
  const v = obj(raw);
  const id = str(v?.id);
  const sessionId = str(v?.sessionId);
  if (!v || id === undefined || sessionId === undefined) return undefined;
  const machine = str(v.machine) ?? "default";
  const out: AccountSandbox = {
    id,
    sessionId,
    hostDeviceId: str(v.hostDeviceId) ?? "",
    state: str(v.state) ?? "error",
    machine,
    size: parseSize(v.size) ?? { id: machine, vcpu: 0, memoryGb: 0 },
    clamped: v.clamped === true,
    createdAt: num(v.createdAt) ?? 0,
    seconds: Math.max(0, num(v.seconds) ?? 0),
    ports: arr(v.ports).flatMap((p) => parsePort(p) ?? []),
  };
  const title = str(v.sessionTitle);
  if (title !== undefined) out.sessionTitle = title;
  const name = str(v.name);
  if (name !== undefined) out.name = name;
  const host = str(v.hostName);
  if (host !== undefined) out.hostName = host;
  const provider = str(v.provider);
  if (provider !== undefined) out.provider = provider;
  const error = str(v.error);
  if (error !== undefined) out.error = error;
  const failed = str(v.failedAction);
  if (failed !== undefined) out.failedAction = failed;
  const awake = num(v.awakeSince);
  if (awake !== undefined) out.awakeSince = awake;
  const stopped = num(v.stoppedAt);
  if (stopped !== undefined) out.stoppedAt = stopped;
  const run = obj(v.run);
  if (run && str(run.id) !== undefined && typeof run.command === "string" && num(run.startedAt) !== undefined) {
    out.run = { id: run.id as string, command: run.command, startedAt: run.startedAt as number };
    const endedAt = num(run.endedAt);
    if (endedAt !== undefined) out.run.endedAt = endedAt;
    const exit = num(run.exitCode);
    if (exit !== undefined) out.run.exitCode = exit;
  }
  return out;
}

/** The edge's `GET /cloud/{org}/sandboxes` (or the engine's `CloudSandboxList`). */
export function parseAccountSandboxes(raw: unknown): AccountSandboxes {
  const r = obj(raw);
  if (!r) return NO_SANDBOXES;
  return {
    sandboxes: arr(r.sandboxes).flatMap((s) => parseAccountSandbox(s) ?? []),
    limit: Math.max(0, num(r.limit) ?? 0),
    running: Math.max(0, num(r.running) ?? 0),
    sessionLimit: Math.max(0, Math.floor(num(r.sessionLimit) ?? 0)),
    machines: arr(r.machines).flatMap((m) => parseSize(m) ?? []),
    gpu: r.gpu === true,
    // The engine's answer says; the edge's route answering at all means it has them.
    available: r.available === undefined ? true : r.available === true,
  };
}
