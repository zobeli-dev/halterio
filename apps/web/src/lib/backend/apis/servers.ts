// The Servers surface's calls (src/ui/surfaces/servers): the dev servers running in a
// session's project on its computer, as the desktop's session card lists them
// (crates/ui/src/shell/session_servers.rs).
//
// The session's computer finds them itself: the HTTP listeners its user runs whose working
// folder is in one of its projects (crates/preview/src/discovery.rs). A server listens on
// that computer's localhost, so the web app lists them and does not open them: a browser
// elsewhere would reach its own localhost.

import type { ReadableStore } from "../../store";
import type { Loadable } from "../backend";

/** The phrase in "Couldn’t …". */
export const LOAD_SERVERS = "load the session’s servers";

export interface DevServer {
  /** Stable across restarts of the same server (not its port or process). */
  id: string;
  /** Where it listens on its computer: `localhost:<port>`. */
  port: number;
  /** What it is: "Vite", "Next.js", "Node HTTP server", or the name it was given. */
  name: string;
  /** An agent (or anything Halterio runs) started it, rather than the person. */
  agent: boolean;
  /** The session whose agent started it, when its computer could tell (`chatId`). */
  chatId?: string;
  /** What runs it, without flags or values: "node wrangler dev", "test halterio_engine". */
  command?: string;
  /** When its process started, ms since the epoch. */
  startedAt?: number;
}

export interface ServersApi {
  /**
   * The session's dev servers, kept current while subscribed (a server shows within a few
   * seconds of starting and leaves when it stops). `idle` while the session's computer
   * can't be reached directly (offline, or only through another computer): the list is
   * found on that computer and not forwarded.
   * RPC: `WatchPreviews {chatId}` (stream) on the session's computer, over its own link.
   */
  watch(chatId: string): ReadableStore<Loadable<readonly DevServer[]>>;
}

/** The rows' order: agent-started first, then by port. */
export function sortServers(servers: readonly DevServer[]): DevServer[] {
  return [...servers].sort((a, b) => Number(b.agent) - Number(a.agent) || a.port - b.port);
}

/** One `WatchPreviews` snapshot's services as rows; anything malformed is skipped. */
export function parseServers(value: unknown): DevServer[] {
  const services = (value as { services?: unknown } | null)?.services;
  if (!Array.isArray(services)) return [];
  const out: DevServer[] = [];
  for (const s of services as Record<string, unknown>[]) {
    if (!s || typeof s !== "object") continue;
    const { id, port, name, halterioOwned, chatId, command, startedAt } = s;
    if (typeof id !== "string" || typeof port !== "number" || !Number.isInteger(port) || port <= 0 || port > 65535) continue;
    const server: DevServer = { id, port, name: typeof name === "string" && name.trim() ? name : "HTTP server", agent: halterioOwned === true };
    if (typeof chatId === "string" && chatId) server.chatId = chatId;
    if (typeof command === "string" && command.trim()) server.command = command;
    if (typeof startedAt === "number" && startedAt > 0) server.startedAt = startedAt;
    out.push(server);
  }
  return sortServers(out);
}
