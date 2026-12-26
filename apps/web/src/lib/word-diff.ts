// Word-level highlights for a changed line pair, and the sequence diff under them. Shared by
// the Changes surface and the transcript's edit diffs. Pure: no DOM, no React.

/** Above this edit distance the middle is shown as one replaced block instead of searched further. */
const MAX_EDIT_DISTANCE = 1500;

/**
 * Myers' O(ND) diff over two arrays, after trimming the common prefix and suffix. Returns
 * the edit script as runs. When the two sides differ too much the middle becomes a single
 * delete-then-insert run: still a correct diff, only not a minimal one.
 */
export function diffSequences<T>(a: readonly T[], b: readonly T[]): { op: "eq" | "del" | "add"; count: number }[] {
  let start = 0;
  const minLen = Math.min(a.length, b.length);
  while (start < minLen && a[start] === b[start]) start++;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  const out: { op: "eq" | "del" | "add"; count: number }[] = [];
  const emit = (op: "eq" | "del" | "add", count: number) => {
    if (count <= 0) return;
    const last = out[out.length - 1];
    if (last && last.op === op) last.count += count;
    else out.push({ op, count });
  };
  emit("eq", start);

  const n = endA - start;
  const m = endB - start;
  if (n === 0) emit("add", m);
  else if (m === 0) emit("del", n);
  else {
    const max = Math.min(n + m, MAX_EDIT_DISTANCE);
    const offset = max + 1;
    let v = new Int32Array(2 * max + 3);
    const trace: Int32Array[] = [];
    let found = -1;
    outer: for (let d = 0; d <= max; d++) {
      trace.push(v.slice());
      const next = v;
      for (let k = -d; k <= d; k += 2) {
        let x: number;
        if (k === -d || (k !== d && (v[offset + k - 1] as number) < (v[offset + k + 1] as number))) x = v[offset + k + 1] as number;
        else x = (v[offset + k - 1] as number) + 1;
        let y = x - k;
        while (x < n && y < m && a[start + x] === b[start + y]) {
          x++;
          y++;
        }
        next[offset + k] = x;
        if (x >= n && y >= m) {
          found = d;
          break outer;
        }
      }
      v = next;
    }
    if (found < 0) {
      emit("del", n);
      emit("add", m);
    } else {
      // Walk the trace back from (n, m), collecting runs in reverse.
      const rev: { op: "eq" | "del" | "add"; count: number }[] = [];
      const back = (op: "eq" | "del" | "add", count: number) => {
        if (count <= 0) return;
        const last = rev[rev.length - 1];
        if (last && last.op === op) last.count += count;
        else rev.push({ op, count });
      };
      let x = n;
      let y = m;
      for (let d = found; d > 0; d--) {
        const prev = trace[d] as Int32Array;
        const k = x - y;
        const down = k === -d || (k !== d && (prev[offset + k - 1] as number) < (prev[offset + k + 1] as number));
        const prevK = down ? k + 1 : k - 1;
        const prevX = prev[offset + prevK] as number;
        const prevY = prevX - prevK;
        const midX = down ? prevX : prevX + 1;
        back("eq", x - midX);
        back(down ? "add" : "del", 1);
        x = prevX;
        y = prevY;
      }
      back("eq", x);
      for (let r = rev.length - 1; r >= 0; r--) emit((rev[r] as { op: "eq" | "del" | "add" }).op, (rev[r] as { count: number }).count);
    }
  }
  emit("eq", a.length - endA);
  return out;
}

/** `[start, end)` character ranges of a line that differ from its partner. */
export type Ranges = readonly (readonly [number, number])[];

const TOKEN = /[A-Za-z0-9_]+|\s+|[^A-Za-z0-9_\s]/g;
const MAX_WORD_DIFF_CHARS = 2000;

/**
 * What changed inside a deleted line and the added line that replaced it, as character
 * ranges for each. Undefined when the two lines have too little in common to be worth
 * marking (a rewrite), or are too long.
 */
export function wordDiff(oldText: string, newText: string): { old: Ranges; new: Ranges } | undefined {
  if (oldText === newText || oldText.length > MAX_WORD_DIFF_CHARS || newText.length > MAX_WORD_DIFF_CHARS) return undefined;
  const a = oldText.match(TOKEN) ?? [];
  const b = newText.match(TOKEN) ?? [];
  if (a.length === 0 || b.length === 0) return undefined;
  const runs = diffSequences(a, b);
  const oldRanges: [number, number][] = [];
  const newRanges: [number, number][] = [];
  let ai = 0;
  let bi = 0;
  let ao = 0;
  let bo = 0;
  let common = 0;
  const push = (list: [number, number][], from: number, to: number) => {
    const last = list[list.length - 1];
    if (last && last[1] === from) last[1] = to;
    else list.push([from, to]);
  };
  for (const run of runs) {
    for (let k = 0; k < run.count; k++) {
      if (run.op === "eq") {
        const t = a[ai] as string;
        if (t.trim() !== "") common += t.length;
        ao += t.length;
        bo += (b[bi] as string).length;
        ai++;
        bi++;
      } else if (run.op === "del") {
        const t = a[ai++] as string;
        push(oldRanges, ao, ao + t.length);
        ao += t.length;
      } else {
        const t = b[bi++] as string;
        push(newRanges, bo, bo + t.length);
        bo += t.length;
      }
    }
  }
  // Unrelated lines: marking nearly everything is noise.
  const solid = Math.max(oldText.replace(/\s+/g, "").length, newText.replace(/\s+/g, "").length);
  if (solid > 0 && common / solid < 0.3) return undefined;
  return { old: joined(oldText, oldRanges), new: joined(newText, newRanges) };
}

const BLANK = /^\s*$/;

/**
 * Tidy the marked ranges as the desktop does (changes/emphasis.rs): two changed words with
 * only whitespace between them read as one mark, and a mark sheds whitespace at its ends
 * unless whitespace is all that changed (a re-indent).
 */
function joined(text: string, ranges: readonly [number, number][]): [number, number][] {
  const out: [number, number][] = [];
  for (const [from, to] of ranges) {
    const last = out[out.length - 1];
    if (last && BLANK.test(text.slice(last[1], from))) last[1] = to;
    else out.push([from, to]);
  }
  for (const r of out) {
    const piece = text.slice(r[0], r[1]);
    if (BLANK.test(piece)) continue;
    r[0] += piece.length - piece.trimStart().length;
    r[1] -= piece.length - piece.trimEnd().length;
  }
  return out;
}

/**
 * Pair the lines of a hunk for word highlights: in a block of deletions followed by
 * additions, the n-th deletion pairs with the n-th addition. Returns the partner's index
 * for each paired line.
 */
export function pairLines(lines: readonly { kind: string }[]): Map<number, number> {
  const pairs = new Map<number, number>();
  let i = 0;
  while (i < lines.length) {
    if ((lines[i] as { kind: string }).kind !== "del") {
      i++;
      continue;
    }
    const delStart = i;
    while (i < lines.length && (lines[i] as { kind: string }).kind === "del") i++;
    const addStart = i;
    while (i < lines.length && (lines[i] as { kind: string }).kind === "add") i++;
    const n = Math.min(addStart - delStart, i - addStart);
    for (let k = 0; k < n; k++) {
      pairs.set(delStart + k, addStart + k);
      pairs.set(addStart + k, delStart + k);
    }
  }
  return pairs;
}
