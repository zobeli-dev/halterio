import { describe, expect, test } from "bun:test";
import { bootLine, CLOUD_MASK, FRAME_MS, glyphRows, litAt } from "./cloud-boot";

describe("the cloud glyph", () => {
  test("is 5 rows of 13 cells, with the agreed mask, one frame every 110 ms", () => {
    expect(CLOUD_MASK).toEqual(["....###......", "..#######.##.", ".###########.", "#############", ".###########."]);
    expect(FRAME_MS).toBe(110);
    const rows = glyphRows(0, "running");
    expect(rows.length).toBe(5);
    expect(rows.every((r) => r.length === 13)).toBe(true);
    expect(rows.map((r) => r.map((c) => (c.dot ? "#" : ".")).join(""))).toEqual([...CLOUD_MASK]);
  });

  test("a dot is lit when ((c + r - f) mod 8 + 8) mod 8 < 3: a diagonal band that sweeps", () => {
    expect(litAt(0, 0, 0)).toBe(true);
    expect(litAt(0, 2, 0)).toBe(true);
    expect(litAt(0, 3, 0)).toBe(false);
    // Down one row is the same as one column right.
    expect(litAt(1, 2, 0)).toBe(litAt(0, 3, 0));
    // The next frame moves the band one column right.
    expect(litAt(0, 3, 1)).toBe(true);
    expect(litAt(0, 0, 1)).toBe(false);
    // Negative values wrap (frame ahead of c + r).
    expect(litAt(0, 0, 7)).toBe(true);
    expect(litAt(0, 0, 13)).toBe(false);
    // Every 8 frames the picture repeats.
    for (let f = 0; f < 8; f++) expect(glyphRows(f, "running")).toEqual(glyphRows(f + 8, "running"));
    // Empty cells are never lit; some dots are lit and some not in any frame.
    expect(glyphRows(0, "running")[0]!.slice(0, 4).some((c) => c.lit)).toBe(false);
    const dots = glyphRows(5, "running").flat().filter((c) => c.dot);
    expect(dots.some((c) => c.lit) && dots.some((c) => !c.lit)).toBe(true);
  });

  test("reduced motion lights no dot, in any frame", () => {
    for (let f = 0; f < 8; f++) expect(glyphRows(f, "still").flat().some((c) => c.lit)).toBe(false);
  });
});

describe("the line", () => {
  test("starting for a computer being set up, starting, stopped or not paired; waking for an asleep one", () => {
    expect(bootLine("start")).toBe("Starting Cloud computer");
    expect(bootLine("wake")).toBe("Waking Cloud computer");
  });
});
