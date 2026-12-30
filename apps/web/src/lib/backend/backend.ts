// THE CONTRACT. `Backend` is the only interface UI code may import for data.
//
// Two implementations sit behind it:
//   - `LiveBackend` (src/lib/backend/live): the registry socket, relay links to engines and
//     the app server's /api routes. docs/design/web-app.md §3.
//   - `DemoBackend` (src/lib/backend/demo): scripted fixtures for `?demo=1`, screenshots and
//     UI tests.
//
// Conventions
//   - Everything live is a `ReadableStore` (src/lib/store.ts); read it with `useStore`.
//     Stores start their work when first subscribed and stop when the last subscriber
//     leaves, so a component only subscribes to what it shows. Getting a handle
//     (`backend.session(id)`, `backend.catalog(id)`) is free and returns the same object
//     for the same id.
//   - Everything one-shot is a method returning a Promise that rejects with a
//     `BackendError`; `error.message` is the sentence to show ("Couldn’t …").
//   - "RPC:" in a doc comment names the engine call a LiveBackend makes (specs/
//     relay-surface.md). "home" = the home engine; "host" = the session's own device when
//     its link is up, else the home engine with `targetDeviceId`.
//   - Ids: `chatId` is a session id, `spaceId` a project id on one device, `deviceId` a
//     computer. The client mints chat and message ids (UUID v4).
//
// What works with what online (docs/design/web-app.md §3.1)
//   - Nothing online: `workspace` (registry), `markSeen`, `setSettled`. Everything else
//     rejects with code `noComputer`; a transcript reads `unavailable` unless it was
//     loaded earlier in this tab; `SessionActivity.sendBlocked` says why sending is off.
//   - A home engine online, the session's host offline: all of the above, every mutation,
//     the transcript and queue (the home engine syncs the session's doc), and sends: the
//     command is durable and the bubble reads "Queued". Calls that only the host can
//     answer (diff, checkout, catalogs, uploads, remove/send-now/steer-now on queued
//     rows, stop) reject with `deviceOffline`.
//   - The host online: everything. When the host is the only computer online it is also
//     the home engine.
//   - A Cloud computer is reached through the home engine and is `asleep` when stopped:
//     reading does not wake it; sending, starting a session and `wakeHost` do.

import type { AccountLockView } from "./live/device";
export type { AccountDevice, AccountLockView, ApproverDevice, PendingDevice } from "./live/device";
import type { AgentUse, AgentUseNow } from "../model/cloud-use";
import type { ReadableStore } from "../store";
import type {
  ChangeRequestDetail,
  ChatCheckout,
  ChatConfig,
  ChatLink,
  CheckoutChangeRequestStatus,
  CheckoutDiff,
  CheckoutDiffStat,
  CloudComputers,
  CloudProviders,
  CloudUse,
  CommandStatusValue,
  ContextUsage,
  DiffMode,
  FileDiffText,
  FileSearchMatch,
  FolderListing,
  GithubRepo,
  HarnessDescriptor,
  HarnessId,
  InputPart,
  Model,
  QueuedMessage,
  ReplayBaseline,
  Repo,
  RepoRef,
  LimitResumeAction,
  SecretRequest,
  SessionMessageEntry,
  Skill,
  SlashCommand,
  UserInputAnswer,
} from "../model/types";
import type { CheckoutPlan, DevicePresence, WorkspaceSnapshot } from "../model/view";
import { BackendError } from "./errors";

export { ACTION, BackendError, userError } from "./errors";
export type { BackendErrorCode } from "./errors";

// ───────────────────────────── shared shapes ─────────────────────────────

/** A value fetched on demand. `data` survives a failed or in-flight refresh. */
export interface Loadable<T> {
  status: "idle" | "loading" | "ready" | "error";
  data?: T;
  error?: BackendError;
}

export const IDLE: Loadable<never> = { status: "idle" };
export const LOADING: Loadable<never> = { status: "loading" };

// ───────────────────────────── auth ─────────────────────────────

export interface User {
  id: string;
  email: string;
  name?: string;
}

export interface Org {
  id: string;
  name: string;
}

/** From the app server's `GET /api/session` (registry-and-bff §B4). */
export type AuthState =
  | { status: "loading" }
  /** `signInAvailable: false` = sign-in is not set up on this server. `message` = why a session ended. */
  | { status: "signedOut"; signInAvailable: boolean; message?: string }
  /** Signed in, no workspace chosen: show the workspace picker. */
  | { status: "needsWorkspace"; user: User; orgs: Org[] }
  | { status: "signedIn"; user: User; org: Org };

/**
 * An edit to the sidebar's custom sections (`SidebarSectionChange`, crates/proto
 * sidebar_pins.rs). Sections sync to every device. A session is in at most one section,
 * and pinning it takes it out.
 */
export type SidebarSectionChange =
  /** Mint the id yourself (UUID v4). A section shows once it has a session. */
  | { action: "create"; id: string; name: string }
  | { action: "rename"; id: string; name: string }
  /** Its sessions go back to the list. */
  | { action: "delete"; id: string }
  /** Move a session into a section; `sectionId: null` takes it out of every section. */
  | { action: "assign"; sessionId: string; sectionId: string | null };

// ───────────────────────────── connection ─────────────────────────────

/**
 * The registry socket. `reconnecting` is reported only after 4 s of continuous
 * disconnection; `offline` when the browser has no network.
 */
export type RegistryStatus = "connecting" | "connected" | "reconnecting" | "offline";

/** A relay link to one engine. `backoff` = recent dials failed; it retries on its own. */
export type LinkStatus = "idle" | "connecting" | "connected" | "offline" | "backoff";

export interface HomeEngineState {
  /** The engine used for account-wide calls (`Mutate`, Cloud, forwarding). Null = none online. */
  deviceId: string | null;
  status: "none" | "connecting" | "connected" | "unreachable";
  /** Online computers that can be the home engine, best first (most recently seen desktop). */
  choices: string[];
  /** The person picked it (`setHomeEngine`), rather than the app. */
  pinned: boolean;
}

export interface ConnectionState {
  /** `navigator.onLine`. */
  browserOnline: boolean;
  registry: RegistryStatus;
  home: HomeEngineState;
  /** deviceId → relay link, for the devices the app has dialed. Per-device online is `DeviceView.presence`. */
  links: ReadonlyMap<string, LinkStatus>;
  /**
   * This browser can't hold a non-extractable WebCrypto key (no X25519 or Ed25519), so it
   * can't reach computers that take only Direct Link through the relay. Nothing falls back
   * to plaintext for them.
   */
  insecureBrowser?: boolean;
}

/** What the shell says when this browser can't connect securely. */
export const INSECURE_BROWSER_NOTICE = "This browser can’t connect securely. Use a recent version of Chrome, Edge, Firefox or Safari.";

/** The one-line connection notice for the shell, or undefined when all is well. */
export function connectionNotice(c: ConnectionState): string | undefined {
  if (!c.browserOnline || c.registry === "offline") return "Offline — messages will send when you’re back online.";
  if (c.registry === "reconnecting") return "Reconnecting…";
  if (c.insecureBrowser) return INSECURE_BROWSER_NOTICE;
  return undefined;
}

// ───────────────────────────── a session ─────────────────────────────

/** A user message sent from this tab that the host has not echoed yet. */
export interface PendingSend {
  /** Also the id of its optimistic entry in `TranscriptState.entries`. */
  messageId: string;
  state:
    | "sending" // "Sending"
    | "queued" // host offline: "Queued — will send automatically"
    | "startingCloud" // "Starting a Cloud machine"
    | "wakingCloud" // "Waking the Cloud machine"
    | "failed"; // "Not delivered — click to retry"
  error?: BackendError;
}

export interface TranscriptState {
  /**
   * `loading`: nothing yet. `ready`: `entries` is current (or the last loaded copy while
   * `hostOffline`). `unavailable`: never loaded and cannot be (`error` says why; with
   * `hostOffline` show "{hostName} is offline").
   */
  phase: "loading" | "ready" | "unavailable";
  /** Host entries followed by this tab's optimistic sends. Unchanged entries keep identity. */
  entries: readonly SessionMessageEntry[];
  /** Optimistic sends, by message id. Draw their bubbles at 65% opacity with the state line. */
  pendingSends: readonly PendingSend[];
  /** Only the last 128 entries are loaded so far; older ones arrive in a moment. */
  historyPending: boolean;
  /**
   * The session's computer cannot be reached right now (offline, or an asleep Cloud
   * computer). `entries` may be behind when the home engine cannot follow the session
   * either.
   */
  hostOffline: boolean;
  /** For "{hostName} is offline". */
  hostName: string;
  /**
   * Why: `offline` reads "{hostName} is offline"; `asleep` is a stopped Cloud computer
   * (offer `wakeHost`); `unknown` while presence is not settled (show nothing yet).
   */
  hostPresence: DevicePresence;
  /** `wakeHost` or a send is starting the Cloud computer: "Waking the Cloud computer". */
  hostWaking: boolean;
  contextUsage: ContextUsage | null;
  /** Content that is history: do not animate it as newly streamed. UTF-8 byte lengths. */
  replayBaseline: ReplayBaseline | null;
  error?: BackendError;
}

export interface QueueState {
  status: "loading" | "ready" | "unavailable";
  /** Send order. */
  items: readonly QueuedMessage[];
}

/** The unresolved question that replaces the composer. */
export interface PendingQuestion {
  entryId: string;
  requestId: string;
  part: InputPart;
  /** An answer was sent and the host has not resolved it yet: hide the panel (it re-shows after 2 s if still unresolved). */
  answering: boolean;
}

/**
 * A command's life: `pending` until the host takes it (at once when it is online, when
 * it next comes online otherwise; a command expires after 24 h), then `applied` or
 * `rejected`. `expired`, `superseded` and `cancelled` also end it without running.
 */
export interface LastCommand {
  commandId: string;
  kind: "run" | "steer" | "interrupt" | "respondInput";
  /** The message a `run` or `steer` carries: the `PendingSend` with this id. */
  messageId?: string;
  /** Null while unknown to the engine that was asked. */
  status: CommandStatusValue | null;
  /** The host's reason for `rejected`, as a sentence to show. */
  resolution?: string;
}

/** What the composer needs to decide between Send, Queue and Stop. */
export interface SessionActivity {
  /** The native run is live (working or awaiting input) or a send is pending: the button queues, Stop shows. */
  busy: boolean;
  /** A send from this tab is between `QueueCommand`'s reply and the host picking it up. */
  sending: boolean;
  /**
   * Why a message cannot be sent or queued at all right now, as a sentence ("None of your
   * computers is online. Messages can be sent when one is."). Undefined when it can.
   * Disable the button and show this; keep the draft.
   */
  sendBlocked?: string;
  /** A stop was sent and the run is still live: show the Stop button as busy. */
  stopping: boolean;
  /** False when the host or the connected engine lacks `message-queue-v1`. */
  canQueue: boolean;
  /** Why not, as a sentence ("Update Halterio on the session’s computer to queue messages during a response."). */
  queueBlocked?: string;
  /** The agent steers mid-turn: show Steer on queued rows. */
  canSteer: boolean;
  /** Start of the live turn, epoch ms: for the working line's elapsed time. */
  turnStartedAt?: number;
  /** The most recent command this tab issued for the session. RPC: `GetCommandStatus` (home). */
  lastCommand?: LastCommand;
}

/** A file (an image or any other) picked, pasted or dropped in the composer, not uploaded yet. */
export interface ImageUpload {
  file: Blob;
  /** File name with its extension, e.g. `shot.png`. */
  name: string;
}

export interface MessageInput {
  /** The text as typed. The backend adds the attachment trailer (`withAttachments`). */
  text: string;
  /** Host paths from `Backend.uploadImage` on the session's computer. */
  attachments?: string[];
  /**
   * Files the backend uploads to the computer that will run the agent before it sends
   * (images or not, at most 32 MiB each). Use this when that computer is not known yet (a new session
   * on Cloud) or to keep the composer simple; a failed upload fails the send and nothing
   * is created. Their paths join `attachments`.
   */
  images?: readonly ImageUpload[];
  /**
   * Agent settings for this run. Defaults to the session's config. A change is also saved
   * (`setSessionConfig`) so the pickers stay in step. `config.autoApprove` rides the run
   * only (the chat row has no such field): pass it on every send that should have it.
   */
  config?: ChatConfig;
}

export interface DiffScope {
  /** `""` working tree vs HEAD; `branch` vs the merge base; `turn` the latest turn; `commit` one commit. */
  mode: DiffMode;
  /** Required for `branch`. */
  baseRef?: string;
  /** Required for `commit`. */
  commitSha?: string;
}

/**
 * One session: live stores and the actions on it. Works for side chats too. Calls reject
 * with a `BackendError`; sends also leave a `PendingSend` in the transcript to retry.
 */
export interface SessionHandle {
  readonly chatId: string;

  /** RPC: `WatchDocMessages {chatId, openingTail: true}` (host, else home). Resubscribes on desync, 2 s after a failure. */
  readonly transcript: ReadableStore<TranscriptState>;
  /** RPC: `WatchQueue {chatId}` (host, else home). */
  readonly queue: ReadableStore<QueueState>;
  /** Derived from the transcript: the newest unresolved `input` part. */
  readonly question: ReadableStore<PendingQuestion | null>;
  /** Derived from the workspace row, device capabilities and this tab's sends. */
  readonly activity: ReadableStore<SessionActivity>;
  /** RPC: `WatchCheckoutDiffStats` (host), joined by the session's `checkoutId`/`cwd`. Null = no changes or unknown. */
  readonly diffStat: ReadableStore<CheckoutDiffStat | null>;
  /** RPC: `WatchCheckoutChangeRequest {cwd, branch?}` (host). `data.changeRequest: null` = looked up, none. */
  readonly pullRequest: ReadableStore<Loadable<CheckoutChangeRequestStatus>>;
  /**
   * Open secret cards of this session: the agent is waiting for a secret. The browser
   * cannot answer one (refused over the account relay): show the card with "Answer this
   * on {hostName}". Empty when none or unknown. RPC: `WatchSecretRequests {chatId}` (host).
   */
  readonly secretRequests: ReadableStore<readonly SecretRequest[]>;

  /**
   * Send while the agent is idle. Adds an optimistic user entry at once and resolves when
   * an engine accepted the command. With the host offline the command is durable: the
   * entry reads "Queued — will send automatically". With no engine online it rejects
   * (`noComputer`) and the entry reads `failed`; so does a command the host rejects later
   * (`PendingSend.error` carries the host's reason, `activity.lastCommand` the status).
   * A `queued` send cannot be withdrawn from the browser.
   * RPC: `QueueCommand {chatId, command: {kind: "run", messageId, request}}` (home, no
   * target; `targetDeviceId` for a session on a Cloud computer, which wakes it).
   */
  send(input: MessageInput): Promise<void>;
  /**
   * Queue while the agent is busy. No optimistic entry: the queue store is the echo.
   * RPC: `QueueMessage {chatId, text, attachments?, holdForTurnEnd: true}`.
   */
  queueMessage(input: Pick<MessageInput, "text" | "attachments">): Promise<{ id: string }>;
  /** Steer the live turn with new text. RPC: `QueueCommand {command: {kind: "steer", prompt, messageId}}`. */
  steer(text: string): Promise<void>;
  /** Stop the agent. RPC: `QueueCommand {command: {kind: "interrupt"}}`. */
  stop(): Promise<void>;
  /** Answer a question or approval. RPC: `QueueCommand {command: {kind: "respondInput", requestId, answers}}`. */
  respond(requestId: string, answers: UserInputAnswer[]): Promise<void>;
  /**
   * Act on a turn a plan limit stopped (`SessionView.session.lastTurnOutcome.limit`):
   * resume it now, or cancel the automatic resume. RPC: `LimitResume {chatId, action}` (host).
   */
  limitResume(action: LimitResumeAction): Promise<void>;
  /**
   * Start the session's Cloud computer when `transcript.hostPresence` is `asleep`.
   * Resolves when it is reachable; `hostWaking` is true meanwhile. Rejects with
   * `unsupported` for a computer that is not a Cloud computer.
   * RPC: `ListHarnesses {targetDeviceId, wakeCloudComputer: true}` (home).
   */
  wakeHost(): Promise<void>;
  /** Retry a `failed` pending send. */
  retrySend(messageId: string): Promise<void>;
  /** Drop a `failed` pending send and its optimistic entry; returns its text for the draft. */
  discardSend(messageId: string): string | undefined;

  /** Empty text deletes. RPC: `UpdateQueuedMessage {chatId, id, text}`. */
  updateQueued(id: string, text: string): Promise<void>;
  /** RPC: `RemoveQueuedMessage {chatId, id}` (host). */
  removeQueued(id: string): Promise<void>;
  /** RPC: `MoveQueuedMessage {chatId, id, toIndex}`. */
  moveQueued(id: string, toIndex: number): Promise<void>;
  /** Interrupt, then send this row. RPC: `SendQueuedMessageNow {chatId, id}` (host). */
  sendQueuedNow(id: string): Promise<void>;
  /** Steer this row into the live turn. RPC: `SteerQueuedMessageNow {chatId, id}` (host). */
  steerQueuedNow(id: string): Promise<void>;

  /** RPC: `GetChatCheckout {chatId}` (host). */
  getCheckout(): Promise<ChatCheckout>;
  /** The session's diff. RPC: `GetCheckoutDiff {cwd, mode, baseRef?, chatId, commitSha?}` (host). */
  getDiff(scope?: DiffScope): Promise<CheckoutDiff>;
  /**
   * Both sides of one file, for a full-file or split view. Pass the scope the diff was
   * fetched with. `stale: true` = the diff moved: call `getDiff` again.
   * RPC: `GetCheckoutFileDiffText {checkoutId, cwd, path, mode, baseRef?, chatId?, commitSha?, diffChecksum}` (host).
   */
  getFileDiffText(req: { path: string; diff: Pick<CheckoutDiff, "checkoutId" | "cwd" | "checksum">; scope?: DiffScope }): Promise<FileDiffText>;
}

// ───────────────────────────── per-device catalogs ─────────────────────────────

/** Where a lookup is rooted. With none set the root is the host's home folder. */
export interface CatalogScope {
  chatId?: string;
  spaceId?: string;
  path?: string;
}

/** What one computer offers: agents, models, commands, files, folders, repositories. */
export interface DeviceCatalog {
  readonly deviceId: string;

  /** Agents on the device. RPC: `ListHarnesses {readinessProbe: true}` (the link's readiness probe). */
  readonly agents: ReadableStore<Loadable<HarnessDescriptor[]>>;
  /** Models of an agent, with reasoning ladders and options. RPC: `ListModels {harness}` (up to 100 s). */
  models(agent: HarnessId): ReadableStore<Loadable<Model[]>>;
  /** Refetch the model list. RPC: `ListModels {harness, force: true}`. */
  refreshModels(agent: HarnessId): Promise<void>;

  /** RPC: `ListSkills {harness, chatId?, spaceId?, path?}`. */
  listSkills(agent: HarnessId, scope?: CatalogScope): Promise<Skill[]>;
  /** RPC: `ListCommands {harness, chatId?, spaceId?, path?}`. */
  listCommands(agent: HarnessId, scope?: CatalogScope): Promise<SlashCommand[]>;
  /**
   * For @ mentions. Paths are workspace-relative; at most 256 characters of query. An
   * empty query with a `chatId` returns files the session touched recently.
   * RPC: `SearchFiles {query, chatId?, spaceId?, path?}`.
   */
  searchFiles(query: string, scope?: CatalogScope): Promise<FileSearchMatch[]>;

  /** Browse folders to add a project; no path = the home folder. RPC: `ListFolders {path?}`. */
  listFolders(path?: string): Promise<FolderListing>;
  /** Repositories the device knows. RPC: `ListRepos`. */
  listRepos(): Promise<Repo[]>;
  /** Refs with their worktrees, for the branch chip. RPC: `ListRefs {repoPath}`. */
  listRefs(repoPath: string): Promise<RepoRef[]>;
  /** RPC: `ListBranches {repoPath}`. */
  listBranches(repoPath: string): Promise<string[]>;
}

// ───────────────────────────── new session ─────────────────────────────

export type NewSessionTarget =
  /** In a project, on the device that owns `spaceId`. */
  | {
      kind: "project";
      spaceId: string;
      /** From `checkoutPlan(kind, pickedRef)` in src/lib/model/view.ts. */
      checkout: CheckoutPlan;
    }
  /**
   * On a Cloud computer, through the home engine. `spaceId` is the project to clone, if
   * any; with none, `githubRepo` (`owner/name`) is a GitHub repository to clone there
   * (`spaceId` wins when both are given). The computer is `computerDeviceId` once it is
   * paired, else `cloudComputerId` (`cc-…`, from `CloudApi.computers`); the home engine
   * starts, wakes or pairs it within the call.
   */
  | { kind: "cloud"; spaceId?: string; githubRepo?: string; branch?: string; computerDeviceId?: string; cloudComputerId?: string }
  /**
   * No project: a scratch folder on the device, or `cwd` there (a side chat runs in its
   * parent's folder).
   */
  | { kind: "none"; deviceId: string; cwd?: string };

export interface NewSessionInput {
  prompt: string;
  /** Host paths from `Backend.uploadImage` on the target device. */
  attachments?: string[];
  /** Images the backend uploads to the target once it is known (see `MessageInput.images`). */
  images?: readonly ImageUpload[];
  config: ChatConfig;
  target: NewSessionTarget;
  /**
   * List it under this session as a side chat. It starts empty, as the desktop's New side
   * chat does; `sideChat.fork` makes one that carries the parent's conversation. The side
   * chat surface builds the rest from the parent (`sideChatTarget`, src/ui/surfaces/side-chat).
   */
  parentChatId?: string;
  /** Mint the ids yourself to show the session before the call resolves. */
  chatId?: string;
  /**
   * Between creating the session and queueing its first run (a new bug: name it, add it to
   * the Hive, so its first run already leads). `mutate` sends a `Mutate` to the engine that
   * created the session. A failure here undoes the session; with this set, a failed
   * `createChat` fails the call too, since there would be nothing to name.
   */
  beforeRun?: (session: { chatId: string; deviceId: string; mutate: (op: Record<string, unknown>) => Promise<unknown> }) => Promise<void>;
  /**
   * Progress while the call is pending, from real state only: a step starts
   * (`done: false`) and finishes (`done: true`). A step that does not apply is never
   * reported. The canvas's Cloud card (src/ui/new-session/cloud-boot.ts) is drawn from it.
   */
  onProgress?: (event: NewSessionProgress) => void;
}

/**
 * The steps of starting a session:
 *   - `computer`: starting or waking the Cloud computer; done when it is online or
 *     `createChat` returns. Only for Cloud, and only when the computer was not online.
 *   - `clone`: cloning the project or repository on the Cloud computer; done when
 *     `createChat` returns.
 *   - `agent`: creating the session and queueing its first run; done when it is queued.
 */
export type NewSessionStep = "computer" | "clone" | "agent";
export interface NewSessionProgress {
  step: NewSessionStep;
  done: boolean;
}

/** `ListGithubRepos`, or GitHub not connected for Cloud (the engine's `github_not_connected:` error), with its readable text. */
export type GithubRepoListing = { status: "ok"; repos: GithubRepo[] } | { status: "notConnected"; message: string };

export interface NewSessionResult {
  chatId: string;
  /** The device that hosts it (for Cloud: the computer that was picked). */
  deviceId: string;
}

// ───────────────────────────── Cloud ─────────────────────────────

/** A sign-in at a provider that has started. */
export interface ProviderSignIn {
  flowId: string;
  /** The provider's page, always https. */
  url: string;
  /** How often to ask how it went. */
  intervalSecs: number;
  /** Unix ms. */
  expiresAt: number;
}

export interface ProviderSignInState {
  state: "pending" | "connected" | "failed";
  error?: string;
}

/**
 * Cloud through the home engine (WA7). With no computer online the reads, start, stop,
 * add and update go to the edge through the app server's proxy; Connect, Delete, GitHub
 * repositories and branches reject with code `noComputer`. The cloud providers always go
 * straight to the edge: connecting one works with no computer online, and a key never
 * passes through an engine.
 */
export interface CloudApi {
  /** Cloud computers, how many there may be, and the sizes. RPC: `CloudComputers` (home); polled while one is in a transitional state. */
  readonly computers: ReadableStore<Loadable<CloudComputers>>;
  /** The cloud providers and the person's connected accounts. `GET /cloud/{org}/providers` (edge). */
  readonly providers: ReadableStore<Loadable<CloudProviders>>;
  /**
   * How the person's agents use Cloud, with what runs now and the edge's warning: `use` of
   * its last Cloud answer (`computers`, `sandbox.list`). Undefined until one came, and on an
   * edge from before the setting, whose `limit`s still count.
   */
  readonly use: ReadableStore<AgentUseNow | undefined>;
  /** Change some of it, with the person's own sign-in. `PUT /cloud/{org}/use` (edge). */
  setUse(patch: Partial<AgentUse>): Promise<void>;
  /** Refetch the computers and the providers. */
  refresh(): Promise<void>;
  /** RPC: `CloudComputerStart {id}` (home). */
  startComputer(computerId: string): Promise<void>;
  /** RPC: `CloudComputerStop {id}` (home). */
  stopComputer(computerId: string): Promise<void>;
  /**
   * RPC: `CloudComputerAdd {machine?}` (home). With `provider` (chosen among several) it
   * goes to the edge: an older engine would drop the choice and make it somewhere else.
   */
  addComputer(machine?: string, provider?: string): Promise<void>;
  /** RPC: `CloudComputerDelete {id}` (home). */
  removeComputer(computerId: string): Promise<void>;
  /**
   * Move a running Cloud computer to the latest release (`cloudComputerCanUpdate`); it
   * reads `updating`, then `ready`. RPC: `CloudComputerUpdate {id}` (home).
   */
  updateComputer(computerId: string): Promise<void>;
  /**
   * Pair the home engine with a running Cloud computer, so sessions can run on it from
   * here (`cloudComputerUse` reads `notConnected` until then). The computer then shows up
   * in `workspace.devices`. RPC: `CloudComputerConnect {id}` (home).
   */
  connectComputer(computerId: string): Promise<void>;
  /** Connect with an API key. The key is sent once and never kept. `PUT …/providers/{id}` (edge). */
  connectProvider(provider: string, key: string): Promise<void>;
  /** Start signing in at the provider: a page to open in a new tab. `POST …/providers/{id}/connect` (edge). */
  signInToProvider(provider: string): Promise<ProviderSignIn>;
  /** How that sign-in is going; `connected` has reloaded `providers`. `GET …/providers/flows/{flowId}` (edge). */
  providerSignInState(flowId: string): Promise<ProviderSignInState>;
  /** Where new Cloud computers or new sandboxes go. `POST …/providers/default` (edge). */
  setDefaultProvider(use: CloudUse, connectionId: string): Promise<void>;
  /**
   * Rejects with `refusal.code` `machines_left` while Halterio has machines in the
   * account; `forget` disconnects anyway and leaves them there. `DELETE …/providers/{id}` (edge).
   */
  disconnectProvider(provider: string, options?: { forget?: boolean }): Promise<void>;
  /**
   * The GitHub repositories Cloud can clone (the GitHub App's installations), most
   * recently pushed first. GitHub not connected is a result, not a failure.
   * RPC: `ListGithubRepos {query?}` (home).
   */
  githubRepos(query?: string): Promise<GithubRepoListing>;
  /** A GitHub repository's branches, the default first and `current`. RPC: `ListCloudBranches {repo, defaultBranch?}` (home). */
  cloudBranches(repo: string, defaultBranch?: string): Promise<RepoRef[]>;
}

// ───────────────────────────── surface APIs ─────────────────────────────

/**
 * The calls a right-pane surface needs beyond the ones above (terminal, files, screen,
 * side chat, commit…). Each API is its own set of files, and one line in each of three
 * shared files (apps/web/README.md, "Adding a surface"):
 *
 *   src/lib/backend/apis/<name>.ts        its interface and types (UI code may import them)
 *   src/lib/backend/live/apis/<name>.ts   `export function <name>(deps: LiveApiDeps): <Name>Api`
 *   src/lib/backend/demo/apis/<name>.ts   `export function <name>(deps: DemoApiDeps): <Name>Api`, on fixtures
 *
 *   here:                     readonly <name>: import("./apis/<name>").<Name>Api;
 *   live/apis/index.ts:       export { <name> } from "./<name>";
 *   demo/apis/index.ts:       export { <name> } from "./<name>";
 *
 * The typecheck fails until both backends have it. Use it as `backend.<name>`.
 *
 * Each planned API has a slot line here and in both index files: replace yours with your
 * line and keep the blank lines around it, so APIs added in parallel merge cleanly.
 */
export interface SurfaceApis {
  readonly terminal: import("./apis/terminal").TerminalApi;

  readonly files: import("./apis/files").FilesApi;

  readonly screen: import("./apis/screen").ScreenApi;

  readonly sideChat: import("./apis/sideChat").SideChatApi;

  readonly commit: import("./apis/commit").CommitApi;

  readonly pullRequestComments: import("./apis/pullRequestComments").PullRequestCommentsApi;

  readonly pullRequestHandoff: import("./apis/pullRequestHandoff").PullRequestHandoffApi;

  readonly servers: import("./apis/servers").ServersApi;

  readonly hive: import("./apis/hive").HiveApi;

  readonly updates: import("./apis/updates").UpdatesApi;

  readonly sandbox: import("./apis/sandbox").SandboxApi;

  /** The Halterio bot for the signed-in account: Settings → Integrations. */
  readonly bot: import("./apis/bot").BotApi;
}

// ───────────────────────────── the backend ─────────────────────────────

/** Account lock (docs/design/one-connection-model.md §6): this browser as a device that
 * waits for an approval, or approves the ones that wait, and the account's devices
 * (`view.devices`, Settings → Account). The demo's is scripted (`?demoLock=`). */
export interface AccountLockApi {
  readonly view: ReadableStore<AccountLockView>;
  /** Approve `deviceId` with the join code the person compared (MB-3): refused when the
   * device's listed keys no longer give that code. */
  approve(deviceId: string, joinCode: string): Promise<void>;
  deny(deviceId: string): Promise<void>;
  recover(code: string): Promise<void>;
  /** Turn it on (every listed device stays approved); the recovery code, shown once. */
  enable(): Promise<string>;
  /** Turn it off (this browser must be approved): signing in is enough to join again. */
  disable(): Promise<void>;
  /** Accept a lock this browser held back, turned on by a device it didn't know (F3-4). */
  acceptLock(sig: string): Promise<void>;
}

export interface Backend extends SurfaceApis {
  readonly kind: "demo" | "live";
  /** Account lock (P5). */
  readonly accountLock?: AccountLockApi;

  /** Begin: read the session, open sockets. Call once, after mount. */
  start(): void;
  /** Close every socket and timer. */
  dispose(): void;

  // ── auth ──

  readonly auth: ReadableStore<AuthState>;
  /** Navigate to the sign-in page (`/auth/sign-in?next=`). */
  signIn(opts?: { next?: string; signUp?: boolean }): void;
  /** `POST /auth/sign-out`, drop every socket, then `auth` reads signedOut. Never an engine's `SignOut`. */
  signOut(): Promise<void>;
  /** `POST /api/workspace {organizationId}`, for the `needsWorkspace` state. */
  selectWorkspace(orgId: string): Promise<void>;
  /** `POST /api/workspace {name}`: create a workspace (1–80 characters) and use it. */
  createWorkspace(name: string): Promise<void>;
  /** The person's workspaces, for a switcher (`selectWorkspace` switches). `GET /api/workspaces`. */
  listWorkspaces(): Promise<{ orgs: Org[]; current: string | null }>;

  // ── connection ──

  readonly connection: ReadableStore<ConnectionState>;
  /** Pick the home engine; null returns the choice to the app. Persisted per browser. */
  setHomeEngine(deviceId: string | null): void;
  /** Redial now (the "Reconnecting…" notice's action). */
  reconnect(): void;

  // ── workspace ──

  /**
   * Devices, projects and sessions with their derived status, preferences, pins and
   * pull-request links. Source: the registry room, merged with what the home engine
   * reports (its paired Cloud computers). Re-derived at least once a second while
   * anything can expire (staleness, presence, snooze), and emitted only on change.
   * Lay it out with `buildSidebar` (src/lib/model/view.ts).
   */
  readonly workspace: ReadableStore<WorkspaceSnapshot>;

  // ── sessions ──

  /** The handle for a session or side chat. Same object for the same id; costs nothing until a store is subscribed. */
  session(chatId: string): SessionHandle;
  /**
   * The full output of a tool call whose part carries an `outputRef`, or the JSON of a
   * `ToolDiff` for a `diffRef`. Only sessions from before August 2026 have them: offer
   * "Show full output" only when the ref is present. RPC: `FetchToolBlob {blobRef}` (home).
   */
  readToolBlob(blobRef: string): Promise<string>;
  /**
   * A subagent's transcript, from a tool part's `subagentRef`.
   * RPC: `WatchDocMessages {chatId: subagentRef}` on the parent session's host.
   */
  subagentTranscript(chatId: string, subagentRef: string): ReadableStore<TranscriptState>;

  /**
   * Create a session and send its first message (relay-surface §5.2). Resolves once an
   * engine accepted the first run, with the session already in `workspace`; rejects with
   * nothing left behind, so the caller keeps the draft.
   * RPC: `Mutate createChat` then `QueueCommand run` (home; `targetDeviceId` for Cloud),
   * then `TakeProjectActionSetup` polling for a new worktree.
   */
  createSession(input: NewSessionInput): Promise<NewSessionResult>;

  // ── catalogs ──

  /** Agents, models, commands, files, folders and repositories of one computer. */
  catalog(deviceId: string): DeviceCatalog;

  // ── mutations (all through the home engine's `Mutate` unless noted) ──

  /** Add a folder on a device as a project. RPC: `Mutate createSpace {spaceId, deviceId, path, name, gitDetected}`. */
  createProject(input: { deviceId: string; path: string; name?: string; gitDetected?: boolean }): Promise<{ spaceId: string }>;
  /** Null or blank returns the project to its folder's name. RPC: `Mutate renameSpace {spaceId, name}`. */
  renameProject(spaceId: string, name: string | null): Promise<void>;
  /** Removes the project and its sessions from the sidebar; files stay. RPC: `Mutate deleteSpace`. */
  removeProject(spaceId: string): Promise<void>;

  /** RPC: `Mutate renameChat {chatId, title}`. */
  renameSession(chatId: string, title: string): Promise<void>;
  /**
   * Have the title model write the session a new title from its conversation; the new
   * title arrives through `workspace`. Up to two minutes. Rejects with `deviceOffline`
   * when the session's computer is not online. RPC: `RegenerateChatTitle {chatId}` (host).
   */
  regenerateTitle(chatId: string): Promise<void>;
  /** Settle (archive) or reopen. RPC: `Mutate setChatArchived`, and a direct registry op so it works with no computer online. */
  setSettled(chatId: string, settled: boolean): Promise<void>;
  /** Snooze until an epoch-ms time; null wakes now. RPC: `Mutate setChatSnooze {chatId, until?}`. */
  setSnooze(chatId: string, until: number | null): Promise<void>;
  /**
   * Put away "This work went on in …" on a session, for good: `link` is written with the
   * time, also when it was only worked out (`wentOn`), so that can't bring the line back.
   * RPC: `Mutate setChatContinuedTo {chatId, to}`.
   */
  dismissContinuation(chatId: string, link: ChatLink): Promise<void>;
  /** Clears "Done" on every device. Call when a session is opened. A direct registry op (`chats.lastSeenAt`): never wakes anything. */
  markSeen(chatId: string): void;
  /** Save the agent, model, effort and options. RPC: `Mutate setChatConfig {chatId, config}`. */
  setSessionConfig(chatId: string, config: ChatConfig): Promise<void>;
  /** RPC: `Mutate changeSidebarPin {change: {action: "pin" | "unpin", sessionId}}`. */
  setPinned(chatId: string, pinned: boolean): Promise<void>;
  /**
   * Create, rename or delete a custom section, or move a session in or out of one
   * (`WorkspaceSnapshot.sections`; only when `preferences.pinsReady`).
   * RPC: `Mutate changeSidebarPin {change: {action: "section", change}}`.
   */
  changeSection(change: SidebarSectionChange): Promise<void>;
  /** RPC: `Mutate deleteChat {chatId}`. */
  deleteSession(chatId: string): Promise<void>;

  // ── computers ──

  /** RPC: `Mutate renameDevice {deviceId, name}`. */
  renameComputer(deviceId: string, name: string): Promise<void>;
  /**
   * Remove a computer that is no longer used from the list. It comes back if Halterio
   * starts on it again; the home engine refuses its own. RPC: `Mutate removeDevice {deviceId}`.
   */
  forgetComputer(deviceId: string): Promise<void>;

  // ── pull requests ──

  /**
   * A pull request's detail: checks, reviews, files. Needs `gh` on the device.
   * RPC: `GetChangeRequest {url, refresh?}` on `deviceId`.
   */
  getPullRequest(deviceId: string, url: string, opts?: { refresh?: boolean }): Promise<ChangeRequestDetail>;

  // ── attachments ──

  /**
   * Upload a file (an image or any other) to the device that will run the agent; returns
   * its path there, to pass as `attachments`. At most 32 MiB (`attachmentFits`).
   * RPC: `UploadChunk` × n, `UploadCommit` on `deviceId`.
   */
  uploadImage(deviceId: string, file: Blob, fileName: string): Promise<{ path: string }>;
  /** Fetch an image part or attachment for display. RPC: `ReadAttachmentChunk {path, offset}` on `deviceId`. */
  readAttachment(deviceId: string, path: string): Promise<Blob>;

  // ── Cloud ──

  readonly cloud: CloudApi;
}

/** The default diff scope: the working tree against HEAD. */
export const WORKING_TREE: DiffScope = { mode: "" };

/** For code that needs a rejected promise with the right shape. */
export function reject(code: BackendError["code"], action: string): Promise<never> {
  return Promise.reject(new BackendError(code, action));
}
