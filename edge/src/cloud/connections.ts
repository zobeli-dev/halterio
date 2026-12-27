/**
 * The cloud providers a person has connected (docs/design/cloud-providers.md
 * §3, §4): the CloudAccount's connection records and the two defaults, and
 * the rules between them and the machines made on them. The credentials
 * themselves live in the vault; nothing here holds or stores one.
 *
 * One connection per provider at a time. Its id names one account at the
 * provider. Another account takes its place only once nothing of Halterio's
 * is left in the old one: its credential goes with it, and with that the only
 * way to stop what runs there. A machine is never looked up with another
 * account's credential, where "not found" would read as "deleted".
 */
import type { VaultRpc } from "../../vault/src/api";
import type { Env } from "../env";
import type { ErrorDetails } from "../http";
import type { MachineKind, OpenCreates } from "./creates";
import { accountLeaving } from "./leaving";
import { PARALLEL } from "./pace";
import {
  LeasedProvider,
  machineProvider,
  type CloudOwner,
  type ConnectionRef,
  type LeaseOptions
} from "./leased-provider";
import { givesSignIns, offeredProviders, providerDefinition, providerName } from "./providers";
import type { ProviderContext, ProviderDefinition, ProviderId, ProviderUse, VerifiedAccount } from "./providers/definition";
import {
  NOT_CONNECTED,
  SandboxError,
  needsReconnectMessage,
  refusedMessage,
  type ProviderSize,
  type SandboxCapabilities,
  type SandboxProvider
} from "./sandbox-provider";

export interface ConnectionRecord extends ConnectionRef {
  /** `cx-{uuid}`. */
  id: string;
  provider: ProviderId;
  /** What the person knows the account by. */
  account: string;
  /** The provider's id for it (`VerifiedAccount.accountKey`). */
  accountKey?: string;
  kind: "browser" | "key";
  status: "connected" | "needsReconnect";
  connectedAt: number;
  capabilities: SandboxCapabilities;
  context?: ProviderContext;
  /** Why it can't start machines, when last asked. */
  problem?: { readonly message: string; readonly billingUrl?: string };
  /** When the provider last answered about the credential. */
  verifiedAt: number;
  /** What runs by itself got no answer about a rejected one, this often in a
   * row, and asks again then. */
  silent?: number;
  askAgainAt?: number;
}

interface Stored {
  connections: ConnectionRecord[];
  /** What the person chose. Without a choice the first that can do it. */
  defaults: { computers?: string; sandboxes?: string };
  /** Halterio-account machines not looked up yet with a Boat connected. */
  adoptPending?: boolean;
}

const KEY = "connections";

/** A provider's answer about an account is trusted this long. */
export const VERIFY_EVERY_MS = 10 * 60_000;
/** One that said no is asked again sooner: it is what the person is fixing. */
export const VERIFY_AGAIN_MS = 30_000;
/** What runs by itself (idle stops, deletes) asks about a rejected credential
 * again this often: one odd answer mustn't leave machines running for good. */
export const RETRY_REJECTED_MS = 60 * 60_000;
/** ... and, while the provider gives no answer at all, after this long; the
 * last repeats. */
const RETRY_SILENT_MS = [VERIFY_AGAIN_MS, 2 * 60_000, 10 * 60_000, RETRY_REJECTED_MS];

/** Machines a new credential is asked for before it counts as another
 * account's. */
const ASKED_FOR = 100;

/** The size list every client reads. `rate` is always 1: released apps
 * require it. */
export interface MachineSize {
  readonly id: ProviderSize["id"];
  readonly vcpu: number;
  readonly memoryGb: number;
  readonly rate: 1;
  readonly price?: string;
}

export const machineSizes = (sizes: readonly ProviderSize[]): readonly MachineSize[] =>
  sizes.map(({ id, vcpu, memoryGb, price }) => ({ id, vcpu, memoryGb, rate: 1, ...(price ? { price } : {}) }));

/** Why a size that was asked for can't be had. */
export const noSuchSize = (provider: string, sizes: readonly MachineSize[]): string =>
  `Your ${provider} account has no machine of that size for this. It can make: ${sizes.map((s) => `${s.vcpu} cores, ${s.memoryGb} GB`).join("; ")}.`;

export interface ConnectionView {
  readonly id: string;
  readonly provider: string;
  readonly account: string;
  readonly kind: "browser" | "key";
  readonly status: "connected" | "needsReconnect";
  readonly connectedAt: number;
  readonly problem?: string;
  readonly computers: number;
  readonly sandboxes: number;
  readonly machines: readonly MachineSize[];
}

/** `GET /cloud/{org}/providers`. */
export interface CloudProvidersView {
  readonly providers: readonly {
    readonly id: string;
    readonly name: string;
    readonly uses: readonly ProviderUse[];
    readonly connect: readonly ("browser" | "key")[];
    readonly about: string;
    readonly costNote?: string;
    readonly keyUrl: string;
    readonly keyHint?: string;
    readonly keyPlaceholder?: string;
    readonly agentsUrl?: string;
    readonly agentsHint?: string;
    readonly billingUrl: string;
  }[];
  readonly connections: readonly ConnectionView[];
  readonly defaults: { readonly computers?: string; readonly sandboxes?: string };
}

/** A failure with what goes beside `{error, message}` in the answer. */
export interface Refusal {
  readonly ok: false;
  readonly status: number;
  readonly error: string;
  readonly message: string;
  readonly details?: ErrorDetails;
}
export type ConnectionResult<T> = { readonly ok: true; readonly value: T } | Refusal;

const refuse = (status: number, error: string, message: string, details?: Refusal["details"]): Refusal => ({
  ok: false,
  status,
  error,
  message,
  ...(details ? { details } : {})
});

export const notConnected = (): Refusal => refuse(402, "provider_not_connected", NOT_CONNECTED);
export const needsReconnect = (provider: string): Refusal =>
  refuse(402, "provider_needs_reconnect", needsReconnectMessage(`${providerName(provider)} no longer accepts Halterio’s access.`));
export const providerRefused = (message: string, billingUrl?: string): Refusal =>
  refuse(402, "provider_refused", refusedMessage(message), billingUrl ? { billingUrl } : undefined);

/** A provider's error as the answer to a request, when it is about the
 * account rather than the machine. */
export const providerRefusal = (e: unknown): Refusal | undefined => {
  if (!(e instanceof SandboxError)) return undefined;
  if (e.kind === "auth") return needsReconnect(e.provider);
  if (e.kind === "refused") return providerRefused(e.message, e.billingUrl);
  return undefined;
};

/** A machine record (session, computer, sandbox) as the connections see it. */
export interface MachineHandle {
  readonly use: ProviderUse;
  readonly kind: MachineKind;
  readonly id: string;
  /** What the person knows it by. */
  readonly name: string;
  readonly running: boolean;
  /** Something is under way with it: it can't be deleted now. */
  readonly busy: boolean;
  /** Its delete is under way, or runs again by itself. */
  readonly leaving: boolean;
  /** What is under way makes a new machine in its place, and deletes this
   * one. */
  readonly replacing?: boolean;
  readonly provider: string;
  /** Absent: made on Halterio's own account, before connections. */
  readonly connectionId?: string;
  readonly sandboxId?: string;
  /** It belongs to this connection from now on. */
  adopt(connectionId: string): Promise<void>;
  /** Drop the record; the machine stays in the person's account. */
  forget(): Promise<void>;
  /** Delete the machine: this starts it. */
  remove(): Promise<unknown>;
}

/** What the CloudAccount lends the book. */
export interface ConnectionHost {
  readonly env: Env;
  readonly storage: DurableObjectStorage;
  owner(): CloudOwner;
  machines(): readonly MachineHandle[];
  /** Machines being made, or left by a create nobody heard the end of. */
  creates(): OpenCreates;
  /** The account no longer needs an auto-stop: machines started with one
   * would still be stopped by it. */
  ttlLifted(connectionId: string): void;
  /** The person's account is being deleted (leaving.ts). */
  onHold(): boolean;
}

export class ConnectionBook {
  private stored: Stored = { connections: [], defaults: {} };
  /** The connection being replaced or disconnected: nothing starts on it. */
  private leaving?: string;
  /** Questions to a provider about its connection, one at a time each: many
   * machines may wait for the same answer. */
  private readonly asking = new Map<ConnectionRecord, Promise<boolean>>();
  /** Connects, disconnects and adoption take turns. */
  private turn: Promise<unknown> = Promise.resolve();

  constructor(private readonly host: ConnectionHost) {}

  /** Inside the DO's blockConcurrencyWhile. */
  async load(): Promise<void> {
    this.stored = (await this.host.storage.get<Stored>(KEY)) ?? this.stored;
  }

  private save(): Promise<void> {
    return this.host.storage.put(KEY, this.stored);
  }

  /** `work` once no connect, disconnect or adoption is half done. */
  inTurn<T>(work: () => Promise<T>): Promise<T> {
    const run = this.turn.then(work, work);
    this.turn = run.catch(() => undefined);
    return run;
  }

  /** What the person asks for, unless their account goes by the time it is
   * its turn: a connection that goes takes its machines' records with it. */
  private change(work: () => Promise<ConnectionResult<null>>): Promise<ConnectionResult<null>> {
    return this.inTurn(async () => (this.host.onHold() ? accountLeaving() : work()));
  }

  private get vault(): VaultRpc | undefined {
    return this.host.env.VAULT;
  }

  private caller() {
    return { ...this.host.owner(), kind: "user" as const };
  }

  // ── reading ───────────────────────────────────────────────────────────────

  any(): boolean {
    return this.stored.connections.length > 0;
  }

  find(id: string | undefined): ConnectionRecord | undefined {
    return id === undefined || id === this.leaving ? undefined : this.stored.connections.find((c) => c.id === id);
  }

  private of(provider: string): ConnectionRecord | undefined {
    return this.stored.connections.find((c) => c.provider === provider);
  }

  private can(c: ConnectionRecord, use: ProviderUse): boolean {
    return providerDefinition(c.provider)?.info.uses.includes(use) ?? false;
  }

  /** Where new machines of a use go: the person's choice while it stands,
   * else the first connected provider that can. One that needs reconnecting
   * is not skipped: machines would silently go somewhere else. */
  defaultFor(use: ProviderUse): ConnectionRecord | undefined {
    const chosen = this.stored.connections.find((c) => c.id === this.stored.defaults[use]);
    return chosen && this.can(chosen, use) ? chosen : this.stored.connections.find((c) => this.can(c, use));
  }

  /** `CloudStatus.provider`: what a new Cloud chat or computer meets, so the
   * computers' provider; one for sandboxes alone only without it. */
  status(): "none" | "connected" | "needsReconnect" {
    return (this.defaultFor("computers") ?? this.defaultFor("sandboxes"))?.status ?? "none";
  }

  /** The connected providers that stop every machine after a while. */
  stoppingByThemselves(): string[] {
    return this.stored.connections.filter((c) => c.capabilities.ttlRequired).map((c) => providerName(c.provider));
  }

  /** How long each connected provider keeps a stopped machine, by name. */
  keepingStopped(): { name: string; days: number | null }[] {
    return this.stored.connections.map((c) => ({ name: providerName(c.provider), days: c.capabilities.retentionDays }));
  }

  /** What a connection's workflow params carry. */
  ref(c: ConnectionRecord): ConnectionRef {
    return { id: c.id, provider: c.provider, capabilities: c.capabilities, ...(c.context ? { context: c.context } : {}) };
  }

  /** A machine's own connection for its workflow, if it still stands. */
  refOf(machine: { readonly connectionId?: string }): ConnectionRef | undefined {
    const c = this.find(machine.connectionId);
    return c && this.ref(c);
  }

  /** What a machine can do: as its connection has it, else as its provider
   * generally does. */
  capabilities(machine: { readonly provider: string; readonly connectionId?: string }): SandboxCapabilities | undefined {
    return this.find(machine.connectionId)?.capabilities ?? providerDefinition(machine.provider)?.capabilities;
  }

  /** Whether a connected provider has sign-ins to give a new computer. */
  giveSignIns(): boolean {
    return this.stored.connections.some((c) => givesSignIns(c.provider));
  }

  /** The provider of a machine through its own connection, never another's.
   * Undefined: `unreachable` says why. */
  provider(machine: { readonly provider: string; readonly connectionId?: string }, purpose: LeaseOptions["purpose"] = "use"): SandboxProvider | undefined {
    const connection = this.refOf(machine);
    if (machine.connectionId !== undefined && !connection) return undefined;
    return machineProvider(
      this.host.env,
      this.host.owner(),
      { provider: machine.provider, ...(connection ? { connection } : {}) },
      { purpose, onRejected: (id) => this.rejected(id) }
    );
  }

  /** Whether what runs by itself (idle stops, the deletes after them) can
   * reach a machine now. One left on Halterio's own account without a key is
   * only a record to drop: that works. */
  tendable(machine: { readonly provider: string; readonly connectionId?: string }): boolean {
    return machine.connectionId === undefined || this.find(machine.connectionId)?.status === "connected";
  }

  /** `tendable`, asking about a rejected credential again when that is long
   * ago. */
  async reachable(machine: { readonly provider: string; readonly connectionId?: string }): Promise<boolean> {
    const c = this.find(machine.connectionId);
    const now = Date.now();
    if (c?.status === "needsReconnect" && now >= (c.askAgainAt ?? 0) && !(await this.recheck(c, RETRY_REJECTED_MS)) && this.find(c.id) === c && now >= (c.askAgainAt ?? 0)) {
      // The first of those that waited for this answer notes it for all.
      c.silent = (c.silent ?? 0) + 1;
      c.askAgainAt = now + RETRY_SILENT_MS[Math.min(c.silent, RETRY_SILENT_MS.length) - 1]!;
      await this.save();
    }
    return this.tendable(machine);
  }

  /** When a machine that isn't `reachable` is worth another try. */
  nextTry(machine: { readonly connectionId?: string }, now: number): number {
    const c = this.find(machine.connectionId);
    return Math.max(now + VERIFY_AGAIN_MS, (c?.verifiedAt ?? now) + RETRY_REJECTED_MS, c?.askAgainAt ?? 0);
  }

  /** Why `provider` answered nothing for this machine. */
  unreachable(machine: { readonly provider: string; readonly connectionId?: string }): Refusal {
    return machine.connectionId === undefined
      ? refuse(402, "provider_not_connected", `${NOT_CONNECTED} This one ran on Halterio’s own account, which is closed.`)
      : refuse(
          402,
          "provider_needs_reconnect",
          needsReconnectMessage(`this machine is in another ${providerName(machine.provider)} account than the one connected now.`)
        );
  }

  // ── before a create, a start or a wake ────────────────────────────────────

  /** The connection new machines of `use` are made on (`provider`: the one
   * asked for), checked with the provider when its last answer was no. */
  async forNew(use: ProviderUse, provider?: string): Promise<ConnectionResult<ConnectionRecord>> {
    const c = provider === undefined ? this.defaultFor(use) : this.of(provider);
    if (!c) return this.any() && provider === undefined ? refuse(402, "provider_not_connected", `Connect a cloud provider that runs Cloud ${use}.`) : notConnected();
    if (!this.can(c, use)) {
      return refuse(409, "not_supported", `${providerName(c.provider)} can’t run Cloud ${use}. Pick another cloud provider.`);
    }
    const standing = await this.standing(c.id);
    return "ok" in standing ? standing : { ok: true, value: standing };
  }

  /** Whether a machine may start: its connection stands and its provider
   * has nothing against it. */
  async forStart(machine: { readonly provider: string; readonly connectionId?: string }): Promise<Refusal | undefined> {
    if (!this.provider(machine)) return this.unreachable(machine);
    if (machine.connectionId === undefined) return undefined;
    const standing = await this.standing(machine.connectionId);
    return "ok" in standing ? standing : undefined;
  }

  private async standing(id: string): Promise<ConnectionRecord | Refusal> {
    const asked = this.find(id);
    if (asked) await this.recheck(asked);
    // It may have been disconnected, or connected again, meanwhile.
    const c = this.find(id);
    if (!c) return notConnected();
    if (c.status === "needsReconnect") return needsReconnect(c.provider);
    return c.problem ? providerRefused(c.problem.message, c.problem.billingUrl) : c;
  }

  /** Ask the provider again when its last answer is old, or was a no. One
   * that can't answer now changes nothing, and is false here. */
  private recheck(c: ConnectionRecord, every = c.problem || c.status === "needsReconnect" ? VERIFY_AGAIN_MS : VERIFY_EVERY_MS): Promise<boolean> {
    if (Date.now() - c.verifiedAt < every) return Promise.resolve(true);
    const known = this.asking.get(c);
    if (known) return known;
    const asked = this.ask(c).finally(() => this.asking.delete(c));
    this.asking.set(c, asked);
    return asked;
  }

  private async ask(c: ConnectionRecord): Promise<boolean> {
    let verified: VerifiedAccount;
    try {
      verified = await new LeasedProvider(this.host.env, this.host.owner(), this.ref(c)).verify();
    } catch (e) {
      if (this.find(c.id) !== c || !(e instanceof SandboxError)) return false;
      if (e.kind === "auth") await this.rejected(c.id);
      else if (e.kind === "refused") {
        this.note(c, { problem: { message: e.message, ...(e.billingUrl ? { billingUrl: e.billingUrl } : {}) } });
        await this.save();
      } else return false;
      return true;
    }
    if (this.find(c.id) !== c) return true;
    // It was asked with the connection's own credential, about its own place
    // (`context`): where the account goes by another key now, it was renamed.
    this.note(c, verified);
    await this.save();
    return true;
  }

  private note(c: ConnectionRecord, verified: Partial<VerifiedAccount>): void {
    c.status = "connected";
    this.answered(c);
    c.problem = verified.problem;
    const lifted = ttlLifted(c.capabilities, verified.capabilities);
    if (verified.account) c.account = verified.account;
    if (verified.accountKey) c.accountKey = verified.accountKey;
    if (verified.capabilities) c.capabilities = verified.capabilities;
    if (verified.context) c.context = verified.context;
    if (lifted) this.host.ttlLifted(c.id);
  }

  private answered(c: ConnectionRecord): void {
    c.verifiedAt = Date.now();
    c.silent = undefined;
    c.askAgainAt = undefined;
  }

  /** The provider no longer takes a connection's credential. */
  async rejected(id: string): Promise<void> {
    const c = this.find(id);
    if (!c) return;
    c.status = "needsReconnect";
    this.answered(c);
    await this.save();
  }

  /** A machine's provider said no to the account: ask it again before the
   * next start. */
  async doubt(id: string | undefined): Promise<void> {
    const c = this.find(id);
    if (!c || c.verifiedAt === 0) return;
    c.verifiedAt = 0;
    await this.save();
  }

  // ── routes ────────────────────────────────────────────────────────────────

  /** `GET /cloud/{org}/providers`. */
  async view(): Promise<CloudProvidersView> {
    await Promise.all(this.stored.connections.map((c) => this.recheck(c)));
    if (this.stored.adoptPending) await this.inTurn(() => this.adopt());
    const signIns = await this.signIns();
    const machines = this.host.machines();
    const count = (c: ConnectionRecord, use: ProviderUse) => machines.filter((m) => m.connectionId === c.id && m.use === use).length;
    const computers = this.defaultFor("computers");
    const sandboxes = this.defaultFor("sandboxes");
    // One in use when it was withdrawn here still has its row.
    const offered = offeredProviders(this.host.env);
    const used = new Set([...this.stored.connections, ...machines.filter((m) => m.connectionId !== undefined)].map((x) => x.provider));
    const rest = [...used].flatMap((id) => {
      const definition = providerDefinition(id);
      return definition && !offered.includes(definition) ? [definition] : [];
    });
    return {
      providers: [...offered, ...rest].map(({ info }) => ({
        ...info,
        connect: info.connect.filter((how) => how === "key" || signIns.has(info.id))
      })),
      connections: this.stored.connections.map((c) => ({
        id: c.id,
        provider: c.provider,
        account: c.account,
        kind: c.kind,
        // A provider that says no and nothing about paying wants something of
        // the sign-in or key (a permission, a place): another one mends it.
        // The machines there are still asked and stopped as ever.
        status: c.problem && !c.problem.billingUrl ? "needsReconnect" : c.status,
        connectedAt: c.connectedAt,
        ...(c.problem ? { problem: c.problem.message } : {}),
        computers: count(c, "computers"),
        sandboxes: count(c, "sandboxes"),
        machines: machineSizes(c.capabilities.sizes)
      })),
      defaults: { ...(computers ? { computers: computers.id } : {}), ...(sandboxes ? { sandboxes: sandboxes.id } : {}) }
    };
  }

  /** The providers with browser sign-in set up. */
  private async signIns(): Promise<ReadonlySet<string>> {
    try {
      const result = await this.vault?.computeSignIns();
      return new Set(result?.ok ? result.value : []);
    } catch {
      return new Set();
    }
  }

  /** Whether an account may be connected at `provider`: where this server
   * offers it, and, once withdrawn, by those who use it, who need its
   * machines back when its access ends. */
  offers(provider: string): boolean {
    return (
      offeredProviders(this.host.env).some((p) => p.info.id === provider) ||
      this.of(provider) !== undefined ||
      this.host.machines().some((m) => m.provider === provider && m.connectionId !== undefined)
    );
  }

  /** `PUT /cloud/{org}/providers/{provider}`: the key is checked with the
   * provider before anything keeps it. */
  connectKey(provider: string, key: string): Promise<ConnectionResult<null>> {
    return this.change(async () => {
      const definition = providerDefinition(provider);
      if (!definition || !this.offers(provider)) return refuse(404, "unknown_provider", "No such cloud provider.");
      const vault = this.vault;
      if (!vault) return refuse(503, "unavailable", "This server can’t keep a cloud provider’s access.");
      let verified: VerifiedAccount;
      try {
        verified = await definition.verify({ token: key, kind: "key" }, this.host.env);
      } catch (e) {
        return verifyRefusal(definition, e, "key");
      }
      const put = await vault.putComputeKey(this.caller(), definition.info.id, key);
      if (!put.ok) return refuse(put.status, put.error, put.message);
      return this.commit(definition, put.value.credentialId, "key", verified);
    });
  }

  /** The end of a browser sign-in: the vault holds the new credential as a
   * candidate; check it, then use it. A refusal drops it. */
  connectBrowser(provider: string, credentialId: string, missing: readonly string[]): Promise<ConnectionResult<null>> {
    return this.change(async () => {
      const definition = providerDefinition(provider);
      if (!definition) return refuse(404, "unknown_provider", "No such cloud provider.");
      const { name } = definition.info;
      if (missing.length > 0) {
        await this.dropCandidate(definition.info.id, credentialId);
        return refuse(400, "scope_missing", `${name} didn’t allow ${missing.join(", ")}. Connect again and leave everything ticked.`);
      }
      let verified: VerifiedAccount;
      try {
        const ref = { id: credentialId, provider, capabilities: definition.capabilities };
        verified = await new LeasedProvider(this.host.env, this.host.owner(), ref).verify();
      } catch (e) {
        await this.dropCandidate(definition.info.id, credentialId);
        return verifyRefusal(definition, e, "browser");
      }
      return this.commit(definition, credentialId, "browser", verified);
    });
  }

  private async dropCandidate(provider: ProviderId, credentialId: string): Promise<void> {
    try {
      await this.vault?.disconnectCompute(this.caller(), provider, credentialId);
    } catch {
      // The vault deletes a candidate left behind by itself.
    }
  }

  /** Put a checked candidate in use, in place of the provider's connection
   * if there is one. A refusal drops it. */
  private async commit(definition: ProviderDefinition, credentialId: string, kind: "browser" | "key", checked: VerifiedAccount): Promise<ConnectionResult<null>> {
    const { id: provider, name } = definition.info;
    const before = this.of(provider);
    const whose = await this.whose(definition, credentialId, before, checked, kind);
    if ("ok" in whose) {
      await this.dropCandidate(provider, credentialId);
      return whose;
    }
    const { id, verified } = whose;
    const switching = before !== undefined && before.id !== id;
    // Checked again with nothing awaited since: a create may have begun.
    if (switching && (this.host.creates().making(provider) || this.left(provider).length > 0)) {
      await this.dropCandidate(provider, credentialId);
      return stillMaking(name);
    }
    if (switching) this.leaving = before.id;
    try {
      let committed;
      try {
        committed = await this.vault!.commitCompute(this.caller(), provider, {
          credentialId,
          connectionId: id,
          ...(verified.signIn ? { signIn: verified.signIn } : {})
        });
      } catch {
        return refuse(503, "unavailable", `Couldn’t save the connection to ${name}. Try again.`);
      }
      if (!committed.ok) {
        await this.dropCandidate(provider, credentialId);
        return refuse(committed.status, committed.error, committed.message);
      }
      const now = Date.now();
      const c: ConnectionRecord = {
        id,
        provider,
        account: verified.account,
        ...(verified.accountKey ? { accountKey: verified.accountKey } : {}),
        kind,
        status: "connected",
        connectedAt: before?.id === id ? before.connectedAt : now,
        capabilities: verified.capabilities,
        ...(verified.context ? { context: verified.context } : {}),
        ...(verified.problem ? { problem: verified.problem } : {}),
        verifiedAt: now
      };
      const s = this.stored;
      if (before) {
        s.connections = s.connections.map((x) => (x === before ? c : x));
        // The person chose the provider; it is another account of it now.
        if (s.defaults.computers === before.id) s.defaults.computers = id;
        if (s.defaults.sandboxes === before.id) s.defaults.sandboxes = id;
      } else {
        s.connections.push(c);
      }
      if (provider === "boat") s.adoptPending = true;
      await this.save();
      if (before?.id === id && ttlLifted(before.capabilities, c.capabilities)) this.host.ttlLifted(id);
    } finally {
      this.leaving = undefined;
    }
    if (this.stored.adoptPending) await this.adopt();
    return { ok: true, value: null };
  }

  /** What Halterio has in accounts at `provider`: machines on a record. */
  private left(provider: string): MachineHandle[] {
    return this.host.machines().filter((m) => m.provider === provider && m.connectionId !== undefined && m.sandboxId !== undefined);
  }

  /**
   * Whose account a new credential is for: the id of the connection it
   * renews, or a new one. Another account than the one whose machines are
   * still here is refused, and so is one that can't be told apart now: taken
   * for another, it would strand them.
   */
  private async whose(
    definition: ProviderDefinition,
    credentialId: string,
    before: ConnectionRecord | undefined,
    verified: VerifiedAccount,
    kind: ConnectionRecord["kind"]
  ): Promise<{ readonly id: string; readonly verified: VerifiedAccount } | Refusal> {
    const { id: provider, name } = definition.info;
    const { accountKey } = verified;
    if (before && accountKey !== undefined && before.accountKey === accountKey) return { id: before.id, verified };
    const creates = this.host.creates();
    const unsettled = before ? await creates.settle({ provider }) : [];
    if (creates.making(provider)) return stillMaking(name);
    const left = this.left(provider);
    if (left.length === 0 && unsettled.length === 0) return { id: `cx-${crypto.randomUUID()}`, verified };
    const unsure = refuse(502, "upstream", `Couldn’t check with ${name} whether this is the account your machines are in. Try again.`);
    const as = (context: ProviderContext | undefined) =>
      new LeasedProvider(this.host.env, this.host.owner(), { id: credentialId, provider, capabilities: verified.capabilities, ...(context ? { context } : {}) });
    if (accountKey !== undefined && before?.accountKey !== undefined) {
      // The account may go by another key since it was last asked.
      await this.recheck(before, 0);
      if (before.accountKey === accountKey) return { id: before.id, verified };
      // One sign-in may open several accounts, and answers for the one the
      // person has active now: ask about the one connected before.
      if (before.context) {
        try {
          const there = await as(before.context).verify();
          if (there.accountKey === before.accountKey) return { id: before.id, verified: there };
        } catch (e) {
          if (!(e instanceof SandboxError) || e.kind === "retryable") return unsure;
        }
      }
    } else {
      // A provider that can't say whose account it is: one that has a machine
      // of ours is the same account. Many are asked for, since some may have
      // been deleted there.
      const candidate = as(verified.context);
      let failed = false;
      const asked = left.slice(-ASKED_FOR);
      for (let i = 0; i < asked.length; i += PARALLEL) {
        const found = await Promise.all(
          asked.slice(i, i + PARALLEL).map(async (machine) => {
            try {
              return (await candidate.get(machine.sandboxId!)).state === "deleted" ? undefined : machine.connectionId;
            } catch (e) {
              failed ||= !(e instanceof SandboxError && e.kind === "notFound");
              return undefined;
            }
          })
        );
        const id = found.find((x) => x !== undefined);
        if (id !== undefined) return { id, verified };
      }
      if (failed) return unsure;
    }
    return anotherAccount(name, kind, before?.account, verified.account, left, unsettled);
  }

  /**
   * Machines made on Halterio's own Boat account that the connected Boat
   * account can see are its own from now on (§4). One it can't see stays as
   * it is; one that couldn't be asked is asked again later.
   */
  private async adopt(): Promise<void> {
    const c = this.of("boat");
    const waiting = this.host.machines().filter((m) => m.provider === "boat" && m.connectionId === undefined && m.sandboxId);
    let pending = false;
    if (c && c.status === "connected" && waiting.length > 0) {
      const provider = new LeasedProvider(this.host.env, this.host.owner(), this.ref(c));
      for (let i = 0; i < waiting.length; i += 5) {
        await Promise.all(
          waiting.slice(i, i + 5).map(async (machine) => {
            try {
              if ((await provider.get(machine.sandboxId!)).state === "deleted") return;
              await machine.adopt(c.id);
              await provider.claim(machine.sandboxId!).catch((e: unknown) => console.warn("cloud: claiming an adopted machine failed", machine.sandboxId, String(e)));
            } catch (e) {
              // Only what may pass is worth asking again.
              pending ||= !(e instanceof SandboxError) || e.kind === "retryable";
            }
          })
        );
      }
    }
    this.stored.adoptPending = pending || undefined;
    await this.save();
  }

  /** `POST /cloud/{org}/providers/default`. */
  async setDefault(use: ProviderUse, connectionId: string): Promise<ConnectionResult<null>> {
    const c = this.find(connectionId);
    if (!c) return refuse(404, "unknown_connection", "That cloud provider isn’t connected any more.");
    if (!this.can(c, use)) return refuse(400, "not_supported", `${providerName(c.provider)} can’t run Cloud ${use}.`);
    this.stored.defaults[use] = connectionId;
    await this.save();
    return { ok: true, value: null };
  }

  /**
   * `DELETE /cloud/{org}/providers/{provider}`: refused while machines made
   * with it are left, unless `forget`: then their records go and the
   * machines stay in the person's account, running ones running. Refused
   * either way while one is being made: without the credential nothing could
   * remove it again, and nobody would know of it.
   */
  disconnect(provider: string, forget: boolean): Promise<ConnectionResult<null>> {
    return this.change(async () => {
      const definition = providerDefinition(provider);
      if (!definition) return refuse(404, "unknown_provider", "No such cloud provider.");
      const { id, name } = definition.info;
      const creates = this.host.creates();
      const unsettled = forget ? [] : await creates.settle({ provider: id });
      if (creates.making(id)) return stillMaking(name);
      const machines = this.left(id);
      if (!forget && machines.length + unsettled.length > 0) return machinesLeft(`Halterio still has machines in your ${name} account. Delete them first, or disconnect and keep them there: ${keepRunning(name)}`, machines, unsettled);
      const c = this.of(id);
      if (c) {
        // Nothing new is made on it from here on.
        this.leaving = c.id;
        try {
          let gone;
          try {
            gone = await this.vault?.disconnectCompute(this.caller(), id, c.id);
          } catch {
            gone = undefined;
          }
          if (!gone?.ok) return refuse(503, "unavailable", `Couldn’t disconnect ${name}. Try again.`);
          this.stored.connections = this.stored.connections.filter((x) => x !== c);
          if (this.stored.defaults.computers === c.id) this.stored.defaults.computers = undefined;
          if (this.stored.defaults.sandboxes === c.id) this.stored.defaults.sandboxes = undefined;
          await this.save();
        } finally {
          this.leaving = undefined;
        }
      }
      for (const machine of this.host.machines()) if (machine.provider === id && machine.connectionId !== undefined && (forget || !machine.sandboxId)) await machine.forget();
      await creates.forget(id);
      return { ok: true, value: null };
    });
  }
}

const ttlLifted = (before: SandboxCapabilities, now: SandboxCapabilities | undefined): boolean => before.ttlRequired && now?.ttlRequired === false;

const stillMaking = (name: string): Refusal => refuse(409, "busy", `A machine is being made in your ${name} account. Try again in a minute.`);

const keepRunning = (name: string): string => `running ones keep running, and ${name} bills you for them.`;

/** Whose account machines are left in, when a credential of another one comes:
 * both by name where the provider names them apart. The apps know the answer
 * by its first words (`provider_machines_left` in crates/proto). */
const anotherAccount = (
  name: string,
  kind: ConnectionRecord["kind"],
  old: string | undefined,
  now: string,
  machines: Parameters<typeof machinesLeft>[1],
  unsettled: Parameters<typeof machinesLeft>[2]
): Refusal => {
  const named = (account: string | undefined) => (account && account !== now ? ` (${account})` : "");
  const theirs = now && now !== old && now !== `${name} account` ? ` (${now})` : "";
  const other = kind === "key" ? `This key is for a different account${theirs}.` : `You signed in with a different account${theirs}.`;
  return machinesLeft(
    `Halterio still has machines in your ${name} account${named(old)}. ${other} Use the first one again, or delete the machines, or disconnect and keep them there: ${keepRunning(name)}`,
    machines,
    unsettled
  );
};

const machinesLeft = (
  message: string,
  machines: readonly { readonly use: ProviderUse }[],
  unsettled: readonly { readonly kind: string }[]
): Refusal => {
  const uses = [...machines.map((m) => m.use), ...unsettled.map((c): ProviderUse => (c.kind === "computer" ? "computers" : "sandboxes"))];
  return refuse(
    409,
    "machines_left",
    message,
    { computers: uses.filter((use) => use === "computers").length, sandboxes: uses.filter((use) => use === "sandboxes").length }
  );
};

/** A credential the provider's check turned down. */
const verifyRefusal = (definition: ProviderDefinition, e: unknown, kind: "browser" | "key"): Refusal => {
  const { name } = definition.info;
  if (e instanceof SandboxError) {
    if (e.kind === "auth") return refuse(400, "key_rejected", kind === "key" ? `${name} didn’t accept that key.` : `${name} didn’t accept the sign-in. Try again.`);
    if (e.kind === "refused") return refuse(400, "key_rejected", e.message, e.billingUrl ? { billingUrl: e.billingUrl } : undefined);
    if (e.kind === "retryable") return refuse(502, "upstream", e.message);
  }
  return refuse(502, "upstream", `Couldn’t check that with ${name}. Try again.`);
};
