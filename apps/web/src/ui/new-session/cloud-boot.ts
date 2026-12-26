// The Cloud boot card's pure parts: the dot-matrix cloud, its shimmer, and its one line.
// Shared spec with the desktop (crates/ui): a 5×13 mask, one `●` per dot, frame `f` every
// 110 ms, dot (r, c) lit when `((c + r - f) mod 8 + 8) mod 8 < 3`. The card shows only
// while the Cloud computer a send targets is not up yet; the rest of the send uses the
// canvas's progress text. Drawn by CloudBoot.tsx; tested in cloud-boot.test.ts.

/** `#` is a dot, `.` is empty. */
export const CLOUD_MASK: readonly string[] = ["....###......", "..#######.##.", ".###########.", "#############", ".###########."];
export const FRAME_MS = 110;
const PERIOD = 8;
const LIT_WIDTH = 3;

/** Whether dot (r, c) is lit in frame `f`: a diagonal band that sweeps across. */
export function litAt(r: number, c: number, f: number): boolean {
  return (((c + r - f) % PERIOD) + PERIOD) % PERIOD < LIT_WIDTH;
}

/** `running` sweeps; `still` (reduced motion) lights no dot. */
export type GlyphMode = "running" | "still";

export interface GlyphCell {
  /** A dot, or an empty cell (a space, one character wide). */
  dot: boolean;
  lit: boolean;
}

/** The glyph's rows for frame `f`. */
export function glyphRows(f: number, mode: GlyphMode): GlyphCell[][] {
  return CLOUD_MASK.map((line, r) =>
    [...line].map((ch, c) => {
      const dot = ch === "#";
      return { dot, lit: dot && mode === "running" && litAt(r, c, f) };
    }),
  );
}

/**
 * The card's line: a computer being set up, starting, stopped or not paired yet is
 * started; an asleep one is woken (`ComputerRow.boot`).
 */
export const bootLine = (boot: "start" | "wake"): string => (boot === "wake" ? "Waking Cloud computer" : "Starting Cloud computer");
