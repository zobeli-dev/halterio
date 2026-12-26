// A bug's other conversations (H13, docs/design/hive.md §2, §4): top-level sessions the bug
// also leads, one `hive-thread:<chatId>` row each. Pure, and as
// crates/ui/src/shell/hive/threads.rs decides it: a conversation is live while its session is
// known, top level and not settled, its bug is in the Hive and the bug's own session is known
// (a deleted bug's conversations are plain sessions).

import type { HiveBug, HiveThread } from "./hive";
import type { SessionView } from "./view";

type Ws = { byId: ReadonlyMap<string, SessionView>; hive: readonly Pick<HiveBug, "sessionId">[]; hiveThreads: readonly HiveThread[] };

/** Whether this view knows `bugId` as a bug: in the Hive, its session known. */
const bugKnown = (ws: Ws, bugId: string): boolean => ws.byId.has(bugId) && ws.hive.some((b) => b.sessionId === bugId);

/** `bugId`'s live conversations, the oldest first (threads.rs `bug_threads`). */
export function bugThreads(ws: Ws, bugId: string): SessionView[] {
  if (!bugKnown(ws, bugId)) return [];
  return ws.hiveThreads.flatMap((t) => {
    if (t.bugId !== bugId) return [];
    const s = ws.byId.get(t.sessionId);
    return s && s.topLevel && !s.settled ? [s] : [];
  });
}

/** The bug whose row names `chatId` as a conversation, when that bug is known (thread.rs `bug_of`). */
const bugOf = (ws: Ws, chatId: string): string | undefined => {
  const bug = ws.hiveThreads.find((t) => t.sessionId === chatId)?.bugId;
  return bug !== undefined && bugKnown(ws, bug) ? bug : undefined;
};

/** The bug whose live conversation `chatId` is (`thread_bug`). */
export function threadBug(ws: Ws, chatId: string): string | undefined {
  const bug = bugOf(ws, chatId);
  return bug !== undefined && bugThreads(ws, bug).some((s) => s.id === chatId) ? bug : undefined;
}

/** Whether `chatId` is one of a bug's conversations, settled or not: it can't join a crew or become a bug (`is_thread`). */
export const isThread = (ws: Ws, chatId: string): boolean => bugOf(ws, chatId) !== undefined;

/** The live conversations of `bugs`: what the Sessions list leaves out with them (`thread_ids`). */
export function threadIds(ws: Ws, bugs: Iterable<string>): Set<string> {
  const out = new Set<string>();
  for (const bug of bugs) for (const s of bugThreads(ws, bug)) out.add(s.id);
  return out;
}

/** A conversation's title, or "New conversation". */
export const threadTitle = (s: Pick<SessionView, "chat">): string => {
  const t = s.chat.title?.split(/\s+/).filter(Boolean).join(" ");
  return t ? t : "New conversation";
};
