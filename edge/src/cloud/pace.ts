/**
 * Many machines, a few at a time. A person may have hundreds (there is no
 * limit: docs/design/cloud-providers.md §5), and what the CloudAccount does
 * by itself or for a list must neither storm their provider nor outlive the
 * invocation it runs in.
 */

/** Provider calls side by side. */
export const PARALLEL = 5;

export const mapLimit = async <T, R>(items: readonly T[], limit: number, run: (item: T) => Promise<R>): Promise<R[]> => {
  const out: R[] = new Array(items.length);
  let next = 0;
  const worker = async () => {
    while (next < items.length) {
      const i = next++;
      out[i] = await run(items[i]!);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return out;
};

/** Of each kind of work (idle checks of sandboxes, stops, deletes, …) one
 * alarm does this much. A dozen kinds, a few subrequests each: well inside what
 * one invocation may make. */
export const PASS_SHARE = 15;
/** ... and begins nothing more after this long: an alarm ends after 15
 * minutes, and one item takes a minute or two at worst. */
const PASS_MS = 5 * 60_000;

/** One alarm's work. What it leaves stays due, so the alarm comes again at
 * once: a backlog drains at the pace the provider answers. */
export class Pass {
  private readonly until = Date.now() + PASS_MS;
  /** Something threw, and may again. */
  troubled = false;

  constructor(readonly now: number) {}

  /** The due ones among `items`, the longest due first. `at`: when an item
   * is due (undefined: not at all). One that throws is left for next time. */
  async each<T>(items: Iterable<T>, at: (item: T) => number | undefined, run: (item: T) => Promise<unknown>): Promise<void> {
    const due: { item: T; at: number }[] = [];
    for (const item of items) {
      const when = at(item);
      if (when !== undefined && when <= this.now) due.push({ item, at: when });
    }
    due.sort((a, b) => a.at - b.at);
    await mapLimit(due.slice(0, PASS_SHARE), PARALLEL, async ({ item }) => {
      if (Date.now() >= this.until) return;
      try {
        await run(item);
      } catch (e) {
        this.troubled = true;
        console.error("cloud: a machine's upkeep failed", String(e));
      }
    });
  }
}

/** A busy machine is asked again this often; with many running, less often:
 * a question every two seconds in all. */
export const busyRecheckMs = (running: number): number => Math.max(5 * 60_000, running * 2_000);

/** Machines looked up for one list. */
export const LOOKED_UP = 10;

/**
 * Which running machines a list asks its provider about: the longest not
 * looked up first, a few, each no more often than `everyMs` (the provider's
 * wish), and with many of them no more often than one a second in all.
 */
export const toLookUp = <T>(running: readonly { readonly item: T; readonly lookedAt: number; readonly everyMs: number }[], now: number): T[] => {
  const spread = running.length > LOOKED_UP ? running.length * 1_000 : 0;
  return running
    .filter((m) => now - m.lookedAt >= Math.max(m.everyMs, spread))
    .sort((a, b) => a.lookedAt - b.lookedAt)
    .slice(0, LOOKED_UP)
    .map((m) => m.item);
};
