// Hybrid logical clock for registry ops (registry-and-bff §A8):
//   pad13(ms) "-" pad6(counter) "-" writerSuffix
// Clocks compare as strings. A field write applies only when its clock is strictly
// greater than the stored one, so before editing a row another device wrote, `observe`
// its newest clock: a browser whose wall clock is behind would otherwise lose silently.

export class Hlc {
  private lastMs = 0;
  private counter = 0;

  constructor(readonly suffix: string) {}

  next(nowMs: number): string {
    if (nowMs > this.lastMs) {
      this.lastMs = Math.floor(nowMs);
      this.counter = 0;
    } else if (++this.counter > 999_999) {
      this.lastMs += 1;
      this.counter = 0;
    }
    return `${String(this.lastMs).padStart(13, "0")}-${String(this.counter).padStart(6, "0")}-${this.suffix}`;
  }

  /** Never mint a clock older than `clock`. */
  observe(clock: string | undefined): void {
    if (!clock) return;
    const parts = clock.split("-");
    const ms = Number(parts[0]);
    const n = Number(parts[1]);
    if (!Number.isFinite(ms) || !Number.isFinite(n)) return;
    if (ms > this.lastMs || (ms === this.lastMs && n > this.counter)) {
      this.lastMs = ms;
      this.counter = n;
    }
  }
}

export const HLC_PATTERN = /^\d{13}-\d{6}-[A-Za-z0-9_-]{1,128}$/;
