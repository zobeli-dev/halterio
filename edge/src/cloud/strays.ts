/**
 * Machines that may still run although nothing uses them: a create, a start,
 * a wake or a stop failed and left its record in `error`. The person is
 * billed for each, so the CloudAccount's alarm asks for the stop again until
 * the provider says the machine is at rest. One mechanism for sessions,
 * computers and sandboxes; each record carries [`Stray`]'s two fields.
 */
import type { ConnectionBook } from "./connections";
import type { Pass } from "./pace";
import { SandboxError, type SandboxProvider } from "./sandbox-provider";

export interface Stray {
  /** Its machine may be running for nothing: make sure it isn't then. */
  stopRetryAt?: number;
  stopAttempts?: number;
}

const STOP_RETRY_MS = [2 * 60_000, 5 * 60_000, 15 * 60_000, 60 * 60_000];

export const mayRun = (record: Stray): boolean => record.stopRetryAt !== undefined;

/** Its lifecycle failed. The workflow has asked for a stop where it could:
 * look first a little later. */
export const suspect = (record: Stray, at: number = Date.now() + STOP_RETRY_MS[0]!): void => {
  record.stopRetryAt = at;
  record.stopAttempts = 0;
};

/** Another try didn't bring it to rest: when the next one is. */
export const retryStop = (record: Stray, now: number): void => {
  const attempts = (record.stopAttempts ?? 0) + 1;
  record.stopAttempts = attempts;
  record.stopRetryAt = now + STOP_RETRY_MS[Math.min(attempts, STOP_RETRY_MS.length) - 1]!;
};

/** It is at rest, or in use again. */
export const cleared = (record: Stray): void => {
  record.stopRetryAt = undefined;
  record.stopAttempts = undefined;
};

/** How a machine was found: at rest, no longer there, in the provider's own
 * error state (which nothing can stop), or running still. */
export type Found = "stopped" | "gone" | "broken" | "running";

/** Look, and ask for a stop if it runs. */
const stopMachine = async (provider: SandboxProvider, sandboxId: string, live: () => boolean): Promise<Found> => {
  try {
    const { state } = await provider.get(sandboxId);
    if (state === "stopped") return "stopped";
    if (state === "deleted") return "gone";
    if (state === "error") return "broken";
    // A person's Start in the meantime wins.
    if (state !== "stopping" && live()) await provider.stop(sandboxId);
  } catch (e) {
    if (e instanceof SandboxError && e.kind === "notFound") return "gone";
    console.warn("cloud: stopping an unused machine failed", sandboxId, e instanceof SandboxError ? `${e.provider} ${e.providerCode}` : String(e));
  }
  return "running";
};

/** A record with a machine, as the pass below sees it. */
export interface StrayMachine {
  readonly record: Stray;
  readonly sandboxId: string;
  readonly machine: { readonly provider: string; readonly connectionId?: string };
  /** The record still is what it was: nothing began on it meanwhile. */
  live(): boolean;
  settled(found: Exclude<Found, "running">): void;
  save(): Promise<void>;
}

/** Those that are due. */
export const stopStrays = (connections: ConnectionBook, machines: readonly StrayMachine[], pass: Pass): Promise<void> =>
  pass.each(
    machines,
    (m) => (m.live() ? m.record.stopRetryAt : undefined),
    async (m) => {
      const { now } = pass;
      const { record } = m;
      if (!m.live()) return;
      const reachable = await connections.reachable(m.machine);
      if (!m.live()) return;
      const provider = connections.provider(m.machine, "cleanup");
      if (!reachable) {
        record.stopRetryAt = connections.nextTry(m.machine, now);
      } else if (!provider) {
        // Halterio's own account, closed: nothing of it runs.
        cleared(record);
      } else {
        const found = await stopMachine(provider, m.sandboxId, m.live);
        if (!m.live()) return;
        if (found === "running") {
          retryStop(record, now);
        } else {
          cleared(record);
          m.settled(found);
        }
      }
      await m.save();
    }
  );
