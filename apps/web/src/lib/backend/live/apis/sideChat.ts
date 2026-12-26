// Side chat calls over the account relay (../../apis/sideChat.ts).
//
// `ForkSideChat` runs on the source session's computer: the engine there copies the
// conversation through its latest completed response into a new chat2 doc, then publishes
// the row (crates/engine/src/rpc.rs `FORK_SIDE_CHAT`). It is idempotent on `chatId`.

import { parseChat } from "../../../model/parse";
import { BackendError } from "../../backend";
import { START_SIDE_CHAT, type SideChatApi } from "../../apis/sideChat";
import type { LiveApiDeps } from "./deps";

/** Copying a long conversation into a new doc. */
const FORK_TIMEOUT_MS = 60_000;

export function sideChat({ core }: LiveApiDeps): SideChatApi {
  return {
    async fork({ sourceChatId, parentChatId, chatId }) {
      const source = core.workspace.get().byId.get(sourceChatId);
      if (!source) throw new BackendError("notFound", START_SIDE_CHAT);
      const host = source.deviceId;
      const params = { chatId, sourceChatId, parentChatId: parentChatId ?? sourceChatId };
      const reply = await core.hostCall<unknown>(host, START_SIDE_CHAT, "ForkSideChat", params, { timeoutMs: FORK_TIMEOUT_MS });
      // The row reaches the registry on its own; show it now, as `createSession` does.
      const chat = parseChat(reply);
      if (chat && chat.id === chatId && !core.workspace.get().byId.has(chatId)) {
        core.localChats.set(chatId, chat);
        core.recomputeLocal();
      }
      return { chatId, deviceId: chat?.deviceId ?? host };
    },
  };
}
