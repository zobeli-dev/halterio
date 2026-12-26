// The transcript's row model: pure functions from the session's entries to what is drawn.
// One row per entry; rows keep their identity while their entry does, so a streaming
// delta re-renders one row.

import { display as handoffDisplay } from "../../lib/model/hive-handoff";
import type { PendingSend } from "../../lib/backend/backend";
import { groupParts, type TranscriptBlock } from "../../lib/model/transcript";
import type { ImagePart, MessagePart, SessionMessageEntry, ToolPart } from "../../lib/model/types";
import { isImagePath, splitAttachmentTrailer } from "../../lib/model/view";
import { isKickoff } from "../../lib/model/hive";

export interface UserContent {
  text: string;
  /**
   * Host paths from the attachment trailer and image parts, in order. `image` is false for
   * any other file (by its extension): it shows as a chip and its bytes are never fetched.
   */
  attachments: { path: string; name: string; image: boolean }[];
}

export interface Row {
  id: string;
  entry: SessionMessageEntry;
  kind: "user" | "assistant";
  /** Space above: 0 for the first row, 16 at a turn start, 12 inside a turn. */
  gap: 0 | 12 | 16;
  /** Assistant and system rows. */
  blocks: readonly TranscriptBlock[];
  /** User rows. */
  user?: UserContent;
  streaming: boolean;
  /** The last row while it streams: its running tool group opens by itself. */
  tail: boolean;
  pending?: PendingSend;
}

interface Parsed {
  blocks: readonly TranscriptBlock[];
  user?: UserContent;
}

const parsed = new WeakMap<SessionMessageEntry, Parsed>();
const built = new WeakMap<SessionMessageEntry, Row>();

const baseName = (path: string): string => path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);

/**
 * The name a person attached: the engine stores an upload as `{uploads}/{id8}-{name}`
 * (uploads.rs `commit`), so the eight-character prefix is dropped there.
 */
export function attachmentLabel(path: string): string {
  const base = baseName(path);
  return /[\\/]uploads[\\/][^\\/]+$/.test(path) ? base.replace(/^[0-9A-Za-z]{8}-(?=.)/, "") : base;
}

function parseEntry(entry: SessionMessageEntry): Parsed {
  let hit = parsed.get(entry);
  if (hit) return hit;
  if (entry.role === "user") {
    const body = entry.parts
      .filter((p): p is Extract<MessagePart, { kind: "text" }> => p.kind === "text")
      .map((p) => p.text)
      .join("\n");
    const { text, paths } = splitAttachmentTrailer(body);
    const images = entry.parts.filter((p): p is ImagePart => p.kind === "image");
    const attachments = paths.map((path) => ({ path, name: attachmentLabel(path), image: isImagePath(path) }));
    for (const image of images) {
      if (!attachments.some((a) => a.path === image.path)) attachments.push({ path: image.path, name: image.name || baseName(image.path), image: true });
    }
    // H16: a hand-off shows where it came from ("From <title>" over the body), not its header.
    hit = { blocks: [], user: { text: handoffDisplay(text) ?? text, attachments } };
  } else {
    hit = { blocks: groupParts(entry.parts).filter((b) => !(b.kind === "part" && b.part.kind === "unknownPart")) };
  }
  parsed.set(entry, hit);
  return hit;
}

/**
 * Entries to rows. Assistant entries with nothing to draw are left out. A row object is
 * reused when nothing about it changed.
 */
export function buildRows(entries: readonly SessionMessageEntry[], pendingSends: readonly PendingSend[] = []): Row[] {
  const pending = pendingSends.length > 0 ? new Map(pendingSends.map((p) => [p.messageId, p])) : undefined;
  const rows: Row[] = [];
  let previous: Row | undefined;
  const lastEntry = entries[entries.length - 1];
  for (const entry of entries) {
    const content = parseEntry(entry);
    const kind = entry.role === "user" ? "user" : "assistant";
    if (kind === "assistant" && content.blocks.length === 0) continue;
    // A new bug's kickoff: Halterio sent it, nobody typed it (docs/design/hive.md §5).
    if (kind === "user" && isKickoff(content.user?.text)) continue;
    const gap = previous === undefined ? 0 : kind === "user" || previous.kind === "user" ? 16 : 12;
    const streaming = entry.status === "streaming";
    const tail = streaming && entry === lastEntry;
    const send = pending?.get(entry.id);
    const old = built.get(entry);
    const row: Row =
      old && old.gap === gap && old.tail === tail && old.pending === send
        ? old
        : { id: entry.id, entry, kind, gap, blocks: content.blocks, user: content.user, streaming, tail, pending: send };
    built.set(entry, row);
    rows.push(row);
    previous = row;
  }
  return rows;
}

/** Space above each block of a message: 12 beside markdown or a tool group, 8 otherwise. */
export function blockGap(before: TranscriptBlock | undefined, block: TranscriptBlock): 0 | 8 | 12 {
  if (!before) return 0;
  const roomy = (b: TranscriptBlock) => b.kind === "toolGroup" || (b.kind === "part" && b.part.kind === "text");
  return roomy(before) || roomy(block) ? 12 : 8;
}

/** The running tool group that opens by itself: the last block of the streaming tail. */
export function autoOpenGroupId(row: Row): string | undefined {
  if (!row.tail) return undefined;
  const last = row.blocks[row.blocks.length - 1];
  return last?.kind === "toolGroup" && last.running ? last.id : undefined;
}

/** What "Copy message" puts on the clipboard: the message's own markdown. */
export function rowMarkdown(row: Row): string {
  if (row.user) return row.user.text;
  const out: string[] = [];
  for (const block of row.blocks) {
    if (block.kind !== "part") continue;
    const part = block.part;
    if (part.kind === "text") out.push(part.text.trim());
    else if (part.kind === "result") out.push(part.summary.trim());
    else if (part.kind === "error") out.push(part.message.trim());
  }
  return out.filter(Boolean).join("\n\n");
}

/** Whether a row has anything to copy (a row of tool calls only does not). */
export const rowHasText = (row: Row): boolean => rowMarkdown(row) !== "";

// ───────────────────────────── the window ─────────────────────────────

/** Rows mounted when a session opens, and added each time the reader nears the top. */
export const WINDOW_INITIAL = 40;
export const WINDOW_STEP = 24;

/**
 * The first mounted row. The window is anchored on a row id, not a count from the end,
 * so new rows at the bottom and history arriving above never unmount what is on screen.
 */
export function windowStart(rows: readonly Row[], anchorId: string | null, initial = WINDOW_INITIAL): number {
  if (anchorId !== null) {
    const at = rows.findIndex((r) => r.id === anchorId);
    if (at >= 0) return at;
  }
  return Math.max(0, rows.length - initial);
}

/** The anchor after mounting `step` more rows above `start`. */
export function growWindow(rows: readonly Row[], start: number, step = WINDOW_STEP): string | null {
  return rows[Math.max(0, start - step)]?.id ?? null;
}

/** Mounted rows beyond which a reader who is back at the end gets the opening window again. */
export const WINDOW_TRIM_ABOVE = 120;

/**
 * The anchor that drops the rows far above a reader who is following the end, or undefined
 * when the window is small enough. Keeps a long session cheap to stream into.
 */
export function trimWindow(rows: readonly Row[], start: number, above = WINDOW_TRIM_ABOVE, keep = WINDOW_INITIAL): string | undefined {
  if (rows.length - start <= above) return undefined;
  return rows[rows.length - keep]?.id;
}

// ───────────────────────────── find ─────────────────────────────

export interface FindHit {
  rowId: string;
  /** Index into `rows`. */
  index: number;
  /** Matches in this row's text. */
  count: number;
}

function rowSearchText(row: Row): string {
  if (row.user) return row.user.text;
  const out: string[] = [];
  for (const block of row.blocks) {
    if (block.kind === "part") {
      const part = block.part;
      if (part.kind === "text") out.push(part.text);
      else if (part.kind === "result") out.push(part.summary);
      else if (part.kind === "error") out.push(part.message);
    }
  }
  return out.join("\n");
}

export function countOccurrences(haystack: string, needle: string): number {
  if (needle === "") return 0;
  let count = 0;
  for (let at = haystack.indexOf(needle); at >= 0; at = haystack.indexOf(needle, at + needle.length)) count++;
  return count;
}

/** Rows whose text contains `query`, ignoring case, oldest first. */
export function findInRows(rows: readonly Row[], query: string): FindHit[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [];
  const hits: FindHit[] = [];
  rows.forEach((row, index) => {
    const count = countOccurrences(rowSearchText(row).toLowerCase(), needle);
    if (count > 0) hits.push({ rowId: row.id, index, count });
  });
  return hits;
}

/** Position `n` (0-based, over all matches) → the row it is in and which of that row's matches. */
export function locateMatch(hits: readonly FindHit[], n: number): { hit: FindHit; within: number } | undefined {
  let left = n;
  for (const hit of hits) {
    if (left < hit.count) return { hit, within: left };
    left -= hit.count;
  }
  return undefined;
}

export const totalMatches = (hits: readonly FindHit[]): number => hits.reduce((sum, h) => sum + h.count, 0);

// ───────────────────────────── chips and cards ─────────────────────────────

const SIGNED_OUT = ["isn't signed in", "isn’t signed in", "is not signed in", "not signed in", "not logged in", "please run /login", "run `claude login`", "run codex login", "authentication failed", "authentication_error", "sign in to claude again", "sign in again", "log in again", "invalid api key", "invalid x-api-key", "oauth token has expired", "token has expired", "token expired", "refresh token", "unauthorized", "http 401", "status 401", "(401)", "401 ", "logged out"];
const LIMIT_REACHED = ["usage limit", "limit reached", "rate limit", "rate-limit", "you've hit your", "you’ve hit your", "you have hit your", "hit your limit", "quota", "http 429", "status 429", "(429)", "too many requests"];

/** The error chip's label (crates/proto/src/run_errors.rs): what signing in on the computer would fix. */
export function errorLabel(message: string): "Error" | "Signed out" | "Limit reached" {
  const text = message.toLowerCase();
  // About Cloud, not the agent's account: signing in on the computer wouldn't help.
  if (["cloud provider", "out of credits", "cloud credits"].some((needle) => text.includes(needle))) return "Error";
  if (SIGNED_OUT.some((needle) => text.includes(needle))) return "Signed out";
  if (LIMIT_REACHED.some((needle) => text.includes(needle))) return "Limit reached";
  return "Error";
}

// A subagent chip's name and state: shared with the right pane's subagent tabs.
export { subagentName, subagentStatus } from "../../lib/model/subagents";

/** Lines of `text` beyond `max` are held back behind "Show full output". */
export function capLines(text: string, max: number): { shown: string; hidden: number } {
  let at = -1;
  for (let line = 0; line < max; line++) {
    at = text.indexOf("\n", at + 1);
    if (at < 0) return { shown: text, hidden: 0 };
  }
  const rest = text.slice(at + 1);
  if (rest === "") return { shown: text, hidden: 0 };
  let hidden = 1;
  for (let i = rest.indexOf("\n"); i >= 0 && i < rest.length - 1; i = rest.indexOf("\n", i + 1)) hidden++;
  return { shown: text.slice(0, at), hidden };
}

/** "12 KB", "1.4 MB": for "Show full output (12 KB)". */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** The strip under a message: "14:32" today, "Nov 10, 14:32" before. */
export function formatTimestamp(atMs: number, nowMs: number, locale?: string): string {
  const at = new Date(atMs);
  const now = new Date(nowMs);
  const time = at.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  const sameDay = at.getFullYear() === now.getFullYear() && at.getMonth() === now.getMonth() && at.getDate() === now.getDate();
  if (sameDay) return time;
  const day = at.toLocaleDateString(locale, at.getFullYear() === now.getFullYear() ? { month: "short", day: "numeric" } : { month: "short", day: "numeric", year: "numeric" });
  return `${day}, ${time}`;
}
