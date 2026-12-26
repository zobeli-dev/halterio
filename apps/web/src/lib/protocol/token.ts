// Where the access token comes from. In the app it is `GET /api/token` on the app server
// (apps/web/server/README.md): the token lives in page memory only, is refetched when it
// has under a minute left, and parallel callers share one request. In the test rig it is
// the dev bearer, fixed.

import { systemClock, type Clock } from "./clock";

export interface Identity {
  id: string;
  email: string;
  name?: string;
}

export interface AccessToken {
  accessToken: string;
  /** Epoch ms. */
  expiresAt: number;
  /** `https://…` */
  edgeHttp: string;
  /** `wss://…` */
  edgeWs: string;
  user: Identity;
  org: { id: string; name: string };
}

export type TokenErrorCode =
  /** 401: the session ended. Drop every socket and show sign-in. */
  | "signedOut"
  /** 409: signed in, no workspace chosen. */
  | "noWorkspace"
  /** The app server or the edge cannot be reached (fetch failed, 502). Retry with backoff. */
  | "network"
  /** 503 or anything else. */
  | "unavailable";

export class TokenError extends Error {
  readonly code: TokenErrorCode;
  constructor(code: TokenErrorCode, message: string) {
    super(message);
    this.name = "TokenError";
    this.code = code;
  }
}

export interface TokenSource {
  /** A token with at least `minTtlMs` left. One request in flight at a time. */
  get(): Promise<AccessToken>;
  /** The token in memory, if any, without fetching. */
  peek(): AccessToken | undefined;
  /** Forget the token: the next `get` fetches. After a refused dial, a workspace switch, sign-out. */
  invalidate(): void;
}

export interface TokenSourceOptions {
  fetch?: typeof fetch;
  clock?: Clock;
  /** Default `/api/token`. */
  url?: string;
  /** Refetch when the token has less than this left. Default 60 s. */
  minTtlMs?: number;
  /** A 401 arrived: the session is over. */
  onSignedOut?: (message: string) => void;
}

export const APP_HEADER = { "x-halterio-app": "1" } as const;

export function createTokenSource(options: TokenSourceOptions = {}): TokenSource {
  const clock = options.clock ?? systemClock;
  const url = options.url ?? "/api/token";
  const minTtl = options.minTtlMs ?? 60_000;
  let current: AccessToken | undefined;
  let inflight: Promise<AccessToken> | undefined;
  /** Bumped by `invalidate`, so a fetch that started before it does not become current. */
  let epoch = 0;

  const load = async (): Promise<AccessToken> => {
    const doFetch = options.fetch ?? globalThis.fetch;
    let response: Response;
    try {
      response = await doFetch(url, { headers: APP_HEADER, credentials: "same-origin", cache: "no-store" });
    } catch (error) {
      throw new TokenError("network", `failed to fetch the access token: ${error instanceof Error ? error.message : String(error)}`);
    }
    let body: unknown;
    try {
      body = await response.json();
    } catch {
      body = undefined;
    }
    const b = (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;
    if (!response.ok) {
      const message = typeof b.message === "string" ? b.message : `HTTP ${response.status}`;
      if (response.status === 401) {
        options.onSignedOut?.(message);
        throw new TokenError("signedOut", message);
      }
      if (response.status === 409) throw new TokenError("noWorkspace", message);
      if (response.status === 502 || response.status === 504) throw new TokenError("network", message);
      throw new TokenError("unavailable", message);
    }
    const token = parseAccessToken(b);
    if (!token) throw new TokenError("unavailable", "the app server answered without a token");
    return token;
  };

  return {
    get() {
      if (current && current.expiresAt - clock.now() >= minTtl) return Promise.resolve(current);
      if (inflight) return inflight;
      const mine = epoch;
      const request = load()
        .then((token) => {
          if (mine === epoch) current = token;
          return token;
        })
        .finally(() => {
          if (inflight === request) inflight = undefined;
        });
      inflight = request;
      return request;
    },
    peek: () => current,
    invalidate() {
      epoch++;
      current = undefined;
      inflight = undefined;
    },
  };
}

export function parseAccessToken(b: Record<string, unknown>): AccessToken | undefined {
  const user = b.user as Record<string, unknown> | undefined;
  const org = b.org as Record<string, unknown> | undefined;
  if (typeof b.accessToken !== "string" || b.accessToken === "") return undefined;
  if (typeof b.edgeWs !== "string" || typeof b.edgeHttp !== "string") return undefined;
  if (!user || typeof user.id !== "string" || !org || typeof org.id !== "string") return undefined;
  return {
    accessToken: b.accessToken,
    expiresAt: typeof b.expiresAt === "number" ? b.expiresAt : Number.MAX_SAFE_INTEGER,
    edgeHttp: b.edgeHttp.replace(/\/+$/, ""),
    edgeWs: b.edgeWs.replace(/\/+$/, ""),
    user: { id: user.id, email: typeof user.email === "string" ? user.email : "", ...(typeof user.name === "string" ? { name: user.name } : {}) },
    org: { id: org.id, name: typeof org.name === "string" ? org.name : "" },
  };
}

/** A fixed token: the test rig's dev bearer (`user@org`), which never expires. */
export function staticTokenSource(token: Omit<AccessToken, "expiresAt"> & { expiresAt?: number }): TokenSource {
  const value: AccessToken = { ...token, expiresAt: token.expiresAt ?? Number.MAX_SAFE_INTEGER };
  return { get: () => Promise.resolve(value), peek: () => value, invalidate: () => {} };
}
