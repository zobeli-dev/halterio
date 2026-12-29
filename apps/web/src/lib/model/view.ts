// Pure view rules, ported from the desktop (`crates/proto/src/view.rs`, `entities.rs`,
// `crates/ui/src/shell/spaces.rs`) per specs/registry-and-bff.md §A6 and §A10.
// Nothing here reads a clock, a store or the DOM: `now` is always a parameter.

import type {
  ChangeRequestSummary,
  Chat,
  ChatIndicator,
  CloudComputer,
  Device,
  HarnessDescriptor,
  HarnessId,
  Model,
  ReasoningLevel,
  RepoRef,
  Session,
  SessionPullRequestLink,
  SessionStatus,
  Space,
  ToolCall,
} from "./types";
import { CAP, CLOUD_SETUP_KEY } from "./types";
import { sortBugs, type HiveBug, type HiveThread } from "./hive";
import { cleanSnoozed } from "./hive-needs";
import type { HiveOutcome } from "./hive-outcome";
import { sortOwnTemplates, type OwnTemplate } from "./hive-own-templates";
import { threadIds } from "./hive-threads";
import { sandboxChip, sandboxIcon, sandboxToolOf, type SessionSandbox } from "./cloud-sandbox";

// ───────────────────────────── constants ─────────────────────────────

/** A live session row older than this is stale (`SESSION_STALE_MS`, view.rs:41). */
export const SESSION_STALE_MS = 45_000;
/** A presence beat younger than this means the device is online. */
export const PRESENCE_FRESH_MS = 45_000;
export const CLOUD_DEVICE_PREFIX = "cloud-";
export const CLOUD_PLATFORM = "cloud";

export const UNTITLED_SESSION = "New session";
export const UNKNOWN_DEVICE = "Unknown device";
export const NO_PROJECT = "No project";
export const SEP = " · ";

export { toMs } from "./parse";

const cmp = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

// ───────────────────────────── status ─────────────────────────────

/** entities.rs:429-446. Attention across native and terminal work. */
export function activityStatus(s: Session): SessionStatus {
  const t = s.terminalActivity?.report.state;
  if (s.status === "awaitingInput" || t === "blocked") return "awaitingInput";
  if (s.status === "working" || t === "working") return "working";
  if (s.status === "errored" || t === "error") return "errored";
  return "idle";
}

/** view.rs:45-53. Only live activity expires. Strictly greater than 45 000. */
export function sessionStale(s: Session, now: number): boolean {
  const a = activityStatus(s);
  return (a === "working" || a === "awaitingInput") && now - s.updatedAt > SESSION_STALE_MS;
}

/** entities.rs:301-307. */
export function unseen(c: Chat): boolean {
  if (c.lastMessageAt === undefined) return false;
  return c.lastSeenAt === undefined || c.lastMessageAt > c.lastSeenAt;
}

/** entities.rs:329-371 with terminal activity. The order of the branches matters. */
export function chatIndicator(c: Chat, s: Session | undefined): ChatIndicator {
  const term = s?.terminalActivity;
  const termUnseen = term !== undefined && (c.lastSeenAt === undefined || term.updatedAt > c.lastSeenAt);
  const live = s ? activityStatus(s) : undefined;
  if (live === "working") return "working";
  if (live === "awaitingInput") return "awaitingInput";
  if ((s?.status === "errored" && unseen(c)) || (termUnseen && term.report.state === "error")) return "errored";
  if (termUnseen && term.report.state === "done") return "completed";
  if (unseen(c) && s?.lastTurnOutcome?.status !== "interrupted") return "completed";
  return "idle";
}

/** view.rs:109-114. The status every row and dot shows. A stale live row reads idle. */
export function displayStatus(c: Chat, s: Session | undefined, now: number): ChatIndicator {
  if (s && sessionStale(s, now)) return "idle";
  return chatIndicator(c, s);
}

/** view.rs:117-131. Native run only (no terminal activity): for Stop and steer controls. */
export function nativeDisplayStatus(c: Chat, s: Session | undefined, now: number): ChatIndicator {
  if (s && (s.status === "working" || s.status === "awaitingInput") && now - s.updatedAt > SESSION_STALE_MS) {
    return "idle";
  }
  if (s?.status === "working") return "working";
  if (s?.status === "awaitingInput") return "awaitingInput";
  if (s?.status === "errored" && unseen(c)) return "errored";
  if (unseen(c) && s?.lastTurnOutcome?.status !== "interrupted") return "completed";
  return "idle";
}

/** view.rs:100-104. `<=` here, `>` in sessionStale. */
export function runningSubagents(s: Session | undefined, now: number): number {
  return s && now - s.updatedAt <= SESSION_STALE_MS ? s.runningSubagents : 0;
}

/** view.rs:134-146. For the unread dot and a project's unread count. */
export function hasUnseenActivity(c: Chat, s: Session | undefined): boolean {
  const t = s?.terminalActivity;
  return (
    unseen(c) ||
    (t !== undefined &&
      (t.report.state === "done" || t.report.state === "error") &&
      (c.lastSeenAt === undefined || t.updatedAt > c.lastSeenAt))
  );
}

const ATTENTION_RANK: Record<ChatIndicator, number> = {
  awaitingInput: 0,
  errored: 1,
  working: 2,
  completed: 3,
  idle: 4,
};
/** view.rs:149-157. Lower is more urgent. */
export const attentionRank = (i: ChatIndicator): number => ATTENTION_RANK[i];

export function mostUrgent(indicators: Iterable<ChatIndicator>): ChatIndicator {
  let best: ChatIndicator = "idle";
  for (const i of indicators) if (attentionRank(i) < attentionRank(best)) best = i;
  return best;
}

/** A local send that the host has not adopted yet. */
export type SendState = "pending" | "queued" | "failed";

/** shell.rs:9204-9216. The word in a row's corner; undefined = show the relative time. */
export function statusLabel(indicator: ChatIndicator, send?: SendState): string | undefined {
  if (send === "failed") return "Failed";
  if (send === "queued") return "Queued";
  switch (indicator) {
    case "working":
      return "Running";
    case "awaitingInput":
      return "Needs you";
    case "errored":
      return "Failed";
    case "completed":
      return "Done";
    case "idle":
      return undefined;
  }
}

// ───────────────────────────── attention groups ─────────────────────────────

/** 0 Needs you, 1 Running, 2 Recent. Lower sorts first. */
export type AttentionGroup = 0 | 1 | 2;
export const ATTENTION_GROUPS: readonly AttentionGroup[] = [0, 1, 2];
export const ATTENTION_KEYS = ["needs-you", "running", "recent"] as const;
export const ATTENTION_LABELS = ["Needs you", "Running", "Recent"] as const;

export const groupOf = (i: ChatIndicator): AttentionGroup => (i === "working" ? 1 : i === "idle" ? 2 : 0);

/** view.rs:205-216. An open row is held in the more urgent group until it is left. */
export const attentionGroup = (i: ChatIndicator, held?: AttentionGroup): AttentionGroup =>
  held !== undefined && held < groupOf(i) ? held : groupOf(i);

export function attentionGroupFromKey(key: string): AttentionGroup | undefined {
  const i = (ATTENTION_KEYS as readonly string[]).indexOf(key);
  return i < 0 ? undefined : (i as AttentionGroup);
}

/** Hold bookkeeping between renders (sidebar_attention.rs). */
export interface AttentionHold {
  chatId?: string;
  held?: AttentionGroup;
  /** The group each row was last drawn in. */
  lastDrawn: ReadonlyMap<string, AttentionGroup>;
}

export const NO_ATTENTION_HOLD: AttentionHold = { lastDrawn: new Map() };

/**
 * Run once per render, before grouping. `current` is the selected session's group from
 * its present status; pass `selected = undefined` when nothing is open or the mode is not
 * By attention.
 */
export function updateAttentionHold(
  prev: AttentionHold,
  selected: { chatId: string; current: AttentionGroup } | undefined,
): AttentionHold {
  if (!selected) return prev.chatId === undefined && prev.held === undefined ? prev : { lastDrawn: prev.lastDrawn };
  const min = (a: AttentionGroup, b: AttentionGroup): AttentionGroup => (a < b ? a : b);
  if (prev.chatId === selected.chatId && prev.held !== undefined) {
    return { chatId: selected.chatId, held: min(prev.held, selected.current), lastDrawn: prev.lastDrawn };
  }
  const drawn = prev.lastDrawn.get(selected.chatId) ?? selected.current;
  return { chatId: selected.chatId, held: min(drawn, selected.current), lastDrawn: prev.lastDrawn };
}

// ───────────────────────────── snooze, sort ─────────────────────────────

/** snooze.rs:24-26. A snoozed session that asks a question comes back early. */
export const snoozeHides = (until: number | undefined, status: ChatIndicator, now: number): boolean =>
  until !== undefined && until > now && status !== "awaitingInput";

export const sortKey = (c: Chat): number => c.lastMessageAt ?? c.createdAt;
/** "Last updated": recency descending, then id. */
export const byRecency = (a: Chat, b: Chat): number => sortKey(b) - sortKey(a) || cmp(a.id, b.id);
/** "Created": creation descending, then id. */
export const byCreated = (a: Chat, b: Chat): number => b.createdAt - a.createdAt || cmp(a.id, b.id);
/** Session tabs: creation ascending, then id. */
export const byTabOrder = (a: Chat, b: Chat): number => a.createdAt - b.createdAt || cmp(a.id, b.id);
/** view.rs:307-315 (`sort_chats`): recency descending, then creation descending, then id. */
export const bySidebarOrder = (a: Chat, b: Chat): number =>
  sortKey(b) - sortKey(a) || b.createdAt - a.createdAt || cmp(a.id, b.id);

/** entities.rs:289-291. Side chats, delegates and the voice orchestrator are not top-level. */
export const isTopLevel = (c: Chat): boolean =>
  c.parentChatId === undefined && !c.id.startsWith("voice-orchestrator-");

// ───────────────────────────── projects and devices ─────────────────────────────

/** view.rs:261-266. */
export const projectKey = (s: Space): string => (s.repositoryId ? `repo:${s.repositoryId}` : s.id);

/** view.rs:293-302. The oldest space of a repository stands for the whole project. */
export function representativeSpace(all: readonly Space[], s: Space): Space {
  if (!s.repositoryId) return s;
  let best = s;
  for (const other of all) {
    if (other.repositoryId !== s.repositoryId) continue;
    if (other.createdAt < best.createdAt || (other.createdAt === best.createdAt && other.id < best.id)) best = other;
  }
  return best;
}

/** entities.rs:174-186. */
export function spaceDisplayName(s: Pick<Space, "name" | "path">): string {
  if (s.name !== undefined && s.name.trim() !== "") return s.name;
  return lastPathSegment(s.path) ?? s.path;
}

export function lastPathSegment(path: string): string | undefined {
  const trimmed = path.replace(/[/\\]+$/, "");
  const seg = trimmed.split(/[/\\]/).pop();
  return seg !== undefined && seg !== "" ? seg : undefined;
}

/** view.rs:29-39. 32-bit FNV-1a of the path (`"home"` for no project), modulo 8. */
export function projectColorIndex(path: string | undefined): number {
  const bytes = new TextEncoder().encode(path ?? "home");
  let h = 2166136261;
  for (const b of bytes) {
    h ^= b;
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h % 8;
}

export const isCloudDevice = (deviceId: string, platform = ""): boolean =>
  platform === CLOUD_PLATFORM || deviceId.startsWith(CLOUD_DEVICE_PREFIX);

/** Phones and tablets cannot run agents. */
export const canHost = (d: Pick<Device, "platform">): boolean =>
  d.platform !== "ios" && d.platform !== "android" && d.platform !== "ipados";

export function deviceDisplayName(d: Pick<Device, "id" | "name" | "platform"> | undefined, deviceId?: string): string {
  if (!d) return deviceId !== undefined && deviceId.startsWith(CLOUD_DEVICE_PREFIX) ? "Cloud" : UNKNOWN_DEVICE;
  if (d.name === "" || d.name === "unknown-device") return isCloudDevice(d.id, d.platform) ? "Cloud" : UNKNOWN_DEVICE;
  return d.name;
}

export type DevicePresence = "online" | "offline" | "asleep" | "unknown";

/**
 * Presence for a device. `beat` is the freshest presence beat (or `lastSeenAt` overlay)
 * the app has for it; `reachable` is the relay's authoritative answer when the app has
 * one (`GET /device/{id}/status` or a connected link). A Cloud machine whose beat stopped
 * is "asleep", not "offline". `warm` is false for the first 15 s after a registry `state`,
 * when a missing beat means "unknown".
 */
export function devicePresence(
  d: Pick<Device, "id" | "platform">,
  beat: number | undefined,
  now: number,
  opts: { reachable?: boolean; warm?: boolean; cloud?: boolean } = {},
): DevicePresence {
  if (opts.reachable === true) return "online";
  const fresh = beat !== undefined && now - beat < PRESENCE_FRESH_MS;
  if (fresh && opts.reachable !== false) return "online";
  if (opts.cloud ?? isCloudDevice(d.id, d.platform)) return "asleep";
  if (beat === undefined && opts.warm === false && opts.reachable === undefined) return "unknown";
  return "offline";
}

// ───────────────────────────── strings ─────────────────────────────

/** view.rs:486-494. */
export function chatTitle(c: Pick<Chat, "title">): string {
  return c.title !== undefined && c.title.trim() !== "" ? c.title : UNTITLED_SESSION;
}

/** view.rs:520-525. `sourceContext.branch ?? branch`, dropped if blank. */
export function rowBranch(c: Pick<Chat, "branch" | "sourceContext">): string | undefined {
  const b = c.sourceContext?.branch ?? c.branch;
  return b !== undefined && b.trim() !== "" ? b : undefined;
}

/** view.rs:803-805. Collapse whitespace runs to one space, trimmed. */
export const singleLine = (t: string): string => t.split(/\s+/).filter(Boolean).join(" ");

/** Row age for the sidebar corner (client view.rs:43-51). */
export function relativeTimeLabel(atMs: number, nowMs: number): string {
  const secs = Math.floor(Math.max(0, nowMs - atMs) / 1000);
  if (secs < 60) return "now";
  if (secs < 3600) return `${Math.floor(secs / 60)}m`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h`;
  return `${Math.floor(secs / 86400)}d`;
}

/** The desktop's longer form (`format_time_ago`, view.rs:740-766): adds w, mo, y. */
export function formatTimeAgo(atMs: number, nowMs: number): string {
  const secs = Math.floor(Math.max(0, nowMs - atMs) / 1000);
  if (secs < 60) return "now";
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d`;
  const weeks = Math.floor(days / 7);
  if (weeks < 5) return `${weeks}w`;
  const months = Math.floor(days / 30);
  if (months < 12) return `${months}mo`;
  return `${Math.floor(days / 365)}y`;
}

/** view.rs:772-790. `{project} · {branch}`, or whichever half exists. */
export function rowSubline(project: string | undefined, branch: string | undefined): string | undefined {
  if (project && branch) return `${project}${SEP}${branch}`;
  return project || branch || undefined;
}

// ───────────────────────────── sessions without a project ─────────────────────────────

/** Home-relative parent of every projectless session's folder (projectless.rs:13). */
export const SCRATCH_ROOT = "~/.halterio/scratch";

/** The legacy projectless cwd: the host's home. */
export const isHomeCwd = (cwd: string): boolean => ["", "~", "~/"].includes(cwd.trim());

/** A projectless session's own folder, directly under the scratch root. */
export function isScratchCwd(cwd: string): boolean {
  const trimmed = cwd.trim();
  if (!trimmed.startsWith(`${SCRATCH_ROOT}/`)) return false;
  const name = trimmed.slice(SCRATCH_ROOT.length + 1);
  return name !== "" && !/[/\\]/.test(name);
}

/** projectless.rs:46-48. No cwd, the host's home, or a scratch folder. */
export const isProjectlessCwd = (cwd: string | undefined): boolean =>
  cwd === undefined || isHomeCwd(cwd) || isScratchCwd(cwd);

/**
 * The cwd of a new session with no project (projectless.rs:17-30): `{date}-{id}` under
 * the scratch root, the id cut to its last 8 ASCII letters and digits, lower-cased; the
 * date is UTC. A host without `projectless-scratch-v1` gets `~`.
 */
export function scratchCwd(chatId: string, createdAtMs: number, host?: Pick<Device, "capabilities">): string {
  if (host && !host.capabilities.includes(CAP.projectlessScratch)) return "~";
  const id = chatId.replace(/[^A-Za-z0-9]/g, "").toLowerCase().slice(-8);
  const date = new Date(createdAtMs).toISOString().slice(0, 10);
  return id === "" ? `${SCRATCH_ROOT}/${date}` : `${SCRATCH_ROOT}/${date}-${id}`;
}

/** view.rs:707-719. The last segment of a cwd, or "No project". */
export function projectLabel(cwd: string | undefined): string {
  const trimmed = cwd?.trim();
  if (trimmed === undefined || trimmed === "" || isProjectlessCwd(trimmed)) return NO_PROJECT;
  return lastPathSegment(trimmed) ?? trimmed;
}

/**
 * view.rs:772-790 (`chat_location`). The sub-line of a session known only by its row:
 * the cwd's folder and the row's branch. A row in the sidebar should prefer
 * `SessionView.projectName` and `SessionView.branch`, which know the project.
 */
export function chatLocation(c: Pick<Chat, "cwd" | "branch">): string | undefined {
  const cwd = c.cwd?.trim();
  const project = cwd !== undefined && !isProjectlessCwd(cwd) ? projectLabel(cwd) : undefined;
  const branch = c.branch?.trim();
  return rowSubline(project, branch === "" ? undefined : branch);
}

// ───────────────────────────── checkout (new sessions) ─────────────────────────────

/** Where a new session runs. Cloud is the web's and the desktop composer's third choice. */
export type CheckoutKind = "local" | "newWorktree" | "cloud";

/** The resolved action for a session in a project, on send (view.rs:997-1009). */
export type CheckoutPlan =
  /** Run in the project folder as it is. `branch` undefined = refs never loaded. */
  | { kind: "current"; branch?: string }
  /** Reuse the picked ref's existing worktree. */
  | { kind: "existingWorktree"; path: string; branch: string }
  /** The host makes a `halterio/<name>` worktree off `base` when it runs the command. */
  | { kind: "newWorktree"; base?: string };

/**
 * view.rs:1011-1024. "Current worktree" is not a mode of its own: it is `local` when the
 * picked ref already has a worktree, and the session then runs there.
 */
export function checkoutPlan(kind: Exclude<CheckoutKind, "cloud">, picked: RepoRef | undefined): CheckoutPlan {
  if (kind === "newWorktree") return { kind: "newWorktree", base: picked?.name };
  if (picked?.worktreePath !== undefined) return { kind: "existingWorktree", path: picked.worktreePath, branch: picked.name };
  return { kind: "current", branch: picked?.name };
}

/** view.rs:1026-1037. The label of the checkout trigger. */
export function checkoutLabel(kind: CheckoutKind, picked: RepoRef | undefined): string {
  if (kind === "cloud") return "Cloud";
  if (kind === "newWorktree") return "New worktree";
  return picked?.worktreePath !== undefined ? "Current worktree" : "Current checkout";
}

/**
 * view.rs:273-289. The repository identity for a Cloud project of `githubRepo`: the one a
 * clone of that repository on a computer already has (a full clone's `commit:<root>`
 * first), else the normalised remote form.
 */
export function cloudRepositoryId(spaces: readonly Space[], githubRepo: string): string {
  const wanted = githubRepo.toLowerCase();
  let best: { space: Space; id: string } | undefined;
  const rank = (c: { space: Space; id: string }): [number, number, string] => [c.id.startsWith("commit:") ? 0 : 1, c.space.createdAt, c.space.id];
  for (const space of spaces) {
    if (space.deviceId.startsWith(CLOUD_DEVICE_PREFIX)) continue;
    if (space.githubRepo?.toLowerCase() !== wanted || !space.repositoryId) continue;
    const id = space.repositoryId;
    // The repository itself, not a folder inside it (`<identity>:<path>`).
    if ((id.startsWith("commit:") ? id.slice("commit:".length) : id).includes(":")) continue;
    const candidate = { space, id };
    if (!best) {
      best = candidate;
      continue;
    }
    const [a, b] = [rank(candidate), rank(best)];
    if (a[0] < b[0] || (a[0] === b[0] && (a[1] < b[1] || (a[1] === b[1] && a[2] < b[2])))) best = candidate;
  }
  return best ? best.id : `github.com/${wanted}`;
}

/** "42s", "3m 05s", "1h 12m": for "Worked for {duration}". */
export function formatDuration(ms: number): string {
  const secs = Math.max(0, Math.round(ms / 1000));
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ${String(secs % 60).padStart(2, "0")}s`;
  return `${Math.floor(mins / 60)}h ${String(mins % 60).padStart(2, "0")}m`;
}

// ───────────────────────────── agents and models ─────────────────────────────

export const REASONING_LABELS: Record<ReasoningLevel, string> = {
  minimal: "Minimal",
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "X-High",
  max: "Max",
  ultra: "Ultra",
  ultracode: "Ultracode",
  ultrathink: "Ultrathink",
};

/** registry.rs:65-72. */
export const harnessEnabled = (h: HarnessDescriptor): boolean =>
  h.enabled ?? ((h.installed ?? true) && h.id !== "mock");

/** "Steers mid-turn": shows the Steer action on queued rows. */
export const steersMidTurn = (h: Pick<HarnessDescriptor, "supportsSteering" | "steeringMode"> | undefined): boolean =>
  h !== undefined && h.supportsSteering && h.steeringMode === "step-boundary";

/** pickers.rs:183-225. `high`, else `medium`, else the ladder's first, else none. */
export function defaultReasoning(ladder: readonly ReasoningLevel[], remembered?: ReasoningLevel | null): ReasoningLevel | null {
  if (remembered && ladder.includes(remembered)) return remembered;
  if (ladder.includes("high")) return "high";
  if (ladder.includes("medium")) return "medium";
  return ladder[0] ?? null;
}

/** pickers.rs:246-262. Drop option selections the model does not offer; fill defaults. */
export function resolveModelOptions(model: Pick<Model, "options"> | undefined, selected: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const option of model?.options ?? []) {
    const chosen = selected[option.id];
    if (typeof chosen === "string" && option.choices.some((c) => c.id === chosen)) out[option.id] = chosen;
  }
  return out;
}

const AGENT_NAMES: Record<HarnessId, string> = {
  "claude-code": "Claude Code",
  codex: "Codex",
  cursor: "Cursor",
  devin: "Devin",
  grok: "Grok",
  hermes: "Hermes",
  pi: "Pi",
  opencode: "OpenCode",
  antigravity: "Antigravity",
  copilot: "Copilot",
  "oh-my-pi": "oh-my-pi",
  mock: "Mock",
};
/** Fallback agent name when a device's catalog has not loaded. */
export const agentName = (id: HarnessId | string): string => AGENT_NAMES[id as HarnessId] ?? id;

// ───────────────────────────── tool chips ─────────────────────────────

/** cloud.rs:38-48. `start` | `wake` | `clone` | `branch` | … */
export function cloudSetupStep(c: ToolCall): string | undefined {
  if (c.kind !== "unknown" || typeof c.input !== "object" || c.input === null) return undefined;
  const v = (c.input as Record<string, unknown>)[CLOUD_SETUP_KEY];
  return typeof v === "string" ? v : undefined;
}

/** A subagent spawn: an `mcp` or `unknown` call named `Agent` or `Agent: …`. */
export function isSubagentCall(c: ToolCall): boolean {
  const name = c.kind === "mcp" ? c.tool : c.kind === "unknown" ? c.name : undefined;
  return name !== undefined && (name === "Agent" || name.startsWith("Agent: "));
}

/** view.rs:817-862. `[label, detail]`. */
export function toolChipContent(c: ToolCall): [label: string, detail: string] {
  const raw = ((): [string, string] => {
    // The `halterio` server's sandbox tools read as what they do (docs/design/cloud-sandboxes.md §10.6).
    const sandbox = sandboxChip(c);
    if (sandbox) return sandbox;
    switch (c.kind) {
      case "exec":
        return ["Run", c.command];
      case "readFile":
        return ["Read", c.path];
      case "writeFile":
        return ["Write", c.path];
      case "editFile":
        return ["Edit", c.path];
      case "applyPatch":
        return ["Patch", c.path ?? "workspace"];
      case "search":
        return ["Search", c.path !== undefined ? `${c.pattern} in ${c.path}` : c.pattern];
      case "glob":
        return ["Glob", c.pattern];
      case "webFetch":
        return ["Fetch", c.url];
      case "webSearch":
        return ["Web", c.query];
      case "todo":
        return ["Todo", `${c.items.filter((i) => i.done).length}/${c.items.length} done`];
      case "mcp":
        return ["MCP", `${c.server}${SEP}${c.tool}`];
      case "unknown":
        if (cloudSetupStep(c) !== undefined) return ["Cloud", c.name];
        if (c.name.startsWith("Agent: ")) return ["Agent", c.name.slice("Agent: ".length)];
        if (c.name === "Agent") return ["Agent", ""];
        return ["Tool", c.name];
      default:
        // A tool kind from a newer host.
        return ["Tool", String((c as { kind?: unknown }).kind ?? "")];
    }
  })();
  return [raw[0], singleLine(raw[1])];
}

/** The desktop's icon for a tool chip (theme-assets §2.2). Names are files in assets/icons. */
export function toolIconName(c: ToolCall): string {
  switch (c.kind) {
    case "exec":
      return "terminal";
    case "readFile":
    case "applyPatch":
      return "document";
    case "writeFile":
      return "document-add";
    case "editFile":
      return "pen";
    case "search":
      return "magnifer";
    case "glob":
      return "folder-with-files";
    case "webFetch":
    case "webSearch":
      return "global";
    case "todo":
      return "checklist";
    default: {
      const sandbox = sandboxIcon(c);
      if (sandbox !== undefined) return sandbox;
      if (isSubagentCall(c)) return "bot";
      const step = cloudSetupStep(c);
      if (step === "clone" || step === "branch") return "git-branch";
      if (step !== undefined) return "cloud";
      return "widget";
    }
  }
}

const plural = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

/** view.rs:867-962. The one-line summary of a folded tool group. */
export function toolGroupSummary(tools: readonly (readonly [ToolCall, boolean])[]): string {
  if (tools.length > 0 && tools.every(([c]) => cloudSetupStep(c) !== undefined)) {
    let s = tools.some(([c]) => cloudSetupStep(c) === "wake") ? "Woke the Cloud machine" : "Set up the Cloud machine";
    const failedSteps = tools.filter(([, e]) => e).length;
    if (failedSteps > 0) s += `${SEP}${failedSteps} failed`;
    return s;
  }
  let commands = 0;
  let reads = 0;
  let searches = 0;
  let fetches = 0;
  let todos = 0;
  let other = 0;
  let failed = 0;
  const edited: string[] = [];
  for (const [c, isError] of tools) {
    if (isError) failed++;
    switch (c.kind) {
      case "exec":
        commands++;
        break;
      case "writeFile":
      case "editFile":
        if (!edited.includes(c.path)) edited.push(c.path);
        break;
      case "applyPatch": {
        const p = c.path ?? "patch";
        if (!edited.includes(p)) edited.push(p);
        break;
      }
      case "readFile":
        reads++;
        break;
      case "search":
      case "glob":
      case "webSearch":
        searches++;
        break;
      case "webFetch":
        fetches++;
        break;
      case "todo":
        todos++;
        break;
      default:
        // A command run in a sandbox is still a command.
        if (sandboxToolOf(c) === "sandbox_run") commands++;
        else other++;
        break;
    }
  }
  const seg: string[] = [];
  if (commands > 0) seg.push(`ran ${plural(commands, "command", "commands")}`);
  if (edited.length > 0) seg.push(`edited ${plural(edited.length, "file", "files")}`);
  if (reads > 0) seg.push(`read ${plural(reads, "file", "files")}`);
  if (searches > 0) seg.push(`searched ${plural(searches, "time", "times")}`);
  if (fetches > 0) seg.push(`fetched ${plural(fetches, "page", "pages")}`);
  if (todos > 0) seg.push("updated todos");
  if (other > 0) seg.push(`called ${plural(other, "tool", "tools")}`);
  if (seg.length === 0) seg.push(plural(tools.length, "tool", "tools"));
  if (failed > 0) seg.push(`${failed} failed`);
  const s = seg.join(SEP);
  return s.charAt(0).toUpperCase() + s.slice(1);
}

// ───────────────────────────── attachments in a prompt ─────────────────────────────

/**
 * The trailer's header for every attached file, images or not: the engine, the desktop
 * (crates/ui/src/attachments.rs) and this app all look for exactly this line.
 */
const ATTACHMENT_HEADER = "Attached images (local files — open them to view):";

/** A path or file name the transcript draws as a picture; anything else is a file chip. */
export const isImagePath = (path: string): boolean => /\.(png|jpe?g|gif|webp|bmp|heic|tiff?)$/i.test(path);

/** The engine's cap on one uploaded file (crates/engine/src/uploads.rs `MAX_BYTES`). */
export const MAX_ATTACHMENT_BYTES = 32 * 1024 * 1024;

/**
 * Whether a file of `size` bytes passes the engine's upload check. It measures the staged
 * base64 (`len * 3 / 4`), which rounds the size up to whole 3-byte groups, so a file
 * within two bytes of 32 MiB is still refused there.
 */
export const attachmentFits = (size: number): boolean => Math.ceil(size / 3) * 3 <= MAX_ATTACHMENT_BYTES;

/** attachments.rs:108-126. The prompt text that carries attachment paths as a trailer. */
export function withAttachments(text: string, paths: readonly string[]): string {
  if (paths.length === 0) return text;
  const body = text.trim() !== "" ? text : attachedPlaceholder(paths);
  return `${body}\n\n${ATTACHMENT_HEADER}\n${paths.map((p) => `- ${p}`).join("\n")}`;
}

/** The text of a message that is only attachments. */
export const attachedPlaceholder = (paths: readonly string[]): string =>
  paths.every(isImagePath) ? "See the attached image(s)." : "See the attached file(s).";

/** Parse the trailer back out of a user message, to draw thumbnails. */
export function splitAttachmentTrailer(text: string): { text: string; paths: string[] } {
  const at = text.lastIndexOf(`\n\n${ATTACHMENT_HEADER}\n`);
  if (at < 0) return { text, paths: [] };
  const lines = text.slice(at + 2 + ATTACHMENT_HEADER.length + 1).split("\n");
  if (lines.length === 0 || !lines.every((l) => l.startsWith("- "))) return { text, paths: [] };
  return { text: text.slice(0, at), paths: lines.map((l) => l.slice(2)) };
}

// ───────────────────────────── workspace snapshot ─────────────────────────────

export interface DeviceView {
  id: string;
  device: Device;
  name: string;
  presence: DevicePresence;
  /**
   * A Cloud machine: `platform: "cloud"`, a `cloud-` id, or the device id of one of the
   * account's Cloud computers (`WorkspaceInput.cloudDevices`). A Cloud computer registers
   * as an ordinary Linux device, so only the Cloud list tells.
   */
  isCloud: boolean;
  /** Can run agents (not a phone or tablet). */
  canHost: boolean;
  /** `presence[id] ?? row.lastSeenAt`, for "last seen" text. */
  lastSeenAt?: number;
}

export interface ProjectView {
  /** `projectKey`: one project per repository across devices. */
  key: string;
  /** The representative space: its name and colour stand for the group. */
  space: Space;
  name: string;
  /** 0–7. */
  colorIndex: number;
  /** Every space of the project, oldest first. One per device that has a checkout. */
  spaces: Space[];
  gitDetected: boolean;
  githubRepo?: string;
  /** Most urgent status among its active sessions. */
  indicator: ChatIndicator;
  unseenCount: number;
  sessionCount: number;
}

export interface SideChatRollup {
  /** Live (unarchived) direct side chats: the desktop's "N side" (side_chat_attention.rs `side_chat_rollup`). */
  total: number;
  /** Live descendants waiting on an answer, side chats of side chats included. */
  needsYou: number;
  running: number;
  /** Direct children, settled ones included, by recency. */
  childIds: string[];
}

export interface SessionView {
  id: string;
  chat: Chat;
  session?: Session;
  /** `chatTitle`: never empty. */
  title: string;
  untitled: boolean;
  /** What the row shows: display status with the pending-send overlay. */
  indicator: ChatIndicator;
  /** Native run only: drives Send / Queue / Stop. */
  nativeIndicator: ChatIndicator;
  /** `indicator` escalated to awaitingInput when a live side chat needs you. For grouping only. */
  groupIndicator: ChatIndicator;
  /** A local send the host has not adopted yet. */
  sendState?: SendState;
  /** "Running", "Needs you", "Failed", "Done", "Queued"; undefined when idle. */
  statusLabel?: string;
  unseen: boolean;
  runningSubagents: number;
  /** Set while a snooze row exists with `until > 0`. */
  snoozeUntil?: number;
  /** The snooze hides it from the main list right now. */
  snoozed: boolean;
  /** `chat.archived`. */
  settled: boolean;
  pinned: boolean;
  topLevel: boolean;
  /** Its space exists (or it has none). Orphans are hidden from every active list. */
  active: boolean;
  projectKey: string;
  projectName: string;
  deviceId: string;
  deviceName: string;
  devicePresence: DevicePresence;
  onCloud: boolean;
  branch?: string;
  harness?: HarnessId;
  /** The one pull request the row shows. */
  pullRequest?: ChangeRequestSummary;
  pullRequestUrl?: string;
  /** Every pull request linked to the session and not dismissed, open ones first, then newest (WA15). */
  pullRequestLinks?: readonly SessionPullRequestLink[];
  sideChats: SideChatRollup;
  /** `lastMessageAt ?? createdAt`. */
  sortAt: number;
  /** Its row in the Hive, when it is a bug (a top-level session only). */
  bug?: HiveBug;
  /** Its Cloud sandbox (`cloud-sandbox:<chatId>`, docs/design/cloud-sandboxes.md §10.2), when it has one. */
  sandbox?: SessionSandbox;
}

export interface Preferences {
  /** Pins and sections can be edited only once the `sidebarPins` preference row exists. */
  pinsReady: boolean;
  settleOnMerge: boolean;
  /** 0, 1, 3, 7 or 14. */
  settleIdleDays: number;
  meshAgents: boolean;
  limitResume: boolean;
}

export const DEFAULT_PREFERENCES: Preferences = {
  pinsReady: false,
  settleOnMerge: true,
  settleIdleDays: 3,
  meshAgents: true,
  limitResume: true,
};

/** A user-made sidebar section, already resolved from the registry's clocks. */
export interface SidebarSectionRow {
  id: string;
  name: string;
  collapsed: boolean;
  /** Member chat ids in member order. */
  chatIds: string[];
}

export interface WorkspaceSnapshot {
  /** False until the first registry state (or home-engine snapshot) arrived. */
  loaded: boolean;
  /** The clock every derived field was computed with. */
  now: number;
  /** Listable devices (no per-session Cloud machines): hosts first, then by name. */
  devices: DeviceView[];
  /** By `createdAt` of the representative space, then id. */
  projects: ProjectView[];
  /** Every session, side chats and settled ones included, by recency. */
  sessions: SessionView[];
  byId: ReadonlyMap<string, SessionView>;
  deviceById: ReadonlyMap<string, DeviceView>;
  preferences: Preferences;
  /** Ordered pins. */
  pinnedIds: string[];
  sections: SidebarSectionRow[];
  /**
   * The Hive's bugs whose session this view knows (top-level ones), the oldest first
   * (docs/design/hive.md). A bug leaves the session list for the Hive section.
   */
  hive: HiveBug[];
  /**
   * A bug's other conversations (H13), every row, the oldest first; which are live is for
   * src/ui/hive/threads.ts to say (the bug's session known, theirs top level and not settled).
   */
  hiveThreads: HiveThread[];
  /** The bugs' outcomes (H20) as their hosts publish them: only of listed bugs whose host keeps outcomes. */
  hiveOutcomes: HiveOutcome[];
  /** The person's own templates for new bugs (H18), the oldest first. */
  hiveTemplates: OwnTemplate[];
}

export const EMPTY_WORKSPACE: WorkspaceSnapshot = {
  loaded: false,
  now: 0,
  devices: [],
  projects: [],
  sessions: [],
  byId: new Map(),
  deviceById: new Map(),
  preferences: DEFAULT_PREFERENCES,
  pinnedIds: [],
  sections: [],
  hive: [],
  hiveThreads: [],
  hiveOutcomes: [],
  hiveTemplates: [],
};

export interface WorkspaceInput {
  devices: readonly Device[];
  spaces: readonly Space[];
  chats: readonly Chat[];
  sessions: readonly Session[];
  /**
   * deviceId → freshest presence beat, epoch ms. From the registry: `max(at)` of
   * `state.presence` and `presence` frames. From an engine's `WatchDevices`: that row's
   * `lastSeenAt`, which the engine already overlays with the freshest beat it heard (it
   * re-emits every 15 s). A registry row's own `lastSeenAt` is a boot/shutdown stamp and
   * is not a beat.
   */
  presence?: ReadonlyMap<string, number>;
  /** deviceId → the relay's answer, when known. */
  reachable?: ReadonlyMap<string, boolean>;
  /** False during the first 15 s after a registry `state`. Default true. */
  presenceWarm?: boolean;
  /**
   * Device ids of the account's Cloud computers (`CloudComputers[].deviceId`). A Cloud
   * computer registers as an ordinary Linux device: this is what marks it `isCloud`.
   */
  cloudDevices?: ReadonlySet<string>;
  /** chatId → `until` (only rows with `until > 0`). */
  snoozes?: ReadonlyMap<string, number>;
  pullRequests?: readonly SessionPullRequestLink[];
  /** chatId → local send not yet adopted by the host. */
  sends?: ReadonlyMap<string, SendState>;
  preferences?: Partial<Preferences>;
  pinnedIds?: readonly string[];
  sections?: readonly SidebarSectionRow[];
  /** The Hive's rows (`hive:<chatId>` with `member: true`), any order. */
  hive?: readonly HiveBug[];
  /** `hive-thread:<chatId>` rows (H13), any order. */
  hiveThreads?: readonly HiveThread[];
  /** `hive-outcome:<chatId>` rows (H20), any order. */
  hiveOutcomes?: readonly HiveOutcome[];
  /** `hive-template:<id>` rows (H18), any order. */
  hiveTemplates?: readonly OwnTemplate[];
  /** Sessions' sandbox records (`cloud-sandbox:<chatId>` rows), any order. */
  sandboxes?: readonly SessionSandbox[];
  now: number;
  loaded?: boolean;
}

/** The links a session card lists: not dismissed, open first, then newest. */
export function visiblePullRequests(links: readonly SessionPullRequestLink[]): SessionPullRequestLink[] {
  const open = (l: SessionPullRequestLink) => (l.summary?.state === "open" ? 1 : 0);
  return links.filter((l) => l.source !== "dismissed").sort((a, b) => open(b) - open(a) || b.linkedAt - a.linkedAt);
}

/** session_pull_requests.rs:108-115. Max by (open, linkedAt) among non-dismissed links. */
export function shownPullRequest(links: readonly SessionPullRequestLink[]): SessionPullRequestLink | undefined {
  let best: SessionPullRequestLink | undefined;
  for (const link of links) {
    if (link.source === "dismissed") continue;
    if (!best) {
      best = link;
      continue;
    }
    const a = link.summary?.state === "open" ? 1 : 0;
    const b = best.summary?.state === "open" ? 1 : 0;
    if (a > b || (a === b && link.linkedAt > best.linkedAt)) best = link;
  }
  return best;
}

/**
 * Derive the workspace snapshot from rows (registry-and-bff §A6 steps 1–4, 9, 10).
 * Both backends call this; re-run it when rows change and on a timer, because staleness
 * and presence expire without any frame.
 */
export function buildWorkspace(input: WorkspaceInput): WorkspaceSnapshot {
  const now = input.now;
  const presence = input.presence ?? new Map<string, number>();
  const reachable = input.reachable ?? new Map<string, boolean>();
  const warm = input.presenceWarm ?? true;
  const cloudDevices = input.cloudDevices ?? new Set<string>();

  const viewOf = (d: Device): DeviceView => {
    const beat = Math.max(presence.get(d.id) ?? -Infinity, d.lastSeenAt ?? -Infinity);
    const lastSeenAt = Number.isFinite(beat) ? beat : undefined;
    const cloud = isCloudDevice(d.id, d.platform) || cloudDevices.has(d.id);
    return {
      id: d.id,
      device: d,
      name: deviceDisplayName(d),
      presence: devicePresence(d, presence.get(d.id), now, { reachable: reachable.get(d.id), warm, cloud }),
      isCloud: cloud,
      canHost: canHost(d),
      lastSeenAt,
    };
  };
  const deviceById = new Map<string, DeviceView>();
  for (const d of input.devices) deviceById.set(d.id, viewOf(d));
  const devices = [...deviceById.values()]
    .filter((d) => !d.device.capabilities.includes(CAP.cloudSession))
    .sort(
      (a, b) =>
        Number(b.canHost) - Number(a.canHost) || cmp(a.name.toLowerCase(), b.name.toLowerCase()) || cmp(a.id, b.id),
    );

  const spaces = new Map(input.spaces.map((s) => [s.id, s]));
  const sessionRows = new Map(input.sessions.map((s) => [s.chatId, s]));
  const chats = new Map(input.chats.map((c) => [c.id, c]));
  const sends = input.sends ?? new Map<string, SendState>();
  const snoozes = input.snoozes ?? new Map<string, number>();
  const pinned = new Set(input.pinnedIds ?? []);

  const linksByChat = new Map<string, SessionPullRequestLink[]>();
  for (const link of input.pullRequests ?? []) {
    if (!chats.has(link.chatId)) continue;
    const list = linksByChat.get(link.chatId);
    if (list) list.push(link);
    else linksByChat.set(link.chatId, [link]);
  }

  const childrenOf = new Map<string, Chat[]>();
  for (const c of input.chats) {
    if (c.parentChatId === undefined) continue;
    const list = childrenOf.get(c.parentChatId);
    if (list) list.push(c);
    else childrenOf.set(c.parentChatId, [c]);
  }

  const ownIndicator = new Map<string, ChatIndicator>();
  for (const c of input.chats) {
    const send = sends.get(c.id);
    ownIndicator.set(c.id, send === "pending" ? "working" : displayStatus(c, sessionRows.get(c.id), now));
  }

  const rollupOf = (id: string): SideChatRollup => {
    const direct = [...(childrenOf.get(id) ?? [])].sort(byRecency);
    // "N side" counts direct side chats; what needs you, or runs, counts at any depth.
    const total = direct.filter((c) => !c.archived).length;
    let needsYou = 0;
    let running = 0;
    const seen = new Set<string>([id]);
    const walk = (parent: string) => {
      for (const child of childrenOf.get(parent) ?? []) {
        if (seen.has(child.id)) continue;
        seen.add(child.id);
        if (!child.archived) {
          const i = ownIndicator.get(child.id);
          if (i === "awaitingInput") needsYou++;
          else if (i === "working") running++;
        }
        walk(child.id);
      }
    };
    walk(id);
    return { total, needsYou, running, childIds: direct.map((c) => c.id) };
  };

  // A line whose time is up asks again: dropping its snooze here is what makes it return by itself (H19).
  const hiveInput = (input.hive ?? []).map((bug) => (bug.snoozed ? withSnoozed(bug, now) : bug));
  const bugRows = new Map(hiveInput.map((b) => [b.sessionId, b]));
  const sandboxRows = new Map((input.sandboxes ?? []).map((r) => [r.sessionId, r]));
  const sessions: SessionView[] = [...input.chats].sort(byRecency).map((chat) => {
    const session = sessionRows.get(chat.id);
    const send = sends.get(chat.id);
    const indicator = ownIndicator.get(chat.id) ?? "idle";
    const space = chat.spaceId !== undefined ? spaces.get(chat.spaceId) : undefined;
    const rep = space ? representativeSpace(input.spaces, space) : undefined;
    const device = deviceById.get(chat.deviceId);
    const snoozeUntil = snoozes.get(chat.id);
    const sideChats = rollupOf(chat.id);
    const groupIndicator: ChatIndicator =
      (indicator === "working" || indicator === "idle") && sideChats.needsYou > 0 ? "awaitingInput" : indicator;
    const link = shownPullRequest(linksByChat.get(chat.id) ?? []);
    const onCloud = device ? device.isCloud : isCloudDevice(chat.deviceId) || cloudDevices.has(chat.deviceId);
    return {
      id: chat.id,
      chat,
      session,
      title: chatTitle(chat),
      untitled: chat.title === undefined || chat.title.trim() === "",
      indicator,
      nativeIndicator: send === "pending" ? "working" : nativeDisplayStatus(chat, session, now),
      groupIndicator,
      sendState: send,
      statusLabel: statusLabel(indicator, send),
      unseen: hasUnseenActivity(chat, session),
      runningSubagents: runningSubagents(session, now),
      snoozeUntil,
      snoozed: snoozeHides(snoozeUntil, indicator, now),
      settled: chat.archived,
      pinned: pinned.has(chat.id),
      topLevel: isTopLevel(chat),
      active: chat.spaceId === undefined || space !== undefined,
      projectKey: space ? projectKey(space) : `home:${chat.deviceId}`,
      projectName: rep ? spaceDisplayName(rep) : NO_PROJECT,
      deviceId: chat.deviceId,
      deviceName: device ? device.name : deviceDisplayName(undefined, chat.deviceId),
      devicePresence: device ? device.presence : onCloud ? "asleep" : "unknown",
      onCloud,
      branch: rowBranch(chat),
      harness: chat.config?.harness,
      pullRequest: link?.summary,
      pullRequestUrl: link?.url,
      ...(linksByChat.has(chat.id) ? { pullRequestLinks: visiblePullRequests(linksByChat.get(chat.id) ?? []) } : {}),
      sideChats,
      sortAt: sortKey(chat),
      ...(isTopLevel(chat) && bugRows.has(chat.id) ? { bug: bugRows.get(chat.id) } : {}),
      ...(sandboxRows.has(chat.id) ? { sandbox: sandboxRows.get(chat.id) } : {}),
    };
  });
  const byId = new Map(sessions.map((s) => [s.id, s]));

  const groups = new Map<string, Space[]>();
  for (const s of input.spaces) {
    const key = projectKey(s);
    const list = groups.get(key);
    if (list) list.push(s);
    else groups.set(key, [s]);
  }
  const projects: ProjectView[] = [...groups.entries()]
    .map(([key, members]) => {
      const sorted = [...members].sort((a, b) => a.createdAt - b.createdAt || cmp(a.id, b.id));
      const rep = sorted[0] as Space;
      const mine = sessions.filter((s) => s.projectKey === key && s.topLevel && !s.settled && s.active);
      return {
        key,
        space: rep,
        name: spaceDisplayName(rep),
        colorIndex: projectColorIndex(rep.path),
        spaces: sorted,
        gitDetected: sorted.some((s) => s.gitDetected),
        githubRepo: sorted.find((s) => s.githubRepo)?.githubRepo,
        indicator: mostUrgent(mine.map((s) => s.indicator)),
        unseenCount: mine.filter((s) => s.unseen).length,
        sessionCount: mine.length,
      };
    })
    .sort((a, b) => a.space.createdAt - b.space.createdAt || cmp(a.space.id, b.space.id));

  return {
    loaded: input.loaded ?? true,
    now,
    devices,
    projects,
    sessions,
    byId,
    deviceById,
    preferences: { ...DEFAULT_PREFERENCES, ...input.preferences },
    pinnedIds: [...(input.pinnedIds ?? [])],
    sections: [...(input.sections ?? [])],
    // A view lists the bugs whose session it knows; a side chat can't be one.
    hive: sortBugs(hiveInput.filter((b) => byId.get(b.sessionId)?.topLevel === true)),
    hiveThreads: [...(input.hiveThreads ?? [])].sort((a, b) => a.createdAt - b.createdAt || (a.sessionId < b.sessionId ? -1 : a.sessionId > b.sessionId ? 1 : 0)),
    hiveOutcomes: (input.hiveOutcomes ?? []).filter((o) => {
      const s = bugRows.has(o.sessionId) ? byId.get(o.sessionId) : undefined;
      return s?.topLevel === true && keepsOutcomes(deviceById.get(s.deviceId));
    }),
    hiveTemplates: sortOwnTemplates(input.hiveTemplates ?? []),
  };
}

/** `bug` without the snoozes that are over or whose line is gone. */
function withSnoozed(bug: HiveBug, now: number): HiveBug {
  const { snoozed = [], ...rest } = bug;
  const kept = cleanSnoozed(snoozed, bug.needs ?? [], now);
  return kept.length === snoozed.length ? bug : kept.length > 0 ? { ...rest, snoozed: kept } : rest;
}

/** Whether the host keeps a bug's outcome (H20). An older one shows none. */
export const keepsOutcomes = (host: Pick<DeviceView, "device"> | undefined): boolean => host?.device.capabilities.includes(CAP.hiveOutcomes) ?? false;

// ───────────────────────────── sidebar ─────────────────────────────

export type SidebarOrganize = "list" | "project" | "device" | "attention";
export type SidebarSort = "updated" | "created";

export interface SidebarOptions {
  organize?: SidebarOrganize;
  sort?: SidebarSort;
  /** For By attention: the hold from `updateAttentionHold`. */
  hold?: AttentionHold;
  /** Only sessions of this project (`ProjectView.key`): the project filter. */
  projectKey?: string;
}

export interface SidebarGroup {
  /** Stable key: `all`, a project key, a device id, or an attention key. */
  key: string;
  kind: "all" | "project" | "device" | "attention";
  label: string;
  sessions: SessionView[];
}

export interface SidebarModel {
  pinned: SessionView[];
  /** User sections, in section order; a collapsed one keeps its members for the count. */
  sections: { id: string; name: string; collapsed: boolean; sessions: SessionView[] }[];
  /** "The rest": one `all` group in list mode. */
  groups: SidebarGroup[];
  /** By `until` ascending. */
  snoozed: SessionView[];
  /** Settled top-level sessions, by recency. */
  settled: SessionView[];
  /** No active session at all: show "No sessions yet". */
  empty: boolean;
  /** The group each visible row was drawn in; feed back through `AttentionHold.lastDrawn`. */
  drawn: ReadonlyMap<string, AttentionGroup>;
}

/** registry-and-bff §A6 steps 4–8. */
export function buildSidebar(ws: WorkspaceSnapshot, options: SidebarOptions = {}): SidebarModel {
  const organize = options.organize ?? "list";
  const order = options.sort === "created" ? byCreated : byRecency;
  const bySession = (a: SessionView, b: SessionView) => order(a.chat, b.chat);

  const active = ws.sessions.filter(
    (s) =>
      s.topLevel &&
      !s.settled &&
      s.active &&
      (options.projectKey === undefined || s.projectKey === options.projectKey),
  );
  // Bugs are drawn in the Hive, not in the list (shell/hive.rs `hive_ids`). Snoozed or
  // settled, a bug is where any session would be.
  const bugs = new Set(ws.hive.map((b) => b.sessionId));
  // H13: the live conversations of the bugs the Hive section lists go with them; a settled or
  // snoozed bug's stay here (threads.rs `thread_ids`).
  const rowed = ws.hive.map((b) => b.sessionId).filter((id) => {
    const s = ws.byId.get(id);
    return s !== undefined && !s.settled && !s.snoozed && s.active;
  });
  const conversations = threadIds(ws, rowed);
  const listed = active.filter((s) => !s.snoozed && !bugs.has(s.id) && !conversations.has(s.id)).sort(bySession);
  const listedIds = new Map(listed.map((s) => [s.id, s]));

  const pinned: SessionView[] = [];
  const placed = new Set<string>();
  if (ws.preferences.pinsReady) {
    for (const id of ws.pinnedIds) {
      const s = listedIds.get(id);
      if (s && !placed.has(id)) {
        pinned.push(s);
        placed.add(id);
      }
    }
  }
  const sections = ws.preferences.pinsReady
    ? ws.sections.map((section) => {
        const members: SessionView[] = [];
        for (const id of section.chatIds) {
          const s = listedIds.get(id);
          if (s && !placed.has(id)) {
            members.push(s);
            placed.add(id);
          }
        }
        return { id: section.id, name: section.name, collapsed: section.collapsed, sessions: members };
      })
    : [];

  const rest = listed.filter((s) => !placed.has(s.id));
  const drawn = new Map<string, AttentionGroup>();
  const groups: SidebarGroup[] = [];
  const push = (key: string, kind: SidebarGroup["kind"], label: string, s: SessionView) => {
    let g = groups.find((x) => x.key === key);
    if (!g) {
      g = { key, kind, label, sessions: [] };
      groups.push(g);
    }
    g.sessions.push(s);
  };

  if (organize === "list") {
    if (rest.length > 0) groups.push({ key: "all", kind: "all", label: "Sessions", sessions: rest });
  } else if (organize === "project") {
    for (const s of rest) push(s.projectKey, "project", s.projectName, s);
  } else if (organize === "device") {
    for (const s of rest) push(s.deviceId, "device", s.deviceName, s);
  } else {
    const hold = options.hold;
    for (const s of rest) {
      const g = attentionGroup(s.groupIndicator, hold?.chatId === s.id ? hold.held : undefined);
      drawn.set(s.id, g);
      push(ATTENTION_KEYS[g], "attention", ATTENTION_LABELS[g], s);
    }
    const rank = (g: SidebarGroup) => attentionGroupFromKey(g.key) ?? 2;
    groups.sort((a, b) => rank(a) - rank(b));
  }

  const snoozed = active
    .filter((s) => s.snoozed)
    .sort((a, b) => (a.snoozeUntil ?? 0) - (b.snoozeUntil ?? 0) || cmp(a.id, b.id));
  const settled = ws.sessions
    .filter((s) => s.topLevel && s.settled && (options.projectKey === undefined || s.projectKey === options.projectKey))
    .sort((a, b) => byRecency(a.chat, b.chat));

  return { pinned, sections, groups, snoozed, settled, empty: !active.some((s) => !bugs.has(s.id) && !conversations.has(s.id)), drawn };
}

/**
 * How a Cloud computer can be used from here.
 *   - `ready`: running, and the home engine is paired with it: sessions can start on it.
 *   - `asleep`: stopped; starting a session or `CloudApi.startComputer` wakes it.
 *   - `busy`: a lifecycle step is in flight.
 *   - `notConnected`: running, but the home engine is not paired with it yet
 *     (`CloudApi.connectComputer`).
 *   - `error`: its last step failed (`computer.error`).
 */
export type CloudComputerUse = "ready" | "asleep" | "busy" | "notConnected" | "error";

export function cloudComputerUse(ws: Pick<WorkspaceSnapshot, "deviceById">, computer: CloudComputer): CloudComputerUse {
  switch (computer.state) {
    case "provisioning":
    case "starting":
    case "updating":
    case "stopping":
    case "deleting":
      return "busy";
    case "error":
      return "error";
    case "stopped":
      return "asleep";
    default: {
      // The home engine lists the Cloud computers it is paired with as devices.
      const paired = computer.deviceId !== undefined && ws.deviceById.has(computer.deviceId);
      return paired ? "ready" : "notConnected";
    }
  }
}

/** A Cloud computer runs an older Halterio than the latest release (cloud.rs:292-306). */
export function cloudComputerCanUpdate(computer: Pick<CloudComputer, "state" | "version">, latest: string | undefined): boolean {
  if (latest === undefined || computer.state !== "ready") return false;
  return computer.version === undefined || releaseOrder(computer.version, latest) < 0;
}

/** cloud.rs:308-336. Orders `0.5.0`, `v0.5.1-rc.1`: numeric core, a pre-release before its release. */
export function releaseOrder(a: string, b: string): number {
  const parse = (v: string): { core: [number, number, number]; pre?: string } | undefined => {
    const t = v.trim().replace(/^v+/, "");
    const cut = t.search(/[-+]/);
    const core = cut < 0 ? t : t.slice(0, cut);
    const pre = cut >= 0 && t[cut] === "-" ? t.slice(cut + 1) : undefined;
    const nums = core.split(".");
    if (nums.length !== 3 || !nums.every((n) => /^\d+$/.test(n))) return undefined;
    return { core: nums.map(Number) as [number, number, number], pre };
  };
  const [pa, pb] = [parse(a), parse(b)];
  if (!pa || !pb) return cmp(a, b);
  for (let i = 0; i < 3; i++) {
    const d = (pa.core[i] as number) - (pb.core[i] as number);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  if (pa.pre === undefined && pb.pre === undefined) return 0;
  if (pa.pre === undefined) return 1;
  if (pb.pre === undefined) return -1;
  return cmp(pa.pre, pb.pre);
}

/** Direct side chats of a session (settled ones included), by recency. */
export function sideChatsOf(ws: WorkspaceSnapshot, chatId: string): SessionView[] {
  const parent = ws.byId.get(chatId);
  if (!parent) return [];
  const out: SessionView[] = [];
  for (const id of parent.sideChats.childIds) {
    const s = ws.byId.get(id);
    if (s) out.push(s);
  }
  return out;
}

/** "3 side · 1 needs you": the rollup beside a row's status. Undefined with no live side chats. */
export function sideChatRollupLabel(r: SideChatRollup): string | undefined {
  if (r.total === 0) return undefined;
  const parts = [`${r.total} side`];
  if (r.needsYou > 0) parts.push(`${r.needsYou} needs you`);
  return parts.join(SEP);
}

/**
 * What a row's rollup shows (side_chat_attention.rs `render_rollup`): "3 side", then
 * "1 needs you" when one waits. A compact row has room for what needs the person and no
 * more, so it shows only that. Undefined with no live side chats.
 */
export function sideChatRollupParts(r: SideChatRollup, compact: boolean): { side?: string; needsYou?: string } | undefined {
  if (r.total === 0) return undefined;
  const needsYou = r.needsYou > 0 ? `${r.needsYou} needs you` : undefined;
  return compact ? { needsYou } : { side: `${r.total} side`, needsYou };
}
