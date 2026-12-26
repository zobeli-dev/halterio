// The Servers surface's words and availability. Pure: tested in servers.test.ts.

import type { DevServer } from "../../../lib/backend/apis/servers";
import { formatTimeAgo } from "../../../lib/model/view";
import { hostOnline } from "../rules";
import { HIDDEN, type Availability, type SurfaceContext } from "../types";

/** A server's address on its computer. */
export const serverAddress = (server: DevServer): string => `localhost:${server.port}`;

/** A session's title by chat id; undefined when this browser doesn't know the session. */
export type TitleOf = (chatId: string) => string | undefined;

/** Who started a server: the open session (0), another one (1), an agent it can't place (2), nobody known (3). */
export function serverOwnerRank(server: DevServer, openChatId: string): number {
  if (server.chatId) return server.chatId === openChatId ? 0 : 1;
  return server.agent ? 2 : 3;
}

/** The rows' order, as the desktop's card: the open session's first, then other sessions', newest first. */
export function orderServers(servers: readonly DevServer[], openChatId: string): DevServer[] {
  return [...servers].sort(
    (a, b) => serverOwnerRank(a, openChatId) - serverOwnerRank(b, openChatId) || (b.startedAt ?? 0) - (a.startedAt ?? 0) || a.port - b.port,
  );
}

const MAX_TITLE = 32;
const shortTitle = (title: string): string => (title.length <= MAX_TITLE ? title : `${title.slice(0, MAX_TITLE - 1).trimEnd()}…`);

/** What a server is, beside its address: its framework ("Vite"), or for a generic name the command that runs it. */
export function serverKind(server: DevServer): string {
  const generic = server.name === "HTTP server" || server.name === "Node HTTP server";
  return generic && server.command ? server.command : server.name;
}

/** A row's second line, as the desktop's card: who started it and how long it has run ("This session · 5m ago"). */
export function serverDetail(server: DevServer, openChatId: string, titleOf: TitleOf, now: number): string {
  const parts: string[] = [];
  if (server.chatId) parts.push(server.chatId === openChatId ? "This session" : shortTitle(titleOf(server.chatId) ?? "Another session"));
  else parts.push(server.agent ? "Agent" : "Not from an agent");
  if (server.startedAt) {
    const ago = formatTimeAgo(server.startedAt, now);
    parts.push(ago === "now" ? "now" : `${ago} ago`);
  }
  return parts.join(" · ");
}

/** A session's surface: its computer finds the servers, so it must be online. Hidden on a computer. */
export function serversAvailability(context: SurfaceContext): Availability {
  if (context.kind !== "session") return HIDDEN;
  return hostOnline(context);
}
