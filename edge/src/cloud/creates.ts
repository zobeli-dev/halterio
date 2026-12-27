/**
 * Machines on their way (docs/design/cloud-providers.md §4). A create is
 * written down before its workflow starts and crossed out once its machine is
 * on a record, or certainly isn't there. In between the machine may exist
 * with nobody naming it: the chat was deleted meanwhile, the provider's
 * answer was lost, or a superseded one couldn't be deleted. So
 *
 * - a cloud provider isn't disconnected while a create is at work with its
 *   credential, and
 * - a create that ended without an answer is looked up by its key: its record
 *   takes the machine, or the machine is deleted.
 */
import type { ConnectionBook } from "./connections";
import { PARALLEL, mapLimit, type Pass } from "./pace";
import { SandboxError, providerMachineName, type CreateKey } from "./sandbox-provider";

export type MachineKind = "session" | "computer" | "sandbox";

export interface OpenCreate {
  /** The provider idempotency key; unique per create. */
  readonly key: string;
  readonly kind: MachineKind;
  /** The chat, computer or sandbox it is for. */
  readonly recordId: string;
  readonly provider: string;
  readonly connectionId: string;
  readonly at: number;
  /** Its machine, once known and not on a record. */
  sandboxId?: string;
  /** Its workflow is done with it and doesn't know: look for it then. */
  endedAt?: number;
  lookAt?: number;
  attempts?: number;
}

/** What a create is known by at the provider: how it is made, and found
 * again when its answer was lost. */
export const createKey = (what: { readonly kind: MachineKind; readonly recordId: string; readonly key: string }): CreateKey => ({
  idempotencyKey: what.key,
  name: providerMachineName(what.key),
  labels: { halterio: what.kind, "halterio-id": what.recordId }
});

export const sessionCreateKey = (deviceId: string, generation: number): string => `${deviceId}-g${generation}`;
/** A computer's or a sandbox's. */
export const recordCreateKey = (id: string, generation: number): string => `${id}-${generation}`;

const PREFIX = "create:";
/** Past every retry of its workflow: it won't report any more. */
const LOST_AFTER_MS = 45 * 60_000;
/** "Not there" is believed this long after the last try: the provider may
 * still be making it. */
const SETTLED_AFTER_MS = 5 * 60_000;
const RETRY_MS = [60_000, 5 * 60_000, 15 * 60_000, 60 * 60_000];
/** One that may not go: this Cloud is erased long before. */
const SPARED_MS = 30 * 24 * 60 * 60_000;

/** What the CloudAccount lends. */
export interface CreateHost {
  readonly storage: DurableObjectStorage;
  readonly connections: ConnectionBook;
  /** The record takes the machine, if it is still without one. */
  take(create: OpenCreate, sandboxId: string): Promise<boolean>;
  /** Some record has this machine. */
  held(sandboxId: string): boolean;
  /** Whether one that nobody names may go. While the person's account is
   * being deleted, not where its record is one they keep (leaving.ts). */
  mayDelete(create: OpenCreate): boolean;
  armAlarm(): Promise<void>;
}

export class OpenCreates {
  private readonly open = new Map<string, OpenCreate>();

  constructor(private readonly host: CreateHost) {}

  /** Inside the DO's blockConcurrencyWhile. */
  async load(): Promise<void> {
    for (const [, create] of await this.host.storage.list<OpenCreate>({ prefix: PREFIX })) this.open.set(create.key, create);
  }

  private async save(create: OpenCreate): Promise<void> {
    await this.host.storage.put(`${PREFIX}${create.key}`, create);
    await this.host.armAlarm();
  }

  /** Known here from the call on; saved once it resolves. */
  begin(create: Pick<OpenCreate, "key" | "kind" | "recordId" | "provider" | "connectionId">): Promise<void> {
    const entry: OpenCreate = { ...create, at: Date.now() };
    this.open.set(entry.key, entry);
    return this.save(entry);
  }

  /** Its machine is on a record, or there is none. */
  async end(key: string): Promise<void> {
    if (!this.open.delete(key)) return;
    await this.host.storage.delete(`${PREFIX}${key}`);
  }

  /** Its workflow is over and can't say; `sandboxId`: there is one, and it
   * couldn't be deleted. */
  async lose(key: string, sandboxId?: string): Promise<void> {
    const create = this.open.get(key);
    if (!create) return;
    create.endedAt = Date.now();
    create.lookAt = create.endedAt + RETRY_MS[0]!;
    if (sandboxId) create.sandboxId = sandboxId;
    await this.save(create);
  }

  /** Its workflow failed. Where that said nothing of its create (it never
   * got to it, or its report was lost), the create is no longer at work. */
  async over(key: string): Promise<void> {
    if (this.open.get(key)?.endedAt === undefined) await this.lose(key);
  }

  all(): OpenCreate[] {
    return [...this.open.values()];
  }

  /** Whether a create is at work in an account at `provider`. */
  making(provider: string): boolean {
    return [...this.open.values()].some((c) => c.provider === provider && c.endedAt === undefined);
  }

  /** Whether another create for the same record is at work. */
  private atWork(create: OpenCreate): boolean {
    return [...this.open.values()].some((c) => c !== create && c.recordId === create.recordId && c.kind === create.kind && c.endedAt === undefined);
  }

  /** Machines known to be there with no record naming them: billed, until
   * they are deleted. */
  unnamed(): OpenCreate[] {
    return [...this.open.values()].filter((c) => c.endedAt !== undefined && c.sandboxId !== undefined);
  }

  private dueAt(create: OpenCreate): number {
    return create.lookAt ?? create.at + LOST_AFTER_MS;
  }

  dueTimes(): number[] {
    return [...this.open.values()].map((c) => this.dueAt(c));
  }

  alarm(pass: Pass): Promise<void> {
    return pass.each(
      [...this.open.values()],
      (create) => this.dueAt(create),
      async (create) => {
        if (this.open.get(create.key) === create) await this.look(create, pass.now);
      }
    );
  }

  /** Bring the open ones of a provider that works again forward. */
  hurry(now: number): void {
    for (const create of this.open.values()) if (create.lookAt !== undefined) create.lookAt = Math.min(create.lookAt, now);
  }

  /** Before a record makes another machine: the one its last create may have
   * left is looked for now. */
  async settle(which: Partial<Pick<OpenCreate, "provider" | "recordId">>): Promise<OpenCreate[]> {
    const mine = () =>
      [...this.open.values()].filter(
        (c) => c.endedAt !== undefined && (which.provider ?? c.provider) === c.provider && (which.recordId ?? c.recordId) === c.recordId
      );
    await mapLimit(mine(), PARALLEL, (create) => this.look(create, Date.now(), which.provider !== undefined));
    return mine();
  }

  /** Their machines stay in the person's account. */
  async forget(provider: string): Promise<void> {
    for (const create of [...this.open.values()]) if (create.provider === provider) await this.end(create.key);
  }

  private async look(create: OpenCreate, now: number, final = false): Promise<void> {
    const { connections } = this.host;
    const machine = { provider: create.provider, connectionId: create.connectionId };
    const live = () => this.open.get(create.key) === create;
    create.endedAt ??= now;
    if (!(await connections.reachable(machine))) {
      create.lookAt = connections.nextTry(machine, now);
      if (live()) await this.save(create);
      return;
    }
    const provider = connections.provider(machine, "cleanup");
    // Disconnected with its machines kept there.
    if (!provider) return this.end(create.key);
    let id = create.sandboxId;
    try {
      id ??= await provider.lookup(createKey(create));
      if (!live()) return;
      if (id === undefined) {
        if (final || now - create.endedAt >= SETTLED_AFTER_MS) return await this.end(create.key);
        create.lookAt = create.endedAt + SETTLED_AFTER_MS;
        return await this.save(create);
      }
      if ((await this.host.take(create, id)) || this.host.held(id)) return await this.end(create.key);
      // One found by its name, while its record has another create at work:
      // that one's end says whose it is.
      if (create.sandboxId === undefined && this.atWork(create)) {
        create.lookAt = now + RETRY_MS[0]!;
        return await this.save(create);
      }
      create.sandboxId = id;
      if (!this.host.mayDelete(create)) {
        create.lookAt = now + SPARED_MS;
        return await this.save(create);
      }
      await provider.delete(id);
      return await this.end(create.key);
    } catch (e) {
      if (id !== undefined && e instanceof SandboxError && e.kind === "notFound") return this.end(create.key);
      // One that can't be deleted while it runs: next time it is stopped.
      if (id !== undefined && e instanceof SandboxError && e.kind === "conflict") await provider.stop(id).catch(() => undefined);
      console.warn("cloud: a machine nobody names isn't settled yet", create.key, e instanceof SandboxError ? e.providerCode : String(e));
      if (!live()) return;
      create.attempts = (create.attempts ?? 0) + 1;
      create.lookAt = now + RETRY_MS[Math.min(create.attempts, RETRY_MS.length) - 1]!;
      await this.save(create);
    }
  }
}
