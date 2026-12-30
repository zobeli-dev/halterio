// A session that went on as a new one on another computer (DAN-130,
// docs/design/continue-on-another-computer.md): what the two sessions say about each
// other. The browser shows the links; it can't start a continuation. Pure.

import type { Chat, ChatLink, ForkPart } from "./types";
import { agentName, chatTitle, UNKNOWN_DEVICE, type SessionView, type WorkspaceSnapshot } from "./view";

/** What a link to a session this browser doesn't have says instead of opening. */
export const UNKNOWN_SESSION = "That session isn’t in this app. It may be deleted, or its computer isn’t connected here.";

/**
 * Where `chat`'s work went on, for its line: what its row says, and only when nothing was
 * ever written there, the newest known session that continues it. Undefined once the
 * person dismissed it (`went_on`, crates/proto/src/chat_continuation.rs).
 */
export function wentOn(chat: Chat, known: readonly SessionView[]): ChatLink | undefined {
  const own = chat.continuedTo;
  if (own) return own.dismissedAt === undefined ? own : undefined;
  let newest: { session: SessionView; at: number } | undefined;
  for (const session of known) {
    const from = session.chat.continuedFrom;
    if (from?.chatId !== chat.id || session.id === chat.id) continue;
    if (!newest || from.at > newest.at || (from.at === newest.at && session.chat.createdAt >= newest.session.chat.createdAt)) newest = { session, at: from.at };
  }
  if (!newest) return undefined;
  const { session, at } = newest;
  return { chatId: session.id, deviceId: session.deviceId, deviceName: session.deviceName, title: session.chat.title ?? "", at };
}

/** One end of a continuation, as text. The names are another computer's own, so they are cut. */
export interface LinkCopy {
  title: string;
  computer: string;
  /** The session is in this app: the title is its current one, and a link. */
  known: boolean;
}

/** The session's own title and computer while it is here, else as they were then. */
export function linkCopy(ws: Pick<WorkspaceSnapshot, "byId">, link: { chatId: string; title: string; deviceName: string }): LinkCopy {
  const session = ws.byId.get(link.chatId);
  const live = session && session.deviceName !== UNKNOWN_DEVICE ? session.deviceName : undefined;
  return {
    title: clip(session?.title ?? chatTitle({ title: link.title }), 60),
    computer: clip(live ?? link.deviceName, 40) || "another computer",
    known: session !== undefined,
  };
}

/** The seam at the start of a continuation: its caption's computer, the original, and what the agent has. */
export function continuedSeam(ws: Pick<WorkspaceSnapshot, "byId">, part: ForkPart): LinkCopy & { note: string } {
  const origin = part.seam?.origin;
  const copy = linkCopy(ws, { chatId: part.sourceChatId, title: part.sourceTitle, deviceName: origin?.deviceName ?? "" });
  const harness = part.seam?.harness;
  const agent = harness && harness !== "mock" ? agentName(harness) : "The agent";
  const omitted = origin?.omitted ?? 0;
  const left = omitted <= 0 ? "" : omitted === 1 ? " 1 earlier message is only in the original." : ` ${omitted} earlier messages are only in the original.`;
  return { ...copy, note: `${agent}’s own session stays on ${copy.computer}. With your first message, it gets a summary and the messages above.${left}` };
}

function clip(text: string, max: number): string {
  const chars = [...text.split(/\s+/).filter(Boolean).join(" ")];
  return chars.length <= max ? chars.join("") : `${chars.slice(0, max - 1).join("").trimEnd()}…`;
}
