// Connection tickets (E-02, edge/src/tickets.ts): the access token stays out of
// WebSocket URLs. Before each upgrade the app asks the edge for a single-use ticket bound
// to its user, its workspace and that one socket path (`POST /ticket`, through the app
// server's proxy, which adds the bearer), and dials with `?ticket=`. A ticket lives 30 s
// and is gone once the edge has seen it.
//
// An edge from before tickets answers 404: then, and only then, the socket goes back to
// `?token=` for a while, as every client did before.

import { systemClock, type Clock } from "./clock";
import { encodeComponent } from "./ids";
import { APP_HEADER, type AccessToken } from "./token";

/** An edge without tickets is asked again after this long. */
const NO_TICKETS_RECHECK_MS = 10 * 60_000;

export class TicketError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "TicketError";
  }
}

export interface TicketSource {
  /** The query parameter that authorizes one upgrade of `path` (`/device/{id}/ws`, `/registry/{org}/ws`). */
  authParam(path: string, token: AccessToken): Promise<string>;
}

export interface TicketSourceOptions {
  fetch?: typeof fetch;
  clock?: Clock;
  /** `proxy` asks the app server (`/api/edge/ticket`); `direct` the edge itself with the bearer (the rig). */
  via: "proxy" | "direct";
}

/** The old way, for tests and for an edge without tickets. */
export const tokenParam = (token: AccessToken): string => `token=${encodeComponent(token.accessToken)}`;

export function createTicketSource(options: TicketSourceOptions): TicketSource {
  const clock = options.clock ?? systemClock;
  let noTicketsUntil = 0;
  return {
    async authParam(path, token) {
      if (clock.now() < noTicketsUntil) return tokenParam(token);
      const doFetch = options.fetch ?? globalThis.fetch.bind(globalThis);
      const body = JSON.stringify({ path });
      let response: Response;
      try {
        response =
          options.via === "proxy"
            ? await doFetch("/api/edge/ticket", { method: "POST", headers: { ...APP_HEADER, "content-type": "application/json" }, body, credentials: "same-origin", cache: "no-store" })
            : await doFetch(`${token.edgeHttp}/ticket`, { method: "POST", headers: { authorization: `Bearer ${token.accessToken}`, "content-type": "application/json" }, body });
      } catch (error) {
        throw new TicketError(`cannot reach the edge for a ticket: ${error instanceof Error ? error.message : String(error)}`);
      }
      if (response.status === 404) {
        noTicketsUntil = clock.now() + NO_TICKETS_RECHECK_MS;
        return tokenParam(token);
      }
      let parsed: unknown;
      try {
        parsed = await response.json();
      } catch {
        parsed = undefined;
      }
      const ticket = (parsed as { ticket?: unknown } | undefined)?.ticket;
      if (!response.ok || typeof ticket !== "string" || ticket === "") throw new TicketError(`the edge refused a ticket (HTTP ${response.status})`);
      return `ticket=${encodeComponent(ticket)}`;
    },
  };
}
