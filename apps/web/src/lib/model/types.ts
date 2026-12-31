// Wire types: the engine's JSON, as the specs give it.
//
// Sources: specs/relay-surface.md §3–§5 (engine RPC over the account relay) and
// specs/registry-and-bff.md §A4 (registry rows), both verified against the Rust source at
// 198a0f9. Field names are the wire's camelCase. Optional (`?`) means the key may be absent.
//
// ONE NORMALISATION. The workspace entities (Device, Space, Chat, Session) reach the app by
// two routes that disagree on timestamps: registry rows carry epoch-millisecond numbers,
// the engine's Watch* streams carry RFC 3339 strings (chrono). The model uses **epoch
// milliseconds** for every timestamp on those four entities, nested ones included, and
// `undefined` for absent/null. The protocol layer converts on the way in (`toMs` in
// parse.ts: `parseDevice`, `parseSpace`, `parseChat`, `parseSession` take either route's
// JSON). Everything else in this file is the RPC reply verbatim, so RPC-only replies
// keep their RFC 3339 strings (`CheckoutDiff.updatedAt`, `SecretRequest.expiresAt`, …),
// and doc entries keep the epoch-ms numbers the doc stores.
//
// Tolerate unknown values: newer hosts add `kind`s, capabilities and enum strings.

// ───────────────────────────── enums ─────────────────────────────

/** `HarnessId` (kebab). In UI text a harness is an "agent". */
export type HarnessId =
  | "claude-code"
  | "codex"
  | "cursor"
  | "devin"
  | "grok"
  | "hermes"
  | "pi"
  | "opencode"
  | "antigravity"
  | "copilot"
  | "oh-my-pi"
  | "mock";

export const HARNESS_IDS: readonly HarnessId[] = [
  "claude-code",
  "codex",
  "cursor",
  "devin",
  "grok",
  "hermes",
  "pi",
  "opencode",
  "antigravity",
  "copilot",
  "oh-my-pi",
  "mock",
];

export type ReasoningLevel =
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max"
  | "ultra"
  | "ultracode"
  | "ultrathink";

export type SandboxLevel = "read-only" | "workspace-write" | "danger-full-access";
export type SteeringMode = "step-boundary" | "turn-boundary";

/** `sessions.status`: the host's live run status. */
export type SessionStatus = "idle" | "working" | "awaitingInput" | "errored";
/** What a row shows. `completed` reads "Done" (finished and unseen). */
export type ChatIndicator = "working" | "awaitingInput" | "errored" | "completed" | "idle";
export type ProgramState = "idle" | "working" | "done" | "blocked" | "error";

// ───────────────────────────── workspace entities ─────────────────────────────

/** Capability strings a UI branches on (relay-surface §3.3). Others exist; treat as opaque. */
export const CAP = {
  messageQueue: "message-queue-v1",
  messageQueueActions: "message-queue-actions-v1",
  messageQueueAttachments: "message-queue-attachments-v1",
  messageQueueEditLease: "message-queue-edit-lease-v1",
  composerReferences: "composer-references-v1",
  projectlessScratch: "projectless-scratch-v1",
  providerSwitch: "provider-switch-v1",
  directLinkHost: "direct-link-host",
  /** Takes Direct Link through the relay (`dl` frames, Noise end to end): one-connection-model.md §5.1. */
  relayNoise: "relay-noise-v1",
  relayedDevice: "relayed-device",
  cloudSession: "cloud-session",
  cloudAccount: "cloud-account",
  /** The host keeps a bug's outcome (H20); it came with own templates, a face's colour and lines put off. */
  hiveOutcomes: "hive-outcomes-v1",
  /** H13: the host keeps a bug's other conversations ("New conversation"). */
  hiveThreads: "hive-threads-v1",
  /** DAN-130: the computer continues sessions on another one, and takes one that continues there. */
  continueChat: "continue-chat-v1",
} as const;

export interface Device {
  id: string;
  /** `""` and `"unknown-device"` mean no name: show "Unknown device". */
  name: string;
  /** Free string. `"cloud"` marks a Cloud machine; `ios`/`android`/`ipados` cannot host. */
  platform: string;
  lastSeenAt?: number;
  createdAt?: number;
  version?: string;
  cursorSdkVersion?: string;
  capabilities: string[];
}

/** A project (`spaces` row). */
export interface Space {
  id: string;
  deviceId: string;
  path: string;
  name?: string;
  gitDetected: boolean;
  gitCheckedAt?: number;
  checkoutId?: string;
  repositoryId?: string;
  /** `owner/name`. */
  githubRepo?: string;
  createdAt: number;
}

export interface ChatConfig {
  harness: HarnessId;
  model: string | null;
  reasoning: ReasoningLevel | null;
  /** optionId → choiceId. */
  modelOptions: Record<string, unknown>;
  sandbox: SandboxLevel;
  account?: string;
  /**
   * The agent may make changes without asking first. Not part of the chat row: it rides
   * each run (`RunRequest.autoApprove`), as on the phone apps, and backends drop it from
   * `Mutate`. Absent means false, which is what the desktop sends.
   */
  autoApprove?: boolean;
}

export interface SourceContext {
  checkoutId: string;
  repoRoot: string;
  cwd: string;
  /** May be blank. */
  branch: string;
  headSha?: string;
  observedAt: number;
}

/** One end of a continuation on another computer (DAN-130), as of when it was made. */
export interface ChatLink {
  chatId: string;
  deviceId: string;
  /** Blank when it had none. */
  deviceName: string;
  title: string;
  at: number;
  /** The person dismissed the line (`continuedTo` only). */
  dismissedAt?: number;
}

/** A session (`chats` row). */
export interface Chat {
  id: string;
  /** Host device. */
  deviceId: string;
  /** Blank or absent: show "New session". */
  title?: string;
  /** "Settled". */
  archived: boolean;
  cwd?: string;
  branch?: string;
  checkoutId?: string;
  sourceContext?: SourceContext;
  config?: ChatConfig;
  lastMessagePreview?: string;
  lastMessageAt?: number;
  createdAt: number;
  /** Absent = no project. */
  spaceId?: string;
  /** Set on side chats and delegates. */
  parentChatId?: string;
  /** The session this one continues, on another computer. */
  continuedFrom?: ChatLink;
  /** Where this session's work last went on. */
  continuedTo?: ChatLink;
  /** Synced seen marker. */
  lastSeenAt?: number;
  /** 2 = chat2 transcript room. */
  roomGen?: number;
}

/** Where a turn stopped by a plan limit stands (`limit_resume.rs:66-80`). */
export type LimitWaitState = "waiting" | "noResetTime" | "gaveUp" | "overdue" | "failed";

export interface TurnLimit {
  /** When the limit lifts, if a provider said. */
  resetsAt?: number;
  state: LimitWaitState | (string & {});
}

/** `LimitResume.action`. */
export type LimitResumeAction = "cancel" | "resumeNow";

export interface TurnOutcome {
  status: "completed" | "interrupted" | "errored";
  finishedAt: number;
  limit?: TurnLimit;
}

export interface ProgramStatus {
  id: string;
  state: ProgramState;
  kind?: "permission" | "question" | "auth";
  progress?: number;
  app?: string;
  title?: string;
  message?: string;
}

export interface TerminalActivity {
  terminalId: string;
  updatedAt: number;
  report: ProgramStatus;
}

/** Live run status of a session (`sessions` row, keyed by chat id). */
export interface Session {
  chatId: string;
  deviceId: string;
  status: SessionStatus;
  lastCompletedTurn?: string;
  lastTurnOutcome?: TurnOutcome;
  terminalActivity?: TerminalActivity;
  /** Start of the live turn. */
  startedAt?: number;
  /** Heartbeat; a live row older than 45 s is stale. */
  updatedAt: number;
  runningSubagents: number;
}

/** `ChangeRequestSummary`: what a row's pull-request badge shows. */
export interface ChangeRequestSummary {
  provider: string;
  number: number;
  title: string;
  url: string;
  state: "open" | "closed" | "merged";
  baseRef: string;
  headRef: string;
}

/** A `pr:{chatId}:{owner}/{name}/{number}` preference row. */
export interface SessionPullRequestLink {
  chatId: string;
  url: string;
  source: "manual" | "created" | "agent" | "dismissed";
  linkedAt: number;
  summary?: ChangeRequestSummary;
}

// ───────────────────────────── catalogs ─────────────────────────────

/** `EngineInfo` reply. */
export interface EngineInfo {
  deviceId: string;
  workspaceScope: "local" | "synced" | "development";
  cursorSdkVersion?: string;
  capabilities: string[];
  /** The engine's release ("0.7.1"); missing before 0.7.1. */
  version?: string;
}

/** `ListHarnesses` item: an agent on a device. */
export interface HarnessDescriptor {
  id: HarnessId;
  name: string;
  supportsSteering: boolean;
  steeringMode: SteeringMode;
  reasoningLevels: ReasoningLevel[];
  /** Defaults to true when absent. */
  installed?: boolean;
  /** Defaults to false when absent. */
  canInstall?: boolean;
  /** Absent on old engines: effective enabled = installed && id !== "mock". */
  enabled?: boolean;
  /** Holds "Read only" at the harness level (Claude Code on macOS/Linux, Codex). Absent on old engines, which held it nowhere. */
  enforcesSandbox?: boolean;
}

export interface ModelOptionChoice {
  id: string;
  label: string;
}

export interface ModelOption {
  id: string;
  label: string;
  defaultChoice: string;
  choices: ModelOptionChoice[];
}

/** `ListModels` item. */
export interface Model {
  id: string;
  label: string;
  description?: string;
  reasoningLevels: ReasoningLevel[];
  options: ModelOption[];
}

/** `ListSkills` item. */
export interface Skill {
  name: string;
  path: string;
  description?: string;
  enabled: boolean;
  command?: { name: string; harness: HarnessId };
}

/** `ListCommands` item. */
export interface SlashCommand {
  name: string;
  description?: string;
  inputHint?: string;
}

/** `SearchFiles` item; `path` is workspace-relative. */
export interface FileSearchMatch {
  path: string;
  isDir: boolean;
}

// ───────────────────────────── repos and folders ─────────────────────────────

/** `ListRepos` item. */
export interface Repo {
  path: string;
  name: string;
  defaultBranch?: string;
}

export interface FolderEntry {
  name: string;
  isDir: boolean;
  isRepo: boolean;
}

/** `ListFolders` reply. */
export interface FolderListing {
  path: string;
  entries: FolderEntry[];
  truncated: boolean;
}

/** `ListRefs` item. */
export interface RepoRef {
  name: string;
  current: boolean;
  /** Set when a worktree already has this ref checked out. */
  worktreePath?: string;
}

/** `GetChatCheckout` reply. */
export interface ChatCheckout {
  kind: "project" | "worktree";
  path: string;
  branch: string | null;
  base?: { ref: string; sha: string };
  ahead?: number;
  unmerged?: number;
  dirty: boolean;
  diffStat: { files: number; insertions: number; deletions: number };
}

// ───────────────────────────── transcript ─────────────────────────────

export interface TodoItem {
  text: string;
  done: boolean;
  status?: "pending" | "inProgress" | "completed";
}

/**
 * A decoded tool call, tagged by `kind`. serde renames the variant tags only, so
 * `editFile`'s fields are snake_case on the wire (`crates/proto/src/agent.rs:420-426`).
 */
export type ToolCall =
  | { kind: "exec"; command: string }
  | { kind: "readFile"; path: string }
  | { kind: "writeFile"; path: string; content?: string }
  | { kind: "editFile"; path: string; old_string?: string; new_string?: string }
  | { kind: "applyPatch"; path?: string }
  | { kind: "search"; pattern: string; path?: string }
  | { kind: "glob"; pattern: string }
  | { kind: "webFetch"; url: string; prompt?: string }
  | { kind: "webSearch"; query: string }
  | { kind: "todo"; items: TodoItem[] }
  | { kind: "mcp"; server: string; tool: string; input?: unknown }
  | { kind: "unknown"; name: string; input?: unknown };

export type ToolCallKind = ToolCall["kind"];

/** Part id of the live plan chip (`LIVE_PLAN_TOOL_ID`). */
export const LIVE_PLAN_TOOL_ID = "acp-plan";
/** Key inside an `unknown` call's input that marks a Cloud setup step. */
export const CLOUD_SETUP_KEY = "cloudSetup";

export interface ToolDiff {
  path: string;
  oldText?: string;
  newText: string;
}

export interface ToolDiffStat {
  path: string;
  additions: number;
  deletions: number;
}

export interface UserInputOptionDetail {
  description?: string;
  preview?: string;
}

export interface UserInputQuestion {
  id: string;
  header: string;
  question: string;
  options: string[];
  multiSelect: boolean;
  prefill?: string;
  multiline: boolean;
  optionDetails?: UserInputOptionDetail[];
}

/** One answer of a `respondInput` command. */
export interface UserInputAnswer {
  questionId: string;
  /** The picked option labels, or the typed answer as a single label. */
  labels: string[];
}

export interface TextPart {
  kind: "text";
  id: string;
  text: string;
}
export interface ReasoningPart {
  kind: "reasoning";
  id: string;
  text: string;
}
export interface ImagePart {
  kind: "image";
  id: string;
  /** A path on the host: fetch the bytes with `Backend.readAttachment`. */
  path: string;
  name: string;
  mimeType: string;
}
export interface VisualPart {
  kind: "visual";
  id: string;
  path: string;
  title: string;
}
export interface HtmlPagePart {
  kind: "htmlPage";
  id: string;
  path: string;
  title: string;
}
export interface ToolPart {
  kind: "tool";
  id: string;
  call: ToolCall;
  isError: boolean;
  /** False while the call runs. */
  resolved: boolean;
  /** At most ~160 chars on current hosts: the whole output, or its first line and `…`. */
  output?: string;
  diff?: ToolDiff;
  outputRef?: string;
  outputBytes?: number;
  diffRef?: string;
  diffStats?: ToolDiffStat[];
  /** Another doc id: the subagent's transcript. */
  subagentRef?: string;
  subagentStatus?: "running" | "done" | "failed";
  subagentTail?: string;
}
export interface InputPart {
  kind: "input";
  id: string;
  requestId: string;
  questions: UserInputQuestion[];
  resolved: boolean;
}
export interface ErrorPart {
  kind: "error";
  id: string;
  message: string;
}
export interface ForkPart {
  kind: "fork";
  id: string;
  sourceChatId: string;
  sourceTitle: string;
  seam?: {
    kind: "at" | "edited" | "kept" | "moved" | "continued";
    messageId?: string;
    resume: "native" | "summary" | "empty";
    harness?: HarnessId;
    /** Where the conversation above ran (`continued`): that computer's own text. */
    origin?: { deviceId: string; deviceName: string; root: string; cwd: string; branch?: string; commit: string; omitted: number };
  };
}
export interface SwitchPart {
  kind: "switch";
  id: string;
  from: string;
  to: string;
  fromHarness?: HarnessId;
  toHarness?: HarnessId;
}
export interface ResultPart {
  kind: "result";
  id: string;
  status: "done" | "blocked" | "failed";
  summary: string;
  artifacts?: { branch?: string; files?: string[]; prUrl?: string; notes?: string };
}
export interface HandoffPart {
  kind: "handoff";
  id: string;
  from: string;
  to: string;
  fromHarness?: HarnessId;
  toHarness?: HarnessId;
  brief: {
    goal: string;
    summary?: string;
    summaryBy?: string;
    files?: string[];
    moreFiles?: number;
    diffStat?: string;
    lastDiff?: string;
    openQuestions?: string[];
  };
}
/**
 * A bug's proposal of another bug (docs/design/hive.md §7), as its host clipped it (name ≤ 60,
 * purpose ≤ 200, ≤ 8 ids and repos, species a known name or absent). Agent text: shown as
 * text, never run. Sent only to a watcher that asks with `knownParts: ["hiveProposal"]`.
 */
export interface HiveProposalPart {
  kind: "hiveProposal";
  id: string;
  name: string;
  purpose?: string;
  species?: string;
  spaceIds: string[];
  githubRepos: string[];
}
/** A part kind this build does not know. Render nothing, or a neutral placeholder. */
export interface UnknownPart {
  kind: "unknownPart";
  id: string;
  /** The wire `kind`. */
  wireKind: string;
}

export type MessagePart =
  | TextPart
  | ReasoningPart
  | ImagePart
  | VisualPart
  | HtmlPagePart
  | ToolPart
  | InputPart
  | ErrorPart
  | ForkPart
  | SwitchPart
  | ResultPart
  | HandoffPart
  | HiveProposalPart
  | UnknownPart;

export type MessagePartKind = MessagePart["kind"];

export interface SessionMessageEntry {
  id: string;
  role: "user" | "assistant" | "system";
  parts: MessagePart[];
  /** Epoch ms. */
  createdAt: number;
  deviceId: string;
  status?: "streaming" | "complete" | "aborted";
  continuationOf?: string;
  durationMs?: number;
}

export interface ContextUsage {
  tokens: number | null;
  window: number | null;
}

/** entryId → partId → UTF-8 byte length that is history, not newly streamed. */
export interface ReplayBaseline {
  entries: Record<string, Record<string, number>>;
}

export interface TranscriptUpsert {
  /** Insert right after this entry id; `null` = at index 0. */
  after: string | null;
  entry: SessionMessageEntry;
}

export interface TranscriptAppend {
  entry: string;
  part: string;
  text: string;
  /** The part's text length afterwards, in UTF-8 bytes. A tripwire. */
  len: number;
}

interface TranscriptUpdateCommon {
  contextUsage: ContextUsage | null;
  replayBaseline?: ReplayBaseline;
  historyPending?: true;
}

export interface TranscriptReset extends TranscriptUpdateCommon {
  reset: SessionMessageEntry[];
}

export interface TranscriptDelta extends TranscriptUpdateCommon {
  upsert: TranscriptUpsert[];
  append: TranscriptAppend[];
  remove: string[];
  /** The list length afterwards. A tripwire. */
  count: number;
}

/** A `WatchDocMessages` item. A reset is told apart by the presence of `reset`. */
export type TranscriptUpdate = TranscriptReset | TranscriptDelta;

// ───────────────────────────── queue ─────────────────────────────

export type QueueDeliveryGate =
  | {
      kind: "editing";
      leaseId: string;
      ownerDeviceId: string;
      ownerInstanceId: string;
      acquiredAtMs: number;
      expiresAtMs: number;
      baseTextHash: string;
    }
  | {
      kind: "reviewRequired";
      previousLeaseId: string;
      ownerDeviceId: string;
      sinceMs: number;
      baseTextHash: string;
    };

/** A `WatchQueue` row. Send order is array order. */
export interface QueuedMessage {
  id: string;
  text: string;
  issuedBy: string;
  issuedAt: number;
  holdForTurnEnd?: boolean;
  attachments?: string[];
  editedAt?: number;
  deliveryGate?: QueueDeliveryGate;
}

export interface QueueSnapshot {
  items: QueuedMessage[];
}

export type QueueEditOutcome =
  | { outcome: "acquired"; leaseId: string; text: string; attachments: string[]; baseTextHash: string; expiresAtMs: number }
  | { outcome: "locked"; ownerDeviceId: string; expiresAtMs: number }
  | { outcome: "missing" }
  | { outcome: "renewed"; expiresAtMs: number }
  | { outcome: "lost" }
  | { outcome: "committed" }
  | { outcome: "cancelled" }
  | { outcome: "discarded" }
  | { outcome: "released" }
  | { outcome: "conflict"; currentText: string };

// ───────────────────────────── commands ─────────────────────────────

export interface WorktreeSpec {
  repoPath: string;
  base: string;
  spaceId?: string;
}

/** `RunRequest`. Never send `mcp` or `env`. `resume` is always null from a UI. */
export interface RunRequest {
  prompt: string;
  harness?: HarnessId;
  model: string | null;
  reasoning: ReasoningLevel | null;
  modelOptions: Record<string, unknown>;
  cwd: string;
  sandbox: SandboxLevel;
  autoApprove: boolean;
  resume: string | null;
  attachments?: string[];
  worktree?: WorktreeSpec;
  account?: string;
}

/** `QueueCommand.command`. */
export type Command =
  | { kind: "run"; messageId: string; request: RunRequest }
  | { kind: "steer"; prompt: string; messageId: string }
  | { kind: "interrupt" }
  | { kind: "respondInput"; requestId: string; answers: UserInputAnswer[] };

export type CommandStatusValue = "pending" | "applied" | "rejected" | "expired" | "superseded" | "cancelled";

/** `GetCommandStatus` reply; `status: null` = unknown id. */
export interface CommandStatus {
  status: CommandStatusValue | null;
  resolution: string | null;
}

/** `Mutate createChat {cloud:true}` reply with a project. */
export interface CloudChatPlacement {
  deviceId: string;
  cwd?: string;
  spaceId?: string;
  worktree?: WorktreeSpec;
}

// ───────────────────────────── changes ─────────────────────────────

/** `WatchCheckoutDiffStats` item element. */
export interface CheckoutDiffStat {
  checkoutId: string;
  deviceId: string;
  cwd: string;
  additions: number;
  deletions: number;
  files: number;
}

export interface DiffFileSummary {
  path: string;
  oldPath?: string;
  status: "added" | "deleted" | "renamed" | "copied" | "modified";
  additions: number;
  deletions: number;
  binary: boolean;
}

/** `GetCheckoutDiff` reply and `WatchCheckoutDiffs` item element. */
export interface CheckoutDiff {
  checkoutId: string;
  deviceId: string;
  cwd: string;
  /** Unified diff, cut at 3 MiB when `truncated`. */
  patch: string;
  files: DiffFileSummary[];
  additions: number;
  deletions: number;
  truncated: boolean;
  checksum: string;
  /** RFC 3339. */
  updatedAt: string;
}

/** `GetCheckoutDiff.mode`. `""` = working tree vs HEAD. */
export type DiffMode = "" | "branch" | "turn" | "commit";

/** `GetCheckoutFileDiffText` reply. `stale` = the diff moved: refetch it. */
export interface FileDiffText {
  diffChecksum: string;
  oldText?: string;
  newText?: string;
  oldContentHash?: string;
  newContentHash?: string;
  binary: boolean;
  truncated: boolean;
  stale: boolean;
}

// ───────────────────────────── pull requests ─────────────────────────────

/** `WatchCheckoutChangeRequest` item. `changeRequest: null` = looked up, none. */
export interface CheckoutChangeRequestStatus {
  checkoutId: string;
  deviceId: string;
  cwd: string;
  /** `""` when detached or unknown. */
  branch: string;
  changeRequest: ChangeRequestSummary | null;
  /** RFC 3339. */
  updatedAt: string;
}

export type CiState = "noChecks" | "pending" | "passed" | "skipped" | "failed" | "unknown";

export interface ChangeRequestComment {
  id: string;
  url: string;
  replyTo: { id: string } | null;
  viewerDidAuthor: boolean;
  author: { login: string };
  body: string;
  state: string;
  createdAt: string;
  submittedAt: string | null;
}

export interface ChangeRequestThread {
  id: string;
  isResolved: boolean;
  isOutdated: boolean;
  path: string;
  line: number | null;
  startLine: number | null;
  originalLine: number | null;
  originalStartLine: number | null;
  diffSide: string;
  startDiffSide: string | null;
  comments: ChangeRequestComment[];
}

export interface StatusCheck {
  name: string;
  context: string;
  status: string;
  conclusion: string;
  state: string;
  detailsUrl: string;
  targetUrl: string;
}

/** `GetChangeRequest` reply. `state`, `reviewDecision`, `mergeable` are GitHub's raw strings. */
export interface ChangeRequestDetail {
  title: string;
  body: string;
  url: string;
  number: number;
  author: { login: string };
  baseRefName: string;
  baseRefOid: string;
  headRefName: string;
  headRefOid: string;
  ci: { state: CiState; totalCount: number };
  /** `null` = an older host, or GitHub didn't say (the assessment then says so). */
  viewerDidAuthor: boolean | null;
  viewerReviewRequested: boolean | null;
  /** `OPEN` | `CLOSED` | `MERGED`. */
  state: string;
  isDraft: boolean;
  reviewDecision: string;
  mergeable: string;
  additions: number;
  deletions: number;
  changedFiles: number;
  comments: ChangeRequestComment[];
  reviews: ChangeRequestComment[];
  /** `null` = unavailable. */
  reviewThreads: ChangeRequestThread[] | null;
  files: { path: string; additions: number; deletions: number }[];
  statusCheckRollup: StatusCheck[];
  viewerLogin: string;
}

// ───────────────────────────── secret requests ─────────────────────────────

/**
 * A card an agent opened to ask for a secret (`WatchSecretRequests` item element,
 * `proto/src/secret_requests.rs:40-54`). Labels only: it never carries a value. The
 * browser can show it but not answer it: answering is refused over the account relay.
 */
export interface SecretRequest {
  id: string;
  chatId: string;
  /** The card's title, such as "GitHub webhook secret". */
  label: string;
  /** What it is for and where to get it. */
  reason: string;
  placeholder?: string;
  delivery: "secretRef" | "file" | (string & {});
  /** RFC 3339. */
  createdAt: string;
  /** RFC 3339: when the agent stops waiting. */
  expiresAt: string;
}

// ───────────────────────────── attachments ─────────────────────────────

/** `ReadAttachmentChunk` reply. */
export interface AttachmentChunk {
  name: string;
  mimeType: string;
  /** base64 of up to 45 000 bytes. */
  data: string;
  nextOffset: number;
  done: boolean;
}

// ───────────────────────────── Cloud ─────────────────────────────

export interface MachineSize {
  /** `default` | `large` | `xlarge`. */
  id: string;
  vcpu: number;
  memoryGb: number;
  /** What the provider charges for it, in words ("$0.036 an hour"). */
  price?: string;
}

export type CloudComputerState =
  | "provisioning"
  | "ready"
  | "stopping"
  | "stopped"
  | "starting"
  | "updating"
  | "deleting"
  | "error";

/** A Cloud computer: the person's persistent machine. The wire's `ComputerView`. */
export interface CloudComputer {
  /** `cc-{uuid}`. */
  id: string;
  /** "Cloud computer", "Cloud computer 2", … */
  name: string;
  state: CloudComputerState | (string & {});
  machine: string;
  createdAt: number;
  error?: string;
  failedAction?: string;
  /** Direct Link address, once Halterio runs on it. */
  address?: string;
  /** Its engine's device id, once paired. */
  deviceId?: string;
  version?: string;
  /** While it's stopped: since when (Unix ms). */
  stoppedAt?: number;
  /** The cloud provider it runs at. Absent from an older edge or engine. */
  provider?: string;
  /** False: its provider can't show a screen (Cloud desktop, Cloud browser). */
  screen?: boolean;
  /** The provider deletes the disk of one stopped this long. Absent: the disk is kept. */
  stoppedDiskDays?: number;
}

/** One repository from `ListGithubRepos` (crates/proto/src/cloud.rs `GithubRepo`). */
export interface GithubRepo {
  /** `owner/name`. */
  fullName: string;
  cloneUrl: string;
  defaultBranch: string;
  private: boolean;
  description?: string;
  /** Epoch ms of the last push, for sorting. */
  pushedAt: number;
}

/** `CloudComputers` reply. */
export interface CloudComputers {
  computers: CloudComputer[];
  /** How many there may be. Counts only where the edge sends no `use` (CloudApi.use): there is no limit since. */
  limit: number;
  /** The default connection's sizes. */
  machines: MachineSize[];
  latestVersion?: string;
  available: boolean;
}

/** What a cloud provider is used for. */
export type CloudUse = "computers" | "sandboxes";

/** A cloud provider the person can connect: Cloud runs in their account there, and it bills them. */
export interface CloudProvider {
  /** `boat`, `sprites`, … */
  id: string;
  name: string;
  uses: CloudUse[];
  /** How it connects: its sign-in page, an API key, or either. */
  connect: ("browser" | "key")[];
  /** One line. */
  about: string;
  costNote?: string;
  /** Where a key is made. */
  keyUrl?: string;
  /** What the key must allow. */
  keyHint?: string;
  keyPlaceholder?: string;
  billingUrl?: string;
  /** Where the person signs in to agents there, for Cloud computers that start with those. */
  agentsUrl?: string;
  /** What to mind there. */
  agentsHint?: string;
}

/** The person's connected account at a provider. */
export interface CloudConnection {
  /** `cx-…`. */
  id: string;
  /** Its provider's id. */
  provider: string;
  /** The account's name there. */
  account: string;
  kind: "browser" | "key";
  status: "connected" | "needsReconnect";
  connectedAt: number;
  /** Why it can't start machines now, in the provider's words. */
  problem?: string;
  /** How many Cloud computers and sandboxes Halterio has in it. */
  computers: number;
  sandboxes: number;
  /** The Cloud computer sizes it offers. */
  machines: MachineSize[];
}

/** `GET /cloud/{org}/providers`. */
export interface CloudProviders {
  providers: CloudProvider[];
  connections: CloudConnection[];
  /** The connection new Cloud computers and new sandboxes go to. */
  defaults: { computers?: string; sandboxes?: string };
  /** Something to connect, or something connected. False: show nothing about them. */
  available: boolean;
  /** The edge knows of cloud providers. False on one from before them, where Cloud needs none. */
  supported: boolean;
}
