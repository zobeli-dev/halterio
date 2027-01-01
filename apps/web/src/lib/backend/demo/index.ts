// DemoBackend: the whole contract over scripted data, for `?demo=1`, screenshots and UI
// tests. Nothing here touches the network. Surface APIs (backend.ts `SurfaceApis`) are in
// apis/, one file each, built from `DemoApiDeps`.
//
// Time: `speed` scales every scripted delay (`?demoSpeed=2` is twice as fast). At speed 0
// nothing moves on its own: the working sessions hold their frame for screenshots, and a
// message you send gets its whole scripted reply at once.
//
// The demo host writes its transcripts through the real reducer (`applyTranscriptUpdate`)
// as reset and delta frames, so the UI sees exactly the frame shapes a live host sends.

import {
  applyTranscriptUpdate,
  EMPTY_TRANSCRIPT,
  pendingInput,
  utf8Length,
  withOptimisticEntries,
  type Transcript,
} from "../../model/transcript";
import type {
  ChangeRequestDetail,
  Chat,
  ChatConfig,
  CheckoutChangeRequestStatus,
  CheckoutDiff,
  CheckoutDiffStat,
  CloudComputers,
  HarnessId,
  MessagePart,
  Model,
  QueuedMessage,
  SecretRequest,
  Session,
  SessionMessageEntry,
  Space,
  TranscriptUpdate,
} from "../../model/types";
import {
  buildWorkspace,
  isCloudDevice,
  steersMidTurn,
  withAttachments,
  type DevicePresence,
  type SendState,
  type WorkspaceSnapshot,
} from "../../model/view";
import { constantStore, createStore, derive, type ReadableStore, type Store } from "../../store";
import {
  ACTION,
  BackendError,
  type AuthState,
  type Backend,
  type CloudApi,
  type ConnectionState,
  type DeviceCatalog,
  type ImageUpload,
  type Loadable,
  type MessageInput,
  type NewSessionInput,
  type PendingQuestion,
  type PendingSend,
  type QueueState,
  type SessionActivity,
  type SessionHandle,
  type TranscriptState,
} from "../backend";
import {
  AUDIT_PR,
  BOX,
  CLOUD,
  DEMO_AGENTS,
  DEMO_COMMANDS,
  DEMO_FILES,
  DEMO_MODELS,
  DEMO_ORG,
  DEMO_REFS,
  DEMO_USER,
  MAC,
  S,
  demoChats,
  demoCloudComputers,
  demoDevices,
  demoGithubRepos,
  demoDiff,
  demoFolders,
  demoPullRequestDetail,
  demoPullRequests,
  demoQueue,
  demoRepos,
  demoSecretRequests,
  demoSessions,
  demoSkills,
  demoSpaces,
  demoHive,
  demoHiveThreads,
} from "./data";
import type { HiveBug, HiveThread } from "../../model/hive";
import type { HiveOutcome } from "../../model/hive-outcome";
import type { OwnTemplate } from "../../model/hive-own-templates";
import { demoOutcomes, demoTemplates, outcomeBugs, outcomeChats, outcomeEntries, outcomeSessions } from "./fixtures/hive-outcomes";
import { buildApis } from "../apis/build";
import { DEMO_LOCK_STATES, demoAccountLock, type DemoLockState } from "./account-lock";
import { DEMO_SANDBOX_STATES, demoSandboxWorld, type DemoSandboxSeed, type DemoSandboxState } from "./fixtures/sandboxes";
import { allSandboxes, type SessionSandbox } from "../../model/cloud-sandbox";
import * as DEMO_APIS from "./apis";
import type { DemoApiDeps } from "./apis/deps";
import { DEMO_FILE_TEXTS } from "./patch";
import { demoGit } from "./git";
import { DEMO_USE_STATES, demoUse, type DemoUseState } from "./use";
import { DEMO_PROVIDER_STATES, demoProviders, type DemoProviderState } from "./providers";
import { RELAY_STREAM, RELAY_STREAM_SHOWN, demoReply, demoSubagentTranscript, demoTranscripts } from "./transcripts";

/** A connection state the demo can be started in (`?demoConn=`). */
export type DemoConnection = "none" | "unreachable" | "reconnecting" | "offline";
/** A kind of call the demo can be told to fail (`?demoFail=send,create,…`). */
export type DemoFailure = "send" | "answer" | "create" | "mutate" | "diff" | "pr" | "cloud" | "catalog" | "github" | "clone";
/** The state the demo's Cloud computer starts in (`?demoCloud=`): asleep (its beat stopped), stopped, or just added and not paired yet. */
export type DemoCloudState = "asleep" | "stopped" | "new";
const DEMO_CONNECTIONS: readonly DemoConnection[] = ["none", "unreachable", "reconnecting", "offline"];
const DEMO_FAILURES: readonly DemoFailure[] = ["send", "answer", "create", "mutate", "diff", "pr", "cloud", "catalog", "github", "clone"];
const DEMO_CLOUD_STATES: readonly DemoCloudState[] = ["asleep", "stopped", "new"];

export interface DemoOptions {
  /** Scales scripted delays; 0 freezes. Default 1. */
  speed?: number;
  /**
   * Start in a connection state the demo otherwise never reaches:
   *   `none`          no computer is online (the list still loads; only Settle and Reopen work)
   *   `unreachable`   a computer is online but its link cannot be dialed
   *   `reconnecting`  the registry socket is down and redialing (everything else works)
   *   `offline`       the browser has no network
   */
  conn?: DemoConnection;
  /**
   * Calls that fail: `send` (the bubble reads "Not delivered"), `create` (a new session),
   * `mutate` (rename, snooze, pin, delete…), `diff`, `pr`, `catalog` (agents, models,
   * commands, files), `cloud` (a Cloud computer in `error`, and Cloud actions reject),
   * `github` (GitHub isn’t connected for Cloud) and `clone` (a new Cloud session's clone).
   */
  fail?: Iterable<DemoFailure | (string & {})>;
  /**
   * The Cloud computer starts `asleep` (paired, its beat stopped: woken), `stopped`, or
   * `new`: still being set up and not paired yet. A new session on it wakes or starts it
   * first, so the canvas's Cloud card shows.
   */
  cloud?: DemoCloudState;
  /**
   * Start signed in with no workspace chosen: `none` (a new account, no workspace yet) or
   * `several` (one to pick). Picking or creating one opens the demo's sessions.
   */
  workspace?: "none" | "several";
  /** The account lock's state (account-lock.ts): `pending`, `waiting` or `off`. Default: on, nobody waiting. */
  lock?: DemoLockState;
  /** Cloud sandboxes (fixtures/sandboxes.ts): `none`, or `busy` (the Cloud computer and a workstation, twelve agents, thirteen sandboxes, 8 awake, one session with three). */
  sandbox?: DemoSandboxSeed;
  /** The benchmark session's sandbox in one state (fixtures/sandboxes.ts `DEMO_SANDBOX_STATES`). */
  sandboxState?: DemoSandboxState;
  /** The connected cloud providers (providers.ts `DEMO_PROVIDER_STATES`). Default: Boat. */
  provider?: DemoProviderState;
  /** How agents use Cloud (use.ts `DEMO_USE_STATES`). Default: as many as they need. */
  use?: DemoUseState;
}

/** `?demoSpeed=`, `?demoConn=`, `?demoFail=a,b`, `?demoCloud=`, `?demoWorkspace=`, `?demoLock=`, `?demoProvider=`, `?demoUse=` → options. Unknown values are ignored. */
export function demoOptionsFromQuery(search: string): DemoOptions {
  const params = new URLSearchParams(search);
  const speed = Number(params.get("demoSpeed") ?? "1");
  const conn = params.get("demoConn");
  const cloud = params.get("demoCloud");
  const workspace = params.get("demoWorkspace");
  const lock = params.get("demoLock");
  const sandbox = params.get("demoSandbox");
  const sandboxState = params.get("demoSandboxState");
  const provider = params.get("demoProvider");
  const use = params.get("demoUse");
  // The demo's own kinds, and any a surface API's fixtures check (demo/apis/deps.ts).
  const fail = (params.get("demoFail") ?? "").split(",").filter((f) => (DEMO_FAILURES as readonly string[]).includes(f) || /^[a-z][A-Za-z]{1,31}$/.test(f));
  return {
    speed: Number.isFinite(speed) && speed >= 0 ? speed : 1,
    conn: (DEMO_CONNECTIONS as readonly string[]).includes(conn ?? "") ? (conn as DemoConnection) : undefined,
    fail,
    cloud: (DEMO_CLOUD_STATES as readonly string[]).includes(cloud ?? "") ? (cloud as DemoCloudState) : undefined,
    workspace: workspace === "none" || workspace === "several" ? workspace : undefined,
    lock: (DEMO_LOCK_STATES as readonly string[]).includes(lock ?? "") ? (lock as DemoLockState) : undefined,
    sandbox: sandbox === "none" || sandbox === "busy" ? sandbox : undefined,
    sandboxState: (DEMO_SANDBOX_STATES as readonly string[]).includes(sandboxState ?? "") ? (sandboxState as DemoSandboxState) : undefined,
    provider: (DEMO_PROVIDER_STATES as readonly string[]).includes(provider ?? "") ? (provider as DemoProviderState) : undefined,
    use: (DEMO_USE_STATES as readonly string[]).includes(use ?? "") ? (use as DemoUseState) : undefined,
  };
}

const RELAY_PATCH = `diff --git a/tests/common/mod.rs b/tests/common/mod.rs
index 4b1d2aa..9e0c3f1 100644
--- a/tests/common/mod.rs
+++ b/tests/common/mod.rs
@@ -38,10 +38,9 @@ pub struct TestRelay {

 pub async fn spawn_relay() -> TestRelay {
     let state = RelayState::default();
-    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
-    let port = listener.local_addr().unwrap().port();
-    drop(listener);
-    tokio::spawn(relay::serve_on(port, state.clone()));
-    tokio::time::sleep(Duration::from_millis(50)).await;
-    TestRelay { port, state }
+    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
+    let addr = listener.local_addr().unwrap();
+    tokio::spawn(relay::serve(listener, state.clone()));
+    state.ready().await;
+    TestRelay { port: addr.port(), state }
 }
`;

const FAIL_DETAIL: Record<DemoFailure, string> = {
  send: "The agent couldn’t start: its sign-in on this computer has expired.",
  answer: "The computer disconnected. Try again when it’s back.",
  create: "The folder for this project no longer exists on that computer.",
  mutate: "The change wasn’t saved.",
  diff: "Git isn’t available in this folder.",
  pr: "GitHub didn’t answer. Check that gh is signed in on that computer.",
  cloud: "Cloud is at capacity in this region. Try again in a few minutes.",
  catalog: "The agent’s command line didn’t answer.",
  github: "GitHub isn’t connected for Cloud.",
  clone: "Couldn’t clone the repository: the Halterio GitHub App isn’t installed on it. Install it on GitHub, then try again.",
};

interface RunToken {
  cancelled: boolean;
}

interface DemoSession {
  chatId: string;
  model: Transcript;
  pending: Map<string, { send: PendingSend; entry: SessionMessageEntry; input: MessageInput }>;
  transcript: Store<TranscriptState>;
  queueItems: QueuedMessage[];
  queue: Store<QueueState>;
  answering: Store<ReadonlySet<string>>;
  secrets: Store<readonly SecretRequest[]>;
  stopping: Store<boolean>;
  run?: RunToken;
  handle: SessionHandle;
}

/** The config as the chat row keeps it: `autoApprove` rides runs only, as on a live host. */
function rowConfig(config: ChatConfig): ChatConfig {
  const { autoApprove: _run, ...row } = config;
  return row;
}

const uuid = (): string =>
  typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `${Date.now().toString(16)}-${Math.random().toString(16).slice(2, 10)}`;

export function createDemoBackend(options: DemoOptions = {}): Backend {
  const speed = Math.max(0, options.speed ?? 1);
  const conn = options.conn;
  const fails = new Set<string>(options.fail ?? []);
  /** No engine carries calls: nothing is online, the link is down, or the browser is offline. */
  const noHome = conn === "none" || conn === "unreachable" || conn === "offline";
  /** The error every engine call gets while there is no home engine. */
  const unroutable = (action: string) => new BackendError(conn === "offline" ? "network" : "noComputer", action);
  /** Throw when the call cannot be carried, or when `?demoFail=` names its kind. */
  const check = (action: string, kind?: DemoFailure) => {
    if (noHome) throw unroutable(action);
    if (kind !== undefined && fails.has(kind)) throw new BackendError("rejected", action, { detail: FAIL_DETAIL[kind] });
  };
  const t0 = Date.now();
  const now = () => Date.now();

  // ── rows ──
  const seededCloud = options.cloud;
  const noProvider = options.provider === "none" || options.provider === "unoffered";
  /** The provider turns starts down: its Cloud computer is stopped, and stays so. */
  const cantStart = options.provider === "reconnect" || options.provider === "refused";
  /** Cloud sandboxes and what `?demoSandbox=busy` adds around them (fixtures/sandboxes.ts). */
  const sandboxWorld = demoSandboxWorld(t0, noProvider ? "none" : options.sandbox ?? "default", options.sandboxState ?? (cantStart ? "stopped" : undefined));
  // One that is new is not paired yet: the home engine does not list it as a device.
  const unpaired = seededCloud === "new" || noProvider;
  /** Nothing of the Cloud computer's while no cloud provider is connected. */
  const here = (row: { deviceId: string }) => !noProvider || row.deviceId !== CLOUD;
  const devices = [...demoDevices(t0).filter((d) => !unpaired || d.id !== CLOUD), ...sandboxWorld.devices];
  /** Device ids of the account's Cloud computers, as the live backend learns them from the Cloud list. */
  const cloudDeviceIds = new Set<string>([...(unpaired ? [] : [CLOUD]), ...sandboxWorld.devices.filter((d) => d.platform === "cloud").map((d) => d.id)]);
  const spaces = new Map<string, Space>([...demoSpaces(t0).filter(here), ...sandboxWorld.spaces].map((s) => [s.id, s]));
  const chats = new Map<string, Chat>([...demoChats(t0).filter(here), ...outcomeChats(t0), ...sandboxWorld.chats].map((c) => [c.id, c]));
  const sessionRows = new Map<string, Session>([...demoSessions(t0).filter(here), ...outcomeSessions(t0), ...sandboxWorld.sessions].map((s) => [s.chatId, s]));
  for (const id of cantStart ? [S.bench] : sandboxWorld.idle) {
    const row = sessionRows.get(id);
    if (row) sessionRows.set(id, { ...row, status: "idle", lastTurnOutcome: { status: "completed", finishedAt: t0 - 2 * 60_000 } } as Session);
  }
  /** Sessions' sandbox records (`cloud-sandbox:<chatId>` rows), by session. */
  const sandboxRecords = new Map<string, SessionSandbox>(sandboxWorld.records.map((r) => [r.sessionId, r]));
  const prLinks = demoPullRequests(t0);
  const snoozes = new Map<string, number>([[S.tokio, t0 + 20 * 3_600_000]]);
  let pinnedIds: string[] = [S.quickstart];
  /** The Hive's rows, by session. */
  const hiveRows = new Map<string, HiveBug>([...demoHive(t0), ...outcomeBugs(t0)].map((b) => [b.sessionId, b]));
  /** The bugs' outcomes (H20), by session, and the person's own templates (H18), by id. */
  const hiveOutcomes = new Map<string, HiveOutcome>(demoOutcomes(t0).map((o) => [o.sessionId, o]));
  const hiveTemplates = new Map<string, OwnTemplate>(demoTemplates(t0).map((t) => [t.id, t]));
  /** A bug's other conversations (H13), by session. */
  const hiveThreads = new Map<string, HiveThread>(demoHiveThreads(t0).map((t) => [t.sessionId, t]));
  const sends = new Map<string, SendState>();
  /** Cloud computers that are stopped, by device id. */
  const asleep = new Set<string>(seededCloud === "asleep" || seededCloud === "stopped" || cantStart ? [CLOUD] : []);
  /** Cloud computers being started. */
  const waking = new Set<string>();
  const fixtures = demoTranscripts(t0);
  Object.assign(fixtures.entries, outcomeEntries(t0));
  const queues = demoQueue(t0);

  /** Pending scripted delays: timer → settle. `dispose` settles them all as cancelled. */
  const timers = new Map<ReturnType<typeof setTimeout>, () => void>();
  let ticker: ReturnType<typeof setInterval> | undefined;
  let disposed = false;

  /** Scripted delay. Resolves false when the run was cancelled. At speed 0 it does not wait. */
  const sleep = (ms: number, token?: RunToken): Promise<boolean> =>
    new Promise((resolve) => {
      const done = () => resolve(!disposed && !token?.cancelled);
      if (speed === 0) {
        queueMicrotask(done);
        return;
      }
      const timer = setTimeout(() => {
        timers.delete(timer);
        done();
      }, ms / speed);
      timers.set(timer, done);
    });
  /** A short latency for one-shot calls, so loading states are visible in the demo. */
  const later = async <T>(value: T | (() => T), ms = 180): Promise<T> => {
    await sleep(ms);
    return typeof value === "function" ? (value as () => T)() : value;
  };

  // ── workspace ──
  /** Custom sections, in order. */
  let sections: { id: string; name: string; collapsed: boolean; sessionIds: string[] }[] = [];
  const deviceOnline = (deviceId: string): boolean => {
    if (conn === "none") return false;
    // `?demoSandbox=busy`'s workstation is online too.
    if (sandboxWorld.devices.some((d) => d.id === deviceId && d.platform !== "cloud")) return true;
    return deviceId === MAC || (isCloudDevice(deviceId) && devices.some((d) => d.id === deviceId) && !asleep.has(deviceId));
  };
  const presenceOf = (deviceId: string): DevicePresence =>
    deviceOnline(deviceId) ? "online" : isCloudDevice(deviceId) ? "asleep" : "offline";
  /** Start a stopped Cloud computer; false when the backend was disposed meanwhile. */
  const wake = async (deviceId: string, ms = 1400): Promise<boolean> => {
    if (!asleep.has(deviceId)) return true;
    waking.add(deviceId);
    setComputerByDevice(deviceId, { state: "starting" });
    republish();
    const ok = await sleep(ms);
    waking.delete(deviceId);
    asleep.delete(deviceId);
    setComputerByDevice(deviceId, { state: "ready" });
    rebuild();
    republish();
    return ok;
  };

  const build = (): WorkspaceSnapshot => {
    const at = now();
    // The demo hosts are alive: keep their live rows and presence fresh.
    for (const row of sessionRows.values()) {
      if (deviceOnline(row.deviceId) && (row.status === "working" || row.status === "awaitingInput")) row.updatedAt = at;
    }
    const presence = new Map<string, number>();
    for (const d of devices) if (deviceOnline(d.id)) presence.set(d.id, at);
    return buildWorkspace({
      devices,
      spaces: [...spaces.values()],
      chats: [...chats.values()],
      sessions: [...sessionRows.values()],
      presence,
      cloudDevices: cloudDeviceIds,
      snoozes,
      pullRequests: prLinks,
      sends,
      preferences: { pinsReady: true },
      pinnedIds,
      sections: demoSections(),
      hive: [...hiveRows.values()],
      hiveThreads: [...hiveThreads.values()],
      hiveOutcomes: [...hiveOutcomes.values()],
      hiveTemplates: [...hiveTemplates.values()],
      sandboxes: [...sandboxRecords.values()],
      now: at,
    });
  };
  function demoSections() {
    return sections.map((x) => ({ id: x.id, name: x.name, collapsed: x.collapsed, chatIds: [...x.sessionIds] }));
  }
  const workspace = createStore<WorkspaceSnapshot>(build());
  const rebuild = () => {
    if (!disposed) workspace.set(build());
  };

  const patchChat = (chatId: string, patch: Partial<Chat>) => {
    const chat = chats.get(chatId);
    if (chat) chats.set(chatId, { ...chat, ...patch });
  };
  const patchSession = (chatId: string, patch: Partial<Session>) => {
    const chat = chats.get(chatId);
    if (!chat) return;
    const row = sessionRows.get(chatId) ?? { chatId, deviceId: chat.deviceId, status: "idle" as const, updatedAt: now(), runningSubagents: 0 };
    sessionRows.set(chatId, { ...row, ...patch, updatedAt: now() });
  };
  const hostOnline = (chatId: string): boolean => {
    const device = chats.get(chatId)?.deviceId;
    return device !== undefined && deviceOnline(device);
  };
  const hostName = (chatId: string): string => {
    const device = chats.get(chatId)?.deviceId;
    return devices.find((d) => d.id === device)?.name ?? "That computer";
  };

  // ── transcripts ──
  const sessions = new Map<string, DemoSession>();

  const toState = (s: DemoSession): TranscriptState => ({
    // With no engine to ask, a session that was not loaded earlier in this tab cannot be read.
    phase: noHome ? "unavailable" : "ready",
    ...(noHome ? { error: unroutable(ACTION.loadTranscript) } : {}),
    entries: withOptimisticEntries(s.model.entries, [...s.pending.values()].map((p) => p.entry)),
    pendingSends: [...s.pending.values()].map((p) => p.send),
    historyPending: s.model.historyPending,
    hostOffline: noHome || !hostOnline(s.chatId),
    hostName: hostName(s.chatId),
    hostPresence: presenceOf(chats.get(s.chatId)?.deviceId ?? MAC),
    hostWaking: waking.has(chats.get(s.chatId)?.deviceId ?? ""),
    contextUsage: s.model.contextUsage,
    replayBaseline: s.model.replayBaseline,
  });
  const publish = (s: DemoSession) => s.transcript.set(toState(s));
  const republish = () => {
    for (const s of sessions.values()) publish(s);
  };

  const frame = (s: DemoSession, update: TranscriptUpdate) => {
    const result = applyTranscriptUpdate(s.model, update);
    if (!result.ok) throw new Error(`demo transcript desync: ${JSON.stringify(result.desync)}`);
    s.model = result.transcript;
    publish(s);
  };
  const usage = (s: DemoSession) => s.model.contextUsage;
  /** Insert or replace an entry, keeping its position when it exists. */
  const upsert = (s: DemoSession, entry: SessionMessageEntry) => {
    const list = s.model.entries;
    const at = list.findIndex((e) => e.id === entry.id);
    const before = at >= 0 ? list[at - 1] : list[list.length - 1];
    frame(s, {
      upsert: [{ after: before ? before.id : null, entry }],
      append: [],
      remove: [],
      count: at >= 0 ? list.length : list.length + 1,
      contextUsage: usage(s),
    });
  };
  const entryOf = (s: DemoSession, entryId: string) => s.model.entries.find((e) => e.id === entryId);
  const patchEntry = (s: DemoSession, entryId: string, fn: (e: SessionMessageEntry) => SessionMessageEntry) => {
    const entry = entryOf(s, entryId);
    if (entry) upsert(s, fn(entry));
  };
  const appendText = (s: DemoSession, entryId: string, partId: string, chunk: string) => {
    const part = entryOf(s, entryId)?.parts.find((p) => p.id === partId);
    if (!part || (part.kind !== "text" && part.kind !== "reasoning")) return;
    const tokens = s.model.contextUsage?.tokens ?? 0;
    frame(s, {
      upsert: [],
      append: [{ entry: entryId, part: partId, text: chunk, len: utf8Length(part.text + chunk) }],
      remove: [],
      count: s.model.entries.length,
      contextUsage: { tokens: tokens + Math.ceil(chunk.length / 4), window: s.model.contextUsage?.window ?? 200_000 },
    });
  };
  /** Stream text into a part, a few words at a time. */
  const stream = async (s: DemoSession, entryId: string, partId: string, body: string, token: RunToken): Promise<boolean> => {
    if (speed === 0) {
      appendText(s, entryId, partId, body);
      return true;
    }
    const chunks = body.match(/\S+\s*|\s+/g) ?? [];
    for (let i = 0; i < chunks.length; i += 3) {
      if (!(await sleep(70, token))) return false;
      appendText(s, entryId, partId, chunks.slice(i, i + 3).join(""));
    }
    return true;
  };

  const finishTurn = (s: DemoSession, entryId: string, outcome: "completed" | "interrupted", startedAt: number) => {
    patchEntry(s, entryId, (e) => ({
      ...e,
      status: outcome === "completed" ? "complete" : "aborted",
      durationMs: now() - startedAt,
      parts: e.parts.map((p) => {
        if (p.kind === "tool" && !p.resolved) return { ...p, resolved: true, subagentStatus: p.subagentStatus ? "done" : undefined };
        if (p.kind === "tool" && p.subagentStatus === "running") return { ...p, subagentStatus: "done" as const };
        return p;
      }),
    }));
    const lastText = [...(entryOf(s, entryId)?.parts ?? [])].reverse().find((p) => p.kind === "text");
    patchChat(s.chatId, {
      lastMessageAt: now(),
      lastMessagePreview: lastText && lastText.kind === "text" ? lastText.text.slice(0, 140) : undefined,
    });
    patchSession(s.chatId, {
      status: "idle",
      startedAt: undefined,
      runningSubagents: 0,
      lastTurnOutcome: { status: outcome, finishedAt: now() },
      // As the engine does: a completed turn's id, which browser notifications (WA12) watch.
      ...(outcome === "completed" ? { lastCompletedTurn: entryId } : {}),
    });
    s.run = undefined;
    s.stopping.set(false);
    rebuild();
    if (outcome === "completed") void drainQueue(s);
  };

  const drainQueue = async (s: DemoSession) => {
    const next = s.queueItems[0];
    if (!next || s.run) return;
    if (!(await sleep(600))) return;
    if (s.run || s.queueItems[0] !== next) return;
    s.queueItems = s.queueItems.slice(1);
    s.queue.set({ status: "ready", items: s.queueItems });
    void runTurn(s, next.id, next.text);
  };

  /** The host's side of a run: echo the user message, think, use tools, answer. */
  const runTurn = async (s: DemoSession, messageId: string, prompt: string) => {
    const token: RunToken = { cancelled: false };
    s.run = token;
    const startedAt = now();
    const deviceId = chats.get(s.chatId)?.deviceId ?? MAC;
    sends.delete(s.chatId);
    s.pending.delete(messageId);
    patchChat(s.chatId, { archived: false, lastMessageAt: startedAt, lastMessagePreview: prompt.slice(0, 140) });
    patchSession(s.chatId, { status: "working", startedAt });
    upsert(s, { id: messageId, role: "user", parts: [{ kind: "text", id: "t0", text: prompt }], createdAt: startedAt, deviceId });
    rebuild();

    const reply = demoReply(prompt);
    const entryId = uuid();
    const r: MessagePart = { kind: "reasoning", id: "r0", text: "" };
    if (!(await sleep(700, token))) return;
    upsert(s, { id: entryId, role: "assistant", status: "streaming", parts: [r], createdAt: now(), deviceId });
    if (!(await stream(s, entryId, "r0", reply.reasoning, token))) return;

    for (const tool of reply.tools) {
      if (!(await sleep(450, token))) return;
      patchEntry(s, entryId, (e) => ({ ...e, parts: [...e.parts, { ...tool, resolved: false, output: undefined }] }));
      if (!(await sleep(900, token))) return;
      patchEntry(s, entryId, (e) => ({ ...e, parts: e.parts.map((p) => (p.id === tool.id ? tool : p)) }));
    }

    if (!(await sleep(400, token))) return;
    patchEntry(s, entryId, (e) => ({ ...e, parts: [...e.parts, { kind: "text", id: "t1", text: "" }] }));
    if (!(await stream(s, entryId, "t1", reply.text, token))) return;
    finishTurn(s, entryId, "completed", startedAt);
  };

  /** The working session keeps streaming where its fixture stops. */
  const playRelay = async () => {
    const s = ensure(S.relay);
    const token: RunToken = { cancelled: false };
    s.run = token;
    const { entryId, partId } = fixtures.relayLive;
    const startedAt = sessionRows.get(S.relay)?.startedAt ?? now();
    if (!(await sleep(1200, token))) return;
    // Continue from what is on screen, so a restarted backend never repeats text.
    const part = entryOf(s, entryId)?.parts.find((p) => p.id === partId);
    const shown = part && part.kind === "text" ? part.text.length : RELAY_STREAM_SHOWN;
    if (!(await stream(s, entryId, partId, RELAY_STREAM.slice(shown), token))) return;
    if (!(await sleep(2500, token))) return;
    patchEntry(s, entryId, (e) => ({
      ...e,
      parts: e.parts.map((p) =>
        p.kind === "tool" && !p.resolved ? { ...p, resolved: true, output: "test result: ok. 6 passed; 0 failed" } : p,
      ),
    }));
    if (!(await sleep(1500, token))) return;
    finishTurn(s, entryId, "completed", startedAt);
  };

  const interrupt = (s: DemoSession) => {
    const token = s.run;
    if (token) token.cancelled = true;
    const live = [...s.model.entries].reverse().find((e) => e.status === "streaming");
    if (live) {
      finishTurn(s, live.id, "interrupted", sessionRows.get(s.chatId)?.startedAt ?? now());
    } else {
      patchSession(s.chatId, { status: "idle", startedAt: undefined, lastTurnOutcome: { status: "interrupted", finishedAt: now() } });
      s.run = undefined;
      s.stopping.set(false);
      rebuild();
    }
  };

  const answer = async (s: DemoSession, requestId: string, labels: string[]) => {
    const token: RunToken = { cancelled: false };
    s.run = token;
    const holder = s.model.entries.find((e) => e.parts.some((p) => p.kind === "input" && p.requestId === requestId));
    if (!holder) return;
    const startedAt = now();
    if (!(await sleep(350, token))) return;
    patchEntry(s, holder.id, (e) => ({
      ...e,
      parts: [
        ...e.parts.map((p) => (p.kind === "input" && p.requestId === requestId ? { ...p, resolved: true } : p)),
        { kind: "text" as const, id: `after-${requestId}`, text: "" },
      ],
    }));
    s.answering.set(new Set());
    patchSession(s.chatId, { status: "working", startedAt });
    rebuild();
    const picked = labels.filter(Boolean).join(", ");
    const body = `Thanks — going with ${picked || "your answer"}. I’ll implement that now and report back with the tests.`;
    if (!(await stream(s, holder.id, `after-${requestId}`, body, token))) return;
    if (!(await sleep(1200, token))) return;
    finishTurn(s, holder.id, "completed", startedAt);
  };

  // ── uploads ──
  const uploads = new Map<string, Blob>();
  const uploadPath = (deviceId: string, name: string) =>
    `${deviceId === MAC ? "/Users/mara" : "/home/halterio"}/.halterio/uploads/${uuid().slice(0, 8)}-${name}`;
  /** Images handed over with a send: stored at once (the demo has no slow link). */
  const stageImages = (deviceId: string, images: readonly ImageUpload[] | undefined): string[] =>
    (images ?? []).map((image) => {
      const path = uploadPath(deviceId, image.name);
      uploads.set(path, image.file);
      return path;
    });
  const secretRequests = demoSecretRequests(t0);

  // ── per-session handle ──
  const diffStats: Record<string, CheckoutDiffStat> = {
    [S.audit]: { checkoutId: "co-brisk-heron", deviceId: MAC, cwd: "/Users/mara/.halterio/worktrees/brisk-heron", additions: 118, deletions: 17, files: 5 },
    [S.relay]: { checkoutId: "co-quiet-otter", deviceId: MAC, cwd: "/Users/mara/.halterio/worktrees/quiet-otter", additions: 5, deletions: 6, files: 1 },
  };

  // Commits and discards (WA15): what they leave behind, and History.
  const git = demoGit(t0);
  const workingTreeFor = (chatId: string): CheckoutDiff => git.workingTree(chatId, now()) ?? diffFor(chatId);

  const diffFor = (chatId: string): CheckoutDiff => {
    if (chatId === S.audit) return demoDiff(t0);
    const chat = chats.get(chatId);
    const base = {
      checkoutId: chat?.checkoutId ?? `co-${chatId.slice(0, 8)}`,
      deviceId: chat?.deviceId ?? MAC,
      cwd: chat?.cwd ?? "/",
      truncated: false,
      updatedAt: new Date(now()).toISOString(),
    };
    if (chatId === S.relay) {
      return {
        ...base,
        patch: RELAY_PATCH,
        files: [{ path: "tests/common/mod.rs", status: "modified", additions: 5, deletions: 6, binary: false }],
        additions: 5,
        deletions: 6,
        checksum: "0a1b2c3d4e5f60718293a4b5c6d7e8f9",
      };
    }
    return { ...base, patch: "", files: [], additions: 0, deletions: 0, checksum: "d41d8cd98f00b204e9800998ecf8427e" };
  };

  const offline = (action: string, chatId: string) =>
    new BackendError("deviceOffline", action, { deviceName: hostName(chatId) });

  function ensure(chatId: string): DemoSession {
    const existing = sessions.get(chatId);
    if (existing) return existing;

    const s: DemoSession = {
      chatId,
      model: EMPTY_TRANSCRIPT,
      pending: new Map(),
      transcript: undefined as unknown as Store<TranscriptState>,
      queueItems: queues[chatId] ?? [],
      queue: undefined as unknown as Store<QueueState>,
      answering: createStore<ReadonlySet<string>>(new Set()),
      secrets: createStore<readonly SecretRequest[]>(secretRequests[chatId] ?? []),
      stopping: createStore(false),
      handle: undefined as unknown as SessionHandle,
    };
    const seed = fixtures.entries[chatId] ?? [];
    const reset = applyTranscriptUpdate(EMPTY_TRANSCRIPT, {
      reset: seed,
      contextUsage: fixtures.contextTokens[chatId] !== undefined ? { tokens: fixtures.contextTokens[chatId] ?? null, window: 200_000 } : null,
      // Everything in a fixture is history: nothing animates in on first paint.
      replayBaseline: {
        entries: Object.fromEntries(
          seed.map((e) => [e.id, Object.fromEntries(e.parts.map((p) => [p.id, "text" in p ? utf8Length(p.text) : 0]))]),
        ),
      },
    });
    s.model = reset.transcript;
    s.transcript = createStore(toState(s));
    s.queue = createStore<QueueState>({ status: "ready", items: s.queueItems });
    sessions.set(chatId, s);

    const question: ReadableStore<PendingQuestion | null> = derive([s.transcript, s.answering], (t, answering) => {
      const found = pendingInput(t.entries);
      if (!found) return null;
      return { entryId: found.entryId, requestId: found.part.requestId, part: found.part, answering: answering.has(found.part.requestId) };
    }, (a, b) => a?.part === b?.part && a?.answering === b?.answering);

    const activity: ReadableStore<SessionActivity> = derive(
      [workspace, s.stopping],
      (ws, stopping): SessionActivity => {
        const view = ws.byId.get(chatId);
        const agent = DEMO_AGENTS.find((a) => a.id === view?.harness);
        const live = view?.nativeIndicator === "working" || view?.nativeIndicator === "awaitingInput";
        return {
          busy: live,
          ...(noHome ? { sendBlocked: conn === "offline" ? "You’re offline. Messages can be sent when you’re back online." : "None of your computers is online. Messages can be sent when one is." } : {}),
          sending: view?.sendState === "pending",
          stopping: stopping && live,
          canQueue: true,
          canSteer: steersMidTurn(agent),
          turnStartedAt: live ? view?.session?.startedAt : undefined,
        };
      },
      (a, b) =>
        a.busy === b.busy && a.sending === b.sending && a.stopping === b.stopping && a.canSteer === b.canSteer && a.turnStartedAt === b.turnStartedAt,
    );

    const pullRequest = derive([workspace], (ws): Loadable<CheckoutChangeRequestStatus> => {
      const view = ws.byId.get(chatId);
      if (!view) return { status: "idle" };
      return {
        status: "ready",
        data: {
          checkoutId: view.chat.checkoutId ?? `co-${chatId.slice(0, 8)}`,
          deviceId: view.deviceId,
          cwd: view.chat.cwd ?? "/",
          branch: view.branch ?? "",
          changeRequest: view.pullRequest ?? null,
          updatedAt: new Date(t0).toISOString(),
        },
      };
    }, (a, b) => a.status === b.status && a.data?.changeRequest === b.data?.changeRequest && a.data?.branch === b.data?.branch);

    const setQueue = (items: QueuedMessage[]) => {
      s.queueItems = items;
      s.queue.set({ status: "ready", items });
    };

    const send = async (input: MessageInput, messageId = uuid()): Promise<void> => {
      const chat = chats.get(chatId);
      if (!chat) throw new BackendError("notFound", ACTION.send);
      if (input.config) patchChat(chatId, { config: rowConfig(input.config) });
      // What persists as the user message: the text with the attachment trailer.
      const paths = [...(input.attachments ?? []), ...stageImages(chat.deviceId, input.images)];
      const text = withAttachments(input.text, paths);
      const entry: SessionMessageEntry = {
        id: messageId,
        role: "user",
        parts: [{ kind: "text", id: "t0", text }],
        createdAt: now(),
        deviceId: MAC,
      };
      const sleeping = asleep.has(chat.deviceId);
      const online = hostOnline(chatId);
      const state: PendingSend["state"] = sleeping ? "wakingCloud" : online ? "sending" : "queued";
      s.pending.set(messageId, { send: { messageId, state: noHome ? "failed" : state, ...(noHome ? { error: unroutable(ACTION.send) } : {}) }, entry, input });
      if (noHome) {
        publish(s);
        throw unroutable(ACTION.send);
      }
      sends.set(chatId, sleeping || online ? "pending" : "queued");
      publish(s);
      rebuild();
      if (fails.has("send")) {
        // The host took the command and rejected it: the bubble stays, "Not delivered".
        await sleep(400);
        const error = new BackendError("rejected", ACTION.send, { detail: FAIL_DETAIL.send });
        s.pending.set(messageId, { send: { messageId, state: "failed", error }, entry, input });
        sends.delete(chatId);
        publish(s);
        rebuild();
        throw error;
      }
      // A send to a stopped Cloud computer wakes it.
      if (sleeping && !(await wake(chat.deviceId))) return;
      await sleep(250);
      // An offline host keeps the durable command: the bubble reads "Queued — will send automatically".
      if (sleeping || online) void runTurn(s, messageId, text);
    };

    s.handle = {
      chatId,
      transcript: s.transcript,
      queue: s.queue,
      question,
      activity,
      diffStat: noHome ? constantStore(null) : derive([git.version], () => { const stat = git.stat(chatId); return stat === undefined ? (diffStats[chatId] ?? null) : stat; }),
      pullRequest,
      secretRequests: s.secrets,
      send: (input) => send(input),
      async queueMessage(input) {
        check(ACTION.queue, "send");
        const id = uuid();
        await sleep(120);
        setQueue([...s.queueItems, { id, text: input.text, issuedBy: MAC, issuedAt: now(), holdForTurnEnd: true, attachments: input.attachments }]);
        if (!s.run) void drainQueue(s);
        return { id };
      },
      async steer(text) {
        check(ACTION.steer);
        if (!hostOnline(chatId)) throw offline(ACTION.steer, chatId);
        await sleep(150);
        upsert(s, { id: uuid(), role: "user", parts: [{ kind: "text", id: "t0", text }], createdAt: now(), deviceId: MAC });
      },
      async stop() {
        check(ACTION.stop);
        if (!hostOnline(chatId)) throw offline(ACTION.stop, chatId);
        s.stopping.set(true);
        await sleep(150);
        interrupt(s);
      },
      async respond(requestId, answers) {
        check(ACTION.answer);
        if (!hostOnline(chatId)) throw offline(ACTION.answer, chatId);
        s.answering.set(new Set([requestId]));
        if (fails.has("answer")) {
          // As in the live session, the question can reappear after a failed command.
          await sleep(350);
          s.answering.set(new Set());
          throw new BackendError("rejected", ACTION.answer, { detail: FAIL_DETAIL.answer });
        }
        void answer(s, requestId, answers.flatMap((a) => a.labels));
      },
      async limitResume(action) {
        if (!hostOnline(chatId)) throw offline(ACTION.resumeTurn, chatId);
        const row = sessionRows.get(chatId);
        const outcome = row?.lastTurnOutcome;
        if (!row || !outcome?.limit) return;
        await sleep(150);
        // Either way the wait is over: cancelled, or the turn is sent again.
        sessionRows.set(chatId, { ...row, lastTurnOutcome: { status: outcome.status, finishedAt: outcome.finishedAt } });
        rebuild();
        if (action === "resumeNow") {
          const last = [...s.model.entries].reverse().find((e) => e.role === "user");
          const text = last?.parts.find((p) => p.kind === "text");
          void runTurn(s, uuid(), text && text.kind === "text" ? text.text : "Continue.");
        }
      },
      async wakeHost() {
        const device = chats.get(chatId)?.deviceId ?? "";
        if (!isCloudDevice(device)) throw new BackendError("unsupported", ACTION.wakeComputer);
        await wake(device);
      },
      async retrySend(messageId) {
        const failed = s.pending.get(messageId);
        if (failed) await send(failed.input, messageId);
      },
      discardSend(messageId) {
        const dropped = s.pending.get(messageId);
        if (!dropped) return undefined;
        s.pending.delete(messageId);
        sends.delete(chatId);
        publish(s);
        rebuild();
        return dropped.input.text;
      },
      async updateQueued(id, text) {
        await sleep(100);
        setQueue(text.trim() === "" ? s.queueItems.filter((q) => q.id !== id) : s.queueItems.map((q) => (q.id === id ? { ...q, text, editedAt: now() } : q)));
      },
      async removeQueued(id) {
        await sleep(100);
        setQueue(s.queueItems.filter((q) => q.id !== id));
      },
      async moveQueued(id, toIndex) {
        const item = s.queueItems.find((q) => q.id === id);
        if (!item) return;
        const rest = s.queueItems.filter((q) => q.id !== id);
        rest.splice(Math.max(0, Math.min(toIndex, rest.length)), 0, item);
        setQueue(rest);
      },
      async sendQueuedNow(id) {
        const item = s.queueItems.find((q) => q.id === id);
        if (!item) return;
        setQueue(s.queueItems.filter((q) => q.id !== id));
        if (s.run || sessionRows.get(chatId)?.status === "working") interrupt(s);
        await sleep(200);
        void runTurn(s, item.id, item.text);
      },
      async steerQueuedNow(id) {
        const item = s.queueItems.find((q) => q.id === id);
        if (!item) return;
        setQueue(s.queueItems.filter((q) => q.id !== id));
        upsert(s, { id: item.id, role: "user", parts: [{ kind: "text", id: "t0", text: item.text }], createdAt: now(), deviceId: MAC });
      },
      async getCheckout() {
        check(ACTION.loadDiff, "diff");
        if (!hostOnline(chatId)) throw offline(ACTION.loadDiff, chatId);
        const chat = chats.get(chatId);
        const stat = diffStats[chatId];
        const worktree = (chat?.cwd ?? "").includes("/worktrees/");
        return later({
          kind: worktree ? "worktree" : "project",
          path: chat?.cwd ?? "/",
          branch: chat?.branch ?? null,
          base: worktree ? { ref: "main", sha: "3f2a9c1e0b7d4f6a8c5e2d1b0a9f8e7d6c5b4a39" } : undefined,
          ahead: worktree ? 2 : undefined,
          unmerged: worktree ? 2 : undefined,
          dirty: stat !== undefined,
          diffStat: { files: stat?.files ?? 0, insertions: stat?.additions ?? 0, deletions: stat?.deletions ?? 0 },
        } as const);
      },
      async getDiff(scope) {
        check(ACTION.loadDiff, "diff");
        if (!hostOnline(chatId)) throw offline(ACTION.loadDiff, chatId);
        if (scope?.mode === "commit") return later(() => git.commitDiff(chatId, scope.commitSha ?? "", now()), 350);
        return later(() => (!scope || scope.mode === "" ? workingTreeFor(chatId) : diffFor(chatId)), 350);
      },
      async getFileDiffText(req) {
        if (!hostOnline(chatId)) throw offline(ACTION.loadFileDiff, chatId);
        const texts = chatId === S.audit ? DEMO_FILE_TEXTS[req.path] : undefined;
        if (!texts) throw new BackendError("notFound", ACTION.loadFileDiff);
        return later({
          diffChecksum: req.diff.checksum,
          oldText: texts.oldText ?? undefined,
          newText: texts.newText ?? undefined,
          binary: false,
          truncated: false,
          stale: false,
        });
      },
    };
    return s;
  }

  // ── catalogs ──
  const catalogs = new Map<string, DeviceCatalog>();
  const makeCatalog = (deviceId: string): DeviceCatalog => {
    const reachable = () => deviceOnline(deviceId);
    const guard = (action: string) => {
      check(action, "catalog");
      if (!reachable()) throw new BackendError("deviceOffline", action, { deviceName: devices.find((d) => d.id === deviceId)?.name });
    };
    const agents: ReadableStore<Loadable<typeof DEMO_AGENTS>> = noHome
      ? constantStore({ status: "error", error: unroutable(ACTION.loadAgents) })
      : fails.has("catalog")
        ? constantStore({ status: "error", error: new BackendError("rejected", ACTION.loadAgents, { detail: FAIL_DETAIL.catalog }) })
        : reachable()
      ? constantStore({ status: "ready", data: deviceId === CLOUD ? DEMO_AGENTS.filter((a) => a.id === "claude-code" || a.id === "codex") : DEMO_AGENTS })
      : constantStore({ status: "error", error: new BackendError("deviceOffline", ACTION.loadAgents, { deviceName: devices.find((d) => d.id === deviceId)?.name }) });
    const models = new Map<HarnessId, ReadableStore<Loadable<Model[]>>>();
    return {
      deviceId,
      agents,
      models(agent) {
        let store = models.get(agent);
        if (!store) {
          store = createStore<Loadable<Model[]>>(
            { status: "loading" },
            {
              onActive(self) {
                if (noHome || fails.has("catalog") || !reachable()) {
                  self.set({ status: "error", error: noHome ? unroutable(ACTION.loadModels) : new BackendError(fails.has("catalog") ? "rejected" : "deviceOffline", ACTION.loadModels, { detail: FAIL_DETAIL.catalog }) });
                  return;
                }
                void later(DEMO_MODELS[agent] ?? [], 300).then((data) => self.set({ status: "ready", data }));
              },
            },
          );
          models.set(agent, store);
        }
        return store;
      },
      async refreshModels() {
        guard(ACTION.loadModels);
        await sleep(400);
      },
      async listSkills(agent) {
        guard(ACTION.loadCommands);
        return later(demoSkills(agent));
      },
      async listCommands() {
        guard(ACTION.loadCommands);
        return later(DEMO_COMMANDS);
      },
      async searchFiles(query) {
        guard(ACTION.searchFiles);
        const q = query.trim().toLowerCase();
        const dirs = [...new Set(DEMO_FILES.filter((f) => f.includes("/")).map((f) => f.slice(0, f.lastIndexOf("/"))))];
        const all = [...DEMO_FILES.map((path) => ({ path, isDir: false })), ...dirs.map((path) => ({ path, isDir: true }))];
        return later(q === "" ? all.slice(0, 8) : all.filter((m) => m.path.toLowerCase().includes(q)).slice(0, 32), 120);
      },
      async listFolders(path) {
        guard(ACTION.listFolders);
        return later(demoFolders(deviceId, path));
      },
      async listRepos() {
        guard(ACTION.listFolders);
        return later(demoRepos(deviceId));
      },
      async listRefs() {
        guard(ACTION.listBranches);
        return later(DEMO_REFS);
      },
      async listBranches() {
        guard(ACTION.listBranches);
        return later(DEMO_REFS.map((r) => r.name));
      },
    };
  };

  // ── Cloud ──
  const cloudDown = <T,>(): Loadable<T> => ({ status: "error", error: unroutable(ACTION.loadCloud) });
  /**
   * With no engine, the live backend reads Cloud and starts, stops, adds and updates Cloud
   * computers through the edge (live/cloud-edge.ts): only an offline browser stops that.
   */
  const edgeDown = conn === "offline";
  const edgeCheck = (action: string) => {
    if (edgeDown) throw unroutable(action);
    if (fails.has("cloud")) throw new BackendError("rejected", action, { detail: FAIL_DETAIL.cloud });
  };
  const seededComputers = (): CloudComputers => {
    const base = demoCloudComputers(t0);
    const seeded = { ...base, computers: [...base.computers, ...sandboxWorld.computers] };
    const data: CloudComputers =
      seededCloud === "stopped"
        ? // Stopped 12 days ago: its disk is deleted in two days (HC5).
          { ...seeded, computers: seeded.computers.map((c, i) => (i === 0 ? { ...c, state: "stopped", stoppedAt: t0 - 12 * 86_400_000 - 3_600_000 } : c)) }
        : seededCloud === "new"
          ? { ...seeded, computers: seeded.computers.map((c, i) => (i === 0 ? { ...c, state: "provisioning", deviceId: undefined, address: undefined } : c)) }
          : cantStart
            ? { ...seeded, computers: seeded.computers.map((c, i) => (i === 0 ? { ...c, state: "stopped", stoppedAt: t0 - 3 * 3_600_000 } : c)) }
            : seeded;
    if (noProvider) return { computers: [], limit: 0, machines: [], available: false };
    if (!fails.has("cloud")) return data;
    // A Cloud computer whose start failed: the card says which step and why.
    return { ...data, computers: data.computers.map((c, i) => (i === 0 ? { ...c, state: "error", failedAction: "start", error: FAIL_DETAIL.cloud } : c)) };
  };
  const cloudComputers = createStore<Loadable<CloudComputers>>(edgeDown ? cloudDown() : { status: "ready", data: seededComputers() });
  const cloudCheck = (action: string) => check(action, "cloud");
  const providers = demoProviders(
    {
      t0,
      now,
      sleep: (ms) => sleep(ms),
      check: edgeCheck,
      machines: (provider) => ({
        computers: (cloudComputers.get().data?.computers ?? []).filter((c) => c.provider === provider).length,
        sandboxes: provider === "boat" ? [...sandboxRecords.values()].flatMap((r) => allSandboxes(r)).filter((s) => s.sandboxId !== undefined && s.state !== "deleted").length + sandboxWorld.orphans.length : 0,
      }),
      forget(provider) {
        const data = cloudComputers.get().data;
        if (data) cloudComputers.set({ status: "ready", data: { ...data, computers: data.computers.filter((c) => c.provider !== provider) } });
        if (provider !== "boat") return;
        sandboxRecords.clear();
        sandboxWorld.orphans.length = 0;
        rebuild();
      },
    },
    options.provider,
  );
  // An edge from before cloud providers is from before this setting too.
  const use = demoUse(options.provider === "old" ? "old" : options.use);
  const countComputers = () => use.running("computers", (cloudComputers.get().data?.computers ?? []).filter((c) => ["provisioning", "starting", "ready", "updating"].includes(c.state)).map((c) => c.provider ?? "boat"));
  countComputers();
  cloudComputers.subscribe(() => {
    providers.recount();
    countComputers();
  });
  // Connected: there can be Cloud computers. Nothing connected and none left: the edge has no list.
  providers.store.subscribe(() => {
    const [connected, list] = [providers.store.get().data, cloudComputers.get().data];
    if (!connected?.available || !list) return;
    const any = connected.connections.length > 0 || list.computers.length > 0;
    if (any === list.available) return;
    cloudComputers.set({ status: "ready", data: any ? { ...demoCloudComputers(t0), computers: list.computers } : { computers: [], limit: 0, machines: [], available: false } });
  });
  const setComputer = (id: string, patch: Partial<CloudComputers["computers"][number]>) => {
    const data = cloudComputers.get().data;
    if (!data) return;
    cloudComputers.set({ status: "ready", data: { ...data, computers: data.computers.map((c) => (c.id === id ? { ...c, ...patch } : c)) } });
    if (patch.deviceId !== undefined) cloudDeviceIds.add(patch.deviceId);
  };
  function setComputerByDevice(deviceId: string, patch: Partial<CloudComputers["computers"][number]>) {
    const computer = cloudComputers.get().data?.computers.find((c) => c.deviceId === deviceId);
    if (computer) setComputer(computer.id, patch);
  }
  const computerOf = (id: string) => cloudComputers.get().data?.computers.find((c) => c.id === id);
  const cloud: CloudApi = {
    computers: cloudComputers,
    providers: edgeDown ? constantStore(cloudDown()) : providers.store,
    connectProvider: providers.connectProvider,
    signInToProvider: providers.signInToProvider,
    providerSignInState: providers.providerSignInState,
    setDefaultProvider: providers.setDefaultProvider,
    disconnectProvider: providers.disconnectProvider,
    use: use.store,
    async setUse(patch) {
      edgeCheck(ACTION.setUse);
      await sleep(250);
      use.set(patch);
    },
    async refresh() {
      await sleep(300);
    },
    async startComputer(id) {
      edgeCheck(ACTION.startComputer);
      providers.startCheck(ACTION.startComputer, computerOf(id)?.provider);
      const device = computerOf(id)?.deviceId;
      if (device) waking.add(device);
      setComputer(id, { state: "starting" });
      republish();
      await sleep(2600);
      setComputer(id, { state: "ready", stoppedAt: undefined });
      if (device) {
        waking.delete(device);
        asleep.delete(device);
      }
      rebuild();
      republish();
    },
    async stopComputer(id) {
      edgeCheck(ACTION.stopComputer);
      setComputer(id, { state: "stopping" });
      await sleep(1800);
      setComputer(id, { state: "stopped", stoppedAt: now() });
      const device = computerOf(id)?.deviceId;
      if (device) asleep.add(device);
      rebuild();
      republish();
    },
    async addComputer(machine, provider) {
      edgeCheck(ACTION.addComputer);
      providers.startCheck(ACTION.addComputer, provider);
      const data = cloudComputers.get().data;
      if (!data) return;
      if (use.store.get() === undefined && data.computers.length >= data.limit) {
        throw new BackendError("rejected", ACTION.addComputer, { detail: `You can have up to ${data.limit} Cloud computers. Delete one to add another.` });
      }
      const id = `cc-${uuid().slice(0, 8)}`;
      const known = providers.store.get().data;
      const at = provider ?? known?.connections.find((c) => c.id === known.defaults.computers)?.provider ?? "boat";
      const name = data.computers.length === 0 ? "Cloud computer" : `Cloud computer ${data.computers.length + 1}`;
      // Only Boat's have a screen to watch, and only it deletes a stopped one's disk.
      const computer = { id, name, state: "provisioning", machine: machine ?? "default", createdAt: now(), provider: at, screen: at === "boat", ...(at === "boat" ? { stoppedDiskDays: 14 } : {}) };
      cloudComputers.set({ status: "ready", data: { ...data, computers: [...data.computers, computer] } });
      await sleep(4000);
      // Running, with its engine up, but this computer is not paired with it yet: `connectComputer`.
      setComputer(id, { state: "ready", version: data.latestVersion, deviceId: `cloud-${id}`, address: `wss://${id}.on.boat.dev/link` });
    },
    async updateComputer(id) {
      edgeCheck(ACTION.updateComputer);
      const latest = cloudComputers.get().data?.latestVersion;
      setComputer(id, { state: "updating" });
      await sleep(3000);
      setComputer(id, { state: "ready", version: latest });
    },
    async connectComputer(id) {
      cloudCheck(ACTION.connectComputer);
      const computer = computerOf(id);
      if (!computer?.deviceId || computer.state !== "ready") {
        throw new BackendError("rejected", ACTION.connectComputer, { detail: "Start the Cloud computer first." });
      }
      await sleep(900);
      if (!devices.some((d) => d.id === computer.deviceId)) {
        devices.push({ id: computer.deviceId, name: computer.name, platform: "cloud", version: computer.version, createdAt: computer.createdAt, lastSeenAt: now(), capabilities: [...(devices.find((d) => d.id === CLOUD)?.capabilities ?? [])] });
      }
      rebuild();
    },
    async removeComputer(id) {
      cloudCheck(ACTION.removeComputer);
      setComputer(id, { state: "deleting" });
      await sleep(1500);
      const data = cloudComputers.get().data;
      if (data) cloudComputers.set({ status: "ready", data: { ...data, computers: data.computers.filter((c) => c.id !== id) } });
    },
    async githubRepos(query) {
      cloudCheck(ACTION.listGithubRepos);
      await sleep(500);
      if (fails.has("github")) return { status: "notConnected", message: FAIL_DETAIL.github };
      const q = query?.trim().toLowerCase() ?? "";
      return { status: "ok", repos: demoGithubRepos(t0).filter((r) => q === "" || r.fullName.toLowerCase().includes(q)) };
    },
    async cloudBranches(repo, defaultBranch) {
      cloudCheck(ACTION.listBranches);
      const base = defaultBranch ?? demoGithubRepos(t0).find((r) => r.fullName === repo)?.defaultBranch ?? "main";
      return later([base, "release/2.4", "feat/streaming-ingest", "fix/flaky-retry"].map((name) => ({ name, current: name === base })), 300);
    },
  };

  // ── the backend ──
  const auth = createStore<AuthState>(
    options.workspace === undefined
      ? { status: "signedIn", user: DEMO_USER, org: DEMO_ORG }
      : { status: "needsWorkspace", user: DEMO_USER, orgs: options.workspace === "several" ? [DEMO_ORG, { id: "org_demo_side", name: "Side projects" }] : [] },
  );
  const connection = createStore<ConnectionState>({
    browserOnline: conn !== "offline",
    registry: conn === "offline" ? "offline" : conn === "reconnecting" ? "reconnecting" : "connected",
    home:
      conn === "none" || conn === "offline"
        ? { deviceId: null, status: "none", choices: [], pinned: false }
        : { deviceId: MAC, status: conn === "unreachable" ? "unreachable" : "connected", choices: [MAC], pinned: false },
    links: new Map(conn === "none" || conn === "offline" ? [] : [[MAC, conn === "unreachable" ? "backoff" : "connected"], [BOX, "offline"]]),
  });

  const mutate = async (fn: () => void, action: string = ACTION.loadSessions) => {
    check(action, "mutate");
    await sleep(120);
    fn();
    rebuild();
  };

  // ── subagents: the running one's doc follows along, a step at a time (at speed 0, all at once) ──
  const subagents = new Map<string, Store<TranscriptState>>();
  const subagentState = (entries: readonly SessionMessageEntry[]): TranscriptState => ({
    phase: "ready",
    entries,
    pendingSends: [],
    historyPending: false,
    hostOffline: false,
    hostName: "Mara’s MacBook Pro",
    hostPresence: "online",
    hostWaking: false,
    contextUsage: { tokens: 9_200, window: 200_000 },
    replayBaseline: null,
  });
  const playSubagent = async (store: Store<TranscriptState>) => {
    const [ask, reply] = demoSubagentTranscript(t0);
    if (!ask || !reply) return;
    const show = (parts: MessagePart[], status: SessionMessageEntry["status"] = "streaming") => store.set(subagentState([ask, { ...reply, parts, status }]));
    const steps = reply.parts.filter((p) => p.kind !== "text");
    const body = reply.parts.find((p) => p.kind === "text");
    store.set(subagentState([ask]));
    for (let i = 1; i <= steps.length; i++) {
      if (!(await sleep(i === 1 ? 500 : 1_400))) return show(reply.parts, "complete");
      show(steps.slice(0, i));
    }
    if (body && body.kind === "text") {
      const chunks = body.text.match(/\S+\s*|\s+/g) ?? [];
      for (let i = 3; i < chunks.length + 3; i += 3) {
        if (!(await sleep(i === 3 ? 900 : 90))) return show(reply.parts, "complete");
        show([...steps, { ...body, text: chunks.slice(0, i).join("") }]);
      }
    }
    if (await sleep(600)) show(reply.parts, "complete");
  };

  const apiDeps: DemoApiDeps = {
    t0,
    now,
    sleep: (ms) => sleep(ms),
    later,
    check(action, kind, detail) {
      if (noHome) throw unroutable(action);
      if (kind !== undefined && fails.has(kind)) throw new BackendError("rejected", action, { detail: detail ?? (FAIL_DETAIL as Record<string, string>)[kind] });
    },
    checkHost(chatId, action) {
      if (!hostOnline(chatId)) throw new BackendError("deviceOffline", action, { deviceName: hostName(chatId) });
    },
    devices: () => devices,
    spaces: () => [...spaces.values()],
    chat: (chatId) => chats.get(chatId),
    presence: presenceOf,
    rebuild,
    git,
    workingTree: workingTreeFor,
    agentActive(chatId) {
      const indicator = workspace.get().byId.get(chatId)?.nativeIndicator;
      return indicator === "working" || indicator === "awaitingInput";
    },
    linkPullRequest(chatId, summary) {
      if (!prLinks.some((l) => l.chatId === chatId && l.url === summary.url)) prLinks.push({ chatId, url: summary.url, source: "created", linkedAt: now(), summary });
      rebuild();
    },
    pullRequestOf: (chatId) => prLinks.find((l) => l.chatId === chatId && l.source !== "dismissed" && l.summary?.state === "open")?.url,
    failing: (kind) => fails.has(kind),
    cloud,
    use,
    entries: (chatId) => ensure(chatId).transcript.get().entries,
    hive: {
      list: () => [...hiveRows.values()],
      set(chatId, bug) {
        if (bug) hiveRows.set(chatId, bug);
        else hiveRows.delete(chatId);
        rebuild();
      },
    },
    hiveThreads: {
      list: () => [...hiveThreads.values()],
      set(chatId, thread) {
        if (thread) hiveThreads.set(chatId, thread);
        else hiveThreads.delete(chatId);
        rebuild();
      },
    },
    hiveOutcomes: {
      get: (chatId) => hiveOutcomes.get(chatId),
      set(chatId, outcome) {
        if (outcome) hiveOutcomes.set(chatId, outcome);
        else hiveOutcomes.delete(chatId);
        rebuild();
      },
    },
    hiveTemplates: {
      list: () => [...hiveTemplates.values()],
      set(id, template) {
        if (template) hiveTemplates.set(id, template);
        else hiveTemplates.delete(id);
        rebuild();
      },
    },
    createSession: (input) => backend.createSession(input),
    sandboxes: {
      world: sandboxWorld,
      get: (chatId) => sandboxRecords.get(chatId),
      list: () => [...sandboxRecords.values()],
      set(chatId, record) {
        if (record) sandboxRecords.set(chatId, record);
        else sandboxRecords.delete(chatId);
        rebuild();
      },
    },
    setParent(chatId, parent) {
      const chat = chats.get(chatId);
      if (!chat) return;
      const { parentChatId: _was, ...rest } = chat;
      chats.set(chatId, parent !== undefined ? { ...rest, parentChatId: parent } : rest);
      rebuild();
    },
    addChat(chat, history = []) {
      if (!sessions.has(chat.id)) fixtures.entries[chat.id] = [...history];
      chats.set(chat.id, chat);
      rebuild();
    },
  };

  const backend: Backend = {
    ...buildApis(DEMO_APIS, apiDeps),
    kind: "demo",
    // start → dispose → start must work: React's StrictMode mounts effects twice in dev.
    start() {
      disposed = false;
      if (speed === 0 || ticker) return;
      ticker = setInterval(rebuild, 1000);
      if (sessionRows.get(S.relay)?.status === "working") void playRelay();
    },
    dispose() {
      disposed = true;
      if (ticker) clearInterval(ticker);
      ticker = undefined;
      // Settle every pending delay as cancelled, so scripted runs unwind instead of hanging.
      const pending = [...timers];
      timers.clear();
      for (const [timer, settle] of pending) {
        clearTimeout(timer);
        settle();
      }
    },

    auth,
    signIn() {
      auth.set({ status: "signedIn", user: DEMO_USER, org: DEMO_ORG });
    },
    async signOut() {
      await sleep(150);
      auth.set({ status: "signedOut", signInAvailable: true });
    },
    async selectWorkspace() {
      if (auth.get().status !== "needsWorkspace") return;
      await sleep(150);
      auth.set({ status: "signedIn", user: DEMO_USER, org: DEMO_ORG });
    },
    listWorkspaces: () => later({ orgs: [DEMO_ORG], current: DEMO_ORG.id }),
    async createWorkspace(name) {
      await sleep(150);
      auth.set({ status: "signedIn", user: DEMO_USER, org: { id: "org_demo_new", name: name.trim() || DEMO_ORG.name } });
    },

    connection,
    accountLock: demoAccountLock(options.lock, sleep),
    setHomeEngine(deviceId) {
      connection.update((c) => ({ ...c, home: { ...c.home, deviceId: deviceId ?? MAC, pinned: deviceId !== null } }));
    },
    reconnect() {},

    workspace,
    session: (chatId) => ensure(chatId).handle,
    async readToolBlob(blobRef) {
      if (!/^[^/]+\/[^/]+$/.test(blobRef)) throw new BackendError("notFound", ACTION.loadOutput);
      if (blobRef.endsWith(".diff")) return later(JSON.stringify({ path: "src/routes/audit.rs", oldText: "let limit = 50;\n", newText: "let limit = page.limit.clamp(1, 200);\n" }));
      return later(Array.from({ length: 40 }, (_, i) => `test audit::page_${String(i + 1).padStart(2, "0")} ... ok`).join("\n") + "\n\ntest result: ok. 40 passed; 0 failed");
    },
    subagentTranscript: (chatId, subagentRef) => {
      const key = `${chatId}\n${subagentRef}`;
      let store = subagents.get(key);
      if (!store) {
        store = createStore(subagentState([]));
        subagents.set(key, store);
        void playSubagent(store);
      }
      return store;
    },

    async createSession(input: NewSessionInput) {
      check(ACTION.startSession, "create");
      const chatId = input.chatId ?? uuid();
      const target = input.target;
      let deviceId = MAC;
      let spaceId: string | undefined;
      let cwd = "/Users/mara";
      let branch: string | undefined;
      if (target.kind === "project") {
        const space = spaces.get(target.spaceId);
        if (!space) throw new BackendError("notFound", ACTION.startSession);
        deviceId = space.deviceId;
        spaceId = space.id;
        cwd = target.checkout.kind === "existingWorktree" ? target.checkout.path : space.path;
        branch =
          target.checkout.kind === "newWorktree"
            ? `halterio/${["calm-ibis", "bold-swift", "keen-robin"][chats.size % 3]}`
            : target.checkout.branch ?? "main";
        if (target.checkout.kind === "newWorktree") cwd = `/Users/mara/.halterio/worktrees/${branch.split("/")[1]}`;
      } else if (target.kind === "cloud") {
        const computer = cloudComputers.get().data?.computers.find((c) => c.id === target.cloudComputerId || (target.computerDeviceId !== undefined && c.deviceId === target.computerDeviceId));
        deviceId = target.computerDeviceId ?? computer?.deviceId ?? `cloud-${computer?.id ?? "cc-5e2f8a10"}`;
        const source = target.spaceId ? spaces.get(target.spaceId) : undefined;
        const onCloud = [...spaces.values()].find((sp) => sp.deviceId === deviceId && sp.repositoryId && sp.repositoryId === source?.repositoryId);
        spaceId = onCloud?.id;
        cwd = onCloud?.path ?? "/home/halterio";
        branch = target.branch;
      } else {
        deviceId = target.deviceId;
        cwd = target.cwd ?? `~/.halterio/scratch/${new Date().toISOString().slice(0, 10)}-${chatId.replace(/[^a-z0-9]/gi, "").slice(-8).toLowerCase()}`;
      }
      if (deviceId === BOX) throw new BackendError("deviceOffline", ACTION.startSession, { deviceName: "build-box" });

      if (target.kind === "cloud") {
        const progress = input.onProgress ?? (() => {});
        // Starting a new computer and pairing with it, or waking a stopped one: a few seconds, so the card shows.
        const computer = cloudComputers.get().data?.computers.find((c) => c.deviceId === deviceId || c.id === target.cloudComputerId);
        const paired = devices.some((d) => d.id === deviceId);
        if (!paired || asleep.has(deviceId)) {
          providers.startCheck(ACTION.startSession, computer?.provider);
          progress({ step: "computer", done: false });
          if (!paired && computer) {
            setComputer(computer.id, { state: "provisioning" });
            if (!(await sleep(3200))) throw new BackendError("connection", ACTION.startSession);
            setComputer(computer.id, { state: "ready", deviceId, version: cloudComputers.get().data?.latestVersion, address: `wss://${computer.id}.on.boat.dev/link` });
            devices.push({ id: deviceId, name: computer.name, platform: "linux", version: cloudComputers.get().data?.latestVersion, createdAt: computer.createdAt, lastSeenAt: now(), capabilities: [...(demoDevices(t0).find((d) => d.id === CLOUD)?.capabilities ?? [])] });
            rebuild();
          } else if (!(await wake(deviceId, 3200))) throw new BackendError("connection", ACTION.startSession);
          progress({ step: "computer", done: true });
        }
        // Cloning: a repository only on GitHub, or a project the computer has no checkout of yet.
        const source = target.spaceId ? spaces.get(target.spaceId) : undefined;
        const repo = target.spaceId === undefined ? target.githubRepo : source?.githubRepo;
        if (spaceId === undefined && repo !== undefined) {
          progress({ step: "clone", done: false });
          if (!(await sleep(2600))) throw new BackendError("connection", ACTION.startSession);
          if (fails.has("clone")) throw new BackendError("rejected", ACTION.startSession, { detail: FAIL_DETAIL.clone });
          const name = repo.split("/").pop() ?? repo;
          spaceId = `sp-${name}-cloud-${uuid().slice(0, 6)}`;
          cwd = `/home/halterio/${name}`;
          spaces.set(spaceId, { id: spaceId, deviceId, path: cwd, gitDetected: true, repositoryId: `github.com/${repo}`, githubRepo: repo, createdAt: now() });
          rebuild();
          progress({ step: "clone", done: true });
        }
        progress({ step: "agent", done: false });
        await sleep(900);
      } else {
        input.onProgress?.({ step: "agent", done: false });
        await sleep(250);
      }
      chats.set(chatId, {
        id: chatId,
        deviceId,
        archived: false,
        createdAt: now(),
        roomGen: 2,
        spaceId,
        cwd,
        branch,
        config: rowConfig(input.config),
        parentChatId: input.parentChatId,
        title: input.prompt.trim().split("\n")[0]?.slice(0, 60),
        lastSeenAt: now(),
      });
      const s = ensure(chatId);
      rebuild();
      if (input.beforeRun) {
        try {
          await input.beforeRun({
            chatId,
            deviceId,
            async mutate(op) {
              check(ACTION.startSession, "mutate");
              if (op.op === "renameChat" && typeof op.title === "string") patchChat(chatId, { title: op.title });
              await sleep(120);
              return { ok: true };
            },
          });
        } catch (error) {
          chats.delete(chatId);
          rebuild();
          throw error;
        }
      }
      void s.handle.send({ text: input.prompt, attachments: input.attachments, images: input.images });
      input.onProgress?.({ step: "agent", done: true });
      return { chatId, deviceId };
    },

    catalog(deviceId) {
      let c = catalogs.get(deviceId);
      if (!c) catalogs.set(deviceId, (c = makeCatalog(deviceId)));
      return c;
    },

    async createProject(input) {
      const spaceId = uuid();
      await mutate(() => {
        spaces.set(spaceId, { id: spaceId, deviceId: input.deviceId, path: input.path, name: input.name, gitDetected: input.gitDetected ?? true, createdAt: now() });
      }, ACTION.addProject);
      return { spaceId };
    },
    renameProject: (spaceId, name) =>
      mutate(() => {
        const space = spaces.get(spaceId);
        if (space) spaces.set(spaceId, { ...space, name: name !== null && name.trim() !== "" ? name : undefined });
      }, ACTION.renameProject),
    removeProject: (spaceId) =>
      mutate(() => {
        spaces.delete(spaceId);
        for (const [id, chat] of chats) if (chat.spaceId === spaceId) chats.delete(id);
      }, ACTION.removeProject),
    renameSession: (chatId, title) => mutate(() => patchChat(chatId, { title }), ACTION.renameSession),
    async regenerateTitle(chatId) {
      check(ACTION.regenerateTitle, "mutate");
      if (!hostOnline(chatId)) throw offline(ACTION.regenerateTitle, chatId);
      // The title model reads the conversation: here, the first thing that was asked.
      await sleep(1600);
      const first = ensure(chatId).model.entries.find((e) => e.role === "user")?.parts.find((p) => p.kind === "text");
      const words = first && first.kind === "text" ? first.text.replace(/\s+/g, " ").trim().split(" ").slice(0, 6).join(" ") : "";
      if (words !== "") patchChat(chatId, { title: words.charAt(0).toUpperCase() + words.slice(1).replace(/[.,:;!?]+$/, "") });
      rebuild();
    },
    changeSection: (change) =>
      mutate(() => {
        if (change.action === "create") {
          if (!sections.some((x) => x.id === change.id)) sections = [...sections, { id: change.id, name: change.name, collapsed: false, sessionIds: [] }];
        } else if (change.action === "rename") {
          sections = sections.map((x) => (x.id === change.id ? { ...x, name: change.name } : x));
        } else if (change.action === "delete") {
          sections = sections.filter((x) => x.id !== change.id);
        } else {
          sections = sections.map((x) => ({ ...x, sessionIds: x.sessionIds.filter((id) => id !== change.sessionId) }));
          sections = sections.map((x) => (x.id === change.sectionId ? { ...x, sessionIds: [...x.sessionIds, change.sessionId] } : x));
          if (change.sectionId !== null) pinnedIds = pinnedIds.filter((id) => id !== change.sessionId);
        }
      }, ACTION.changeSection),
    // Settle and Reopen are also direct registry writes: they work with no computer online.
    async setSettled(chatId, settled) {
      if (conn === "offline") throw unroutable(settled ? ACTION.settleSession : ACTION.reopenSession);
      if (fails.has("mutate")) check(ACTION.settleSession, "mutate");
      await sleep(120);
      patchChat(chatId, { archived: settled });
      rebuild();
    },
    setSnooze: (chatId, until) =>
      mutate(() => {
        if (until === null || until <= 0) snoozes.delete(chatId);
        else snoozes.set(chatId, until);
      }, until === null ? ACTION.wakeSession : ACTION.snoozeSession),
    dismissContinuation: (chatId, link) => mutate(() => patchChat(chatId, { continuedTo: { ...link, dismissedAt: now() } }), ACTION.dismissContinuation),
    markSeen(chatId) {
      const chat = chats.get(chatId);
      if (!chat || (chat.lastSeenAt !== undefined && chat.lastSeenAt >= (chat.lastMessageAt ?? 0))) return;
      patchChat(chatId, { lastSeenAt: now() });
      rebuild();
    },
    setSessionConfig: (chatId, config: ChatConfig) => mutate(() => patchChat(chatId, { config: rowConfig(config) }), ACTION.changeAgent),
    setPinned: (chatId, pinned) =>
      mutate(() => {
        pinnedIds = pinned ? [...pinnedIds.filter((id) => id !== chatId), chatId] : pinnedIds.filter((id) => id !== chatId);
        if (pinned) sections = sections.map((x) => ({ ...x, sessionIds: x.sessionIds.filter((id) => id !== chatId) }));
      }, ACTION.changePin),
    deleteSession: (chatId) =>
      mutate(() => {
        chats.delete(chatId);
        sessionRows.delete(chatId);
        for (const [id, chat] of chats) if (chat.parentChatId === chatId) chats.delete(id);
      }, ACTION.deleteSession),

    renameComputer: (deviceId, name) =>
      mutate(() => {
        const at = devices.findIndex((d) => d.id === deviceId);
        const device = devices[at];
        if (device) devices[at] = { ...device, name };
      }, ACTION.renameComputer),
    async forgetComputer(deviceId) {
      if (deviceId === MAC) {
        throw new BackendError("rejected", ACTION.forgetComputer, { detail: "It’s the one this page is connected through." });
      }
      await mutate(() => {
        const at = devices.findIndex((d) => d.id === deviceId);
        if (at >= 0) devices.splice(at, 1);
      }, ACTION.forgetComputer);
    },

    async getPullRequest(_deviceId, url): Promise<ChangeRequestDetail> {
      check(ACTION.loadPullRequest, "pr");
      const detail = demoPullRequestDetail(t0);
      if (url === AUDIT_PR.url) return later(detail, 400);
      const summary = prLinks.find((l) => l.url === url)?.summary;
      if (!summary) throw new BackendError("notFound", ACTION.loadPullRequest);
      return later(
        {
          ...detail,
          title: summary.title,
          url: summary.url,
          number: summary.number,
          headRefName: summary.headRef,
          state: summary.state.toUpperCase(),
          body: "",
          comments: [],
          reviews: [],
          reviewThreads: [],
          files: [],
          ci: { state: "passed", totalCount: 3 },
          statusCheckRollup: detail.statusCheckRollup.slice(0, 3),
        },
        400,
      );
    },

    async uploadImage(deviceId, file, fileName) {
      check(ACTION.attach);
      const path = uploadPath(deviceId, fileName);
      uploads.set(path, file);
      return later({ path }, 300);
    },
    async readAttachment(_deviceId, path) {
      const stored = uploads.get(path);
      if (stored) return stored;
      const name = path.split("/").pop() ?? "image";
      const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="400" viewBox="0 0 640 400"><rect width="640" height="400" fill="#323543"/><rect x="230" y="60" width="180" height="280" rx="24" fill="#282a36" stroke="#4f505a"/><rect x="250" y="110" width="140" height="14" rx="7" fill="#f4f5fa"/><rect x="250" y="136" width="100" height="10" rx="5" fill="#a7aac1"/><rect x="250" y="270" width="140" height="36" rx="18" fill="#ff9f23"/><text x="320" y="376" text-anchor="middle" font-family="sans-serif" font-size="13" fill="#a7aac1">${name.replace(/[<&>]/g, "")}</text></svg>`;
      return later(new Blob([svg], { type: "image/svg+xml" }), 200);
    },

    cloud,
  };

  return backend;
}
