import { describe, expect, test } from "bun:test";
import { DEMO_PATCH } from "../../../lib/backend/demo/patch";
import { addedShare, diffSequences, fileNote, fullFileHunk, hunkHeaderParts, layoutFile, pairLines, parsePatch, ROW, splitLines, statusTag, stepTarget, unquotePath, wordDiff, type DiffFile } from "./diff";

const one = (patch: string): DiffFile => {
  const files = parsePatch(patch);
  expect(files).toHaveLength(1);
  return files[0] as DiffFile;
};

describe("parsePatch", () => {
  test("a modified file: hunks, numbers on both sides, counts", () => {
    const f = one(
      [
        "diff --git a/src/a.rs b/src/a.rs",
        "index c46273f..46c6717 100644",
        "--- a/src/a.rs",
        "+++ b/src/a.rs",
        "@@ -4,5 +4,6 @@ use serde::Deserialize;",
        " ",
        " use crate::error::ApiError;",
        "+use crate::pagination::Page;",
        " use crate::AppState;",
        "-old",
        "+new",
        " tail",
        "",
      ].join("\n"),
    );
    expect(f.path).toBe("src/a.rs");
    expect(f.oldPath).toBeUndefined();
    expect(f.status).toBe("modified");
    expect([f.additions, f.deletions]).toEqual([2, 1]);
    const h = f.hunks[0]!;
    expect([h.oldStart, h.oldCount, h.newStart, h.newCount]).toEqual([4, 5, 4, 6]);
    expect(h.lines.map((l) => [l.kind, l.oldNo, l.newNo])).toEqual([
      ["ctx", 4, 4],
      ["ctx", 5, 5],
      ["add", undefined, 6],
      ["ctx", 6, 7],
      ["del", 7, undefined],
      ["add", undefined, 8],
      ["ctx", 8, 9],
    ]);
    expect(h.lines[1]!.text).toBe("use crate::error::ApiError;");
  });

  test("the demo patch: five files with the right statuses", () => {
    const files = parsePatch(DEMO_PATCH);
    expect(files.map((f) => [f.path, f.status])).toEqual([
      ["docs/audit-log.md", "added"],
      ["docs/audit.md", "deleted"],
      ["src/pagination.rs", "added"],
      ["src/routes/audit.rs", "modified"],
      ["tests/audit_api.rs", "modified"],
    ]);
    expect(files[4]!.hunks).toHaveLength(2);
    expect(files[2]!.additions).toBe(43);
    // Every hunk's line counts match its header.
    for (const f of files) {
      for (const h of f.hunks) {
        expect(h.lines.filter((l) => l.kind !== "add").length).toBe(h.oldCount);
        expect(h.lines.filter((l) => l.kind !== "del").length).toBe(h.newCount);
      }
    }
  });

  test("a pure rename has no hunks and keeps both paths", () => {
    const f = one("diff --git a/src/old_b.rs b/src/b.rs\nsimilarity index 100%\nrename from src/old_b.rs\nrename to src/b.rs\n");
    expect(f.status).toBe("renamed");
    expect(f.path).toBe("src/b.rs");
    expect(f.oldPath).toBe("src/old_b.rs");
    expect(f.hunks).toHaveLength(0);
    expect(fileNote(f)).toBe("Renamed from src/old_b.rs");
  });

  test("a rename with edits, and paths with spaces", () => {
    const f = one(
      "diff --git a/my docs/old name.md b/my docs/new name.md\nsimilarity index 80%\nrename from my docs/old name.md\nrename to my docs/new name.md\nindex 1..2 100644\n--- a/my docs/old name.md\n+++ b/my docs/new name.md\n@@ -1 +1 @@\n-a\n+b\n",
    );
    expect(f.path).toBe("my docs/new name.md");
    expect(f.oldPath).toBe("my docs/old name.md");
    expect(f.status).toBe("renamed");
    expect(f.hunks[0]!.lines).toHaveLength(2);
  });

  test("an unrenamed path with spaces splits in the middle", () => {
    const f = one("diff --git a/a b/c d.txt b/a b/c d.txt\nindex 1..2 100644\n--- a/a b/c d.txt\n+++ b/a b/c d.txt\n@@ -1 +1 @@\n-x\n+y\n");
    expect(f.path).toBe("a b/c d.txt");
    expect(f.oldPath).toBeUndefined();
  });

  test("quoted paths are unescaped", () => {
    expect(unquotePath('"a/sp\\303\\244ce\\t.txt"')).toBe("a/späce\t.txt");
    const f = one('diff --git "a/sp\\303\\244ce.txt" "b/sp\\303\\244ce.txt"\n--- "a/sp\\303\\244ce.txt"\n+++ "b/sp\\303\\244ce.txt"\n@@ -1 +1 @@\n-x\n+y\n');
    expect(f.path).toBe("späce.txt");
  });

  test("binary files: both notations, with no hunks", () => {
    const a = one("diff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ\n");
    expect(a.binary).toBe(true);
    expect(a.hunks).toHaveLength(0);
    const files = parsePatch(
      "diff --git a/a.bin b/a.bin\nindex 1..2 100644\nGIT binary patch\nliteral 12\nTcmZQzU|?imU}9uoU}9ooWMBXS1_A~U\n\nliteral 0\nHcmV?d00001\n\ndiff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1 +1 @@\n-x\n+y\n",
    );
    expect(files.map((f) => [f.path, f.binary, f.hunks.length])).toEqual([
      ["a.bin", true, 0],
      ["b.txt", false, 1],
    ]);
  });

  test("no newline at end of file marks the line before it", () => {
    const f = one("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n keep\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n");
    const lines = f.hunks[0]!.lines;
    expect(lines.map((l) => [l.kind, l.text, l.noNewline ?? false])).toEqual([
      ["ctx", "keep", false],
      ["del", "old", true],
      ["add", "new", true],
    ]);
    expect([f.additions, f.deletions]).toEqual([1, 1]);
  });

  test("CRLF: in the file's lines and in the patch itself", () => {
    const content = one("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n keep\r\n-old\r\n+new\r\n");
    expect(content.hunks[0]!.lines.map((l) => l.text)).toEqual(["keep", "old", "new"]);
    const whole = one("diff --git a/a.txt b/a.txt\r\n--- a/a.txt\r\n+++ b/a.txt\r\n@@ -1,2 +1,2 @@\r\n keep\r\n-old\r\n+new\r\n");
    expect(whole.path).toBe("a.txt");
    expect(whole.hunks[0]!.lines.map((l) => [l.kind, l.text])).toEqual([
      ["ctx", "keep"],
      ["del", "old"],
      ["add", "new"],
    ]);
  });

  test("content that looks like a header stays content", () => {
    const f = one(
      "diff --git a/a.sql b/a.sql\n--- a/a.sql\n+++ b/a.sql\n@@ -1,3 +1,3 @@\n--- a comment\n+++ another\n-diff --git a/x b/x\n+@@ -1 +1 @@\n keep\n",
    );
    expect(f.hunks).toHaveLength(1);
    expect(f.hunks[0]!.lines.map((l) => [l.kind, l.text])).toEqual([
      ["del", "-- a comment"],
      ["add", "++ another"],
      ["del", "diff --git a/x b/x"],
      ["add", "@@ -1 +1 @@"],
      ["ctx", "keep"],
    ]);
  });

  test("mode changes and new files", () => {
    const mode = one("diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n");
    expect(fileNote(mode)).toBe("Mode changed to 100755");
    const added = one("diff --git a/n.txt b/n.txt\nnew file mode 100644\nindex 0000000..1\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+hi\n");
    expect(added.status).toBe("added");
    expect(added.path).toBe("n.txt");
    expect(fileNote(added)).toBe("New file");
    const gone = one("diff --git a/n.txt b/n.txt\ndeleted file mode 100644\n--- a/n.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-hi\n");
    expect(gone.status).toBe("deleted");
    expect(gone.path).toBe("n.txt");
  });

  test("summaries override counts and add files the patch never reached", () => {
    const files = parsePatch(
      "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n keep\n-old\n",
      [
        { path: "a.txt", status: "modified", additions: 10, deletions: 9, binary: false },
        { path: "z.txt", oldPath: "y.txt", status: "renamed", additions: 4, deletions: 0, binary: false },
        { path: "img.png", status: "added", additions: 0, deletions: 0, binary: true },
      ],
      true,
    );
    expect(files.map((f) => [f.path, f.additions, f.truncated, f.missing])).toEqual([
      ["a.txt", 10, true, false],
      ["z.txt", 4, true, true],
      ["img.png", 0, false, true],
    ]);
    expect(files[1]!.oldPath).toBe("y.txt");
  });

  test("a huge hunk parses fast and keeps its numbering", () => {
    const n = 120_000;
    const body: string[] = [];
    for (let i = 0; i < n; i++) body.push(i % 3 === 0 ? `-old line ${i}` : i % 3 === 1 ? `+new line ${i}` : ` same line ${i}`);
    const oldCount = body.filter((l) => !l.startsWith("+")).length;
    const newCount = body.filter((l) => !l.startsWith("-")).length;
    const patch = `diff --git a/big.txt b/big.txt\n--- a/big.txt\n+++ b/big.txt\n@@ -1,${oldCount} +1,${newCount} @@\n${body.join("\n")}\n`;
    const started = performance.now();
    const f = one(patch);
    const elapsed = performance.now() - started;
    expect(f.hunks[0]!.lines).toHaveLength(n);
    expect(f.additions).toBe(n / 3);
    const last = f.hunks[0]!.lines[n - 1]!;
    expect([last.oldNo, last.newNo]).toEqual([oldCount, newCount]);
    expect(f.truncated).toBe(false);
    expect(elapsed).toBeLessThan(1500);
    // The layout finds rows without building them.
    const layout = layoutFile(f);
    expect(layout.rowCount).toBe(n + 1);
    expect(layout.height).toBe(ROW.hunkHeader + n * ROW.line);
    const at = layout.indexAt(ROW.hunkHeader + 5000 * ROW.line + 3);
    expect(at).toBe(5001);
    expect(layout.offsetOf(at)).toBe(ROW.hunkHeader + 5000 * ROW.line);
    expect(layout.rowAt(at)).toEqual({ type: "line", hunk: f.hunks[0]!, index: 5000 });
    expect(layout.rowAt(0).type).toBe("hunk");
  });

  test("a 3 MiB patch of many files", () => {
    const parts: string[] = [];
    let size = 0;
    let n = 0;
    while (size < 3 * 1024 * 1024) {
      const part = `diff --git a/src/f${n}.ts b/src/f${n}.ts\nindex 1..2 100644\n--- a/src/f${n}.ts\n+++ b/src/f${n}.ts\n@@ -1,40 +1,40 @@\n${Array.from({ length: 40 }, (_, i) => (i === 20 ? `-const a${i} = ${n};\n+const a${i} = ${n + 1};` : ` const a${i} = "some reasonably long line of source code";`)).join("\n")}\n`;
      parts.push(part);
      size += part.length;
      n++;
    }
    const started = performance.now();
    const files = parsePatch(parts.join(""));
    expect(performance.now() - started).toBeLessThan(2000);
    expect(files).toHaveLength(n);
    expect(files.every((f) => f.additions === 1 && f.deletions === 1 && f.hunks.length === 1)).toBe(true);
  });

  test("a patch cut inside a hunk is marked truncated", () => {
    const f = one("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,30 +1,30 @@\n keep\n-old\n+ne");
    expect(f.truncated).toBe(true);
    expect(f.hunks[0]!.lines).toHaveLength(3);
  });

  test("an empty patch", () => {
    expect(parsePatch("")).toEqual([]);
  });
});

describe("layoutFile", () => {
  test("notes, then hunks; a headerless hunk has no header row", () => {
    const f = one("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n@@ -9 +9 @@\n-x\n+y\n");
    const layout = layoutFile(f, [{ text: "New file" }]);
    expect(layout.rowCount).toBe(1 + 4 + 3);
    expect(layout.height).toBe(ROW.note + 2 * ROW.hunkHeader + 5 * ROW.line);
    expect(layout.rowAt(0)).toEqual({ type: "note", text: "New file" });
    expect(layout.rowAt(1).type).toBe("hunk");
    expect(layout.rowAt(5).type).toBe("hunk");
    expect(layout.rowAt(7)).toEqual({ type: "line", hunk: f.hunks[1]!, index: 1 });
    for (let i = 0; i < layout.rowCount; i++) expect(layout.indexAt(layout.offsetOf(i))).toBe(i);
    expect(layout.indexAt(-5)).toBe(0);
    expect(layout.indexAt(1e9)).toBe(layout.rowCount - 1);

    const full = fullFileHunk("a\nb\n", "a\nc\n");
    const whole = layoutFile({ ...f, hunks: [full.hunk] });
    expect(whole.rowCount).toBe(3);
    expect(whole.rowAt(0)).toEqual({ type: "line", hunk: full.hunk, index: 0 });
    expect(whole.height).toBe(3 * ROW.line);
  });
});

describe("diffSequences and fullFileHunk", () => {
  const apply = (a: string[], b: string[]) => {
    const out: string[] = [];
    let ai = 0;
    let bi = 0;
    for (const run of diffSequences(a, b)) {
      for (let k = 0; k < run.count; k++) {
        if (run.op === "eq") {
          expect(a[ai]).toBe(b[bi]!);
          out.push(b[bi]!);
          ai++;
          bi++;
        } else if (run.op === "del") ai++;
        else out.push(b[bi++]!);
      }
    }
    expect(ai).toBe(a.length);
    return out;
  };

  test("the script turns one side into the other", () => {
    const cases: [string, string][] = [
      ["", ""],
      ["abc", "abc"],
      ["abc", ""],
      ["", "abc"],
      ["abcabba", "cbabac"],
      ["the quick brown fox", "the quick red fox jumps"],
      ["xaxbxcx", "aybycy"],
    ];
    for (const [a, b] of cases) expect(apply([...a], [...b]).join("")).toBe(b);
  });

  test("it is minimal on the textbook example", () => {
    const runs = diffSequences([..."abcabba"], [..."cbabac"]);
    const edits = runs.filter((r) => r.op !== "eq").reduce((n, r) => n + r.count, 0);
    expect(edits).toBe(5);
  });

  test("two unrelated large sides fall back to replace, still correct", () => {
    const a = Array.from({ length: 4000 }, (_, i) => `a${i}`);
    const b = Array.from({ length: 4000 }, (_, i) => `b${i}`);
    expect(apply(a, b)).toEqual(b);
  });

  test("random edits round-trip", () => {
    let seed = 7;
    const rnd = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
    for (let round = 0; round < 40; round++) {
      const a = Array.from({ length: Math.floor(rnd() * 60) }, () => String(Math.floor(rnd() * 6)));
      const b = a.filter(() => rnd() > 0.2).flatMap((x) => (rnd() > 0.8 ? [x, String(Math.floor(rnd() * 6))] : [x]));
      expect(apply(a, b)).toEqual(b);
    }
  });

  test("a full file: every line, numbered, with the change marked", () => {
    const r = fullFileHunk("a\nb\nc\n", "a\nB\nc\nd\n");
    expect(r.hunk.lines.map((l) => [l.kind, l.oldNo, l.newNo, l.text])).toEqual([
      ["ctx", 1, 1, "a"],
      ["del", 2, undefined, "b"],
      ["add", undefined, 2, "B"],
      ["ctx", 3, 3, "c"],
      ["add", undefined, 4, "d"],
    ]);
    expect([r.additions, r.deletions]).toEqual([2, 1]);
    expect(r.hunk.header).toBe("");
  });

  test("a full file: a newline added at the end is a change", () => {
    const r = fullFileHunk("a\nb", "a\nb\n");
    expect(r.hunk.lines.map((l) => [l.kind, l.text, l.noNewline ?? false])).toEqual([
      ["ctx", "a", false],
      ["del", "b", true],
      ["add", "b", false],
    ]);
  });

  test("a full file: added, deleted, CRLF", () => {
    expect(fullFileHunk(undefined, "x\ny\n").hunk.lines.map((l) => l.kind)).toEqual(["add", "add"]);
    expect(fullFileHunk("x\ny\n", undefined).hunk.lines.map((l) => l.kind)).toEqual(["del", "del"]);
    expect(fullFileHunk("x\r\ny\r\n", "x\r\nz\r\n").hunk.lines.map((l) => [l.kind, l.text])).toEqual([
      ["ctx", "x"],
      ["del", "y"],
      ["add", "z"],
    ]);
    expect(splitLines("a\r\nb")).toEqual({ lines: ["a", "b"], endsWithNewline: false });
  });
});

describe("word highlights", () => {
  test("marks the changed words on both sides", () => {
    const r = wordDiff("    let limit = params.limit.unwrap_or(100);", "    let limit = page_size(params.limit);")!;
    expect(r).toBeDefined();
    const cut = (text: string, ranges: readonly (readonly [number, number])[]) => ranges.map(([a, b]) => text.slice(a, b));
    expect(cut("    let limit = params.limit.unwrap_or(100);", r.old).join("|")).toContain("unwrap_or");
    expect(cut("    let limit = page_size(params.limit);", r.new).join("|")).toContain("page_size");
    // Unchanged words are never inside a range.
    for (const [a, b] of r.new) expect("    let limit = page_size(params.limit);".slice(a, b)).not.toContain("let");
  });

  test("a one-word change is one range", () => {
    const r = wordDiff("const a = 1;", "const b = 1;")!;
    expect(r.old).toEqual([[6, 7]]);
    expect(r.new).toEqual([[6, 7]]);
  });

  test("changed words with only a space between them read as one mark", () => {
    const old = "/// returns the most recent events";
    const now = "/// returns one page of events";
    const r = wordDiff(old, now)!;
    expect(r.old.map(([a, b]) => old.slice(a, b))).toEqual(["the most recent"]);
    expect(r.new.map(([a, b]) => now.slice(a, b))).toEqual(["one page of"]);
  });

  test("a mark sheds the whitespace at its ends, but a re-indent is still marked", () => {
    const r = wordDiff("call(a, b)", "call(a, b, c)")!;
    expect(r.new.map(([a, b]) => "call(a, b, c)".slice(a, b))).toEqual([", c"]);
    const indent = wordDiff("  return x;", "      return x;")!;
    expect(indent.new).toEqual([[0, 6]]);
  });

  test("unrelated or identical lines get no marks", () => {
    expect(wordDiff("same", "same")).toBeUndefined();
    expect(wordDiff("fn alpha() -> Result<()> {", "#[derive(Debug, Clone)]")).toBeUndefined();
    expect(wordDiff("x".repeat(5000), "y")).toBeUndefined();
  });

  test("pairs deletions with the additions that follow", () => {
    const f = one("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,5 +1,4 @@\n-a\n-b\n-c\n+A\n+B\n keep\n-z\n");
    const pairs = pairLines(f.hunks[0]!.lines);
    expect([...pairs.entries()].sort((x, y) => x[0] - y[0])).toEqual([
      [0, 3],
      [1, 4],
      [3, 0],
      [4, 1],
    ]);
  });
});

describe("the pane's words", () => {
  test("a status reads as one word after the name, and a plain edit has none", () => {
    expect(statusTag("added")).toBe("New");
    expect(statusTag("deleted")).toBe("Deleted");
    expect(statusTag("renamed")).toBe("Renamed");
    expect(statusTag("modified")).toBeUndefined();
  });

  test("a hunk header splits into its range and what git names", () => {
    expect(hunkHeaderParts("@@ -12,7 +12,9 @@ fn page_size(limit: Option<usize>)")).toEqual(["@@ -12,7 +12,9 @@", "fn page_size(limit: Option<usize>)"]);
    expect(hunkHeaderParts("@@ -0,0 +1,9 @@")).toEqual(["@@ -0,0 +1,9 @@", ""]);
    expect(hunkHeaderParts("")).toEqual(["", ""]);
  });

  test("the bar's share of additions", () => {
    expect(addedShare(3, 1)).toBe(0.75);
    expect(addedShare(0, 4)).toBe(0);
    expect(addedShare(0, 0)).toBeUndefined();
  });
});

describe("J and K", () => {
  const tops = [0, 300, 900];

  test("J goes to the next file and stops at the last", () => {
    expect(stepTarget(tops, 0, 1)).toBe(1);
    expect(stepTarget(tops, 450, 1)).toBe(2);
    expect(stepTarget(tops, 900, 1)).toBeUndefined();
  });

  test("K goes to the top of the file in view first, then to the one before", () => {
    expect(stepTarget(tops, 450, -1)).toBe(1);
    expect(stepTarget(tops, 300, -1)).toBe(0);
    expect(stepTarget(tops, 0, -1)).toBeUndefined();
    expect(stepTarget([], 0, 1)).toBeUndefined();
  });
});
