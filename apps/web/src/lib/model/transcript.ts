// The transcript reducer: applies `WatchDocMessages` frames (reset and delta) to an
// immutable transcript, and groups a message's parts for display.
//
// Order of a delta (crates/doc/src/transcript_delta.rs:267-336):
//   1. remove every id in `remove`;
//   2. each `upsert` in order: drop any entry with the same id, insert at index 0 when
//      `after` is null, else right after the entry `after` (missing anchor = desync);
//   3. each `append`: the entry's `text` or `reasoning` part grows by `text`, and must
//      then be `len` UTF-8 BYTES long (else desync);
//   4. the list must be `count` entries long (else desync).
// On a desync the caller cancels the stream and resubscribes at once; the new stream's
// reset heals. Entries a frame does not touch keep their identity, so React can skip them.
//
// `len` and the replay baseline count UTF-8 BYTES, and a JavaScript string counts UTF-16
// units. The reducer never compares the two: it keeps each grown part's byte length beside
// it (a WeakMap keyed by the part object), so an append costs the size of its chunk, not
// of the whole reply.

import type {
  ContextUsage,
  MessagePart,
  ReplayBaseline,
  SessionMessageEntry,
  ToolPart,
  TranscriptAppend,
  TranscriptUpdate,
} from "./types";
import { isSubagentCall, toolGroupSummary } from "./view";

export interface Transcript {
  readonly entries: readonly SessionMessageEntry[];
  readonly contextUsage: ContextUsage | null;
  /** True between the opening tail (last 128 entries) and the full reset. */
  readonly historyPending: boolean;
  /** Content that is history: do not animate it as newly streamed. Byte lengths. */
  readonly replayBaseline: ReplayBaseline | null;
}

export const EMPTY_TRANSCRIPT: Transcript = {
  entries: [],
  contextUsage: null,
  historyPending: false,
  replayBaseline: null,
};

export type DesyncReason =
  | { kind: "missingAnchor"; after: string }
  | { kind: "missingEntry"; entry: string }
  | { kind: "missingPart"; entry: string; part: string }
  | { kind: "length"; entry: string; part: string; expected: number; actual: number }
  | { kind: "count"; expected: number; actual: number };

export type ApplyResult =
  | { ok: true; transcript: Transcript }
  | { ok: false; desync: DesyncReason; transcript: Transcript };

const encoder = new TextEncoder();

/** UTF-8 byte length. `len` on the wire is bytes, not UTF-16 units. */
export function utf8Length(text: string): number {
  // Fast path: ASCII only.
  let ascii = true;
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) > 0x7f) {
      ascii = false;
      break;
    }
  }
  return ascii ? text.length : encoder.encode(text).length;
}

/** Byte lengths of text parts this reducer has grown, so the next append does not rescan them. */
const byteLengths = new WeakMap<object, number>();

function partByteLength(part: { text: string }): number {
  let len = byteLengths.get(part);
  if (len === undefined) {
    len = utf8Length(part.text);
    byteLengths.set(part, len);
  }
  return len;
}

/**
 * How much of a part's text is history (already there when the stream opened), as a
 * count of UTF-16 units to slice with, from the baseline's UTF-8 byte length. Returns 0
 * for a part the baseline does not list and the whole length when the baseline covers it.
 * A cutoff inside a character rounds down to the character's start.
 */
export function baselineLength(baseline: ReplayBaseline | null, entryId: string, part: { id: string; text: string }): number {
  const bytes = baseline?.entries[entryId]?.[part.id];
  if (bytes === undefined || bytes <= 0) return 0;
  const text = part.text;
  let seen = 0;
  for (let i = 0; i < text.length; ) {
    const code = text.codePointAt(i) as number;
    const size = code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (seen + size > bytes) return i;
    seen += size;
    i += code > 0xffff ? 2 : 1;
  }
  return text.length;
}

export const isReset = (u: TranscriptUpdate): u is Extract<TranscriptUpdate, { reset: unknown }> =>
  Array.isArray((u as { reset?: unknown }).reset);

/**
 * Apply one frame. On a tripwire the result is `ok: false` with the transcript
 * unchanged (the caller resubscribes).
 */
export function applyTranscriptUpdate(prev: Transcript, update: TranscriptUpdate): ApplyResult {
  const contextUsage = update.contextUsage ?? null;
  if (isReset(update)) {
    return {
      ok: true,
      transcript: {
        entries: reuseEntries(prev.entries, update.reset),
        contextUsage,
        historyPending: update.historyPending === true,
        replayBaseline: update.replayBaseline ?? null,
      },
    };
  }

  const fail = (desync: DesyncReason): ApplyResult => ({ ok: false, desync, transcript: prev });
  let entries = prev.entries as SessionMessageEntry[];
  let copied = false;
  const own = () => {
    if (!copied) {
      entries = [...entries];
      copied = true;
    }
    return entries;
  };

  // serde defaults the three lists when a key is absent; an older host may omit them.
  const removes = update.remove ?? [];
  const upserts = update.upsert ?? [];
  const appends = update.append ?? [];

  if (removes.length > 0) {
    const gone = new Set(removes);
    const kept = entries.filter((e) => !gone.has(e.id));
    if (kept.length !== entries.length) {
      entries = kept;
      copied = true;
    }
  }

  for (const { after, entry } of upserts) {
    const list = own();
    const existing = list.findIndex((e) => e.id === entry.id);
    if (existing >= 0) list.splice(existing, 1);
    if (after === null) {
      list.unshift(entry);
    } else {
      const anchor = list.findIndex((e) => e.id === after);
      if (anchor < 0) return fail({ kind: "missingAnchor", after });
      list.splice(anchor + 1, 0, entry);
    }
  }

  for (const append of appends) {
    const index = entries.findIndex((e) => e.id === append.entry);
    const entry = entries[index];
    if (!entry) return fail({ kind: "missingEntry", entry: append.entry });
    const partIndex = entry.parts.findIndex(
      (p) => p.id === append.part && (p.kind === "text" || p.kind === "reasoning"),
    );
    const part = entry.parts[partIndex];
    if (!part || (part.kind !== "text" && part.kind !== "reasoning")) {
      return fail({ kind: "missingPart", entry: append.entry, part: append.part });
    }
    const actual = partByteLength(part) + utf8Length(append.text);
    if (actual !== append.len) {
      return fail({ kind: "length", entry: append.entry, part: append.part, expected: append.len, actual });
    }
    const grown = { ...part, text: part.text + append.text };
    byteLengths.set(grown, actual);
    const parts = [...entry.parts];
    parts[partIndex] = grown;
    own()[index] = { ...entry, parts };
  }

  if (entries.length !== update.count) {
    return fail({ kind: "count", expected: update.count, actual: entries.length });
  }

  return {
    ok: true,
    transcript: {
      entries,
      contextUsage,
      // Only a reset ends the pending history (the full reset after the opening tail).
      historyPending: update.historyPending === true || prev.historyPending,
      replayBaseline: update.replayBaseline ?? prev.replayBaseline,
    },
  };
}

/** Keep the identity of entries a reset did not change, so a tail → full reset is cheap to render. */
function reuseEntries(prev: readonly SessionMessageEntry[], next: SessionMessageEntry[]): SessionMessageEntry[] {
  if (prev.length === 0) return next;
  const byId = new Map(prev.map((e) => [e.id, e]));
  return next.map((entry) => {
    const old = byId.get(entry.id);
    return old && sameEntry(old, entry) ? old : entry;
  });
}

function sameEntry(a: SessionMessageEntry, b: SessionMessageEntry): boolean {
  if (a === b) return true;
  if (a.status !== b.status || a.parts.length !== b.parts.length || a.durationMs !== b.durationMs) return false;
  // Parts are small JSON; a structural compare is cheaper than re-rendering markdown.
  return JSON.stringify(a.parts) === JSON.stringify(b.parts);
}

/** Add or replace an optimistic entry (a user message sent but not yet echoed by the host). */
export function withOptimisticEntries(
  entries: readonly SessionMessageEntry[],
  optimistic: readonly SessionMessageEntry[],
): readonly SessionMessageEntry[] {
  if (optimistic.length === 0) return entries;
  const have = new Set(entries.map((e) => e.id));
  const extra = optimistic.filter((e) => !have.has(e.id));
  return extra.length === 0 ? entries : [...entries, ...extra];
}

// ───────────────────────────── grouping for display ─────────────────────────────

export interface ToolGroupBlock {
  kind: "toolGroup";
  /** The first tool's part id: stable while the group grows. */
  id: string;
  tools: ToolPart[];
  /** Any call still unresolved. */
  running: boolean;
  failed: number;
  /** `toolGroupSummary`: "Ran 3 commands · edited 2 files · 1 failed". */
  summary: string;
}

export interface SubagentBlock {
  kind: "subagent";
  id: string;
  tool: ToolPart;
}

export interface PartBlock {
  kind: "part";
  id: string;
  part: Exclude<MessagePart, ToolPart>;
}

export type TranscriptBlock = PartBlock | ToolGroupBlock | SubagentBlock;

/**
 * Group a message's parts: consecutive tool parts fold into one tool group; a subagent
 * spawn stands alone (it keeps its card and never folds); everything else passes through.
 * Empty text and reasoning parts are dropped.
 */
export function groupParts(parts: readonly MessagePart[]): TranscriptBlock[] {
  const blocks: TranscriptBlock[] = [];
  let run: ToolPart[] = [];
  const flush = () => {
    const first = run[0];
    if (!first) return;
    blocks.push({
      kind: "toolGroup",
      id: first.id,
      tools: run,
      running: run.some((t) => !t.resolved),
      failed: run.filter((t) => t.isError).length,
      summary: toolGroupSummary(run.map((t) => [t.call, t.isError] as const)),
    });
    run = [];
  };
  for (const part of parts) {
    if (part.kind === "tool") {
      if (isSubagentCall(part.call) || part.subagentRef !== undefined) {
        flush();
        blocks.push({ kind: "subagent", id: part.id, tool: part });
      } else {
        run.push(part);
      }
      continue;
    }
    if ((part.kind === "text" || part.kind === "reasoning") && part.text === "") continue;
    flush();
    blocks.push({ kind: "part", id: part.id, part });
  }
  flush();
  return blocks;
}

/** The unresolved question of a transcript, newest first: what replaces the composer. */
export function pendingInput(
  entries: readonly SessionMessageEntry[],
): { entryId: string; part: Extract<MessagePart, { kind: "input" }> } | null {
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i] as SessionMessageEntry;
    for (let j = entry.parts.length - 1; j >= 0; j--) {
      const part = entry.parts[j] as MessagePart;
      if (part.kind === "input" && !part.resolved) return { entryId: entry.id, part };
    }
  }
  return null;
}

/** The latest todo list of a transcript (the live plan chip wins), for the todo tray. */
export function latestTodos(entries: readonly SessionMessageEntry[]): ToolPart | null {
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i] as SessionMessageEntry;
    for (let j = entry.parts.length - 1; j >= 0; j--) {
      const part = entry.parts[j] as MessagePart;
      if (part.kind === "tool" && part.call.kind === "todo") return part;
    }
  }
  return null;
}

/** Part kinds a watcher must name in `WatchDocMessages {knownParts}` to be sent them (halterio_doc `KNOWN_PARTS_PARAM`). */
export const KNOWN_DOC_PARTS: readonly string[] = ["hiveProposal"];

const KNOWN_PARTS = new Set(["text", "reasoning", "image", "visual", "htmlPage", "tool", "input", "error", "fork", "switch", "result", "handoff", "hiveProposal"]);
const KNOWN_TOOLS = new Set(["exec", "readFile", "writeFile", "editFile", "applyPatch", "search", "glob", "webFetch", "webSearch", "todo", "mcp", "unknown"]);

/**
 * Normalise a wire part, so no renderer meets a shape it cannot switch on: an unknown
 * `kind` becomes an `unknownPart`, a tool call of an unknown kind becomes an `unknown`
 * call named after it, and the flags serde may omit get their defaults.
 */
export function normalizePart(raw: unknown): MessagePart {
  const part = (typeof raw === "object" && raw !== null ? raw : {}) as { kind?: unknown; id?: unknown } & Record<string, unknown>;
  const id = typeof part.id === "string" ? part.id : "";
  if (typeof part.kind !== "string" || !KNOWN_PARTS.has(part.kind)) {
    return { kind: "unknownPart", id, wireKind: String(part.kind) };
  }
  if (part.kind === "text" || part.kind === "reasoning") {
    return typeof part.text === "string" ? (raw as MessagePart) : ({ ...part, text: "" } as MessagePart);
  }
  if (part.kind === "tool") {
    const call = part.call as { kind?: unknown } | undefined;
    const known = typeof call === "object" && call !== null && typeof call.kind === "string" && KNOWN_TOOLS.has(call.kind);
    if (known && typeof part.isError === "boolean" && typeof part.resolved === "boolean") return raw as MessagePart;
    return {
      ...(part as unknown as ToolPart),
      call: known ? (call as ToolPart["call"]) : { kind: "unknown", name: String(call?.kind ?? "tool"), input: call },
      isError: part.isError === true,
      resolved: part.resolved === true,
    };
  }
  if (part.kind === "hiveProposal") {
    // Agent text, clipped by the host: only strings, nothing else carried along.
    const strs = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
    if (typeof part.name !== "string" || part.name.trim() === "") return { kind: "unknownPart", id, wireKind: "hiveProposal" };
    return {
      kind: "hiveProposal",
      id,
      name: part.name,
      ...(typeof part.purpose === "string" && part.purpose.trim() !== "" ? { purpose: part.purpose } : {}),
      ...(typeof part.species === "string" ? { species: part.species } : {}),
      spaceIds: strs(part.spaceIds),
      githubRepos: strs(part.githubRepos),
    };
  }
  if (part.kind === "input") {
    if (Array.isArray(part.questions) && typeof part.resolved === "boolean") return raw as MessagePart;
    return { ...(part as unknown as Extract<MessagePart, { kind: "input" }>), questions: Array.isArray(part.questions) ? part.questions : [], resolved: part.resolved === true };
  }
  return raw as MessagePart;
}

/** Normalise a wire entry (its parts through `normalizePart`). Returns the same object when nothing changed. */
export function normalizeEntry(raw: SessionMessageEntry): SessionMessageEntry {
  const source = Array.isArray(raw.parts) ? raw.parts : [];
  let changed = source !== raw.parts;
  const parts = source.map((p) => {
    const next = normalizePart(p);
    if (next !== p) changed = true;
    return next;
  });
  return changed ? { ...raw, parts } : raw;
}

/**
 * Normalise one `WatchDocMessages` item before `applyTranscriptUpdate`. The live backend
 * passes every frame through this; nothing else in the app sees a raw frame.
 */
export function normalizeTranscriptUpdate(raw: unknown): TranscriptUpdate {
  const frame = (typeof raw === "object" && raw !== null ? raw : {}) as Record<string, unknown>;
  const common = {
    contextUsage: (frame.contextUsage ?? null) as ContextUsage | null,
    ...(frame.replayBaseline ? { replayBaseline: frame.replayBaseline as ReplayBaseline } : {}),
    ...(frame.historyPending === true ? { historyPending: true as const } : {}),
  };
  if (Array.isArray(frame.reset)) {
    return { ...common, reset: (frame.reset as SessionMessageEntry[]).map(normalizeEntry) };
  }
  const upsert = Array.isArray(frame.upsert) ? (frame.upsert as { after: string | null; entry: SessionMessageEntry }[]) : [];
  return {
    ...common,
    upsert: upsert.map((u) => ({ after: u.after ?? null, entry: normalizeEntry(u.entry) })),
    append: Array.isArray(frame.append) ? (frame.append as TranscriptAppend[]) : [],
    remove: Array.isArray(frame.remove) ? (frame.remove as string[]) : [],
    count: typeof frame.count === "number" ? frame.count : -1,
  };
}
