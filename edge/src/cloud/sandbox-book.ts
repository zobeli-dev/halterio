/**
 * The CloudAccount's Cloud sandboxes (sandboxes.ts): the records, the
 * route-facing rules, the idle and delete passes on the DO's alarm, and the
 * reports `SandboxWorkflow` sends back. The DO owns one `SandboxBook` and
 * forwards its RPC methods here, so the inherited DO only gains thin
 * delegates (AGENTS.md: new features in new modules).
 *
 * Same discipline as Cloud computers: records live in memory (loaded under
 * the DO's blockConcurrencyWhile), state moves synchronously before any
 * await, every lifecycle runs under a fresh generation, and a workflow's
 * report for an older generation is ignored.
 *
 * Who may act (`SandboxCaller`): the person (any of their sandboxes), or a
 * Cloud computer's engine with its `sandbox` token (only sandboxes whose
 * `hostDeviceId` is that computer's Direct Link id, and only while that
 * computer is live here).
 */
import { approvedIds } from "../account-lock";
import { directoryListing, registryListsDevice } from "../account-route";
import type { Env } from "../env";
import type { ErrorDetails } from "../http";
import { NO_LIMIT, daysMs, minutesMs, silenceCapMs, type AgentMachine, type CloudUse, type CloudUseView } from "./cloud-use";
import {
  COMPUTER_IDLE_COMMAND,
  COMPUTER_LINK_PORT,
  computerPairCommand,
  SANDBOX_SCOPES,
  offerDeviceId,
  offerHostKey,
  offerLink,
  parseIdle,
  type InstallReport
} from "./computer-script";
import { SCREEN_BUDGET_MS, SCREEN_RETRY_MS, withinBudget, type ComputerScreen } from "./computers";
import { machineSizes, notConnected, providerRefusal, type ConnectionBook, type MachineHandle, type MachineSize } from "./connections";
import { recordCreateKey, type OpenCreate, type OpenCreates } from "./creates";
import { accountLeaving } from "./leaving";
import { appendLedger, markSandboxDeleted, recordSandbox, type LedgerEntry, type LedgerEvent, type SandboxRef } from "./ledger";
import type { LeasePurpose } from "./leased-provider";
import { PARALLEL, PASS_SHARE, busyRecheckMs, mapLimit, toLookUp, type Pass } from "./pace";
import { cleared, mayRun, stopStrays, suspect } from "./strays";
import { parseTtlSeconds } from "./policy";
import { providerName } from "./providers";
import {
  NOT_CONNECTED,
  SandboxError,
  effectiveTtl,
  sandboxUserMessage,
  type SandboxCapabilities,
  type SandboxInfo,
  type SandboxMachine,
  type SandboxProvider,
  type SandboxScreen,
  type SandboxState,
  type ScreenTheme,
  type ScreenView
} from "./sandbox-provider";
import {
  FIXED_PORTS,
  MAX_SANDBOX_PORTS,
  SANDBOX_AWAKE,
  SANDBOX_BUSY,
  SANDBOX_NAME,
  SANDBOX_PREFIX,
  SANDBOX_RUNNING,
  SANDBOX_MACHINE_GONE,
  SANDBOX_TTL_BEFORE_MS,
  SANDBOX_TTL_EXTEND_MS,
  newSandboxId,
  placeSandbox,
  sandboxCheckAt,
  sandboxDeleteAt,
  sandboxIdlePlan,
  sandboxIdleSince,
  sandboxLookAt,
  sandboxSize,
  sandboxView,
  sandboxWorkflowId,
  shownPorts,
  trimRun,
  type CloudSandboxAction,
  type CloudSandboxRecord,
  type CloudSandboxState,
  type EngineIdle,
  type RunningMachine,
  type SandboxStopReason,
  type SandboxNeeds,
  type SandboxPairing,
  type SandboxParams,
  type SandboxPort,
  type SandboxRun,
  type SandboxView,
  type SandboxesView,
  secondsAwake
} from "./sandboxes";

/** A failure with an optional body beside `{error, message}` (the maximum's
 * `{maximum, running}`, a provider's `{billingUrl}`). A `CloudResult`. */
export type BookResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly status: number; readonly error: string; readonly message: string; readonly details?: ErrorDetails };

/** Who calls: the person, or a Cloud computer's engine for the sandboxes it
 * hosts (`host` = its Direct Link id, from its `sandbox` token). */
export interface SandboxCaller {
  readonly orgId: string;
  readonly userId: string;
  readonly host?: string;
}

export interface CreateSandboxRequest {
  readonly key: string;
  readonly sessionId: string;
  readonly sessionTitle?: string;
  /** One the session adds beside its first (`SANDBOX_NAME_RE`). */
  readonly name?: string;
  readonly hostDeviceId: string;
  readonly hostName?: string;
  readonly needs?: SandboxNeeds;
  readonly machine?: SandboxMachine;
}

export interface ActivityReport {
  readonly run?: SandboxRun;
  readonly sessionTitle?: string;
  readonly ports?: readonly SandboxPort[];
  /** The host is at work on it (true), or done with it (false). */
  readonly busy?: boolean;
  /** Only a sign of life: the host is there and leaves it idle. It holds off
   * the silence cap, not the idle window, and it still gives way. */
  readonly alive?: boolean;
}

/** A machine that runs for an agent, as making room sees it. */
export interface RunningAgent {
  /** Its session or sandbox record. */
  readonly record: object;
  /** Stop it for another. Its state moves before this returns. */
  giveWay(): Promise<unknown>;
  /** What the refusal says of it to this caller. */
  named(caller: { readonly host?: string }): RunningMachine;
}

/** What the CloudAccount lends the book. */
export interface SandboxHost {
  readonly env: Env;
  readonly storage: DurableObjectStorage;
  /** Where new ones are made, and how each one is reached. */
  readonly connections: ConnectionBook;
  readonly creates: OpenCreates;
  /** A provider is connected, or a machine is left. */
  inUse(): boolean;
  /** How the person lets their agents use Cloud (cloud-use.ts). */
  use(): CloudUse;
  /** The same with what runs now, and the warning. */
  useView(): CloudUseView;
  /** What agents run now, session machines included. */
  agentsRunning(): number;
  /** Room for `starting`, or one more: what must stop first, or the refusal
   * at the person's maximum. Changes nothing. */
  room(caller: { readonly host?: string }, starting?: object): BookResult<never> | RunningAgent[];
  waitUntil(work: Promise<unknown>): void;
  sql(): SqlStorage;
  /** The DO's bound identity. */
  account(): { readonly orgId?: string; readonly userId?: string };
  /** First management call binds the DO; later ones must match. */
  bind(caller: { orgId: string; userId: string }): boolean;
  matches(caller: { orgId: string; userId: string }): boolean;
  /** The person's account is being deleted: nothing begins by itself any
   * more (leaving.ts). */
  onHold(): boolean;
  /** Whether a delete of this sandbox may begin: on hold, only of one they
   * said to delete. */
  mayGo(id: string): boolean;
  /** Persist the account record and arm the alarm. */
  saveAccount(): Promise<void>;
  armAlarm(): Promise<void>;
  /** Tell the index of a new machine. */
  register(made?: SandboxRef): void;
  /** Whether `deviceId` is the Direct Link id of a Cloud computer here that
   * is live (not being deleted, its edge identity intact), and, with
   * `hostKey`, whether that is the Direct Link key it pinned (D-06). */
  liveComputer(deviceId: string, hostKey?: string): boolean;
  /** Whether a Cloud computer here already has this Direct Link id or key. */
  computerHasIdentity(deviceId: string, hostKey: string): boolean;
}

const fail = <T>(status: number, error: string, message: string, details?: ErrorDetails): BookResult<T> => ({
  ok: false,
  status,
  error,
  message,
  ...(details ? { details } : {})
});

const explain = (e: unknown): string =>
  e instanceof SandboxError ? `${e.provider} ${e.providerCode}: ${e.message}` : String(e);

const notApproved = <T>(): BookResult<T> => fail(403, "not_approved", "Account lock hasn’t approved this computer yet. Approve it on one of your devices first.");

type DirectoryListing = NonNullable<Awaited<ReturnType<typeof directoryListing>>>;

const UNAVAILABLE = "Cloud sandboxes aren't set up on this server.";
/** Telling a provider of a longer auto-stop is tried again after this. */
const TTL_RETRY_MS = 5 * 60_000;
const LOOK_AGAIN_MS = 24 * 60 * 60_000;

/** Start them giving way and `begin`, which moves its own record's state:
 * all of it before the first await, so no other request sees room there
 * isn't. */
export const takeRoom = async <T>(begin: () => Promise<T>, victims: readonly RunningAgent[]): Promise<T> => {
  const [begun] = await Promise.all([begin(), ...victims.map((v) => v.giveWay())]);
  return begun;
};

export class SandboxBook {
  private readonly records = new Map<string, CloudSandboxRecord>();
  /** When each was last looked up for a list (a provider may count requests). */
  private readonly looked = new Map<string, number>();

  constructor(private readonly host: SandboxHost) {}

  /** Inside the DO's blockConcurrencyWhile. */
  async load(): Promise<void> {
    for (const [, record] of await this.host.storage.list<CloudSandboxRecord>({ prefix: SANDBOX_PREFIX })) {
      this.records.set(record.id, record);
    }
  }

  // ── plumbing ──────────────────────────────────────────────────────────────

  /** The idle window; null: never stopped for being idle. */
  private idleMs(): number | null {
    return minutesMs(this.host.use().sandboxIdleMinutes);
  }

  private keepMs(): number | null {
    return daysMs(this.host.use().deleteStoppedDays);
  }

  private retentionDays(s: CloudSandboxRecord): number | null {
    return (s.retentionDays === undefined ? this.host.connections.capabilities(s)?.retentionDays : s.retentionDays) ?? null;
  }

  private provider(s: CloudSandboxRecord, purpose?: LeasePurpose): SandboxProvider | undefined {
    return this.host.connections.provider(s, purpose);
  }

  /** The auto-stop a machine is started with, in case the edge's own check
   * never runs: as long as one may be silent, or less where the provider
   * account needs it shorter (or `CLOUD_TTL_SECONDS` says so). */
  private ttlSeconds(capabilities: Pick<SandboxCapabilities, "ttlRequired" | "maxTtlSeconds">): number {
    const cap = silenceCapMs(this.idleMs()) / 1000;
    const configured = parseTtlSeconds(this.host.env.CLOUD_TTL_SECONDS);
    return effectiveTtl(capabilities, Math.min(configured ?? cap, cap)) ?? cap;
  }

  /** What the provider was last told, on this record. */
  private toldTtl(s: CloudSandboxRecord, wanted: number): number {
    return s.ttlSeconds ?? Math.min(wanted, SANDBOX_TTL_BEFORE_MS / 1000);
  }

  /** When the alarm pushes the provider's auto-stop out: once the person lets
   * it run longer than the provider was told, and, where the provider takes
   * less than a sandbox may be silent, again and again. Otherwise the host's
   * posts do (`activity`). */
  private keepUpAt(s: CloudSandboxRecord): number | undefined {
    const capabilities = s.state === "ready" && s.sandboxId ? this.host.connections.capabilities(s) : undefined;
    if (!capabilities) return undefined;
    const wanted = this.ttlSeconds(capabilities);
    const last = s.ttlExtendedAt ?? s.awakeSince ?? 0;
    if (this.toldTtl(s, wanted) < wanted) return last + TTL_RETRY_MS;
    return wanted * 1000 < silenceCapMs(this.idleMs()) ? last + (wanted * 1000) / 3 : undefined;
  }

  private async keepUp(s: CloudSandboxRecord, provider: SandboxProvider, now: number): Promise<void> {
    const { generation } = s;
    const ttl = this.ttlSeconds(provider.capabilities);
    s.ttlExtendedAt = now;
    try {
      await provider.extendTtl(s.sandboxId!, ttl);
    } catch (e) {
      console.warn("cloud sandbox ttl extend failed", explain(e));
      return;
    }
    if (this.records.get(s.id) !== s || s.generation !== generation) return;
    s.ttlSeconds = ttl;
    await this.save(s, false);
  }

  /** Its machine no longer runs: what it ran counts, and no more. */
  private rest(s: CloudSandboxRecord, now: number): void {
    s.awakeSeconds = secondsAwake(s, now);
    s.awakeSince = undefined;
  }

  private async save(s: CloudSandboxRecord, arm = true): Promise<void> {
    await this.host.storage.put(`${SANDBOX_PREFIX}${s.id}`, s);
    if (arm) await this.host.armAlarm();
  }

  private async drop(s: CloudSandboxRecord): Promise<void> {
    this.records.delete(s.id);
    this.looked.delete(s.id);
    await this.host.storage.delete(`${SANDBOX_PREFIX}${s.id}`);
    await this.host.armAlarm();
  }

  private ledger(event: LedgerEvent, s: CloudSandboxRecord, extra: Omit<LedgerEntry, "at" | "event"> = {}): void {
    appendLedger(this.host.sql(), {
      at: Date.now(),
      event,
      chatId: s.id,
      provider: s.provider,
      ...(s.sandboxId ? { sandboxId: s.sandboxId } : {}),
      ...(s.workflow ? { workflowId: s.workflow.id } : {}),
      ...extra
    });
  }

  /** The caller may act at all: the person, or a live Cloud computer of
   * theirs acting for itself. */
  private refuse(caller: SandboxCaller): BookResult<never> | undefined {
    const acct = this.host.account();
    if (acct.orgId !== undefined && !this.host.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    if (caller.host !== undefined && !this.host.liveComputer(caller.host)) {
      return fail(403, "forbidden", "This Cloud computer can't manage Cloud sandboxes.");
    }
    return undefined;
  }

  /** A record the caller may see: any of the person's; a computer only its own. */
  private visible(caller: SandboxCaller, id: string): CloudSandboxRecord | undefined {
    const s = this.records.get(id);
    return s && (caller.host === undefined || s.hostDeviceId === caller.host) ? s : undefined;
  }

  private find(caller: SandboxCaller, id: string): CloudSandboxRecord | BookResult<never> {
    const refused = this.refuse(caller);
    if (refused) return refused;
    return this.visible(caller, id) ?? fail(404, "unknown_sandbox", "No such Cloud sandbox.");
  }

  private size(s: CloudSandboxRecord): MachineSize {
    return sandboxSize(this.host.connections.capabilities(s)?.sizes ?? [], s.machine);
  }

  private view(s: CloudSandboxRecord): SandboxView {
    return sandboxView(s, this.size(s), Date.now());
  }

  /** Those that run, and those whose stop never got through: until it does,
   * or their provider's own auto-stop is past, they run too. */
  running(now = Date.now()): CloudSandboxRecord[] {
    return [...this.records.values()].filter((s) => SANDBOX_RUNNING.has(s.state) || (mayRun(s) && now < this.selfStopAt(s, now)));
  }

  private selfStopAt(s: CloudSandboxRecord, now: number): number {
    const capabilities = this.host.connections.capabilities(s);
    const seconds = capabilities ? this.toldTtl(s, this.ttlSeconds(capabilities)) : (s.ttlSeconds ?? SANDBOX_TTL_BEFORE_MS / 1000);
    return (s.ttlExtendedAt ?? s.awakeSince ?? s.errorAt ?? now) + seconds * 1000;
  }

  /** Those that run, for making room. */
  agents(now: number): AgentMachine<RunningAgent>[] {
    return this.running(now).map((s) => {
      // One in an account that can't be reached wouldn't stop for this.
      const idleSince = this.host.connections.tendable(s) ? sandboxIdleSince(s, now) : undefined;
      return {
        item: {
          record: s,
          named: (caller) => this.named(caller, s),
          // The disk stays; the host starts it again on its session's next run.
          giveWay: () => {
            this.ledger("sleep", s, { detail: "made room for another machine" });
            return this.startWorkflow(s, "stop", "stopping", { stopReason: "room" });
          }
        },
        ...(idleSince === undefined ? {} : { idleSince })
      };
    });
  }

  /** A computer sees only its own sandboxes' titles. */
  private named(caller: { readonly host?: string }, s: CloudSandboxRecord): RunningMachine {
    return caller.host === undefined || s.hostDeviceId === caller.host
      ? {
          id: s.id,
          ...(s.sessionTitle ? { sessionTitle: s.sessionTitle } : {}),
          ...(s.name ? { name: s.name } : {}),
          ...(s.hostName ? { hostName: s.hostName } : {})
        }
      : { id: s.id };
  }

  /** The answer to what made or started one, with the warning. */
  private warned<T extends SandboxView>(result: BookResult<T>): BookResult<T> {
    const { warning } = this.host.useView();
    return result.ok && warning ? { ok: true, value: { ...result.value, warning } } : result;
  }

  // ── what the DO asks of the book ──────────────────────────────────────────

  /** Whether any sandbox is left here. */
  any(): boolean {
    return this.records.size > 0;
  }

  /** The records as the connections see them (connections.ts). */
  handles(): MachineHandle[] {
    return [...this.records.values()].map((s) => ({
      use: "sandboxes" as const,
      kind: "sandbox" as const,
      id: s.id,
      name: [SANDBOX_NAME, s.name, s.sessionTitle && `for “${s.sessionTitle}”`].filter(Boolean).join(" "),
      running: SANDBOX_RUNNING.has(s.state),
      busy: SANDBOX_BUSY.has(s.state),
      leaving: this.leaving(s),
      replacing: SANDBOX_BUSY.has(s.state) && s.workflow?.action === "resize" && s.workflow.replaces !== false,
      provider: s.provider,
      ...(s.connectionId ? { connectionId: s.connectionId } : {}),
      ...(s.sandboxId ? { sandboxId: s.sandboxId } : {}),
      adopt: async (connectionId: string) => {
        if (this.records.get(s.id) !== s || s.connectionId !== undefined) return;
        s.connectionId = connectionId;
        await this.save(s);
      },
      forget: async () => {
        this.ledger("delete", s, { detail: "forgotten: its cloud provider was disconnected" });
        // A workflow still at work on it reports to nobody.
        await this.drop(s);
        this.host.register();
      },
      remove: async () => {
        // Not one in an account that isn't connected: it would only be
        // forgotten, and go on costing there.
        if (this.records.get(s.id) !== s || SANDBOX_BUSY.has(s.state) || (s.sandboxId && s.connectionId !== undefined && !this.provider(s))) return;
        await this.beginDelete(s);
      }
    }));
  }

  /** When its idle check is due. */
  private checkAt(s: CloudSandboxRecord): number | undefined {
    if (s.state !== "ready" || !s.sandboxId) return undefined;
    return s.idleCheckAt ?? sandboxCheckAt(s.lastActivityAt ?? s.awakeSince ?? 0, this.idleMs());
  }

  private deleteAt(s: CloudSandboxRecord): number | undefined {
    if (this.host.onHold() && !this.leaving(s)) return undefined;
    return sandboxDeleteAt(s, this.keepMs());
  }

  /** Its delete is under way, or runs again by itself. */
  private leaving(s: CloudSandboxRecord): boolean {
    return s.state === "deleting" || s.deleteRetryAt !== undefined || (s.state === "error" && s.failedAction === "delete");
  }

  private lookAt(s: CloudSandboxRecord): number | undefined {
    return sandboxLookAt(s, this.keepMs(), this.retentionDays(s));
  }

  /** When the alarm must look at sandboxes. */
  dueTimes(): number[] {
    const due: number[] = [];
    const now = Date.now();
    const { connections } = this.host;
    for (const s of this.records.values()) {
      const all = this.host.onHold() ? [this.deleteAt(s)] : [this.checkAt(s), this.keepUpAt(s), s.stopRetryAt, this.deleteAt(s), this.lookAt(s)];
      const at = all.filter((t) => t !== undefined);
      due.push(...(connections.tendable(s) ? at : at.map((t) => Math.max(t, connections.nextTry(s, now)))));
    }
    return due;
  }

  /** A provider changed: what waited for it is due now. */
  hurry(now: number): void {
    const idleMs = this.idleMs();
    for (const s of this.records.values()) {
      if (!this.host.connections.tendable(s)) continue;
      if (s.stopRetryAt !== undefined) s.stopRetryAt = Math.min(s.stopRetryAt, now);
      if (s.deleteRetryAt !== undefined) s.deleteRetryAt = Math.min(s.deleteRetryAt, now);
      if (s.state === "ready") s.idleCheckAt = idleMs === null ? undefined : Math.min(s.idleCheckAt ?? now, now + idleMs);
    }
  }

  /** The person changed the setting: what runs is due by it from now on.
   * Answers what to store. */
  useChanged(now: number): [string, CloudSandboxRecord][] {
    const idleMs = this.idleMs();
    return [...this.records.values()].flatMap((s) => {
      if (s.state !== "ready") return [];
      s.idleCheckAt = Math.max(now, sandboxCheckAt(s.lastActivityAt ?? s.awakeSince ?? now, idleMs));
      return [[`${SANDBOX_PREFIX}${s.id}`, s] satisfies [string, CloudSandboxRecord]];
    });
  }

  /** A create nobody heard the end of made this machine: the record takes
   * it, if it is still without one (creates.ts). */
  async take(create: OpenCreate, sandboxId: string): Promise<boolean> {
    const s = this.records.get(create.recordId);
    if (!s) return false;
    if (s.sandboxId) return s.sandboxId === sandboxId;
    if (s.state !== "error" && create.key !== recordCreateKey(s.id, s.generation)) return false;
    this.record(s, create.provider, sandboxId, Date.now());
    this.markError(s, s.failedAction ?? s.workflow?.action ?? "create", s.error ?? "Making this Cloud sandbox didn’t finish. Start it again, or delete it.");
    await this.save(s);
    return true;
  }

  private record(s: CloudSandboxRecord, provider: string, sandboxId: string, createdAt: number): void {
    s.provider = provider;
    s.sandboxId = sandboxId;
    recordSandbox(this.host.sql(), { provider, sandboxId, type: s.machine, createdAt, chatId: s.id });
    this.ledger("create", s, { type: s.machine });
    this.host.register({ provider, sandboxId });
  }

  /** A Cloud computer is being deleted: the sandboxes it hosted go too. A few
   * at once; the alarm sees to the rest. When the person's account goes, each
   * of them has its own answer. */
  async dropHost(deviceId: string | undefined): Promise<void> {
    if (!deviceId || this.host.onHold()) return;
    const hosted = [...this.records.values()].filter((s) => s.hostDeviceId === deviceId && s.state !== "deleting");
    const now = Date.now();
    for (const s of hosted) s.deleteRetryAt = now;
    await mapLimit(hosted.slice(PASS_SHARE), PARALLEL, async (s) => {
      if (this.records.get(s.id) === s) await this.save(s, false);
    });
    await mapLimit(hosted.slice(0, PASS_SHARE), PARALLEL, async (s) => {
      if (this.records.get(s.id) !== s || s.state === "deleting") return;
      this.ledger("delete", s, { detail: "its host Cloud computer was deleted" });
      await this.beginDelete(s);
    });
    await this.host.armAlarm();
  }

  /** The alarm's part: idle checks, keeping up what stays, the stops that
   * didn't get through, and deleting what was left alone. */
  async alarm(pass: Pass): Promise<void> {
    const { now } = pass;
    const { connections } = this.host;
    const all = () => [...this.records.values()];
    if (this.host.onHold()) return this.deleteDue(pass);
    await pass.each(all(), (s) => this.checkAt(s), (s) => this.checkIdle(s, now));
    await pass.each(all(), (s) => this.keepUpAt(s), async (s) => {
      if (!(await connections.reachable(s))) return;
      const provider = this.keepUpAt(s) === undefined ? undefined : this.provider(s);
      if (provider) await this.keepUp(s, provider, now);
    });
    await this.stopStrays(pass);
    await this.deleteDue(pass);
    await pass.each(all(), (s) => this.lookAt(s), (s) => this.lookForKept(s, now));
  }

  private deleteDue(pass: Pass): Promise<void> {
    return pass.each([...this.records.values()], (s) => this.deleteAt(s), async (s) => {
      const due = () => this.records.get(s.id) === s && (this.deleteAt(s) ?? Infinity) <= pass.now;
      if (!(await this.host.connections.reachable(s)) || !due()) return;
      const why = s.failedAction === "delete" ? "retrying a failed delete" : s.deleteRetryAt !== undefined ? "its host is gone" : s.state === "stopped" ? "stopped too long" : "failed too long";
      this.ledger("delete", s, { detail: why });
      await this.beginDelete(s);
    });
  }

  /** One kept for longer than its provider keeps a stopped machine: the
   * record goes once the machine is gone. */
  private async lookForKept(s: CloudSandboxRecord, now: number): Promise<void> {
    if (!(await this.host.connections.reachable(s))) return;
    const { generation, sandboxId } = s;
    const provider = this.provider(s, "cleanup");
    if (!provider || !sandboxId) return;
    let gone = false;
    try {
      gone = (await provider.get(sandboxId)).state === "deleted";
    } catch (e) {
      gone = e instanceof SandboxError && e.kind === "notFound";
      if (!gone) console.warn("cloud sandbox: looking for a kept machine failed", s.id, explain(e));
    }
    if (this.records.get(s.id) !== s || s.generation !== generation) return;
    if (!gone) {
      s.goneCheckAt = now + LOOK_AGAIN_MS;
      return this.save(s);
    }
    markSandboxDeleted(this.host.sql(), { provider: s.provider, sandboxId }, now);
    this.ledger("delete", s, { detail: "its provider no longer has it" });
    await this.drop(s);
  }

  private stopStrays(pass: Pass): Promise<void> {
    const { now } = pass;
    const strays = [...this.records.values()].flatMap((s) => {
      const { sandboxId, generation } = s;
      if (!mayRun(s) || !sandboxId) return [];
      return {
        record: s,
        sandboxId,
        machine: s,
        live: () => this.records.get(s.id) === s && s.state === "error" && s.generation === generation,
        settled: (found: "stopped" | "gone" | "broken") => {
          this.rest(s, now);
          this.ledger("stop", s, { detail: `after a failure: ${found}` });
          if (found === "gone") s.error = SANDBOX_MACHINE_GONE;
          else if (found === "stopped" && s.failedAction === "stop") this.markStopped(s, now);
        },
        save: () => this.save(s)
      };
    });
    return stopStrays(this.host.connections, strays, pass);
  }

  private markStopped(s: CloudSandboxRecord, now: number): void {
    s.state = "stopped";
    s.stoppedAt = now;
    s.error = undefined;
    s.failedAction = undefined;
    s.errorAt = undefined;
    this.rest(s, now);
    // Asleep, nothing answers at its ports: they leave the shown list (the
    // host's record clears them too). They stay minted, so publishing one
    // again after the next run answers the same URL without the provider.
    s.ports = undefined;
  }

  /**
   * A running sandbox due its idle check: see that it still runs (asking its
   * engine would wake a machine that sleeps by itself), ask the engine
   * (read-only), and stop it if it is idle with nothing from its host for
   * the idle window, or heard nothing from its host for the silence cap. A
   * failed ask counts as "can't say": the host's posts alone decide then. An
   * edge stop is final until the host starts it again; nothing here ever
   * starts one.
   */
  private async checkIdle(s: CloudSandboxRecord, now: number): Promise<void> {
    const { generation, sandboxId } = s;
    const moved = () => this.records.get(s.id) !== s || s.state !== "ready" || s.generation !== generation;
    const reachable = await this.host.connections.reachable(s);
    if (moved()) return;
    if (!reachable) {
      s.idleCheckAt = this.host.connections.nextTry(s, now);
      return this.save(s);
    }
    const last = () => s.lastActivityAt ?? s.awakeSince ?? now;
    const heard = () => Math.max(last(), s.heardAt ?? 0);
    let report: EngineIdle = { kind: "unsupported" };
    const provider = this.provider(s, "cleanup");
    // Past the cap, or never stopped for being idle, the engine's answer
    // changes nothing: don't ask.
    const idleMs = this.idleMs();
    if (provider && sandboxId && idleMs !== null && now - heard() < silenceCapMs(idleMs)) {
      try {
        const { state } = await provider.get(sandboxId);
        if (moved()) return;
        if (this.follow(s, state)) return this.save(s);
        const result = await provider.exec(sandboxId, { command: COMPUTER_IDLE_COMMAND, timeoutSeconds: 30 });
        const parsed = parseIdle(result.stdout);
        report = parsed.kind === "idle" ? { kind: "idle", since: parsed.since } : parsed;
      } catch (e) {
        console.warn("cloud sandbox idle check failed", s.id, explain(e));
      }
    }
    if (moved()) return;
    // By the setting as it is now: it may have changed meanwhile.
    const plan = sandboxIdlePlan(now, last(), report, this.idleMs(), busyRecheckMs(this.host.agentsRunning()), heard());
    if (plan.stop) {
      this.ledger("sleep", s, { detail: plan.reason });
      await this.startWorkflow(s, "stop", "stopping", { stopReason: "idle" });
      return;
    }
    s.idleCheckAt = plan.checkAt;
    await this.save(s);
  }

  /** Begin a delete from any state but `deleting`. The refusal, if any. */
  private async beginDelete(s: CloudSandboxRecord): Promise<BookResult<never> | undefined> {
    if (!this.host.mayGo(s.id)) return accountLeaving();
    // One on Halterio's own account outlived the key to it: only the record
    // is left.
    if (!s.sandboxId || (s.connectionId === undefined && !this.provider(s))) {
      this.ledger("delete", s, { detail: s.sandboxId ? "its account is closed" : "no machine" });
      await this.drop(s);
      this.host.register();
      return undefined;
    }
    await this.startWorkflow(s, "delete", "deleting");
    return undefined;
  }

  /** Start one lifecycle action under a fresh generation. `state` moves
   * before any await. */
  private async startWorkflow(
    s: CloudSandboxRecord,
    action: CloudSandboxAction,
    state: CloudSandboxState,
    opts: { readonly releasesUrl?: string; readonly replace?: boolean; readonly stopReason?: SandboxStopReason } = {}
  ): Promise<BookResult<SandboxView>> {
    if (opts.releasesUrl) s.releasesUrl = opts.releasesUrl;
    if (action === "stop") s.stopReason = opts.stopReason;
    const generation = ++s.generation;
    const id = sandboxWorkflowId(action, s.id, generation);
    const now = Date.now();
    cleared(s);
    s.state = state;
    const workflow: NonNullable<CloudSandboxRecord["workflow"]> = { action, id, ...(action === "resize" ? { replaces: opts.replace === true } : {}) };
    s.workflow = workflow;
    s.error = undefined;
    s.failedAction = undefined;
    s.errorAt = undefined;
    s.deleteRetryAt = undefined;
    s.idleCheckAt = undefined;
    if (action === "create" || action === "start" || action === "resize") {
      // A stopped one counts from now; a running one being resized kept running.
      if (s.awakeSince === undefined) s.awakeSince = now;
      // The auto-stop counts anew. One left from an earlier wake would make a
      // failed start read as long stopped by its provider (`selfStopAt`).
      s.ttlExtendedAt = now;
      s.stoppedAt = undefined;
      s.stopReason = undefined;
      s.lastActivityAt = now;
      s.heardAt = undefined;
      // Whatever the host said before the machine last stopped is stale.
      s.busy = undefined;
      s.goneCheckAt = undefined;
      const capabilities = this.host.connections.capabilities(s);
      s.ttlSeconds = capabilities && this.ttlSeconds(capabilities);
    }
    await this.save(s);
    if (action === "create") await this.host.saveAccount();
    if (this.records.get(s.id) !== s || s.generation !== generation) return this.forgotten(s);
    const binding = this.host.env.CLOUD_SANDBOX;
    const provider = this.provider(s);
    if (!binding) return this.failNow(s, action, 503, "unavailable", UNAVAILABLE);
    if (!provider) {
      const why = this.host.connections.unreachable(s);
      return this.failNow(s, action, why.status, why.error, why.message);
    }
    const connection = this.host.connections.refOf(s);
    const acct = this.host.account();
    const params: SandboxParams = {
      orgId: acct.orgId!,
      userId: acct.userId!,
      id: s.id,
      generation,
      action,
      provider: s.provider,
      ...(connection ? { connection } : {}),
      machine: s.machine,
      ttlSeconds: this.ttlSeconds(provider.capabilities),
      ...(s.sandboxId ? { sandboxId: s.sandboxId } : {}),
      ...(action !== "stop" && action !== "delete" && s.releasesUrl ? { releasesUrl: s.releasesUrl } : {}),
      ...(opts.replace ? { replace: true } : {}),
      ...((action === "start" || action === "resize") && !opts.replace && !s.address ? { publish: true } : {})
    };
    // A resize that replaces the machine makes one only once the old one is
    // gone (`wfDeleted`).
    const makes = action === "create" && s.connectionId !== undefined ? recordCreateKey(s.id, generation) : undefined;
    if (makes) await this.host.creates.begin({ key: makes, kind: "sandbox", recordId: s.id, provider: s.provider, connectionId: s.connectionId! });
    try {
      await binding.create({ id, params });
    } catch (e) {
      // It may have got through all the same: "already exists" says so, or the
      // workflow itself, which has asked meanwhile (`wfReplacing`).
      if (!/exist/i.test(String(e)) && !workflow.begun) {
        if (makes) await this.host.creates.end(makes);
        console.error("cloud sandbox workflow create failed", action, id, String(e));
        // It is about something else by now, such as being deleted.
        if (this.records.get(s.id) !== s || s.generation !== generation) return this.forgotten(s);
        return this.failNow(s, action, 503, "workflow_failed", "Couldn't start the Cloud sandbox workflow; try again.");
      }
    }
    return { ok: true, value: this.view(s) };
  }

  /** Its record went while its lifecycle was starting. */
  private async forgotten(s: CloudSandboxRecord): Promise<BookResult<never>> {
    if (this.records.get(s.id) !== s) await this.host.storage.delete(`${SANDBOX_PREFIX}${s.id}`);
    return fail(404, "unknown_sandbox", "No such Cloud sandbox.");
  }

  private async failNow(
    s: CloudSandboxRecord,
    action: CloudSandboxAction,
    status: number,
    error: string,
    message: string
  ): Promise<BookResult<never>> {
    this.markError(s, action, message);
    await this.save(s);
    return fail(status, error, message);
  }

  /** `atRest`: its machine certainly doesn't run. */
  private markError(s: CloudSandboxRecord, action: CloudSandboxAction, message: string, atRest = false): void {
    const now = Date.now();
    s.state = "error";
    s.error = message;
    s.failedAction = action;
    s.errorAt = now;
    // Nobody uses it now; if it runs, it is stopped. One on Halterio's own
    // account after its key is gone can't be reached, nor run.
    const stray = !atRest && action !== "delete" && s.sandboxId !== undefined && (s.connectionId !== undefined || this.provider(s) !== undefined);
    if (stray) suspect(s);
    else {
      cleared(s);
      this.rest(s, now);
    }
    if (action === "delete") s.deleteRetryAt = now + 60 * 60_000;
    this.ledger("error", s, { detail: message });
  }

  /** A provider that stopped or lost a running machine on its own (its
   * auto-stop): the record follows. False: it runs. */
  private follow(s: CloudSandboxRecord, state: SandboxState): boolean {
    if (state === "stopped" || state === "stopping") {
      this.markStopped(s, Date.now());
      s.stopReason = "provider";
      this.ledger("stop", s, { detail: "stopped by the provider" });
      return true;
    }
    if (state !== "deleted" && state !== "error") return false;
    this.markError(
      s,
      "start",
      state === "deleted" ? SANDBOX_MACHINE_GONE : "This Cloud sandbox's machine is in an error state. Start it again, or delete it.",
      true
    );
    return true;
  }

  /** `GET` checks running ones, as often as their provider likes, and a few
   * at a time (`toLookUp`). */
  private async refresh(): Promise<void> {
    const now = Date.now();
    const running = [...this.records.values()].flatMap((s) => {
      const provider = s.state === "ready" && s.sandboxId ? this.provider(s) : undefined;
      return provider ? [{ item: { s, provider }, lookedAt: this.looked.get(s.id) ?? 0, everyMs: (provider.capabilities.pollSeconds ?? 0) * 1000 }] : [];
    });
    const asked = toLookUp(running, now);
    for (const { s } of asked) this.looked.set(s.id, now);
    await mapLimit(asked, PARALLEL, async ({ s, provider }) => {
      let info: SandboxInfo;
      try {
        info = await provider.get(s.sandboxId!);
      } catch (e) {
        if (!(e instanceof SandboxError && e.kind === "notFound")) return;
        info = { state: "deleted" };
      }
      if (this.records.get(s.id) !== s || s.state !== "ready") return;
      const kept = info.retentionDays !== undefined && info.retentionDays !== s.retentionDays;
      if (kept) s.retentionDays = info.retentionDays;
      if (this.follow(s, info.state) || kept) await this.save(s);
    });
  }

  // ── routes ────────────────────────────────────────────────────────────────

  /** `GET /cloud/{org}/sandboxes`. */
  async list(caller: SandboxCaller): Promise<BookResult<SandboxesView>> {
    const refused = this.refuse(caller);
    if (refused) return refused;
    // `reason`: released apps read the 503 alone and hide Cloud.
    if (!this.host.inUse()) return fail(503, "unavailable", NOT_CONNECTED, { reason: "provider_not_connected" });
    await this.refresh();
    const made = this.host.connections.defaultFor("sandboxes")?.capabilities;
    const use = this.host.useView();
    const limit = use.maxRunning ?? NO_LIMIT;
    return {
      ok: true,
      value: {
        sandboxes: [...this.records.values()]
          .filter((s) => caller.host === undefined || s.hostDeviceId === caller.host)
          .sort((a, b) => a.createdAt - b.createdAt)
          .map((s) => this.view(s)),
        limit,
        running: this.host.agentsRunning(),
        sessionLimit: limit,
        use,
        machines: machineSizes(made?.sizes ?? []),
        gpu: made?.gpu ?? false
      }
    };
  }

  /**
   * `POST /cloud/{org}/sandboxes`. The same key answers the same sandbox
   * in any state; so does a second ask for a session's sandbox of that
   * name on that host (no name: its first), unless it is being deleted. It
   * is made on the default connection for sandboxes. At the person's maximum
   * an idle machine gives way (`room`).
   */
  async create(caller: SandboxCaller, req: CreateSandboxRequest, releasesUrl: string): Promise<BookResult<SandboxView>> {
    if (!this.host.bind(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const refused = this.refuse(caller);
    if (refused) return refused;
    if (caller.host !== undefined && req.hostDeviceId !== caller.host) {
      return fail(403, "forbidden", "A Cloud computer makes Cloud sandboxes only for itself.");
    }
    const before = this.existing(req);
    if (before) return before;
    // Before it is made, not when it pairs: the person would pay for a
    // machine nobody can use. A list that can't be read now says nothing.
    const listing = await directoryListing(this.host.env, caller.userId);
    if (listing && !(await this.lockLets(listing, caller.userId, req.hostDeviceId))) return notApproved();
    const allowed = await this.host.connections.forNew("sandboxes");
    if (!allowed.ok) return allowed;
    // That awaited: from here to the record in the map, nothing does.
    if (this.host.onHold()) return accountLeaving();
    const meanwhile = this.existing(req);
    if (meanwhile) return meanwhile;
    const connection = this.host.connections.find(allowed.value.id);
    if (!connection) return notConnected();
    const placed = placeSandbox(
      machineSizes(connection.capabilities.sizes),
      { ...(req.needs ? { needs: req.needs } : {}), ...(req.machine ? { machine: req.machine } : {}) },
      connection.capabilities.gpu,
      providerName(connection.provider)
    );
    if (!placed.ok) return fail(placed.status, placed.error, placed.message);
    const room = this.host.room(caller);
    if (!Array.isArray(room)) return room;
    const s: CloudSandboxRecord = {
      id: newSandboxId(),
      key: req.key,
      sessionId: req.sessionId,
      ...(req.sessionTitle ? { sessionTitle: req.sessionTitle } : {}),
      ...(req.name ? { name: req.name } : {}),
      hostDeviceId: req.hostDeviceId,
      ...(req.hostName ? { hostName: req.hostName } : {}),
      createdAt: Date.now(),
      state: "provisioning",
      generation: 0,
      machine: placed.size.id,
      ...(placed.clamped ? { clamped: true } : {}),
      provider: connection.provider,
      connectionId: connection.id
    };
    // In the map, and the ones giving way on their way out, before any
    // await: a concurrent create sees both, and the maximum holds.
    this.records.set(s.id, s);
    return this.warned(await takeRoom(() => this.startWorkflow(s, "create", "provisioning", { releasesUrl }), room));
  }

  private isOwnComputer(entry: DirectoryListing["devices"][number]): boolean {
    return entry.kind === "cloud" && this.host.liveComputer(entry.deviceId, entry.publicKey);
  }

  /** Whether the account lock lets this host pair with a sandbox. A Cloud
   * computer host skips the lock's approval: its entry is the edge's own and
   * no device signs it. The offer still approves only the key the computer
   * pinned at its first pairing (which the lock governed, EC-1), so only that
   * computer's engine can use it. Why that is no hole in the lock:
   * docs/design/cloud-sandboxes.md §8, "Account lock". A host the list
   * doesn't have yet is for the pairing to judge. */
  private async lockLets(listing: DirectoryListing, userId: string, deviceId: string): Promise<boolean> {
    const entry = listing.devices.find((d) => d.deviceId === deviceId);
    if (!entry || !listing.lock?.enabled || this.isOwnComputer(entry)) return true;
    return (await approvedIds(userId, listing.lock, listing.devices)).has(deviceId);
  }

  private ofSession(req: CreateSandboxRequest): CloudSandboxRecord[] {
    return [...this.records.values()].filter(
      (s) => s.sessionId === req.sessionId && s.hostDeviceId === req.hostDeviceId && s.state !== "deleting"
    );
  }

  /** What a create that was asked before answers. */
  private existing(req: CreateSandboxRequest): BookResult<SandboxView> | undefined {
    for (const s of this.records.values()) {
      if (s.key !== req.key) continue;
      if (s.sessionId !== req.sessionId || s.hostDeviceId !== req.hostDeviceId) {
        return fail(409, "key_conflict", "That key belongs to another session's Cloud sandbox.");
      }
      return { ok: true, value: this.view(s) };
    }
    const same = this.ofSession(req).find((s) => (s.name ?? "") === (req.name ?? ""));
    return same && { ok: true, value: this.view(same) };
  }

  /** `POST …/{id}/start|stop` and `DELETE …/{id}` (`undefined` value: gone). */
  async act(
    caller: SandboxCaller,
    id: string,
    action: "start" | "stop" | "delete",
    releasesUrl?: string
  ): Promise<BookResult<SandboxView | undefined>> {
    const refused = this.refuse(caller);
    if (refused) return refused;
    const s = this.visible(caller, id);
    if (!s) {
      // A delete is idempotent: one already gone is done.
      return action === "delete" && !this.records.has(id) ? { ok: true, value: undefined } : fail(404, "unknown_sandbox", "No such Cloud sandbox.");
    }
    if (action === "delete" && s.state === "deleting") return { ok: true, value: this.view(s) };
    const busy = () => (SANDBOX_BUSY.has(s.state) ? fail<never>(409, "busy", `This Cloud sandbox is ${s.state}. Try again when that's done.`) : undefined);
    const waits = busy();
    if (waits) return waits;
    switch (action) {
      case "start": {
        if (s.state === "ready") return { ok: true, value: this.view(s) };
        if (!s.sandboxId) await this.host.creates.settle({ recordId: s.id });
        if (!s.sandboxId) return fail(409, "no_machine", "This Cloud sandbox has no machine. Delete it and make a new one.");
        const refusal = await this.host.connections.forStart(s);
        if (refusal) return refusal;
        // That awaited: from here to the new state, nothing does.
        if (this.records.get(id) !== s) return fail(404, "unknown_sandbox", "No such Cloud sandbox.");
        const changed = busy();
        if (changed) return changed;
        const room = this.host.room(caller, s);
        if (!Array.isArray(room)) return room;
        return this.warned(await takeRoom(() => this.startWorkflow(s, "start", "starting", { ...(releasesUrl ? { releasesUrl } : {}) }), room));
      }
      case "stop":
        if (s.state === "stopped") return { ok: true, value: this.view(s) };
        if (!s.sandboxId) return fail(409, "no_machine", "This Cloud sandbox has no machine.");
        if (!this.provider(s)) return this.host.connections.unreachable(s);
        return this.startWorkflow(s, "stop", "stopping", { stopReason: caller.host === undefined ? "person" : "host" });
      case "delete":
        // One in an account that isn't connected would only be forgotten,
        // and go on costing there.
        if (s.sandboxId && s.connectionId !== undefined && !this.provider(s)) return this.host.connections.unreachable(s);
        return (await this.beginDelete(s)) ?? { ok: true, value: this.records.has(s.id) ? this.view(s) : undefined };
    }
  }

  /**
   * `POST …/{id}/resize`: up only. The same size or a smaller one changes
   * nothing. A provider that resumes on another size keeps the disk
   * (`fresh: false`); otherwise the machine is replaced (`fresh: true`, the
   * host syncs everything again). Either way it ends up running.
   */
  async resize(
    caller: SandboxCaller,
    id: string,
    ask: { readonly needs?: SandboxNeeds; readonly machine?: SandboxMachine },
    releasesUrl: string
  ): Promise<BookResult<SandboxView & { readonly fresh: boolean }>> {
    const found = this.find(caller, id);
    if ("ok" in found) return found;
    const s = found;
    if (SANDBOX_BUSY.has(s.state)) return fail(409, "busy", `This Cloud sandbox is ${s.state}. Try again when that's done.`);
    if (!s.sandboxId) return fail(409, "no_machine", "This Cloud sandbox has no machine. Delete it and make a new one.");
    const refusal = await this.host.connections.forStart(s);
    if (refusal) return refusal;
    // That awaited: from here to the new state, nothing does.
    if (this.records.get(id) !== s) return fail(404, "unknown_sandbox", "No such Cloud sandbox.");
    if (SANDBOX_BUSY.has(s.state)) return fail(409, "busy", `This Cloud sandbox is ${s.state}. Try again when that's done.`);
    const provider = this.provider(s);
    if (!provider) return this.host.connections.unreachable(s);
    const { sizes, gpu, resizeOnResume } = provider.capabilities;
    const placed = placeSandbox(machineSizes(sizes), ask, gpu, providerName(s.provider));
    if (!placed.ok) return fail(placed.status, placed.error, placed.message);
    const current = this.size(s);
    if (placed.size.vcpu <= current.vcpu && placed.size.memoryGb <= current.memoryGb) {
      return { ok: true, value: { ...this.view(s), fresh: false } };
    }
    const ran = SANDBOX_RUNNING.has(s.state);
    const room = ran ? [] : this.host.room(caller, s);
    if (!Array.isArray(room)) return room;
    const replace = !resizeOnResume;
    if (replace && this.host.onHold()) return accountLeaving();
    this.ledger("update", s, { detail: `resize ${s.machine} -> ${placed.size.id}${replace ? " (new machine)" : ""}` });
    s.machine = placed.size.id;
    s.clamped = placed.clamped || undefined;
    if (replace) {
      // A new machine: a new engine identity, address and ports.
      s.deviceId = undefined;
      s.hostKey = undefined;
      s.address = undefined;
      s.minted = undefined;
      s.ports = undefined;
    }
    const started = await takeRoom(() => this.startWorkflow(s, "resize", "starting", { releasesUrl, ...(replace ? { replace: true } : {}) }), room);
    if (!started.ok) return started;
    const value = { ...started.value, fresh: replace };
    return ran ? { ok: true, value } : this.warned({ ok: true, value });
  }

  /**
   * `POST …/{id}/pair {deviceId}`: a one-time pairing offer on the sandbox,
   * bound to the key the account directory lists for `deviceId`, which must
   * be the sandbox's host (D-05). The sandbox's own id and key are pinned
   * from its first offer (D-06) and checked against every other device's
   * (EC-4). While the account lock is on, a host the lock hasn't approved
   * gets no offer, except a Cloud computer of this account (the edge made
   * it and lists it itself).
   */
  async pair(caller: SandboxCaller, id: string, deviceId: string): Promise<BookResult<SandboxPairing>> {
    const found = this.find(caller, id);
    if ("ok" in found) return found;
    const s = found;
    if (deviceId !== s.hostDeviceId) return fail(403, "not_host", "Only this Cloud sandbox's host may pair with it.");
    if (s.state !== "ready" || !s.sandboxId || !s.address) {
      return fail(409, "not_ready", s.state === "stopped" ? "Start this Cloud sandbox first." : `This Cloud sandbox is ${s.state}.`);
    }
    const userId = caller.userId;
    const listing = await directoryListing(this.host.env, userId);
    if (!listing) return fail(503, "directory_unavailable", "Couldn’t read your Halterio account’s devices. Try again in a minute.");
    const entry = listing.devices.find((d) => d.deviceId === deviceId);
    if (!entry || entry.revokedAt !== undefined) {
      return fail(409, "not_in_directory", "This device isn't listed on your Halterio account yet. Try again in a minute.");
    }
    if (entry.kind !== "computer" && !this.isOwnComputer(entry)) {
      return fail(409, "use_account", "Only a computer can host a Cloud sandbox.");
    }
    if (!(await this.lockLets(listing, userId, deviceId))) return notApproved();
    const provider = this.provider(s);
    if (!provider) return this.host.connections.unreachable(s);
    const name = s.hostName && /^[A-Za-z0-9][A-Za-z0-9 ._-]{0,62}$/.test(s.hostName) ? s.hostName : "Halterio";
    let result;
    try {
      result = await provider.exec(s.sandboxId, { command: computerPairCommand(name, entry.publicKey, SANDBOX_SCOPES), timeoutSeconds: 60 });
    } catch (e) {
      return providerRefusal(e) ?? fail(502, "pair_failed", sandboxUserMessage(e, "open a pairing offer"));
    }
    const link = result.exitCode === 0 ? offerLink(result.stdout) : undefined;
    if (!link) {
      console.warn("cloud sandbox: no pairing offer", id, result.exitCode, result.stderr.slice(-300));
      return fail(502, "pair_failed", "The Cloud sandbox didn't open a pairing offer. Try again in a minute.");
    }
    const offeredId = offerDeviceId(link);
    const offeredKey = offerHostKey(link);
    const changed = () => (s.deviceId && offeredId !== s.deviceId) || (s.hostKey && offeredKey !== s.hostKey);
    if (changed()) return fail(409, "identity_changed", "This Cloud sandbox's identity changed. Delete it and make a new one.");
    const firstReport = s.hostKey === undefined && offeredId !== undefined && offeredKey !== undefined;
    if (firstReport && !(await this.firstReportIsFree(caller, s, offeredId!, offeredKey!))) {
      return fail(409, "identity_taken", "This Cloud sandbox reported an identity another device already has. Delete it and make a new one.");
    }
    // The checks above awaited other objects: check again with no await
    // before the assignment.
    if (this.records.get(s.id) !== s || changed()) {
      return fail(409, "identity_changed", "This Cloud sandbox's identity changed. Delete it and make a new one.");
    }
    if (firstReport && this.identityTaken(s, offeredId!, offeredKey!)) {
      return fail(409, "identity_taken", "This Cloud sandbox reported an identity another device already has. Delete it and make a new one.");
    }
    s.deviceId ??= offeredId;
    s.hostKey ??= offeredKey;
    this.touch(s, Date.now());
    await this.save(s);
    return { ok: true, value: { link, address: s.address, name: SANDBOX_NAME } };
  }

  private identityTaken(s: CloudSandboxRecord, deviceId: string, hostKey: string): boolean {
    if (this.host.computerHasIdentity(deviceId, hostKey)) return true;
    for (const other of this.records.values()) {
      if (other !== s && (other.deviceId === deviceId || other.hostKey === hostKey)) return true;
    }
    return false;
  }

  /** EC-4 for a sandbox: no other sandbox or computer here, no directory
   * entry and no registry device row has the id or key. Unreadable lists
   * count as taken. */
  private async firstReportIsFree(caller: SandboxCaller, s: CloudSandboxRecord, deviceId: string, hostKey: string): Promise<boolean> {
    if (this.identityTaken(s, deviceId, hostKey)) return false;
    const listing = await directoryListing(this.host.env, caller.userId);
    if (!listing || listing.devices.some((d) => d.deviceId === deviceId || d.publicKey === hostKey)) return false;
    return (await registryListsDevice(this.host.env, caller.userId, caller.orgId, deviceId)) === false;
  }

  /** Something happened on it: the idle window starts over. */
  private touch(s: CloudSandboxRecord, now: number): void {
    s.lastActivityAt = now;
    if (s.state === "ready") s.idleCheckAt = Math.max(s.idleCheckAt ?? 0, sandboxCheckAt(now, this.idleMs()));
  }

  /**
   * `POST …/{id}/activity`: what the host says (latest run, title, shown
   * ports), and activity for the idle rule. Cheap: one write, no alarm
   * change (the idle check reads `lastActivityAt` when it is due), and a
   * push of the provider's auto-stop at most every half hour (`keepUp`).
   * `alive` is less than that: the host is there, the sandbox stays idle.
   */
  async activity(caller: SandboxCaller, id: string, report: ActivityReport): Promise<BookResult<null>> {
    const found = this.find(caller, id);
    if ("ok" in found) return found;
    const s = found;
    let ports: SandboxPort[] | undefined;
    if (report.ports !== undefined) {
      ports = shownPorts(report.ports, s.minted ?? []);
      if (!ports) return fail(400, "unknown_port", "Only ports this Cloud sandbox published may be shown.");
    }
    const now = Date.now();
    if (report.run) s.run = trimRun(report.run);
    if (report.busy !== undefined && SANDBOX_AWAKE.has(s.state)) s.busy = report.busy;
    if (report.sessionTitle !== undefined) s.sessionTitle = report.sessionTitle || undefined;
    if (ports) s.ports = ports;
    if (report.alive) s.heardAt = now;
    else s.lastActivityAt = now;
    const provider = s.state === "ready" && s.sandboxId ? this.provider(s) : undefined;
    if (provider) {
      const every = Math.min(SANDBOX_TTL_EXTEND_MS, (this.ttlSeconds(provider.capabilities) * 1000) / 3);
      const pushAt = Math.min(this.keepUpAt(s) ?? Infinity, (s.ttlExtendedAt ?? s.awakeSince ?? 0) + every);
      if (now >= pushAt) this.host.waitUntil(this.keepUp(s, provider, now));
    }
    await this.save(s, false);
    return { ok: true, value: null };
  }

  /** `POST …/{id}/port {port}`: a public HTTPS URL relayed to `port` on the
   * sandbox's loopback. The same port answers the same URL. */
  async port(caller: SandboxCaller, id: string, port: number): Promise<BookResult<SandboxPort & { readonly public: true }>> {
    const found = this.find(caller, id);
    if ("ok" in found) return found;
    const s = found;
    if (port === COMPUTER_LINK_PORT) return fail(400, "reserved_port", "That port is the sandbox engine's own.");
    const known = s.minted?.find((m) => m.port === port);
    if (known) return { ok: true, value: { ...known, public: true } };
    if (s.state !== "ready" || !s.sandboxId) {
      return fail(409, "not_ready", s.state === "stopped" ? "Start this Cloud sandbox first." : `This Cloud sandbox is ${s.state}.`);
    }
    if (this.host.connections.capabilities(s)?.ports === "fixed" && !FIXED_PORTS.includes(port)) {
      const open = FIXED_PORTS.filter((p) => p !== COMPUTER_LINK_PORT).join(", ");
      return fail(409, "port_fixed", `A sandbox at ${providerName(s.provider)} publishes only ports ${open}. Serve on one of them.`);
    }
    if ((s.minted?.length ?? 0) >= MAX_SANDBOX_PORTS) {
      return fail(409, "port_limit", `A Cloud sandbox publishes at most ${MAX_SANDBOX_PORTS} ports.`);
    }
    const provider = this.provider(s);
    if (!provider) return this.host.connections.unreachable(s);
    let url: string;
    try {
      url = await hostSandboxPort(provider, s.sandboxId, port);
    } catch (e) {
      return providerRefusal(e) ?? fail(502, "port_failed", sandboxUserMessage(e, "publish the port"));
    }
    if (this.records.get(s.id) !== s) return fail(404, "unknown_sandbox", "No such Cloud sandbox.");
    const minted = { port, url };
    s.minted = [...(s.minted ?? []).filter((m) => m.port !== port), minted];
    this.touch(s, Date.now());
    await this.save(s);
    return { ok: true, value: { ...minted, public: true } };
  }

  /** `POST …/{id}/screen`: as the computer route answers. */
  async screen(caller: SandboxCaller, id: string, view: ScreenView, theme: ScreenTheme): Promise<BookResult<ComputerScreen>> {
    const found = this.find(caller, id);
    if ("ok" in found) return found;
    const s = found;
    if (s.state !== "ready" || !s.sandboxId) {
      return fail(409, "not_ready", s.state === "stopped" ? "Start this Cloud sandbox first." : `This Cloud sandbox is ${s.state}.`);
    }
    const provider = this.provider(s);
    if (!provider) return this.host.connections.unreachable(s);
    if (!provider.capabilities.screen || !provider.screen) return fail(501, "no_screen", "This Cloud sandbox's screen can't be shown.");
    const sandboxId = s.sandboxId;
    const pending = (): BookResult<ComputerScreen> => ({ ok: true, value: { view, pending: true } });
    const deadline = Date.now() + SCREEN_BUDGET_MS;
    let screen: SandboxScreen | undefined;
    while (screen === undefined) {
      try {
        const reply = await withinBudget(provider.screen(sandboxId, { view, theme }), deadline - Date.now());
        if (reply === "late") return pending();
        screen = reply;
      } catch (e) {
        if (!(e instanceof SandboxError && e.kind === "retryable")) {
          return providerRefusal(e) ?? fail(502, "screen_failed", sandboxUserMessage(e, "show the screen"));
        }
        if (Date.now() + SCREEN_RETRY_MS >= deadline) return pending();
        await new Promise((resolve) => setTimeout(resolve, SCREEN_RETRY_MS));
        if (this.records.get(id)?.state !== "ready") return fail(409, "not_ready", "This Cloud sandbox stopped.");
      }
    }
    this.touch(s, Date.now());
    await this.save(s);
    return { ok: true, value: { view, url: screen.url, expiresAt: screen.expiresAt } };
  }

  // ── workflow reports (sandbox-workflow.ts) ────────────────────────────────

  private current(id: string, generation: number): CloudSandboxRecord | undefined {
    const s = this.records.get(id);
    return s && s.generation === generation ? s : undefined;
  }

  async wfCreated(id: string, generation: number, provider: string, sandboxId: string, createdAt: number, retentionDays?: number | null): Promise<boolean> {
    const s = this.current(id, generation);
    if (!s) return false;
    this.record(s, provider, sandboxId, createdAt);
    s.retentionDays = retentionDays;
    await this.save(s);
    await this.host.creates.end(recordCreateKey(id, generation));
    return true;
  }

  async wfReady(id: string, generation: number, address?: string, installed?: InstallReport): Promise<boolean> {
    const s = this.current(id, generation);
    if (!s) return false;
    if (s.state !== "provisioning" && s.state !== "starting") return true;
    const now = Date.now();
    const report = installed && typeof installed === "object" ? installed : {};
    if (report.version && report.version !== s.version) s.version = report.version;
    if (report.failed) this.ledger("update", s, { detail: `install failed: ${report.failed}` });
    s.state = "ready";
    s.stoppedAt = undefined;
    if (address) s.address = address;
    s.lastActivityAt = now;
    s.ttlExtendedAt = now;
    s.idleCheckAt = sandboxCheckAt(now, this.idleMs());
    this.ledger("ready", s);
    await this.save(s);
    return true;
  }

  async wfStopped(id: string, generation: number): Promise<boolean> {
    const s = this.current(id, generation);
    if (!s || s.state !== "stopping") return false;
    this.markStopped(s, Date.now());
    this.ledger("stop", s);
    await this.save(s);
    return true;
  }

  /** Whether a resize may delete the machine it replaces, asked right before.
   * Not one that was given up because nobody heard that it had started
   * (`startWorkflow`): the person may have been told since that they keep
   * that machine (leaving.ts). */
  async wfReplacing(id: string, generation: number): Promise<boolean> {
    const s = this.current(id, generation);
    if (s?.state !== "starting" || s.workflow?.action !== "resize") return false;
    s.workflow.begun = true;
    await this.save(s);
    return true;
  }

  /** One of its machines is gone: the record too, unless `replaced` (a
   * resize that made a new machine keeps the record). */
  async wfDeleted(id: string, generation: number, ref: SandboxRef, operationId?: string, replaced = false): Promise<boolean> {
    const s = this.current(id, generation);
    if (!s) return false;
    // Its account is being disconnected: the step asks again, and finds the
    // record gone or the account still there.
    if (replaced && s.connectionId !== undefined && !this.host.connections.find(s.connectionId)) throw new Error("its cloud provider is being disconnected");
    markSandboxDeleted(this.host.sql(), ref, Date.now());
    this.ledger("delete", s, { ...ref, ...(operationId ? { detail: `operation ${operationId}` } : {}) });
    if (!replaced) await this.drop(s);
    else {
      // Its next one is made now: written down with nothing awaited since
      // the record let go of the old one.
      s.sandboxId = undefined;
      const { provider, connectionId } = s;
      if (connectionId !== undefined) await this.host.creates.begin({ key: recordCreateKey(id, generation), kind: "sandbox", recordId: id, provider, connectionId });
      await this.save(s);
    }
    this.host.register();
    return true;
  }

  async wfFailed(id: string, generation: number, message: string): Promise<boolean> {
    await this.host.creates.over(recordCreateKey(id, generation));
    const s = this.current(id, generation);
    if (!s) return false;
    this.markError(s, s.workflow?.action ?? "create", message);
    await this.save(s);
    await this.host.connections.doubt(s.connectionId);
    return true;
  }
}

/** A port of a sandbox's: relayed to its loopback (a server on 127.0.0.1,
 * as most dev servers listen), or, when the server already holds the port on
 * every interface (Boat's loopback relay then can't listen on the machine's
 * address: `EADDRINUSE`), to the machine's address. Found live in HC20 with
 * `python3 -m http.server`. */
export const hostSandboxPort = async (
  provider: Pick<SandboxProvider, "hostPort">,
  sandboxId: string,
  port: number
): Promise<string> => {
  try {
    return await provider.hostPort(sandboxId, port, { localhost: true });
  } catch (e) {
    if (!(e instanceof Error) || !/EADDRINUSE|address already in use|bind the service to 0\.0\.0\.0/i.test(e.message)) throw e;
    return provider.hostPort(sandboxId, port, { localhost: false });
  }
};
