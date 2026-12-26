// The working wings (docs/design/halterio-identity.md §6): the mark as a small dot matrix,
// two wings joined in the middle, that fold toward the centre and open again. They mean
// "an agent is working": sidebar rows, the transcript's working and "Sending…" lines,
// running subagents, side chats and to-dos. Generic loading keeps the ring `Spinner`.
//
// A port of the desktop's crates/ui/src/loaders/wings.rs and motion/wings.rs:
// - the same 5 × 5 matrix (WING_DOTS), round dots three quarters of the pitch across;
// - the theme's three glyph tones, light at the top row and deep at the bottom;
// - the dots stay where they are: a 1.4 s raised-cosine fold dims them from the wing tips
//   inward to a faint floor, on the document's clock, so every pair of wings on screen
//   beats together;
// - under reduced motion, or without `@property` (no smooth fold), every dot stays lit and
//   only the brightness breathes (2.4 s).
// Pure CSS animation (primitives.css "working wings"); no timers.

import { useLayoutEffect, useRef } from "react";

/** The mark in dots: the upper wings flare up and out, the bar joins them, the lower wings taper in. */
export const WING_DOTS: readonly string[] = ["X...X", "XX.XX", "XXXXX", "XX.XX", ".X.X."];

/** A dot's diameter, as a fraction of the grid's pitch. */
const DOT_FILL = 0.75;

/** Every dot as [row, column, columns out from the centre line]. */
export const WING_CELLS: readonly (readonly [number, number, number])[] = WING_DOTS.flatMap((dots, row) =>
  [...dots].flatMap((dot, col) => (dot === "X" ? [[row, col, Math.abs(col - (dots.length - 1) / 2)] as const] : [])),
);

/**
 * Put the element's CSS animations on the document's clock, so wings mounted later join the
 * beat the others are in (the desktop's shared pulse clock) instead of starting open.
 */
function joinTheBeat(el: Element | null): void {
  if (!el || typeof el.getAnimations !== "function") return;
  for (const animation of el.getAnimations()) animation.startTime = 0;
}

/**
 * The fold interpolates a registered custom property (`@property --wings-fold`). Browsers
 * without it (Firefox before 128, Safari before 16.4; the same releases added
 * `CSS.registerProperty`) would switch the dots on and off, so they get the
 * reduced-motion treatment: every dot lit, with the brightness breathing.
 */
const CAN_FOLD = typeof CSS !== "undefined" && typeof CSS.registerProperty === "function";

/**
 * When reduced motion is switched while wings are on screen, CSS swaps their animation for a
 * new one that starts now: put every pair back on the document's clock.
 */
if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
  window.matchMedia("(prefers-reduced-motion: reduce)").addEventListener?.("change", () => {
    // getAnimations() flushes styles, so the swapped-in animations are already there.
    for (const el of document.querySelectorAll(".wings")) joinTheBeat(el);
  });
}

export interface WingsProps {
  /**
   * glyph: 10 × 10, a 2 px pitch (sidebar rows, chips, to-dos).
   * square: 12.5 × 12.5, a 2.5 px pitch (the transcript's working line).
   */
  size?: "glyph" | "square";
  /** One colour (currentColor) instead of the glyph palette, for spots where the palette would pull focus. */
  mono?: boolean;
  /** Announced to screen readers; without it the wings are decoration. */
  label?: string;
  className?: string;
}

export function Wings({ size = "glyph", mono, label, className }: WingsProps) {
  const own = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => joinTheBeat(own.current), []);
  const side = WING_DOTS.length;
  return (
    <span
      ref={own}
      className={`wings wings-${size}${mono ? " wings-mono" : ""}${CAN_FOLD ? "" : " wings-still"}${className ? ` ${className}` : ""}`}
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {/* One unit is the pitch. Dots start on whole units, so at 2× they land on device pixels. */}
      <svg className="wings-svg" viewBox={`0 0 ${side} ${side}`} focusable="false" aria-hidden="true">
        {WING_CELLS.map(([row, col, reach]) => (
          <circle key={`${row}-${col}`} className={`wings-row-${row} wings-reach-${reach}`} cx={col + DOT_FILL / 2} cy={row + DOT_FILL / 2} r={DOT_FILL / 2} />
        ))}
      </svg>
    </span>
  );
}
