// Cloud sandboxes (docs/design/cloud-sandboxes.md §10): a short-lived Cloud machine a
// session's agent runs builds, tests and servers on. Each session that has one has a
// synced `preferences` row, `cloud-sandbox:<chatId>`, written by the session's host on
// state changes. This module reads that row, words its states, and matches a transcript's
// `sandbox_run` calls to the record's runs (§10.6). Pure.
//
// The desktop's words (HC17 builds the same screens): "sandbox" in lowercase, sizes as
// "8 cores, 16 GB", hours as the Computers page reads them.

import { onTheWeb } from "./cloud-use";
import type { ToolCall } from "./types";

/** Prefix of the per-session `preferences` rows (crates/proto/src/cloud_sandbox.rs `ROW_PREFIX`). */
export const SANDBOX_ROW_PREFIX = "cloud-sandbox:";

/** §10.3. `unknown` is a state a newer host wrote: it reads neutrally. */
export type SandboxState = "creating" | "starting" | "syncing" | "running" | "idle" | "stopping" | "stopped" | "error" | "deleted" | "unknown";
const STATES: readonly SandboxState[] = ["creating", "starting", "syncing", "running", "idle", "stopping", "stopped", "error", "deleted"];

/** What became of a run's changes to the session's files (§10.6). */
export type PatchOutcome = "none" | "applied" | "held" | "skipped";
const PATCHES: readonly PatchOutcome[] = ["none", "applied", "held", "skipped"];

/** One changed file. `change`: added, modified, deleted, or mode (the executable bit). */
export interface ChangedFile {
  path: string;
  change: string;
  binary: boolean;
}

/** A run as the record carries it (`SandboxRunSummary`). */
export interface SandboxRunSummary {
  id: string;
  /** Cut at 500 characters. */
  command: string;
  background: boolean;
  startedAt: number;
  /** Missing: still running. */
  endedAt?: number;
  /** Missing when stopped, timed out or running. */
  exitCode?: number;
  timedOut: boolean;
  stopped: boolean;
  durationMs?: number;
  /** A count. */
  changedFiles: number;
  patch?: PatchOutcome;
  /** Its size when it ran. */
  cores?: number;
  /**
   * Why its changes weren't put in the session's folder, in the host's plain words: held,
   * or skipped for a Read only session. Absent on hosts older than the review's fixes.
   */
  heldReason?: string;
  /** Held for safety: Apply refuses its changes; only Drop is offered. */
  heldForSafety: boolean;
}

export interface SandboxPort {
  port: number;
  url: string;
}

/** Changes not applied: the run `runId` says why (`heldReason`, `heldForSafety`). */
export interface HeldPatch {
  runId: string;
  /** The host's own reading of the patch. */
  files: ChangedFile[];
  at: number;
  /** Files beyond `files`: a long record doesn't list them all. */
  moreFiles?: number;
}

/** One session's sandbox, as its row says (§10.2). */
export interface SessionSandbox {
  sessionId: string;
  /** The edge's id; missing while the first one is asked for. */
  sandboxId?: string;
  /** The engine that owns it: the host RPCs go there. */
  hostDeviceId: string;
  state: SandboxState;
  /** The row's own word, for a state this build doesn't know. */
  rawState: string;
  /** One line: progress, or what failed. */
  message?: string;
  machine?: string;
  cores?: number;
  memoryGb?: number;
  /** The run going now (a blocking one first), else the last one. */
  run?: SandboxRunSummary;
  /** The last 10, newest first. */
  runs: SandboxRunSummary[];
  /** Background runs still going. */
  liveRuns: number;
  ports: SandboxPort[];
  /** Seconds it has been awake, as the edge counted them. */
  seconds: number;
  heldPatch?: HeldPatch;
  updatedAt: number;
  /**
   * The name of a sandbox the session's agent added beside its first (§3, "Several
   * sandboxes"); absent for the first. The top of a record is the session's first, or, when
   * it has none, its oldest named one (with its name).
   */
  name?: string;
  /** The session's other sandboxes, oldest first, each with its `name`; never nested further. Absent with one. */
  others?: SessionSandbox[];
  /** Sandboxes beyond `others`, and how many of those are at work: a record lists what fits it. */
  moreSandboxes?: number;
  moreAtWork?: number;
}

// ───────────────────────────── parsing ─────────────────────────────

type Fields = Record<string, unknown>;
const obj = (v: unknown): Fields | undefined => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Fields) : undefined);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
const nonNeg = (v: unknown): number | undefined => {
  const n = num(v);
  return n !== undefined && n >= 0 ? n : undefined;
};
const count = (v: unknown): number => Math.floor(nonNeg(v) ?? 0);
const text = (v: unknown): string | undefined => (typeof v === "string" && v.trim() !== "" ? v : undefined);
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

/** One `ChangedFile`, or undefined without a path. */
export function parseChangedFile(raw: unknown): ChangedFile | undefined {
  const f = obj(raw);
  const path = text(f?.path);
  if (!f || path === undefined) return undefined;
  return { path, change: text(f.change) ?? "modified", binary: f.binary === true };
}

/** One run summary, or undefined without an id, a command and a start. */
export function parseRunSummary(raw: unknown): SandboxRunSummary | undefined {
  const r = obj(raw);
  if (!r) return undefined;
  const id = text(r.id);
  const startedAt = num(r.startedAt);
  if (id === undefined || typeof r.command !== "string" || startedAt === undefined) return undefined;
  const run: SandboxRunSummary = {
    id,
    command: r.command,
    background: r.background === true,
    startedAt,
    timedOut: r.timedOut === true,
    stopped: r.stopped === true,
    changedFiles: Math.floor(nonNeg(r.changedFiles) ?? 0),
    heldForSafety: false,
  };
  const endedAt = num(r.endedAt);
  if (endedAt !== undefined) run.endedAt = endedAt;
  const exitCode = num(r.exitCode);
  if (exitCode !== undefined && Number.isInteger(exitCode)) run.exitCode = exitCode;
  const durationMs = nonNeg(r.durationMs);
  if (durationMs !== undefined) run.durationMs = durationMs;
  if (PATCHES.includes(r.patch as PatchOutcome)) run.patch = r.patch as PatchOutcome;
  const cores = nonNeg(r.cores);
  if (cores !== undefined && cores > 0) run.cores = cores;
  const heldReason = text(r.heldReason);
  if (heldReason !== undefined) run.heldReason = heldReason.trim();
  run.heldForSafety = r.heldForSafety === true;
  return run;
}

export function parsePort(raw: unknown): SandboxPort | undefined {
  const p = obj(raw);
  const port = num(p?.port);
  const url = text(p?.url);
  if (port === undefined || !Number.isInteger(port) || port <= 0 || port > 65535 || url === undefined || !/^https?:\/\//i.test(url)) return undefined;
  return { port, url };
}

/** States whose public links work: awake, and not on its way down. */
export const portsShown = (state: SandboxState): boolean => state === "creating" || state === "starting" || state === "syncing" || state === "running" || state === "idle";

export const parseState = (raw: unknown): SandboxState => (STATES.includes(raw as SandboxState) ? (raw as SandboxState) : "unknown");

/**
 * A `cloud-sandbox:<chatId>` row's fields as the record. A `null` field means absent; a
 * row without a host or a state is no record. A list this build can't read costs the
 * list's bad entries, not the record.
 */
export function parseSessionSandbox(sessionId: string, raw: unknown): SessionSandbox | undefined {
  const record = parseOne(sessionId, raw, undefined);
  if (!record) return undefined;
  // The others, each a record of its own with its name, never nested further. One without a
  // name (or a second of one name) isn't one this build can tell apart: left out.
  const names = new Set(record.name !== undefined ? [record.name] : []);
  const others = list(obj(raw)?.others).flatMap((x) => {
    const other = parseOne(sessionId, x, record.hostDeviceId);
    if (!other || other.name === undefined || names.has(other.name)) return [];
    names.add(other.name);
    return [other];
  });
  if (others.length > 0) record.others = others;
  const more = count(obj(raw)?.moreSandboxes);
  if (more > 0) {
    record.moreSandboxes = more;
    record.moreAtWork = Math.min(more, count(obj(raw)?.moreAtWork));
  }
  return record;
}

/** A sandbox's name as the edge allows it (`SANDBOX_NAME_RE`): 1 to 24 of `a-z 0-9 -`, starting with a letter or digit. */
export const validSandboxName = (name: string): boolean => /^[a-z0-9][a-z0-9-]{0,23}$/.test(name);

/** One record of the row, without its `others`. A named one may leave out the host: it is the session's. */
function parseOne(sessionId: string, raw: unknown, host: string | undefined): SessionSandbox | undefined {
  const f = obj(raw);
  if (!f || sessionId === "") return undefined;
  const hostDeviceId = text(f.hostDeviceId) ?? host;
  const rawState = text(f.state);
  if (hostDeviceId === undefined || rawState === undefined) return undefined;
  const record: SessionSandbox = {
    sessionId,
    hostDeviceId,
    state: parseState(rawState),
    rawState,
    runs: list(f.runs).flatMap((r) => parseRunSummary(r) ?? []),
    liveRuns: Math.floor(nonNeg(f.liveRuns) ?? 0),
    // Ports are listed only while it is awake (§10.2): an older host's row that kept them
    // through a stop or a delete must not offer dead links.
    ports: portsShown(parseState(rawState)) ? list(f.ports).flatMap((p) => parsePort(p) ?? []) : [],
    seconds: nonNeg(f.seconds) ?? 0,
    updatedAt: num(f.updatedAt) ?? 0,
  };
  const sandboxId = text(f.sandboxId);
  if (sandboxId !== undefined) record.sandboxId = sandboxId;
  const message = text(f.message);
  if (message !== undefined) record.message = onTheWeb(message.replace(/\s+/g, " ").trim());
  const machine = text(f.machine);
  if (machine !== undefined) record.machine = machine;
  const cores = nonNeg(f.cores);
  if (cores !== undefined && cores > 0) record.cores = cores;
  const memoryGb = nonNeg(f.memoryGb);
  if (memoryGb !== undefined && memoryGb > 0) record.memoryGb = memoryGb;
  const run = parseRunSummary(f.run);
  if (run) record.run = run;
  const held = obj(f.heldPatch);
  if (held && text(held.runId) !== undefined) {
    record.heldPatch = { runId: held.runId as string, files: list(held.files).flatMap((x) => parseChangedFile(x) ?? []), at: num(held.at) ?? 0 };
    const more = count(held.moreFiles);
    if (more > 0) record.heldPatch.moreFiles = more;
  }
  const name = text(f.name);
  if (name !== undefined && validSandboxName(name)) record.name = name;
  return record;
}

// ───────────────────────────── several sandboxes ─────────────────────────────

/** The session's sandboxes: the record's top one, then its others. */
export const allSandboxes = (record: SessionSandbox): SessionSandbox[] => [record, ...(record.others ?? [])];

/** How many sandboxes the session has. */
export const sandboxCount = (record: SessionSandbox): number => 1 + (record.others?.length ?? 0) + (record.moreSandboxes ?? 0);

/** The one named `name` (undefined: the session's first), without its `others`. */
export function findSandbox(record: SessionSandbox, name: string | undefined): SessionSandbox | undefined {
  const found = allSandboxes(record).find((s) => s.name === name);
  if (!found) return undefined;
  const { others: _others, moreSandboxes: _more, moreAtWork: _atWork, ...one } = found;
  return one;
}

/** The session's sandboxes that aren't deleted. */
export const liveSandboxes = (record: SessionSandbox): SessionSandbox[] => allSandboxes(record).filter((s) => s.state !== "deleted");

/** At work: running a command, or a background run is alive. */
export const sandboxRunning = (s: Pick<SessionSandbox, "state" | "liveRuns" | "run">): boolean => s.state === "running" || s.liveRuns > 0 || (s.run !== undefined && s.run.endedAt === undefined);

/** "Sandbox", or "Sandbox “b”" for one the agent added by name. */
export const sandboxLabel = (name: string | undefined): string => (name === undefined ? "Sandbox" : `Sandbox “${name}”`);

/** The record of a session, from anything that carries the workspace's session rows. */
export function sessionSandbox(ws: { byId: ReadonlyMap<string, { sandbox?: SessionSandbox }> }, sessionId: string): SessionSandbox | undefined {
  return ws.byId.get(sessionId)?.sandbox;
}

// ───────────────────────────── words ─────────────────────────────

const STATE_LABEL: Record<SandboxState, string> = {
  creating: "Creating sandbox…",
  starting: "Starting sandbox…",
  syncing: "Syncing files…",
  running: "Running",
  idle: "Ready",
  stopping: "Stopping sandbox…",
  stopped: "Stopped",
  error: "Couldn’t run",
  deleted: "Sandbox deleted",
  unknown: "Sandbox",
};

/** The state in words (§10.3). A state this build doesn't know reads "Sandbox". */
export const sandboxStateLabel = (state: SandboxState): string => STATE_LABEL[state];

/** Something is happening: a spinner, and a poll at the busy rate. */
export const sandboxBusy = (state: SandboxState): boolean => state === "creating" || state === "starting" || state === "syncing" || state === "running" || state === "stopping";

/** Awake: its provider bills for it. */
export const sandboxAwake = (state: SandboxState): boolean => state !== "stopped" && state !== "deleted" && state !== "error" && state !== "unknown";

const trimNumber = (n: number, digits = 1): string => n.toFixed(digits).replace(/\.?0+$/, "");

/** "8 cores, 16 GB"; "8 cores" without memory; undefined without cores. */
export function sizeText(size: { cores?: number; memoryGb?: number }): string | undefined {
  if (size.cores === undefined) return undefined;
  const cores = `${size.cores} ${size.cores === 1 ? "core" : "cores"}`;
  return size.memoryGb !== undefined ? `${cores}, ${trimNumber(size.memoryGb)} GB` : cores;
}

/** "8 cores": the short size for a line. */
export const coresText = (cores: number | undefined): string | undefined => (cores === undefined ? undefined : `${cores} ${cores === 1 ? "core" : "cores"}`);

/** "12 s", "4 min", "1 h 5 min": a run's length, and the line's ticking time. */
export function durationText(ms: number): string {
  const secs = Math.max(0, Math.floor(ms / 1000));
  if (secs < 60) return `${secs} s`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins} min`;
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

/** "Awake 1 h 30 min in total"; undefined when it hasn't been. */
export const awakeText = (seconds: number): string | undefined => (seconds >= 1 ? `Awake ${durationText(seconds * 1000)} in total` : undefined);

/** Cut a command in the middle to `max` characters, so its start and end both show. */
export function middleTruncate(value: string, max: number): string {
  const one = value.replace(/\s+/g, " ").trim();
  if (one.length <= max || max < 5) return one;
  const keep = max - 1;
  const head = Math.ceil(keep / 2);
  const tail = keep - head;
  return `${one.slice(0, head)}…${one.slice(one.length - tail)}`;
}

/** How a run ended, or that it runs. */
export type RunOutcome =
  | { kind: "running" }
  | { kind: "ok"; label: string }
  | { kind: "failed"; label: string; exitCode: number }
  | { kind: "timedOut"; label: string }
  | { kind: "stopped"; label: string }
  | { kind: "ended"; label: string };

export function runOutcome(run: Pick<SandboxRunSummary, "endedAt" | "exitCode" | "timedOut" | "stopped">): RunOutcome {
  if (run.endedAt === undefined) return { kind: "running" };
  if (run.timedOut) return { kind: "timedOut", label: "Timed out" };
  if (run.stopped) return { kind: "stopped", label: "Stopped" };
  if (run.exitCode === 0) return { kind: "ok", label: "0" };
  if (run.exitCode !== undefined) return { kind: "failed", label: String(run.exitCode), exitCode: run.exitCode };
  return { kind: "ended", label: "Ended" };
}

/** The outcome as a screen reader hears it: "Exit code 0", "Running". */
export function outcomeSpoken(outcome: RunOutcome): string {
  switch (outcome.kind) {
    case "running":
      return "Running";
    case "ok":
    case "failed":
      return `Exit code ${outcome.label}`;
    default:
      return outcome.label;
  }
}

/** A run's length: its own `durationMs`, or the time since it started while it runs. */
export function runDuration(run: Pick<SandboxRunSummary, "startedAt" | "endedAt" | "durationMs">, now: number): number {
  if (run.durationMs !== undefined) return run.durationMs;
  return Math.max(0, (run.endedAt ?? now) - run.startedAt);
}

/**
 * "2 files changed · applied", "1 file changed · held", "2 files changed · not brought
 * back"; undefined when it changed nothing.
 */
export function runChangesText(run: { changedFiles: number; patch?: PatchOutcome }): string | undefined {
  if (run.changedFiles <= 0) return undefined;
  const files = `${run.changedFiles} ${run.changedFiles === 1 ? "file" : "files"} changed`;
  if (run.patch === "applied") return `${files} · applied`;
  if (run.patch === "held") return `${files} · held`;
  if (run.patch === "skipped") return `${files} · not brought back`;
  return files;
}

/** What a run's detail says about where its changes went, and what else it did. */
export interface RunNotes {
  /** Sentences, in order: why its changes weren't applied or brought back, leftovers stopped. */
  lines: string[];
  /** Files its changes made executable, to name. */
  executables: string[];
}

/**
 * The notes of a run (§10.4, §10.6): a held run's reason; a skipped run's (a background
 * run, one that ran beside another, any run of a Read only session) that its changes
 * weren't brought back, in the host's words when it gave them; processes it left running
 * that were stopped. An older host sends none of the reasons: the line falls back to ours.
 */
export function runNotes(run: { patch?: PatchOutcome; heldReason?: string; background?: boolean; endedAt?: number; executables?: readonly string[]; stoppedLeftovers?: boolean }): RunNotes {
  const lines: string[] = [];
  const reason = run.heldReason !== undefined ? sentence(run.heldReason) : undefined;
  if (run.patch === "held" && reason !== undefined) lines.push(reason);
  if (run.patch === "skipped") {
    if (reason !== undefined) lines.push(reason);
    else if (run.background) lines.push("It ran in the background, so its changes weren’t brought back to the session’s files.");
    else lines.push("Its changes weren’t brought back to the session’s files.");
  }
  if (run.stoppedLeftovers) lines.push("Processes it left running were stopped.");
  return { lines, executables: [...(run.executables ?? [])] };
}

/** A host's reason as a sentence: capitalised, ending in a full stop. */
function sentence(value: string): string {
  const one = value.replace(/\s+/g, " ").trim();
  if (one === "") return one;
  const head = one.charAt(0).toUpperCase() + one.slice(1);
  return /[.!?…]$/.test(head) ? head : `${head}.`;
}

/** "3 changed files weren’t applied". */
export function heldText(held: HeldPatch): string {
  const n = held.files.length + (held.moreFiles ?? 0);
  if (n === 0) return "Changes weren’t applied";
  return n === 1 ? "1 changed file wasn’t applied" : `${n} changed files weren’t applied`;
}

/** Why held changes weren't applied, and whether only Drop works: from the run that made them. */
export interface HeldWhy {
  /** The host's words, as a sentence; undefined from an older host. */
  reason?: string;
  /** Apply refuses them. */
  safety: boolean;
}

export function heldWhy(record: Pick<SessionSandbox, "heldPatch" | "runs" | "run">, runs?: readonly { id: string; heldReason?: string; heldForSafety?: boolean }[]): HeldWhy {
  const id = record.heldPatch?.runId;
  if (id === undefined) return { safety: false };
  const run = runs?.find((r) => r.id === id) ?? record.runs.find((r) => r.id === id) ?? (record.run?.id === id ? record.run : undefined);
  const reason = run?.heldReason !== undefined ? sentence(run.heldReason) : undefined;
  return { ...(reason ? { reason } : {}), safety: run?.heldForSafety === true };
}

/** The composer's line (§10.3 in a sentence): what to say, and whether it spins. */
export interface SandboxLine {
  /** The state in words: "Creating sandbox…", "Sandbox ready", "Sandbox stopped". */
  lead: string;
  /** The command of the blocking run going now, uncut. */
  command?: string;
  /** "8 cores". */
  size?: string;
  /** When the run going now started, for the ticking time. */
  since?: number;
  /** "+2 in background". */
  background?: string;
  /** The record's one line, under an error or as progress. */
  message?: string;
  busy: boolean;
  tone: "running" | "error" | "muted";
  /** The run Stop stops. */
  stopRunId?: string;
}

/**
 * The line for a session's record. With several sandboxes (deleted ones not counted) one
 * line counts them ("3 sandboxes · 2 running"); the surface shows each. With one left that
 * the agent added by name, its own line, as the first's would read.
 */
export function sandboxLine(record: SessionSandbox): SandboxLine {
  const live = liveSandboxes(record);
  if (live.length + (record.moreSandboxes ?? 0) > 1) return severalLine(record, live);
  const only = live[0];
  return oneLine(only !== undefined && only !== record ? only : record);
}

/** "3 sandboxes · 2 running", "3 sandboxes · ready", "2 sandboxes · stopped"; "· 1 couldn’t run" after. */
function severalLine(record: SessionSandbox, live: readonly SessionSandbox[]): SandboxLine {
  const all = live.length + (record.moreSandboxes ?? 0);
  const running = live.filter(sandboxRunning).length + (record.moreAtWork ?? 0);
  const failed = live.filter((s) => s.state === "error").length;
  const underWay = running > 0 || live.some((s) => sandboxBusy(s.state));
  let lead = `${all} sandboxes`;
  if (running > 0) lead += ` · ${running} running`;
  else if (live.some((s) => s.state === "idle")) lead += " · ready";
  else if (live.every((s) => s.state === "stopped")) lead += " · stopped";
  const tone: SandboxLine["tone"] = running > 0 ? "running" : failed === all ? "error" : "muted";
  return { lead, busy: underWay, tone, ...(failed > 0 && failed < all ? { message: `${failed} couldn’t run` } : {}) };
}

/** Held changes of all of the session's sandboxes, for the line above the composer. */
export interface HeldLine {
  /** "3 changed files weren’t applied": the files counted together. */
  text: string;
  /** The host's words, when one sandbox holds them. */
  reason?: string;
  /** Apply refuses all of them. */
  safety: boolean;
  /** The sandbox Review opens: the first that holds changes (its name; undefined: the session's first). */
  sandbox?: string;
}

export function heldLine(record: SessionSandbox): HeldLine | undefined {
  const holding = allSandboxes(record).filter((s) => s.state !== "deleted" && s.heldPatch !== undefined);
  const first = holding[0];
  if (!first?.heldPatch) return undefined;
  const at = first.name !== undefined ? { sandbox: first.name } : {};
  if (holding.length === 1) {
    const why = heldWhy(first);
    return { text: heldText(first.heldPatch), ...(why.reason ? { reason: why.reason } : {}), safety: why.safety, ...at };
  }
  const files = holding.flatMap((s) => s.heldPatch?.files ?? []);
  const moreFiles = holding.reduce((n, s) => n + (s.heldPatch?.moreFiles ?? 0), 0);
  return { text: heldText({ runId: "", files, moreFiles, at: 0 }), safety: holding.every((s) => heldWhy(s).safety), ...at };
}

function oneLine(record: SessionSandbox): SandboxLine {
  const size = coresText(record.cores);
  const run = record.run;
  const liveRun = run && run.endedAt === undefined ? run : undefined;
  // Background runs besides the one the line names.
  const others = Math.max(0, record.liveRuns - (liveRun?.background ? 1 : 0));
  const background = others > 0 ? `+${others} in background` : undefined;
  const base = { busy: sandboxBusy(record.state), ...(background ? { background } : {}) };
  switch (record.state) {
    case "running":
      if (liveRun) {
        return { ...base, lead: "Sandbox", command: liveRun.command, since: liveRun.startedAt, ...(size ? { size } : {}), tone: "running", stopRunId: liveRun.id };
      }
      return { ...base, lead: "Sandbox running", ...(size ? { size } : {}), tone: "running" };
    case "idle":
      return { ...base, lead: "Sandbox ready", ...(size ? { size } : {}), tone: "muted", busy: false };
    case "stopped":
      return { ...base, lead: "Sandbox stopped", tone: "muted", busy: false };
    case "error":
      return { ...base, lead: "Sandbox · couldn’t run", ...(record.message ? { message: record.message } : {}), tone: "error", busy: false };
    case "deleted":
      // Quiet, with no actions: the record stays a day so other devices can tell it from
      // "never had one". The next run makes a new one.
      return { lead: "Sandbox deleted", ...(record.message ? { message: record.message } : {}), tone: "muted", busy: false };
    case "unknown":
      return { ...base, lead: "Sandbox", ...(size ? { size } : {}), tone: "muted", busy: false };
    default:
      return { ...base, lead: sandboxStateLabel(record.state), ...(record.message ? { message: record.message } : {}), tone: "muted" };
  }
}

// ───────────────────────────── the transcript (§10.6) ─────────────────────────────

/** The `halterio` MCP server's sandbox tools. */
export const SANDBOX_TOOLS = ["sandbox_run", "sandbox_status", "sandbox_output", "sandbox_stop_run", "sandbox_expose", "sandbox_release"] as const;
export type SandboxTool = (typeof SANDBOX_TOOLS)[number];

/** The sandbox tool a call is, or undefined. Claude Code's own name for it (`mcp__halterio__sandbox_run`) counts too. */
export function sandboxToolOf(call: ToolCall): SandboxTool | undefined {
  let name: string | undefined;
  if (call.kind === "mcp" && call.server === "halterio") name = call.tool;
  else if (call.kind === "mcp" && call.tool.startsWith("mcp__halterio__")) name = call.tool.slice("mcp__halterio__".length);
  else if (call.kind === "unknown" && call.name.startsWith("mcp__halterio__")) name = call.name.slice("mcp__halterio__".length);
  return SANDBOX_TOOLS.includes(name as SandboxTool) ? (name as SandboxTool) : undefined;
}

const inputOf = (call: ToolCall): Fields | undefined => (call.kind === "mcp" || call.kind === "unknown" ? obj(call.input) : undefined);

/** A `sandbox_run` call's kept input. */
export interface SandboxRunInput {
  command: string;
  cwd?: string;
  background: boolean;
  needs?: { cores?: number; memoryGb?: number; gpu?: boolean };
  /** Which of the session's sandboxes it ran in, by name; absent: the session's first. */
  sandbox?: string;
}

export function sandboxRunInput(call: ToolCall): SandboxRunInput | undefined {
  if (sandboxToolOf(call) !== "sandbox_run") return undefined;
  const input = inputOf(call);
  const command = typeof input?.command === "string" ? input.command : "";
  const out: SandboxRunInput = { command, background: input?.background === true };
  const cwd = text(input?.cwd);
  if (cwd !== undefined) out.cwd = cwd;
  const sandbox = text(input?.sandbox);
  if (sandbox !== undefined) out.sandbox = sandbox.trim();
  const needs = obj(input?.needs);
  if (needs) {
    const n: NonNullable<SandboxRunInput["needs"]> = {};
    const cores = nonNeg(needs.cores);
    if (cores !== undefined) n.cores = cores;
    const memoryGb = nonNeg(needs.memory_gb ?? needs.memoryGb);
    if (memoryGb !== undefined) n.memoryGb = memoryGb;
    if (needs.gpu === true) n.gpu = true;
    out.needs = n;
  }
  return out;
}

/** The chip of a sandbox tool: `["Sandbox", "status"]`, `["Sandbox", "expose port 3000"]`. */
export function sandboxChip(call: ToolCall): [label: string, detail: string] | undefined {
  const tool = sandboxToolOf(call);
  if (tool === undefined) return undefined;
  const input = inputOf(call);
  switch (tool) {
    case "sandbox_run":
      return ["Sandbox", typeof input?.command === "string" ? input.command : "run"];
    case "sandbox_status":
      return ["Sandbox", "status"];
    case "sandbox_output": {
      const run = text(input?.run) ?? text(input?.runId);
      return ["Sandbox", run !== undefined ? `output of ${run}` : "output"];
    }
    case "sandbox_stop_run": {
      const run = text(input?.run) ?? text(input?.runId);
      return ["Sandbox", run !== undefined ? `stop ${run}` : "stop a run"];
    }
    case "sandbox_expose": {
      const port = num(input?.port);
      return ["Sandbox", port !== undefined ? `expose port ${port}` : "expose a port"];
    }
    case "sandbox_release":
      return ["Sandbox", input?.delete === true ? "delete" : "stop"];
  }
}

/** The icon a sandbox tool's chip draws (assets/icons). */
export function sandboxIcon(call: ToolCall): string | undefined {
  const tool = sandboxToolOf(call);
  if (tool === undefined) return undefined;
  if (tool === "sandbox_run" || tool === "sandbox_output") return "terminal";
  if (tool === "sandbox_expose") return "globe";
  return "sandbox";
}

const CUT = 500;
/** Both sides cut at 500 characters (§10.6), by code points as the host cuts. */
export const cutCommand = (command: string): string => {
  const chars = Array.from(command);
  return chars.length > CUT ? chars.slice(0, CUT).join("") : command;
};

/**
 * Which run of the record each `sandbox_run` call of one message is (§10.6): the newest
 * run whose command equals the call's (both cut at 500 characters) and that started at or
 * after the message's `createdAt`. Several calls of one command in one message are matched
 * in order: the last n such runs, oldest first, go to the n calls in part order. A call
 * with no run left gets none. Returns part id → run.
 */
export function matchSandboxRuns(
  message: { createdAt: number; parts: readonly { kind: string; id?: string; call?: ToolCall; isError?: boolean }[] },
  runs: readonly SandboxRunSummary[],
): Map<string, SandboxRunSummary> {
  const calls = new Map<string, { id: string; failed: boolean }[]>();
  for (const part of message.parts) {
    if (part.kind !== "tool" || part.id === undefined || !part.call) continue;
    const input = sandboxRunInput(part.call);
    if (!input) continue;
    const key = cutCommand(input.command);
    const call = { id: part.id, failed: part.isError === true };
    const same = calls.get(key);
    if (same) same.push(call);
    else calls.set(key, [call]);
  }
  return matchCalls(message.createdAt, calls, runs);
}

/**
 * `matchSandboxRuns` for a session with several sandboxes: each call is matched against the
 * runs of the sandbox it names (`sandbox`; none: the session's first). Part id → run.
 */
export function matchSessionRuns(
  message: { createdAt: number; parts: readonly { kind: string; id?: string; call?: ToolCall; isError?: boolean }[] },
  record: SessionSandbox,
): Map<string, SandboxRunSummary> {
  const bySandbox = new Map<string | undefined, typeof message.parts[number][]>();
  for (const part of message.parts) {
    if (part.kind !== "tool" || !part.call) continue;
    const input = sandboxRunInput(part.call);
    if (!input) continue;
    const same = bySandbox.get(input.sandbox);
    if (same) same.push(part);
    else bySandbox.set(input.sandbox, [part]);
  }
  const out = new Map<string, SandboxRunSummary>();
  for (const [name, parts] of bySandbox) {
    const runs = findSandbox(record, name)?.runs ?? [];
    for (const [id, run] of matchSandboxRuns({ createdAt: message.createdAt, parts }, runs)) out.set(id, run);
  }
  return out;
}

function matchCalls(createdAt: number, calls: Map<string, { id: string; failed: boolean }[]>, runs: readonly SandboxRunSummary[]): Map<string, SandboxRunSummary> {
  const out = new Map<string, SandboxRunSummary>();
  for (const [command, all] of calls) {
    const candidates = runs.filter((r) => cutCommand(r.command) === command && r.startedAt >= createdAt).sort((a, b) => a.startedAt - b.startedAt || (a.id < b.id ? -1 : 1));
    const mine = candidates.slice(Math.max(0, candidates.length - all.length));
    // Fewer runs than calls: a call the host failed (`isError`) most likely never started,
    // so the calls that didn't fail take the runs first; among those, the last ones.
    const ok = all.filter((c) => !c.failed);
    const takers = mine.length < all.length && mine.length <= ok.length ? ok : all;
    const offset = takers.length - mine.length;
    mine.forEach((run, i) => {
      const call = takers[offset + i];
      if (call !== undefined) out.set(call.id, run);
    });
  }
  return out;
}
