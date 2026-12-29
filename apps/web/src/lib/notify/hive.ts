// A bug's digest reaches the person (docs/design/hive.md §5): one notification when what a
// bug's digest says needs them gains something, "Checkout: 2 need you", with the new item as
// its body. The rule of crates/engine/src/hive_notify.rs (`HiveBanners`), for the web app's
// own in-tab notifications (src/lib/notify/notifier.ts). Pure: times are passed in.
//
// - what is there when the tab first sees the workspace is seeded silently, and so is a list
//   published more than `RECENT_MS` ago (a sync catching up);
// - only a new item rings; one that leaves (the person answered it) never does;
// - a change waits `SETTLE_MS` for the lead to finish rewriting, so one turn that rewrites
//   the digest twice rings once, and an item that left again meanwhile rings not at all;
// - not while the bug itself waits on the person's answer (`dueDigests` callers drop those):
//   that question rang already;
// - the run that rang it doesn't also ring "Run finished" (`coversDone`);
// - an item's answers (H10) aren't in its body, and re-wording only them doesn't ring again;
// - an item the person put off (H19) is as if it weren't there; it rings when its time is up,
//   however old the digest is, and not when the person brings it back themselves;
// - what the bug's outcome asks (H20) is one more item. It is told apart by what it asks, not
//   by its words, which count and change by themselves.
//
// The desktop's per-session notification level has no web counterpart yet: the browser's one
// switch (Settings → Notifications) is the level.

import type { HiveBug } from "../model/hive";
import { hiddenBy, needKey, needLine, type NeedSnooze } from "../model/hive-needs";

/** How long a change waits for the lead to finish rewriting its digest. */
export const SETTLE_MS = 4_000;
/** A list published longer ago than this is old news. */
export const RECENT_MS = 10 * 60_000;
/** How long after its digest rang a bug's finished run stays quiet. */
export const COVERS_DONE_MS = 30 * 60_000;

/** One notification that is due. */
export interface DigestBanner {
  chatId: string;
  /** How many items its digest lists now. */
  count: number;
  /** The items that are new since it last rang, in the digest's order. */
  new: string[];
  /** The run that wrote it finished already (and stayed quiet for it). */
  runDone: boolean;
}

/** "Checkout: 2 need you". */
export const digestTitle = (name: string, count: number): string => `${name}: ${count} ${count === 1 ? "needs" : "need"} you`;

/** The new item, without its answers, and how many more there are. */
export function digestBody(items: readonly string[]): string {
  const first = items[0] !== undefined ? needLine(items[0]).text : "";
  return items.length <= 1 ? first : `${first} (and ${items.length - 1} more)`;
}

/** What a bug's outcome asks: `key` stays while the ask is the same one. */
export interface BannerAsk {
  key: string;
  text: string;
  /** When it began to ask, epoch ms; undefined: now. */
  at?: number | undefined;
}

/** What `observe` reads of a bug's row. */
export type BannerBug = Pick<HiveBug, "sessionId" | "needs" | "needsAt" | "snoozed"> & { ask?: BannerAsk | undefined };

interface Item {
  key: string;
  text: string;
  recent: boolean;
}

const newItems = (now: readonly Item[], before: ReadonlySet<string>): Item[] => now.filter((item) => !before.has(item.key));
const keysOf = (items: readonly Item[]): string[] => items.map((i) => i.key);

export class HiveBanners {
  private seeded = false;
  /** Each bug's items as last seen. */
  private seen = new Map<string, readonly Item[]>();
  /** Each bug's lines the person had put off or let go when it was last seen. */
  private hidden = new Map<string, readonly NeedSnooze[]>();
  private pending = new Map<string, { before: ReadonlySet<string>; due: number; runDone: boolean }>();
  /** When each bug's digest last rang. */
  private rangAt = new Map<string, number>();

  /**
   * Take in what the bugs' rows say now (`now` a monotonic clock, `wall` epoch ms to compare
   * with `needsAt`). Returns when the next notification is due, if one may be.
   */
  observe(bugs: readonly BannerBug[], now: number, wall: number): number | undefined {
    const current = new Map<string, readonly Item[]>();
    const hidden = new Map<string, readonly NeedSnooze[]>();
    for (const bug of bugs) {
      if (bug.snoozed) hidden.set(bug.sessionId, bug.snoozed);
      const written = wall - (bug.needsAt ?? 0) < RECENT_MS;
      const was = this.hidden.get(bug.sessionId) ?? [];
      const items = (bug.needs ?? [])
        .filter((item) => hiddenBy(item, bug.snoozed, wall) === undefined)
        .map((text): Item => {
          const key = needKey(text);
          return { key, text, recent: written || was.some((s) => s.item === key && s.untilMs !== undefined && s.untilMs <= wall) };
        });
      if (bug.ask) items.unshift({ key: `outcome:${bug.ask.key}`, text: bug.ask.text, recent: wall - (bug.ask.at ?? wall) < RECENT_MS });
      if (items.length > 0) current.set(bug.sessionId, items);
    }
    if (!this.seeded) this.seeded = true;
    else {
      for (const [chatId, items] of current) {
        // A line the person brought back was seen: it was still put off when last looked at.
        const broughtBack = (this.hidden.get(chatId) ?? []).filter((s) => s.untilMs === undefined || s.untilMs > wall).map((s) => s.item);
        const before = new Set([...keysOf(this.seen.get(chatId) ?? []), ...broughtBack]);
        const waiting = this.pending.get(chatId);
        if (waiting && broughtBack.length > 0) waiting.before = new Set([...waiting.before, ...broughtBack]);
        if (!newItems(items, before).some((item) => item.recent)) continue;
        const pending = waiting ?? { before, due: now, runDone: false };
        pending.due = now + SETTLE_MS;
        this.pending.set(chatId, pending);
      }
    }
    this.seen = current;
    this.hidden = hidden;
    return this.nextDue();
  }

  nextDue(): number | undefined {
    let next: number | undefined;
    for (const p of this.pending.values()) if (next === undefined || p.due < next) next = p.due;
    return next;
  }

  /** The notifications due at `now`: each bug whose digest still lists something it didn't before the change. */
  due(now: number): DigestBanner[] {
    const banners: DigestBanner[] = [];
    for (const [chatId, pending] of [...this.pending]) {
      if (pending.due > now) continue;
      this.pending.delete(chatId);
      const items = this.seen.get(chatId) ?? [];
      const added = newItems(items, pending.before);
      if (added.length === 0) continue;
      banners.push({ chatId, count: items.length, new: added.map((i) => i.text), runDone: pending.runDone });
    }
    return banners.sort((a, b) => (a.chatId < b.chatId ? -1 : a.chatId > b.chatId ? 1 : 0));
  }

  /** `banner` was shown (or would have been). Unless its run has finished already, that run's end stays quiet. */
  rang(banner: DigestBanner, now: number): void {
    if (!banner.runDone) this.rangAt.set(banner.chatId, now);
  }

  /** Whether a finished run of `chatId` stays quiet: its digest rang during it, or is about to. Taken once. */
  coversDone(chatId: string, now: number): boolean {
    const pending = this.pending.get(chatId);
    if (pending) {
      pending.runDone = true;
      return true;
    }
    const at = this.rangAt.get(chatId);
    this.rangAt.delete(chatId);
    return at !== undefined && now - at < COVERS_DONE_MS;
  }
}
