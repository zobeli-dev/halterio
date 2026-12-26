// Which session changes call for a browser notification, as the desktop decides it
// (crates/engine/src/desktop_notify.rs `SessionNotificationState`, `ping_for`,
// `banner_title`). Pure: the app wires it to the Notification API (src/app/notifications.ts).
//
// - One baseline per session. A session's first appearance seeds it silently, so loading
//   the page or a reconnect never notifies.
// - "Needs you": the session starts waiting on an answer.
// - "Done": the session completed a turn it had not completed before (a new
//   `lastCompletedTurn`), while its row is fresh and no local send is pending.
// - A side chat notifies only when it needs you: its finished turns go to its parent agent.
// - Failures don't notify here (the desktop's third event); the row shows them.

import { SESSION_STALE_MS, activityStatus, sessionStale, type SessionView, type WorkspaceSnapshot } from "../model/view";
import type { SessionStatus } from "../model/types";

export type Ping = "done" | "request";

export interface NotifyBaseline {
  status: SessionStatus;
  lastCompletedTurn?: string;
  /** The row's heartbeat is recent: a completion seen on an old row is history, not news. */
  fresh: boolean;
}

export const PING_BODY: Record<Ping, string> = {
  done: "Run finished",
  request: "Waiting on your input",
};

export function baseline(view: SessionView, now: number): NotifyBaseline {
  const s = view.session;
  if (!s) return { status: "idle", fresh: false };
  return {
    status: sessionStale(s, now) ? "idle" : activityStatus(s),
    lastCompletedTurn: s.lastCompletedTurn,
    fresh: now - s.updatedAt <= SESSION_STALE_MS,
  };
}

/** `SessionNotificationState::ping_since` without the failure ping. */
export function pingSince(next: NotifyBaseline, prev: NotifyBaseline, sendPending: boolean): Ping | undefined {
  if (next.status === "awaitingInput" && prev.status !== "awaitingInput") return "request";
  if (!sendPending && next.fresh && next.lastCompletedTurn !== undefined && next.lastCompletedTurn !== prev.lastCompletedTurn) return "done";
  return undefined;
}

/** `ping_for`: a side chat notifies only for a question. */
export const pingFor = (topLevel: boolean, ping: Ping): Ping | undefined => (topLevel || ping !== "done" ? ping : undefined);

/** `banner_title`: the session's title, or "<parent> › <side chat>". */
export function notificationTitle(view: SessionView, byId: ReadonlyMap<string, SessionView>): string {
  const own = (v: SessionView, fallback: string) => (v.untitled ? fallback : v.title);
  if (view.topLevel) return own(view, "New session");
  const child = own(view, "Side chat");
  const parent = view.chat.parentChatId !== undefined ? byId.get(view.chat.parentChatId) : undefined;
  return parent ? `${own(parent, "New session")} › ${child}` : child;
}

export interface DuePing {
  chatId: string;
  title: string;
  body: string;
  ping: Ping;
}

/**
 * Compare a workspace snapshot with the baselines and return what is due. `baselines` is
 * updated in place for every session, whether or not anything is shown, so a ping that
 * was not shown (notifications off, tab visible) is never shown later.
 */
export function duePings(ws: WorkspaceSnapshot, baselines: Map<string, NotifyBaseline>): DuePing[] {
  if (!ws.loaded) return [];
  const due: DuePing[] = [];
  for (const view of ws.sessions) {
    const next = baseline(view, ws.now);
    const prev = baselines.get(view.id);
    baselines.set(view.id, next);
    if (!prev) continue;
    const sendPending = view.sendState === "pending" || view.sendState === "queued";
    const raw = pingSince(next, prev, sendPending);
    const ping = raw && pingFor(view.topLevel, raw);
    if (ping) due.push({ chatId: view.id, title: notificationTitle(view, ws.byId), body: PING_BODY[ping], ping });
  }
  return due;
}

/** Sessions waiting on the person, for the page title. Settled and hidden rows don't count. */
export function needsYouCount(ws: WorkspaceSnapshot): number {
  let n = 0;
  for (const view of ws.sessions) if (view.active && !view.settled && view.indicator === "awaitingInput") n++;
  return n;
}

/** "(2) Fix the login bug · Halterio" while two sessions need you. */
export const titleWithCount = (title: string, count: number): string => (count > 0 ? `(${count}) ${title}` : title);
