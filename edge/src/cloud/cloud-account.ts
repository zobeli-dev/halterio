/**
 * CloudAccount — one Durable Object per (org, user): `cloud1/{orgId}/{userId}`
 * (docs/design/cloud-device.md, "Edge: Cloud control plane"). The single
 * source of truth for one user's Cloud:
 *
 * - the **account**: on/off and the logical Cloud device id (the vault parent
 *   every session device's provider connections are authorized through; it
 *   has no engine and no registry row);
 * - **sessions**: one per top-level chat a user runs on Cloud (the checkout
 *   picker's Cloud, on any project whose GitHub repository Cloud reaches),
 *   each with its OWN sandbox cloning that repository, session device id,
 *   enrolled runner key, idle tracking and lifecycle — sessions never share
 *   a machine;
 * - the **cloud providers** the person connected (connections.ts), on whose
 *   accounts all of these machines run;
 * - the lifecycle ledger (ledger.ts) for all of them.
 *
 * The DO decides; Workflows (workflows.ts) do the slow, retried provider work
 * per session and report back through the `wf*` methods. Every report carries
 * the chat id and the session `generation` the workflow was started for, so a
 * stale workflow (superseded by a delete or a newer lifecycle) can never
 * clobber current state. Provider-neutral: it speaks sandbox-provider.ts only,
 * and each machine is only ever reached through the connection it was made on.
 *
 * Concurrency discipline: records live in memory (loaded once under
 * blockConcurrencyWhile) and are checked-then-mutated synchronously,
 * re-checked after any await that lets other requests interleave (WebCrypto,
 * vault RPC, Workflows, the provider). That is what makes single-use
 * enrollment codes and strictly increasing token timestamps hold under
 * concurrent calls. Each session is stored under its own key so the account
 * scales with its session count.
 */
import { directoryListing, publishCloudComputer, registryListsDevice, revokeCloudComputer } from "../account-route";
import { approvedIds } from "../account-lock";
import { DurableObject } from "cloudflare:workers";
import { deletionState } from "../deletion-directory";
import { AUTH_USER_HEADER, type Env } from "../env";
import type { ErrorDetails } from "../http";
import { encodeHlc } from "../registry-core";
import { mintRunnerToken, type RunnerToken } from "../runner-token";
import { cloudIndexStub } from "./cloud-index";
import {
  constantTimeEqual,
  parseEd25519PublicKey,
  randomCode,
  runnerTokenMessage,
  sha256B64url,
  verifyEd25519
} from "./crypto";
import { isBranch, isCheckoutPath, isRepoUrl } from "./install-script";
import {
  appendLedger,
  ensureLedgerTables,
  listLedger,
  liveSandboxes,
  markSandboxDeleted,
  recordSandbox,
  type LedgerEntry,
  type LedgerEvent,
  type SandboxRef
} from "./ledger";
import {
  AWAKE_STATES,
  HEARTBEAT_STALE_MS,
  idleDecision,
  newCloudDeviceId,
  parseMachine,
  parseTtlSeconds,
  sessionCheckAt,
  sessionIdleSince,
  shouldExtendTtl,
  tokenTimestampCheck,
  workflowInstanceId,
  type CloudState,
  type WorkflowKind
} from "./policy";
import {
  DEFAULT_COMPUTER_IDLE_MS,
  NO_LIMIT,
  agentMaximumMessage,
  autoStopNote,
  stoppedDiskNote,
  cloudUse,
  makeRoom,
  minutesMs,
  runningWarning,
  type AgentMachine,
  type CloudUse,
  type CloudUseView,
  type StoredUse
} from "./cloud-use";
import {
  COMPUTER_AWAKE,
  COMPUTER_BUSY,
  COMPUTER_PREFIX,
  ENROLL_CODE_TTL_MS,
  IDLE_MISSES_MAX,
  IDLE_SILENT_MAX_MS,
  SCREEN_BUDGET_MS,
  SCREEN_RETRY_MS,
  admitRepo,
  allowRepo,
  automationIdlePlan,
  beforeDay,
  codeEnded,
  computerSizes,
  computerView,
  computerWorkflowId,
  mayBeInUse,
  needsVaultEnrollment,
  newComputerId,
  nextComputerName,
  withinBudget,
  type ComputerAction,
  type ComputerPairing,
  type ComputerScreen,
  type ComputerParams,
  type ComputerRecord,
  type ComputersView,
  type ComputerView
} from "./computers";
import {
  COMPUTER_IDLE_COMMAND,
  computerPairCommand,
  offerDeviceId,
  offerHostKey,
  offerLink,
  parseIdle,
  type IdleReport,
  type InstallReport
} from "./computer-script";
import {
  ConnectionBook,
  noSuchSize,
  notConnected,
  providerRefusal,
  type CloudProvidersView,
  type ConnectionRecord,
  type ConnectionResult,
  type MachineHandle
} from "./connections";
import { OpenCreates, recordCreateKey, sessionCreateKey, type OpenCreate } from "./creates";
import { eraseObject } from "../erase";
import { accountLeaving, answered, leaveMachines, leavingMachines, mayGo, type Hold, type Leaving, type LeavingHost, type LeavingMachine } from "./leaving";
import type { ConnectionRef } from "./leased-provider";
import { PARALLEL, PASS_SHARE, Pass, busyRecheckMs, mapLimit, toLookUp } from "./pace";
import { givesSignIns, providerName } from "./providers";
import type { ProviderUse } from "./providers/definition";
import { SandboxBook, takeRoom, type ActivityReport, type BookResult, type CreateSandboxRequest, type RunningAgent, type SandboxCaller } from "./sandbox-book";
import { cleared, mayRun, retryStop, stopStrays, suspect, type Stray, type StrayMachine } from "./strays";
import { MAX_NAMED, type AgentMaximumDetails, type SandboxNeeds, type SandboxPairing, type SandboxPort, type SandboxView, type SandboxesView } from "./sandboxes";
import {
  DELIVER_TIMEOUT_SECONDS,
  HOOK_RETENTION_MS,
  HOOK_WAKES_PER_DAY,
  MAX_DELIVERY_ATTEMPTS,
  MAX_HOOKS,
  MAX_LISTED_CALLS,
  MAX_WAITING_CALLS,
  OUTCOME_NO_HOOK,
  WAITING_RECHECK_MS,
  deliveryCommands,
  deliveryId,
  ensureHookTables,
  githubEvent,
  handedHeaders,
  hooksOn,
  newCallId,
  readDelivery,
  retryDelay,
  type DeliveryOutcome,
  type HookCallRow,
  type HookCallView
} from "./hooks";
import { BotBook, type BotResult, type BotSettingsView } from "../bot/bot-book";
import type { BotOwner } from "../bot/bot-index";
import type { BotEvent, BotTask, BotTaskView, TaskInput, TaskState } from "../bot/bot";
import {
  NOT_CONNECTED,
  SandboxError,
  effectiveTtl,
  needsReconnectMessage,
  sandboxUserMessage,
  type SandboxInfo,
  type SandboxMachine,
  type SandboxProvider,
  type SandboxScreen,
  type SandboxState,
  type ScreenTheme,
  type ScreenView
} from "./sandbox-provider";

export interface CloudCaller {
  readonly orgId: string;
  readonly userId: string;
  /** A Cloud machine acting for the chat it hosts (runner bearer): it may
   * only start and manage that chat's child sessions. Absent for the user. */
  readonly deviceId?: string;
}

/** The user action whose lifecycle failed (the UI's Retry). */
export type CloudAction = "enable" | "wake" | "sleep" | "delete";

const ACTION_OF: Record<WorkflowKind, CloudAction> = {
  provision: "enable",
  wake: "wake",
  sleep: "sleep",
  delete: "delete"
};

/** Wire shape of `CloudStatus` (crates/proto/src/cloud.rs): the account. */
export interface CloudStatusView {
  readonly state: CloudState;
  readonly deviceId?: string;
  readonly error?: string;
  readonly failedAction?: CloudAction;
  readonly lastActiveAt?: number;
  readonly awakeSessions: number;
  /** The person's own maximum for their agents, or `NO_LIMIT`. */
  readonly maxAwakeSessions: number;
  readonly use: CloudUseView;
  /** A cloud provider is connected, or a machine is left. */
  readonly available: boolean;
  readonly provider: "none" | "connected" | "needsReconnect";
}

/** Wire shape of `CloudSession`. */
export interface CloudSessionView {
  readonly chatId: string;
  readonly deviceId: string;
  readonly spaceId: string;
  /** The repository the machine clones (`owner/name`) and where. */
  readonly repo: string;
  readonly path: string;
  readonly state: CloudState;
  readonly error?: string;
  readonly failedAction?: CloudAction;
  readonly lastActiveAt?: number;
  readonly createdAt: number;
  readonly sandbox?: { readonly provider: string; readonly id: string };
  /** In the answer that makes or wakes one: many machines run now. */
  readonly warning?: string;
  /** A message waits for this sleeping machine, and why it doesn't wake yet:
   * agents are at the person's maximum. It wakes by itself. */
  readonly waiting?: string;
}

export type CloudResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly status: number; readonly error: string; readonly message: string; readonly details?: ErrorDetails };

/** The repository a session sandbox clones. */
export interface SessionProject {
  readonly cloneUrl: string;
  readonly path: string;
  readonly defaultBranch: string;
}

export interface ProvisionParams {
  readonly orgId: string;
  readonly userId: string;
  readonly chatId: string;
  /** The session device. */
  readonly deviceId: string;
  /** The account's logical Cloud device. */
  readonly accountDeviceId: string;
  readonly generation: number;
  /** Provider the sandbox lives (or will live) on. */
  readonly provider: string;
  /** The connection it runs on. Absent: Halterio's own account. */
  readonly connection?: ConnectionRef;
  /** One-time code; the DO keeps only its hash. Lives in the instance's
   * params until the workflow ends (never in a step output). */
  readonly enrollCode: string;
  readonly edgeUrl: string;
  readonly project: SessionProject;
  /** Set when retrying a failed provision on the sandbox it already made. */
  readonly sandboxId?: string;
}

export interface LifecycleParams {
  readonly orgId: string;
  readonly userId: string;
  readonly chatId: string;
  readonly deviceId: string;
  readonly generation: number;
  readonly provider: string;
  /** The connection it runs on. Absent: Halterio's own account. */
  readonly connection?: ConnectionRef;
  readonly sandboxId: string;
}

export interface EnrollRequest extends CloudCaller {
  readonly deviceId: string;
  readonly code: string;
  readonly publicKey: string;
}

export interface TokenRequest extends CloudCaller {
  readonly deviceId: string;
  readonly ts: number;
  readonly sig: string;
  /** A Cloud computer's `link` or `sandbox` token instead of its vault token. */
  readonly scope?: "link" | "sandbox";
}

export interface Heartbeat {
  readonly activeRuns: number;
  readonly clients: number;
}

/** The GitHub repository a new session runs on (its project's origin). */
export interface RepoInput {
  readonly fullName: string;
  readonly cloneUrl: string;
  readonly defaultBranch: string;
}

/** A session's repository and where its machine checks it out. */
interface SessionRepo extends RepoInput {
  readonly path: string;
}

interface AccountRecord {
  state: "off" | "ready" | "deleting" | "error";
  /** Bumped on account delete; never reset. */
  generation: number;
  orgId?: string;
  userId?: string;
  /** The logical Cloud device. */
  deviceId?: string;
  deviceCreatedAt?: number;
  deletingSince?: number;
  error?: string;
  failedAction?: CloudAction;
  /** A failed sweep of deleted sessions' devices retries then
   * (`sweepStaleDevices`). */
  sweepDevicesAt?: number;
  /** The next check for machines whose chat is gone (`sweepOrphans`). */
  nextOrphanSweepAt?: number;
  /** Logical device ids of earlier times Cloud was on (each turn-off
   * revokes one). Connections still authorized for them move to the new
   * one on enable. Survives turning Cloud off. */
  retiredDeviceIds?: string[];
  /** Outside calls wait to be handed to a computer (hooks.ts): look then. */
  nextHookAt?: number;
  /** The Halterio bot's tasks (bot/bot-book.ts): look then. */
  nextBotAt?: number;
}

interface SessionRecord extends Stray {
  chatId: string;
  /** The project (on whichever device) the chat belongs to. */
  spaceId: string;
  repo: SessionRepo;
  /** The branch the session starts from (picked in the composer); absent =
   * the repository's default branch. */
  baseBranch?: string;
  /** The session device (`cloud-{uuid}`). */
  deviceId: string;
  createdAt: number;
  state: CloudState;
  /** Bumped on every lifecycle start (and on delete); workflow reports for an
   * older generation are ignored. */
  generation: number;
  provider?: string;
  /** The connection its machine was made on (connections.ts). Absent: on
   * Halterio's own account, before people connected theirs. */
  connectionId?: string;
  sandboxId?: string;
  runnerKey?: string;
  enrollHash?: string;
  /** When that code ends, unused (Unix ms; `ENROLL_CODE_TTL_MS`). */
  enrollUntil?: number;
  enrolledAt?: number;
  lastTokenTs?: number;
  /** Set by a wake; the runner's first token or heartbeat clears it and fires
   * the WakeWorkflow's `online` event. */
  awaitingOnline?: boolean;
  lastActiveAt?: number;
  lastHeartbeatAt?: number;
  activeRuns: number;
  clients: number;
  lastTtlExtendAt?: number;
  /** Throttles the "ready but silent — did the provider auto-stop it?" probe. */
  lastProbeAt?: number;
  workflow?: { kind: WorkflowKind; id: string };
  /** A wake requested while stopping: start it as soon as the stop lands. */
  pendingWake?: boolean;
  /** A message waits for it, and agents are at the person's maximum: it wakes
   * once there is room (`wakeWaiting`). Since when, and the next look. */
  waitingSince?: number;
  roomCheckAt?: number;
  /** A delete failed half-way; only a delete may proceed from here. */
  pendingDelete?: boolean;
  deletingSince?: number;
  error?: string;
  failedAction?: CloudAction;
  idleCheckAt?: number;
  /** When the machine last started running (provision or wake). */
  awakeSince?: number;
  /** A delegate: the chat whose machine started this session. One level
   * only — a child never starts children of its own. */
  parentChatId?: string;
  /** Failed deletes so far, and when the next one runs on its own: a
   * machine nobody can reach must not go on costing until someone retries. */
  deleteAttempts?: number;
  deleteRetryAt?: number;
}

const ACCOUNT_KEY = "account";
/** Set while the person's account is being deleted (leaving.ts). */
const HOLD_KEY = "hold";
/** How the person lets their agents use Cloud. Not in the account record,
 * which starts over when Cloud is turned off. */
const USE_KEY = "use";
/** Entries one storage write takes. */
const PUT_MAX = 128;
/** Earlier logical device ids remembered for moving connections over. */
const RETIRED_DEVICES_KEPT = 8;
/** The alarm never fires sooner than this after it was set: whatever is due
 * and stays due must not turn into a loop. */
const ALARM_FLOOR_MS = 1_000;
/** ... nor than this once something in a pass threw: it may do so again. */
const ALARM_TROUBLED_MS = 60_000;
/** How often a Cloud that is held asks whether that deletion has begun. */
const HOLD_ASK_MS = 5 * 60_000;
/** Whether a busy machine became idle meanwhile is looked at this often while
 * a message waits for room. One that stops makes room at once. */
const ROOM_CHECK_MS = 60_000;
const MACHINE_GONE = "This Cloud machine no longer exists. Delete it and make a new one.";
const COMPUTER_GONE = "This Cloud computer's machine no longer exists. Delete it and add a new one.";
const SESSION_PREFIX = "session:";
/** A delete that crashed mid-way may be retried after this long. */
const DELETE_STUCK_MS = 5 * 60_000;
/** Waits before retrying a failed delete on its own; the last repeats. */
const DELETE_RETRY_MS = [60_000, 5 * 60_000, 15 * 60_000, 60 * 60_000];
/** How often machines are checked against their chats, and how old a
 * session must be before a missing chat row counts as deleted (the laptop
 * writes the row after the session starts). */
const ORPHAN_SWEEP_MS = 10 * 60_000;
const ORPHAN_GRACE_MS = 15 * 60_000;
/** Chats asked about in one check, and when the next is with more left. */
const ORPHAN_SHARE = 40;
const ORPHAN_NEXT_MS = 60_000;
/** The writer the edge's own registry ops are attributed to (and clocked by). */
const REGISTRY_WRITER = "cloud-edge";
/** Mirrors `halterio_proto::CLOUD_SESSION_CAPABILITY` (a session machine's device). */
const CLOUD_SESSION_CAPABILITY = "cloud-session";
const SWEEP_RETRY_MS = 5 * 60_000;
const SWEEP_TOGETHER_MS = 10_000;
const FULL_NAME_RE = /^[A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100}$/;
/** Where a session machine checks its repository out (one per machine;
 * `CLOUD_PROJECTS_ROOT` overrides it for a local stack). */
const CLOUD_PROJECTS_ROOT = "/home/user";
const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

/** A message waits for this machine, and it for room among those agents run. */
const isWaiting = (s: SessionRecord): boolean => s.waitingSince !== undefined && s.state === "sleeping" && !s.pendingDelete;

const waitsNoMore = (s: SessionRecord): void => {
  s.waitingSince = undefined;
  s.roomCheckAt = undefined;
};

const freshAccount = (generation: number, caller?: CloudCaller): AccountRecord => ({
  state: "off",
  generation,
  ...(caller ? { orgId: caller.orgId, userId: caller.userId } : {})
});

const fail = <T>(status: number, error: string, message: string, details?: ErrorDetails): CloudResult<T> => ({
  ok: false,
  status,
  error,
  message,
  ...(details ? { details } : {})
});

/** A session's machine as the connections see it. A record from before
 * providers were named is Boat's. */
const machineOf = (s: SessionRecord) => ({ provider: s.provider ?? "boat", ...(s.connectionId ? { connectionId: s.connectionId } : {}) });

const explain = (e: unknown): string =>
  e instanceof SandboxError ? `${e.provider} ${e.providerCode}: ${e.message}` : String(e);

/** Undefined: its provider can't say now. */
const machineState = async (provider: SandboxProvider, sandboxId: string): Promise<SandboxState | undefined> => {
  try {
    return (await provider.get(sandboxId)).state;
  } catch (e) {
    return e instanceof SandboxError && e.kind === "notFound" ? "deleted" : undefined;
  }
};

/** An idle check's: the engine's own, or that it couldn't be asked. */
type IdleAnswer = IdleReport | { readonly kind: "unasked" };

/** When a delete runs again by itself: a failed one, one whose account
 * couldn't be reached, or one stuck mid-way (a lost workflow). */
const deleteDueAt = (s: SessionRecord): number | undefined =>
  s.deleteRetryAt ?? (s.state === "deleting" ? (s.deletingSince ?? 0) + DELETE_STUCK_MS : undefined);

const computerDeleteDueAt = (c: ComputerRecord): number | undefined => (c.state === "error" ? c.deleteRetryAt : undefined);

/** Nothing is known against a computer's engine: it answered, or is at rest. */
const accountedFor = (c: ComputerRecord): void => {
  cleared(c);
  c.idleMisses = undefined;
  c.silentSince = undefined;
  c.idleStop = undefined;
};

export class CloudAccount extends DurableObject<Env> {
  private acct: AccountRecord = freshAccount(0);
  private readonly sessions = new Map<string, SessionRecord>();
  /** session device id → chat id */
  private readonly byDevice = new Map<string, string>();
  /** Cloud computers (computers.ts), by id. */
  private readonly computers = new Map<string, ComputerRecord>();
  /** Cloud sandboxes (sandboxes.ts, sandbox-book.ts). */
  private readonly sandboxBook: SandboxBook;
  /** The person's cloud providers (connections.ts). */
  private readonly connections: ConnectionBook;
  /** Machines on their way (creates.ts). */
  private readonly creates: OpenCreates;
  /** When each computer was last looked up for a list. */
  private readonly looked = new Map<string, number>();
  /** When each session's chat was last looked up (`sweepOrphans`). */
  private readonly chatChecked = new Map<string, number>();
  private storedUse: StoredUse = {};
  private use: CloudUse = cloudUse(undefined);
  private alarmNotBefore = 0;
  /** The person's account is being deleted (leaving.ts). */
  private held: (Hold & Pick<CloudCaller, "userId">) | undefined;
  /** What the index is still being told (`register`). */
  private readonly registering = new Set<Promise<void>>();
  /** The Halterio bot's tasks (bot/bot-book.ts). */
  private readonly bot: BotBook;
  private tablesReady = false;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.connections = new ConnectionBook({
      env,
      storage: ctx.storage,
      owner: () => this.owner(),
      machines: () => this.machines(),
      creates: () => this.creates,
      ttlLifted: (id) => this.liftTtl(id),
      onHold: () => this.onHold
    });
    this.creates = new OpenCreates({
      storage: ctx.storage,
      connections: this.connections,
      take: (create, sandboxId) => this.takeMachine(create, sandboxId),
      held: (sandboxId) => this.machines().some((m) => m.sandboxId === sandboxId),
      mayDelete: (create) => this.mayDelete(create),
      armAlarm: () => this.armAlarm()
    });
    this.sandboxBook = new SandboxBook({
      env,
      storage: ctx.storage,
      connections: this.connections,
      creates: this.creates,
      inUse: () => this.inUse(),
      use: () => this.use,
      useView: () => this.useView(),
      agentsRunning: () => this.agents(Date.now()).length,
      room: (caller, starting) => this.room(caller, starting),
      waitUntil: (work) => ctx.waitUntil(work),
      sql: () => this.sql(),
      account: () => ({ orgId: this.acct.orgId, userId: this.acct.userId }),
      bind: (caller) => this.bind(caller),
      matches: (caller) => this.matches(caller),
      onHold: () => this.onHold,
      mayGo: (id) => this.mayGo(id),
      saveAccount: () => this.saveAccount(),
      armAlarm: () => this.armAlarm(),
      register: (made) => this.register(made ? [made] : []),
      liveComputer: (deviceId, hostKey) =>
        [...this.computers.values()].some(
          (c) =>
            c.deviceId === deviceId && c.vault?.key !== undefined && c.state !== "deleting" && (hostKey === undefined || c.hostKey === hostKey)
        ),
      computerHasIdentity: (deviceId, hostKey) =>
        [...this.computers.values()].some((c) => c.deviceId === deviceId || c.hostKey === hostKey)
    });
    this.bot = new BotBook({
      env,
      sql: () => this.sql(),
      bind: (owner) => this.bind(owner),
      owner: () => (this.acct.orgId && this.acct.userId ? { orgId: this.acct.orgId, userId: this.acct.userId } : undefined),
      computers: () => [...this.computers.values()],
      computer: (id) => this.computers.get(id),
      wakeRefusal: (c) => this.startRefusal(c, "Your Cloud computer"),
      wake: (c) => this.wakeForCall(c, "bot task"),
      provider: (c) => this.connections.provider(c),
      deviceName: async (deviceId) => {
        if (!this.acct.userId) return undefined;
        const listing = await directoryListing(env, this.acct.userId);
        const d = listing?.devices.find((d) => d.deviceId === deviceId && d.revokedAt === undefined && d.kind === "computer");
        return d?.name;
      },
      nextAt: () => this.acct.nextBotAt,
      setNextAt: (at) => {
        this.acct.nextBotAt = at;
      },
      save: () => this.saveAccount()
    });
    void ctx.blockConcurrencyWhile(async () => {
      await this.connections.load();
      await this.creates.load();
      await this.sandboxBook.load();
      this.acct = (await ctx.storage.get<AccountRecord>(ACCOUNT_KEY)) ?? freshAccount(0);
      this.held = await ctx.storage.get(HOLD_KEY);
      this.setUse((await ctx.storage.get<StoredUse>(USE_KEY)) ?? {});
      for (const [, session] of await ctx.storage.list<SessionRecord>({ prefix: SESSION_PREFIX })) {
        this.sessions.set(session.chatId, session);
        this.byDevice.set(session.deviceId, session.chatId);
      }
      for (const [, computer] of await ctx.storage.list<ComputerRecord>({ prefix: COMPUTER_PREFIX })) {
        this.computers.set(computer.id, computer);
      }
    });
  }

  // ── plumbing ──────────────────────────────────────────────────────────────

  /** The ledger's tables, created lazily so an unauthenticated /runner/* probe
   * against a never-enabled (org, user) leaves no storage behind. */
  private sql(): SqlStorage {
    if (!this.tablesReady) {
      ensureLedgerTables(this.ctx.storage.sql);
      this.tablesReady = true;
    }
    return this.ctx.storage.sql;
  }

  private async saveAccount(): Promise<void> {
    await this.ctx.storage.put(ACCOUNT_KEY, this.acct);
    await this.armAlarm();
  }

  private async saveSession(s: SessionRecord): Promise<void> {
    await this.ctx.storage.put(`${SESSION_PREFIX}${s.chatId}`, s);
    await this.armAlarm();
  }

  private async dropSession(s: SessionRecord): Promise<void> {
    this.sessions.delete(s.chatId);
    this.byDevice.delete(s.deviceId);
    this.chatChecked.delete(s.chatId);
    await this.ctx.storage.delete(`${SESSION_PREFIX}${s.chatId}`);
    await this.armAlarm();
  }

  private async armAlarm(): Promise<void> {
    const deletes = () => [...[...this.sessions.values()].map(deleteDueAt), ...[...this.computers.values()].map(computerDeleteDueAt)];
    const upkeep = this.onHold ? [this.held?.until, ...deletes()] : this.upkeepDue();
    const due = [...upkeep, ...this.sandboxBook.dueTimes(), ...this.creates.dueTimes()].filter((at) => at !== undefined);
    if (due.length === 0) await this.ctx.storage.deleteAlarm();
    else await this.ctx.storage.setAlarm(Math.max(Date.now() + ALARM_FLOOR_MS, this.alarmNotBefore, due.reduce((a, b) => Math.min(a, b))));
  }

  /** When something here wants to be looked at. */
  private upkeepDue(): number[] {
    const due: number[] = [];
    for (const s of this.sessions.values()) {
      const checkAt = this.sessionDueAt(s);
      if (checkAt !== undefined) due.push(checkAt);
      if (s.stopRetryAt !== undefined) due.push(s.stopRetryAt);
      const deleteAt = deleteDueAt(s);
      if (deleteAt !== undefined) due.push(deleteAt);
      const wakeAt = this.waitingWakeAt(s);
      if (wakeAt !== undefined) due.push(wakeAt);
    }
    // While any machine exists, it is checked against its chat.
    if (this.sessions.size > 0) {
      this.acct.nextOrphanSweepAt ??= Date.now() + ORPHAN_SWEEP_MS;
      due.push(this.acct.nextOrphanSweepAt);
    }
    for (const c of this.computers.values()) {
      const checkAt = this.computerDueAt(c);
      if (checkAt !== undefined) due.push(checkAt);
      const keepUpAt = this.keepUpAt(c);
      if (keepUpAt !== undefined) due.push(this.connections.tendable(c) ? keepUpAt : Math.max(keepUpAt, this.connections.nextTry(c, Date.now())));
      if (c.wakeAt !== undefined) due.push(c.wakeAt);
      if (c.stopRetryAt !== undefined) due.push(c.stopRetryAt);
      if (c.deleteRetryAt !== undefined) due.push(c.deleteRetryAt);
    }
    if (this.acct.sweepDevicesAt !== undefined) due.push(this.acct.sweepDevicesAt);
    if (this.acct.nextHookAt !== undefined) due.push(this.acct.nextHookAt);
    if (this.acct.nextBotAt !== undefined) due.push(this.acct.nextBotAt);
    return due;
  }

  private matches(caller: CloudCaller): boolean {
    return this.acct.orgId === caller.orgId && this.acct.userId === caller.userId;
  }

  private get onHold(): boolean {
    return this.held !== undefined;
  }

  /** Whether a delete of this machine may begin now. */
  private mayGo(id: string | undefined): boolean {
    if (!this.held) return true;
    const machine = this.machines().find((m) => m.id === id);
    return machine === undefined || mayGo(machine, new Set(this.held.choice.delete));
  }

  /** First authenticated management call stamps the DO's identity (a DO
   * cannot read its own name); later calls must match it. */
  private bind(caller: CloudCaller): boolean {
    // Nothing more is made for someone whose account goes.
    if (this.onHold) return false;
    if (this.acct.orgId === undefined) {
      this.acct.orgId = caller.orgId;
      this.acct.userId = caller.userId;
      return true;
    }
    return this.matches(caller);
  }

  private workflowsBound(): boolean {
    const e = this.env;
    return Boolean(e.CLOUD_PROVISION && e.CLOUD_WAKE && e.CLOUD_SLEEP && e.CLOUD_DELETE);
  }

  private providerOf(s: SessionRecord, purpose?: "use" | "cleanup"): SandboxProvider | undefined {
    return this.connections.provider(machineOf(s), purpose);
  }

  private owner(): { readonly orgId: string; readonly userId: string } {
    const { orgId, userId } = this.acct;
    if (!orgId || !userId) throw new Error("this Cloud account has no owner yet");
    return { orgId, userId };
  }

  /** Every machine record here, as the connections see them. Sandboxes
   * first: a computer that is forgotten takes the ones it hosts with it. */
  private machines(): MachineHandle[] {
    return [
      ...this.sandboxBook.handles(),
      ...[...this.sessions.values()].map((s): MachineHandle => ({
        use: "sandboxes",
        kind: "session",
        id: s.deviceId,
        name: `Cloud chat on ${s.repo.fullName}`,
        running: AWAKE_STATES.has(s.state),
        busy: !["ready", "sleeping", "error"].includes(s.state),
        leaving: s.state === "deleting" || s.pendingDelete === true,
        ...machineOf(s),
        ...(s.sandboxId ? { sandboxId: s.sandboxId } : {}),
        adopt: async (connectionId) => {
          if (this.sessions.get(s.chatId) !== s || s.connectionId !== undefined) return;
          s.connectionId = connectionId;
          await this.saveSession(s);
        },
        forget: () => this.forgetSession(s),
        remove: () => this.beginDelete(this.owner(), s)
      })),
      ...[...this.computers.values()].map((c): MachineHandle => ({
        use: "computers",
        kind: "computer",
        id: c.id,
        name: c.name,
        running: COMPUTER_AWAKE.has(c.state),
        busy: COMPUTER_BUSY.has(c.state),
        leaving: c.state === "deleting" || c.deleteRetryAt !== undefined,
        provider: c.provider,
        ...(c.connectionId ? { connectionId: c.connectionId } : {}),
        ...(c.sandboxId ? { sandboxId: c.sandboxId } : {}),
        adopt: async (connectionId) => {
          if (this.computers.get(c.id) !== c || c.connectionId !== undefined) return;
          c.connectionId = connectionId;
          await this.saveComputer(c);
        },
        forget: () => this.forgetComputer(c, "forgotten: its cloud provider was disconnected"),
        remove: () => this.computerAction(this.owner(), c.id, "delete")
      }))
    ];
  }

  /** Cloud means something here: a provider is connected, or a machine is
   * left. */
  private inUse(): boolean {
    return this.connections.any() || this.sessions.size > 0 || this.computers.size > 0 || this.sandboxBook.any();
  }

  private setUse(stored: StoredUse): void {
    this.storedUse = stored;
    this.use = cloudUse(stored);
  }

  /** The idle window of session machines; null: never. */
  private idleMs(): number | null {
    return minutesMs(this.use.sandboxIdleMinutes);
  }

  private ledger(event: LedgerEvent, s?: SessionRecord, extra: Omit<LedgerEntry, "at" | "event"> = {}): void {
    appendLedger(this.sql(), {
      at: Date.now(),
      event,
      ...(s
        ? { chatId: s.chatId, provider: s.provider, sandboxId: s.sandboxId, workflowId: s.workflow?.id }
        : {}),
      ...extra
    });
  }

  private sessionRuns(s: SessionRecord, now: number): boolean {
    return AWAKE_STATES.has(s.state) || this.strays(s, machineOf(s), s.lastTtlExtendAt, now);
  }

  private awakeCount(): number {
    const now = Date.now();
    let n = 0;
    for (const s of this.sessions.values()) if (this.sessionRuns(s, now)) n++;
    return n;
  }

  /** Its machine may be running after a failure: until its stop gets
   * through, or its provider's own auto-stop is past. */
  private strays(
    record: Stray & { readonly awakeSince?: number },
    machine: { readonly provider: string; readonly connectionId?: string },
    ttlExtendedAt: number | undefined,
    now: number
  ): boolean {
    if (!mayRun(record)) return false;
    const ttl = this.ttlFor(machine);
    return ttl === null || now < (ttlExtendedAt ?? record.awakeSince ?? now) + ttl * 1000;
  }

  // ── how agents use Cloud (cloud-use.ts) ───────────────────────────────────

  /** What runs for agents: session machines and sandboxes, never the Cloud
   * computers a person adds. */
  private agents(now: number): AgentMachine<RunningAgent>[] {
    const sessions = [...this.sessions.values()]
      .filter((s) => this.sessionRuns(s, now))
      .map((s): AgentMachine<RunningAgent> => {
        // One that can't be reached wouldn't stop for this.
        const idleSince = this.connections.tendable(machineOf(s)) && this.stoppable(machineOf(s)) ? sessionIdleSince(s, now) : undefined;
        return {
          item: { record: s, named: (caller) => ({ id: s.chatId, ...(caller.host === undefined ? { sessionTitle: s.repo.fullName } : {}) }), giveWay: () => this.beginSleep(s, "made room for another machine") },
          ...(idleSince === undefined ? {} : { idleSince })
        };
      });
    return [...sessions, ...this.sandboxBook.agents(now)];
  }

  /**
   * Room for one more machine an agent runs: what must stop first, or the
   * refusal at the person's own maximum. Changes nothing. The caller goes on
   * with `takeRoom` and nothing awaited in between: then no concurrent start
   * sees room there isn't.
   */
  private room(caller: { readonly host?: string; readonly deviceId?: string }, starting?: object): CloudResult<never> | RunningAgent[] {
    const { maxRunning } = this.use;
    if (maxRunning === null) return [];
    const running = this.agents(Date.now()).filter((m) => m.item.record !== starting);
    const room = makeRoom(running, maxRunning);
    if (room) return room;
    // `error` and `limit`: what released engines know it by.
    const details: AgentMaximumDetails = {
      code: "agent_maximum",
      maximum: maxRunning,
      limit: maxRunning,
      // Those in use: with more running than a lowered maximum allows, idle
      // ones may be among them, and those hold nobody up.
      running: running.filter((m) => m.idleSince === undefined).slice(0, MAX_NAMED).map((m) => m.item.named(caller))
    };
    return fail(409, "sandbox_limit", agentMaximumMessage(maxRunning), { ...details });
  }

  /** The providers of every machine that may be billed to the person as
   * running, one name for each machine. Those on Halterio's own account
   * aren't. */
  private billed(now: number): string[] {
    const machines = [
      ...[...this.sessions.values()].filter((s) => this.sessionRuns(s, now)).map(machineOf),
      ...[...this.computers.values()].filter((c) => COMPUTER_AWAKE.has(c.state) || this.strays(c, c, c.ttlExtendedAt, now)),
      ...this.sandboxBook.running(now),
      ...this.creates.unnamed()
    ];
    return machines.filter((m) => m.connectionId !== undefined).map((m) => providerName(m.provider));
  }

  private useView(): CloudUseView {
    const billed = this.billed(Date.now());
    const warning = runningWarning(billed, this.use.warnAt);
    const never = this.use.computerIdleMinutes === null || this.use.sandboxIdleMinutes === null;
    const notes = [never ? autoStopNote(this.connections.stoppingByThemselves()) : undefined, stoppedDiskNote(this.connections.keepingStopped(), this.use.deleteStoppedDays)];
    const note = notes.filter((n) => n !== undefined).join(" ");
    return { ...this.shownUse(), running: billed.length, ...(warning ? { warning } : {}), ...(note ? { note } : {}) };
  }

  /** The setting as apps read it: nothing about sign-ins where no connected
   * provider has any to give. */
  private shownUse(): Omit<CloudUseView, "running"> {
    const { providerSignIns, ...use } = this.use;
    return this.connections.giveSignIns() ? { ...use, providerSignIns } : use;
  }

  /** The answer to what made or started a machine, with the warning. */
  private warned<T extends object>(result: CloudResult<T>): CloudResult<T & { readonly warning?: string }> {
    if (!result.ok) return result;
    const { warning } = this.useView();
    return warning ? { ok: true, value: { ...result.value, warning } } : result;
  }

  /**
   * `PUT /cloud/{org}/use`. It holds at once: whatever runs is due by the new
   * windows from now on, also what is overdue by them. A lower maximum stops
   * nothing; the next start meets it.
   */
  async changeUse(caller: CloudCaller, change: StoredUse): Promise<CloudResult<Omit<CloudUseView, "running">>> {
    if (caller.deviceId !== undefined) return fail(403, "forbidden", "Only a person changes how agents use Cloud.");
    if (!this.bind(caller)) return fail(403, "forbidden", "Not your Cloud.");
    this.setUse({ ...this.storedUse, ...change });
    const now = Date.now();
    const sessionMs = this.idleMs();
    const computerMs = this.computerIdleMs();
    const moved: [string, unknown][] = this.sandboxBook.useChanged(now);
    for (const s of this.sessions.values()) {
      if (s.state !== "ready") continue;
      s.idleCheckAt = Math.max(now, sessionCheckAt(s, sessionMs));
      moved.push([`${SESSION_PREFIX}${s.chatId}`, s]);
    }
    for (const c of this.computers.values()) {
      if (c.state !== "ready") continue;
      const at = computerMs === null ? undefined : Math.max(now, (c.lastActiveAt ?? now) + computerMs);
      // One whose engine didn't answer has its windows counted: no extra
      // question, or changing the setting back and forth would stop it.
      const unheard = c.idleMisses !== undefined || c.silentSince !== undefined;
      c.idleCheckAt = at !== undefined && unheard ? now + computerMs! : at;
      moved.push([`${COMPUTER_PREFIX}${c.id}`, c]);
    }
    // One write to storage: nothing is awaited between its parts.
    const puts: Promise<void>[] = [this.ctx.storage.put(USE_KEY, this.storedUse), this.ctx.storage.put(ACCOUNT_KEY, this.acct)];
    for (let i = 0; i < moved.length; i += PUT_MAX) puts.push(this.ctx.storage.put(Object.fromEntries(moved.slice(i, i + PUT_MAX))));
    await Promise.all(puts);
    await this.armAlarm();
    return { ok: true, value: this.shownUse() };
  }

  /** The auto-stop its machines run with, seconds. */
  private ttlFor(machine: { readonly provider: string; readonly connectionId?: string }): number | null {
    const capabilities = this.connections.capabilities(machine);
    return capabilities ? effectiveTtl(capabilities, parseTtlSeconds(this.env.CLOUD_TTL_SECONDS)) : null;
  }

  /** An account that needed an auto-stop (a trial) no longer does: its
   * running machines still have the one they were started with, and nothing
   * would push it out any more. Cloud sandboxes keep theirs: they always
   * have one (sandbox-book.ts `keepUp`). */
  private liftTtl(connectionId: string): void {
    const running = [
      ...[...this.sessions.values()].map((s) => ({ state: s.state, sandboxId: s.sandboxId, machine: machineOf(s) })),
      ...[...this.computers.values()].map((c) => ({ state: c.state, sandboxId: c.sandboxId, machine: { provider: c.provider, ...(c.connectionId ? { connectionId: c.connectionId } : {}) } }))
    ].filter(({ state, sandboxId, machine }) => state === "ready" && sandboxId && machine.connectionId === connectionId);
    this.ctx.waitUntil(
      mapLimit(running, PARALLEL, async ({ sandboxId, machine }) => {
        try {
          await this.connections.provider(machine)?.extendTtl(sandboxId!, this.ttlFor(machine));
        } catch (e) {
          console.warn("cloud: lifting an auto-stop failed", sandboxId, explain(e));
        }
      })
    );
  }

  private accountView(): CloudStatusView {
    const a = this.acct;
    let lastActiveAt: number | undefined;
    for (const s of this.sessions.values()) {
      if (s.lastActiveAt !== undefined && (lastActiveAt === undefined || s.lastActiveAt > lastActiveAt)) {
        lastActiveAt = s.lastActiveAt;
      }
    }
    const error = this.accountError();
    return {
      state: a.state,
      ...(a.deviceId ? { deviceId: a.deviceId } : {}),
      ...(error ? { error } : {}),
      ...(a.state === "error" && a.failedAction ? { failedAction: a.failedAction } : {}),
      ...(lastActiveAt ? { lastActiveAt } : {}),
      awakeSessions: this.awakeCount(),
      maxAwakeSessions: this.use.maxRunning ?? NO_LIMIT,
      use: this.useView(),
      available: this.inUse(),
      provider: this.connections.status()
    };
  }

  /** What is wrong with the account; while it is being turned off, the
   * machine that keeps it from being off, and the way out. */
  private accountError(): string | undefined {
    const { state, error } = this.acct;
    if (state !== "deleting") return error;
    const s = [...this.sessions.values()].find((x) => x.state === "error" && x.pendingDelete);
    if (!s) return error;
    const machine = machineOf(s);
    const account = this.connections.find(machine.connectionId)?.account;
    const where = `your ${providerName(machine.provider)} account${account ? ` (${account})` : ""}`;
    return this.connections.tendable(machine)
      ? `Cloud isn’t off yet: a machine in ${where} couldn’t be deleted. Halterio keeps trying.${s.error ? ` ${s.error}` : ""}`
      : needsReconnectMessage(`Cloud isn’t off yet, because a machine is left in ${where}. Connect that account again, or disconnect it and keep the machine there.`);
  }

  private sessionView(s: SessionRecord): CloudSessionView {
    const { maxRunning } = this.use;
    return {
      chatId: s.chatId,
      deviceId: s.deviceId,
      spaceId: s.spaceId,
      repo: s.repo.fullName,
      path: s.repo.path,
      state: s.state,
      ...(s.error ? { error: s.error } : {}),
      ...(s.state === "error" && s.failedAction ? { failedAction: s.failedAction } : {}),
      ...(s.lastActiveAt ? { lastActiveAt: s.lastActiveAt } : {}),
      createdAt: s.createdAt,
      ...(isWaiting(s) && maxRunning !== null ? { waiting: agentMaximumMessage(maxRunning) } : {}),
      ...(s.provider && s.sandboxId ? { sandbox: { provider: s.provider, id: s.sandboxId } } : {})
    };
  }

  private okAccount(): CloudResult<CloudStatusView> {
    return { ok: true, value: this.accountView() };
  }

  private okSession(s: SessionRecord): CloudResult<CloudSessionView> {
    return { ok: true, value: this.sessionView(s) };
  }

  private workflowBinding(kind: WorkflowKind): Workflow | undefined {
    switch (kind) {
      case "provision":
        return this.env.CLOUD_PROVISION;
      case "wake":
        return this.env.CLOUD_WAKE;
      case "sleep":
        return this.env.CLOUD_SLEEP;
      case "delete":
        return this.env.CLOUD_DELETE;
    }
  }

  /** Tell the index (the hourly walk's list) about this account, and of a
   * machine just made. Best effort: the hourly walk registers all there are. */
  private register(sandboxes: readonly SandboxRef[] = []): void {
    const index = cloudIndexStub(this.env);
    const { orgId, userId, deviceId } = this.acct;
    if (!index || !orgId || !userId) return;
    const told: Promise<void> = index
      .register({ orgId, userId, deviceId, sandboxes })
      .catch((e: unknown) => console.warn("cloud.index register failed", String(e)))
      .then(() => void this.registering.delete(told));
    this.registering.add(told);
    this.ctx.waitUntil(told);
  }

  private sendEvent(s: SessionRecord, kind: WorkflowKind, type: "enrolled" | "online"): void {
    const workflow = s.workflow;
    const binding = this.workflowBinding(kind);
    if (!workflow || workflow.kind !== kind || !binding) return;
    this.ctx.waitUntil(
      (async () => {
        try {
          const instance = await binding.get(workflow.id);
          await instance.sendEvent({ type, payload: {} });
        } catch (e) {
          // The workflow re-checks the DO before and after waiting, so a lost
          // event costs at most its wait timeout, never correctness.
          console.warn("cloud workflow event failed", type, workflow.id, String(e));
        }
      })()
    );
  }

  /** Start a session lifecycle workflow under a fresh generation. The caller
   * has already moved `state` synchronously, so concurrent calls see it. */
  private async startWorkflow<P>(
    s: SessionRecord,
    kind: WorkflowKind,
    params: (generation: number) => P
  ): Promise<CloudResult<CloudSessionView>> {
    const binding = this.workflowBinding(kind);
    const generation = ++s.generation;
    const id = workflowInstanceId(kind, s.deviceId, generation);
    s.workflow = { kind, id };
    s.failedAction = undefined;
    cleared(s);
    // Written down before anything can make it, and still known here after
    // this record is gone (creates.ts).
    const makes = kind === "provision" && !s.sandboxId && s.connectionId ? sessionCreateKey(s.deviceId, generation) : undefined;
    if (makes) await this.creates.begin({ key: makes, kind: "session", recordId: s.chatId, provider: machineOf(s).provider, connectionId: s.connectionId! });
    if (this.sessions.get(s.chatId) === s) await this.saveSession(s);
    if (this.sessions.get(s.chatId) !== s || s.generation !== generation) {
      // Deleted, or its provider disconnected, meanwhile.
      if (makes) await this.creates.end(makes);
      return this.okSession(s);
    }
    if (!binding) return this.failNow(s, ACTION_OF[kind], 503, "unavailable", "Cloud is not configured on this server.");
    try {
      await binding.create({ id, params: params(generation) });
    } catch (e) {
      // Deterministic ids: "already exists" means an earlier attempt got
      // through, which is exactly the instance we wanted.
      if (!/exist/i.test(String(e))) {
        if (makes) await this.creates.end(makes);
        console.error("cloud workflow create failed", kind, id, String(e));
        return this.failNow(s, ACTION_OF[kind], 503, "workflow_failed", "Couldn't start the Cloud workflow; try again.");
      }
    }
    return this.okSession(s);
  }

  private async failNow(
    s: SessionRecord,
    action: CloudAction,
    status: number,
    error: string,
    message: string
  ): Promise<CloudResult<CloudSessionView>> {
    if (s.state === "deleting") this.noteDeleteFailure(s);
    s.state = "error";
    s.error = message;
    s.failedAction = action;
    this.noteStray(s);
    this.ledger("error", s, { detail: message });
    await this.saveSession(s);
    return fail(status, error, message);
  }

  /** A lifecycle failed: unless it was a delete (which retries by itself),
   * see to it that its machine doesn't run on for nobody. */
  private noteStray(s: SessionRecord): void {
    if (s.sandboxId && !s.pendingDelete && this.stoppable(machineOf(s))) suspect(s);
    else cleared(s);
  }

  /** Not one of Halterio's own account after its key is gone: that one can't
   * be reached, nor does it run. */
  private stoppable(machine: { readonly provider: string; readonly connectionId?: string }): boolean {
    return machine.connectionId !== undefined || this.connections.provider(machine) !== undefined;
  }

  /** The machine a create made after all goes to its record, if that is
   * still without one. It reads `error` there: Retry goes on with it. */
  private async takeMachine(create: OpenCreate, sandboxId: string): Promise<boolean> {
    const { provider, connectionId, recordId, key } = create;
    if (create.kind === "sandbox") return this.sandboxBook.take(create, sandboxId);
    const unfinished = "Making this Cloud machine didn’t finish. Try again.";
    if (create.kind === "computer") {
      const c = this.computers.get(recordId);
      if (!c) return false;
      if (c.sandboxId) return c.sandboxId === sandboxId;
      if (c.state !== "error" && key !== recordCreateKey(c.id, c.generation)) return false;
      this.recordComputer(c, provider, sandboxId, Date.now());
      await this.failComputer(c, c.failedAction ?? "create", 500, "failed", c.error ?? unfinished);
      return true;
    }
    const s = this.sessions.get(recordId);
    if (!s || s.pendingDelete || s.state === "deleting") return false;
    if (s.sandboxId) return s.sandboxId === sandboxId;
    const own = s.state === "error" ? key.startsWith(`${s.deviceId}-g`) : key === sessionCreateKey(s.deviceId, s.generation);
    if (!own) return false;
    s.connectionId = connectionId;
    this.recordSession(s, provider, sandboxId, parseMachine(this.env.CLOUD_MACHINE), Date.now());
    await this.failNow(s, s.failedAction ?? "enable", 500, "failed", s.error ?? unfinished);
    return true;
  }

  private markReady(s: SessionRecord, now: number): void {
    s.state = "ready";
    cleared(s);
    s.error = undefined;
    s.failedAction = undefined;
    s.lastActiveAt = now;
    s.idleCheckAt = sessionCheckAt(s, this.idleMs());
    this.ledger("ready", s);
  }

  /** The session's runner proved it is alive (a token or a heartbeat). */
  private markAlive(s: SessionRecord, now: number): void {
    if (s.awaitingOnline) {
      s.awaitingOnline = false;
      this.sendEvent(s, "wake", "online");
    }
    // Sleeping/error but the engine is talking: the sandbox came back without
    // us (resumed from the provider's side, or a wake that timed out finished
    // late). Believe the engine.
    if (s.state === "sleeping" || (s.state === "error" && !s.pendingDelete)) this.markReady(s, now);
  }

  private accountOf(caller: CloudCaller): CloudResult<never> | undefined {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    if (this.onHold) return accountLeaving();
    if (this.acct.state !== "ready" || !this.acct.deviceId) {
      return fail(409, "cloud_off", "Cloud is off. Turn it on first.");
    }
    return undefined;
  }

  // ── account (Worker routes, WorkOS bearer) ────────────────────────────────

  status(caller: CloudCaller): CloudResult<CloudStatusView> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    return this.okAccount();
  }

  /** Turn Cloud on: mint and register the logical device. Instant — machines
   * are per session. */
  async enable(caller: CloudCaller): Promise<CloudResult<CloudStatusView>> {
    if (!this.bind(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const a = this.acct;
    if (a.state === "ready" || a.state === "deleting") return this.okAccount();
    if (!this.workflowsBound()) return fail(503, "unavailable", "Cloud is not available on this server.");
    if (!this.inUse()) return notConnected();
    if (!a.deviceId) {
      a.deviceId = newCloudDeviceId();
      a.deviceCreatedAt = Date.now();
    }
    a.state = "ready";
    a.error = undefined;
    a.failedAction = undefined;
    await this.saveAccount();
    this.ledger("ready", undefined, { detail: `account ${a.deviceId}` });
    this.register();
    await this.moveConnections(caller, a.deviceId);
    return this.okAccount();
  }

  /**
   * Turning Cloud off revoked its logical device and turning it on minted a
   * new one: every stored connection (GitHub, the API keys) still
   * authorized for an earlier Cloud is authorized for this one instead, so nothing has to be connected again. Best effort: a
   * failure leaves the connection for the user to re-connect.
   */
  private async moveConnections(caller: CloudCaller, deviceId: string): Promise<void> {
    const retired = this.acct.retiredDeviceIds ?? [];
    const vault = this.env.VAULT;
    if (retired.length === 0 || !vault) return;
    const user = { userId: caller.userId, orgId: caller.orgId, kind: "user" as const };
    try {
      const status = await vault.status(user);
      if (!status.ok) throw new Error(`${status.error}: ${status.message}`);
      for (const connection of status.value.connections) {
        if (!connection.authorizedDevices.some((id) => retired.includes(id))) continue;
        const devices = [
          ...new Set(connection.authorizedDevices.map((id) => (retired.includes(id) ? deviceId : id)))
        ];
        const moved = await vault.authorize(user, connection.provider, devices);
        if (!moved.ok) throw new Error(`${connection.provider}: ${moved.error}: ${moved.message}`);
      }
      this.acct.retiredDeviceIds = undefined;
      await this.saveAccount();
    } catch (e) {
      console.warn("cloud enable: moving connections to the new Cloud failed", explain(e));
    }
  }

  /**
   * Turn Cloud off: delete every session's sandbox, revoke the logical device in the vault
   * (which revokes every session device under it, including ones enrolled
   * later), tombstone its registry row. Answers `deleting`; reads `off` once
   * the last session is gone.
   */
  async destroy(caller: CloudCaller): Promise<CloudResult<CloudStatusView>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const a = this.acct;
    if (a.state === "off") return this.okAccount();
    if (a.state === "deleting" && Date.now() - (a.deletingSince ?? 0) < DELETE_STUCK_MS) return this.okAccount();
    if (this.onHold) return accountLeaving();
    a.state = "deleting";
    a.deletingSince = Date.now();
    a.generation++;
    // Each of them from this moment on, whatever it takes to get to it: who
    // deletes their account meanwhile isn't asked about it any more.
    for (const s of this.sessions.values()) {
      if (s.state === "deleting") continue;
      s.pendingDelete = true;
      s.deleteRetryAt = Date.now();
    }
    await this.saveAccount();
    if (a.deviceId && this.env.VAULT) {
      try {
        const res = await this.env.VAULT.revokeDevice({ userId: caller.userId, orgId: caller.orgId, kind: "user" }, a.deviceId);
        if (!res.ok && res.error !== "not_found" && res.error !== "device_unknown") {
          console.warn("cloud delete: vault revoke failed", a.deviceId, res.error, res.message);
        }
      } catch (e) {
        console.warn("cloud delete: vault revoke threw", a.deviceId, String(e));
      }
    }
    // Some now; with many, the alarm goes on with the rest at once.
    const all = [...this.sessions.values()];
    for (const s of all.slice(PASS_SHARE)) {
      if (this.sessions.get(s.chatId) === s && s.state !== "deleting") await this.saveSession(s);
    }
    await mapLimit(all.slice(0, PASS_SHARE), PARALLEL, (s) => this.beginDelete(caller, s));
    await this.maybeFinishAccountDelete();
    return this.okAccount();
  }

  /** The account delete completes once its last session is gone. */
  private async maybeFinishAccountDelete(): Promise<void> {
    if (this.acct.state !== "deleting" || this.sessions.size > 0) return;
    const { generation, orgId, userId, deviceId, retiredDeviceIds = [] } = this.acct;
    this.acct = freshAccount(generation, orgId && userId ? { orgId, userId } : undefined);
    if (deviceId) this.acct.retiredDeviceIds = [...retiredDeviceIds, deviceId].slice(-RETIRED_DEVICES_KEPT);
    // Calls still waiting (and records still to forget) outlive Cloud being
    // turned off: their computer and webhook stay.
    this.acct.nextHookAt = this.nextHookLook(this.hookSql(), Date.now());
    this.register();
    await this.saveAccount();
  }

  // ── sessions ──────────────────────────────────────────────────────────────

  listSessions(caller: CloudCaller): CloudResult<{ sessions: CloudSessionView[] }> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const sessions = [...this.sessions.values()]
      .sort((a, b) => b.createdAt - a.createdAt)
      .map((s) => this.sessionView(s));
    return { ok: true, value: { sessions } };
  }

  /**
   * A chat runs on Cloud: give it its own machine, cloning `repo` (its
   * project's GitHub repository) into `/home/user/{name}`. Idempotent per
   * chat — a retried create returns the same session (and so the same host
   * device id for the chat row).
   */
  async createSession(
    caller: CloudCaller,
    chatId: string,
    spaceId: string,
    repo: RepoInput,
    edgeUrl: string,
    baseBranch?: string,
    parentChatId?: string
  ): Promise<CloudResult<CloudSessionView>> {
    const off = this.accountOf(caller);
    if (off) return off;
    if (caller.deviceId !== undefined && parentChatId === undefined) {
      return fail(403, "forbidden", "A Cloud machine starts only sessions for the chat it hosts.");
    }
    if (!ID_RE.test(chatId)) return fail(400, "bad_request", "Malformed chatId.");
    if (!ID_RE.test(spaceId)) return fail(400, "bad_request", "Malformed spaceId.");
    if (baseBranch !== undefined && !isBranch(baseBranch)) return fail(400, "bad_request", "Malformed branch.");
    const existing = this.sessions.get(chatId);
    if (existing) return this.okSession(existing);
    const name = typeof repo?.fullName === "string" ? repo.fullName.split("/")[1] : undefined;
    const root = (this.env.CLOUD_PROJECTS_ROOT ?? CLOUD_PROJECTS_ROOT).replace(/\/+$/, "");
    const path = name ? `${root}/${name}` : "";
    if (
      !name ||
      !FULL_NAME_RE.test(repo.fullName) ||
      repo.fullName.split("/").some((part) => part === "." || part === "..") ||
      typeof repo.cloneUrl !== "string" ||
      !isRepoUrl(repo.cloneUrl) ||
      typeof repo.defaultBranch !== "string" ||
      !isBranch(repo.defaultBranch) ||
      !isCheckoutPath(path)
    ) {
      return fail(400, "bad_request", "Expected repo {fullName, cloneUrl (https), defaultBranch}.");
    }
    if (!this.workflowsBound()) return fail(503, "unavailable", "Cloud is not available on this server.");
    const connection = await this.sessionConnection();
    if (!connection.ok) return connection;
    if (this.onHold) return accountLeaving();
    if (this.sessions.has(chatId)) return this.okSession(this.sessions.get(chatId)!); // raced
    const room = this.room(caller);
    if (!Array.isArray(room)) return room;
    const now = Date.now();
    const s: SessionRecord = {
      chatId,
      spaceId,
      repo: { fullName: repo.fullName, cloneUrl: repo.cloneUrl, defaultBranch: repo.defaultBranch, path },
      ...(baseBranch !== undefined ? { baseBranch } : {}),
      deviceId: newCloudDeviceId(),
      createdAt: now,
      state: "provisioning",
      // Not 0: a session re-created for a chat id whose last one was just
      // deleted must not share generations with that one's stray workflows.
      generation: now,
      provider: connection.value.provider,
      connectionId: connection.value.id,
      activeRuns: 0,
      clients: 0,
      lastTtlExtendAt: now,
      ...(parentChatId !== undefined ? { parentChatId } : {})
    };
    this.sessions.set(chatId, s);
    this.byDevice.set(s.deviceId, chatId);
    // Before the laptop learns the device: its first send nudges this room
    // while the machine is still booting, and must queue, not 404.
    await takeRoom(() => this.claimDeviceRoom(s.deviceId, caller.userId), room);
    const begun = await this.beginProvision(caller, s, edgeUrl);
    // A provider that said no across those awaits leaves no half-made
    // session behind (unsaved, unworked, yet counted as awake).
    if (!begun.ok && s.state === "provisioning" && !s.workflow) {
      // Only this record: a delete and re-create during the awaits put
      // another one there.
      if (this.sessions.get(chatId) === s) this.sessions.delete(chatId);
      this.byDevice.delete(s.deviceId);
    }
    return begun;
  }

  /** Where a new session's machine is made: with the person's Cloud
   * computers. Its engine runs as a system service. */
  private async sessionConnection(): Promise<ConnectionResult<ConnectionRecord>> {
    const connection = await this.connections.forNew("computers");
    if (connection.ok && connection.value.capabilities.supervisor !== "systemd") {
      return {
        ok: false,
        status: 409,
        error: "not_supported",
        message: `${providerName(connection.value.provider)} can’t run Cloud chats. Pick another cloud provider for Cloud computers.`
      };
    }
    return connection;
  }

  /** A delete failed: it stays pending, and retries on its own with backoff. */
  private noteDeleteFailure(s: SessionRecord): void {
    s.pendingDelete = true;
    const attempts = (s.deleteAttempts ?? 0) + 1;
    s.deleteAttempts = attempts;
    s.deleteRetryAt = Date.now() + DELETE_RETRY_MS[Math.min(attempts, DELETE_RETRY_MS.length) - 1]!;
  }

  /** The account as caller, for deletes nobody is waiting on. */
  private systemCaller(): CloudCaller | undefined {
    const { orgId, userId } = this.acct;
    return orgId && userId ? { orgId, userId } : undefined;
  }

  /** Failed deletes whose retry is due, and deletes stuck mid-way (a lost
   * workflow): run them again. */
  private async retryDeletes(pass: Pass): Promise<void> {
    const caller = this.systemCaller();
    if (!caller) return;
    const { now } = pass;
    await pass.each([...this.sessions.values()], deleteDueAt, async (s) => {
      const { generation } = s;
      const reachable = await this.connections.reachable(machineOf(s));
      if (this.sessions.get(s.chatId) !== s || s.generation !== generation) return;
      if (!reachable) {
        s.deleteRetryAt = this.connections.nextTry(machineOf(s), now);
        await this.saveSession(s);
      } else {
        this.ledger("delete", s, { detail: s.state === "deleting" ? "resuming a stuck delete" : `retry ${s.deleteAttempts ?? 1}` });
        await this.beginDelete(caller, s);
      }
    });
  }

  /**
   * Machines whose chat is gone — deleted on any device, from any client,
   * even if the delete call that should have followed never arrived — are
   * deleted here. A session younger than the grace period may still be
   * waiting for its row. Registry trouble skips a pass, never deletes.
   */
  private async sweepOrphans(now: number): Promise<void> {
    const caller = this.systemCaller();
    const { orgId, userId } = this.acct;
    if (!caller || !orgId || !userId) return;
    const room = this.env.REGISTRY_ROOMS.get(this.env.REGISTRY_ROOMS.idFromName(`reg1/${orgId}/${userId}`));
    const checked = (s: SessionRecord) => this.chatChecked.get(s.chatId) ?? 0;
    const waiting = [...this.sessions.values()]
      .filter((s) => s.state !== "deleting" && !s.pendingDelete && now - s.createdAt >= ORPHAN_GRACE_MS && now - checked(s) >= ORPHAN_SWEEP_MS - ORPHAN_NEXT_MS)
      .sort((a, b) => checked(a) - checked(b));
    if (waiting.length > ORPHAN_SHARE) this.acct.nextOrphanSweepAt = now + ORPHAN_NEXT_MS;
    let trouble = false;
    await mapLimit(waiting.slice(0, ORPHAN_SHARE), PARALLEL, async (s) => {
      if (trouble) return;
      let host: unknown;
      let trashed = false;
      try {
        const reply = await room.fetch(
          new Request(`https://registry/chat-host?chat=${encodeURIComponent(s.chatId)}`, {
            headers: { [AUTH_USER_HEADER]: userId }
          })
        );
        if (!reply.ok) throw new Error(`HTTP ${reply.status}`);
        const answer = (await reply.json()) as { deviceId?: unknown; trashed?: unknown };
        host = answer.deviceId;
        trashed = answer.trashed === true;
      } catch (e) {
        if (!trouble) console.warn("cloud: orphan sweep skipped; registry unavailable", String(e));
        trouble = true;
        return;
      }
      this.chatChecked.set(s.chatId, now);
      // A chat in Recently deleted keeps its (sleeping) machine until the
      // app removes it for good; then its chat is gone for real.
      if ((host === null || host === undefined) && !trashed && this.sessions.get(s.chatId) === s && !this.onHold) {
        this.ledger("delete", s, { detail: "its chat is gone" });
        await this.beginDelete(caller, s);
      }
    });
  }

  /**
   * A Cloud machine starts a delegate for the chat it hosts: a session of its
   * own on a machine of its own, on the parent's project and repository (a
   * machine never names another repository), from `branch` or the parent's
   * base. One level only — a delegate never starts delegates. The child's
   * chat row is written here, as the user: a machine may only write rows it
   * hosts, and the edge alone knows which machine it just made.
   */
  async createChildSession(
    caller: CloudCaller,
    chatId: string,
    parentChatId: string,
    edgeUrl: string,
    branch?: string,
    config?: Record<string, unknown>
  ): Promise<CloudResult<CloudSessionView>> {
    const off = this.accountOf(caller);
    if (off) return off;
    const parentOfCaller = caller.deviceId === undefined ? undefined : this.byDevice.get(caller.deviceId);
    if (parentOfCaller === undefined || parentOfCaller !== parentChatId) {
      return fail(403, "forbidden", "A Cloud machine starts sessions only for the chat it hosts.");
    }
    const parent = this.sessions.get(parentChatId);
    if (!parent) return fail(404, "unknown_session", "No Cloud session for the parent chat.");
    if (parent.parentChatId !== undefined) {
      return fail(403, "too_deep", "A delegated chat can't start chats of its own.");
    }
    const existing = this.sessions.get(chatId);
    if (existing && existing.parentChatId !== parentChatId) {
      return fail(409, "conflict", "That chat already has a Cloud session.");
    }
    // A new delegate takes a fresh chat id. Its row is written as the user,
    // so an existing (or deleted) chat's id would re-home that chat under
    // this machine and hand a stolen runner key its transcript.
    if (!existing) {
      const taken = await this.chatIdTaken(chatId);
      if (taken === undefined) return fail(503, "unavailable", "Couldn't check the chat id; try again.");
      if (taken) return fail(409, "conflict", "That chat id is already in use.");
    }
    const started = existing
      ? this.okSession(existing)
      : await this.createSession(
          caller,
          chatId,
          parent.spaceId,
          { fullName: parent.repo.fullName, cloneUrl: parent.repo.cloneUrl, defaultBranch: parent.repo.defaultBranch },
          edgeUrl,
          branch ?? parent.baseBranch,
          parentChatId
        );
    if (!started.ok) return started;
    const s = this.sessions.get(chatId);
    if (s) await this.writeChildChatRow(s, config, branch ?? parent.baseBranch);
    return started;
  }

  /** Whether `chatId` names a chat row in the user's registry, live or
   * deleted; `undefined` when the registry couldn't be read. */
  private async chatIdTaken(chatId: string): Promise<boolean | undefined> {
    const { orgId, userId } = this.acct;
    if (!orgId || !userId) return undefined;
    const room = this.env.REGISTRY_ROOMS.get(this.env.REGISTRY_ROOMS.idFromName(`reg1/${orgId}/${userId}`));
    try {
      const res = await room.fetch(
        new Request(`https://registry/chat-host?chat=${encodeURIComponent(chatId)}`, { headers: { [AUTH_USER_HEADER]: userId } })
      );
      if (!res.ok) return undefined;
      return ((await res.json()) as { known?: unknown }).known === true;
    } catch {
      return undefined;
    }
  }

  /** The delegate's chat row: hosted by its new machine, under its parent,
   * in the parent's project — only the fields known now (no nulls), so the
   * host's own later writes win field by field. Idempotent: an existing row
   * on this machine is left alone. */
  private async writeChildChatRow(s: SessionRecord, config: Record<string, unknown> | undefined, branch: string | undefined): Promise<void> {
    const { orgId, userId } = this.acct;
    if (!orgId || !userId || !s.parentChatId) return;
    const room = this.env.REGISTRY_ROOMS.get(this.env.REGISTRY_ROOMS.idFromName(`reg1/${orgId}/${userId}`));
    const headers = { [AUTH_USER_HEADER]: userId };
    const host = await room.fetch(new Request(`https://registry/chat-host?chat=${encodeURIComponent(s.chatId)}`, { headers }));
    if (!host.ok) {
      console.warn("cloud: reading a delegate's chat row failed", s.chatId, host.status);
      return;
    }
    const row = (await host.json()) as { deviceId?: unknown; known?: unknown };
    if (row.deviceId === s.deviceId) return;
    // Only ever the first write of a fresh id: never over another device's
    // chat, or a deleted one.
    if (row.known === true) {
      console.warn("cloud: not writing a delegate's row over an existing chat", s.chatId);
      return;
    }
    const set: Record<string, unknown> = {
      id: s.chatId,
      deviceId: s.deviceId,
      archived: false,
      cwd: s.repo.path,
      createdAt: Date.now(),
      spaceId: s.spaceId,
      parentChatId: s.parentChatId,
      roomGen: 2,
      ...(config ? { config } : {}),
      ...(branch ? { branch } : {})
    };
    const push = await room.fetch(
      new Request(`https://registry/push?device=${REGISTRY_WRITER}`, {
        method: "POST",
        headers: { ...headers, "content-type": "application/json" },
        body: JSON.stringify({
          batch: `cloud-child-${s.chatId}-${crypto.randomUUID()}`,
          ops: [{ kind: "chats", id: s.chatId, op: "upsert", set, hlc: encodeHlc(Date.now(), 0, REGISTRY_WRITER) }]
        })
      })
    );
    if (!push.ok) console.warn("cloud: writing a delegate's chat row failed", s.chatId, push.status);
  }

  /**
   * Tombstone every Cloud session device in the user's registry that no
   * session of this account owns any more — a deleted machine's engine wrote
   * its row and is gone for good (its chat keeps its row). Nothing lists,
   * polls or dials it again: the dial gate reads a deleted device as dark.
   * Runs after each delete; a failure retries on the alarm.
   */
  private async sweepStaleDevices(): Promise<void> {
    const { orgId, userId } = this.acct;
    if (!orgId || !userId) return;
    const room = this.env.REGISTRY_ROOMS.get(this.env.REGISTRY_ROOMS.idFromName(`reg1/${orgId}/${userId}`));
    const headers = { [AUTH_USER_HEADER]: userId };
    try {
      const res = await room.fetch(new Request("https://registry/rows?cursor=0", { headers }));
      if (!res.ok) throw new Error(`reading the registry: HTTP ${res.status}`);
      const { rows } = (await res.json()) as { rows: { kind: string; id: string; deleted: boolean; fields: Record<string, unknown> }[] };
      const stale = rows
        .filter((r) => r.kind === "devices" && !r.deleted && !this.byDevice.has(r.id))
        .filter((r) => Array.isArray(r.fields.capabilities) && r.fields.capabilities.includes(CLOUD_SESSION_CAPABILITY))
        .map((r) => r.id)
        .slice(0, 500); // one push batch; the next delete sweeps the rest
      if (stale.length > 0) {
        const hlc = encodeHlc(Date.now(), 0, REGISTRY_WRITER);
        const push = await room.fetch(
          new Request(`https://registry/push?device=${REGISTRY_WRITER}`, {
            method: "POST",
            headers: { ...headers, "content-type": "application/json" },
            body: JSON.stringify({
              batch: `cloud-sweep-${crypto.randomUUID()}`,
              ops: stale.map((id) => ({ kind: "devices", id, op: "delete", hlc }))
            })
          })
        );
        if (!push.ok) throw new Error(`removing ${stale.length} device rows: HTTP ${push.status}`);
      }
      this.acct.sweepDevicesAt = undefined;
    } catch (e) {
      console.warn("cloud: sweeping deleted sessions' devices failed; retrying", String(e));
      this.acct.sweepDevicesAt = Date.now() + SWEEP_RETRY_MS;
    }
  }

  /** Claim the session device's room for its user (see DeviceRoom `/claim`). */
  private async claimDeviceRoom(deviceId: string, userId: string): Promise<void> {
    const ns = this.env.DEVICE_ROOMS;
    try {
      const res = await ns.get(ns.idFromName(`d2/${deviceId}`)).fetch(
        new Request("https://device/claim", { method: "POST", headers: { [AUTH_USER_HEADER]: userId } })
      );
      if (!res.ok) console.warn("cloud: device room claim failed", deviceId, res.status);
    } catch (e) {
      console.warn("cloud: device room claim threw", deviceId, String(e));
    }
  }

  private async beginProvision(caller: CloudCaller, s: SessionRecord, edgeUrl: string): Promise<CloudResult<CloudSessionView>> {
    // Every way a machine boots (create, retry, a wake that re-provisions)
    // asks its connection first. One without a machine yet is made wherever
    // new ones are made now.
    let made: ConnectionRecord | undefined;
    // The last try may have made one without saying so.
    if (!s.sandboxId && s.state === "error") await this.creates.settle({ recordId: s.chatId });
    if (s.sandboxId) {
      const refusal = await this.connections.forStart(machineOf(s));
      if (refusal) return refusal;
    } else {
      const connection = await this.sessionConnection();
      if (!connection.ok) return connection;
      made = connection.value;
    }
    const project = s.repo;
    const accountDeviceId = this.acct.deviceId;
    if (!project || !accountDeviceId) {
      return this.failNow(s, "enable", 409, "unknown_project", "This session has no repository to clone.");
    }
    const code = randomCode();
    const hash = await sha256B64url(code);
    const cur = this.sessions.get(s.chatId);
    if (cur !== s || (s.state !== "provisioning" && s.state !== "error")) return this.okSession(cur ?? s);
    // A record without a machine, which nobody is asked about, gets none now.
    if (made && s.state === "error" && this.onHold) return accountLeaving();
    // A new session made its room as it was put in the map.
    const room = s.state === "error" ? this.room(caller, s) : [];
    if (!Array.isArray(room)) return room;
    s.state = "provisioning";
    if (made && !s.sandboxId) {
      s.provider = made.provider;
      s.connectionId = made.id;
    }
    s.awakeSince = Date.now();
    s.enrollHash = hash;
    s.enrollUntil = Date.now() + ENROLL_CODE_TTL_MS;
    s.runnerKey = undefined;
    s.lastTokenTs = undefined;
    s.awaitingOnline = false;
    s.error = undefined;
    s.lastTtlExtendAt = Date.now();
    this.register();
    const { deviceId, sandboxId } = s;
    const { provider } = machineOf(s);
    const connection = this.connections.refOf(s);
    const starting = () => this.startWorkflow<ProvisionParams>(s, "provision", (generation) => ({
      orgId: caller.orgId,
      userId: caller.userId,
      chatId: s.chatId,
      deviceId,
      accountDeviceId,
      generation,
      provider,
      ...(connection ? { connection } : {}),
      enrollCode: code,
      edgeUrl,
      project: { cloneUrl: project.cloneUrl, path: project.path, defaultBranch: s.baseBranch ?? project.defaultBranch },
      ...(sandboxId ? { sandboxId } : {})
    }));
    return this.warned(await takeRoom(starting, room));
  }

  private lifecycleParams(s: SessionRecord): Omit<LifecycleParams, "generation"> | undefined {
    const { orgId, userId } = this.acct;
    const { chatId, deviceId, sandboxId } = s;
    const connection = this.connections.refOf(s);
    return orgId && userId && sandboxId
      ? { orgId, userId, chatId, deviceId, provider: machineOf(s).provider, ...(connection ? { connection } : {}), sandboxId }
      : undefined;
  }

  private async beginWake(s: SessionRecord): Promise<CloudResult<CloudSessionView>> {
    if (!s.sandboxId) {
      return this.failNow(s, "wake", 409, "no_sandbox", "This session has no machine to wake. Delete its machine and send again.");
    }
    const before = s.state;
    const refusal = await this.connections.forStart(machineOf(s));
    if (refusal) return refusal;
    // That awaited: another wake or a delete may have come first.
    if (this.sessions.get(s.chatId) !== s || s.state !== before) return this.okSession(s);
    const params = this.lifecycleParams(s);
    if (!params) return this.okSession(s);
    const room = this.room({}, s);
    if (!Array.isArray(room)) return room;
    s.state = "starting";
    s.awakeSince = Date.now();
    s.awaitingOnline = true;
    s.pendingWake = false;
    waitsNoMore(s);
    s.error = undefined;
    s.lastTtlExtendAt = Date.now(); // resume sets the TTL afresh
    this.ledger("wake", s);
    return this.warned(await takeRoom(() => this.startWorkflow<LifecycleParams>(s, "wake", (generation) => ({ ...params, generation })), room));
  }

  /** Wake it for a message. At the person's maximum the message waits with
   * it: the wake is tried again when a machine stops or falls idle, whether or not
   * the app that sent it still asks. */
  private async wakeForMessage(s: SessionRecord): Promise<CloudResult<CloudSessionView>> {
    const woken = await this.beginWake(s);
    if (this.sessions.get(s.chatId) !== s || s.state !== "sleeping") return woken;
    if (!woken.ok && woken.details?.code === "agent_maximum") {
      const now = Date.now();
      s.waitingSince ??= now;
      s.roomCheckAt = now + ROOM_CHECK_MS;
      await this.saveSession(s);
    } else if (s.waitingSince !== undefined) {
      // Something else is in the way (its provider): asking again won't help.
      waitsNoMore(s);
      await this.saveSession(s);
    }
    return woken;
  }

  /** When a session with a message waiting for room is looked at: at once if
   * there is room. */
  private waitingWakeAt(s: SessionRecord): number | undefined {
    if (!isWaiting(s)) return undefined;
    return Array.isArray(this.room({}, s)) ? s.waitingSince : (s.roomCheckAt ?? s.waitingSince);
  }

  private wakeWaiting(pass: Pass): Promise<void> {
    return pass.each([...this.sessions.values()], (s) => this.waitingWakeAt(s), async (s) => {
      if (isWaiting(s)) await this.wakeForMessage(s);
    });
  }

  private async beginSleep(s: SessionRecord, reason: string): Promise<CloudResult<CloudSessionView>> {
    const params = this.lifecycleParams(s);
    if (!params) return this.okSession(s);
    if (!this.providerOf(s)) return this.connections.unreachable(machineOf(s));
    s.state = "stopping";
    s.pendingWake = false;
    waitsNoMore(s);
    s.idleCheckAt = undefined;
    this.ledger("sleep", s, { detail: reason });
    return this.startWorkflow<LifecycleParams>(s, "sleep", (generation) => ({ ...params, generation }));
  }

  private session(caller: CloudCaller, chatId: string): SessionRecord | CloudResult<never> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const s = this.sessions.get(chatId);
    if (!s) return fail(404, "unknown_session", "No Cloud session for that chat.");
    // A machine manages only the sessions it started (its delegates).
    if (caller.deviceId !== undefined) {
      const parent = this.byDevice.get(caller.deviceId);
      if (parent === undefined || s.parentChatId !== parent) {
        return fail(403, "forbidden", "A Cloud machine manages only the sessions it started.");
      }
    }
    return s;
  }

  async wakeSession(caller: CloudCaller, chatId: string): Promise<CloudResult<CloudSessionView>> {
    const s = this.session(caller, chatId);
    if ("ok" in s) return s;
    if (s.pendingDelete || s.state === "deleting") return this.okSession(s);
    if (s.state === "sleeping" || (s.state === "error" && s.runnerKey)) return this.beginWake(s);
    if (s.state === "error" && !s.runnerKey && this.acct.state === "ready") {
      // Provisioning never finished: retry it on the sandbox it already made.
      return this.beginProvision(caller, s, this.env.CLOUD_EDGE_URL ?? "");
    }
    if (s.state === "stopping" && !s.pendingWake) {
      s.pendingWake = true;
      await this.saveSession(s);
    }
    return this.okSession(s);
  }

  /** Retry a failed provision with the edge origin of the request. */
  async retrySession(caller: CloudCaller, chatId: string, edgeUrl: string): Promise<CloudResult<CloudSessionView>> {
    const s = this.session(caller, chatId);
    if ("ok" in s) return s;
    if (s.state === "error" && !s.runnerKey && !s.pendingDelete) return this.beginProvision(caller, s, edgeUrl);
    return this.wakeSession(caller, chatId);
  }

  async sleepSession(caller: CloudCaller, chatId: string): Promise<CloudResult<CloudSessionView>> {
    const s = this.session(caller, chatId);
    if ("ok" in s) return s;
    if (s.pendingDelete) return this.okSession(s);
    if (s.state === "ready" || (s.state === "error" && s.runnerKey)) return this.beginSleep(s, "user");
    if (s.pendingWake || isWaiting(s)) {
      s.pendingWake = false;
      waitsNoMore(s);
      await this.saveSession(s);
    }
    return this.okSession(s);
  }

  async deleteSession(caller: CloudCaller, chatId: string): Promise<CloudResult<CloudSessionView>> {
    const s = this.session(caller, chatId);
    if ("ok" in s) return s;
    return this.beginDelete(caller, s);
  }

  /**
   * Explicit delete of one session's machine — the ONLY path that deletes a
   * sandbox. Synchronously: cut its runner off (key cleared, so its next
   * token refresh fails and the engine goes dark within one token lifetime),
   * stop whatever lifecycle workflow runs, revoke its vault device. Then the
   * DeleteWorkflow deletes the machine. A refusal leaves `pendingDelete`
   * plus an error, and a retried delete resumes.
   */
  private async beginDelete(caller: CloudCaller, s: SessionRecord): Promise<CloudResult<CloudSessionView>> {
    if (s.state === "deleting" && Date.now() - (s.deletingSince ?? 0) < DELETE_STUCK_MS) return this.okSession(s);
    if (!this.mayGo(s.deviceId)) return accountLeaving();
    const { workflow } = s;
    const params = this.lifecycleParams(s);
    s.state = "deleting";
    s.deletingSince = Date.now();
    s.deleteRetryAt = undefined;
    s.generation++; // in-flight workflows' reports are void from here on
    s.runnerKey = undefined;
    s.enrollHash = undefined;
    s.awaitingOnline = false;
    s.pendingWake = false;
    waitsNoMore(s);
    s.pendingDelete = false;
    s.idleCheckAt = undefined;
    s.error = undefined;
    s.failedAction = undefined;
    cleared(s);
    await this.saveSession(s);

    // A provision still creating its sandbox is left to finish: told it was
    // superseded, it deletes the sandbox it made. Terminated mid-create, the
    // provider may already have made one nobody would ever record.
    const creating = workflow?.kind === "provision" && !params;
    if (workflow && !creating) {
      try {
        const instance = await this.workflowBinding(workflow.kind)?.get(workflow.id);
        const { status } = (await instance?.status()) ?? { status: "complete" };
        if (!["complete", "errored", "terminated"].includes(status)) await instance?.terminate();
      } catch (e) {
        // Its reports are void anyway (generation bumped above).
        console.warn("cloud delete: terminate failed", workflow.id, String(e));
      }
    }
    if (this.env.VAULT) {
      try {
        const res = await this.env.VAULT.revokeDevice({ userId: caller.userId, orgId: caller.orgId, kind: "user" }, s.deviceId);
        if (!res.ok && res.error !== "not_found" && res.error !== "device_unknown") {
          console.warn("cloud delete: vault revoke failed", s.deviceId, res.error, res.message);
        }
      } catch (e) {
        console.warn("cloud delete: vault revoke threw", s.deviceId, String(e));
      }
    }
    // No machine; or one on Halterio's own account, which outlived its key.
    if (!params || (s.connectionId === undefined && !this.providerOf(s))) {
      await this.finishSessionDelete(s);
      return { ok: true, value: { ...this.sessionView(s), state: "off" } };
    }
    // One in an account that isn't connected now: its delete waits for that.
    if (!this.providerOf(s)) {
      const why = this.connections.unreachable(machineOf(s));
      return this.failNow(s, "delete", why.status, why.error, why.message);
    }
    return this.startWorkflow<LifecycleParams>(s, "delete", (generation) => ({ ...params, generation }));
  }

  /** Its provider was disconnected and the machine stays in the person's
   * account: the session here ends, its access with it. */
  private async forgetSession(s: SessionRecord): Promise<void> {
    if (this.sessions.get(s.chatId) !== s) return;
    s.state = "deleting";
    s.deletingSince = Date.now();
    s.generation++;
    s.runnerKey = undefined;
    s.enrollHash = undefined;
    this.ledger("delete", s, { detail: "forgotten: its cloud provider was disconnected" });
    await this.saveSession(s);
    if (this.env.VAULT) {
      try {
        await this.env.VAULT.revokeDevice({ ...this.owner(), kind: "user" }, s.deviceId);
      } catch (e) {
        console.warn("cloud: vault revoke of a forgotten session threw", s.deviceId, String(e));
      }
    }
    await this.finishSessionDelete(s);
  }

  /** The session is gone. */
  private async finishSessionDelete(s: SessionRecord): Promise<void> {
    await this.dropSession(s);
    // Reads every row of the person's registry: with more deletes under way,
    // once for some of them together.
    const more = [...this.sessions.values()].some((x) => x.state === "deleting");
    if (more) this.acct.sweepDevicesAt ??= Date.now() + SWEEP_TOGETHER_MS;
    else await this.sweepStaleDevices();
    this.register();
    await this.saveAccount();
    await this.maybeFinishAccountDelete();
  }

  /**
   * `/device/{deviceId}/nudge` from the user (a send to a sleeping session):
   * wake that session's machine. Viewing never wakes — only sends do. Also
   * catches a sandbox the provider auto-stopped behind our back (trial TTL):
   * ready-but-silent gets one cheap state probe per minute. Answers whether
   * it wakes, or why its wake was refused; one refused at the person's maximum
   * wakes once there is room (`wakeForMessage`).
   */
  async autoWake(caller: CloudCaller, deviceId: string): Promise<CloudResult<boolean>> {
    const chatId = this.byDevice.get(deviceId);
    const s = chatId ? this.sessions.get(chatId) : undefined;
    const wakes = (value: boolean): CloudResult<boolean> => ({ ok: true, value });
    const wake = async (of: SessionRecord): Promise<CloudResult<boolean>> => {
      const woken = await this.wakeForMessage(of);
      return woken.ok ? wakes(true) : woken;
    };
    if (!s || !this.matches(caller) || s.pendingDelete || s.state === "deleting") return wakes(false);
    if (s.state === "sleeping") return wake(s);
    if (s.state === "stopping") {
      if (!s.pendingWake) {
        s.pendingWake = true;
        await this.saveSession(s);
      }
      return wakes(true);
    }
    const now = Date.now();
    const silentSince = s.lastHeartbeatAt ?? s.lastActiveAt ?? now;
    if (s.state !== "ready" || !s.sandboxId || now - silentSince < HEARTBEAT_STALE_MS) return wakes(false);
    if (now - (s.lastProbeAt ?? 0) < 60_000) return wakes(false);
    s.lastProbeAt = now;
    await this.saveSession(s);
    const provider = this.providerOf(s);
    if (!provider) return wakes(false);
    try {
      const sandbox = await provider.get(s.sandboxId);
      if (sandbox.state !== "stopped" || s.state !== "ready") return wakes(false);
      s.state = "sleeping";
      s.awakeSince = undefined;
      this.ledger("stop", s, { detail: "stopped by the provider (auto-stop)" });
      return await wake(s);
    } catch (e) {
      console.warn("cloud auto-wake probe failed", explain(e));
      return wakes(false);
    }
  }

  // ── runner identity (pre-bearer /runner/enroll, /runner/token) ───────────

  private sessionByDevice(deviceId: string): SessionRecord | undefined {
    const chatId = this.byDevice.get(deviceId);
    return chatId ? this.sessions.get(chatId) : undefined;
  }

  async enroll(req: EnrollRequest): Promise<CloudResult<{ ok: true }>> {
    const computer = this.computerByVaultDevice(req.deviceId);
    if (computer) return this.enrollComputerVault(computer, req);
    const s = this.sessionByDevice(req.deviceId);
    const live = s && s.state !== "off" && s.state !== "deleting" && !s.pendingDelete;
    if (!s || !live || !this.matches(req) || !this.acct.deviceId) {
      return fail(404, "unknown_device", "Unknown Cloud device.");
    }
    if (!parseEd25519PublicKey(req.publicKey)) {
      return fail(400, "bad_request", "publicKey must be a raw 32-byte Ed25519 key, base64url.");
    }
    const okReply = { ok: true as const, value: { ok: true as const } };
    // Same key again = the engine retrying after a lost reply.
    if (!s.enrollHash) {
      return s.runnerKey === req.publicKey ? okReply : fail(409, "code_used", "Enrollment code already used.");
    }
    const hash = await sha256B64url(req.code);
    if (!s.enrollHash || !constantTimeEqual(hash, s.enrollHash)) {
      return s.runnerKey === req.publicKey ? okReply : fail(403, "bad_code", "Invalid enrollment code.");
    }
    if (codeEnded(s.enrollUntil)) return fail(403, "code_expired", "The enrollment code has expired. Start the machine again.");
    // Vault first: on failure the code stays valid so the engine can retry.
    // The session device enrolls under the account's logical device, so the
    // providers the user connected "for Cloud" cover it.
    if (this.env.VAULT) {
      try {
        const res = await this.env.VAULT.enrollDevice(
          { userId: req.userId, orgId: req.orgId, kind: "user" },
          { deviceId: req.deviceId, kind: "cloud", publicKey: req.publicKey, parentId: this.acct.deviceId }
        );
        if (!res.ok) {
          return fail(res.status >= 500 ? 503 : 502, `vault_${res.error}`, `Vault enrollment failed: ${res.message}`);
        }
      } catch (e) {
        console.warn("cloud enroll: vault unreachable", String(e));
        return fail(503, "vault_unavailable", "The credential vault is unavailable; retry.");
      }
    }
    const cur = this.sessionByDevice(req.deviceId);
    if (cur !== s || s.enrollHash !== hash) {
      return s.runnerKey === req.publicKey ? okReply : fail(409, "code_used", "Enrollment code already used.");
    }
    const now = Date.now();
    s.runnerKey = req.publicKey;
    s.enrollHash = undefined;
    s.enrolledAt = now;
    s.lastTokenTs = undefined;
    // The provision workflow gave up waiting but the engine made it after
    // all: it is up, so it is ready.
    if (s.state === "error") this.markReady(s, now);
    else this.sendEvent(s, "provision", "enrolled");
    await this.saveSession(s);
    await this.saveAccount();
    return okReply;
  }

  async token(req: TokenRequest): Promise<CloudResult<RunnerToken>> {
    const computer = this.computerByVaultDevice(req.deviceId);
    if (computer) return this.computerVaultToken(computer, req);
    // A session runner's token has one scope, its own.
    if (req.scope !== undefined) return fail(400, "bad_request", "Only a Cloud computer asks for that scope.");
    const s = this.sessionByDevice(req.deviceId);
    const key = s?.runnerKey;
    if (!s || !key || !this.matches(req) || s.state === "deleting" || !this.acct.deviceId) {
      return fail(403, "revoked", "This Cloud device is not enrolled.");
    }
    const now = Date.now();
    const pre = tokenTimestampCheck(req.ts, s.lastTokenTs, now);
    if (pre !== "ok") return fail(401, pre, pre === "stale" ? "Timestamp outside ±120 s." : "Timestamp replayed.");
    if (!(await verifyEd25519(key, runnerTokenMessage(req.orgId, req.userId, req.deviceId, req.ts), req.sig))) {
      return fail(401, "bad_signature", "Bad signature.");
    }
    if (this.sessionByDevice(req.deviceId) !== s || s.runnerKey !== key) {
      return fail(403, "revoked", "This Cloud device is not enrolled.");
    }
    // Re-check after the await: a concurrent request with the same ts may
    // have been accepted while we verified.
    if (tokenTimestampCheck(req.ts, s.lastTokenTs, now) !== "ok") return fail(401, "replay", "Timestamp replayed.");
    s.lastTokenTs = req.ts;
    this.markAlive(s, now);
    await this.saveSession(s);
    await this.saveAccount();
    const token = await mintRunnerToken(
      this.env,
      { userId: req.userId, orgId: req.orgId, deviceId: req.deviceId, accountDeviceId: this.acct.deviceId },
      now
    );
    return token ? { ok: true, value: token } : fail(503, "unavailable", "Runner tokens are not configured.");
  }

  /** The repository a Cloud machine's chat works in: a runner's GitHub
   * grants are bound to it (a stolen runner key gets nothing else). */
  async repoOfDevice(caller: CloudCaller, deviceId: string): Promise<string | undefined> {
    if (!this.matches(caller)) return undefined;
    return this.sessionByDevice(deviceId)?.repo.fullName;
  }

  /** Whether `deviceId` is the vault identity of one of this account's
   * Cloud computers (HC11): its GitHub grants may name any repository the
   * person's GitHub App installation reaches. */
  async isComputerVaultDevice(caller: CloudCaller, deviceId: string): Promise<boolean> {
    if (!this.matches(caller)) return false;
    return this.computerByVaultDevice(deviceId) !== undefined;
  }

  /** The person's app lets a Cloud computer (its `cc-…` id, or its engine's
   * device id) reach `repo` on GitHub, before it asks the computer to work
   * there (C-02). Only a person's token gets here (`computerRoute`), never one
   * the computer holds. */
  async allowComputerRepo(caller: CloudCaller, id: string, repo: string): Promise<CloudResult<{ repo: string }>> {
    const c = this.matches(caller) ? (this.computers.get(id) ?? [...this.computers.values()].find((c) => c.deviceId === id)) : undefined;
    if (!c) return fail(404, "not_found", "No such Cloud computer.");
    const known = c.githubRepos ?? {};
    const allowed = allowRepo(known, repo.toLowerCase(), Date.now());
    if (allowed !== known) {
      c.githubRepos = allowed;
      await this.saveComputer(c);
    }
    return { ok: true, value: { repo } };
  }

  /** Whether the Cloud computer with vault identity `deviceId` may get a
   * GitHub token for `repo` now (C-02): one the person's app allowed, or it
   * had before (`known`). Any other is refused (`not_allowed`), so a program
   * that took the computer over reaches only what the person works on there.
   * Until `OPEN_COMPUTER_REPOS_UNTIL` apps from before that rule are around:
   * the computer may then still name new ones (`new`), so many a day. */
  async admitComputerRepo(caller: CloudCaller, deviceId: string, repo: string): Promise<"known" | "new" | "too_many" | "not_allowed"> {
    const c = this.matches(caller) ? this.computerByVaultDevice(deviceId) : undefined;
    if (!c) return "not_allowed";
    const known = c.githubRepos ?? {};
    if (!Object.hasOwn(known, repo.toLowerCase()) && !beforeDay(this.env.OPEN_COMPUTER_REPOS_UNTIL, Date.now())) {
      console.warn("cloud computer: GitHub refused, a repository no app allowed", c.id);
      return "not_allowed";
    }
    const admitted = admitRepo(known, repo.toLowerCase(), Date.now());
    if (!admitted) {
      console.warn("cloud computer: GitHub refused, too many new repositories today", c.id);
      return "too_many";
    }
    if (admitted === known) return "known";
    c.githubRepos = admitted;
    await this.saveComputer(c);
    return "new";
  }

  /** The vault gave nothing for a `new` repository (the App doesn't reach it):
   * it doesn't count. */
  async dropComputerRepo(caller: CloudCaller, deviceId: string, repo: string): Promise<void> {
    const c = this.matches(caller) ? this.computerByVaultDevice(deviceId) : undefined;
    if (!c?.githubRepos) return;
    const { [repo.toLowerCase()]: _dropped, ...rest } = c.githubRepos;
    c.githubRepos = rest;
    await this.saveComputer(c);
  }

  /** `POST /runner/heartbeat` (runner bearer, already verified). */
  async heartbeat(runner: CloudCaller & { deviceId: string }, beat: Heartbeat): Promise<CloudResult<{ ok: true }>> {
    const s = this.sessionByDevice(runner.deviceId);
    if (!s || !s.runnerKey || !this.matches(runner)) {
      return fail(403, "revoked", "This Cloud device is not enrolled.");
    }
    const now = Date.now();
    const changed = s.activeRuns !== beat.activeRuns || s.clients !== beat.clients;
    const busy = beat.activeRuns > 0 || beat.clients > 0;
    s.activeRuns = beat.activeRuns;
    s.clients = beat.clients;
    s.lastHeartbeatAt = now;
    if (busy || changed) s.lastActiveAt = now;
    this.markAlive(s, now);
    const idleMs = this.idleMs();
    if (s.state === "ready") s.idleCheckAt = sessionCheckAt(s, idleMs);
    const provider = this.providerOf(s);
    const ttlSeconds = provider ? effectiveTtl(provider.capabilities, parseTtlSeconds(this.env.CLOUD_TTL_SECONDS)) : null;
    if (provider && s.sandboxId && shouldExtendTtl({ ttlSeconds, busy, idleMs, lastExtendedAt: s.lastTtlExtendAt, now })) {
      // A provider account that forces auto-stop (Boat trial) would stop a
      // busy session mid-run, or one the person lets run idle: keep pushing it out. Fire-and-forget; the next
      // beat retries.
      s.lastTtlExtendAt = now;
      this.ledger("ttl_extend", s, { detail: String(ttlSeconds) });
      const sandboxId = s.sandboxId;
      this.ctx.waitUntil(
        provider.extendTtl(sandboxId, ttlSeconds).catch((e: unknown) => console.warn("cloud ttl extend failed", explain(e)))
      );
    }
    await this.saveSession(s);
    await this.saveAccount();
    return { ok: true, value: { ok: true } };
  }

  async alarm(): Promise<void> {
    const pass = new Pass(Date.now());
    const { now } = pass;
    await this.askAboutHold();
    await this.creates.alarm(pass);
    await this.retryDeletes(pass);
    if (this.onHold) {
      await this.retryComputerDeletes(pass);
      await this.sandboxBook.alarm(pass);
      this.alarmNotBefore = pass.troubled ? Date.now() + ALARM_TROUBLED_MS : 0;
      return this.saveAccount();
    }
    await this.stopStrays(pass);
    if (this.acct.nextOrphanSweepAt !== undefined && now >= this.acct.nextOrphanSweepAt) {
      this.acct.nextOrphanSweepAt = now + ORPHAN_SWEEP_MS;
      await this.sweepOrphans(now);
    }
    await pass.each([...this.sessions.values()], (s) => this.sessionDueAt(s), (s) => this.checkIdleSession(s, now));
    await pass.each([...this.computers.values()], (c) => this.computerDueAt(c), (c) => this.checkIdleComputer(c, now));
    await pass.each([...this.computers.values()], (c) => this.keepUpAt(c), (c) => this.keepComputerUp(c, now));
    await this.retryComputerDeletes(pass);
    await this.wakeComputersForAutomations(pass);
    await this.sandboxBook.alarm(pass);
    await this.wakeWaiting(pass);
    if (this.acct.nextHookAt !== undefined && now >= this.acct.nextHookAt) await this.deliverHookCalls(now);
    if (this.acct.nextBotAt !== undefined && now >= this.acct.nextBotAt) await this.bot.alarm(now);
    if (this.acct.sweepDevicesAt !== undefined && now >= this.acct.sweepDevicesAt) {
      await this.sweepStaleDevices();
    }
    this.alarmNotBefore = pass.troubled ? Date.now() + ALARM_TROUBLED_MS : 0;
    await this.saveAccount();
  }

  /** When a running session's idle check is due. */
  private sessionDueAt(s: SessionRecord): number | undefined {
    return s.state === "ready" ? (s.idleCheckAt ?? sessionCheckAt(s, this.idleMs())) : undefined;
  }

  private async checkIdleSession(s: SessionRecord, now: number): Promise<void> {
    const reachable = await this.connections.reachable(machineOf(s));
    if (this.sessions.get(s.chatId) !== s || s.state !== "ready") return;
    if (!reachable) {
      s.idleCheckAt = this.connections.nextTry(machineOf(s), now);
      return this.saveSession(s);
    }
    const decision = idleDecision({
      now,
      idleMs: this.idleMs(),
      lastActiveAt: s.lastActiveAt,
      lastHeartbeatAt: s.lastHeartbeatAt,
      activeRuns: s.activeRuns,
      clients: s.clients
    });
    if (!decision.sleep) {
      s.idleCheckAt = decision.checkAt;
      return this.saveSession(s);
    }
    await this.beginSleep(s, "idle");
    if (this.sessions.get(s.chatId) !== s || (s.state as CloudState) !== "ready" || (s.idleCheckAt ?? 0) > now) return;
    // It can't be put to sleep (one of Halterio's own account whose key is
    // gone, say): not asked again at once.
    s.idleCheckAt = this.connections.nextTry(machineOf(s), now);
    await this.saveSession(s);
  }

  /** Machines a failure may have left running (strays.ts): ask for the stop
   * again until their provider says they are at rest. */
  private stopStrays(pass: Pass): Promise<void> {
    const sessions = [...this.sessions.values()].flatMap((s): StrayMachine[] => {
      const { sandboxId, generation } = s;
      if (!sandboxId || !mayRun(s)) return [];
      return [
        {
          record: s,
          sandboxId,
          machine: machineOf(s),
          live: () => this.sessions.get(s.chatId) === s && s.state === "error" && s.generation === generation,
          settled: (found) => {
            s.awakeSince = undefined;
            this.ledger("stop", s, { detail: `after a failure: ${found}` });
            if (found === "gone") s.error = MACHINE_GONE;
            else if (found === "stopped" && s.failedAction === "sleep") this.markSleeping(s);
          },
          save: async () => {
            await this.saveSession(s);
            if (s.state !== "sleeping" || !s.pendingWake) return;
            s.pendingWake = false;
            await this.wakeForMessage(s);
          }
        }
      ];
    });
    const computers = [...this.computers.values()].flatMap((c): StrayMachine[] => {
      const { sandboxId, generation } = c;
      // One that may be in use is asked first: `checkIdleComputers`.
      if (!sandboxId || !mayRun(c) || mayBeInUse(c)) return [];
      return [
        {
          record: c,
          sandboxId,
          machine: c,
          live: () => this.computers.get(c.id) === c && c.state === "error" && c.generation === generation,
          settled: (found) => {
            c.awakeSince = undefined;
            this.computerLedger("stop", c, { detail: `after a failure: ${found}` });
            if (found === "gone") c.error = COMPUTER_GONE;
            else if (found === "stopped" && c.failedAction === "stop") this.markComputerStopped(c);
          },
          save: () => this.saveComputer(c)
        }
      ];
    });
    return stopStrays(this.connections, [...sessions, ...computers], pass);
  }

  /** The hourly walk (cron.ts): arm the alarm again, in case it was lost. */
  async tend(): Promise<void> {
    if (!this.acct.orgId) return;
    this.register(liveSandboxes(this.sql()));
    await this.armAlarm();
  }

  // ── the person deletes their account (leaving.ts, deletion-workflow.ts) ───

  private leavingHost(caller: CloudCaller): LeavingHost {
    if (this.acct.orgId !== undefined && !this.matches(caller)) throw new Error("not this person's Cloud");
    return { connections: this.connections, creates: this.creates, mayDelete: (create) => this.mayDelete(create), machines: () => this.machines() };
  }

  /** One nobody names goes with its record, or because that is gone. */
  private mayDelete({ kind, recordId }: OpenCreate): boolean {
    return this.mayGo(kind === "session" ? this.sessions.get(recordId)?.deviceId : recordId);
  }

  /** The machines the person is asked about first. */
  async leavingMachines(caller: CloudCaller): Promise<LeavingMachine[]> {
    return leavingMachines(this.leavingHost(caller));
  }

  /** From here on nothing begins by itself, and only what they said to delete
   * is deleted. One that isn't for good yet is refused (false) unless their
   * answers fit what is here at this very moment. */
  async hold(caller: CloudCaller, hold: Hold): Promise<boolean> {
    const host = this.leavingHost(caller);
    // Not in the middle of a disconnect: its machines' records go with it.
    return this.connections.inTurn(async () => {
      // One deletion at a time has the directory's word, so another that held
      // this Cloud before is over.
      const state = await deletionState(this.env, caller.userId, hold.id);
      if (state === "gone" || (state === "claimed" && hold.until === undefined)) throw new Error("that deletion isn't under way");
      if (hold.until !== undefined) {
        // It got here after the work.
        if (this.held?.id === hold.id && this.held.until === undefined) return true;
        if (!answered(leavingMachines(host), hold.choice)) return false;
      }
      await this.setHold(caller, hold);
      return true;
    });
  }

  /** The deletion that holds this Cloud didn't begin after all. */
  async release(caller: CloudCaller, id: string): Promise<void> {
    this.leavingHost(caller);
    if (this.held?.id === id && this.held.until !== undefined) await this.letGo();
  }

  /** The deletion that holds this Cloud should have begun by now. It lets go
   * only of one that never will: not knowing, it stays held. */
  private async askAboutHold(): Promise<void> {
    const { held } = this;
    if (held?.until === undefined || Date.now() < held.until) return;
    const state = await deletionState(this.env, held.userId, held.id).catch((e: unknown) => void console.warn("cloud: whether an account is being deleted", String(e)));
    if (this.held !== held) return;
    if (state === "gone") return this.letGo();
    const { until: _, ...forGood } = held;
    await this.setHold(held, state === "started" ? forGood : { ...forGood, until: Date.now() + HOLD_ASK_MS });
  }

  private async setHold({ userId }: Pick<CloudCaller, "userId">, hold: Hold): Promise<void> {
    this.held = { ...hold, userId };
    await this.ctx.storage.put(HOLD_KEY, this.held);
    await this.armAlarm();
  }

  private async letGo(): Promise<void> {
    this.held = undefined;
    await this.ctx.storage.delete(HOLD_KEY);
    await this.armAlarm();
  }

  /** Each machine goes or stays as they said. Called until nothing is
   * pending, by the deletion whose mark the account has. */
  async leave(caller: CloudCaller, hold: Hold): Promise<Leaving> {
    const host = this.leavingHost(caller);
    if (this.held?.id !== hold.id || this.held.until !== undefined) await this.setHold(caller, hold);
    return leaveMachines(host, hold.choice);
  }

  /** Empty this Cloud for good, and start anew without what is in memory. */
  async erase(caller: CloudCaller): Promise<void> {
    this.leavingHost(caller);
    // The index forgets the person right after this. Nothing that is still on
    // its way there, or comes yet, may bring them back.
    this.acct = freshAccount(0);
    await Promise.all(this.registering);
    await eraseObject(this.ctx, "this Cloud was erased");
  }

  /** Lifecycle ledger, newest last (operator/debug). */
  ledgerEntries(limit = 500): LedgerEntry[] {
    return this.acct.orgId ? listLedger(this.sql(), limit) : [];
  }

  // ── Cloud computers (computers.ts) ─────────────────────────────────────────

  /** The idle window of Cloud computers; null: never. */
  private computerIdleMs(): number | null {
    return minutesMs(this.use.computerIdleMinutes);
  }

  /** A new idle window for a running computer. Undefined: never stopped for
   * being idle, so nobody asks. */
  private computerCheckAt(now: number): number | undefined {
    const idleMs = this.computerIdleMs();
    return idleMs === null ? undefined : now + idleMs;
  }

  /** When a computer is asked whether it is idle: a running one by the
   * setting, one that may be in use after a failure whatever that says. */
  private computerDueAt(c: ComputerRecord): number | undefined {
    if (!c.sandboxId) return undefined;
    if (mayBeInUse(c)) return c.stopRetryAt;
    const idleMs = this.computerIdleMs();
    return c.state === "ready" && idleMs !== null ? (c.idleCheckAt ?? (c.lastActiveAt ?? 0) + idleMs) : undefined;
  }

  /**
   * A running Cloud computer due an idle check: ask the engine (read-only)
   * and stop one that has had no turn and no terminal activity for the idle
   * window. First whether it runs at all: a machine that sleeps by itself
   * would wake for the question. An engine that doesn't answer is asked
   * again a window later, `IDLE_MISSES_MAX` times. One whose last action
   * failed (`mayBeInUse`) goes the same way, and is `ready` again once its
   * engine answers and the machine stays up.
   */
  private async checkIdleComputer(c: ComputerRecord, now: number): Promise<void> {
    const { state, generation, sandboxId } = c;
    if (!sandboxId) return;
    const failed = mayBeInUse(c);
    const moved = () => this.computers.get(c.id) !== c || c.state !== state || c.generation !== generation;
    // By the setting as it is when this is called, not when the check began.
    const checkAgain = (when: number): Promise<void> => {
      if (c.state !== "ready") c.stopRetryAt = when;
      else c.idleCheckAt = this.computerIdleMs() === null ? undefined : when;
      return this.saveComputer(c);
    };
    const reachable = await this.connections.reachable(c);
    if (moved()) return;
    if (!reachable) return checkAgain(this.connections.nextTry(c, now));
    const provider = this.connections.provider(c, "cleanup");
    if (failed && !provider) {
      // Halterio's own account, closed: nothing of it runs.
      accountedFor(c);
      return this.saveComputer(c);
    }
    let report: IdleAnswer = { kind: "unsupported" };
    if (provider) {
      const found = await machineState(provider, sandboxId);
      if (moved()) return;
      if (failed && found === "stopping") {
        // Its stop may yet fail again.
        retryStop(c, now);
        return this.saveComputer(c);
      }
      if (found !== undefined && this.followComputer(c, found)) return this.saveComputer(c);
      report = await this.engineIdle(provider, c);
    }
    // Re-check: it may have moved while the machine answered.
    if (moved()) return;
    const idleMs = this.computerIdleMs();
    // The person set never meanwhile.
    if (!failed && idleMs === null) return checkAgain(now);
    const windowMs = idleMs ?? DEFAULT_COMPUTER_IDLE_MS;
    if (report.kind === "busy" || report.kind === "idle") {
      c.idleMisses = undefined;
      c.silentSince = undefined;
    } else {
      if (report.kind === "unsupported") c.idleMisses = (c.idleMisses ?? 0) + 1;
      else c.silentSince ??= now;
      const silent = c.silentSince !== undefined && now - Math.max(c.silentSince, c.lastActiveAt ?? 0) >= IDLE_SILENT_MAX_MS;
      if (silent || (report.kind === "unsupported" && c.idleMisses! >= IDLE_MISSES_MAX)) {
        this.computerLedger("sleep", c, { detail: silent ? "nobody could ask its engine for a day" : "its engine doesn't say whether it is idle" });
        await this.startComputerWorkflow(c, "stop", "stopping", undefined, silent ? "idle" : "unanswered");
        return;
      }
    }
    let next = now + (report.kind === "busy" ? busyRecheckMs(this.computers.size) : windowMs);
    if (report.kind === "idle" && idleMs !== null) {
      const since = Math.max(report.since, c.lastActiveAt ?? 0);
      next = since + idleMs;
      if (next <= now) {
        // An automation scheduled on it: stay up for a close run, else
        // start again ahead of the next one.
        const plan = automationIdlePlan(now, report.nextRunAt);
        if (plan.stop) {
          this.computerLedger("sleep", c, { detail: plan.wakeAt === undefined ? "idle" : "idle, wakes for an automation" });
          await this.startComputerWorkflow(c, "stop", "stopping", undefined, "idle");
          // Unless the stop failed to start (it reads `error` then).
          const stopping = this.computers.get(c.id);
          if (plan.wakeAt !== undefined && stopping === c && stopping.state === "stopping") {
            c.wakeAt = plan.wakeAt;
            await this.saveComputer(c);
          }
          return;
        }
        next = plan.checkAt;
      }
    }
    if (failed && (report.kind === "busy" || report.kind === "idle")) {
      c.state = "ready";
      accountedFor(c);
      c.error = undefined;
      c.failedAction = undefined;
      this.computerLedger("ready", c, { detail: "its engine runs after a failure" });
    }
    await checkAgain(next);
  }

  /** What the engine says about itself: `unsupported` when it doesn't answer
   * or can't say, `unasked` when the provider didn't run the question to its
   * end. */
  private async engineIdle(provider: SandboxProvider, c: ComputerRecord): Promise<IdleAnswer> {
    try {
      const result = await provider.exec(c.sandboxId!, { command: COMPUTER_IDLE_COMMAND, timeoutSeconds: 30 });
      const report = parseIdle(result.stdout);
      return report.kind === "unsupported" && result.exitCode === null ? { kind: "unasked" } : report;
    } catch (e) {
      console.warn("cloud computer idle check failed", c.id, explain(e));
      return { kind: "unasked" };
    }
  }

  /** Computers whose delete failed: run it again, or the machine goes on
   * costing until someone looks. */
  private retryComputerDeletes(pass: Pass): Promise<void> {
    const { now } = pass;
    return pass.each([...this.computers.values()], computerDeleteDueAt, async (c) => {
      const due = () => this.computers.get(c.id) === c && (computerDeleteDueAt(c) ?? Infinity) <= now;
      const reachable = await this.connections.reachable(c);
      if (!due()) return;
      if (!reachable) {
        c.deleteRetryAt = this.connections.nextTry(c, now);
        await this.saveComputer(c);
      } else if (!this.stoppable(c)) {
        await this.forgetComputer(c, "its account is closed");
      } else {
        this.computerLedger("delete", c, { detail: `retry ${c.deleteAttempts ?? 1}` });
        await this.startComputerWorkflow(c, "delete", "deleting");
      }
    });
  }

  /** Where a provider stops a running computer by itself after a while: when
   * that is pushed out next. */
  private keepUpAt(c: ComputerRecord): number | undefined {
    const ttl = c.state === "ready" && c.sandboxId ? this.ttlFor(c) : null;
    return ttl === null ? undefined : (c.ttlExtendedAt ?? c.awakeSince ?? 0) + (ttl * 1000) / 3;
  }

  private async keepComputerUp(c: ComputerRecord, now: number): Promise<void> {
    if (!(await this.connections.reachable(c)) || (this.keepUpAt(c) ?? Infinity) > now) return;
    const provider = this.connections.provider(c);
    if (!provider) return;
    c.ttlExtendedAt = now;
    try {
      await provider.extendTtl(c.sandboxId!, this.ttlFor(c));
    } catch (e) {
      console.warn("cloud computer ttl extend failed", explain(e));
    }
    if (this.computers.get(c.id) === c) await this.saveComputer(c);
  }

  /**
   * Stopped Cloud computers due a wake for an automation run: started as
   * Start does, if its provider still allows it. One
   * that can't start stays stopped; its engine records the run as missed
   * when it next runs. Never throws.
   */
  private wakeComputersForAutomations(pass: Pass): Promise<void> {
    return pass.each([...this.computers.values()], (c) => c.wakeAt, async (c) => {
      if (this.computers.get(c.id) !== c) return;
      c.wakeAt = undefined;
      if (c.state !== "stopped" || !c.sandboxId) return this.saveComputer(c);
      const refusal = await this.connections.forStart(c);
      if (refusal) this.computerLedger("error", c, { detail: `automation wake: ${refusal.message}` });
      // That awaited: it may have been started or deleted meanwhile.
      if (this.computers.get(c.id) !== c) return;
      if (refusal || c.state !== "stopped") return this.saveComputer(c);
      this.computerLedger("wake", c, { detail: "automation" });
      try {
        await this.startComputerWorkflow(c, "start", "starting", c.releasesUrl, undefined, c.edgeUrl);
      } catch (e) {
        console.warn("cloud computer automation wake failed", c.id, explain(e));
      }
    });
  }

  private async saveComputer(c: ComputerRecord): Promise<void> {
    await this.ctx.storage.put(`${COMPUTER_PREFIX}${c.id}`, c);
    await this.armAlarm();
  }

  private async dropComputer(c: ComputerRecord): Promise<void> {
    this.computers.delete(c.id);
    this.looked.delete(c.id);
    await this.ctx.storage.delete(`${COMPUTER_PREFIX}${c.id}`);
  }

  private computerLedger(event: LedgerEvent, c: ComputerRecord, extra: Omit<LedgerEntry, "at" | "event"> = {}): void {
    appendLedger(this.sql(), {
      at: Date.now(),
      event,
      chatId: c.id,
      provider: c.provider,
      ...(c.sandboxId ? { sandboxId: c.sandboxId } : {}),
      ...(c.workflow ? { workflowId: c.workflow.id } : {}),
      ...extra
    });
  }

  private computersView(): ComputersView {
    const made = this.connections.defaultFor("computers");
    return {
      computers: [...this.computers.values()].sort((a, b) => a.createdAt - b.createdAt).map((c) => this.computerView(c)),
      limit: NO_LIMIT,
      use: this.useView(),
      machines: made ? computerSizes(made.capabilities.sizes) : []
    };
  }

  private computerView(c: ComputerRecord): ComputerView {
    return computerView(c, this.connections.capabilities(c));
  }

  private async failComputer(
    c: ComputerRecord,
    action: ComputerAction,
    status: number,
    error: string,
    message: string
  ): Promise<CloudResult<ComputerView>> {
    c.state = "error";
    c.error = message;
    c.failedAction = action;
    if (action === "delete") {
      const attempts = (c.deleteAttempts ?? 0) + 1;
      c.deleteAttempts = attempts;
      c.deleteRetryAt = Date.now() + DELETE_RETRY_MS[Math.min(attempts, DELETE_RETRY_MS.length) - 1]!;
    }
    // It may run on for nobody. A failed update's was in use a moment ago.
    if (action === "delete" || !c.sandboxId || !this.stoppable(c)) cleared(c);
    else if (action === "stop" && c.idleStop) retryStop(c, Date.now());
    else suspect(c, action === "update" ? Date.now() + (this.computerIdleMs() ?? DEFAULT_COMPUTER_IDLE_MS) : undefined);
    if (!mayRun(c)) c.awakeSince = undefined;
    this.computerLedger("error", c, { detail: message });
    await this.saveComputer(c);
    await this.saveAccount();
    return fail(status, error, message);
  }

  /** Start one lifecycle action under a fresh generation. The caller has
   * checked it may run; `state` moves before any await. */
  private async startComputerWorkflow(
    c: ComputerRecord,
    action: ComputerAction,
    state: ComputerRecord["state"],
    releasesUrl?: string,
    /** An idle stop: its engine said so, or never said anything. */
    idle?: "idle" | "unanswered",
    edgeUrl?: string
  ): Promise<CloudResult<ComputerView>> {
    if (releasesUrl) c.releasesUrl = releasesUrl;
    if (edgeUrl) c.edgeUrl = edgeUrl;
    const generation = ++c.generation;
    const id = computerWorkflowId(action, c.id, generation);
    c.state = state;
    c.workflow = { action, id };
    c.error = undefined;
    c.failedAction = undefined;
    c.idleCheckAt = undefined;
    c.deleteRetryAt = undefined;
    if (action !== "delete") c.deleteAttempts = undefined;
    // Should an idle stop fail, the next one goes on from what is known.
    if (idle) c.stopRetryAt = undefined;
    else accountedFor(c);
    c.idleStop = idle ? true : undefined;
    // Any action supersedes a planned wake; an idle stop sets it again.
    c.wakeAt = undefined;
    // The auto-stop counts anew too: one left from an earlier wake would make a
    // failed start read as long stopped by its provider (`strays`).
    if (action === "create" || action === "start") c.awakeSince = c.ttlExtendedAt = Date.now();
    const vaultEnroll = action === "create" || action === "start" || action === "update" ? await this.computerVaultCode(c) : undefined;
    if (this.computers.get(c.id) === c) await this.saveComputer(c);
    await this.saveAccount();
    // Forgotten with its provider meanwhile: nothing begins.
    if (this.computers.get(c.id) !== c || c.generation !== generation) return fail(404, "unknown_computer", "No such Cloud computer.");
    const binding = this.env.CLOUD_COMPUTER;
    if (!binding) return this.failComputer(c, action, 503, "unavailable", "Cloud computers aren't set up on this server.");
    if (!this.connections.provider(c)) {
      const why = this.connections.unreachable(c);
      return this.failComputer(c, action, why.status, why.error, why.message);
    }
    const connection = this.connections.refOf(c);
    const params: ComputerParams = {
      orgId: this.acct.orgId!,
      userId: this.acct.userId!,
      computerId: c.id,
      generation,
      action,
      provider: c.provider,
      ...(connection ? { connection } : {}),
      machine: c.machine,
      ...(action === "create" && c.signIns ? { signIns: true } : {}),
      ...(c.sandboxId ? { sandboxId: c.sandboxId } : {}),
      // Create, start and update run the installer (HC13): a start without
      // a releases URL (none recorded) only starts the engine.
      ...((action === "create" || action === "start" || action === "update") && c.releasesUrl
        ? { releasesUrl: c.releasesUrl, name: c.name }
        : {}),
      ...(idle ? { idle: true } : {}),
      ...(idle === "unanswered" ? { unanswered: true } : {}),
      ...(action === "start" && !c.address ? { publish: true } : {}),
      ...(vaultEnroll && c.edgeUrl ? { vaultEnroll, edgeUrl: c.edgeUrl } : {})
    };
    // Known before anything can make it, and after this record is gone.
    const makes = action === "create" && c.connectionId ? recordCreateKey(c.id, generation) : undefined;
    if (makes) await this.creates.begin({ key: makes, kind: "computer", recordId: c.id, provider: c.provider, connectionId: c.connectionId! });
    try {
      await binding.create({ id, params });
    } catch (e) {
      // Deterministic ids: "already exists" is the instance we wanted.
      if (!/exist/i.test(String(e))) {
        if (makes) await this.creates.end(makes);
        console.error("cloud computer workflow create failed", action, id, String(e));
        // It is about something else by now, such as being deleted.
        if (this.computers.get(c.id) !== c || c.generation !== generation) return fail(404, "unknown_computer", "No such Cloud computer.");
        return this.failComputer(c, action, 503, "workflow_failed", "Couldn't start the Cloud computer workflow; try again.");
      }
    }
    return { ok: true, value: this.computerView(c) };
  }

  /**
   * A machine the provider stopped on its own (auto-stop after the TTL) or
   * lost reads as such: `GET` checks running ones, a few at a time, and as
   * often as their provider likes (`toLookUp`).
   */
  private async refreshComputers(): Promise<void> {
    const now = Date.now();
    const running = [...this.computers.values()].flatMap((c) => {
      const provider = c.state === "ready" && c.sandboxId ? this.connections.provider(c) : undefined;
      return provider ? [{ item: { c, provider }, lookedAt: this.looked.get(c.id) ?? 0, everyMs: (provider.capabilities.pollSeconds ?? 0) * 1000 }] : [];
    });
    const asked = toLookUp(running, now);
    for (const { c } of asked) this.looked.set(c.id, now);
    await mapLimit(asked, PARALLEL, async ({ c, provider }) => {
      let info: SandboxInfo;
      try {
        info = await provider.get(c.sandboxId!);
      } catch (e) {
        if (!(e instanceof SandboxError && e.kind === "notFound")) return;
        info = { state: "deleted" };
      }
      // Re-check: the record may have moved while the provider answered.
      if (this.computers.get(c.id) !== c || c.state !== "ready") return;
      const kept = info.retentionDays !== undefined && info.retentionDays !== c.retentionDays;
      if (kept) c.retentionDays = info.retentionDays;
      if (this.followComputer(c, info.state) || kept) await this.saveComputer(c);
    });
  }

  /** The record of a running computer follows what its provider says. False:
   * it runs. */
  private followComputer(c: ComputerRecord, state: SandboxState): boolean {
    if (state === "provisioning" || state === "ready") return false;
    if (state === "stopped" || state === "stopping") {
      this.markComputerStopped(c);
      this.computerLedger("stop", c, { detail: "stopped by the provider" });
      return true;
    }
    c.state = "error";
    accountedFor(c);
    c.error = state === "deleted" ? COMPUTER_GONE : "This Cloud computer's machine is in an error state. Start it again, or delete it.";
    c.awakeSince = undefined;
    this.computerLedger("error", c, { detail: c.error });
    return true;
  }

  private markComputerStopped(c: ComputerRecord): void {
    c.state = "stopped";
    accountedFor(c);
    c.stoppedAt = Date.now();
    c.awakeSince = undefined;
    c.error = undefined;
    c.failedAction = undefined;
  }

  /** `GET /cloud/{org}/computers` — the caller's Cloud computers, how
   * agents use Cloud and the sizes of a new one. */
  async listComputers(caller: CloudCaller, latestVersion?: string): Promise<CloudResult<ComputersView>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    // `reason`: released apps read the 503 alone and hide Cloud.
    if (!this.inUse()) return fail(503, "unavailable", NOT_CONNECTED, { reason: "provider_not_connected" });
    await this.refreshComputers();
    return { ok: true, value: { ...this.computersView(), ...(latestVersion ? { latestVersion } : {}) } };
  }

  /**
   * `POST /cloud/{org}/computers` — add a Cloud computer, in the person's own
   * account at `provider` (their default one without it), of a size that
   * account can make. Only a person does this: routes refuse machine
   * (runner) callers.
   */
  async createComputer(caller: CloudCaller, machine: SandboxMachine, releasesUrl: string, edgeUrl?: string, provider?: string): Promise<CloudResult<ComputerView>> {
    if (!this.bind(caller)) return fail(403, "forbidden", "Not your Cloud.");
    // Only the desktop app turns Cloud on by itself. A computer added from a
    // browser first would come up with no identity of its own
    // (`computerVaultCode`), and no phone or browser could reach it.
    // Refused (nothing connected), the reason comes from `forNew`.
    if (this.acct.state === "off") await this.enable(caller);
    const allowed = await this.connections.forNew("computers", provider);
    if (!allowed.ok) return allowed;
    if (this.onHold) return accountLeaving();
    // That awaited: from here to the record in the map, nothing does.
    const connection = this.connections.find(allowed.value.id);
    if (!connection) return notConnected();
    const sizes = computerSizes(connection.capabilities.sizes);
    if (!sizes.some((size) => size.id === machine)) {
      return fail(409, "machine_unavailable", noSuchSize(providerName(connection.provider), sizes));
    }
    const now = Date.now();
    const c: ComputerRecord = {
      id: newComputerId(),
      name: nextComputerName([...this.computers.values()].map((x) => x.name)),
      createdAt: now,
      state: "provisioning",
      generation: 0,
      machine,
      provider: connection.provider,
      connectionId: connection.id,
      ...(this.use.providerSignIns && givesSignIns(connection.provider) ? { signIns: true } : {})
    };
    // In the map before any await: a concurrent create sees its name.
    this.computers.set(c.id, c);
    this.register();
    return this.warned(await this.startComputerWorkflow(c, "create", "provisioning", releasesUrl, undefined, edgeUrl));
  }

  /**
   * `POST /cloud/{org}/computers/{id}/pair` — open a one-time pairing offer
   * on the machine for the caller's app. The offer only reaches the
   * authenticated owner (this reply); the edge can already run anything on
   * the machine, so handing it through adds no new trust.
   *
   * D-05: an offer approves every scope, so it is no longer handed to any
   * token holder for any key. With `deviceId` (current apps) it is bound to
   * that device's key as the account directory lists it (`--approve-key`),
   * and only a computer's: phones and browsers reach a Cloud computer with
   * their own directory keys and need no pairing. Without one (older apps)
   * only the computer's first pairing, the one its creator makes, is
   * offered. Every pairing it makes is thus listed in the directory, and
   * revoking it there ends the pairing on the computer.
   *
   * EC-1: while the account lock is on, only a computer the lock approves
   * gets an offer (the Cloud computer refuses other keys itself too), and
   * an app that names no device gets `update_required`, first pairing or not
   * (F3-2). A directory that can't be read refuses: the lock can't be
   * checked.
   * EC-4: the id and key the machine reports first must not be another
   * device's already (in the directory or the registry).
   */
  async pairComputer(caller: CloudCaller, id: string, controllerName: string, deviceId?: string): Promise<CloudResult<ComputerPairing>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const c = this.computers.get(id);
    if (!c) return fail(404, "unknown_computer", "No such Cloud computer.");
    if (c.state !== "ready" || !c.sandboxId || !c.address) {
      return fail(409, "not_ready", c.state === "stopped" ? "Start this Cloud computer first." : `This Cloud computer is ${c.state}.`);
    }
    let approveKey: string | undefined;
    const listing = await directoryListing(this.env, caller.userId);
    if (!listing) return fail(503, "directory_unavailable", "Couldn’t read your Halterio account’s devices. Try again in a minute.");
    if (deviceId === undefined && listing.lock?.enabled) {
      return fail(409, "update_required", "Update Halterio on this device to connect it to this Cloud computer.");
    }
    if (deviceId !== undefined) {
      const entry = /^[A-Za-z0-9_-]{1,128}$/.test(deviceId) ? listing.devices.find((d) => d.deviceId === deviceId) : undefined;
      if (!entry || entry.revokedAt !== undefined) {
        return fail(409, "not_in_directory", "This device isn't listed on your Halterio account yet. Try again in a minute.");
      }
      if (entry.kind !== "computer") {
        return fail(409, "use_account", "Phones and browsers reach Cloud computers through your Halterio account; there's nothing to pair.");
      }
      if (listing.lock?.enabled && !(await approvedIds(caller.userId, listing.lock, listing.devices)).has(deviceId)) {
        return fail(403, "not_approved", "Account lock hasn’t approved this computer yet. Approve it on one of your devices first.");
      }
      approveKey = entry.publicKey;
    } else if (c.hostKey !== undefined) {
      return fail(409, "update_required", "Update Halterio on this device to connect it to this Cloud computer.");
    }
    const provider = this.connections.provider(c);
    if (!provider) return this.connections.unreachable(c);
    let result;
    try {
      result = await provider.exec(c.sandboxId, { command: computerPairCommand(controllerName, approveKey), timeoutSeconds: 60 });
    } catch (e) {
      return providerRefusal(e) ?? fail(502, "pair_failed", sandboxUserMessage(e, "open a pairing offer"));
    }
    const link = result.exitCode === 0 ? offerLink(result.stdout) : undefined;
    if (!link) {
      console.warn("cloud computer: no pairing offer", id, result.exitCode, result.stderr.slice(-300));
      return fail(502, "pair_failed", "The Cloud computer didn't open a pairing offer. Try again in a minute.");
    }
    // The id and key the machine reported first are pinned (D-06): an agent
    // on it that replaced the engine can't take another device's id, or move
    // the computer to a key of its own, from its own output.
    const offeredId = offerDeviceId(link);
    const offeredKey = offerHostKey(link);
    if ((c.deviceId && offeredId !== c.deviceId) || (c.hostKey && offeredKey !== c.hostKey)) {
      console.warn("cloud computer: pairing offer doesn't match the pinned identity", id);
      return fail(409, "identity_changed", "This Cloud computer's identity changed. Delete it and create a new one.");
    }
    const firstReport = c.hostKey === undefined && offeredId !== undefined && offeredKey !== undefined;
    if (firstReport && !(await this.firstReportIsFree(caller, c, offeredId, offeredKey))) {
      console.warn("cloud computer: its first report names another device's id or key", id);
      return fail(409, "identity_taken", "This Cloud computer reported an identity another device already has. Delete it and create a new one.");
    }
    // EC-4: the checks above awaited other objects; check again, with no
    // await before the assignment, that no other pairing took the id or the
    // key meanwhile (this one's or another computer's).
    if ((c.deviceId && offeredId !== c.deviceId) || (c.hostKey && offeredKey !== c.hostKey)) {
      return fail(409, "identity_changed", "This Cloud computer's identity changed. Delete it and create a new one.");
    }
    if (firstReport && [...this.computers.values()].some((o) => o !== c && (o.deviceId === offeredId || o.hostKey === offeredKey))) {
      return fail(409, "identity_taken", "This Cloud computer reported an identity another device already has. Delete it and create a new one.");
    }
    const now = Date.now();
    c.lastActiveAt = now;
    c.deviceId ??= offeredId;
    c.hostKey ??= offeredKey;
    // Someone is about to use it: the idle window starts over.
    c.idleCheckAt = this.computerCheckAt(now);
    await this.saveComputer(c);
    await this.saveAccount();
    if (firstReport && c.deviceId && c.hostKey) {
      await this.publishComputerEntry(caller.userId, caller.orgId, c);
    }
    return { ok: true, value: { link, address: c.address, name: c.name } };
  }

  /**
   * `POST /cloud/{org}/computers/{id}/screen` — a page that plays the running
   * computer's desktop or browser, for the caller's app to show. Only the
   * owner gets one, and only for a computer that is already up: looking
   * never starts a machine. The URL carries a short-lived secret, so it is
   * returned and nothing else: not stored, not logged.
   */
  async screenComputer(
    caller: CloudCaller,
    id: string,
    view: ScreenView,
    theme: ScreenTheme
  ): Promise<CloudResult<ComputerScreen>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const c = this.computers.get(id);
    if (!c) return fail(404, "unknown_computer", "No such Cloud computer.");
    if (c.state !== "ready" || !c.sandboxId) {
      return fail(409, "not_ready", c.state === "stopped" ? "Start this Cloud computer first." : `This Cloud computer is ${c.state}.`);
    }
    const provider = this.connections.provider(c);
    if (!provider) return this.connections.unreachable(c);
    if (!provider.capabilities.screen || !provider.screen) return fail(501, "no_screen", "This Cloud computer's screen can't be shown.");
    const sandboxId = c.sandboxId;
    // Not an error: the stream is on its way, and the caller asks again.
    const notReady = (): CloudResult<ComputerScreen> => ({ ok: true, value: { view, pending: true } });
    const deadline = Date.now() + SCREEN_BUDGET_MS;
    let screen: SandboxScreen | undefined;
    while (screen === undefined) {
      try {
        // The provider goes on preparing a stream it was late with, so the
        // caller's next ask finds it further along.
        const reply = await withinBudget(provider.screen(sandboxId, { view, theme }), deadline - Date.now());
        if (reply === "late") return notReady();
        screen = reply;
      } catch (e) {
        if (!(e instanceof SandboxError && e.kind === "retryable")) {
          return providerRefusal(e) ?? fail(502, "screen_failed", sandboxUserMessage(e, "show the screen"));
        }
        if (Date.now() + SCREEN_RETRY_MS >= deadline) return notReady();
        await new Promise((resolve) => setTimeout(resolve, SCREEN_RETRY_MS));
        if (this.computers.get(id)?.state !== "ready") return fail(409, "not_ready", "This Cloud computer stopped.");
      }
    }
    // A person is looking at it: the idle window starts over, once per page.
    // A page left open asks for nothing more, so it never keeps the machine up.
    const now = Date.now();
    c.lastActiveAt = now;
    c.idleCheckAt = this.computerCheckAt(now);
    await this.saveComputer(c);
    await this.saveAccount();
    return { ok: true, value: { view, url: screen.url, expiresAt: screen.expiresAt } };
  }

  /** `POST /cloud/{org}/computers/{id}/open` {url}: open an address in the
   * browser the computer's `browser` view plays. That stream takes no paste,
   * so a link gets there this way. Never starts a machine. `url` was checked
   * by the route (`openableLink`) and is not stored or logged. */
  async openComputerLink(caller: CloudCaller, id: string, url: string): Promise<CloudResult<{ readonly ok: true }>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const c = this.computers.get(id);
    if (!c) return fail(404, "unknown_computer", "No such Cloud computer.");
    if (c.state !== "ready" || !c.sandboxId) {
      return fail(409, "not_ready", c.state === "stopped" ? "Start this Cloud computer first." : `This Cloud computer is ${c.state}.`);
    }
    const provider = this.connections.provider(c);
    if (!provider) return this.connections.unreachable(c);
    if (!provider.capabilities.screen || !provider.openLink) return fail(501, "no_screen", "This Cloud computer's browser can't be shown.");
    try {
      await provider.openLink(c.sandboxId, url);
    } catch (e) {
      if (e instanceof SandboxError && e.providerCode === "screen_not_ready") {
        return fail(409, "browser_not_ready", "The Cloud browser isn't running yet. Open it, then try again.");
      }
      return providerRefusal(e) ?? fail(502, "open_failed", sandboxUserMessage(e, "open the link"));
    }
    // Someone is using it, as when its screen is asked for.
    const now = Date.now();
    c.lastActiveAt = now;
    c.idleCheckAt = this.computerCheckAt(now);
    await this.saveComputer(c);
    await this.saveAccount();
    return { ok: true, value: { ok: true } };
  }

  /** `POST /cloud/{org}/computers/{id}/start|stop|update` and `DELETE …/{id}`.
   * `releasesUrl`: where start and update install from (the route's). */
  async computerAction(
    caller: CloudCaller,
    id: string,
    action: "start" | "stop" | "update" | "delete",
    releasesUrl?: string,
    edgeUrl?: string
  ): Promise<CloudResult<ComputerView>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    const c = this.computers.get(id);
    if (!c) return fail(404, "unknown_computer", "No such Cloud computer.");
    if (COMPUTER_BUSY.has(c.state)) {
      return fail(409, "busy", `This Cloud computer is ${c.state}. Try again when that's done.`);
    }
    switch (action) {
      case "start":
        if (c.state === "ready") return { ok: true, value: this.computerView(c) };
        // Its create may have made one without saying so.
        if (!c.sandboxId) await this.creates.settle({ recordId: c.id });
        if (!c.sandboxId) return fail(409, "no_machine", "This Cloud computer has no machine. Delete it and add a new one.");
        {
          const refusal = await this.connections.forStart(c);
          if (refusal) return refusal;
        }
        // That awaited: another start or a delete may have come first.
        if (this.computers.get(id) !== c || COMPUTER_BUSY.has(c.state)) {
          return fail(409, "busy", `This Cloud computer is ${c.state}. Try again when that's done.`);
        }
        return this.warned(await this.startComputerWorkflow(c, "start", "starting", releasesUrl, undefined, edgeUrl));
      case "update": {
        // A running machine only: a stopped one updates when it starts.
        if (c.state !== "ready" || !c.sandboxId) {
          return fail(409, "not_ready", c.state === "stopped" ? "Start this Cloud computer first; it updates as it starts." : `This Cloud computer is ${c.state}.`);
        }
        if (!this.connections.provider(c)) return this.connections.unreachable(c);
        // The installer won't restart a busy engine either (it defers); asking
        // first tells the person now instead of after the download.
        const busy = await this.computerBusy(c);
        if (this.computers.get(id) !== c || c.state !== "ready") return fail(409, "busy", `This Cloud computer is ${c.state}.`);
        if (busy) {
          return fail(409, "engine_busy", "An agent is working on this Cloud computer. Update it when the turn is done.");
        }
        return this.startComputerWorkflow(c, "update", "updating", releasesUrl, undefined, edgeUrl);
      }
      case "stop":
        if (c.state === "stopped") return { ok: true, value: this.computerView(c) };
        if (!c.sandboxId) return fail(409, "no_machine", "This Cloud computer has no machine.");
        if (!this.connections.provider(c)) return this.connections.unreachable(c);
        return this.startComputerWorkflow(c, "stop", "stopping");
      case "delete":
        // One in an account that isn't connected would only be forgotten,
        // and go on costing there.
        if (c.sandboxId && c.connectionId !== undefined && !this.connections.provider(c)) return this.connections.unreachable(c);
        if (!this.mayGo(c.id)) return accountLeaving();
        // Its API key access ends now, whatever the machine's delete does,
        // and the Cloud sandboxes it hosted go with it.
        await this.revokeComputerVault(caller, c);
        await this.sandboxBook.dropHost(c.deviceId);
        if (this.computers.get(id) !== c || COMPUTER_BUSY.has(c.state)) {
          return fail(409, "busy", `This Cloud computer is ${c.state}. Try again when that's done.`);
        }
        // They may have said meanwhile to keep it.
        if (!this.mayGo(c.id)) return accountLeaving();
        // Its create failed before a machine existed; or it is on Halterio's
        // own account, which outlived its key. Only the record is left.
        if (!c.sandboxId || (c.connectionId === undefined && !this.connections.provider(c))) {
          await this.forgetComputer(c, c.sandboxId ? "its account is closed" : "no machine");
          return { ok: true, value: { ...this.computerView(c), state: "deleting" } };
        }
        return this.startComputerWorkflow(c, "delete", "deleting");
    }
  }

  // ── outside calls to webhooks (hooks.ts, H15 / HB1) ───────────────────────

  private hookSql(): SqlStorage {
    const sql = this.sql();
    ensureHookTables(sql);
    return sql;
  }

  /** `PUT /cloud/{org}/computers/{id}/hooks/{hookId}` — calls to this
   * webhook go to that Cloud computer (the route bound it in CloudIndex). */
  async registerHook(
    caller: CloudCaller,
    computerId: string,
    hookId: string
  ): Promise<CloudResult<{ hookId: string; computerId: string; createdAt: number }>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    if (!this.computers.has(computerId)) return fail(404, "unknown_computer", "No such Cloud computer.");
    const sql = this.hookSql();
    const existing = [...sql.exec("SELECT created_at FROM hooks WHERE hook_id = ?", hookId)][0];
    if (!existing && [...sql.exec("SELECT 1 FROM hooks")].length >= MAX_HOOKS) {
      return fail(409, "hook_limit", `A Cloud account has at most ${MAX_HOOKS} webhooks. Remove one first.`);
    }
    const createdAt = existing ? (existing.created_at as number) : Date.now();
    sql.exec(
      `INSERT INTO hooks (hook_id, computer_id, created_at) VALUES (?, ?, ?)
       ON CONFLICT (hook_id) DO UPDATE SET computer_id = excluded.computer_id`,
      hookId,
      computerId,
      createdAt
    );
    // Calls still waiting follow the webhook to its computer.
    sql.exec("UPDATE hook_calls SET computer_id = ? WHERE hook_id = ? AND state = 'waiting'", computerId, hookId);
    return { ok: true, value: { hookId, computerId, createdAt } };
  }

  /** `DELETE /cloud/{org}/computers/{id}/hooks/{hookId}`. Calls still
   * waiting are dropped with their bodies. */
  async removeHook(caller: CloudCaller, computerId: string, hookId: string): Promise<CloudResult<{ removed: boolean }>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    if (this.acct.orgId === undefined) return { ok: true, value: { removed: false } };
    const sql = this.hookSql();
    const removed = [...sql.exec("SELECT 1 FROM hooks WHERE hook_id = ? AND computer_id = ?", hookId, computerId)].length > 0;
    if (removed) {
      sql.exec("DELETE FROM hooks WHERE hook_id = ?", hookId);
      this.finishHookCalls(sql, "hook_id = ?", [hookId], false, "The webhook was removed", Date.now());
    }
    return { ok: true, value: { removed } };
  }

  /** `GET /cloud/{org}/hooks` — the webhooks and their recent calls (never a
   * body or a header's value). */
  listHooks(caller: CloudCaller): CloudResult<{
    hooks: { hookId: string; computerId: string; createdAt: number }[];
    calls: HookCallView[];
  }> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    if (this.acct.orgId === undefined) return { ok: true, value: { hooks: [], calls: [] } };
    const sql = this.hookSql();
    const since = Date.now() - HOOK_RETENTION_MS;
    const hooks = [...sql.exec("SELECT hook_id, computer_id, created_at FROM hooks ORDER BY created_at")].map((r) => ({
      hookId: r.hook_id as string,
      computerId: r.computer_id as string,
      createdAt: r.created_at as number
    }));
    const calls = [
      ...sql.exec(
        `SELECT id, hook_id, received_at, bytes, event, state, outcome, done_at FROM hook_calls
         WHERE state = 'waiting' OR done_at >= ? ORDER BY received_at DESC LIMIT ?`,
        since,
        MAX_LISTED_CALLS
      )
    ].map(
      (r): HookCallView => ({
        id: r.id as string,
        hookId: r.hook_id as string,
        receivedAt: r.received_at as number,
        bytes: r.bytes as number,
        ...(r.event === null ? {} : { event: r.event as string }),
        state: r.state as HookCallView["state"],
        ...(r.outcome === null ? {} : { outcome: r.outcome as string }),
        ...(r.done_at === null ? {} : { doneAt: r.done_at as number })
      })
    );
    return { ok: true, value: { hooks, calls } };
  }

  /**
   * `POST /hooks/{hookId}` (the route found this account in CloudIndex):
   * keep the call until its computer has it, starting a stopped computer
   * first. Refused, and nothing kept, when it could never be handed over.
   */
  async receiveHook(
    hookId: string,
    body: Uint8Array,
    headers: [string, string][],
    now = Date.now()
  ): Promise<CloudResult<{ id: string; duplicate: boolean }>> {
    if (this.acct.orgId === undefined || this.onHold) return fail(404, "unknown_hook", "No such webhook.");
    const sql = this.hookSql();
    const hook = [...sql.exec("SELECT computer_id FROM hooks WHERE hook_id = ?", hookId)][0];
    if (!hook) return fail(404, "unknown_hook", "No such webhook.");
    const c = this.computers.get(hook.computer_id as string);
    // Asked before anything is counted or kept: it awaits the provider.
    const refusal = c?.state === "stopped" ? await this.hookWakeRefusal(c, sql, now) : undefined;
    if (!c || this.computers.get(c.id) !== c) {
      // Its computer was deleted: the webhook goes with it.
      sql.exec("DELETE FROM hooks WHERE hook_id = ?", hookId);
      return fail(404, "unknown_hook", "No such webhook.");
    }
    this.pruneHookCalls(sql, now);
    const delivery = deliveryId(headers);
    if (delivery) {
      // A failed call may be sent again (GitHub's Redeliver keeps the id);
      // the engine still drops one it already took.
      const seen = [
        ...sql.exec("SELECT id FROM hook_calls WHERE hook_id = ? AND delivery = ? AND state != 'failed'", hookId, delivery)
      ][0];
      if (seen) return { ok: true, value: { id: seen.id as string, duplicate: true } };
    }
    if ([...sql.exec("SELECT 1 FROM hook_calls WHERE state = 'waiting'")].length >= MAX_WAITING_CALLS) {
      return fail(429, "too_many", "Too many calls are waiting for this Cloud computer. Try again later.");
    }
    if (c.state === "error" || c.state === "deleting") {
      return fail(503, "not_running", "The Cloud computer this webhook calls isn't running.");
    }
    if (c.state === "stopped" && refusal) return fail(503, "cant_start", refusal);
    const id = newCallId();
    sql.exec(
      `INSERT INTO hook_calls (id, hook_id, computer_id, received_at, bytes, delivery, event, body, headers, state, attempts, next_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'waiting', 0, ?)`,
      id,
      hookId,
      c.id,
      now,
      body.byteLength,
      delivery ?? null,
      githubEvent(headers)?.slice(0, 100) ?? null,
      body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength),
      JSON.stringify(headers),
      now
    );
    if (c.state === "stopped") await this.wakeForHook(c, sql, now);
    const at = c.state === "ready" ? now : now + WAITING_RECHECK_MS;
    this.acct.nextHookAt = Math.min(this.acct.nextHookAt ?? at, at);
    await this.saveAccount();
    return { ok: true, value: { id, duplicate: false } };
  }

  private hookCallsWaiting(): boolean {
    return [...this.hookSql().exec("SELECT 1 FROM hook_calls WHERE state = 'waiting' LIMIT 1")].length > 0;
  }

  /** Why a stopped computer can't be started for an outside call or a bot task. */
  private async startRefusal(c: ComputerRecord, subject: string): Promise<string | undefined> {
    if (!c.sandboxId) return `${subject} has no machine.`;
    if (await this.connections.forStart(c)) {
      return `${subject} is stopped, and its cloud provider won’t start it. Settings in Halterio says why.`;
    }
    return undefined;
  }

  /** `startRefusal` for an outside call, which anyone with the URL can make:
   * those also have a daily limit. */
  private async hookWakeRefusal(c: ComputerRecord, sql: SqlStorage, now: number): Promise<string | undefined> {
    const subject = "The Cloud computer this webhook calls";
    const refusal = await this.startRefusal(c, subject);
    if (refusal) return refusal;
    const today = [...sql.exec("SELECT COUNT(*) AS n FROM hook_wakes WHERE at > ?", now - 86_400_000)][0]?.n as number;
    if (today >= HOOK_WAKES_PER_DAY) {
      return `${subject} is stopped, and outside calls have started it too often today.`;
    }
    return undefined;
  }

  private async wakeForHook(c: ComputerRecord, sql: SqlStorage, now: number): Promise<void> {
    sql.exec("INSERT INTO hook_wakes (at) VALUES (?)", now);
    await this.wakeForCall(c, "webhook");
  }

  /** Start a stopped computer for an outside call or a bot task, as Start does. */
  private async wakeForCall(c: ComputerRecord, detail: string): Promise<void> {
    this.computerLedger("wake", c, { detail });
    try {
      await this.startComputerWorkflow(c, "start", "starting", c.releasesUrl, undefined, c.edgeUrl);
    } catch (e) {
      console.warn("cloud computer wake failed", detail, c.id, explain(e));
    }
  }

  /** Close calls (body and headers dropped) matching `where`. */
  private finishHookCalls(sql: SqlStorage, where: string, args: unknown[], ok: boolean, outcome: string, now: number): void {
    sql.exec(
      `UPDATE hook_calls SET state = ?, outcome = ?, body = NULL, headers = NULL, done_at = ?, next_at = NULL
       WHERE state = 'waiting' AND ${where}`,
      ok ? "delivered" : "failed",
      outcome,
      now,
      ...args
    );
  }

  /** Run one call's commands on its computer and read the result. */
  private async handOverHookCall(c: ComputerRecord, call: HookCallRow): Promise<DeliveryOutcome> {
    const provider = this.connections.provider(c);
    if (!provider || !c.sandboxId) return { final: false, why: "no provider" };
    const commands = deliveryCommands(call.id, call.hookId, call.body, handedHeaders(call.id, call.headers));
    try {
      for (const [i, command] of commands.entries()) {
        const result = await provider.exec(c.sandboxId, { command, timeoutSeconds: DELIVER_TIMEOUT_SECONDS });
        if (i === commands.length - 1) return readDelivery(result);
        if (result.exitCode !== 0) return { final: false, why: `writing the body: exit ${result.exitCode ?? "?"}` };
      }
    } catch (e) {
      return { final: false, why: explain(e) };
    }
    return { final: false, why: "no command" };
  }

  /** The alarm's part: hand waiting calls over, start a stopped computer
   * they wait for, give up on what can't be handed over, forget old ones.
   * `nextHookAt` stays as it was until the end, so a pass cut off midway is
   * looked at again; one pass at a time (a hand-over awaits the computer):
   * a second caller waits for the running pass, then makes its own. */
  private async deliverHookCalls(now: number): Promise<void> {
    while (this.hookPass) await this.hookPass;
    const pass = this.deliverHookCallsPass(Math.max(now, Date.now())).finally(() => {
      this.hookPass = undefined;
    });
    this.hookPass = pass;
    await pass;
  }

  private hookPass?: Promise<void>;

  private async deliverHookCallsPass(now: number): Promise<void> {
    const sql = this.hookSql();
    this.pruneHookCalls(sql, now);
    this.finishHookCalls(sql, "received_at < ?", [now - HOOK_RETENTION_MS], false, "Not handed to the Cloud computer in time", now);
    sql.exec("DELETE FROM hook_wakes WHERE at < ?", now - 86_400_000);
    if (!hooksOn(this.env)) {
      // Switched off (perhaps because a URL is abused): nothing more is
      // handed over and no computer is started; waiting bodies go.
      this.finishHookCalls(sql, "1 = 1", [], false, "Outside calls were switched off", now);
      this.acct.nextHookAt = this.nextHookLook(sql, now);
      return;
    }
    const due = [
      ...sql.exec(
        `SELECT id, hook_id, computer_id, attempts, body, headers FROM hook_calls
         WHERE state = 'waiting' AND next_at <= ? ORDER BY received_at LIMIT ?`,
        now,
        MAX_WAITING_CALLS
      )
    ].map(
      (r): HookCallRow => ({
        id: r.id as string,
        hookId: r.hook_id as string,
        computerId: r.computer_id as string,
        attempts: r.attempts as number,
        body: new Uint8Array((r.body as ArrayBuffer | null) ?? new ArrayBuffer(0)),
        headers: JSON.parse((r.headers as string | null) ?? "[]") as [string, string][]
      })
    );
    for (const call of due) {
      const c = this.computers.get(call.computerId);
      if (!c) {
        this.finishHookCalls(sql, "id = ?", [call.id], false, "The Cloud computer was deleted", now);
        continue;
      }
      if (c.state === "stopped") {
        const why = await this.hookWakeRefusal(c, sql, now);
        // That awaited: it may be starting already, or gone.
        if (this.computers.get(c.id) !== c || (c.state as ComputerRecord["state"]) !== "stopped") continue;
        if (why) this.finishHookCalls(sql, "id = ?", [call.id], false, why, now);
        else await this.wakeForHook(c, sql, now);
        continue;
      }
      if (c.state === "error" || c.state === "deleting") {
        this.finishHookCalls(sql, "id = ?", [call.id], false, "The Cloud computer isn't running", now);
        continue;
      }
      // Starting, updating, stopping: it waits.
      if (c.state !== "ready") continue;
      const result = await this.handOverHookCall(c, call);
      if (result.final) {
        this.finishHookCalls(sql, "id = ?", [call.id], result.ok, result.outcome, Date.now());
        if (result.outcome === OUTCOME_NO_HOOK) {
          // The engine dropped the hook with its automation (deleted, or
          // saved without the webhook) and never gives that id out again:
          // forget it here too, with what else waits for it, so the URL no
          // longer starts a stopped computer. The next call is
          // `unknown_hook`, which unbinds it from CloudIndex.
          const bound = [...sql.exec("SELECT 1 FROM hooks WHERE hook_id = ? AND computer_id = ?", call.hookId, c.id)].length > 0;
          if (bound) {
            sql.exec("DELETE FROM hooks WHERE hook_id = ?", call.hookId);
            this.finishHookCalls(sql, "hook_id = ?", [call.hookId], false, OUTCOME_NO_HOOK, Date.now());
          }
        }
        continue;
      }
      const attempts = call.attempts + 1;
      console.warn("cloud webhook hand-over failed", c.id, call.id, attempts, result.why);
      if (attempts >= MAX_DELIVERY_ATTEMPTS) {
        this.finishHookCalls(sql, "id = ?", [call.id], false, "Couldn't reach Halterio on the Cloud computer", Date.now());
        continue;
      }
      sql.exec(
        "UPDATE hook_calls SET attempts = ?, next_at = ? WHERE id = ? AND state = 'waiting'",
        attempts,
        Date.now() + retryDelay(attempts),
        call.id
      );
    }
    this.acct.nextHookAt = this.nextHookLook(sql, Date.now());
  }

  /** Forget finished calls' records after the retention. */
  private pruneHookCalls(sql: SqlStorage, now: number): void {
    sql.exec("DELETE FROM hook_calls WHERE state != 'waiting' AND done_at < ?", now - HOOK_RETENTION_MS);
  }

  /** When the alarm next looks at outside calls: a running computer's calls
   * when they are due, the others after a while (its `ready` brings that
   * forward), and the oldest finished record when it is to be forgotten. */
  private nextHookLook(sql: SqlStorage, now: number): number | undefined {
    let next: number | undefined;
    const at = (t: number) => {
      next = next === undefined ? t : Math.min(next, t);
    };
    for (const r of sql.exec("SELECT computer_id, next_at FROM hook_calls WHERE state = 'waiting'")) {
      const c = this.computers.get(r.computer_id as string);
      at(c?.state === "ready" ? (r.next_at as number) : now + WAITING_RECHECK_MS);
    }
    const oldest = [...sql.exec("SELECT MIN(done_at) AS t FROM hook_calls WHERE state != 'waiting'")][0]?.t;
    if (typeof oldest === "number") at(oldest + HOOK_RETENTION_MS);
    return next;
  }

  // ── the Halterio bot (bot/bot-book.ts, docs/design/halterio-bot.md §11) ────

  botSettings(owner: BotOwner): BotResult<BotSettingsView> {
    return this.bot.settings(owner);
  }

  botSetTarget(owner: BotOwner, target: string): Promise<BotResult<BotSettingsView>> {
    return this.bot.setTarget(owner, target);
  }

  botPrepare(owner: BotOwner, conversation: string): Promise<BotResult<{ label: string }>> {
    return this.bot.prepare(owner, conversation);
  }

  botIntake(owner: BotOwner, taskId: string, input: TaskInput, edgeUrl: string): Promise<BotResult<{ taskId: string; kind: "new" | "followUp" }>> {
    return this.bot.intake(owner, taskId, input, edgeUrl);
  }

  botTasks(owner: BotOwner): BotResult<{ tasks: BotTaskView[] }> {
    return this.bot.list(owner);
  }

  botPending(owner: BotOwner, deviceId: string): BotResult<{ tasks: BotTask[] }> {
    return this.bot.pending(owner, deviceId);
  }

  botAck(taskId: string, token: string | undefined, verdict: string): Promise<BotResult<{ state: TaskState }>> {
    return this.bot.ack(taskId, token, verdict);
  }

  botEvent(taskId: string, token: string, event: BotEvent): Promise<BotResult<{ duplicate: boolean }>> {
    return this.bot.event(taskId, token, event);
  }

  // ── a Cloud computer's vault identity (API keys only) ─────────────────────

  private computerByVaultDevice(deviceId: string): ComputerRecord | undefined {
    for (const c of this.computers.values()) if (c.vault?.deviceId === deviceId) return c;
    return undefined;
  }

  /**
   * A one-time vault enrollment for `c` when it needs one (computers.ts,
   * `ComputerVault`): `{orgId}.{userId}.{vaultDeviceId}.{code}`, of which
   * the record keeps the code's hash. None while Cloud is off (no logical
   * device to enroll under) or no vault is bound.
   */
  private async computerVaultCode(c: ComputerRecord): Promise<string | undefined> {
    const { orgId, userId, deviceId: parentId } = this.acct;
    if (!this.env.VAULT || this.acct.state !== "ready" || !orgId || !userId || !c.edgeUrl) return undefined;
    if (!needsVaultEnrollment(c, parentId)) return undefined;
    // An identity under an earlier Cloud was revoked with it: a new device.
    const deviceId = c.vault && c.vault.key === undefined && c.vault.parentId === parentId ? c.vault.deviceId : newCloudDeviceId();
    const code = randomCode();
    c.vault = { deviceId, parentId: parentId!, enrollHash: await sha256B64url(code), enrollUntil: Date.now() + ENROLL_CODE_TTL_MS };
    return `${orgId}.${userId}.${deviceId}.${code}`;
  }

  /** `/runner/enroll` for a Cloud computer's vault device: the key its
   * engine made, under the account's logical Cloud device. */
  private async enrollComputerVault(c: ComputerRecord, req: EnrollRequest): Promise<CloudResult<{ ok: true }>> {
    const v = c.vault;
    if (!v || c.state === "deleting" || !this.matches(req) || !this.env.VAULT) {
      return fail(404, "unknown_device", "Unknown Cloud device.");
    }
    if (!parseEd25519PublicKey(req.publicKey)) {
      return fail(400, "bad_request", "publicKey must be a raw 32-byte Ed25519 key, base64url.");
    }
    const okReply = { ok: true as const, value: { ok: true as const } };
    if (!v.enrollHash) {
      return v.key === req.publicKey ? okReply : fail(409, "code_used", "Enrollment code already used.");
    }
    const hash = await sha256B64url(req.code);
    if (!constantTimeEqual(hash, v.enrollHash)) {
      return v.key === req.publicKey ? okReply : fail(403, "bad_code", "Invalid enrollment code.");
    }
    if (codeEnded(v.enrollUntil)) return fail(403, "code_expired", "The enrollment code has expired. Start the computer again.");
    try {
      const res = await this.env.VAULT.enrollDevice(
        { userId: req.userId, orgId: req.orgId, kind: "user" },
        { deviceId: v.deviceId, kind: "cloud", publicKey: req.publicKey, parentId: v.parentId }
      );
      if (!res.ok) {
        return fail(res.status >= 500 ? 503 : 502, `vault_${res.error}`, `Vault enrollment failed: ${res.message}`);
      }
    } catch (e) {
      console.warn("cloud computer enroll: vault unreachable", String(e));
      return fail(503, "vault_unavailable", "The credential vault is unavailable; retry.");
    }
    if (this.computers.get(c.id) !== c || c.vault !== v || v.enrollHash !== hash) {
      return v.key === req.publicKey ? okReply : fail(409, "code_used", "Enrollment code already used.");
    }
    v.key = req.publicKey;
    v.enrollHash = undefined;
    v.enrolledAt = Date.now();
    v.lastTokenTs = undefined;
    this.computerLedger("update", c, { detail: "vault enrolled" });
    await this.saveComputer(c);
    return okReply;
  }

  /** EC-4: the id and key a machine reports at its first pairing aren't
   * another device's: no directory entry (but its own Cloud entry) has the
   * id or the key, no other Cloud computer here has them, and the registry
   * has no device row by that id. Unreadable lists count as taken. */
  private async firstReportIsFree(caller: CloudCaller, c: ComputerRecord, deviceId: string, hostKey: string): Promise<boolean> {
    for (const other of this.computers.values()) {
      if (other !== c && (other.deviceId === deviceId || other.hostKey === hostKey)) return false;
    }
    const listing = await directoryListing(this.env, caller.userId);
    if (!listing) return false;
    const clash = listing.devices.find(
      (d) => (d.deviceId === deviceId || d.publicKey === hostKey) && !(d.kind === "cloud" && d.deviceId === deviceId && d.publicKey === hostKey)
    );
    if (clash) return false;
    return (await registryListsDevice(this.env, caller.userId, caller.orgId, deviceId)) === false;
  }

  /** The computer's directory entry, with its public URL as its address
   * (phones dial it first). Unchanged, it is a no-op at the directory. */
  private async publishComputerEntry(userId: string, orgId: string | undefined, c: ComputerRecord): Promise<void> {
    if (!c.deviceId || !c.hostKey) return;
    await publishCloudComputer(this.env, userId, orgId, {
      deviceId: c.deviceId,
      name: c.name,
      publicKey: c.hostKey,
      addresses: c.address ? [c.address] : []
    }).catch((e) => console.warn("cloud computer: directory publish threw", c.id, String(e)));
  }

  /** `/runner/token` for a Cloud computer's vault device: a token that may
   * only ask the vault for its own grants (runner-policy.ts), or, with
   * `scope: "link"`, one that may only read the account device directory
   * and host the computer's own device room. A link token is minted for the
   * computer's Direct Link id as pinned at its first pairing (D-06), never
   * for one the machine names. */
  private async computerVaultToken(c: ComputerRecord, req: TokenRequest): Promise<CloudResult<RunnerToken>> {
    const v = c.vault;
    const key = v?.key;
    if (!v || !key || c.state === "deleting" || !this.matches(req)) {
      return fail(403, "revoked", "This Cloud device is not enrolled.");
    }
    if ((req.scope === "link" || req.scope === "sandbox") && !c.deviceId) {
      return fail(409, "not_paired", "This Cloud computer hasn't reported its Direct Link identity yet.");
    }
    const now = Date.now();
    const pre = tokenTimestampCheck(req.ts, v.lastTokenTs, now);
    if (pre !== "ok") return fail(401, pre, pre === "stale" ? "Timestamp outside ±120 s." : "Timestamp replayed.");
    if (!(await verifyEd25519(key, runnerTokenMessage(req.orgId, req.userId, req.deviceId, req.ts), req.sig))) {
      return fail(401, "bad_signature", "Bad signature.");
    }
    if (this.computers.get(c.id) !== c || c.vault !== v || v.key !== key) {
      return fail(403, "revoked", "This Cloud device is not enrolled.");
    }
    if (tokenTimestampCheck(req.ts, v.lastTokenTs, now) !== "ok") return fail(401, "replay", "Timestamp replayed.");
    v.lastTokenTs = req.ts;
    await this.saveComputer(c);
    // Its engine starts its link: its entry gets the address it has now
    // (computers paired before entries carried one included).
    if (req.scope === "link") await this.publishComputerEntry(req.userId, req.orgId, c);
    // `sandbox` (sandbox-routes.ts): the Cloud sandboxes this computer hosts,
    // under the same pinned id.
    const token = await mintRunnerToken(
      this.env,
      (req.scope === "link" || req.scope === "sandbox") && c.deviceId
        ? { userId: req.userId, orgId: req.orgId, deviceId: c.deviceId, accountDeviceId: v.parentId, scope: req.scope }
        : { userId: req.userId, orgId: req.orgId, deviceId: v.deviceId, accountDeviceId: v.parentId, scope: "vault" },
      now
    );
    return token ? { ok: true, value: token } : fail(503, "unavailable", "Runner tokens are not configured.");
  }

  /** End a computer's API key access (it is being deleted). Best effort: a
   * vault that can't be reached leaves the device enrolled under a parent
   * the next Cloud turn-off revokes, and its key gone with the machine. */
  private async revokeComputerVault(caller: CloudCaller, c: ComputerRecord): Promise<void> {
    const v = c.vault;
    if (!v) return;
    c.vault = undefined;
    await this.saveComputer(c);
    if (!v.key || !this.env.VAULT) return;
    try {
      const res = await this.env.VAULT.revokeDevice({ userId: caller.userId, orgId: caller.orgId, kind: "user" }, v.deviceId);
      if (!res.ok && res.error !== "not_found" && res.error !== "device_unknown") {
        console.warn("cloud computer delete: vault revoke failed", v.deviceId, res.error, res.message);
      }
    } catch (e) {
      console.warn("cloud computer delete: vault revoke threw", v.deviceId, String(e));
    }
  }

  /** Whether the machine's engine is busy with a turn (`halterio idle`).
   * An engine that can't say (too old, or not answering) isn't. */
  private async computerBusy(c: ComputerRecord): Promise<boolean> {
    const provider = this.connections.provider(c);
    return provider !== undefined && c.sandboxId !== undefined && (await this.engineIdle(provider, c)).kind === "busy";
  }

  private currentComputer(id: string, generation: number): ComputerRecord | undefined {
    const c = this.computers.get(id);
    return c && c.generation === generation ? c : undefined;
  }

  async wfComputerSandboxCreated(
    id: string,
    generation: number,
    provider: string,
    sandboxId: string,
    _type: string,
    createdAt: number,
    retentionDays?: number | null
  ): Promise<boolean> {
    const c = this.currentComputer(id, generation);
    if (!c) return false;
    this.recordComputer(c, provider, sandboxId, createdAt);
    c.retentionDays = retentionDays;
    await this.saveComputer(c);
    await this.saveAccount();
    await this.creates.end(recordCreateKey(id, generation));
    return true;
  }

  private recordComputer(c: ComputerRecord, provider: string, sandboxId: string, createdAt: number): void {
    c.provider = provider;
    c.sandboxId = sandboxId;
    recordSandbox(this.sql(), { provider, sandboxId, type: c.machine, createdAt, chatId: c.id });
    this.computerLedger("create", c, { type: c.machine });
    this.register([{ provider, sandboxId }]);
  }

  /** Running again after a create, start or update. `installed`: what the
   * installer reported (absent from a workflow started before HC13). */
  async wfComputerReady(id: string, generation: number, address?: string, installed?: InstallReport): Promise<boolean> {
    const c = this.currentComputer(id, generation);
    if (!c) return false;
    if (c.state === "provisioning" || c.state === "starting" || c.state === "updating") {
      const report = installed && typeof installed === "object" ? installed : {};
      if (report.version && report.version !== c.version) {
        this.computerLedger("update", c, { detail: `${c.version ?? "unknown"} -> ${report.version}` });
        c.version = report.version;
      }
      if (report.deferred) this.computerLedger("update", c, { detail: `deferred: ${report.deferred}` });
      if (report.failed) this.computerLedger("update", c, { detail: `install failed: ${report.failed}` });
      c.state = "ready";
      accountedFor(c);
      c.stoppedAt = undefined;
      if (address) c.address = address;
      c.idleCheckAt = this.computerCheckAt(Date.now());
      c.lastActiveAt = Date.now();
      c.ttlExtendedAt = Date.now();
      // Outside calls waiting for it: hand them over now.
      if (this.acct.nextHookAt !== undefined && this.hookCallsWaiting()) this.acct.nextHookAt = Date.now();
      if (this.acct.nextBotAt !== undefined && this.bot.waiting()) this.acct.nextBotAt = Date.now();
      this.computerLedger("ready", c);
      await this.saveComputer(c);
      await this.saveAccount();
    }
    return true;
  }

  /** An idle stop the engine declined (a turn started meanwhile), or, with
   * `silent`, one put off because nobody could ask it. */
  async wfComputerStopDeclined(id: string, generation: number, silent = false): Promise<boolean> {
    const c = this.currentComputer(id, generation);
    if (!c || c.state !== "stopping") return false;
    const now = Date.now();
    c.state = "ready";
    if (silent) {
      cleared(c);
      c.silentSince ??= now;
    } else {
      accountedFor(c);
      c.lastActiveAt = now;
    }
    c.idleCheckAt = this.computerCheckAt(now);
    this.computerLedger("ready", c, { detail: silent ? "idle stop put off: its engine couldn't be asked" : "idle stop declined: busy" });
    await this.saveComputer(c);
    await this.saveAccount();
    return true;
  }

  async wfComputerStopped(id: string, generation: number): Promise<boolean> {
    const c = this.currentComputer(id, generation);
    if (!c || c.state !== "stopping") return false;
    this.markComputerStopped(c);
    this.computerLedger("stop", c);
    await this.saveComputer(c);
    await this.saveAccount();
    return true;
  }

  async wfComputerDeleted(id: string, generation: number, ref: SandboxRef, operationId?: string): Promise<boolean> {
    const c = this.currentComputer(id, generation);
    if (!c) return false;
    markSandboxDeleted(this.sql(), ref, Date.now());
    this.computerLedger("delete", c, operationId ? { detail: `operation ${operationId}` } : {});
    await this.finishComputerDelete(c);
    return true;
  }

  private async finishComputerDelete(c: ComputerRecord): Promise<void> {
    if (c.deviceId && c.hostKey && this.acct.userId) {
      await revokeCloudComputer(this.env, this.acct.userId, this.acct.orgId, c.deviceId).catch((e) =>
        console.warn("cloud computer: directory revoke threw", c.id, String(e))
      );
    }
    await this.dropComputer(c);
    this.register();
    await this.saveAccount();
  }

  /** Only the record is left to remove: its access ends, and the Cloud
   * sandboxes it hosted go with it. */
  private async forgetComputer(c: ComputerRecord, why: string): Promise<void> {
    if (this.computers.get(c.id) !== c) return;
    c.state = "deleting";
    c.generation++; // a workflow still at work on it reports to nobody
    this.computerLedger("delete", c, { detail: why });
    await this.revokeComputerVault(this.owner(), c);
    await this.sandboxBook.dropHost(c.deviceId);
    await this.finishComputerDelete(c);
  }

  async wfComputerFailed(id: string, generation: number, message: string): Promise<boolean> {
    await this.creates.over(recordCreateKey(id, generation));
    const c = this.currentComputer(id, generation);
    if (!c) return false;
    await this.failComputer(c, c.workflow?.action ?? "create", 500, "failed", message);
    await this.connections.doubt(c.connectionId);
    return true;
  }

  // ── Cloud sandboxes (sandbox-book.ts; routes in sandbox-routes.ts) ───────

  cloudSandboxes(caller: SandboxCaller): Promise<BookResult<SandboxesView>> {
    return this.sandboxBook.list(caller);
  }

  createCloudSandbox(caller: SandboxCaller, req: CreateSandboxRequest, releasesUrl: string): Promise<BookResult<SandboxView>> {
    return this.sandboxBook.create(caller, req, releasesUrl);
  }

  cloudSandboxAction(
    caller: SandboxCaller,
    id: string,
    action: "start" | "stop" | "delete",
    releasesUrl?: string
  ): Promise<BookResult<SandboxView | undefined>> {
    return this.sandboxBook.act(caller, id, action, releasesUrl);
  }

  resizeCloudSandbox(
    caller: SandboxCaller,
    id: string,
    ask: { needs?: SandboxNeeds; machine?: SandboxMachine },
    releasesUrl: string
  ): Promise<BookResult<SandboxView & { readonly fresh: boolean }>> {
    return this.sandboxBook.resize(caller, id, ask, releasesUrl);
  }

  pairCloudSandbox(caller: SandboxCaller, id: string, deviceId: string): Promise<BookResult<SandboxPairing>> {
    return this.sandboxBook.pair(caller, id, deviceId);
  }

  cloudSandboxActivity(caller: SandboxCaller, id: string, report: ActivityReport): Promise<BookResult<null>> {
    return this.sandboxBook.activity(caller, id, report);
  }

  cloudSandboxPort(caller: SandboxCaller, id: string, port: number): Promise<BookResult<SandboxPort & { readonly public: true }>> {
    return this.sandboxBook.port(caller, id, port);
  }

  screenCloudSandbox(caller: SandboxCaller, id: string, view: ScreenView, theme: ScreenTheme): Promise<BookResult<ComputerScreen>> {
    return this.sandboxBook.screen(caller, id, view, theme);
  }

  wfCloudSandboxCreated(
    id: string,
    generation: number,
    provider: string,
    sandboxId: string,
    _type: string,
    createdAt: number,
    retentionDays?: number | null
  ): Promise<boolean> {
    return this.sandboxBook.wfCreated(id, generation, provider, sandboxId, createdAt, retentionDays);
  }

  wfCloudSandboxReady(id: string, generation: number, address?: string, installed?: InstallReport): Promise<boolean> {
    return this.sandboxBook.wfReady(id, generation, address, installed);
  }

  wfCloudSandboxStopped(id: string, generation: number): Promise<boolean> {
    return this.sandboxBook.wfStopped(id, generation);
  }

  wfCloudSandboxReplacing(id: string, generation: number): Promise<boolean> {
    return this.sandboxBook.wfReplacing(id, generation);
  }

  wfCloudSandboxDeleted(id: string, generation: number, ref: SandboxRef, operationId?: string, replaced?: boolean): Promise<boolean> {
    return this.sandboxBook.wfDeleted(id, generation, ref, operationId, replaced);
  }

  wfCloudSandboxFailed(id: string, generation: number, message: string): Promise<boolean> {
    return this.sandboxBook.wfFailed(id, generation, message);
  }

  // ── cloud providers (connections.ts; routes in provider-routes.ts) ────────

  /** `GET /cloud/{org}/providers`. */
  async cloudProviders(caller: CloudCaller): Promise<CloudResult<CloudProvidersView>> {
    if (this.acct.orgId !== undefined && !this.matches(caller)) return fail(403, "forbidden", "Not your Cloud.");
    return { ok: true, value: await this.connections.view() };
  }

  /** Whether this person may connect an account at `provider`: one this
   * server withdrew still can be by those who use it. */
  async mayConnectProvider(caller: CloudCaller, provider: string): Promise<boolean> {
    return this.matches(caller) && this.connections.offers(provider);
  }

  /** `PUT /cloud/{org}/providers/{provider}`. */
  async connectProviderKey(caller: CloudCaller, provider: string, key: string): Promise<CloudResult<CloudProvidersView>> {
    return this.changeProviders(caller, () => this.connections.connectKey(provider, key));
  }

  /** The end of a browser sign-in: `credentialId` is the vault's candidate. */
  async connectProviderBrowser(
    caller: CloudCaller,
    provider: string,
    credentialId: string,
    missing: readonly string[]
  ): Promise<CloudResult<CloudProvidersView>> {
    return this.changeProviders(caller, () => this.connections.connectBrowser(provider, credentialId, missing));
  }

  /** `POST /cloud/{org}/providers/default`. */
  async setDefaultProvider(caller: CloudCaller, use: ProviderUse, connectionId: string): Promise<CloudResult<CloudProvidersView>> {
    return this.changeProviders(caller, () => this.connections.setDefault(use, connectionId));
  }

  /** `DELETE /cloud/{org}/providers/{provider}`. */
  async disconnectProvider(caller: CloudCaller, provider: string, forget: boolean): Promise<CloudResult<CloudProvidersView>> {
    return this.changeProviders(caller, () => this.connections.disconnect(provider, forget));
  }

  private async changeProviders(caller: CloudCaller, change: () => Promise<ConnectionResult<null>>): Promise<CloudResult<CloudProvidersView>> {
    if (!this.bind(caller)) return fail(403, "forbidden", "Not your Cloud.");
    await this.saveAccount();
    const changed = await change();
    if (!changed.ok) return changed;
    this.register();
    // Machines that were out of reach may be due their idle stop, and what
    // failed for that is worth another try now.
    const now = Date.now();
    const hurry = (record: Stray & { deleteRetryAt?: number }) => {
      if (record.stopRetryAt !== undefined) record.stopRetryAt = Math.min(record.stopRetryAt, now);
      if (record.deleteRetryAt !== undefined) record.deleteRetryAt = Math.min(record.deleteRetryAt, now);
    };
    for (const s of this.sessions.values()) {
      if (!this.connections.tendable(machineOf(s))) continue;
      hurry(s);
      if (s.state === "ready") s.idleCheckAt = Math.min(s.idleCheckAt ?? Infinity, now + (this.idleMs() ?? 0));
    }
    for (const c of this.computers.values()) {
      if (!this.connections.tendable(c)) continue;
      hurry(c);
      if (c.state === "ready") c.idleCheckAt = this.computerIdleMs() === null ? undefined : Math.min(c.idleCheckAt ?? now, this.computerCheckAt(now)!);
    }
    this.sandboxBook.hurry(now);
    this.creates.hurry(now);
    await this.armAlarm();
    return { ok: true, value: await this.connections.view() };
  }

  /** A workflow's provider no longer takes the connection's credential. */
  async wfProviderRejected(connectionId: string): Promise<void> {
    await this.connections.rejected(connectionId);
  }

  // ── workflow reports (workflows.ts) ───────────────────────────────────────

  private current(chatId: string, generation: number): SessionRecord | undefined {
    const s = this.sessions.get(chatId);
    return s && s.generation === generation ? s : undefined;
  }

  /** A create is over: no machine is left that a record doesn't name. */
  async wfCreateEnded(key: string): Promise<void> {
    await this.creates.end(key);
  }

  /** A create is over, and there may be a machine (`sandboxId`: there is)
   * nobody names. */
  async wfCreateLost(key: string, sandboxId?: string): Promise<void> {
    await this.creates.lose(key, sandboxId);
  }

  /** Whether any session holds `sandboxId` (a superseded provision keeps
   * its sandbox only if one does). */
  async wfSandboxAdopted(sandboxId: string): Promise<boolean> {
    return [...this.sessions.values()].some((s) => s.sandboxId === sandboxId);
  }

  async wfSandboxCreated(
    chatId: string,
    generation: number,
    provider: string,
    sandboxId: string,
    type: string,
    createdAt: number
  ): Promise<boolean> {
    const s = this.current(chatId, generation);
    if (!s) return false;
    this.recordSession(s, provider, sandboxId, type, createdAt);
    await this.saveSession(s);
    await this.saveAccount();
    await this.creates.end(sessionCreateKey(s.deviceId, generation));
    return true;
  }

  private recordSession(s: SessionRecord, provider: string, sandboxId: string, type: string, createdAt: number): void {
    s.provider = provider;
    s.sandboxId = sandboxId;
    recordSandbox(this.sql(), { provider, sandboxId, type, createdAt, chatId: s.chatId });
    this.ledger("create", s, { type });
    this.register([{ provider, sandboxId }]);
  }

  wfEnrolled(chatId: string, generation: number): boolean {
    return Boolean(this.current(chatId, generation)?.runnerKey);
  }

  wfOnline(chatId: string, generation: number): boolean {
    const s = this.current(chatId, generation);
    return Boolean(s) && !s!.awaitingOnline;
  }

  async wfReady(chatId: string, generation: number): Promise<boolean> {
    const s = this.current(chatId, generation);
    if (!s) return false;
    if (s.state === "provisioning" || s.state === "starting") {
      this.markReady(s, Date.now());
      await this.saveSession(s);
      await this.saveAccount();
    }
    return true;
  }

  /**
   * SleepWorkflow: the engine declined the sleep (a turn in flight or a
   * message waiting) before anything stopped. The machine stays up; idle
   * sleep tries again a full idle window later.
   */
  async wfSleepDeclined(chatId: string, generation: number, why: string): Promise<boolean> {
    const s = this.current(chatId, generation);
    if (!s || s.state !== "stopping") return false;
    const now = Date.now();
    s.state = "ready";
    s.pendingWake = false;
    s.lastActiveAt = now;
    s.idleCheckAt = sessionCheckAt(s, this.idleMs());
    console.info("cloud sleep declined by the engine", chatId, why);
    await this.saveSession(s);
    await this.saveAccount();
    return true;
  }

  async wfStopped(chatId: string, generation: number): Promise<boolean> {
    const s = this.current(chatId, generation);
    if (!s || s.state !== "stopping") return false;
    this.markSleeping(s);
    this.ledger("stop", s);
    // Asleep first, persisted: a wake that's refused (by its provider, or
    // at the person's maximum) must leave a sleeping session, never one stuck stopping.
    const wake = s.pendingWake;
    s.pendingWake = false;
    await this.saveSession(s);
    if (wake) {
      await this.wakeForMessage(s);
      return true;
    }
    await this.saveAccount();
    return true;
  }

  private markSleeping(s: SessionRecord): void {
    s.state = "sleeping";
    s.awakeSince = undefined;
    s.activeRuns = 0;
    s.clients = 0;
    s.idleCheckAt = undefined;
    s.error = undefined;
    s.failedAction = undefined;
  }

  async wfDeleted(chatId: string, generation: number, ref: SandboxRef, operationId?: string): Promise<boolean> {
    const s = this.current(chatId, generation);
    if (!s) return false;
    markSandboxDeleted(this.sql(), ref, Date.now());
    this.ledger("delete", s, { ...ref, ...(operationId ? { detail: `operation ${operationId}` } : {}) });
    await this.finishSessionDelete(s);
    return true;
  }

  async wfDeleteFailed(chatId: string, generation: number, message: string): Promise<boolean> {
    const s = this.current(chatId, generation);
    if (!s) return false;
    s.state = "error";
    this.noteDeleteFailure(s);
    s.error = message;
    s.failedAction = "delete";
    this.ledger("error", s, { detail: message });
    await this.saveSession(s);
    return true;
  }

  async wfFailed(chatId: string, generation: number, message: string): Promise<boolean> {
    const known = this.sessions.get(chatId);
    if (known) await this.creates.over(sessionCreateKey(known.deviceId, generation));
    const s = this.current(chatId, generation);
    if (!s) return false;
    const kind = s.workflow?.kind;
    if (kind === "delete") this.noteDeleteFailure(s);
    s.state = "error";
    s.error = message;
    s.failedAction = kind ? ACTION_OF[kind] : undefined;
    s.awaitingOnline = false;
    this.noteStray(s);
    this.ledger("error", s, { detail: message });
    await this.saveSession(s);
    await this.connections.doubt(s.connectionId);
    return true;
  }
}
