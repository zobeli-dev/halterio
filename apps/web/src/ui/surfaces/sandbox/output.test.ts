import { describe, expect, test } from "bun:test";
import { MAX_LINES, OutputBuffer, ansiPieces, stripAnsi, tailOffset } from "./output";

describe("OutputBuffer", () => {
  test("appends across chunk boundaries and counts lines", () => {
    const b = new OutputBuffer();
    b.append(0, "Compiling a\nCompil");
    b.append(18, "ing b\n");
    expect(b.lines).toEqual(["Compiling a", "Compiling b", ""]);
    expect(b.count).toBe(2);
    expect(b.end).toBe(24);
  });

  test("skips what it already holds (a resubscribe from an older offset)", () => {
    const b = new OutputBuffer();
    b.append(0, "abc\n");
    expect(b.append(0, "abc\n")).toBe(false);
    b.append(2, "c\ndef\n");
    expect(b.lines).toEqual(["abc", "def", ""]);
    expect(b.end).toBe(8);
  });

  test("byte offsets, not characters", () => {
    const b = new OutputBuffer();
    b.append(0, "✓ ok\n");
    expect(b.end).toBe(7);
    b.append(4, "ok\nnext\n");
    expect(b.lines).toEqual(["✓ ok", "next", ""]);
  });

  test("reads from the end, then earlier pages", () => {
    const text = "one\ntwo\nthree\nfour\n";
    const b = new OutputBuffer(tailOffset(text.length, 9));
    b.append(b.start, text.slice(b.start));
    expect(b.start).toBe(10);
    expect(b.lines).toEqual(["ree", "four", ""]);
    expect(b.hasEarlier).toBe(true);
    b.prepend(0, text.slice(0, 10));
    expect(b.lines).toEqual(["one", "two", "three", "four", ""]);
    expect(b.hasEarlier).toBe(false);
  });

  test("a page from the end says where it starts; the host's nextOffset is the end", () => {
    const b = new OutputBuffer(0);
    b.startAt(1_000);
    // Lossy text: "�" stands for a byte the host couldn't decode; its own count wins.
    expect(b.append(1_000, "ab\ufffdc\n", 1_005)).toBe(true);
    expect(b.start).toBe(1_000);
    expect(b.end).toBe(1_005);
    // A buffer that holds something doesn't move.
    b.startAt(0);
    expect(b.start).toBe(1_000);
    b.append(1_005, "d\n");
    expect(b.end).toBe(1_007);
  });

  test("keeps at most MAX_LINES, dropping the oldest", () => {
    const b = new OutputBuffer();
    const chunk = "x\n".repeat(50_000);
    for (let i = 0; i < 5; i++) b.append(b.end, chunk);
    expect(b.lines.length).toBeLessThanOrEqual(MAX_LINES + 1);
    expect(b.dropped).toBeGreaterThan(0);
    expect(b.start).toBe(b.dropped * 2);
  });

  test("5 MB in 64 KiB chunks stays quick", () => {
    const b = new OutputBuffer();
    const line = `${"Compiling crate-001 v0.1.0 ".repeat(4)}\n`;
    const total = line.repeat(Math.ceil((5 * 1024 * 1024) / line.length));
    const began = performance.now();
    for (let at = 0; at < total.length; at += 65_536) b.append(at, total.slice(at, at + 65_536));
    expect(performance.now() - began).toBeLessThan(2_000);
    expect(b.count).toBeGreaterThan(40_000);
  });
});

describe("ANSI", () => {
  test("colours, bold and resets become pieces", () => {
    expect(ansiPieces("\u001b[1;32m   Compiling\u001b[0m kestrel")).toEqual([
      { text: "   Compiling", fg: 2, bold: true },
      { text: " kestrel" },
    ]);
    expect(ansiPieces("\u001b[91merror\u001b[39m: x")).toEqual([{ text: "error", fg: 9 }, { text: ": x" }]);
  });

  test("other escapes are dropped, 256-colour falls back", () => {
    expect(ansiPieces("\u001b[38;5;208mwarn\u001b[0m\u001b[2K done")).toEqual([{ text: "warn done" }]);
    expect(ansiPieces("\u001b]8;;https://x\u0007link\u001b]8;;\u0007")).toEqual([{ text: "link" }]);
  });

  test("a carriage return keeps what came last", () => {
    expect(ansiPieces("10%\r50%\r100%")).toEqual([{ text: "100%" }]);
    expect(ansiPieces("done\r")).toEqual([{ text: "done" }]);
  });

  test("strip", () => {
    expect(stripAnsi("\u001b[1;31mFAILED\u001b[0m\r")).toBe("FAILED");
  });
});
