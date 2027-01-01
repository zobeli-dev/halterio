// The composer's pure rules: keys, completion tokens, references, drafts, the send button,
// the todo window, queue order, question answers. No React and no DOM here, so each rule
// has a test in logic.test.ts.

import type { SessionActivity } from "../../lib/backend/backend";
import type {
  ChatConfig,
  HarnessDescriptor,
  HarnessId,
  Model,
  ModelOption,
  ReasoningLevel,
  SandboxLevel,
  SessionMessageEntry,
  Skill,
  SlashCommand,
  TodoItem,
  TurnLimit,
  UserInputAnswer,
  UserInputQuestion,
} from "../../lib/model/types";
import { mentionLink } from "../../lib/model/hive-handoff";
import { REASONING_LABELS, agentName, attachmentFits, defaultReasoning, harnessEnabled, resolveModelOptions } from "../../lib/model/view";

// ───────────────────────────── placeholder ─────────────────────────────

/** The empty composer on the new-session canvas (docs/design/halterio-identity.md §8). */
export const NEW_SESSION_PLACEHOLDER = "Describe a task for your agent…";

/**
 * The empty composer in a session: "Reply to Claude Code…", or "Reply to your agent…" when the
 * agent isn't known. In a bug's session, and in its other conversations, you talk to the bug
 * (H19): "Message Checkout…".
 */
export function replyPlaceholder(harness: string | null | undefined, bug?: string): string {
  if (bug !== undefined && bug.trim() !== "") return `Message ${bug.trim()}…`;
  const name = harness ? agentName(harness) : undefined;
  // `agentName` echoes an id it doesn't know; that is no name to show.
  return name && name !== harness ? `Reply to ${name}…` : "Reply to your agent…";
}

// ───────────────────────────── keys ─────────────────────────────

export interface KeyLike {
  key: string;
  shiftKey?: boolean;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  /** `KeyboardEvent.isComposing`: an IME is composing; Enter belongs to it. */
  isComposing?: boolean;
  /** 229 is what browsers report for a key an IME consumed (Safari sends it after `compositionend`). */
  keyCode?: number;
}

export type EnterAction = "send" | "newline" | "none";

/** Enter sends, Shift+Enter and Alt+Enter make a line, and an IME's Enter is left alone. */
export function enterAction(e: KeyLike): EnterAction {
  if (e.key !== "Enter") return "none";
  if (e.isComposing || e.keyCode === 229) return "none";
  if (e.shiftKey || e.altKey) return "newline";
  return "send";
}

export type PopupKey = "next" | "previous" | "accept" | "dismiss" | undefined;

/** What a key does while a completion popup is open. Tab and Enter accept; an IME's keys pass. */
export function popupKey(e: KeyLike): PopupKey {
  if (e.isComposing || e.keyCode === 229) return undefined;
  if (e.key === "ArrowDown" || (e.ctrlKey && e.key === "n")) return "next";
  if (e.key === "ArrowUp" || (e.ctrlKey && e.key === "p")) return "previous";
  if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey && !e.altKey) return "accept";
  if (e.key === "Escape") return "dismiss";
  return undefined;
}

/** Step a cursor through `count` rows, wrapping. */
export function stepIndex(at: number, count: number, delta: number): number {
  if (count <= 0) return 0;
  return (((at + delta) % count) + count) % count;
}

// ───────────────────────────── completion tokens ─────────────────────────────

export interface CompletionToken {
  /** "@" a file, "/" a command, "$" a skill. */
  prefix: "@" | "/" | "$";
  /** UTF-16 offsets of the whole token in the text, prefix included. */
  start: number;
  end: number;
  /** What was typed after the prefix, up to the caret. */
  query: string;
}

const isSpace = (ch: string | undefined): boolean => ch !== undefined && /\s/.test(ch);
const OPENERS: Record<string, string> = { "(": ")", "[": "]", "{": "}" };

/** True when `at` sits inside a `code span` on its line or inside a ``` fence. */
export function inCode(text: string, at: number): boolean {
  const before = text.slice(0, at);
  const fences = before.match(/^```/gm)?.length ?? 0;
  if (fences % 2 === 1) return true;
  const line = before.slice(before.lastIndexOf("\n") + 1);
  let ticks = 0;
  for (const ch of line) if (ch === "`") ticks += 1;
  return ticks % 2 === 1;
}

/**
 * The `@query` under the caret (composer.rs `mention_token`). The `@` must begin a token:
 * `name@example.com` and `word@file` are not mentions, `(@src` is.
 */
export function mentionToken(text: string, cursor: number): CompletionToken | undefined {
  if (cursor < 0 || cursor > text.length) return undefined;
  let tokenStart = cursor;
  while (tokenStart > 0 && !isSpace(text[tokenStart - 1])) tokenStart -= 1;
  const relative = text.slice(tokenStart, cursor).lastIndexOf("@");
  if (relative < 0) return undefined;
  const at = tokenStart + relative;
  const prev = at > 0 ? text[at - 1] : undefined;
  const boundary = prev === undefined || isSpace(prev) || prev === "(" || prev === "[" || prev === "{" || prev === ">";
  if (!boundary) return undefined;
  const closing = prev !== undefined ? OPENERS[prev] : undefined;
  const query = text.slice(at + 1, cursor);
  if (closing !== undefined && query.includes(closing)) return undefined;
  let end = cursor;
  while (end < text.length && !isSpace(text[end]) && text[end] !== closing) end += 1;
  if (inCode(text, at)) return undefined;
  return { prefix: "@", start: at, end, query };
}

const NAME_CHAR = /[\p{L}\p{N}\-_:.]/u;

/**
 * The `/query` or `$query` under the caret (composer.rs `invocation_token`). Paths
 * (`/usr/bin`), amounts (`$5`) and code are never invocations.
 */
export function invocationToken(text: string, cursor: number, prefix: "/" | "$"): CompletionToken | undefined {
  if (cursor < 0 || cursor > text.length) return undefined;
  let start = cursor;
  while (start > 0) {
    const ch = text[start - 1];
    if (isSpace(ch) || ch === "(" || ch === "[" || ch === "{" || ch === ">") break;
    start -= 1;
  }
  if (text[start] !== prefix || start >= cursor) return undefined;
  const query = text.slice(start + 1, cursor);
  for (const ch of query) if (!NAME_CHAR.test(ch)) return undefined;
  if (prefix === "$" && /^\p{N}/u.test(query)) return undefined;
  let end = start + 1;
  while (end < text.length && NAME_CHAR.test(text[end] ?? "")) end += 1;
  if (text[end] === "/") return undefined;
  if (inCode(text, start)) return undefined;
  return { prefix, start, end, query };
}

/** The completion the caret is in, if any: a file mention first, then a command, then a skill. */
export function completionToken(text: string, cursor: number): CompletionToken | undefined {
  return mentionToken(text, cursor) ?? invocationToken(text, cursor, "/") ?? invocationToken(text, cursor, "$");
}

/**
 * Replace a token with its completion (composer.rs `reference_suffix`): a space follows
 * unless whitespace or closing punctuation is already there; the caret lands after it.
 */
export function applyCompletion(text: string, token: Pick<CompletionToken, "start" | "end">, insertion: string): { text: string; cursor: number } {
  const next = text[token.end];
  let trailing = " ";
  let advance = 0;
  if (next === "\n" || next === "\r") trailing = "";
  else if (isSpace(next)) {
    trailing = "";
    advance = 1;
  } else if (next !== undefined && ")]}*_~,.;:!?".includes(next)) trailing = "";
  const inserted = insertion + trailing;
  return { text: text.slice(0, token.start) + inserted + text.slice(token.end), cursor: token.start + inserted.length + advance };
}

/** file_mentions.rs `local_path_is_safe`: workspace-relative, no dot segments. */
export function mentionPathIsSafe(path: string): boolean {
  if (path === "" || path.startsWith("/") || path.includes("\\")) return false;
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(path)) return false;
  return !path.split("/").some((part) => part === "" || part === "." || part === "..");
}

/** What the text area shows for an accepted file: `@src/lib.rs`, a folder as `@src/`. */
export function mentionText(path: string, isDir: boolean): string {
  const clean = path.replace(/\/+$/, "");
  return `@${clean}${isDir ? "/" : ""}`;
}

/** Rank names for a query: prefix matches, then word starts, then anywhere, then in-order letters. */
export function filterRank<T>(query: string, items: readonly T[], name: (item: T) => string): T[] {
  const q = query.trim().toLowerCase();
  if (q === "") return [...items];
  const scored: { item: T; score: number; at: number }[] = [];
  items.forEach((item, at) => {
    const n = name(item).toLowerCase();
    const index = n.indexOf(q);
    let score: number;
    if (index === 0) score = 0;
    else if (index > 0) score = /[\s\-_:./]/.test(n[index - 1] ?? "") ? 1 : 2;
    else {
      let i = 0;
      for (const ch of n) if (ch === q[i]) i += 1;
      if (i < q.length) return;
      score = 3;
    }
    scored.push({ item, score, at });
  });
  return scored.sort((a, b) => a.score - b.score || a.at - b.at).map((s) => s.item);
}

// ───────────────────────────── commands and skills ─────────────────────────────

/** One row of the "/" popup. */
export interface InvocationRow {
  kind: "command" | "skill";
  name: string;
  /** `/review`, or `$deploy` for a skill. */
  label: string;
  description: string;
  skill?: Skill;
}

/** Commands, then enabled skills, each name once (the desktop's merged "/" list). */
export function invocationRows(commands: readonly SlashCommand[], skills: readonly Skill[]): InvocationRow[] {
  const rows: InvocationRow[] = [];
  const seen = new Set<string>();
  for (const c of commands) {
    if (seen.has(`/${c.name}`)) continue;
    seen.add(`/${c.name}`);
    const hint = c.inputHint ? `<${c.inputHint}>` : "";
    rows.push({ kind: "command", name: c.name, label: `/${c.name}`, description: [c.description ?? "", hint].filter(Boolean).join(" · ") });
  }
  for (const s of skills) {
    if (!s.enabled || /\s/.test(s.name) || seen.has(`$${s.name}`)) continue;
    seen.add(`$${s.name}`);
    rows.push({ kind: "skill", name: s.name, label: `$${s.name}`, description: s.description ?? "", skill: s });
  }
  return rows;
}

// ───────────────────────────── references ─────────────────────────────

/**
 * A completion the person accepted. The text area holds its plain form (`token`); on
 * send it becomes the desktop's canonical link, which the host decodes
 * (`composer-references-v1`).
 */
export type DraftReference =
  | { kind: "file"; token: string; path: string; isDir: boolean }
  | { kind: "command"; token: string; name: string }
  /** H16: `@Scout`, a bug the message is handed to. */
  | { kind: "bug"; token: string; chatId: string; name: string }
  | { kind: "skill"; token: string; name: string; path: string; command?: { name: string; harness: HarnessId } };

const escapeLabel = (label: string): string => label.replace(/\\/g, "\\\\").replace(/\[/g, "\\[").replace(/\]/g, "\\]").replace(/`/g, "\\`");

function percentEncode(text: string, keep: string): string {
  let out = "";
  for (const byte of new TextEncoder().encode(text)) {
    const ch = String.fromCharCode(byte);
    out += /[A-Za-z0-9]/.test(ch) || keep.includes(ch) ? ch : `%${byte.toString(16).toUpperCase().padStart(2, "0")}`;
  }
  return out;
}

/** file_mentions.rs `local_file_link`: `[lib.rs](halterio-file:src/lib.rs)`. */
export function fileLink(path: string, isDir: boolean): string {
  const clean = path.replace(/\/+$/, "");
  const base = clean.split("/").filter(Boolean).pop() ?? clean;
  return `[${escapeLabel(base)}](halterio-file:${percentEncode(`${clean}${isDir ? "/" : ""}`, "-._~/")})`;
}

/** invocation.rs `Invocation::link`: the JSON of the invocation, hex-encoded. */
export function invocationLink(ref: Extract<DraftReference, { kind: "command" | "skill" }>): string {
  const value = ref.kind === "command" ? { kind: "command", name: ref.name } : { kind: "skill", name: ref.name, path: ref.path, ...(ref.command ? { command: ref.command } : {}) };
  let hex = "";
  for (const byte of new TextEncoder().encode(JSON.stringify(value))) hex += byte.toString(16).padStart(2, "0");
  return `[${ref.kind === "command" ? "/" : "$"}${escapeLabel(ref.name)}](halterio-invoke:${hex})`;
}

const nativeSkill = (path: string): boolean => path.startsWith("opencode-skill:") || path.startsWith("harness-skill:");

/** What a host that cannot decode references gets instead (invocation.rs `prompt_text`). */
function plainReference(ref: DraftReference): string {
  // A bug chip never reaches a host as it is: the send hands the message to the bug (src/ui/hive/handoff.ts).
  if (ref.kind === "bug") return mentionLink(ref.name, ref.chatId) ?? ref.token;
  if (ref.kind === "skill") return nativeSkill(ref.path) ? ref.name : `[$${escapeLabel(ref.name)}](${percentEncode(ref.path, "/-._~:")})`;
  return ref.token;
}

/** Keep only the references whose token is still in the text. */
export function liveReferences(text: string, refs: readonly DraftReference[]): DraftReference[] {
  return refs.filter((r) => text.includes(r.token));
}

/**
 * The prompt to send: each accepted completion still standing as its own token becomes
 * its canonical link when the host decodes them (`supported`), else its plain form.
 * Text the person typed by hand is never rewritten.
 */
export function encodeReferences(text: string, refs: readonly DraftReference[], supported: boolean): string {
  if (refs.length === 0) return text;
  // Longest token first, so `@src/a.rs` is not consumed as `@src/a`.
  const byToken = new Map<string, DraftReference>();
  for (const r of refs) byToken.set(r.token, r);
  const tokens = [...byToken.keys()].sort((a, b) => b.length - a.length);
  let out = "";
  let i = 0;
  outer: while (i < text.length) {
    const ch = text[i];
    if (ch === "@" || ch === "/" || ch === "$") {
      const prev = i > 0 ? text[i - 1] : undefined;
      const boundary = prev === undefined || isSpace(prev) || "([{>".includes(prev);
      if (boundary && !inCode(text, i)) {
        for (const token of tokens) {
          if (!text.startsWith(token, i)) continue;
          const next = text[i + token.length];
          const closes = next === undefined || isSpace(next) || ")]}*_~,.;:!?".includes(next);
          if (!closes) continue;
          const ref = byToken.get(token);
          if (!ref) continue;
          out += ref.kind === "bug" ? plainReference(ref) : supported ? (ref.kind === "file" ? fileLink(ref.path, ref.isDir) : invocationLink(ref)) : plainReference(ref);
          i += token.length;
          continue outer;
        }
      }
    }
    out += ch;
    i += 1;
  }
  return out;
}

// ───────────────────────────── drafts ─────────────────────────────

export interface Draft {
  text: string;
  refs: DraftReference[];
}

export const EMPTY_DRAFT: Draft = { text: "", refs: [] };
export const NEW_SESSION_DRAFT_KEY = "new";
const DRAFT_PREFIX = "halterio.draft.";

/** The part of `Storage` the drafts use; `undefined` when the browser gives none. */
export type DraftStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/** `sessionStorage`, or undefined where reading it throws (blocked cookies, sandboxed frames). */
export function sessionDraftStorage(): DraftStorage | undefined {
  try {
    return typeof window !== "undefined" ? window.sessionStorage : undefined;
  } catch {
    return undefined;
  }
}

const isReference = (v: unknown): v is DraftReference => {
  if (typeof v !== "object" || v === null) return false;
  const r = v as Record<string, unknown>;
  if (typeof r.token !== "string") return false;
  if (r.kind === "file") return typeof r.path === "string" && typeof r.isDir === "boolean";
  if (r.kind === "command") return typeof r.name === "string";
  if (r.kind === "bug") return typeof r.chatId === "string" && typeof r.name === "string";
  return r.kind === "skill" && typeof r.name === "string" && typeof r.path === "string";
};

/** A session's draft, or an empty one. Never throws. */
export function loadDraft(storage: DraftStorage | undefined, key: string): Draft {
  try {
    const raw = storage?.getItem(DRAFT_PREFIX + key);
    if (!raw) return EMPTY_DRAFT;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return EMPTY_DRAFT;
    const { text, refs } = parsed as { text?: unknown; refs?: unknown };
    if (typeof text !== "string") return EMPTY_DRAFT;
    return { text, refs: Array.isArray(refs) ? refs.filter(isReference) : [] };
  } catch {
    return EMPTY_DRAFT;
  }
}

/** Keep a draft for the visit; an empty one is removed. Never throws (a full or blocked store loses only the draft). */
export function saveDraft(storage: DraftStorage | undefined, key: string, draft: Draft): void {
  try {
    if (draft.text === "") storage?.removeItem(DRAFT_PREFIX + key);
    else storage?.setItem(DRAFT_PREFIX + key, JSON.stringify({ text: draft.text, refs: liveReferences(draft.text, draft.refs) }));
  } catch {
    // Not kept; the text area still has it.
  }
}

// ───────────────────────────── attachments ─────────────────────────────

/** The most files one message carries. */
export const MAX_ATTACHMENTS = 12;
const IMAGE_NAME = /\.(png|jpe?g|gif|webp|bmp|heic|tiff?)$/i;

export const isImageFile = (file: { type: string; name?: string }): boolean => file.type.startsWith("image/") || IMAGE_NAME.test(file.name ?? "");

/** Why a file cannot be attached, as a sentence; undefined when it can. Any type of file goes. */
export function attachmentProblem(file: { size: number; name?: string }): string | undefined {
  const name = file.name && file.name !== "" ? file.name : "that file";
  if (!attachmentFits(file.size)) return `Couldn’t attach ${name} because it’s larger than 32 MB.`;
  if (file.size === 0) return `Couldn’t attach ${name} because it’s empty.`;
  return undefined;
}

/** Extensions for pasted files that come without a name. */
const PASTED_EXT: Record<string, string> = {
  "text/plain": "txt",
  "text/markdown": "md",
  "text/csv": "csv",
  "text/html": "html",
  "application/json": "json",
  "application/pdf": "pdf",
  "application/zip": "zip",
};

/**
 * The name a file is uploaded under. A pasted image with no extension gets one
 * (`pasted-image.png`); any other file keeps its own name, and a nameless one becomes
 * `pasted-file` (with an extension when its type says one).
 */
export function attachmentName(file: { type: string; name?: string }, index: number): string {
  const suffix = index > 0 ? `-${index + 1}` : "";
  if (isImageFile(file)) {
    if (file.name && IMAGE_NAME.test(file.name)) return file.name;
    const ext = file.type.startsWith("image/") ? (file.type.slice(6).split(/[+;]/)[0] ?? "png").replace("jpeg", "jpg") : "png";
    const stem = file.name && file.name !== "" ? file.name.replace(/\.[^.]*$/, "") : `pasted-image${suffix}`;
    return `${stem}.${ext}`;
  }
  if (file.name && file.name !== "") return file.name;
  const ext = PASTED_EXT[file.type.split(";")[0]?.trim().toLowerCase() ?? ""];
  return `pasted-file${suffix}${ext ? `.${ext}` : ""}`;
}

// ───────────────────────────── the action button ─────────────────────────────

export type ActionMode = "send" | "queue" | "stop";

export interface ActionButton {
  mode: ActionMode;
  disabled: boolean;
  /** Stop was pressed and the run is still live. */
  busy: boolean;
  /** Accessible name. */
  label: string;
  /** Tooltip: the label, or why the button is off. */
  tooltip: string;
  /** Shown under the pill when sending is off for a reason the person should read. */
  reason?: string;
}

/**
 * The one button (composer.rs `send_button_mode`): Stop while the agent works and the
 * draft is empty, Queue while it works and there is a draft, Send otherwise.
 */
export function actionButton(
  activity: Pick<SessionActivity, "busy" | "stopping" | "sendBlocked" | "canQueue" | "queueBlocked">,
  opts: { hasContent: boolean; submitting: boolean; blocked?: string },
): ActionButton {
  const blocked = opts.blocked ?? activity.sendBlocked;
  if (activity.busy && !opts.hasContent) {
    return activity.stopping
      ? { mode: "stop", disabled: true, busy: true, label: "Stopping", tooltip: "Stopping…" }
      : { mode: "stop", disabled: false, busy: false, label: "Stop", tooltip: "Stop" };
  }
  if (activity.busy) {
    const why = blocked ?? (activity.canQueue ? undefined : (activity.queueBlocked ?? "Wait for the agent to finish, then send."));
    return { mode: "queue", disabled: why !== undefined || opts.submitting, busy: false, label: "Queue message", tooltip: why ?? "Queue message", reason: why };
  }
  return {
    mode: "send",
    disabled: blocked !== undefined || !opts.hasContent || opts.submitting,
    busy: false,
    label: "Send message",
    tooltip: blocked ?? "Send message",
    reason: blocked,
  };
}

// ───────────────────────────── agent, model, effort, access ─────────────────────────────

export interface AccessMode {
  id: "read-only" | "accept-edits" | "full";
  sandbox: SandboxLevel;
  /** `RunRequest.autoApprove`: the agent does not ask before it acts. */
  autoApprove: boolean;
  label: string;
  description: string;
}

/**
 * The access row of the picker: the modes the phone apps offer too (LiveMapping, `sandbox` and
 * `autoApprove`). The desktop has no such row.
 *
 * "Ask before edits" is gone: no agent asks over Halterio's connection, so it ran exactly like
 * "Accept edits". Its wire value (`workspace-write` without `autoApprove`) still arrives from
 * older apps and reads as "Accept edits".
 */
export const ACCESS_MODES: readonly AccessMode[] = [
  { id: "read-only", sandbox: "read-only", autoApprove: false, label: "Read only", description: "The agent can read files but not change them." },
  { id: "accept-edits", sandbox: "workspace-write", autoApprove: true, label: "Accept edits", description: "The agent edits files and runs commands without asking." },
  { id: "full", sandbox: "danger-full-access", autoApprove: true, label: "Full access", description: "The agent can change anything on the computer without asking." },
];

const READ_ONLY = ACCESS_MODES[0] as AccessMode;
const ACCEPT = ACCESS_MODES[1] as AccessMode;
const FULL = ACCESS_MODES[2] as AccessMode;

/** The mode a config means; the sandbox decides. */
export function accessMode(config: Pick<ChatConfig, "sandbox" | "autoApprove">): AccessMode {
  if (config.sandbox === "read-only") return READ_ONLY;
  if (config.sandbox === "danger-full-access") return FULL;
  return ACCEPT;
}

/**
 * The modes to offer for an agent. "Read only" only where the agent holds it (`enforcesSandbox`):
 * the engine refuses it anywhere else. A config already on it keeps it listed, so the picker
 * never widens access on its own.
 */
export function accessModes(agent: Pick<HarnessDescriptor, "enforcesSandbox"> | undefined, current?: AccessMode): readonly AccessMode[] {
  if (agent?.enforcesSandbox === true || current?.id === "read-only") return ACCESS_MODES;
  return ACCESS_MODES.filter((m) => m.id !== "read-only");
}

export const withAccess = (config: ChatConfig, mode: AccessMode): ChatConfig => ({ ...config, sandbox: mode.sandbox, autoApprove: mode.autoApprove });

/** The config with the `autoApprove` its sandbox implies when `accept` is not set: full access approves, read only never does. */
export function withAutoApprove(config: ChatConfig, accept: boolean | undefined): ChatConfig {
  const autoApprove = config.sandbox === "danger-full-access" ? true : config.sandbox === "read-only" ? false : accept === true;
  return { ...config, autoApprove };
}

// "Accept edits" is not on the chat row, so the browser remembers which sessions run with it.
const ACCEPT_KEY = "halterio.access.accept";
const ACCEPT_MAX = 400;

function acceptList(storage: Pick<Storage, "getItem"> | undefined): string[] {
  try {
    const parsed: unknown = JSON.parse(storage?.getItem(ACCEPT_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string") : [];
  } catch {
    return [];
  }
}

/** Whether this browser last ran the session with "Accept edits". */
export function acceptsEdits(storage: Pick<Storage, "getItem"> | undefined, chatId: string): boolean {
  return acceptList(storage).includes(chatId);
}

export function rememberAcceptEdits(storage: Pick<Storage, "getItem" | "setItem"> | undefined, chatId: string, accept: boolean): void {
  try {
    const rest = acceptList(storage).filter((id) => id !== chatId);
    storage?.setItem(ACCEPT_KEY, JSON.stringify(accept ? [...rest, chatId].slice(-ACCEPT_MAX) : rest));
  } catch {
    // Not kept; the choice still applies until the page reloads.
  }
}

/** The model the config means: its own, else the catalog's first. */
export function selectedModel(models: readonly Model[] | undefined, config: Pick<ChatConfig, "model">): Model | undefined {
  if (!models || models.length === 0) return undefined;
  return models.find((m) => m.id === config.model) ?? (config.model === null ? models[0] : undefined);
}

/** Pick a model (and its agent): keep the effort when the new ladder has it, drop options it lacks. */
export function withModel(config: ChatConfig, harness: HarnessId, model: Model): ChatConfig {
  const sameAgent = harness === config.harness;
  return {
    ...config,
    harness,
    model: model.id,
    reasoning: defaultReasoning(model.reasoningLevels, config.reasoning),
    modelOptions: resolveModelOptions(model, sameAgent ? config.modelOptions : {}),
  };
}

export const withReasoning = (config: ChatConfig, model: Model | undefined, level: ReasoningLevel): ChatConfig => ({ ...config, model: model?.id ?? config.model, reasoning: level });

export function withOption(config: ChatConfig, model: Model | undefined, optionId: string, choiceId: string): ChatConfig {
  return { ...config, model: model?.id ?? config.model, modelOptions: { ...resolveModelOptions(model, config.modelOptions), [optionId]: choiceId } };
}

/** The choice an option row shows: the selection when the model offers it, else the default. */
export function optionChoice(option: Model["options"][number], selected: Record<string, unknown>): string {
  const chosen = selected[option.id];
  return typeof chosen === "string" && option.choices.some((c) => c.id === chosen) ? chosen : option.defaultChoice;
}

/**
 * Switch agents from the picker's rail (pickers.rs `pick_harness`): the model, effort and
 * options go back to the agent's defaults, so nothing from the other agent lingers.
 */
export function withHarness(config: ChatConfig, harness: HarnessId): ChatConfig {
  if (harness === config.harness) return config;
  return { ...config, harness, model: null, reasoning: null, modelOptions: {} };
}

/** The agents the picker's rail offers (pickers.rs `rail_descriptors`): enabled and installed, plus the config's own. */
export function railAgents(agents: readonly HarnessDescriptor[], current: HarnessId): HarnessDescriptor[] {
  return agents.filter((a) => (harnessEnabled(a) && a.installed !== false) || a.id === current);
}

// ── favorites: starred models, kept by this browser ──

export interface FavoriteModel {
  harness: HarnessId;
  model: string;
}

const FAVORITES_KEY = "halterio.model.favorites";

export function loadFavorites(storage: Pick<Storage, "getItem"> | undefined): FavoriteModel[] {
  try {
    const parsed: unknown = JSON.parse(storage?.getItem(FAVORITES_KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((f): f is FavoriteModel => typeof f === "object" && f !== null && typeof f.harness === "string" && typeof f.model === "string");
  } catch {
    return [];
  }
}

export function saveFavorites(storage: Pick<Storage, "setItem"> | undefined, favorites: readonly FavoriteModel[]): void {
  try {
    storage?.setItem(FAVORITES_KEY, JSON.stringify(favorites));
  } catch {
    // Not kept; the stars still hold until the page reloads.
  }
}

export const isFavorite = (favorites: readonly FavoriteModel[], harness: HarnessId, model: string): boolean =>
  favorites.some((f) => f.harness === harness && f.model === model);

export function toggleFavorite(favorites: readonly FavoriteModel[], harness: HarnessId, model: string): FavoriteModel[] {
  return isFavorite(favorites, harness, model) ? favorites.filter((f) => f.harness !== harness || f.model !== model) : [...favorites, { harness, model }];
}

// ── the model list ──

export interface ModelRow {
  harness: HarnessId;
  model: Model;
}

/**
 * The rows the picker lists (pickers.rs `scoped_model_rows`). The query never leaves the
 * viewed tab: on an agent's tab it ranks that agent's models, on the favorites tab the
 * starred set. Without a query an agent's tab lists its stars first.
 */
export function modelRows(
  query: string,
  view: "favorites" | HarnessId,
  agents: readonly HarnessDescriptor[],
  modelsFor: (harness: HarnessId) => readonly Model[] | undefined,
  favorites: readonly FavoriteModel[],
): ModelRow[] {
  const rows: ModelRow[] = [];
  for (const agent of agents) {
    if (view !== "favorites" && agent.id !== view) continue;
    for (const model of modelsFor(agent.id) ?? []) {
      if (view === "favorites" && !isFavorite(favorites, agent.id, model.id)) continue;
      rows.push({ harness: agent.id, model });
    }
  }
  if (query.trim() !== "") return filterRank(query, rows, (r) => `${r.model.label} ${r.model.description ?? ""} ${r.model.id}`);
  if (view === "favorites") return rows;
  const starred = rows.filter((r) => isFavorite(favorites, r.harness, r.model.id));
  return [...starred, ...rows.filter((r) => !starred.includes(r))];
}

/** Models whose labels repeat in a list show their description to tell them apart (opencode's providers). */
export function ambiguousLabels(rows: readonly ModelRow[]): Set<string> {
  const seen = new Set<string>();
  const twice = new Set<string>();
  for (const r of rows) {
    if (seen.has(r.model.label)) twice.add(r.model.label);
    seen.add(r.model.label);
  }
  return twice;
}

/** ⌘1…⌘9 (Ctrl elsewhere) picks the Nth visible row: its index, else undefined. */
export function jumpIndex(e: KeyLike, mac: boolean): number | undefined {
  if (e.altKey || e.shiftKey || !(mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey)) return undefined;
  return /^[1-9]$/.test(e.key) ? Number(e.key) - 1 : undefined;
}

// ── the right column: effort and fast mode ──

/** Model options that are really the effort ladder (compact.rs `EFFORT_OPTION_IDS`). */
const EFFORT_OPTION_IDS = ["effort", "reasoning", "reasoning_effort"];

/** A fast-mode option's on and off choices (pickers.rs `fast_mode_values`). */
export function fastModeValues(option: ModelOption): { on: string; off: string } | undefined {
  const has = (id: string) => option.choices.some((c) => c.id === id);
  let on: string;
  if ((option.id === "fastMode" || option.id === "fast_mode") && has("on")) on = "on";
  else if (option.id === "fast" && has("true")) on = "true";
  else if (has("fast")) on = "fast";
  else return undefined;
  const off = option.defaultChoice !== on && has(option.defaultChoice) ? option.defaultChoice : option.choices.find((c) => c.id !== on)?.id;
  return off === undefined ? undefined : { on, off };
}

export interface FastMode {
  optionId: string;
  on: string;
  off: string;
  fast: boolean;
}

/** The model's Standard/Fast switch, when it has one. */
export function fastMode(model: Model | undefined, selected: Record<string, unknown>): FastMode | undefined {
  for (const option of model?.options ?? []) {
    const values = fastModeValues(option);
    if (values) return { optionId: option.id, ...values, fast: optionChoice(option, selected) === values.on };
  }
  return undefined;
}

export interface EffortLevel {
  label: string;
  selected: boolean;
  isDefault: boolean;
  /** The config with this level chosen. */
  pick: (config: ChatConfig) => ChatConfig;
}

/**
 * Codex's `persistent` effort. It travels as an on/off option, because apps up to 0.13.0 can't
 * read a level they don't know, but it takes the level's place: the reasoning column lists it last.
 */
export const PERSISTENT_OPTION = "persistent";

const offersPersistent = (model: Model | undefined): boolean => model?.options.some((o) => o.id === PERSISTENT_OPTION && o.choices.some((c) => c.id === "on")) ?? false;

const persistentPicked = (model: Model | undefined, selected: Record<string, unknown>): boolean => offersPersistent(model) && selected[PERSISTENT_OPTION] === "on";

/**
 * The reasoning column (compact.rs `compact_effort`): the model's ladder, else its agent's,
 * else a model option that is an effort ladder. Empty when the model has none.
 */
export function effortLevels(model: Model | undefined, agentLadder: readonly ReasoningLevel[], config: ChatConfig): EffortLevel[] {
  const ladder = model && model.reasoningLevels.length > 0 ? model.reasoningLevels : model ? agentLadder : [];
  if (ladder.length > 0) {
    const persistent = persistentPicked(model, config.modelOptions);
    const current = persistent ? undefined : defaultReasoning(ladder, config.reasoning);
    const fallback = defaultReasoning(ladder);
    const levels: EffortLevel[] = ladder.map((level) => ({
      label: REASONING_LABELS[level],
      selected: level === current,
      isDefault: level === fallback,
      pick: (c) => withReasoning(persistentPicked(model, c.modelOptions) ? withOption(c, model, PERSISTENT_OPTION, "off") : c, model, level),
    }));
    if (offersPersistent(model)) levels.push({ label: "Persistent", selected: persistent, isDefault: false, pick: (c) => withOption(c, model, PERSISTENT_OPTION, "on") });
    return levels;
  }
  const option = model?.options.find((o) => EFFORT_OPTION_IDS.includes(o.id) && o.choices.length > 1);
  if (!option) return [];
  const current = optionChoice(option, config.modelOptions);
  return option.choices.map((choice) => ({
    label: choice.label,
    selected: choice.id === current,
    isDefault: choice.id === option.defaultChoice,
    pick: (c) => withOption(c, model, option.id, choice.id),
  }));
}

/** An on/off option's two choices (Ultracode, Thinking): the right column draws it as a switch (pickers.rs `switch_state`). */
export function switchValues(option: ModelOption): { on: string; off: string } | undefined {
  if (option.choices.length !== 2) return undefined;
  const ids = option.choices.map((c) => c.id);
  for (const [on, off] of [["on", "off"], ["true", "false"]] as const) {
    if (ids.includes(on) && ids.includes(off)) return { on, off };
  }
  return undefined;
}

/** Claude's ultracode switch. It was an effort level until Claude Code 2.1.322 made it a toggle beside the effort. */
export const ULTRACODE_OPTION = "ultracode";

/**
 * A config saved at the old `ultracode` level, as the picker shows and edits it: X-High (what it
 * ran as) with the model's ultracode switch on. Other configs pass through unchanged.
 */
export function upgradeUltracode(config: ChatConfig, model: Model | undefined): ChatConfig {
  if (config.reasoning !== "ultracode") return config;
  const switchable = model?.options.some((o) => o.id === ULTRACODE_OPTION) ?? false;
  return {
    ...config,
    reasoning: "xhigh",
    modelOptions: switchable && config.modelOptions[ULTRACODE_OPTION] === undefined ? { ...config.modelOptions, [ULTRACODE_OPTION]: "on" } : config.modelOptions,
  };
}

/** The model's options the right column lists as rows: all but the effort ladder, fast mode and the switches, which have their own controls. */
export function settingOptions(model: Model | undefined, effortFromOption: boolean): ModelOption[] {
  return (model?.options ?? []).filter((o) => !fastModeValues(o) && !switchValues(o) && !(effortFromOption && EFFORT_OPTION_IDS.includes(o.id) && o.choices.length > 1));
}

/** The model's on/off options (Ultracode, Thinking): switches at the footer's right end, always in view. */
export function switchOptions(model: Model | undefined): ModelOption[] {
  return (model?.options ?? []).filter((o) => o.id !== PERSISTENT_OPTION && !fastModeValues(o) && switchValues(o) !== undefined);
}

export const isChatConfig = (v: unknown): v is ChatConfig => {
  if (typeof v !== "object" || v === null) return false;
  const c = v as Record<string, unknown>;
  return (
    typeof c.harness === "string" &&
    (c.model === null || typeof c.model === "string") &&
    (c.reasoning === null || typeof c.reasoning === "string") &&
    typeof c.modelOptions === "object" &&
    c.modelOptions !== null &&
    typeof c.sandbox === "string"
  );
};

// ───────────────────────────── context ring ─────────────────────────────

export type ContextTone = "normal" | "warning" | "danger";

/** Amber from 75% of the context window, red from 90%. */
export function contextRing(tokens: number | null | undefined, window: number | null | undefined): { fraction: number; percent: number; tone: ContextTone } | undefined {
  if (tokens === null || tokens === undefined || !window || window <= 0) return undefined;
  const fraction = Math.min(1, Math.max(0, tokens / window));
  return { fraction, percent: Math.round(fraction * 100), tone: fraction >= 0.9 ? "danger" : fraction >= 0.75 ? "warning" : "normal" };
}

/** "184k", "1.2M": token counts in the ring's tooltip. */
export function compactCount(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${n < 10_000 ? (n / 1000).toFixed(1).replace(/\.0$/, "") : Math.round(n / 1000)}k`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
}

// ───────────────────────────── todo tray ─────────────────────────────

export type TodoStatus = "pending" | "inProgress" | "completed";

/** `done` is authoritative for completion; `status` only adds in-progress. */
export const todoStatus = (item: TodoItem): TodoStatus => (item.done || item.status === "completed" ? "completed" : item.status === "inProgress" ? "inProgress" : "pending");

/** The newest todo list of a transcript: walk back from the end and stop at the first one. */
export function latestTodo(entries: readonly SessionMessageEntry[]): TodoItem[] | undefined {
  for (let i = entries.length - 1; i >= 0; i -= 1) {
    const parts = entries[i]?.parts ?? [];
    for (let j = parts.length - 1; j >= 0; j -= 1) {
      const part = parts[j];
      if (part?.kind === "tool" && part.call.kind === "todo") return part.call.items.length > 0 ? part.call.items : undefined;
    }
  }
  return undefined;
}

export interface TodoSummary {
  done: number;
  total: number;
  allDone: boolean;
  /** Index of the item being worked on, else the first unfinished one. */
  current: number | undefined;
  /** "Todo · 2/5". */
  label: string;
}

export function todoSummary(items: readonly TodoItem[]): TodoSummary {
  const statuses = items.map(todoStatus);
  const done = statuses.filter((s) => s === "completed").length;
  const inProgress = statuses.indexOf("inProgress");
  const firstOpen = statuses.findIndex((s) => s !== "completed");
  const current = inProgress >= 0 ? inProgress : firstOpen >= 0 ? firstOpen : undefined;
  return { done, total: items.length, allDone: items.length > 0 && done === items.length, current, label: `Todo · ${done}/${items.length}` };
}

export const TODO_FOLD_ABOVE = 6;
export const TODO_WINDOW = 3;

export type TodoRow = { kind: "item"; index: number } | { kind: "earlier"; count: number; open: boolean } | { kind: "later"; count: number; open: boolean };

/**
 * The expanded tray's rows (todo_panel.rs `rows`). More than six items fold to a window of
 * three around the current one (clamped at the ends; a finished list shows its last
 * three); "N earlier" and "N later" reveal the rest in place. Items are never reordered.
 */
export function todoRows(items: readonly TodoItem[], open: { earlier: boolean; later: boolean } = { earlier: false, later: false }): TodoRow[] {
  const n = items.length;
  const all = (from: number, to: number): TodoRow[] => Array.from({ length: Math.max(0, to - from) }, (_, i) => ({ kind: "item" as const, index: from + i }));
  if (n <= TODO_FOLD_ABOVE) return all(0, n);
  const current = todoSummary(items).current ?? n - 1;
  const start = Math.min(Math.max(0, current - 1), n - TODO_WINDOW);
  const end = start + TODO_WINDOW;
  const rows: TodoRow[] = [];
  if (start > 0) {
    rows.push({ kind: "earlier", count: start, open: open.earlier });
    if (open.earlier) rows.push(...all(0, start));
  }
  rows.push(...all(start, end));
  if (end < n) {
    if (open.later) rows.push(...all(end, n));
    rows.push({ kind: "later", count: n - end, open: open.later });
  }
  return rows;
}

/** Identity of a list, so a dismissal holds until the agent writes a different one. */
export const todoSignature = (items: readonly TodoItem[]): string => items.map((i) => `${todoStatus(i)[0]}:${i.text}`).join("\n");

// ───────────────────────────── queue ─────────────────────────────

/** Move one element; out-of-range targets clamp. Returns the same array when nothing moves. */
export function moveItem<T>(items: readonly T[], from: number, to: number): readonly T[] {
  const target = Math.min(Math.max(0, to), items.length - 1);
  if (from < 0 || from >= items.length || from === target) return items;
  const next = [...items];
  const [item] = next.splice(from, 1);
  next.splice(target, 0, item as T);
  return next;
}

/** Where a dragged row lands: the slot whose middle the pointer has passed. */
export function dropIndex(pointerY: number, rowTops: readonly number[], rowHeight: number): number {
  let index = 0;
  for (let i = 0; i < rowTops.length; i += 1) if (pointerY > (rowTops[i] ?? 0) + rowHeight / 2) index = i + 1;
  return Math.min(index, Math.max(0, rowTops.length - 1));
}

export type QueuePrimary = { kind: "steer" | "sendNext" | "sendNow"; label: string; tooltip: string };

/**
 * The one trailing action a queued row offers (queue.rs `available_queue_primary_action`):
 * a row with attachments needs a new request, so it interrupts; an agent that steers
 * mid-turn takes the text now; the rest get it at the next turn.
 */
export function queuePrimary(opts: { hasAttachments: boolean; canSteer: boolean; gated: boolean }): QueuePrimary | undefined {
  if (opts.gated) return undefined;
  if (opts.hasAttachments) return { kind: "sendNow", label: "Send now", tooltip: "Send now (interrupt)" };
  if (opts.canSteer) return { kind: "steer", label: "Steer", tooltip: "Steer (keep current work running)" };
  return { kind: "sendNext", label: "Send next", tooltip: "Send at the next turn (this agent cannot steer mid-turn)" };
}

// ───────────────────────────── limit strip ─────────────────────────────

const MAX_RESUMES = 3;

function moment(at: number, now: number): string {
  const date = new Date(at);
  const time = date.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  const hours = (at - now) / 3_600_000;
  if (hours < 22) return `at ${time}`;
  if (hours < 24 * 7) return `${date.toLocaleDateString("en-US", { weekday: "short" })} at ${time}`;
  return `${date.toLocaleDateString("en-US", { month: "short", day: "numeric" })} at ${time}`;
}

/** What the strip above the composer says for a turn a plan limit stopped (limit_resume.rs `strip_copy`). */
export function limitCopy(limit: TurnLimit, now: number): { headline: string; detail: string; dismiss: "Cancel" | "Dismiss" } {
  const at = limit.resetsAt !== undefined && limit.resetsAt - now < 8 * 24 * 3_600_000 ? limit.resetsAt : undefined;
  switch (limit.state) {
    case "waiting":
      if (at !== undefined) return { headline: "Usage limit reached", detail: at <= now ? "Resuming…" : `Resumes ${moment(at, now)}`, dismiss: "Cancel" };
      return { headline: "Usage limit reached", detail: "This provider gave no reset time", dismiss: "Dismiss" };
    case "noResetTime":
      return { headline: "Usage limit reached", detail: "This provider gave no reset time", dismiss: "Dismiss" };
    case "gaveUp":
      return {
        headline: "Still limited",
        detail: at !== undefined && at > now ? `Stopped after ${MAX_RESUMES} automatic resumes. Resets ${moment(at, now)}` : `Stopped after ${MAX_RESUMES} automatic resumes`,
        dismiss: "Dismiss",
      };
    case "overdue":
      return { headline: "The usage limit has reset", detail: "Not resumed: its host was off when it did", dismiss: "Dismiss" };
    case "failed":
      return { headline: "Couldn’t resume", detail: "The turn could not start again", dismiss: "Dismiss" };
    default:
      return { headline: "Usage limit reached", detail: "", dismiss: "Dismiss" };
  }
}

// ───────────────────────────── questions ─────────────────────────────

export interface WizardState {
  page: number;
  /** Picked option indexes, per question, in pick order. */
  picked: number[][];
  typed: string[];
}

export function newWizard(questions: readonly UserInputQuestion[]): WizardState {
  return { page: 0, picked: questions.map(() => []), typed: questions.map((q) => q.prefill ?? "") };
}

export const hasPreviews = (q: UserInputQuestion): boolean => q.optionDetails?.some((d) => d.preview !== undefined && d.preview !== "") ?? false;

/** Only a standalone editor can submit an empty document. Clearing text beside choices restores the picks. */
export function writtenAnswer(q: UserInputQuestion, raw = ""): string | undefined {
  const text = q.multiline ? raw : raw.trim();
  return text !== "" || (q.multiline && q.options.length === 0) ? text : undefined;
}

/** Leave time to review previews and choices overridden by text, even on a single-select page. */
export function wizardSelect(state: WizardState, questions: readonly UserInputQuestion[], option: number): { state: WizardState; advance: boolean } {
  const q = questions[state.page];
  if (!q || option < 0 || option >= q.options.length) return { state, advance: false };
  const current = state.picked[state.page] ?? [];
  const next = q.multiSelect ? (current.includes(option) ? current.filter((p) => p !== option) : [...current, option]) : [option];
  const picked = state.picked.map((p, i) => (i === state.page ? next : p));
  const advance = !q.multiSelect && !hasPreviews(q) && state.page < questions.length - 1 && writtenAnswer(q, state.typed[state.page]) === undefined;
  return { state: { ...state, picked }, advance };
}

/** The option whose preview shows: the latest pick that has one, else the first option that has one. */
export function previewOption(state: WizardState, q: UserInputQuestion): number | undefined {
  const has = (i: number) => (q.optionDetails?.[i]?.preview ?? "") !== "";
  const picks = state.picked[state.page] ?? [];
  for (let i = picks.length - 1; i >= 0; i -= 1) if (has(picks[i] as number)) return picks[i];
  const first = q.options.findIndex((_, i) => has(i));
  return first >= 0 ? first : undefined;
}

export function pageAnswered(state: WizardState, questions: readonly UserInputQuestion[], page = state.page): boolean {
  const q = questions[page];
  if (!q) return false;
  return (state.picked[page]?.length ?? 0) > 0 || writtenAnswer(q, state.typed[page]) !== undefined;
}

/** composer.rs `Wizard::answers`: a typed answer wins over picks; a multiline answer is kept as typed. */
export function wizardAnswers(state: WizardState, questions: readonly UserInputQuestion[]): UserInputAnswer[] {
  return questions.map((q, i) => {
    const typed = writtenAnswer(q, state.typed[i]);
    const labels = typed !== undefined ? [typed] : (state.picked[i] ?? []).map((p) => q.options[p]).filter((l): l is string => l !== undefined);
    return { questionId: q.id, labels };
  });
}

/** "1"–"9" pick that option; anything else is undefined. */
export function optionForKey(e: KeyLike, optionCount: number): number | undefined {
  if (e.altKey || e.ctrlKey || e.metaKey || e.isComposing) return undefined;
  if (!/^[1-9]$/.test(e.key)) return undefined;
  const index = Number(e.key) - 1;
  return index < optionCount ? index : undefined;
}
