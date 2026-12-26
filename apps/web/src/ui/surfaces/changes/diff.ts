// The diff model for the Changes tab: a unified-diff parser, a line diff for
// "Load full file diff", word-level ranges for changed line pairs, and the row layout the
// windowed renderer uses. Pure: no DOM, no React.

import type { DiffFileSummary } from "../../../lib/model/types";
import { diffSequences } from "../../../lib/word-diff";

export { diffSequences, pairLines, wordDiff, type Ranges } from "../../../lib/word-diff";

export type DiffLineKind = "ctx" | "add" | "del";

export interface DiffLine {
  kind: DiffLineKind;
  /** 1-based line number on the old side; absent on an added line. */
  oldNo?: number;
  /** 1-based line number on the new side; absent on a deleted line. */
  newNo?: number;
  /** The line without its marker and without its line ending. */
  text: string;
  /** Followed by `\ No newline at end of file`. */
  noNewline?: boolean;
}

export interface DiffHunk {
  /** The `@@ -a,b +c,d @@ section` line; empty for a full-file diff. */
  header: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  lines: DiffLine[];
}

export type DiffFileStatus = DiffFileSummary["status"];

export interface DiffFile {
  /** The path on the new side (the old one for a deleted file). */
  path: string;
  /** The previous path of a rename or copy. */
  oldPath?: string;
  status: DiffFileStatus;
  additions: number;
  deletions: number;
  binary: boolean;
  /** `new mode` of a mode change, e.g. `100755`. */
  newMode?: string;
  hunks: DiffHunk[];
  /** Longest line in columns (tabs count as 4), for a stable horizontal extent. */
  maxColumns: number;
  /** The patch ended inside this file (cut at 3 MiB), or it has no section at all. */
  truncated: boolean;
  /** Listed in the summary but absent from the patch. */
  missing: boolean;
}

const TAB = 4;

function columns(text: string): number {
  let n = text.length;
  if (text.indexOf("\t") >= 0) {
    for (let i = 0; i < text.length; i++) if (text.charCodeAt(i) === 9) n += TAB - 1;
  }
  return n;
}

/** Undo git's C-style quoting of a path with special characters (`"a/sp\303\244ce\t.txt"`). */
export function unquotePath(raw: string): string {
  if (raw.length < 2 || !raw.startsWith('"') || !raw.endsWith('"')) return raw;
  const body = raw.slice(1, -1);
  const bytes: number[] = [];
  const push = (s: string) => {
    for (const b of new TextEncoder().encode(s)) bytes.push(b);
  };
  for (let i = 0; i < body.length; i++) {
    const c = body[i] as string;
    if (c !== "\\") {
      push(c);
      continue;
    }
    const n = body[++i];
    if (n === undefined) break;
    if (n >= "0" && n <= "7") {
      let oct = n;
      while (oct.length < 3 && i + 1 < body.length && (body[i + 1] as string) >= "0" && (body[i + 1] as string) <= "7") oct += body[++i];
      bytes.push(parseInt(oct, 8) & 0xff);
    } else if (n === "n") bytes.push(10);
    else if (n === "t") bytes.push(9);
    else if (n === "r") bytes.push(13);
    else if (n === "a") bytes.push(7);
    else if (n === "b") bytes.push(8);
    else if (n === "f") bytes.push(12);
    else if (n === "v") bytes.push(11);
    else push(n);
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

/** `a/x` → `x`; `/dev/null` → undefined. Drops a trailing tab-separated timestamp. */
function sidePath(raw: string, prefix: "a/" | "b/"): string | undefined {
  let p = raw;
  const tab = p.indexOf("\t");
  if (tab >= 0 && !p.startsWith('"')) p = p.slice(0, tab);
  p = unquotePath(p.trim());
  if (p === "/dev/null") return undefined;
  return p.startsWith(prefix) ? p.slice(2) : p;
}

/** The two paths of a `diff --git a/x b/y` line. Ambiguous with spaces, so later headers override it. */
function headerPaths(rest: string): { oldPath?: string; newPath?: string } {
  if (rest.startsWith('"')) {
    // "a/x" "b/y"  or  "a/x" b/y
    let end = 1;
    while (end < rest.length && !(rest[end] === '"' && rest[end - 1] !== "\\")) end++;
    const first = rest.slice(0, end + 1);
    return { oldPath: sidePath(first, "a/"), newPath: sidePath(rest.slice(end + 1).trim(), "b/") };
  }
  const quoted = rest.indexOf(' "b/');
  if (quoted >= 0) return { oldPath: sidePath(rest.slice(0, quoted), "a/"), newPath: sidePath(rest.slice(quoted + 1), "b/") };
  // Unquoted: for an unrenamed file both halves are equal, so split in the middle.
  if (rest.length % 2 === 1) {
    const half = (rest.length - 1) / 2;
    const a = rest.slice(0, half);
    const b = rest.slice(half + 1);
    if (rest[half] === " " && a.startsWith("a/") && b.startsWith("b/") && a.slice(2) === b.slice(2)) return { oldPath: a.slice(2), newPath: b.slice(2) };
  }
  const at = rest.indexOf(" b/");
  if (at >= 0) return { oldPath: sidePath(rest.slice(0, at), "a/"), newPath: sidePath(rest.slice(at + 1), "b/") };
  return {};
}

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

/**
 * Split a unified diff (`git diff` output) into files, hunks and numbered lines.
 *
 * Hunk bodies are read by the counts in their `@@` header, so content that looks like a
 * header (a deleted `-- ` line, an added `diff --git` line) stays content. Line endings:
 * a trailing CR is dropped from every line, so a CRLF file reads like an LF one.
 *
 * `summaries` (the engine's per-file list) fills in status and counts and adds files the
 * patch does not reach when it was cut short.
 */
export function parsePatch(patch: string, summaries: readonly DiffFileSummary[] = [], truncated = false): DiffFile[] {
  const files: DiffFile[] = [];
  const lines = patch.split("\n");
  // A trailing newline leaves one empty element: not a line of the patch.
  if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  const total = lines.length;
  let file: DiffFile | undefined;
  let i = 0;

  const line = (at: number): string => {
    const l = lines[at] as string;
    return l.endsWith("\r") ? l.slice(0, -1) : l;
  };
  const finish = () => {
    if (file) {
      // No summary for it: count from the hunks.
      let add = 0;
      let del = 0;
      for (const h of file.hunks) {
        for (const l of h.lines) {
          if (l.kind === "add") add++;
          else if (l.kind === "del") del++;
        }
      }
      file.additions = add;
      file.deletions = del;
    }
  };

  while (i < total) {
    const l = line(i);
    if (l.startsWith("diff --git ") || l.startsWith("diff --cc ") || l.startsWith("diff --combined ")) {
      finish();
      const git = l.startsWith("diff --git ");
      const paths = git ? headerPaths(l.slice(11)) : { newPath: unquotePath(l.slice(l.indexOf(" ", 7) + 1)) };
      file = {
        path: paths.newPath ?? paths.oldPath ?? "",
        oldPath: paths.oldPath !== paths.newPath ? paths.oldPath : undefined,
        status: "modified",
        additions: 0,
        deletions: 0,
        binary: false,
        hunks: [],
        maxColumns: 0,
        truncated: false,
        missing: false,
      };
      files.push(file);
      i++;
      continue;
    }
    if (!file) {
      // A patch without `diff --git` (plain `diff -u`): open a file at `--- `.
      if (l.startsWith("--- ") && i + 1 < total && line(i + 1).startsWith("+++ ")) {
        file = { path: "", status: "modified", additions: 0, deletions: 0, binary: false, hunks: [], maxColumns: 0, truncated: false, missing: false };
        files.push(file);
        continue;
      }
      i++;
      continue;
    }
    const m = HUNK.exec(l);
    if (m) {
      const hunk: DiffHunk = {
        header: l,
        oldStart: Number(m[1]),
        oldCount: m[2] === undefined ? 1 : Number(m[2]),
        newStart: Number(m[3]),
        newCount: m[4] === undefined ? 1 : Number(m[4]),
        lines: [],
      };
      file.hunks.push(hunk);
      let oldNo = hunk.oldStart;
      let newNo = hunk.newStart;
      let oldLeft = hunk.oldCount;
      let newLeft = hunk.newCount;
      let max = file.maxColumns;
      i++;
      while (i < total) {
        const raw = line(i);
        const c = raw.charCodeAt(0);
        if (c === 92 /* \ */) {
          // `\ No newline at end of file` belongs to the line before it.
          const last = hunk.lines[hunk.lines.length - 1];
          if (last) last.noNewline = true;
          i++;
          continue;
        }
        if (oldLeft <= 0 && newLeft <= 0) break;
        const text = raw.slice(1);
        if (c === 43 /* + */ && newLeft > 0) {
          hunk.lines.push({ kind: "add", newNo: newNo++, text });
          newLeft--;
        } else if (c === 45 /* - */ && oldLeft > 0) {
          hunk.lines.push({ kind: "del", oldNo: oldNo++, text });
          oldLeft--;
        } else if ((c === 32 || raw === "") && oldLeft > 0 && newLeft > 0) {
          // Some tools strip the lone space of an empty context line.
          hunk.lines.push({ kind: "ctx", oldNo: oldNo++, newNo: newNo++, text });
          oldLeft--;
          newLeft--;
        } else {
          break; // Malformed or cut short: leave the rest to the outer loop.
        }
        const cols = columns(text);
        if (cols > max) max = cols;
        i++;
      }
      file.maxColumns = max;
      if (i >= total && (oldLeft > 0 || newLeft > 0)) file.truncated = true;
      continue;
    }
    // Extended headers, between `diff --git` and the first hunk.
    if (l.startsWith("--- ")) {
      if (file.hunks.length > 0 && i + 1 < total && line(i + 1).startsWith("+++ ")) {
        // The next file of a plain `diff -u` patch.
        finish();
        file = { path: "", status: "modified", additions: 0, deletions: 0, binary: false, hunks: [], maxColumns: 0, truncated: false, missing: false };
        files.push(file);
      }
      const p = sidePath(l.slice(4), "a/");
      if (p === undefined) file.status = "added";
      else if (file.path === "") file.path = p;
    } else if (l.startsWith("+++ ")) {
      const p = sidePath(l.slice(4), "b/");
      if (p === undefined) file.status = "deleted";
      else if (p !== file.path) {
        if (file.path !== "" && file.oldPath === undefined) file.oldPath = file.path;
        file.path = p;
      }
    } else if (l.startsWith("new file mode ")) file.status = "added";
    else if (l.startsWith("deleted file mode ")) file.status = "deleted";
    else if (l.startsWith("new mode ")) file.newMode = l.slice(9).trim();
    else if (l.startsWith("rename from ")) {
      file.oldPath = unquotePath(l.slice(12));
      file.status = "renamed";
    } else if (l.startsWith("rename to ")) {
      file.path = unquotePath(l.slice(10));
      file.status = "renamed";
    } else if (l.startsWith("copy from ")) {
      file.oldPath = unquotePath(l.slice(10));
      file.status = "copied";
    } else if (l.startsWith("copy to ")) {
      file.path = unquotePath(l.slice(8));
      file.status = "copied";
    } else if (l.startsWith("Binary files ") || l === "GIT binary patch") {
      file.binary = true;
      if (l === "GIT binary patch") {
        // Skip the encoded payload: it ends at the next file.
        i++;
        while (i < total && !line(i).startsWith("diff --git ")) i++;
        continue;
      }
    }
    i++;
  }
  finish();

  // Join the engine's summaries: they are authoritative for status and counts.
  if (summaries.length > 0) {
    const byPath = new Map(files.map((f) => [f.path, f]));
    for (const s of summaries) {
      const f = byPath.get(s.path);
      if (f) {
        f.status = s.status;
        f.additions = s.additions;
        f.deletions = s.deletions;
        f.binary = f.binary || s.binary;
        if (s.oldPath !== undefined && s.oldPath !== s.path) f.oldPath = s.oldPath;
      } else {
        files.push({
          path: s.path,
          oldPath: s.oldPath !== s.path ? s.oldPath : undefined,
          status: s.status,
          additions: s.additions,
          deletions: s.deletions,
          binary: s.binary,
          hunks: [],
          maxColumns: 0,
          // No section although it has text changes: the patch was cut before it.
          truncated: !s.binary && (s.additions > 0 || s.deletions > 0),
          missing: true,
        });
      }
    }
  }
  // The cut lands in the last file with a section, even when it fell between hunks.
  if (truncated) {
    for (let k = files.length - 1; k >= 0; k--) {
      const f = files[k] as DiffFile;
      if (!f.missing) {
        if (!f.binary) f.truncated = true;
        break;
      }
    }
  }
  return files;
}

// ───────────────────────────── notes ─────────────────────────────

/** The note under a file's header, in the desktop's words (changes.rs). */
export function fileNote(file: Pick<DiffFile, "status" | "oldPath" | "binary" | "newMode">): string | undefined {
  const parts: string[] = [];
  if (file.status === "added") parts.push("New file");
  else if (file.status === "deleted") parts.push("Deleted file");
  else if (file.status === "renamed" && file.oldPath) parts.push(`Renamed from ${file.oldPath}`);
  else if (file.status === "copied" && file.oldPath) parts.push(`Copied from ${file.oldPath}`);
  if (file.newMode && file.status !== "added") parts.push(`Mode changed to ${file.newMode}`);
  return parts.length > 0 ? parts.join(" · ") : undefined;
}

export const BINARY_NOTE = "Binary file — contents not shown";

/** One letter for the file list: A, D, R, C or M. */
export const statusLetter = (s: DiffFileStatus): string => (s === "added" ? "A" : s === "deleted" ? "D" : s === "renamed" ? "R" : s === "copied" ? "C" : "M");

export const STATUS_WORD: Record<DiffFileStatus, string> = { added: "Added", deleted: "Deleted", renamed: "Renamed", copied: "Copied", modified: "Modified" };

/** The word after a file's name, as on the desktop (changes/chrome.rs): nothing for a plain edit. */
export const statusTag = (s: DiffFileStatus): string | undefined => (s === "added" ? "New" : s === "deleted" ? "Deleted" : s === "renamed" ? "Renamed" : s === "copied" ? "Copied" : undefined);

/** `@@ -12,7 +12,9 @@ fn page()` → [`@@ -12,7 +12,9 @@`, `fn page()`]: the range reads faint, what git names reads clearer. */
export function hunkHeaderParts(header: string): [range: string, context: string] {
  const m = /^(@@ [^@]*@@)\s?(.*)$/.exec(header);
  return m ? [m[1] as string, m[2] as string] : [header, ""];
}

/** The share of a diff that is additions, 0 to 1, for the bar beside the totals. Undefined with nothing to show. */
export function addedShare(additions: number, deletions: number): number | undefined {
  const total = additions + deletions;
  return total > 0 ? additions / total : undefined;
}

/**
 * Where J and K land: the file after the one at the top of the view, or the one before it
 * (its own top first, when the view sits inside it). `tops` ascend; undefined at either end.
 */
export function stepTarget(tops: readonly number[], scrollTop: number, delta: 1 | -1): number | undefined {
  if (tops.length === 0) return undefined;
  let at = 0;
  while (at + 1 < tops.length && (tops[at + 1] as number) <= scrollTop) at++;
  if (delta === 1) return at + 1 < tops.length ? at + 1 : undefined;
  if (scrollTop > (tops[at] as number)) return at;
  return at > 0 ? at - 1 : undefined;
}

/** `src/routes/audit.rs` → [`src/routes/`, `audit.rs`]. */
export function splitPath(path: string): [dir: string, name: string] {
  const at = path.lastIndexOf("/");
  return at < 0 ? ["", path] : [path.slice(0, at + 1), path.slice(at + 1)];
}

// ───────────────────────────── line diff (full file) ─────────────────────────────

/** Split text into lines without their endings (LF or CRLF). `endsWithNewline` is false for a last line with none. */
export function splitLines(text: string): { lines: string[]; endsWithNewline: boolean } {
  if (text === "") return { lines: [], endsWithNewline: true };
  const lines = text.split("\n");
  const endsWithNewline = lines[lines.length - 1] === "";
  if (endsWithNewline) lines.pop();
  for (let i = 0; i < lines.length; i++) {
    const l = lines[i] as string;
    if (l.endsWith("\r")) lines[i] = l.slice(0, -1);
  }
  return { lines, endsWithNewline };
}


/**
 * A whole file as one hunk: every line of it, with the changed ones marked. Built from
 * both sides' text (`getFileDiffText`), for "Load full file diff".
 */
export function fullFileHunk(oldText: string | undefined, newText: string | undefined): { hunk: DiffHunk; additions: number; deletions: number; maxColumns: number } {
  const a = splitLines(oldText ?? "");
  const b = splitLines(newText ?? "");
  const lines: DiffLine[] = [];
  let oldNo = 1;
  let newNo = 1;
  let additions = 0;
  let deletions = 0;
  let max = 0;
  const widen = (t: string) => {
    const c = columns(t);
    if (c > max) max = c;
  };
  // A last line without a newline differs from the same text with one.
  const keys = (side: { lines: string[]; endsWithNewline: boolean }) => {
    if (side.endsWithNewline || side.lines.length === 0) return side.lines;
    const k = side.lines.slice();
    k[k.length - 1] = `${k[k.length - 1] as string}\n\\`;
    return k;
  };
  for (const run of diffSequences(keys(a), keys(b))) {
    for (let k = 0; k < run.count; k++) {
      if (run.op === "eq") {
        const text = b.lines[newNo - 1] as string;
        widen(text);
        lines.push({ kind: "ctx", oldNo: oldNo++, newNo: newNo++, text });
      } else if (run.op === "del") {
        const text = a.lines[oldNo - 1] as string;
        widen(text);
        lines.push({ kind: "del", oldNo: oldNo++, text });
        deletions++;
      } else {
        const text = b.lines[newNo - 1] as string;
        widen(text);
        lines.push({ kind: "add", newNo: newNo++, text });
        additions++;
      }
    }
  }
  for (const l of lines) {
    if ((!a.endsWithNewline && l.oldNo === a.lines.length) || (!b.endsWithNewline && l.newNo === b.lines.length)) l.noNewline = true;
  }
  return {
    hunk: { header: "", oldStart: a.lines.length > 0 ? 1 : 0, oldCount: a.lines.length, newStart: b.lines.length > 0 ? 1 : 0, newCount: b.lines.length, lines },
    additions,
    deletions,
    maxColumns: max,
  };
}

// ───────────────────────────── layout ─────────────────────────────

/** Pixel heights of the diff's rows (theme-assets §3.6). */
export const ROW = { fileHeader: 38, note: 30, hunkHeader: 26, line: 21 } as const;

export type BodyRow =
  | { type: "note"; text: string; action?: "loadFull" }
  | { type: "hunk"; hunk: DiffHunk }
  | { type: "line"; hunk: DiffHunk; index: number };

export interface FileLayout {
  /** Height of the body under the header, in px. */
  height: number;
  /** Rows in order; `offsets[i]` is the top of row i, `offsets[rows.length]` the height. */
  rowCount: number;
  rowAt(index: number): BodyRow;
  offsetOf(index: number): number;
  /** The index of the row that contains pixel `y` (clamped). */
  indexAt(y: number): number;
}

interface Segment {
  /** Top of the segment in px. */
  top: number;
  /** Index of its first row. */
  first: number;
  kind: "note" | "hunk";
  note?: { text: string; action?: "loadFull" };
  hunk?: DiffHunk;
}

/**
 * Lay a file's body out as fixed-height rows without materialising them: a note per
 * notice, then for each hunk a header row (when it has one) and its lines. Lookups are a
 * binary search over the segments, so a 100 000-line file costs a handful of objects.
 */
export function layoutFile(file: DiffFile, notes: readonly { text: string; action?: "loadFull" }[] = []): FileLayout {
  const segments: Segment[] = [];
  let top = 0;
  let first = 0;
  for (const note of notes) {
    segments.push({ top, first, kind: "note", note });
    top += ROW.note;
    first += 1;
  }
  for (const hunk of file.hunks) {
    segments.push({ top, first, kind: "hunk", hunk });
    const head = hunk.header !== "" ? 1 : 0;
    top += head * ROW.hunkHeader + hunk.lines.length * ROW.line;
    first += head + hunk.lines.length;
  }
  const height = top;
  const rowCount = first;

  const segmentOfRow = (index: number): Segment => {
    let lo = 0;
    let hi = segments.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if ((segments[mid] as Segment).first <= index) lo = mid;
      else hi = mid - 1;
    }
    return segments[lo] as Segment;
  };

  return {
    height,
    rowCount,
    rowAt(index) {
      const s = segmentOfRow(index);
      if (s.kind === "note") return { type: "note", ...(s.note as { text: string; action?: "loadFull" }) };
      const hunk = s.hunk as DiffHunk;
      const head = hunk.header !== "" ? 1 : 0;
      const within = index - s.first;
      return head === 1 && within === 0 ? { type: "hunk", hunk } : { type: "line", hunk, index: within - head };
    },
    offsetOf(index) {
      if (index >= rowCount) return height;
      const s = segmentOfRow(index);
      if (s.kind === "note") return s.top;
      const head = (s.hunk as DiffHunk).header !== "" ? 1 : 0;
      const within = index - s.first;
      return within === 0 ? s.top : s.top + head * ROW.hunkHeader + (within - head) * ROW.line;
    },
    indexAt(y) {
      if (rowCount === 0) return 0;
      if (y <= 0) return 0;
      if (y >= height) return rowCount - 1;
      let lo = 0;
      let hi = segments.length - 1;
      while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if ((segments[mid] as Segment).top <= y) lo = mid;
        else hi = mid - 1;
      }
      const s = segments[lo] as Segment;
      if (s.kind === "note") return s.first;
      const hunk = s.hunk as DiffHunk;
      const head = hunk.header !== "" ? 1 : 0;
      const inner = y - s.top - head * ROW.hunkHeader;
      if (inner < 0) return s.first;
      return s.first + head + Math.min(hunk.lines.length - 1, Math.floor(inner / ROW.line));
    },
  };
}
