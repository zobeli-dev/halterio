/**
 * The Halterio bot, v1 (docs/design/halterio-bot.md §11): Linear agent
 * sessions and GitHub mentions become tasks for one of the person's
 * computers. OFF unless `BOT_INTAKE` is `on`; with it off every `/bot/*`
 * route answers 404, as if it didn't exist (the way `HOOKS_INTAKE` works).
 *
 * The parts, as hooks.ts / hook-routes.ts split outside calls:
 *
 * - this module: what is pure — the switch, the limits, the task the edge
 *   hands a computer (§11.2), its size caps, the hand-over commands and how
 *   their verdict is read, the events a computer sends back (§11.4) and the
 *   tables;
 * - linear.ts and github.ts: each source's signatures, payloads, API calls
 *   and how an event reads there;
 * - bot-index.ts: the `BotIndex` Durable Object (identity links, sealed
 *   Linear app tokens, task → account, delivery dedupe);
 * - bot-book.ts: the bot block of `CloudAccount` (settings, task records,
 *   delivery, events back to the thread);
 * - routes.ts: the HTTP surface.
 *
 * Nothing here logs a token, a body or a secret.
 */
import type { Env } from "../env";
import { fileCommands } from "../cloud/hooks";
import type { ExecResult } from "../cloud/sandbox-provider";
import { b64urlEncode } from "../cloud/crypto";

/** The switch. Anything but `on` is off. */
export const botOn = (env: Pick<Env, "BOT_INTAKE">): boolean => env.BOT_INTAKE?.trim() === "on";

const HOUR_MS = 3_600_000;
const DAY_MS = 24 * HOUR_MS;

// ── limits (§11.2, §11.5) ─────────────────────────────────────────────────
/** `request` is cut to this many UTF-8 bytes. */
export const MAX_REQUEST_BYTES = 16 * 1024;
/** Every `context` item's text together. */
export const MAX_CONTEXT_BYTES = 64 * 1024;
/** One context item before the total is looked at. */
const MAX_ITEM_BYTES = 32 * 1024;
/** Tasks waiting for their computer, per account. */
export const MAX_WAITING_TASKS = 20;
/** New tasks an hour, per account. */
export const MAX_TASKS_PER_HOUR = 30;
/** A task's record (never its text) is kept this long. */
export const TASK_RETENTION_MS = 30 * DAY_MS;
/** A reply token works this long, or until a final event. */
export const REPLY_TOKEN_TTL_MS = 7 * DAY_MS;
/** A task for a home computer not taken by then goes to the Cloud computer. */
export const HOME_FALLBACK_MS = HOUR_MS;
/** `GET /bot/tasks` lists this many, newest first. */
export const MAX_LISTED_TASKS = 50;
/** `finished` carries at most this much of the agent's summary. */
export const MAX_EVENT_TEXT = 4000;
/** An event body from a computer. */
export const MAX_EVENT_BODY = 32 * 1024;
/** Webhook bodies (Linear and GitHub send far less). */
export const MAX_WEBHOOK_BODY = 1024 * 1024;
/** GitHub context: the last this-many comments. */
export const GITHUB_CONTEXT_COMMENTS = 20;

/** Where a person links Linear and GitHub (the apps' Settings → Integrations,
 * §11.6); overridable for staging. */
export const connectUrl = (env: Pick<Env, "BOT_CONNECT_URL">): string =>
  env.BOT_CONNECT_URL?.trim() || "https://app.halterio.com/settings/integrations";

// ── ids and tokens ─────────────────────────────────────────────────────────

export const TASK_ID_RE = /^tsk_[0-9a-f]{32}$/;
export const newTaskId = (): string => `tsk_${crypto.randomUUID().replace(/-/g, "")}`;
/** 32 random bytes; the edge keeps only its hash. */
export const newReplyToken = (): string => b64urlEncode(crypto.getRandomValues(new Uint8Array(32)));
export const REPLY_TOKEN_RE = /^[A-Za-z0-9_-]{43}$/;

export type BotSource = "linear" | "github";
export const BOT_SOURCES: readonly BotSource[] = ["linear", "github"];

// ── the task (§11.2) ───────────────────────────────────────────────────────

export interface ContextItem {
  readonly label: string;
  readonly author?: string;
  readonly text: string;
}

export interface BotTask {
  readonly v: 1;
  readonly taskId: string;
  readonly conversation: string;
  readonly source: BotSource;
  readonly kind: "new" | "followUp";
  readonly sender: { readonly name: string; readonly handle?: string };
  readonly request: string;
  readonly context: readonly ContextItem[];
  readonly repository: { readonly fullName: string; readonly url: string } | null;
  readonly hints: { readonly names: readonly string[]; readonly repositories: readonly { fullName: string; confidence: number }[] };
  readonly links: { readonly thread?: string };
  readonly reply: { readonly url: string; readonly token: string };
}

/** What a source hands the account to make a task from. */
export interface TaskInput {
  readonly source: BotSource;
  readonly conversation: string;
  readonly kind: "new" | "followUp";
  readonly title: string;
  readonly sender: { readonly name: string; readonly handle?: string };
  readonly request: string;
  readonly context: readonly ContextItem[];
  readonly repository?: { readonly fullName: string; readonly url: string };
  readonly hints?: BotTask["hints"];
  readonly links?: BotTask["links"];
  /** Where answers go (bot-book.ts `ReplyTarget`). */
  readonly reply: ReplyTarget;
}

/** Where a task's events are written. */
export type ReplyTarget =
  | { readonly source: "linear"; readonly organizationId: string; readonly agentSessionId: string }
  | {
      readonly source: "github";
      readonly repository: string;
      readonly number: number;
      readonly installationId: number;
      /** The bot's comment, once it made one: edited for each event. */
      readonly commentId?: number;
      readonly mention: string;
    };

const encoder = new TextEncoder();
const decoder = new TextDecoder();
export const utf8Bytes = (text: string): number => encoder.encode(text).byteLength;

const CUT = "\n[…cut]";

/** `text` cut to at most `max` UTF-8 bytes (a marker included), never
 * inside a character. */
export const cutBytes = (text: string, max: number): string => {
  const bytes = encoder.encode(text);
  if (bytes.byteLength <= max) return text;
  const room = Math.max(0, max - encoder.encode(CUT).byteLength);
  // `fatal: false` drops a half character at the end as U+FFFD; trim it.
  return decoder.decode(bytes.subarray(0, room)).replace(/�+$/, "") + CUT;
};

/** At most `max` characters, with an ellipsis when cut. */
export const cutChars = (text: string, max: number): string => (text.length <= max ? text : `${text.slice(0, max - 1)}…`);

const itemBytes = (item: ContextItem): number => utf8Bytes(item.text) + utf8Bytes(item.label) + utf8Bytes(item.author ?? "");

/**
 * The context, at most `MAX_CONTEXT_BYTES` in all: each item's text cut to
 * `MAX_ITEM_BYTES` first, then the oldest items after the first (the issue
 * or pull request itself) dropped until it fits, then the first cut.
 */
export const capContext = (items: readonly ContextItem[], max = MAX_CONTEXT_BYTES): ContextItem[] => {
  const kept = items
    .filter((item) => item.text.trim() !== "" || item.label !== "")
    .map((item) => ({ ...item, label: cutChars(item.label, 200), ...(item.author ? { author: cutChars(item.author, 200) } : {}), text: cutBytes(item.text, MAX_ITEM_BYTES) }));
  let total = kept.reduce((n, item) => n + itemBytes(item), 0);
  while (total > max && kept.length > 1) {
    const [dropped] = kept.splice(1, 1);
    total -= itemBytes(dropped!);
  }
  if (total > max && kept[0]) {
    const first = kept[0];
    kept[0] = { ...first, text: cutBytes(first.text, Math.max(0, max - (itemBytes(first) - utf8Bytes(first.text)))) };
  }
  return kept;
};

/** The task a computer gets for `input`, with every cap applied. */
export const buildTask = (taskId: string, input: TaskInput, reply: { url: string; token: string }): BotTask => ({
  v: 1,
  taskId,
  conversation: input.conversation,
  source: input.source,
  kind: input.kind,
  sender: {
    name: cutChars(input.sender.name.trim() || "Someone", 200),
    ...(input.sender.handle ? { handle: cutChars(input.sender.handle, 200) } : {})
  },
  request: cutBytes(input.request, MAX_REQUEST_BYTES),
  context: capContext(input.context),
  repository: input.repository ?? null,
  hints: input.hints ?? { names: [], repositories: [] },
  links: input.links ?? {},
  reply
});

/** `https://<edge>/bot/tasks/<id>/events`. */
export const replyUrl = (edgeUrl: string, taskId: string): string => `${edgeUrl.replace(/\/+$/, "")}/bot/tasks/${taskId}/events`;

// ── hand-over to a Cloud computer (§11.3) ────────────────────────────────

/** The commands that hand one task to a Cloud computer: the task (JSON) is
 * written the way a webhook body is (hooks.ts `fileCommands`), then
 * `halterio bot deliver --task-file <file>`. */
export const taskCommands = (task: BotTask): string[] => {
  if (!TASK_ID_RE.test(task.taskId)) throw new Error("bad task id");
  return fileCommands(`halterio-task-${task.taskId}`, "task.json", encoder.encode(JSON.stringify(task)), `halterio bot deliver --task-file "$d/task.json"`);
};

/** What became of a hand-over. `final`: the computer decided. */
export type TaskVerdict =
  | { readonly final: true; readonly taken: boolean; readonly outcome: string }
  | { readonly final: false; readonly why: string };

export const OUTCOME_TASK_OUTDATED = "Halterio on the Cloud computer is too old for tasks; update it in Settings → Cloud";

const VERDICT_RE = /^(Accepted$|Already received$|Refused:)/;

/** A verdict line (`Accepted`, `Already received`, `Refused: <why>`), as the
 * CLI prints it or a home computer acks it. */
export const parseVerdict = (line: string): TaskVerdict | undefined => {
  const verdict = line.trim();
  if (!VERDICT_RE.test(verdict)) return undefined;
  const refused = verdict.startsWith("Refused:");
  return { final: true, taken: !refused, outcome: cutChars(refused ? verdict.slice("Refused:".length).trim() || "Refused" : verdict, 300) };
};

/** Read `halterio bot deliver`'s result. Nothing, or an error, is tried
 * again on the hooks' schedule. */
export const readTaskDelivery = (result: ExecResult): TaskVerdict => {
  const lines = result.stdout
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
  for (const line of [...lines].reverse()) {
    const verdict = parseVerdict(line);
    if (verdict) return verdict;
  }
  // clap, on an engine from before the bot.
  if (/unrecognized subcommand '?bot/.test(result.stderr)) return { final: true, taken: false, outcome: OUTCOME_TASK_OUTDATED };
  const why = result.timedOut ? "timed out" : `exit ${result.exitCode ?? "?"}: ${result.stderr.trim().slice(-200)}`;
  return { final: false, why };
};

// ── events (computer → edge, §11.4) ──────────────────────────────────────

export type BotEventType = "started" | "progress" | "question" | "finished" | "failed";
const EVENT_TYPES: ReadonlySet<string> = new Set(["started", "progress", "question", "finished", "failed"]);

export interface BotEvent {
  readonly seq: number;
  readonly type: BotEventType;
  readonly text?: string;
  readonly chatId?: string;
  readonly sessionUrl?: string;
  readonly pullRequestUrl?: string;
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** An https URL, or undefined. */
export const httpsUrl = (value: unknown): string | undefined => {
  if (typeof value !== "string" || value.length > 2048) return undefined;
  try {
    const url = new URL(value);
    return url.protocol === "https:" || (url.protocol === "halterio:" && url.host !== "") ? url.href : undefined;
  } catch {
    return undefined;
  }
};

/** A pull request link: GitHub's only, so a computer can't make the thread
 * point anywhere else. */
export const pullRequestUrl = (value: unknown): string | undefined => {
  const url = httpsUrl(value);
  return url && /^https:\/\/github\.com\/[^/]+\/[^/]+\/pull\/\d+/.test(url) ? url : undefined;
};

/** One event from a computer, or undefined when it isn't one. */
export const parseBotEvent = (body: unknown): BotEvent | undefined => {
  if (!isObject(body)) return undefined;
  const { seq, type } = body;
  if (typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0) return undefined;
  if (typeof type !== "string" || !EVENT_TYPES.has(type)) return undefined;
  const text = typeof body.text === "string" ? cutChars(body.text.trim(), MAX_EVENT_TEXT) : undefined;
  const chatId = typeof body.chatId === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(body.chatId) ? body.chatId : undefined;
  const sessionUrl = httpsUrl(body.sessionUrl);
  const pr = pullRequestUrl(body.pullRequestUrl);
  return {
    seq,
    type: type as BotEventType,
    ...(text ? { text } : {}),
    ...(chatId ? { chatId } : {}),
    ...(sessionUrl ? { sessionUrl } : {}),
    ...(pr ? { pullRequestUrl: pr } : {})
  };
};

// ── storage (CloudAccount's SQLite) ────────────────────────────────────────

/**
 * - `bot_settings`: one row, which computer takes tasks (`cloud`, or an
 *   account device id).
 * - `bot_tasks`: one row per task. `body` (the task, with its reply token) is
 *   kept only while it waits; `token_hash` is all that stays of the token.
 *   `target` is `cloud:<computer id>` or `device:<account device id>`.
 *   `state`: waiting · delivered · running · asking · finished · failed.
 * - `bot_conversations`: a conversation → the computer that took its first
 *   task, so follow-ups go there.
 */
export const ensureBotTables = (sql: SqlStorage): void => {
  sql.exec(`CREATE TABLE IF NOT EXISTS bot_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1), target TEXT NOT NULL, updated_at INTEGER NOT NULL)`);
  sql.exec(`CREATE TABLE IF NOT EXISTS bot_tasks (
    id TEXT PRIMARY KEY, source TEXT NOT NULL, conversation TEXT NOT NULL, kind TEXT NOT NULL,
    title TEXT NOT NULL, state TEXT NOT NULL, target TEXT NOT NULL,
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, delivered_at INTEGER, done_at INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0, next_at INTEGER, body TEXT,
    token_hash TEXT NOT NULL, token_expires_at INTEGER NOT NULL, last_seq INTEGER,
    chat_id TEXT, session_url TEXT, pull_request_url TEXT, outcome TEXT, reply TEXT NOT NULL,
    computer_name TEXT NOT NULL, thread_url TEXT)`);
  sql.exec("CREATE INDEX IF NOT EXISTS bot_tasks_state ON bot_tasks (state, next_at)");
  sql.exec("CREATE INDEX IF NOT EXISTS bot_tasks_conversation ON bot_tasks (conversation, created_at)");
  sql.exec(`CREATE TABLE IF NOT EXISTS bot_conversations (
    conversation TEXT PRIMARY KEY, target TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)`);
};

export type TaskState = "waiting" | "delivered" | "running" | "asking" | "finished" | "failed";

/** One task as the apps list it (§11.6): never its text or token. */
export interface BotTaskView {
  readonly id: string;
  readonly source: BotSource;
  readonly conversation: string;
  readonly kind: "new" | "followUp";
  readonly title: string;
  readonly state: TaskState;
  /** `cloud` or the account device id. */
  readonly computer: string;
  /** The Cloud computer's id, when it is one. */
  readonly computerId?: string;
  readonly createdAt: number;
  readonly updatedAt: number;
  readonly deliveredAt?: number;
  readonly doneAt?: number;
  readonly chatId?: string;
  readonly sessionUrl?: string;
  readonly pullRequestUrl?: string;
  readonly outcome?: string;
  readonly threadUrl?: string;
}
