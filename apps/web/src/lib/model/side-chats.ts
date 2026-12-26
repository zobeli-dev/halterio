// Where a side chat opens, and which ones need the person. The desktop opens a side chat in
// its parent's right pane, beside the session the sidebar lists, and lifts the ones that
// wait on an answer into view (crates/ui/src/shell/side_chat_attention.rs).

import type { SessionView, WorkspaceSnapshot } from "./view";

/**
 * The session a side chat opens beside: the top of its tree, so a side chat of a side chat
 * opens beside the session the sidebar lists. Undefined for a session that is not a side
 * chat, or whose parent is not in the workspace (it then opens on its own).
 */
export function sideChatRoot(ws: Pick<WorkspaceSnapshot, "byId">, chatId: string): string | undefined {
  let id = chatId;
  const seen = new Set<string>([id]);
  for (;;) {
    const parent = ws.byId.get(id)?.chat.parentChatId;
    if (parent === undefined || seen.has(parent) || !ws.byId.has(parent)) break;
    seen.add(parent);
    id = parent;
  }
  return id === chatId ? undefined : id;
}

/**
 * Every live (not settled) side chat below `rootId`, side chats of side chats included
 * (side_chat_attention.rs `live_descendants`): what Stop all stops and what a blocked
 * session opens beside it cover the whole tree.
 */
export function liveSideChatsBelow(ws: Pick<WorkspaceSnapshot, "byId">, rootId: string): SessionView[] {
  const out: SessionView[] = [];
  const seen = new Set<string>([rootId]);
  const walk = (id: string) => {
    for (const childId of ws.byId.get(id)?.sideChats.childIds ?? []) {
      if (seen.has(childId)) continue;
      seen.add(childId);
      const child = ws.byId.get(childId);
      if (!child) continue;
      if (!child.settled) out.push(child);
      walk(childId);
    }
  };
  walk(rootId);
  return out;
}

/** The side chats below `rootId` that run or wait on an answer: what Stop all stops. */
export function runningSideChats(ws: Pick<WorkspaceSnapshot, "byId">, rootId: string): string[] {
  return liveSideChatsBelow(ws, rootId)
    .filter((v) => v.indicator === "working" || v.indicator === "awaitingInput")
    .map((v) => v.id);
}

/**
 * The side chat to open beside `chatId` when it is opened (side_chat_attention.rs
 * `open_chat_for_attention`, `blocked_side_chat`): a top-level session that is only in
 * Needs you because a side chat below it waits on an answer opens with the one that has
 * waited longest. Undefined when the session needs the person itself, or nothing waits.
 */
export function blockedSideChat(ws: Pick<WorkspaceSnapshot, "byId">, chatId: string): string | undefined {
  const view = ws.byId.get(chatId);
  if (!view || !view.topLevel || (view.indicator !== "working" && view.indicator !== "idle")) return undefined;
  let best: SessionView | undefined;
  const since = (v: SessionView) => v.chat.lastMessageAt ?? v.chat.createdAt;
  for (const v of liveSideChatsBelow(ws, chatId)) {
    if (v.indicator !== "awaitingInput") continue;
    if (!best || since(v) < since(best)) best = v;
  }
  return best?.id;
}
