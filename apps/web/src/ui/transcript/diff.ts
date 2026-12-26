// A line diff for edit tool calls: old text against new text, as rows with line numbers,
// folded to hunks with three lines of context.

import { pairLines, wordDiff, type Ranges } from "../../lib/word-diff";

export interface DiffLine {
  kind: "add" | "del" | "ctx" | "gap";
  text: string;
  oldNo?: number;
  newNo?: number;
}

export interface LineDiff {
  lines: DiffLine[];
  additions: number;
  deletions: number;
}

/** Above this many cell pairs the middle is shown as removed-then-added instead of aligned. */
const LCS_BUDGET = 400_000;
const CONTEXT = 3;

function splitLines(text: string): string[] {
  if (text === "") return [];
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

type Op = { kind: "add" | "del" | "ctx"; text: string };

function middle(a: string[], b: string[]): Op[] {
  const n = a.length;
  const m = b.length;
  if (n === 0) return b.map((text) => ({ kind: "add" as const, text }));
  if (m === 0) return a.map((text) => ({ kind: "del" as const, text }));
  if (n * m > LCS_BUDGET) {
    return [...a.map((text) => ({ kind: "del" as const, text })), ...b.map((text) => ({ kind: "add" as const, text }))];
  }
  // Longest common subsequence, table filled from the end so the walk reads forward.
  const width = m + 1;
  const table = new Uint32Array((n + 1) * width);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      table[i * width + j] = a[i] === b[j] ? (table[(i + 1) * width + j + 1] as number) + 1 : Math.max(table[(i + 1) * width + j] as number, table[i * width + j + 1] as number);
    }
  }
  const ops: Op[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      ops.push({ kind: "ctx", text: a[i] as string });
      i++;
      j++;
    } else if ((table[(i + 1) * width + j] as number) >= (table[i * width + j + 1] as number)) {
      ops.push({ kind: "del", text: a[i++] as string });
    } else {
      ops.push({ kind: "add", text: b[j++] as string });
    }
  }
  while (i < n) ops.push({ kind: "del", text: a[i++] as string });
  while (j < m) ops.push({ kind: "add", text: b[j++] as string });
  return ops;
}

/**
 * Diff two texts by line. `oldText` undefined means a new file: every line is added.
 * Unchanged stretches longer than the context fold into one `gap` row.
 */
export function lineDiff(oldText: string | undefined, newText: string): LineDiff {
  const a = splitLines(oldText ?? "");
  const b = splitLines(newText);
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const ops: Op[] = [
    ...a.slice(0, head).map((text) => ({ kind: "ctx" as const, text })),
    ...middle(a.slice(head, a.length - tail), b.slice(head, b.length - tail)),
    ...a.slice(a.length - tail).map((text) => ({ kind: "ctx" as const, text })),
  ];

  // Which context lines sit within reach of a change.
  const keep = new Uint8Array(ops.length);
  let any = false;
  ops.forEach((op, at) => {
    if (op.kind === "ctx") return;
    any = true;
    for (let k = Math.max(0, at - CONTEXT); k <= Math.min(ops.length - 1, at + CONTEXT); k++) keep[k] = 1;
  });

  const lines: DiffLine[] = [];
  let additions = 0;
  let deletions = 0;
  let oldNo = 0;
  let newNo = 0;
  let folded = 0;
  const flush = () => {
    if (folded > 0 && lines.length > 0) lines.push({ kind: "gap", text: `${folded} unchanged ${folded === 1 ? "line" : "lines"}` });
    folded = 0;
  };
  ops.forEach((op, at) => {
    if (op.kind === "ctx") {
      oldNo++;
      newNo++;
      if (!any || !keep[at]) {
        folded++;
        return;
      }
      flush();
      lines.push({ kind: "ctx", text: op.text, oldNo, newNo });
    } else if (op.kind === "del") {
      flush();
      oldNo++;
      deletions++;
      lines.push({ kind: "del", text: op.text, oldNo });
    } else {
      flush();
      newNo++;
      additions++;
      lines.push({ kind: "add", text: op.text, newNo });
    }
  });
  return { lines, additions, deletions };
}

/**
 * The changed words of each removed line and the added line that replaced it, for the first
 * `limit` rows. A row with nothing to mark has no entry.
 */
export function lineMarks(lines: readonly DiffLine[], limit = lines.length): Map<number, Ranges> {
  const marks = new Map<number, Ranges>();
  for (const [at, partner] of pairLines(lines)) {
    // Each pair once, from its removed side.
    if (at > partner || at >= limit) continue;
    const r = wordDiff((lines[at] as DiffLine).text, (lines[partner] as DiffLine).text);
    if (!r) continue;
    if (r.old.length > 0) marks.set(at, r.old);
    if (r.new.length > 0 && partner < limit) marks.set(partner, r.new);
  }
  return marks;
}

/** Cut `text` at `ranges` into pieces, marked or not, in order. */
export function markedPieces(text: string, ranges: Ranges | undefined): { text: string; mark: boolean }[] {
  if (!ranges || ranges.length === 0) return [{ text, mark: false }];
  const out: { text: string; mark: boolean }[] = [];
  let at = 0;
  for (const [from, to] of ranges) {
    if (from > at) out.push({ text: text.slice(at, from), mark: false });
    out.push({ text: text.slice(from, to), mark: true });
    at = to;
  }
  if (at < text.length) out.push({ text: text.slice(at), mark: false });
  return out;
}
