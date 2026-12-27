/**
 * Ending a sign-in everywhere (E-04, M-04 and WB-5 in docs/security/).
 *
 * An access token is good until it expires (minutes) and a WebSocket is only
 * checked when it opens, so removing a device or signing out has to reach
 * three things:
 *
 * - **WorkOS**, so the refresh token (and any copy of it, or of the web app's
 *   cookie) is worth nothing: [`revokeSession`] in workos.ts. Until WorkOS
 *   has heard, `/auth/refresh` hands out nothing for an ended sign-in either.
 * - **Every request.** The device directory refuses an ended sign-in at once,
 *   and the Worker asks the directory about each caller's ([`signInEnded`]),
 *   at most once every [`SESSION_CHECK_MS`].
 * - **Open sockets.** Every room keeps the sign-in (`sid`) behind each socket
 *   and asks the directory about it when the socket says its first word and
 *   every [`SESSION_CHECK_MS`] while the room is in use ([`SessionWatch`]).
 *   The registry, device and preview rooms of the account are also told at
 *   once; a chat's room finds out at its next check.
 *
 * Who remembers: the user's directory room (`acct1/{userId}`,
 * account-devices.ts), in the two tables of [`SessionStore`]: which sign-ins
 * each device used, and which have ended. A device names itself, which can't
 * be checked and doesn't have to be: a sign-in is only ever noted for the
 * caller's own token, so the most a lie does is end the liar's sign-in too.
 */
import type { Verified } from "./auth";
import type { Env } from "./env";
import { AUTH_USER_HEADER, RUNNER_DEVICE_HEADER, SESSION_HEADER } from "./env";
import { json, readJsonBody } from "./http";

/** How long a room, or the Worker, trusts a sign-in it has asked about. */
export const SESSION_CHECK_MS = 60_000;
/** How often a busy room looks for sockets whose check is due. */
const SWEEP_MS = 15_000;
/** What a socket of an ended sign-in is closed with. */
export const SIGNED_OUT_CLOSE = 4401;

/** What a machine's token is asked about as, and a person's that names no
 * sign-in. It is no sign-in's name and is never kept as a device's: nothing
 * ends it but deleting the account, which ends every sign-in, whatever its
 * name (account-deletion.ts). */
export const RUNNER_SIGN_IN = "runner";

/** The name of `auth`'s own sign-in; none for a machine, or a token that
 * names none. */
export const namedSignIn = ({ kind, sessionId }: Verified): string | undefined => (kind !== "runner" && sessionId !== undefined && isSignIn(sessionId) ? sessionId : undefined);

/** Sign-ins kept per device, the newest first. */
export const MAX_SESSIONS_PER_DEVICE = 8;
/** An ended sign-in is remembered this long: far past any token of it. */
export const ENDED_RETAIN_MS = 90 * 24 * 3600_000;

const SID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const DEVICE_RE = /^[A-Za-z0-9_-]{1,128}$/;
const isSignIn = (sid: string): boolean => SID_RE.test(sid) && sid !== RUNNER_SIGN_IN;

/** The subset of `SqlStorage` the store uses. */
export interface SessionSql {
  exec<T extends Record<string, SqlStorageValue>>(query: string, ...bindings: unknown[]): Iterable<T>;
}

/** The directory room's memory of sign-ins. */
export class SessionStore {
  constructor(private readonly sql: SessionSql) {
    sql.exec("CREATE TABLE IF NOT EXISTS device_sessions (device_id TEXT NOT NULL, sid TEXT NOT NULL, seen_at INTEGER NOT NULL, PRIMARY KEY (device_id, sid))");
    sql.exec("CREATE TABLE IF NOT EXISTS ended_sessions (sid TEXT PRIMARY KEY, ended_at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0)");
  }

  /** `deviceId` is signed in as `sid`. */
  note(deviceId: string, sid: string, now: number): void {
    if (!DEVICE_RE.test(deviceId) || !isSignIn(sid)) return;
    this.sql.exec(
      "INSERT INTO device_sessions (device_id, sid, seen_at) VALUES (?, ?, ?) ON CONFLICT(device_id, sid) DO UPDATE SET seen_at = excluded.seen_at",
      deviceId,
      sid,
      now
    );
    this.sql.exec(
      "DELETE FROM device_sessions WHERE device_id = ? AND sid NOT IN (SELECT sid FROM device_sessions WHERE device_id = ? ORDER BY seen_at DESC LIMIT ?)",
      deviceId,
      deviceId,
      MAX_SESSIONS_PER_DEVICE
    );
  }

  /** Every sign-in some device used. */
  all(): string[] {
    return [...this.sql.exec<{ sid: string }>("SELECT DISTINCT sid FROM device_sessions")].map((r) => r.sid);
  }

  /** The sign-ins `deviceId` used. */
  sessionsOf(deviceId: string): string[] {
    return [...this.sql.exec<{ sid: string }>("SELECT sid FROM device_sessions WHERE device_id = ? ORDER BY seen_at DESC", deviceId)].map((r) => r.sid);
  }

  /** Mark `sids` ended; the ones that weren't already. */
  end(sids: readonly string[], now: number): string[] {
    const fresh = [...new Set(sids)].filter((sid) => isSignIn(sid) && !this.ended(sid));
    for (const sid of fresh) {
      this.sql.exec("INSERT INTO ended_sessions (sid, ended_at, told) VALUES (?, ?, 0)", sid, now);
      this.sql.exec("DELETE FROM device_sessions WHERE sid = ?", sid);
    }
    this.sql.exec("DELETE FROM ended_sessions WHERE ended_at < ? AND told = 1", now - ENDED_RETAIN_MS);
    return fresh;
  }

  ended(sid: string): boolean {
    return [...this.sql.exec("SELECT 1 AS one FROM ended_sessions WHERE sid = ?", sid)].length > 0;
  }

  /** Ended sign-ins WorkOS hasn't confirmed yet. */
  untold(): string[] {
    return [...this.sql.exec<{ sid: string }>("SELECT sid FROM ended_sessions WHERE told = 0 ORDER BY ended_at LIMIT 20")].map((r) => r.sid);
  }

  told(sid: string): void {
    this.sql.exec("UPDATE ended_sessions SET told = 1 WHERE sid = ?", sid);
  }
}

/** The sign-in behind a socket, kept in its attachment as `session`. */
export interface SocketSession {
  readonly user: string;
  readonly sid: string;
  /** The device it says it is, where the room knows (the registry). */
  readonly device?: string;
  /** When the directory was last asked; 0 = never. */
  readonly checkedAt: number;
  /** It ended: the socket is closing, and nothing it still says counts. */
  readonly ended?: boolean;
}

/** What a room is told is behind a socket ([`SESSION_HEADER`]). */
export const signInOf = (auth: Verified): string => namedSignIn(auth) ?? RUNNER_SIGN_IN;

/** `{session}` for a new socket's attachment. */
export const socketSession = (request: Request, device?: string): { session?: SocketSession } => {
  const user = request.headers.get(AUTH_USER_HEADER);
  const sid = request.headers.has(RUNNER_DEVICE_HEADER) ? RUNNER_SIGN_IN : request.headers.get(SESSION_HEADER);
  if (!user || !sid) return {};
  // A machine's isn't a sign-in the directory should note for its device:
  // removing that one would end every machine's.
  return { session: { user, sid, checkedAt: 0, ...(device && sid !== RUNNER_SIGN_IN ? { device } : {}) } };
};

/** Accounts can be deleted here. Only that ends a machine's token, or one that
 * names no sign-in: elsewhere there is nothing to ask about it. */
export const accountsGo = (env: Pick<Env, "ACCOUNT_DELETION">): boolean => env.ACCOUNT_DELETION === "on";

const directory = (env: Pick<Env, "REGISTRY_ROOMS">, userId: string) =>
  env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${userId}`));

const directoryPost = (env: Pick<Env, "REGISTRY_ROOMS">, userId: string, path: string, body: unknown): Promise<Response> =>
  directory(env, userId).fetch(`https://registry/account-devices/${path}`, {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
    body: JSON.stringify(body)
  });

/** Whether `session` has ended, telling the directory which device it is. */
const sessionEnded = async (env: Pick<Env, "REGISTRY_ROOMS">, session: SocketSession): Promise<boolean> => {
  const res = await directoryPost(env, session.user, "session", { sid: session.sid, ...(session.device ? { device: session.device } : {}) });
  if (!res.ok) throw new Error(`session check: HTTP ${res.status}`);
  return ((await res.json()) as { ended?: boolean }).ended === true;
};

/** What this isolate was last told about each sign-in; an ended one stays so. */
const asked = new Map<string, { readonly at: number; readonly ended: boolean }>();
const MAX_ASKED = 10_000;

const remember = (userId: string, sid: string, ended: boolean, at: number): void => {
  const key = `${userId}\n${sid}`;
  asked.delete(key);
  asked.set(key, { at, ended });
  if (asked.size > MAX_ASKED) asked.delete(asked.keys().next().value!);
};

/** Whether the caller's sign-in has ended. An answer counts for
 * [`SESSION_CHECK_MS`], unless `fresh` asks anew. Undefined: the directory is
 * out of reach. The sign-in then keeps the benefit of the doubt, as a
 * socket's does, except where accounts can be deleted (`SignInUnchecked` in
 * auth.ts). */
export const signInEnded = async (env: Pick<Env, "REGISTRY_ROOMS">, userId: string, sid: string, fresh = false, now = Date.now()): Promise<boolean | undefined> => {
  if (!SID_RE.test(sid)) return false;
  const known = asked.get(`${userId}\n${sid}`);
  if (known && (known.ended || (!fresh && now - known.at < SESSION_CHECK_MS))) return known.ended;
  for (let tries = 2; ; tries--) {
    try {
      const ended = await sessionEnded(env, { user: userId, sid, checkedAt: 0 });
      remember(userId, sid, ended, now);
      return ended;
    } catch (e) {
      // Once more at once: a room that has just moved or restarted.
      if (tries > 1) continue;
      console.warn("sign-in check failed", String(e));
      return undefined;
    }
  }
};

/** End `userId`'s sign-in `sid` (its own sign-out). */
export const endSession = async (env: Pick<Env, "REGISTRY_ROOMS">, userId: string, sid: string): Promise<boolean> => {
  const done = (await directoryPost(env, userId, "end-session", { sid })).ok;
  if (done) remember(userId, sid, true, Date.now());
  return done;
};

interface WithSession {
  session?: SocketSession;
}

/** A room's watch over the sign-ins behind its sockets. The room calls
 * [`joined`] for each new socket, [`active`] first thing for each message,
 * and [`checkDue`] for each request ([`route`] does, in the rooms the
 * directory can name). */
export class SessionWatch {
  private sweptAt = 0;

  constructor(
    private readonly ctx: DurableObjectState,
    private readonly env: Pick<Env, "REGISTRY_ROOMS" | "ACCOUNT_DELETION">
  ) {}

  /** A socket was accepted: it is asked about at the room's next message. */
  joined(): void {
    this.sweptAt = 0;
  }

  /** Whether `ws` may still speak. */
  active(ws: WebSocket, now = Date.now()): boolean {
    this.checkDue(now);
    return (ws.deserializeAttachment() as WithSession | null)?.session?.ended !== true;
  }

  /** Start the checks that are due, for every socket of the room: one that
   * only listens is found out by another's message, or by a row that comes in
   * over HTTP. */
  checkDue(now = Date.now()): void {
    if (now - this.sweptAt < SWEEP_MS) return;
    this.sweptAt = now;
    const due = new Map<string, SocketSession>();
    for (const ws of this.ctx.getWebSockets()) {
      const attachment = ws.deserializeAttachment() as WithSession | null;
      const session = attachment?.session;
      if (!session || session.ended || now - session.checkedAt < SESSION_CHECK_MS) continue;
      if (session.sid === RUNNER_SIGN_IN && !accountsGo(this.env)) continue;
      ws.serializeAttachment({ ...attachment, session: { ...session, checkedAt: now } });
      due.set(`${session.user}\n${session.sid}`, session);
    }
    for (const session of due.values()) this.ctx.waitUntil(this.check(session));
  }

  private async check(session: SocketSession): Promise<void> {
    try {
      if (await sessionEnded(this.env, session)) this.close([session.sid], session.user);
    } catch (e) {
      // The directory is out of reach: the sign-in keeps the benefit of the
      // doubt until the next check.
      console.warn("sign-in check failed", String(e));
    }
  }

  /** Close every socket of `user`'s `sids`: machines' of others have the same
   * one. */
  close(sids: readonly string[], user: string | null): number {
    let closed = 0;
    for (const ws of this.ctx.getWebSockets()) {
      const attachment = ws.deserializeAttachment() as WithSession | null;
      const session = attachment?.session;
      if (!session || session.ended || session.user !== user || !sids.includes(session.sid)) continue;
      ws.serializeAttachment({ ...attachment, session: { ...session, ended: true } });
      closed += 1;
      try {
        ws.close(SIGNED_OUT_CLOSE, "signed out");
      } catch {
        /* already gone */
      }
    }
    return closed;
  }

  /** `POST /sessions-ended {sids}`: the directory's word that sign-ins ended.
   * Internal: the Worker forwards only fixed paths, and never this one. */
  async route(request: Request, url: URL): Promise<Response | undefined> {
    this.checkDue();
    if (url.pathname !== SESSIONS_ENDED_PATH || request.method !== "POST") return undefined;
    const body = (await readJsonBody(request, 16_384)) as { sids?: unknown } | undefined;
    const sids = Array.isArray(body?.sids) ? body.sids.filter((sid): sid is string => typeof sid === "string") : [];
    return json({ closed: this.close(sids, request.headers.get(AUTH_USER_HEADER)) });
  }
}

const SESSIONS_ENDED_PATH = "/sessions-ended";

/** Tell the rooms that can be named from the directory: the user's registry
 * and preview rooms in each org, and each computer's device room. */
export const announceEnded = async (
  env: Pick<Env, "REGISTRY_ROOMS" | "PREVIEW_ROOMS" | "DEVICE_ROOMS">,
  userId: string,
  orgs: readonly string[],
  computers: readonly string[],
  sids: readonly string[]
): Promise<void> => {
  const tell = (ns: DurableObjectNamespace, name: string) =>
    ns.get(ns.idFromName(name)).fetch(`https://room${SESSIONS_ENDED_PATH}`, {
      method: "POST",
      headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
      body: JSON.stringify({ sids })
    });
  await Promise.allSettled([
    ...orgs.flatMap((org) => [tell(env.REGISTRY_ROOMS, `reg1/${org}/${userId}`), tell(env.PREVIEW_ROOMS, `preview1/${org}/${userId}`)]),
    ...computers.map((id) => tell(env.DEVICE_ROOMS, `d2/${id}`))
  ]);
};
