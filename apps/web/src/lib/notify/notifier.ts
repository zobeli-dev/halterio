// Browser notifications while the tab is hidden (WA12, in-tab only: no service worker,
// nothing with the tab closed). The choice is kept per browser; the browser's own
// permission is asked for on the click that turns it on (Settings → Notifications).
// Sessions ring by ./rule.ts; a bug's digest rings by ./hive.ts.

import type { WorkspaceSnapshot } from "../model/view";
import { createStore, type ReadableStore, type Store } from "../store";
import { askedAt, outcomeNeed } from "../model/hive-outcome";
import type { HiveBug } from "../model/hive";
import { HiveBanners, digestBody, digestTitle, type BannerBug } from "./hive";
import { duePings, type DuePing, type NotifyBaseline } from "./rule";

const KEY = "halterio.notifications";

function readEnabled(): boolean {
  try {
    return window.localStorage.getItem(KEY) === "on";
  } catch {
    return false;
  }
}

/** On or off in this browser. Off by default. */
export const notificationsEnabled: Store<boolean> = createStore<boolean>(typeof window !== "undefined" ? readEnabled() : false);

export function setNotificationsEnabled(on: boolean): void {
  try {
    if (on) window.localStorage.setItem(KEY, "on");
    else window.localStorage.removeItem(KEY);
  } catch {
    // Kept for this visit.
  }
  notificationsEnabled.set(on);
}

/** A bug's digest gained something: "Checkout: 2 need you", the new item as its body. */
export interface DigestPing {
  chatId: string;
  title: string;
  body: string;
  ping: "digest";
}

export interface NotifierDeps {
  /** The person turned notifications on and the browser allows them. */
  allowed: () => boolean;
  /** The tab is hidden (another tab, minimized window, locked phone). */
  hidden: () => boolean;
  post: (ping: DuePing | DigestPing) => void;
  /** A monotonic clock and a one-shot timer, for the digest's settle wait (tests pass their own). */
  clock?: { now(): number; setTimeout(fn: () => void, ms: number): unknown; clearTimeout(handle: unknown): void };
}

const realClock = {
  now: () => Date.now(),
  setTimeout: (fn: () => void, ms: number) => setTimeout(fn, ms),
  clearTimeout: (h: unknown) => clearTimeout(h as ReturnType<typeof setTimeout>),
};

/** `bug` with what its outcome asks (H20). */
function withAsk(bug: HiveBug, ws: WorkspaceSnapshot): BannerBug {
  const need = outcomeNeed(ws.hiveOutcomes.find((o) => o.sessionId === bug.sessionId), ws.now);
  return need ? { ...bug, ask: { key: `${need.outcome.id}:${need.ask}`, text: need.text, at: askedAt(need) } } : bug;
}

/**
 * Watch the workspace and post what `duePings` and the bugs' digests find, only while
 * allowed and hidden. Returns the unsubscribe. Nothing runs while idle: the one timer is the
 * digest's settle wait, set only while a change waits.
 */
export function watchSessions(workspace: ReadableStore<WorkspaceSnapshot>, deps: NotifierDeps): () => void {
  const clock = deps.clock ?? realClock;
  const baselines = new Map<string, NotifyBaseline>();
  const hive = new HiveBanners();
  let timer: unknown;
  let timerAt: number | undefined;
  const show = () => deps.allowed() && deps.hidden();

  const flush = () => {
    timer = undefined;
    timerAt = undefined;
    const ws = workspace.get();
    const now = clock.now();
    for (const banner of hive.due(now)) {
      const bug = ws.byId.get(banner.chatId);
      // Its own question rang already ("Waiting on your input"). A held banner rang for
      // nothing, so it doesn't quiet the bug's next "Run finished" (desktop_notify.rs `hive_due`).
      if (!bug || bug.indicator === "awaitingInput" || !show()) continue;
      const name = bug.untitled || bug.title.trim() === "" ? "A bug" : bug.title;
      deps.post({ chatId: banner.chatId, title: digestTitle(name, banner.count), body: digestBody(banner.new), ping: "digest" });
      hive.rang(banner, now);
    }
    schedule(hive.nextDue());
  };
  const schedule = (due: number | undefined) => {
    if (due === undefined || (timerAt !== undefined && timerAt <= due)) return;
    if (timer !== undefined) clock.clearTimeout(timer);
    timerAt = due;
    timer = clock.setTimeout(flush, Math.max(0, due - clock.now()));
  };

  const check = () => {
    const ws = workspace.get();
    const due = duePings(ws, baselines);
    if (ws.loaded) schedule(hive.observe(ws.hive.map((bug) => withAsk(bug, ws)), clock.now(), ws.now));
    // A bug's finished run stays quiet when its digest rang for it, or is about to.
    const pings = due.filter((p) => p.ping !== "done" || !ws.hive.some((b) => b.sessionId === p.chatId) || !hive.coversDone(p.chatId, clock.now()));
    if (pings.length === 0 || !show()) return;
    for (const ping of pings) deps.post(ping);
  };
  check();
  const unsubscribe = workspace.subscribe(check);
  return () => {
    unsubscribe();
    if (timer !== undefined) clock.clearTimeout(timer);
  };
}
