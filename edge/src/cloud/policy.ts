/**
 * Pure decisions behind the Cloud device lifecycle (docs/design/cloud-device.md),
 * kept free of Workers APIs so the Node unit tier covers them directly: when
 * an idle device sleeps, when a runner token timestamp is acceptable, and
 * the deterministic workflow ids.
 * Provider-neutral: sandbox states come normalized from sandbox-provider.ts.
 */

import { SILENT_MAX_MS } from "./cloud-use";
import type { SandboxMachine } from "./sandbox-provider";

export type CloudState =
  | "off"
  | "provisioning"
  | "starting"
  | "ready"
  | "sleeping"
  | "stopping"
  | "error"
  | "deleting";

/** Per-session lifecycle workflows. */
export type WorkflowKind = "provision" | "wake" | "sleep" | "delete";

/** The CloudAccount DO's name. Keyed by the caller's own (org, user): a user
 * can only ever address their own Cloud account and sessions. */
export const cloudAccountName = (orgId: string, userId: string): string => `cloud1/${orgId}/${userId}`;

/** Cloud device ids (logical and session) are minted by the DO: `cloud-{uuid}`. */
export const CLOUD_DEVICE_PREFIX = "cloud-";

export const newCloudDeviceId = (): string => `${CLOUD_DEVICE_PREFIX}${crypto.randomUUID()}`;

/** Deterministic per (device, generation): a double click or a retried
 * `create` lands on the same instance instead of running two lifecycles. */
export const workflowInstanceId = (kind: WorkflowKind, deviceId: string, generation: number): string =>
  `${kind === "provision" ? "prov" : kind}-${deviceId}-${generation}`;

/** Runner token timestamps: within ±120 s of now and strictly increasing. */
export const TOKEN_WINDOW_MS = 120_000;

export const tokenTimestampCheck = (
  ts: number,
  lastAccepted: number | undefined,
  now: number
): "ok" | "stale" | "replay" => {
  if (!Number.isSafeInteger(ts) || Math.abs(now - ts) > TOKEN_WINDOW_MS) return "stale";
  if (lastAccepted !== undefined && ts <= lastAccepted) return "replay";
  return "ok";
};

/** Runners heartbeat every 60 s; three missed beats = the engine is gone and
 * whatever it last reported (active runs, clients) no longer holds. */
export const HEARTBEAT_STALE_MS = 3 * 60_000;

export interface IdleInput {
  readonly now: number;
  /** null: never for being idle. */
  readonly idleMs: number | null;
  /** Last time anything kept the device busy (or it became ready). */
  readonly lastActiveAt: number | undefined;
  readonly lastHeartbeatAt: number | undefined;
  readonly activeRuns: number;
  readonly clients: number;
}

/** When a running session is looked at next. Never stopped for being idle, it
 * is only once its engine has said nothing for `SILENT_MAX_MS`: nothing works
 * on it then, and a send wakes it. */
export const sessionCheckAt = (s: { readonly lastActiveAt?: number; readonly lastHeartbeatAt?: number }, idleMs: number | null): number =>
  idleMs === null ? Math.max(s.lastHeartbeatAt ?? 0, s.lastActiveAt ?? 0) + SILENT_MAX_MS : (s.lastActiveAt ?? 0) + idleMs;

export type IdleDecision = { readonly sleep: true } | { readonly sleep: false; readonly checkAt: number };

/**
 * Sleep after `idleMs` with no active runs, no connected clients and no
 * heartbeat change. A stale heartbeat's "busy" report is ignored — a dead
 * engine must not hold a billed sandbox awake forever.
 */
export const idleDecision = (input: IdleInput): IdleDecision => {
  const { now, idleMs } = input;
  if (idleMs === null) {
    const checkAt = sessionCheckAt(input, null);
    return now >= checkAt ? { sleep: true } : { sleep: false, checkAt };
  }
  const fresh =
    input.lastHeartbeatAt !== undefined && now - input.lastHeartbeatAt < HEARTBEAT_STALE_MS;
  if (fresh && (input.activeRuns > 0 || input.clients > 0)) {
    return { sleep: false, checkAt: now + idleMs };
  }
  const since = input.lastActiveAt ?? 0;
  if (now - since >= idleMs) return { sleep: true };
  return { sleep: false, checkAt: since + idleMs };
};

/** Where a provider stops a machine by itself, that is pushed out while the
 * machine is to stay up: at most this often. */
export const TTL_EXTEND_EVERY_MS = 10 * 60_000;

/** A busy one, and an idle one that the person lets run on for longer than
 * the provider would (`idleMs`; null: for ever). */
export const shouldExtendTtl = (input: {
  readonly ttlSeconds: number | null;
  readonly busy: boolean;
  readonly idleMs: number | null;
  readonly lastExtendedAt: number | undefined;
  readonly now: number;
}): boolean => {
  if (input.ttlSeconds === null) return false;
  const ttlMs = input.ttlSeconds * 1000;
  const since = input.now - (input.lastExtendedAt ?? 0);
  if (input.busy) return since >= TTL_EXTEND_EVERY_MS;
  return (input.idleMs === null || input.idleMs > ttlMs / 2) && since >= Math.max(TTL_EXTEND_EVERY_MS, ttlMs / 3);
};

/** `CLOUD_TTL_SECONDS`: unset/empty/"null" = no auto-stop. */
export const parseTtlSeconds = (raw: string | undefined): number | null => {
  if (raw === undefined || raw.trim() === "" || raw.trim() === "null") return null;
  const n = Number(raw);
  return Number.isInteger(n) && n > 0 ? n : null;
};

/** A sandbox size by name, or undefined. */
export const machineName = (raw: unknown): SandboxMachine | undefined =>
  raw === "small" || raw === "default" || raw === "large" || raw === "xlarge" ? raw : undefined;

/** `CLOUD_MACHINE`: the session sandbox size (default "default"). */
export const parseMachine = (raw: string | undefined): SandboxMachine => machineName(raw) ?? "default";

const FIRST_REPORT_GRACE_MS = 60_000;

/** Session states that hold a running machine. */
export const AWAKE_STATES: ReadonlySet<CloudState> = new Set(["provisioning", "starting", "ready"]);

/** What making room looks at (cloud-use.ts `makeRoom`). */
export interface AwakeSession {
  readonly state: CloudState;
  readonly awakeSince?: number;
  readonly lastActiveAt?: number;
  readonly lastHeartbeatAt?: number;
  readonly activeRuns: number;
  readonly clients: number;
}

/**
 * Since when a session's machine has had nothing to do; undefined while it is
 * in use, or not `ready`. Idle: no active run and no client requests in its
 * last heartbeat, or an engine that has stopped heartbeating, whose report no
 * longer holds.
 */
export const sessionIdleSince = (s: AwakeSession, now: number): number | undefined => {
  if (s.state !== "ready") return undefined;
  const last = s.lastActiveAt ?? 0;
  // Just came up and hasn't reported yet: its first command may be about to
  // run, so give it a minute before it counts as idle.
  const heard = s.lastHeartbeatAt !== undefined && s.lastHeartbeatAt >= (s.awakeSince ?? 0) ? s.lastHeartbeatAt : undefined;
  if (heard === undefined) return now - last >= FIRST_REPORT_GRACE_MS ? last : undefined;
  const idle = now - heard >= HEARTBEAT_STALE_MS || (s.activeRuns === 0 && s.clients === 0);
  return idle ? last : undefined;
};
