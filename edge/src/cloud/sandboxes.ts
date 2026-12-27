/**
 * Cloud sandboxes (docs/design/cloud-sandboxes-edge.md): short-lived Cloud
 * machines an agent controls from where it already runs (a Cloud computer,
 * or the person's own computer). Each one runs the Halterio engine and no
 * agent: no AI sign-in, no vault identity, no `link` token, no account
 * directory entry, no device room. Only its host engine reaches it, over
 * Direct Link, by a pairing the edge opens for that host's key alone.
 *
 * One or more per session. The host engine asks for it, syncs the session's
 * worktree to it and runs commands on it; the edge makes it in the person's
 * own account at a cloud provider (docs/design/cloud-providers.md), stops it
 * when idle and deletes it when asked or when it has been left alone.
 *
 * Not the inherited Cloud "sessions" (cloud-device.md, per-chat runner
 * machines): the records here are "sandboxes", ids `sb-…`.
 *
 * This module holds the record, its wire view and the pure rules (placement,
 * idle and delete plans); the person's setting is in cloud-use.ts. `SandboxBook` (sandbox-book.ts) owns the
 * records inside the CloudAccount DO; `SandboxWorkflow`
 * (sandbox-workflow.ts) does the slow provider work.
 */
import { CLOUD_USE_DEFAULTS, DAY_MS, daysMs, silenceCapMs, type CloudUseView } from "./cloud-use";
import { COMPUTER_LINK_PORT } from "./computer-script";
import { machineSizes, noSuchSize, type MachineSize } from "./connections";
import type { ConnectionRef } from "./leased-provider";
import { busyRecheckMs } from "./pace";
import type { Stray } from "./strays";
import type { ProviderSize, SandboxMachine } from "./sandbox-provider";

export type CloudSandboxState = "provisioning" | "ready" | "stopping" | "stopped" | "starting" | "deleting" | "error";

export type CloudSandboxAction = "create" | "start" | "stop" | "resize" | "delete";

/**
 * Why a sandbox last stopped, for a host that finds it stopped under a run:
 * `person` (a stop with the person's own sign-in: an app's Stop, or a desktop
 * host's release), `host` (a Cloud computer's engine), `idle` (the idle rule
 * or a host that went silent), `room` (it gave way at the person's maximum), `provider`
 * (the provider's own auto-stop).
 */
export type SandboxStopReason = "person" | "host" | "idle" | "room" | "provider";

/** The latest run the host reported (`POST …/activity`). */
export interface SandboxRun {
  readonly id: string;
  readonly command: string;
  readonly startedAt: number;
  readonly endedAt?: number;
  readonly exitCode?: number | null;
}

/** A port the edge published for the sandbox (`POST …/port`). */
export interface SandboxPort {
  readonly port: number;
  readonly url: string;
}

/** What the caller asked the machine to fit (`needs`). */
export interface SandboxNeeds {
  readonly vcpu?: number;
  readonly memoryGb?: number;
  readonly gpu?: boolean;
}

export interface CloudSandboxRecord extends Stray {
  /** `sb-{uuid}`; also the provider idempotency key's stem. */
  id: string;
  /** The create's idempotency key: the same key answers this sandbox. */
  key: string;
  sessionId: string;
  sessionTitle?: string;
  /** Which of its session's sandboxes this is: absent for the first, a
   * short name (`SANDBOX_NAME_RE`) for one the agent added to split work. */
  name?: string;
  /** The engine that hosts the session and alone may pair with this one. */
  hostDeviceId: string;
  hostName?: string;
  createdAt: number;
  state: CloudSandboxState;
  /** Bumped on every lifecycle start; reports for an older one are ignored. */
  generation: number;
  machine: SandboxMachine;
  /** The asked-for needs were more than the provider's largest size. */
  clamped?: boolean;
  provider: string;
  /** The connection it was made on (connections.ts). Absent: on Halterio's
   * own account, before people connected theirs. */
  connectionId?: string;
  sandboxId?: string;
  /** `replaces`: whether a resize deletes the machine and makes another; one
   * from before this was written down doesn't say. `begun`: it has been told
   * that it may. */
  workflow?: { action: CloudSandboxAction; id: string; replaces?: boolean; begun?: true };
  error?: string;
  failedAction?: CloudSandboxAction;
  /** When it went into `error` (the delete plan counts from there). */
  errorAt?: number;
  /** When the machine last started running. */
  awakeSince?: number;
  /** Seconds it ran before that, all its machines together. */
  awakeSeconds?: number;
  /** When it last stopped (cleared when it runs again). */
  stoppedAt?: number;
  /** Why it is stopping or stopped (cleared when it runs again). */
  stopReason?: SandboxStopReason;
  /** The last activity post, pairing or start: the idle window counts from
   * here, and the silence cap with `heardAt`. */
  lastActivityAt?: number;
  /** The host's last sign of life for one it leaves idle (`POST …/activity
   * {alive}`): it is still there, but doesn't use it. */
  heardAt?: number;
  /** The next idle check while it runs. */
  idleCheckAt?: number;
  /** When the provider's auto-stop was last pushed out, and to how long. */
  ttlExtendedAt?: number;
  ttlSeconds?: number;
  /** It is deleted then: a failed delete runs again, or its host is gone. */
  deleteRetryAt?: number;
  /** Its provider may have deleted it: look again then (`sandboxLookAt`). */
  goneCheckAt?: number;
  /** Days its disk is kept once stopped, where the provider says it per
   * machine; null = until it is deleted. */
  retentionDays?: number | null;
  /** Direct Link address (`wss://…`). */
  address?: string;
  /** The sandbox engine's device id and Direct Link key, pinned from its
   * first pairing offer (as for Cloud computers, D-06). */
  deviceId?: string;
  hostKey?: string;
  version?: string;
  releasesUrl?: string;
  run?: SandboxRun;
  /** What the host last said of it (`POST …/activity {busy}`): at work on
   * it (syncing, a run alive), or done. Cleared by every start: until the
   * host speaks again nothing is known. `sandboxIdleSince` reads it. */
  busy?: boolean;
  /** The ports the host shows (a subset of `minted`). */
  ports?: SandboxPort[];
  /** Ports the edge published for it. */
  minted?: SandboxPort[];
}

/** Wire shape (`GET /cloud/{org}/sandboxes`). */
export interface SandboxView {
  readonly id: string;
  readonly sessionId: string;
  readonly sessionTitle?: string;
  /** Set for a sandbox its session added beside its first one. */
  readonly name?: string;
  readonly hostDeviceId: string;
  readonly hostName?: string;
  readonly state: CloudSandboxState;
  readonly machine: SandboxMachine;
  readonly size: MachineSize;
  /** The cloud provider it runs at. */
  readonly provider: string;
  readonly clamped?: true;
  readonly createdAt: number;
  readonly error?: string;
  readonly failedAction?: CloudSandboxAction;
  readonly address?: string;
  readonly deviceId?: string;
  readonly version?: string;
  readonly awakeSince?: number;
  readonly stoppedAt?: number;
  /** Why, while it is stopping or stopped. */
  readonly stopReason?: SandboxStopReason;
  /** Seconds awake so far. */
  readonly seconds: number;
  readonly run?: SandboxRun;
  readonly ports?: readonly SandboxPort[];
  /** In the answer that makes or starts one: many machines run now. */
  readonly warning?: string;
}

export interface SandboxesView {
  readonly sandboxes: readonly SandboxView[];
  /** The person's own maximum for their agents, or `NO_LIMIT`. */
  readonly limit: number;
  /** What agents run now, session machines included (the maximum counts
   * these, every host). */
  readonly running: number;
  /** The same as `limit`: one session has none of its own. */
  readonly sessionLimit: number;
  readonly use: CloudUseView;
  /** The sizes a new one may be, smallest first: the default connection's
   * (none while no provider is connected). */
  readonly machines: readonly MachineSize[];
  /** Whether a GPU machine can be had. */
  readonly gpu: boolean;
}

/** `409 agent_maximum` details: some of what agents run, all of it busy.
 * Released engines know it as `sandbox_limit` and read `limit`. */
export type AgentMaximumDetails = {
  readonly code: "agent_maximum";
  readonly maximum: number;
  readonly limit: number;
  readonly running: readonly RunningMachine[];
};
/** `sessionTitle`: a session machine's repository. */
export type RunningMachine = {
  readonly id: string;
  readonly sessionTitle?: string;
  readonly name?: string;
  readonly hostName?: string;
};
/** Named in one answer: an agent reads them. */
export const MAX_NAMED = 20;

export interface SandboxPairing {
  readonly link: string;
  readonly address: string;
  readonly name: string;
}

export interface SandboxParams {
  readonly orgId: string;
  readonly userId: string;
  /** The record (`sb-…`). */
  readonly id: string;
  readonly generation: number;
  readonly action: CloudSandboxAction;
  readonly provider: string;
  /** The connection it runs on. Absent: Halterio's own account. */
  readonly connection?: ConnectionRef;
  readonly machine: SandboxMachine;
  /** Set for everything but a create. */
  readonly sandboxId?: string;
  /** create, start, resize: where the engine release comes from. Without
   * one a start only starts the installed engine. */
  readonly releasesUrl?: string;
  /** resize: replace the machine (the provider can't resume it on another
   * size): delete it and make a new one. */
  readonly replace?: boolean;
  /** start, resize: the machine has no address yet (its create failed before
   * that). */
  readonly publish?: boolean;
  /** Auto-stop, seconds: the provider stops a machine nobody kept awake. */
  readonly ttlSeconds: number | null;
}

export const SANDBOX_PREFIX = "sandbox:";
export const SANDBOX_ID_RE = /^sb-[0-9a-f-]{36}$/;
/** What the engine announces and what the pairing answer names. */
export const SANDBOX_NAME = "Cloud sandbox";

/** How the messages for a sandbox whose machine the provider no longer
 * has end. The host engine reads it (`MACHINE_GONE_HINT` in
 * crates/engine/src/cloud_sandbox/mod.rs) and makes a new sandbox instead of
 * starting the old one again (cloud-sandboxes.md §9). */
export const SANDBOX_MACHINE_GONE_HINT = "Delete it and make a new one.";
/** The provider says the machine is gone (refresh). */
export const SANDBOX_MACHINE_GONE = `This Cloud sandbox's machine no longer exists. ${SANDBOX_MACHINE_GONE_HINT}`;
/** A start or resize found it gone or broken. */
export const SANDBOX_MACHINE_BROKEN = `The Cloud sandbox's machine is gone or broken. ${SANDBOX_MACHINE_GONE_HINT}`;
/** Idempotency keys and session ids. */
export const SANDBOX_KEY_RE = /^[A-Za-z0-9_.:-]{1,128}$/;
/** The name of a sandbox a session added beside its first. */
export const SANDBOX_NAME_RE = /^[a-z0-9][a-z0-9-]{0,23}$/;

/** States in which the machine runs. */
export const SANDBOX_AWAKE: ReadonlySet<CloudSandboxState> = new Set(["provisioning", "starting", "ready"]);
/** Running, for the count: stopping ones are on their way out. */
export const SANDBOX_RUNNING = SANDBOX_AWAKE;
/** A lifecycle in flight: another action waits for it. */
export const SANDBOX_BUSY: ReadonlySet<CloudSandboxState> = new Set(["provisioning", "starting", "stopping", "deleting"]);

/** Where a provider's ports are fixed at create: Direct Link's, and the
 * ones dev servers use. */
export const FIXED_PORTS: readonly number[] = [COMPUTER_LINK_PORT, 3000, 5173, 8000, 8080];

/** The names a caller may ask for a size by. */
export const SANDBOX_MACHINES: readonly SandboxMachine[] = ["small", "default", "large", "xlarge"];

/** A record's size, from its provider's list; the default one's figures for
 * a size the provider no longer has. */
export const sandboxSize = (sizes: readonly ProviderSize[], machine: SandboxMachine): MachineSize => {
  const known = machineSizes(sizes);
  const size = known.find((s) => s.id === machine) ?? known.find((s) => s.id === "default") ?? known[0];
  return size ? { ...size, id: machine } : { id: machine, vcpu: 4, memoryGb: 8, rate: 1 };
};

export type Placement =
  | { readonly ok: true; readonly size: MachineSize; readonly clamped: boolean }
  | { readonly ok: false; readonly status: number; readonly error: string; readonly message: string };

export const GPU_UNAVAILABLE = "No GPU machines are available yet.";

/**
 * Pick a sandbox's size, of what its provider's account can make (never
 * empty). An explicit `machine` wins and must be one of them. Otherwise the
 * smallest that fits `needs`; needs past the largest get the largest,
 * `clamped`. No needs: `default` (or the largest, if smaller). A GPU is
 * refused while the provider has none.
 */
export const placeSandbox = (
  sizes: readonly MachineSize[],
  ask: { readonly needs?: SandboxNeeds; readonly machine?: SandboxMachine },
  gpu: boolean,
  providerName: string
): Placement => {
  if (ask.needs?.gpu === true && !gpu) return { ok: false, status: 422, error: "gpu_unavailable", message: GPU_UNAVAILABLE };
  const largest = sizes[sizes.length - 1]!;
  if (ask.machine !== undefined) {
    const size = sizes.find((s) => s.id === ask.machine);
    if (!size) {
      return {
        ok: false,
        status: 409,
        error: "machine_unavailable",
        message: noSuchSize(providerName, sizes)
      };
    }
    return { ok: true, size, clamped: false };
  }
  const vcpu = ask.needs?.vcpu;
  const memoryGb = ask.needs?.memoryGb;
  if (vcpu === undefined && memoryGb === undefined) {
    return { ok: true, size: sizes.find((s) => s.id === "default") ?? largest, clamped: false };
  }
  const fit = sizes.find((s) => (vcpu === undefined || s.vcpu >= vcpu) && (memoryGb === undefined || s.memoryGb >= memoryGb));
  return fit ? { ok: true, size: fit, clamped: false } : { ok: true, size: largest, clamped: true };
};

/** How long before a create's or a start's auto-stop runs out, on a record
 * from before it was written down (`ttlSeconds`). */
export const SANDBOX_TTL_BEFORE_MS = 6 * 60 * 60_000;
/** A sandbox whose host said it is done gives way to another this long
 * after that: long enough for the reply to reach the agent and its next run
 * to start. */
export const SANDBOX_YIELD_QUIET_MS = 15_000;
/** A sandbox whose host said it is at work (or said nothing: an older
 * engine, or one between a start and its first post) gives way only after
 * this long with no post at all. The host posts once a minute while it
 * works, so this is a host that went away. */
export const SANDBOX_YIELD_SILENT_MS = 150_000;

/**
 * Since when an awake sandbox has had nothing to do, for making room at the
 * person's maximum (the one idle longest is stopped first); undefined while it is
 * in use, or not `ready`. Stopping it loses nothing: the disk stays and its
 * host starts it again on the session's next run.
 */
export const sandboxIdleSince = (
  s: Pick<CloudSandboxRecord, "state" | "sandboxId" | "busy" | "lastActivityAt" | "awakeSince">,
  now: number
): number | undefined => {
  if (s.state !== "ready" || !s.sandboxId) return undefined;
  const last = s.lastActivityAt ?? s.awakeSince ?? now;
  return now - last >= (s.busy === false ? SANDBOX_YIELD_QUIET_MS : SANDBOX_YIELD_SILENT_MS) ? last : undefined;
};

/** How often an activity post pushes the provider's auto-stop out. */
export const SANDBOX_TTL_EXTEND_MS = 30 * 60_000;
/** A failed delete runs again after this long. */
export const SANDBOX_DELETE_RETRY_MS = 60 * 60_000;
/** The most ports one sandbox publishes. */
export const MAX_SANDBOX_PORTS = 8;
/** `run.command` is cut to this many characters. */
export const MAX_RUN_COMMAND = 1_000;

/** What the engine said about itself (computer-script.ts `parseIdle`). */
export type EngineIdle =
  | { readonly kind: "unsupported" }
  | { readonly kind: "busy" }
  | { readonly kind: "idle"; readonly since: number };

/**
 * A running sandbox due its idle check: stop it, or look again at `checkAt`.
 *
 * - Nothing from the host (nor a start or pairing) for the silence cap
 *   (`silenceCapMs`): stop, whatever the engine says. The host posts at least
 *   once a minute during a run, and a sign of life once an hour for an idle
 *   one the person lets run, so only one whose host is gone gets there.
 * - The person lets idle ones run (`idleMs` null): only that.
 * - The engine idle, and nothing from the host, for the idle window: stop.
 * - An engine that can't say: the host's posts alone decide.
 * - Busy: look again in a while (the cap still applies).
 */
export const sandboxIdlePlan = (
  now: number,
  lastActivityAt: number,
  report: EngineIdle,
  idleMs: number | null,
  busyRecheck = busyRecheckMs(0),
  heardAt = lastActivityAt
): { readonly stop: true; readonly reason: string } | { readonly stop: false; readonly checkAt: number } => {
  const capMs = silenceCapMs(idleMs);
  const capAt = Math.max(lastActivityAt, heardAt) + capMs;
  if (now >= capAt) return { stop: true, reason: `no activity for ${Math.round(capMs / 3_600_000)} hours` };
  if (idleMs === null) return { stop: false, checkAt: capAt };
  if (report.kind === "busy") return { stop: false, checkAt: Math.min(capAt, now + busyRecheck) };
  const quietSince = report.kind === "idle" ? Math.max(report.since, lastActivityAt) : lastActivityAt;
  if (now - quietSince >= idleMs) return { stop: true, reason: "idle" };
  return { stop: false, checkAt: Math.min(capAt, Math.max(quietSince + idleMs, now + 60_000)) };
};

/** When a running sandbox is looked at next, nothing asked. */
export const sandboxCheckAt = (lastActivityAt: number, idleMs: number | null): number => lastActivityAt + (idleMs ?? silenceCapMs(null));

type AtRest = Pick<CloudSandboxRecord, "state" | "sandboxId" | "stoppedAt" | "errorAt" | "failedAction" | "deleteRetryAt">;

const atRestSince = (s: AtRest): number | undefined => (s.state === "stopped" ? s.stoppedAt : s.state === "error" ? s.errorAt : undefined);

/** When a sandbox at rest is deleted: stopped, or failed, for the time the
 * person keeps them (null: never, but a failed one without a machine is only
 * a record, and goes all the same); a failed delete again an hour later, and
 * one whose host is gone at once (`deleteRetryAt`). Undefined: not planned. */
export const sandboxDeleteAt = (s: AtRest, keepMs: number | null): number | undefined => {
  if (s.deleteRetryAt !== undefined && s.state !== "deleting") return s.deleteRetryAt;
  if (s.state === "error" && s.failedAction === "delete") return (s.errorAt ?? 0) + SANDBOX_DELETE_RETRY_MS;
  const since = atRestSince(s);
  const keep = keepMs ?? (s.state === "error" && !s.sandboxId ? daysMs(CLOUD_USE_DEFAULTS.deleteStoppedDays) : null);
  return since === undefined || keep === null ? undefined : since + keep;
};

/** When to look whether a kept sandbox is still there: its provider deletes
 * stopped machines after `retentionDays`, and the person keeps them longer
 * than that. Then once a day. */
export const sandboxLookAt = (s: AtRest & Pick<CloudSandboxRecord, "goneCheckAt">, keepMs: number | null, retentionDays: number | null): number | undefined => {
  const since = atRestSince(s);
  if (since === undefined || !s.sandboxId || retentionDays === null) return undefined;
  const lost = since + retentionDays * DAY_MS;
  return keepMs !== null && since + keepMs <= lost ? undefined : Math.max(lost, s.goneCheckAt ?? 0);
};

/** Ports the host may show: only ones the edge minted, at most the cap,
 * each once. Undefined when one wasn't minted here. */
export const shownPorts = (asked: readonly SandboxPort[], minted: readonly SandboxPort[]): SandboxPort[] | undefined => {
  const out: SandboxPort[] = [];
  for (const p of asked) {
    const known = minted.find((m) => m.port === p.port && m.url === p.url);
    if (!known) return undefined;
    if (!out.some((o) => o.port === p.port)) out.push(known);
  }
  return out.slice(0, MAX_SANDBOX_PORTS);
};

/** A run as the host reported it, its command cut to a sane length. */
export const trimRun = (run: SandboxRun): SandboxRun => ({
  id: run.id,
  command: run.command.length > MAX_RUN_COMMAND ? `${run.command.slice(0, MAX_RUN_COMMAND - 1)}…` : run.command,
  startedAt: run.startedAt,
  ...(run.endedAt !== undefined ? { endedAt: run.endedAt } : {}),
  ...(run.exitCode !== undefined ? { exitCode: run.exitCode } : {})
});

export const newSandboxId = (): string => `sb-${crypto.randomUUID()}`;

export const sandboxWorkflowId = (action: CloudSandboxAction, id: string, generation: number): string =>
  `${action}-${id}-${generation}`;

/** Seconds a sandbox has run, its machine's present run included. */
export const secondsAwake = (s: Pick<CloudSandboxRecord, "awakeSince" | "awakeSeconds">, now: number): number =>
  Math.round((s.awakeSeconds ?? 0) + (s.awakeSince === undefined ? 0 : Math.max(0, now - s.awakeSince) / 1000));

export const sandboxView = (s: CloudSandboxRecord, size: MachineSize, now: number): SandboxView => ({
  id: s.id,
  sessionId: s.sessionId,
  ...(s.sessionTitle ? { sessionTitle: s.sessionTitle } : {}),
  ...(s.name ? { name: s.name } : {}),
  hostDeviceId: s.hostDeviceId,
  ...(s.hostName ? { hostName: s.hostName } : {}),
  state: s.state,
  machine: s.machine,
  size,
  provider: s.provider,
  ...(s.clamped ? { clamped: true as const } : {}),
  createdAt: s.createdAt,
  ...(s.error ? { error: s.error } : {}),
  ...(s.state === "error" && s.failedAction ? { failedAction: s.failedAction } : {}),
  ...(s.address ? { address: s.address } : {}),
  ...(s.deviceId ? { deviceId: s.deviceId } : {}),
  ...(s.version ? { version: s.version } : {}),
  ...(SANDBOX_AWAKE.has(s.state) && s.awakeSince !== undefined ? { awakeSince: s.awakeSince } : {}),
  ...(s.state === "stopped" && s.stoppedAt !== undefined ? { stoppedAt: s.stoppedAt } : {}),
  ...((s.state === "stopped" || s.state === "stopping") && s.stopReason ? { stopReason: s.stopReason } : {}),
  seconds: secondsAwake(s, now),
  ...(s.run ? { run: s.run } : {}),
  ...(s.ports?.length ? { ports: s.ports } : {})
});
