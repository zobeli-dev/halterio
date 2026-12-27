/**
 * The Cloud of a person who deletes their account
 * (docs/design/account-deletion.md §5): which machines they are asked about,
 * and each one going or staying as they said.
 *
 * Until it is over this Cloud is **held** ([`Hold`]): it does nothing by
 * itself any more but go on with deletes that had begun, nothing is made, and
 * whoever asks, only what they said to delete is ([`mayGo`]). A machine that
 * was stopped long enough to be deleted, or whose computer goes, may be one
 * they keep.
 *
 * Only what they said to delete is deleted, the way it always is here: each
 * kind's own delete, its workflow and its retries. The deletion looks in every
 * now and then ([`leaveMachines`]) until nothing more can be done.
 */
import type { ConnectionBook, MachineHandle, Refusal } from "./connections";
import type { MachineKind, OpenCreate, OpenCreates } from "./creates";
import { PARALLEL, PASS_SHARE, mapLimit } from "./pace";
import { providerName } from "./providers";
import { providerMachineName } from "./sandbox-provider";

/** A machine as the person is asked about it. */
export interface LeavingMachine {
  readonly id: string;
  readonly kind: MachineKind;
  readonly name: string;
  /** The cloud provider it is at, by name. */
  readonly provider: string;
  /** What the provider calls it: several may have one name here. None while
   * it is being made. */
  readonly providerId?: string;
  /** The workspace it is in, for someone with machines in more than one. */
  readonly workspace?: string;
  /** It runs now. */
  readonly running: boolean;
  /** In the person's own account there, so they may keep it. Otherwise it is
   * on Halterio's, and goes. */
  readonly keepable: boolean;
  /** It is just being exchanged for one of another size, which deletes it:
   * nothing can be said about it until that is over. */
  readonly replacing?: true;
}

/** The ids of their machines, each in one of the two. */
export interface Choice {
  readonly keep: readonly string[];
  readonly delete: readonly string[];
}

/** What a deletion holds a Cloud by. */
export interface Hold {
  /** The deletion. */
  readonly id: string;
  readonly choice: Choice;
  /** The deletion hasn't begun, and may not after all: from then on the
   * directory is asked (deletion-directory.ts). Without it, for good. */
  readonly until?: number;
}

/** One that is still at its provider though they didn't say to keep it: it
 * wouldn't be deleted, or was made after they had chosen. Whoever has the
 * deletion's id is told, so `name` is only what kind it is: its own may be a
 * repository's or a session's. */
export interface MachineLeft {
  readonly name: string;
  readonly provider: string;
  /** What the provider calls it. */
  readonly id: string;
  /** Nobody heard whether it was made, and the provider can't be asked any
   * more; `id` is the name it would have there. */
  readonly unsure?: true;
}

/** How far they are. */
export interface Leaving {
  /** Another look may find more done. */
  readonly pending: boolean;
  readonly left: readonly MachineLeft[];
}

export interface LeavingHost {
  readonly connections: ConnectionBook;
  readonly creates: OpenCreates;
  /** Whether a machine that only `create` knows may be deleted. */
  mayDelete(create: OpenCreate): boolean;
  machines(): readonly MachineHandle[];
}

const KIND_NAMES: Record<MachineKind, string> = { computer: "Cloud computer", sandbox: "Cloud sandbox", session: "Cloud chat" };

/** On Halterio's own account, from before people connected theirs. */
const ours = (m: MachineHandle): boolean => m.connectionId === undefined;

/** Whether a delete of `m` may begin while this Cloud is held. */
export const mayGo = (m: MachineHandle, chosen: ReadonlySet<string>): boolean => m.leaving || ours(m) || chosen.has(m.id);

/** To whoever asks a held Cloud for something new. */
export const accountLeaving = (): Refusal => ({ ok: false, status: 409, error: "account_leaving", message: "Your account is being deleted." });

/** Whether `choice` says what becomes of each of `machines`, and names none to
 * keep that isn't there, or won't be in a moment. */
export const answered = (machines: readonly LeavingMachine[], choice: Choice): boolean => {
  const [keep, remove, there] = [new Set(choice.keep), new Set(choice.delete), new Set(machines.map((m) => m.id))];
  return machines.every((m) => !m.replacing && (m.keepable && keep.has(m.id)) !== remove.has(m.id)) && choice.keep.every((id) => there.has(id));
};

/** Every one there is, or is being made. Not one that is being deleted
 * already; and a record that never got a machine holds nothing. */
export const leavingMachines = (host: LeavingHost): LeavingMachine[] =>
  host
    .machines()
    .filter((m) => !m.leaving && (m.sandboxId !== undefined || m.busy))
    .map((m) => ({
      id: m.id,
      kind: m.kind,
      name: m.name,
      provider: providerName(m.provider),
      ...(m.sandboxId === undefined ? {} : { providerId: m.sandboxId }),
      running: m.running,
      keepable: !ours(m),
      ...(m.replacing ? { replacing: true } : {})
    }));

/** Delete what they said to delete, and touch nothing else. Again and again,
 * until nothing is `pending`. */
export const leaveMachines = async (host: LeavingHost, choice: Choice): Promise<Leaving> => {
  const { connections, creates } = host;
  const [chosen, keep] = [new Set(choice.delete), new Set(choice.keep)];
  const goes = (m: MachineHandle) => mayGo(m, chosen);
  // A chat's own delete interrupts whatever is under way with it.
  const next = host.machines().filter((m) => goes(m) && !m.leaving && (!m.busy || m.kind === "session"));
  await mapLimit(next.slice(0, PASS_SHARE), PARALLEL, (m) => m.remove());

  let pending = false;
  const left: MachineLeft[] = [];
  const seen = (provider: string, kind: MachineKind, sandboxId: string | undefined) => {
    if (sandboxId !== undefined) left.push({ name: KIND_NAMES[kind], provider: providerName(provider), id: sandboxId });
  };
  for (const m of host.machines()) {
    // Where the provider doesn't let Halterio in any more, waiting won't
    // help. One that stays only finishes what it is at: a create that finds
    // its record gone deletes what it made.
    pending ||= goes(m) ? await connections.reachable(m) : m.busy;
    if (!keep.has(m.id) || goes(m)) seen(m.provider, m.kind, m.sandboxId);
  }
  for (const c of creates.all()) {
    // Still being made, looked for or deleted.
    pending ||= c.endedAt === undefined || ((c.sandboxId === undefined || host.mayDelete(c)) && (await connections.reachable(c)));
    if (c.sandboxId !== undefined) seen(c.provider, c.kind, c.sandboxId);
    else left.push({ name: KIND_NAMES[c.kind], provider: providerName(c.provider), id: providerMachineName(c.key), unsure: true });
  }
  return { pending, left };
};
