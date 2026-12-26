// Halterio updates on the person's own computers (src/ui/computers): which version each
// one runs, whether a newer one is out or already installed, and updating it from here, as
// the desktop's Settings → Devices → Updates does (crates/ui/src/settings/device_updates.rs).
//
// Cloud computers update on their own path (`backend.updateComputer`) and are not asked.

import type { ReadableStore } from "../../store";
import type { Loadable } from "../backend";

/** The phrase in "Couldn’t …" while reading a computer's update status. */
export const loadUpdatesAction = (name: string): string => `check for updates on ${name}`;
/** The phrase in "Couldn’t …" for `apply`. */
export const applyUpdateAction = (name: string): string => `update Halterio on ${name}`;

/** One `UpdateStatus` item (crates/update `UpdateStatus`, camelCase). */
export interface UpdateStatus {
  /** The version the engine runs now. */
  currentVersion: string;
  /** The newest release its checker saw. */
  latestVersion?: string;
  /** `latestVersion` is newer than `currentVersion`. */
  updateAvailable: boolean;
  /** The last successful check, ms since the epoch. */
  checkedAt?: number;
  /** The last check failed. */
  error?: string;
  /** `ApplyUpdate` works there. False on older engines: update on that computer itself. */
  remoteApply: boolean;
  /** Why that install can't update itself right now, a sentence for people. Only with `remoteApply`. */
  remoteApplyBlocker?: string;
  /** A newer version is installed than the one running: `ApplyUpdate` only restarts into it. */
  installedVersion?: string;
}

/** `ApplyUpdate`'s reply. */
export interface ApplyUpdateResult {
  /** The version it installed or restarts into. */
  version: string;
  how?: "restart" | "app" | "install";
}

export interface UpdatesApi {
  /**
   * The computer's update status, kept current while subscribed: the first item, then
   * every change. `idle` while no engine can reach it (offline).
   * RPC: `UpdateStatus {}` (stream) on that computer (forwarded with `targetDeviceId`).
   */
  watch(deviceId: string): ReadableStore<Loadable<UpdateStatus>>;
  /**
   * Download, install and restart Halterio there (or only restart into `installedVersion`).
   * Takes minutes. With `onlyIfIdle`, rejects with code `busy` while sessions or terminal
   * programs run there: ask, then call again without it. Needs the `drive` scope.
   * RPC: `ApplyUpdate {onlyIfIdle?}` on that computer.
   */
  apply(deviceId: string, opts?: { onlyIfIdle?: boolean }): Promise<ApplyUpdateResult>;
}

/** `ApplyUpdate` downloads first: give it ten minutes. */
export const APPLY_UPDATE_TIMEOUT_MS = 10 * 60_000;

const text = (v: unknown): string | undefined => (typeof v === "string" && v.trim() ? v.trim() : undefined);

/** One `UpdateStatus` item, or undefined when it isn't one. Unknown fields are ignored. */
export function parseUpdateStatus(value: unknown): UpdateStatus | undefined {
  if (!value || typeof value !== "object") return undefined;
  const v = value as Record<string, unknown>;
  const currentVersion = text(v.currentVersion);
  if (currentVersion === undefined) return undefined;
  const out: UpdateStatus = { currentVersion, updateAvailable: v.updateAvailable === true, remoteApply: v.remoteApply === true };
  const latest = text(v.latestVersion);
  if (latest !== undefined) out.latestVersion = latest;
  if (typeof v.checkedAt === "number" && v.checkedAt > 0) out.checkedAt = v.checkedAt;
  const error = text(v.error);
  if (error !== undefined) out.error = error;
  const blocker = text(v.remoteApplyBlocker);
  if (blocker !== undefined) out.remoteApplyBlocker = blocker;
  const installed = text(v.installedVersion);
  if (installed !== undefined) out.installedVersion = installed;
  return out;
}

/** `ApplyUpdate`'s reply; a reply without a version reads as "update". */
export function parseApplyResult(value: unknown): ApplyUpdateResult {
  const v = (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
  const out: ApplyUpdateResult = { version: text(v.version) ?? "update" };
  if (v.how === "restart" || v.how === "app" || v.how === "install") out.how = v.how;
  return out;
}
