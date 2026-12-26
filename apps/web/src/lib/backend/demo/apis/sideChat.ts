// Side chat calls on the demo's fixtures (../../apis/sideChat.ts). Forking copies the
// source's transcript the way the engine does (crates/engine/src/rpc.rs `FORK_SIDE_CHAT`):
// every entry through the latest completed response, with questions in the copy marked
// answered, then a "Forked from" seam.
//
// `?demoFail=fork` makes forking fail (a definite refusal). `?demoFail=forkDrop` drops the
// connection on each fork's first try, before the copy is made, so the tab offers Try
// again; `?demoFail=forkLost` makes the copy and then loses the reply, as a relay flap
// after the engine finished would.

import type { SessionMessageEntry } from "../../../model/types";
import { BackendError } from "../../backend";
import { START_SIDE_CHAT, type SideChatApi } from "../../apis/sideChat";
import type { DemoApiDeps } from "./deps";

const FORK_FAILURE = "The side chat’s folder couldn’t be read on that computer.";

/** The copied history and its seam, or undefined while there is no completed response. */
export function forkHistory(entries: readonly SessionMessageEntry[], fork: { chatId: string; sourceChatId: string; sourceTitle: string; at: number; deviceId: string }): SessionMessageEntry[] | undefined {
  let boundary = -1;
  entries.forEach((e, i) => {
    if (e.role === "assistant" && e.status === "complete") boundary = i;
  });
  if (boundary < 0) return undefined;
  const copied = entries.slice(0, boundary + 1).map((e) => ({ ...e, parts: e.parts.map((p) => (p.kind === "input" ? { ...p, resolved: true } : p)) }));
  const markerId = `fork:${fork.chatId}`;
  return [
    ...copied,
    {
      id: markerId,
      role: "system",
      parts: [{ kind: "fork", id: markerId, sourceChatId: fork.sourceChatId, sourceTitle: fork.sourceTitle }],
      createdAt: fork.at,
      deviceId: fork.deviceId,
      status: "complete",
    },
  ];
}

export function sideChat(deps: DemoApiDeps): SideChatApi {
  /** `?demoFail=` lists `kind` (`check` throws only for that once the connection checks pass). */
  const listed = (kind: string): boolean => {
    try {
      deps.check(START_SIDE_CHAT, kind);
      return false;
    } catch {
      return true;
    }
  };
  /** Fork ids whose first try was cut off or lost. */
  const tried = new Set<string>();
  return {
    async fork({ sourceChatId, parentChatId, chatId }) {
      deps.check(START_SIDE_CHAT, "fork", FORK_FAILURE);
      const firstTry = !tried.has(chatId);
      tried.add(chatId);
      if (firstTry && listed("forkDrop")) {
        await deps.sleep(450);
        throw new BackendError("connection", START_SIDE_CHAT);
      }
      const source = deps.chat(sourceChatId);
      if (!source) throw new BackendError("notFound", START_SIDE_CHAT);
      deps.checkHost(sourceChatId, START_SIDE_CHAT);
      const parent = parentChatId ?? sourceChatId;
      await deps.sleep(450);
      const existing = deps.chat(chatId);
      if (existing) {
        if (existing.parentChatId === parent) return { chatId, deviceId: existing.deviceId };
        throw new BackendError("rejected", START_SIDE_CHAT, { detail: "Chat id already exists" });
      }
      const at = deps.now();
      const history = forkHistory(deps.entries(sourceChatId), {
        chatId,
        sourceChatId,
        sourceTitle: source.title ?? source.lastMessagePreview ?? "New session",
        at,
        deviceId: source.deviceId,
      });
      if (!history) throw new BackendError("rejected", START_SIDE_CHAT, { detail: "Wait for a completed response before starting a side chat" });
      deps.addChat(
        {
          ...source,
          id: chatId,
          parentChatId: parent,
          title: undefined,
          archived: false,
          createdAt: at,
          lastMessageAt: undefined,
          lastMessagePreview: undefined,
          lastSeenAt: at,
          roomGen: 2,
        },
        history,
      );
      if (firstTry && listed("forkLost")) throw new BackendError("connection", START_SIDE_CHAT);
      return { chatId, deviceId: source.deviceId };
    },
  };
}
