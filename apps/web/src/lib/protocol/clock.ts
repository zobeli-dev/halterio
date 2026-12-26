// The clock and timers the protocol layer runs on, injectable so tests can drive time.

export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

export const systemClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

/** `base` ± `spread` (a fraction), from `random` in [0, 1). */
export function jitter(base: number, spread: number, random: () => number = Math.random): number {
  return Math.round(base * (1 - spread + 2 * spread * random()));
}
