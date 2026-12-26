// Halterio updates on the computers page: what each of the person's own computers offers
// (the row under its name), the update itself (only if idle first, then after the person
// agrees to stop what runs there), and "Updating…" until the computer comes back on the new
// version. Wording as on the desktop's Settings → Devices → Updates
// (crates/ui/src/settings/device_updates.rs). Cloud computers update on their own path.

import type { ApplyUpdateResult, UpdateStatus } from "../../lib/backend/apis/updates";
import { BackendError } from "../../lib/backend/backend";
import type { DeviceView } from "../../lib/model/view";
import { createStore } from "../../lib/store";

/** A computer whose Halterio this page can update: one that runs agents and isn't a Cloud computer. */
export const updatable = (d: DeviceView): boolean => d.canHost && !d.isCloud;

/** "0.9.0", without a leading "v". */
export const bare = (version: string): string => version.trim().replace(/^v/, "");

/** An update this browser started and hasn't seen finish. */
export interface PendingUpdate {
  /** The version the engine ran when it started. */
  from: string;
  /** What its `devices` row said then. */
  fromDevice?: string;
  /** The version it goes to (the reply's, once it answered). */
  to: string;
  /** When `ApplyUpdate` answered; unset while it runs (downloads take minutes). */
  answeredAt?: number;
}

/** Give up on "Updating…" this long after the computer said it restarts. */
export const PENDING_MS = 5 * 60_000;

/** What a computer's row offers. */
export type UpdateRow =
  /** Nothing known yet, or up to date. */
  | { kind: "none" }
  /** `label`: "Update to 0.9.0". */
  | { kind: "apply"; label: string; note: string }
  /** A newer version is installed; updating only restarts into it. */
  | { kind: "finish"; label: string; note: string }
  /** That install can't update itself right now: its own sentence. */
  | { kind: "blocked"; note: string }
  /** Only that computer can update it (an older engine, or a desktop app before remote updates). */
  | { kind: "elsewhere"; note: string }
  | { kind: "updating"; note: string };

const period = (text: string): string => (/[.!?…]$/.test(text.trim()) ? text.trim() : `${text.trim()}.`);

export function updateRow(name: string, status: UpdateStatus | undefined, pending: PendingUpdate | undefined): UpdateRow {
  if (pending) return { kind: "updating", note: `Updating to ${bare(pending.to)}… ${name} restarts and is back in a moment.` };
  if (!status) return { kind: "none" };
  const installed = status.installedVersion !== undefined ? bare(status.installedVersion) : undefined;
  const latest = status.updateAvailable && status.latestVersion !== undefined ? bare(status.latestVersion) : undefined;
  if (installed === undefined && latest === undefined) return { kind: "none" };
  const news = installed !== undefined ? `Halterio ${installed} is installed and starts when Halterio restarts.` : `Halterio ${latest} is available.`;
  if (!status.remoteApply) return { kind: "elsewhere", note: `${news} Update Halterio on ${name} from its window.` };
  // A restart into what's already installed writes nothing, so a blocker (a read-only
  // location, say) doesn't stand in its way.
  if (installed !== undefined) return { kind: "finish", label: "Finish updating", note: news };
  if (status.remoteApplyBlocker !== undefined) return { kind: "blocked", note: `${news} ${period(status.remoteApplyBlocker.replace(/(\w)'(\w)/g, "$1’$2"))}` };
  return { kind: "apply", label: `Update to ${latest}`, note: news };
}

/** The version that row updates to. */
export function targetVersion(status: UpdateStatus): string {
  return bare(status.installedVersion ?? status.latestVersion ?? status.currentVersion);
}

/** The confirmation when something runs there. */
export const busyQuestion = (name: string): { title: string; body: string; confirm: string } => ({
  title: `Update Halterio on ${name}?`,
  body: `Updating restarts Halterio on ${name}, which stops its running sessions.`,
  confirm: "Update anyway",
});

/**
 * Update a computer: first only if nothing runs there; when something does, ask, then
 * again without waiting. Resolves undefined when the person said no. Other failures reject
 * (show them with `toastError`).
 */
export async function runUpdate(deps: { apply(opts: { onlyIfIdle?: boolean }): Promise<ApplyUpdateResult>; confirm(): Promise<boolean> }): Promise<ApplyUpdateResult | undefined> {
  try {
    return await deps.apply({ onlyIfIdle: true });
  } catch (error) {
    if (!(error instanceof BackendError) || error.code !== "busy") throw error;
  }
  if (!(await deps.confirm())) return undefined;
  return deps.apply({});
}

/** The update finished: the engine or its `devices` row reports another version than when it started. */
export function pendingDone(pending: PendingUpdate, status: UpdateStatus | undefined, deviceVersion: string | undefined, now: number): boolean {
  if (status && bare(status.currentVersion) !== bare(pending.from)) return true;
  if (deviceVersion !== undefined && pending.fromDevice !== undefined && bare(deviceVersion) !== bare(pending.fromDevice)) return true;
  return pending.answeredAt !== undefined && now - pending.answeredAt > PENDING_MS;
}

/** Updates in progress, by device id. Module-wide, so leaving the page and coming back keeps "Updating…". */
export const pendingUpdates = createStore<ReadonlyMap<string, PendingUpdate>>(new Map());

export function setPending(deviceId: string, pending: PendingUpdate | undefined): void {
  pendingUpdates.update((all) => {
    const next = new Map(all);
    if (pending) next.set(deviceId, pending);
    else next.delete(deviceId);
    return next;
  });
}
