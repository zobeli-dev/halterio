// Side chat: a second conversation beside the session (SideChat.tsx). The desktop's side
// chat tab (crates/ui/src/shell/side_chats.rs) and its lanes card's list of side chats
// (shell/session_lanes.rs). Opened from the launcher it forks the session, as the
// desktop's surface picker does, and the tab then shows the fork. One tab lists the
// session's side chats ("All side chats"), with Fork session and New side chat.

import { lazy } from "react";
import { useSessionView } from "../../../app/hooks";
import { useStore } from "../../../lib/store";
import { registerSurface } from "../registered";
import { cutOffs } from "./failures";
import { AVAILABLE, HIDDEN } from "../types";
import { SIDE_CHATS, parseSideChatParams, sideChatInstanceKey, sideChatTitle, type SideChatParams } from "./logic";

registerSurface<SideChatParams>({
  id: "sideChat",
  label: "Side chat",
  icon: "chat-round-line",
  shortcut: "S",
  multiple: true,
  // One tab per side chat (and per fork on its way), and one list.
  instanceKey: sideChatInstanceKey,
  availability: (context) => (context.kind === "session" ? AVAILABLE : HIDDEN),
  parseParams: parseSideChatParams,
  component: lazy(() => import("./SideChat")),
  // Its transcript keeps its place and its stream while another tab shows.
  keepMounted: true,
  useTab(_context, params) {
    const view = useSessionView(params.chatId);
    const cutOff = useStore(cutOffs.store, (all) => (params.fork === undefined ? undefined : all.get(params.fork)));
    if (params.chatId === undefined) {
      const list = params.list === true;
      if (cutOff !== undefined) return { title: "Side chat", description: "The side chat didn’t start" };
      return { title: list ? SIDE_CHATS : "Side chat", description: list ? "The session’s side chats and subagents" : "Starting a side chat", busy: !list };
    }
    // A side chat the workspace does not have (yet, or any more) is just "Side chat".
    const title = view ? sideChatTitle(view) : "Side chat";
    const waiting = view?.indicator === "awaitingInput";
    return {
      title,
      description: waiting ? `Side chat: ${title}. Needs you` : `Side chat: ${title}`,
      busy: view?.indicator === "working",
      attention: waiting,
    };
  },
});
