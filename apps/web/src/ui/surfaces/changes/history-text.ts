// History's words (crates/ui/src/history.rs).

/** The desktop's "Compared with origin/main: 2 ahead, 1 behind"; undefined when there's nothing to compare. */
export function historyComparison(cmp: { base: string; ahead: number; behind: number } | undefined): string | undefined {
  if (!cmp || !cmp.base) return undefined;
  return `Compared with ${cmp.base}: ${cmp.ahead} ahead, ${cmp.behind} behind`;
}

/** "3h ago" from an RFC 3339 time; empty when it can't be read. */
export function historyAgo(rfc3339: string, now: number, short: (at: number, now: number) => string): string {
  const at = Date.parse(rfc3339);
  if (Number.isNaN(at)) return "";
  const s = short(at, now);
  return s === "now" ? "just now" : `${s} ago`;
}
