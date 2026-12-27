/**
 * Connection tickets (E-02, docs/security/account-remote-review.md;
 * docs/design/one-connection-model.md §7): a WebSocket upgrade can carry a
 * single-use, short-lived `?ticket=` instead of the access token itself, so
 * the token never sits in a URL (proxy, browser and platform logs, history).
 *
 *   POST /ticket  {path}  (Authorization: Bearer)  → {ticket, expiresAt}
 *
 * - **Bound.** A ticket is the caller's user, org and session, for one path:
 *   `/device/{id}/ws` or `/registry/{the token's org}/ws`. Used on another
 *   path, it is refused (and burned).
 * - **Single use.** The upgrade consumes it; a second use is refused.
 * - **Short.** It expires [`TICKET_TTL_MS`] after it was issued.
 * - **Opaque.** `t1.{room}.{secret}`: `room` routes the upgrade to the
 *   Durable Object that holds the user's tickets (a hash of the user id, not
 *   the id), `secret` is 32 random bytes, kept only as its SHA-256.
 * - **User tokens only.** A runner bearer (a Cloud computer) keeps its own
 *   JWT; it can't mint tickets.
 *
 * Tickets live in a RegistryRoom instance named `tkt1/{room}` (the class the
 * device directory reuses too), reached only through the two internal paths
 * below, never a Worker route.
 *
 * `?token=` still works on upgrades for engines and phones that don't ask
 * for tickets yet.
 */
import type { Verified } from "./auth";
import type { Env } from "./env";
import { AUTH_USER_HEADER } from "./env";
import { json, readJsonBody } from "./http";

/** How long a ticket can wait for its upgrade. */
export const TICKET_TTL_MS = 30_000;
/** Unused tickets a user can hold at once (older ones are dropped first). */
export const MAX_OPEN_TICKETS = 64;
/** The query parameter an upgrade carries it in. */
export const TICKET_PARAM = "ticket";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const TICKET_RE = /^t1\.([0-9a-f]{32})\.([A-Za-z0-9_-]{43})$/;

/** What a ticket stands for. */
export interface TicketClaims {
  readonly userId: string;
  readonly orgId?: string;
  readonly sessionId?: string;
  /** The upgrade path it is good for, e.g. `/device/mac-1/ws`. */
  readonly path: string;
}

/** Whether `auth` may get a ticket for `path`: a device room's socket, or
 * the registry socket of the token's own org. */
export const ticketPathAllowed = (path: string, auth: Verified): boolean => {
  const parts = path.split("/");
  if (parts[0] !== "" || parts.length !== 4 || parts[3] !== "ws") return false;
  if (parts[1] === "device") return ID_RE.test(parts[2] ?? "");
  if (parts[1] === "registry") return auth.orgId !== undefined && parts[2] === auth.orgId && ID_RE.test(auth.orgId);
  return false;
};

const hex = (bytes: ArrayBuffer): string => [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");
const sha256 = async (text: string): Promise<string> => hex(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
const b64url = (bytes: Uint8Array): string => {
  let text = "";
  for (const b of bytes) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

/** The ticket room for a user: a hash of the id, so a ticket doesn't carry it. */
export const ticketRoomKey = async (userId: string): Promise<string> => (await sha256(`halterio-ticket-room-v1\n${userId}`)).slice(0, 32);
const roomName = (key: string): string => `tkt1/${key}`;
export const ticketRoomName = async (userId: string): Promise<string> => roomName(await ticketRoomKey(userId));

/** The subset of `SqlStorage` the store uses. */
export interface TicketSql {
  exec<T extends Record<string, SqlStorageValue>>(query: string, ...bindings: unknown[]): Iterable<T>;
}

/** One ticket room's tickets, in its SQLite. */
export class TicketStore {
  constructor(private readonly sql: TicketSql) {
    sql.exec("CREATE TABLE IF NOT EXISTS tickets (hash TEXT PRIMARY KEY, claims TEXT NOT NULL, expires_at INTEGER NOT NULL)");
  }

  /** Keep a ticket whose secret hashes to `hash` until `now + TICKET_TTL_MS`. */
  issue(hash: string, claims: TicketClaims, now: number): number {
    const expiresAt = now + TICKET_TTL_MS;
    this.sql.exec("DELETE FROM tickets WHERE expires_at <= ?", now);
    this.sql.exec("INSERT INTO tickets (hash, claims, expires_at) VALUES (?, ?, ?)", hash, JSON.stringify(claims), expiresAt);
    this.sql.exec(
      "DELETE FROM tickets WHERE hash NOT IN (SELECT hash FROM tickets ORDER BY expires_at DESC LIMIT ?)",
      MAX_OPEN_TICKETS
    );
    return expiresAt;
  }

  /** Take the ticket out, whatever happens next: a second use finds nothing.
   * Undefined when it is unknown, used or expired. */
  consume(hash: string, now: number): TicketClaims | undefined {
    const row = [...this.sql.exec<{ claims: string; expires_at: number }>("DELETE FROM tickets WHERE hash = ? RETURNING claims, expires_at", hash)][0];
    if (!row || row.expires_at <= now) return undefined;
    try {
      return JSON.parse(row.claims) as TicketClaims;
    } catch {
      return undefined;
    }
  }
}

/** The ticket room's two internal routes (RegistryRoom forwards here). */
export const ticketRoomRoute = async (sql: TicketSql, request: Request, url: URL): Promise<Response | undefined> => {
  if (request.method !== "POST") return undefined;
  if (url.pathname === "/tickets/issue") {
    const userId = request.headers.get(AUTH_USER_HEADER);
    const body = (await readJsonBody(request, 4096)) as { hash?: unknown; claims?: TicketClaims } | undefined;
    if (!userId || typeof body?.hash !== "string" || !body.claims || body.claims.userId !== userId) {
      return json({ error: "bad_request" }, 400);
    }
    const expiresAt = new TicketStore(sql).issue(body.hash, body.claims, Date.now());
    return json({ expiresAt });
  }
  if (url.pathname === "/tickets/consume") {
    const body = (await readJsonBody(request, 1024)) as { hash?: unknown } | undefined;
    if (typeof body?.hash !== "string") return json({ error: "bad_request" }, 400);
    const claims = new TicketStore(sql).consume(body.hash, Date.now());
    return claims ? json({ claims }) : json({ error: "invalid_ticket" }, 404);
  }
  return undefined;
};

/** `POST /ticket`: mint a ticket for the caller and one upgrade path. */
export const ticketRoute = async (request: Request, env: Env, auth: Verified, url: URL): Promise<Response | undefined> => {
  if (url.pathname !== "/ticket") return undefined;
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);
  if (auth.kind !== "user") return json({ error: "forbidden", message: "runner tokens cannot mint tickets" }, 403);
  const body = (await readJsonBody(request, 2048)) as { path?: unknown } | undefined;
  const path = typeof body?.path === "string" ? body.path : "";
  if (!ticketPathAllowed(path, auth)) return json({ error: "bad_request", message: "a ticket is for a device or registry socket" }, 400);
  const key = await ticketRoomKey(auth.userId);
  const secret = b64url(crypto.getRandomValues(new Uint8Array(32)));
  const claims: TicketClaims = {
    userId: auth.userId,
    ...(auth.orgId !== undefined ? { orgId: auth.orgId } : {}),
    ...(auth.sessionId !== undefined ? { sessionId: auth.sessionId } : {}),
    path
  };
  const ns = env.REGISTRY_ROOMS;
  const res = await ns.get(ns.idFromName(roomName(key))).fetch("https://registry/tickets/issue", {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: auth.userId, "content-type": "application/json" },
    body: JSON.stringify({ hash: await sha256(secret), claims })
  });
  if (!res.ok) return json({ error: "unavailable" }, 503);
  const { expiresAt } = (await res.json()) as { expiresAt: number };
  return json({ ticket: `t1.${key}.${secret}`, expiresAt });
};

/** The caller a WebSocket upgrade's `?ticket=` stands for, consuming it;
 * undefined for a ticket that is malformed, unknown, used, expired or for
 * another path. */
export const verifyTicket = async (env: Env, ticket: string, url: URL): Promise<Verified | undefined> => {
  const match = TICKET_RE.exec(ticket);
  if (!match) return undefined;
  const [, key, secret] = match as unknown as [string, string, string];
  const ns = env.REGISTRY_ROOMS;
  let res: Response;
  try {
    res = await ns.get(ns.idFromName(roomName(key))).fetch("https://registry/tickets/consume", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ hash: await sha256(secret) })
    });
  } catch {
    return undefined;
  }
  if (!res.ok) return undefined;
  const { claims } = (await res.json()) as { claims: TicketClaims };
  // The room is the user's: a ticket can't name another user's room and win.
  if ((await ticketRoomKey(claims.userId)) !== key) return undefined;
  if (claims.path !== url.pathname) return undefined;
  return {
    userId: claims.userId,
    ...(claims.orgId !== undefined ? { orgId: claims.orgId } : {}),
    ...(claims.sessionId !== undefined ? { sessionId: claims.sessionId } : {}),
    kind: "user"
  };
};
