/**
 * The Cloud of a person who deletes their account
 * (docs/design/account-deletion.md §5): which machines they are asked about,
 * and each one going as they chose while its provider still lets Halterio in.
 *
 * Deleting is what it always is here: each kind's own delete, its workflow and
 * its retries. The deletion looks in every now and then ([`leaveMachines`])
 * until nothing more can be done.
 */
import type { ConnectionBook, MachineHandle } from "./connections";
import type { MachineKind, OpenCreates } from "./creates";
import { PARALLEL, PASS_SHARE, mapLimit } from "./pace";
import { providerName } from "./providers";

/** A machine as the person is asked about it. */
export interface LeavingMachine {
  readonly id: string;
  readonly kind: MachineKind;
  readonly name: string;
  /** The cloud provider it is at, by name. */
  readonly provider: string;
  /** It runs now. */
  readonly running: boolean;
  /** In the person's own account there, so they may keep it. Otherwise it is
   * on Halterio's, and goes. */
  readonly keepable: boolean;
}

/** One that is still at its provider, for the person to delete there. */
export interface MachineLeft {
  readonly name: string;
  readonly provider: string;
  /** What the provider calls it. */
  readonly id: string;
}

/** How far they are. */
export interface Leaving {
  /** Another look may find more done. */
  readonly pending: boolean;
  /** Not deleted, or not yet. */
  readonly left: readonly MachineLeft[];
}

export interface LeavingHost {
  readonly connections: ConnectionBook;
  readonly creates: OpenCreates;
  /** Sandboxes before the computers that host them. */
  machines(): readonly MachineHandle[];
}

const KIND_NAMES: Record<MachineKind, string> = { computer: "Cloud computer", sandbox: "Cloud sandbox", session: "Cloud chat" };

const keepable = (m: MachineHandle): boolean => m.connectionId !== undefined;

/** Every one there is, or is being made. A record that never got a machine
 * holds nothing. */
export const leavingMachines = (host: LeavingHost): LeavingMachine[] =>
  host
    .machines()
    .filter((m) => m.sandboxId !== undefined || m.busy)
    .map((m) => ({ id: m.id, kind: m.kind, name: m.name, provider: providerName(m.provider), running: m.running, keepable: keepable(m) }));

/** Keep those in `keep`, by forgetting them; delete the others. Again and
 * again, until nothing is `pending`. */
export const leaveMachines = async (host: LeavingHost, keep: ReadonlySet<string>): Promise<Leaving> => {
  const { connections, creates } = host;
  const kept = (m: MachineHandle) => keepable(m) && keep.has(m.id);
  for (const m of host.machines()) if (kept(m) && !m.busy) await m.forget();
  // A computer takes the sandboxes it hosts with it: first, every one that is
  // to be kept is out of its reach.
  if (!host.machines().some(kept)) {
    // A chat's own delete interrupts whatever is under way with it.
    const next = host.machines().filter((m) => !m.leaving && (!m.busy || m.kind === "session"));
    await mapLimit(next.slice(0, PASS_SHARE), PARALLEL, (m) => m.remove());
  }
  let pending = false;
  const left: MachineLeft[] = [];
  const see = async (m: { readonly provider: string; readonly connectionId?: string }, name: string, sandboxId: string | undefined, keeping = false) => {
    // Where the provider doesn't let Halterio in any more, waiting won't help.
    pending ||= await connections.reachable(m);
    if (sandboxId !== undefined && !keeping) left.push({ name, provider: providerName(m.provider), id: sandboxId });
  };
  for (const m of host.machines()) await see(m, m.name, m.sandboxId, kept(m));
  for (const c of creates.all()) await see(c, KIND_NAMES[c.kind], c.sandboxId);
  return { pending, left };
};
