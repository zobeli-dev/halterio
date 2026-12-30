// The one normalisation between the wire and the model.
//
// The four workspace entities reach the app by two routes that disagree:
//   - registry rows (`fields` of a `devices` / `spaces` / `chats` / `sessions` row):
//     top-level timestamps are epoch-ms numbers, nested ones RFC 3339 strings, and a
//     cleared optional is absent;
//   - the engine's `WatchDevices` / `WatchSpaces` / `WatchChats` / `WatchSessions` items:
//     every timestamp is an RFC 3339 string and an unset optional is often `null`.
// These parsers take either and return the model's shape: epoch ms everywhere, absent for
// unset. They are lenient the way the desktop is (`crates/doc/src/registry.rs:1037-1049`):
// a row whose required fields are missing or mistyped yields `undefined` (skip the row,
// never the table), and an undecodable `config` degrades to "no config".
//
// Pure. Both the registry replica and the relay client must go through these, so nothing
// downstream ever sees an ISO string on a workspace entity.

import type {
  ChangeRequestSummary,
  Chat,
  ChatConfig,
  ChatLink,
  Device,
  HarnessId,
  ProgramStatus,
  ReasoningLevel,
  SandboxLevel,
  Session,
  SessionPullRequestLink,
  SessionStatus,
  SourceContext,
  Space,
  TerminalActivity,
  TurnOutcome,
} from "./types";

type Obj = Record<string, unknown>;

const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
/** A string that is present and not blank. */
const text = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
const bool = (v: unknown): boolean | undefined => (typeof v === "boolean" ? v : undefined);

/** RFC 3339 string, epoch-ms number, null or undefined → epoch ms or undefined. */
export function toMs(value: unknown): number | undefined {
  if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
  if (typeof value === "string" && value !== "") {
    const ms = Date.parse(value);
    return Number.isNaN(ms) ? undefined : ms;
  }
  return undefined;
}

export function parseDevice(raw: unknown): Device | undefined {
  if (!isObj(raw)) return undefined;
  const id = text(raw.id);
  const name = str(raw.name);
  const platform = str(raw.platform);
  if (id === undefined || name === undefined || platform === undefined) return undefined;
  const version = text(raw.version);
  // A registry row's SDK version is valid only for the engine version that wrote it
  // (`crates/doc/src/workspace.rs:655-657`); the RPC entity carries no such tag.
  const sdkTag = text(raw.cursorSdkEngineVersion);
  const sdk = text(raw.cursorSdkVersion);
  return {
    id,
    name,
    platform,
    lastSeenAt: toMs(raw.lastSeenAt),
    createdAt: toMs(raw.createdAt),
    version,
    cursorSdkVersion: sdk !== undefined && (sdkTag === undefined || sdkTag === version) ? sdk : undefined,
    capabilities: Array.isArray(raw.capabilities) ? raw.capabilities.filter((c): c is string => typeof c === "string") : [],
  };
}

export function parseSpace(raw: unknown): Space | undefined {
  if (!isObj(raw)) return undefined;
  const id = text(raw.id);
  const deviceId = text(raw.deviceId);
  const path = str(raw.path);
  if (id === undefined || deviceId === undefined || path === undefined) return undefined;
  return {
    id,
    deviceId,
    path,
    name: text(raw.name),
    gitDetected: bool(raw.gitDetected) ?? false,
    gitCheckedAt: toMs(raw.gitCheckedAt),
    checkoutId: text(raw.checkoutId),
    repositoryId: text(raw.repositoryId),
    githubRepo: text(raw.githubRepo),
    createdAt: toMs(raw.createdAt) ?? 0,
  };
}

const HARNESSES: readonly string[] = ["claude-code", "codex", "cursor", "devin", "grok", "hermes", "pi", "opencode", "antigravity", "copilot", "oh-my-pi", "mock"];
const REASONING: readonly string[] = ["minimal", "low", "medium", "high", "xhigh", "max", "ultra", "ultracode", "ultrathink"];
const SANDBOX: readonly string[] = ["read-only", "workspace-write", "danger-full-access"];

/**
 * A chat's config. An enum string this build does not know (a newer agent or effort)
 * makes the whole config undecodable, as on the desktop: the session stays, with no
 * config (`crates/doc/src/workspace.rs:726-733`).
 */
export function parseChatConfig(raw: unknown): ChatConfig | undefined {
  if (!isObj(raw)) return undefined;
  const harness = str(raw.harness);
  const sandbox = str(raw.sandbox);
  if (harness === undefined || !HARNESSES.includes(harness)) return undefined;
  if (sandbox === undefined || !SANDBOX.includes(sandbox)) return undefined;
  const reasoning = raw.reasoning ?? null;
  if (reasoning !== null && (typeof reasoning !== "string" || !REASONING.includes(reasoning))) return undefined;
  const model = raw.model ?? null;
  if (model !== null && typeof model !== "string") return undefined;
  const config: ChatConfig = {
    harness: harness as HarnessId,
    model,
    reasoning: reasoning as ReasoningLevel | null,
    modelOptions: isObj(raw.modelOptions) ? raw.modelOptions : {},
    sandbox: sandbox as SandboxLevel,
  };
  const account = text(raw.account);
  if (account !== undefined) config.account = account;
  return config;
}

function parseSourceContext(raw: unknown): SourceContext | undefined {
  if (!isObj(raw)) return undefined;
  const checkoutId = str(raw.checkoutId);
  const repoRoot = str(raw.repoRoot);
  const cwd = str(raw.cwd);
  if (checkoutId === undefined || repoRoot === undefined || cwd === undefined) return undefined;
  return {
    checkoutId,
    repoRoot,
    cwd,
    branch: str(raw.branch) ?? "",
    headSha: text(raw.headSha),
    observedAt: toMs(raw.observedAt) ?? 0,
  };
}

/** Nested, so its times are RFC 3339 on both routes. A link that doesn't parse costs the link, not the row. */
function parseChatLink(raw: unknown): ChatLink | undefined {
  if (!isObj(raw)) return undefined;
  const chatId = text(raw.chatId);
  const deviceId = text(raw.deviceId);
  const at = toMs(raw.at);
  if (chatId === undefined || deviceId === undefined || at === undefined) return undefined;
  return { chatId, deviceId, deviceName: str(raw.deviceName) ?? "", title: str(raw.title) ?? "", at, dismissedAt: toMs(raw.dismissedAt) };
}

export function parseChat(raw: unknown): Chat | undefined {
  if (!isObj(raw)) return undefined;
  const id = text(raw.id);
  const deviceId = text(raw.deviceId);
  if (id === undefined || deviceId === undefined) return undefined;
  return {
    id,
    deviceId,
    title: text(raw.title),
    archived: bool(raw.archived) ?? false,
    cwd: text(raw.cwd),
    branch: text(raw.branch),
    checkoutId: text(raw.checkoutId),
    sourceContext: parseSourceContext(raw.sourceContext),
    config: parseChatConfig(raw.config),
    lastMessagePreview: text(raw.lastMessagePreview),
    lastMessageAt: toMs(raw.lastMessageAt),
    createdAt: toMs(raw.createdAt) ?? 0,
    spaceId: text(raw.spaceId),
    parentChatId: text(raw.parentChatId),
    continuedFrom: parseChatLink(raw.continuedFrom),
    continuedTo: parseChatLink(raw.continuedTo),
    lastSeenAt: toMs(raw.lastSeenAt),
    roomGen: num(raw.roomGen),
  };
}

const SESSION_STATUSES: readonly string[] = ["idle", "working", "awaitingInput", "errored"];
const OUTCOMES: readonly string[] = ["completed", "interrupted", "errored"];
const PROGRAM_STATES: readonly string[] = ["idle", "working", "done", "blocked", "error"];

function parseTurnOutcome(raw: unknown): TurnOutcome | undefined {
  if (!isObj(raw)) return undefined;
  const status = str(raw.status);
  const finishedAt = toMs(raw.finishedAt);
  if (status === undefined || !OUTCOMES.includes(status) || finishedAt === undefined) return undefined;
  const outcome: TurnOutcome = { status: status as TurnOutcome["status"], finishedAt };
  if (isObj(raw.limit)) {
    const state = str(raw.limit.state);
    if (state !== undefined) outcome.limit = { state, resetsAt: toMs(raw.limit.resetsAt) };
  }
  return outcome;
}

function parseTerminalActivity(raw: unknown): TerminalActivity | undefined {
  if (!isObj(raw) || !isObj(raw.report)) return undefined;
  const terminalId = str(raw.terminalId);
  const updatedAt = toMs(raw.updatedAt);
  const id = str(raw.report.id);
  const state = str(raw.report.state);
  if (terminalId === undefined || updatedAt === undefined || id === undefined) return undefined;
  if (state === undefined || !PROGRAM_STATES.includes(state)) return undefined;
  const report: ProgramStatus = { id, state: state as ProgramStatus["state"] };
  const kind = str(raw.report.kind);
  if (kind === "permission" || kind === "question" || kind === "auth") report.kind = kind;
  const progress = num(raw.report.progress);
  if (progress !== undefined) report.progress = progress;
  for (const key of ["app", "title", "message"] as const) {
    const value = text(raw.report[key]);
    if (value !== undefined) report[key] = value;
  }
  return { terminalId, updatedAt, report };
}

export function parseSession(raw: unknown): Session | undefined {
  if (!isObj(raw)) return undefined;
  const chatId = text(raw.chatId);
  const deviceId = text(raw.deviceId);
  const status = str(raw.status);
  if (chatId === undefined || deviceId === undefined || status === undefined || !SESSION_STATUSES.includes(status)) {
    return undefined;
  }
  return {
    chatId,
    deviceId,
    status: status as SessionStatus,
    lastCompletedTurn: text(raw.lastCompletedTurn),
    lastTurnOutcome: parseTurnOutcome(raw.lastTurnOutcome),
    terminalActivity: parseTerminalActivity(raw.terminalActivity),
    startedAt: toMs(raw.startedAt),
    updatedAt: toMs(raw.updatedAt) ?? 0,
    runningSubagents: num(raw.runningSubagents) ?? 0,
  };
}

function parseChangeRequestSummary(raw: unknown): ChangeRequestSummary | undefined {
  if (!isObj(raw)) return undefined;
  const number = num(raw.number);
  const url = str(raw.url);
  const state = str(raw.state);
  if (number === undefined || url === undefined) return undefined;
  if (state !== "open" && state !== "closed" && state !== "merged") return undefined;
  return {
    provider: str(raw.provider) ?? "github",
    number,
    title: str(raw.title) ?? "",
    url,
    state,
    baseRef: str(raw.baseRef) ?? "",
    headRef: str(raw.headRef) ?? "",
  };
}

/** The fields of a `pr:{chatId}:{owner}/{name}/{number}` preference row. */
export function parsePullRequestLink(raw: unknown): SessionPullRequestLink | undefined {
  if (!isObj(raw)) return undefined;
  const chatId = text(raw.chatId);
  const url = text(raw.url);
  const source = str(raw.source);
  if (chatId === undefined || url === undefined) return undefined;
  if (source !== "manual" && source !== "created" && source !== "agent" && source !== "dismissed") return undefined;
  return { chatId, url, source, linkedAt: toMs(raw.linkedAt) ?? 0, summary: parseChangeRequestSummary(raw.summary) };
}

/** Parse a list leniently: rows that do not parse are dropped. */
export function parseRows<T>(raw: unknown, parse: (row: unknown) => T | undefined): T[] {
  if (!Array.isArray(raw)) return [];
  const out: T[] = [];
  for (const row of raw) {
    const parsed = parse(row);
    if (parsed !== undefined) out.push(parsed);
  }
  return out;
}
