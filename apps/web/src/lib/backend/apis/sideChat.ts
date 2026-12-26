// Side chat calls beyond `createSession` (backend.ts `SurfaceApis`, src/ui/surfaces/side-chat).
//
// The desktop starts a side chat two ways (crates/ui/src/shell/side_chats.rs): the surface
// picker's "Side chat" and the lanes card's "Fork session" fork the session through its
// latest completed response (`fork_chat`); the lanes card's "New side chat" starts an empty
// one (`create_child_chat`, which is `Backend.createSession` with `parentChatId` here).

/** The phrase in "Couldn’t start the side chat …". */
export const START_SIDE_CHAT = "start the side chat";

export interface ForkSideChatInput {
  /** The session to fork: the side chat copies its conversation. */
  sourceChatId: string;
  /** Where the copy lists. Default: under the source. */
  parentChatId?: string;
  /**
   * The new side chat's id. Mint it before the call and keep it: forking again with the
   * same id and parent answers with the side chat the first call made, so a retry after a
   * reload never makes a second one.
   */
  chatId: string;
}

export interface SideChatApi {
  /**
   * Fork a session into a side chat: a new chat under `parentChatId` with the source's
   * computer, folder, branch and agent settings and its conversation through its latest
   * completed response, and no turn running. Resolves once the side chat is in
   * `workspace`. Rejects with `rejected` ("Wait for a completed response before starting a
   * side chat") while the source has no completed response.
   * RPC: `ForkSideChat {chatId, sourceChatId, parentChatId}` on the source's computer
   * (`targetDeviceId` when it is reached through the home engine).
   */
  fork(input: ForkSideChatInput): Promise<{ chatId: string; deviceId: string }>;
}
