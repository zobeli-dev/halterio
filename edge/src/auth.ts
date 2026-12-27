/**
 * Edge auth: verify WorkOS AuthKit access-token JWTs (jose against the WorkOS
 * JWKS) before any DO forwarding or R2 access. WebSocket upgrades may carry
 * a single-use connection ticket as `?ticket=` (tickets.ts: the web app), or
 * the token itself as `?token=` (engines and phones, which can't always set
 * headers); every other request must use `Authorization: Bearer`, so a token
 * in a URL is refused wherever it isn't needed (E-02,
 * docs/security/account-remote-review.md).
 *
 * Workspace rooms (`ws/{orgId}`) authorize on the token's WorkOS organization
 * claim (`org_id`, present when the session was refreshed scoped to an org):
 * membership = claim equals the room's orgId.
 *
 * Runner JWTs (the Cloud device's bearer, runner-token.ts) are accepted
 * alongside WorkOS JWTs and come back as `kind: "runner"` with the device id
 * they were minted for; runner-policy.ts decides what a runner may not do.
 */
import { createRemoteJWKSet, jwtVerify, type JWTVerifyGetKey } from "jose";
import type { Env } from "./env";
import { json } from "./http";
import { claimsRunnerIssuer, parseDevRunnerBearer, verifyRunnerJwt, type RunnerScope } from "./runner-token";
import { accountsGo, namedSignIn, RUNNER_SIGN_IN, signInEnded } from "./ended-sessions";
import { TICKET_PARAM, verifyTicket } from "./tickets";

export interface Verified {
  readonly userId: string;
  readonly sessionId?: string;
  /** WorkOS `org_id` claim — the org the caller's session is scoped to. */
  readonly orgId?: string;
  /** `user` = a WorkOS session; `runner` = a Cloud device's runner JWT. */
  readonly kind: "user" | "runner";
  /** Runners only: the device the token was minted for (`dev` claim) —
   * a Cloud session device. */
  readonly deviceId?: string;
  /** Runners only: the account's logical Cloud device (`cld` claim). */
  readonly accountDeviceId?: string;
  /** Runners only (`scp`): `vault` = a Cloud computer's grant-only token;
   * `link` = a Cloud computer's directory-read and own-device-room token
   * (one-connection-model.md §8), whose `deviceId` is the computer's own;
   * `sandbox` = the same computer managing the Cloud sandboxes it hosts. */
  readonly scope?: RunnerScope;
}

/** Nobody could say whether the caller's sign-in has ended, and their account
 * may just have been deleted: not even a read is answered, since some of them
 * leave something behind (a room's first owner). */
export class SignInUnchecked extends Error {}

/** `answer`, or that the caller should try again ([`SignInUnchecked`]). */
export const unlessUnchecked = (answer: Promise<Response>): Promise<Response> =>
  answer.catch((e: unknown) => {
    if (!(e instanceof SignInUnchecked)) throw e;
    return json({ error: "unavailable", message: "Halterio couldn’t check your sign-in just now. Try again." }, 503);
  });

const jwksCache = new Map<string, ReturnType<typeof createRemoteJWKSet>>();

const getJwks = (url: string) => {
  let jwks = jwksCache.get(url);
  if (!jwks) {
    jwks = createRemoteJWKSet(new URL(url));
    jwksCache.set(url, jwks);
  }
  return jwks;
};

/** Whether `request` asks to become a WebSocket. */
const isWebSocketUpgrade = (request: Request): boolean =>
  request.headers.get("upgrade")?.toLowerCase() === "websocket";

export const bearerFromRequest = (request: Request): string | undefined => {
  const header = request.headers.get("authorization");
  if (header?.toLowerCase().startsWith("bearer ")) return header.slice(7).trim();
  if (!isWebSocketUpgrade(request)) return undefined;
  const url = new URL(request.url);
  return url.searchParams.get("token") ?? undefined;
};

/** What WorkOS AuthKit signs access tokens with. Pinned so a key of another
 * type in the JWKS can never verify a token (E-09). */
export const WORKOS_JWT_ALGORITHMS: readonly string[] = ["RS256"];

/** Verify a WorkOS access token against `keys`; undefined when it doesn't. */
export const verifyWorkosJwt = async (
  token: string,
  keys: JWTVerifyGetKey,
  issuer: string
): Promise<Verified | undefined> => {
  try {
    const { payload } = await jwtVerify(token, keys, { issuer, algorithms: [...WORKOS_JWT_ALGORITHMS] });
    if (typeof payload.sub !== "string" || payload.sub.length === 0) return undefined;
    return {
      userId: payload.sub,
      sessionId: typeof payload.sid === "string" ? payload.sid : undefined,
      orgId: typeof payload.org_id === "string" ? payload.org_id : undefined,
      kind: "user"
    };
  } catch {
    return undefined;
  }
};

export const verifyToken = async (env: Env, token: string): Promise<Verified | undefined> => {
  if (!token) return undefined;
  // Runner JWTs are checked first and exclusively against our own key: a
  // token claiming our issuer never falls through to the WorkOS path (or to
  // dev mode's "the bearer is the user id").
  if (env.RUNNER_JWT_PUBLIC_KEY && claimsRunnerIssuer(token)) {
    const runner = await verifyRunnerJwt(env.RUNNER_JWT_PUBLIC_KEY, token, env.CLOUD_EDGE_URL);
    return runner && { ...runner, kind: "runner" };
  }
  if (env.AUTH_MODE === "dev") {
    // Dev mode mirrors the old apps/server: the bearer string IS the user id.
    // `userId@orgId` additionally carries a fake org claim so workspace-room
    // membership is exercisable locally (smoke tests), and
    // `runner:{userId}@{orgId}:{deviceId}` acts as that user's Cloud runner.
    if (token.startsWith("runner:")) {
      const runner = parseDevRunnerBearer(token);
      return runner && { ...runner, kind: "runner" };
    }
    // A `#sessionId` at the end names the sign-in (a WorkOS token's `sid`).
    const hash = token.lastIndexOf("#");
    const session = hash > 0 ? { sessionId: token.slice(hash + 1) } : {};
    const who = hash > 0 ? token.slice(0, hash) : token;
    const at = who.indexOf("@");
    if (at > 0) return { userId: who.slice(0, at), orgId: who.slice(at + 1), kind: "user", ...session };
    return { userId: who, kind: "user", ...session };
  }
  const issuer =
    env.WORKOS_ISSUER ?? `https://api.workos.com/user_management/${env.WORKOS_CLIENT_ID}`;
  const jwksUrl = env.WORKOS_JWKS_URL ?? `https://api.workos.com/sso/jwks/${env.WORKOS_CLIENT_ID}`;
  return verifyWorkosJwt(token, getJwks(jwksUrl), issuer);
};

/** `caller`, unless its sign-in has ended: the token of a removed device or a
 * signed-out app lives on for minutes, and gets nothing in them (E-04). A
 * machine has no sign-in to end, nor has a token that names none, but the
 * person's account can be deleted. Where that can be, one that can't be
 * checked throws. */
export const stillSignedIn = async (env: Env, caller: Verified | undefined): Promise<Verified | undefined> => {
  const signIn = caller && (namedSignIn(caller) ?? (accountsGo(env) ? RUNNER_SIGN_IN : undefined));
  if (!caller || signIn === undefined) return caller;
  const ended = await signInEnded(env, caller.userId, signIn);
  if (ended === undefined && accountsGo(env)) throw new SignInUnchecked();
  return ended ? undefined : caller;
};

export const authenticate = async (env: Env, request: Request): Promise<Verified | undefined> =>
  stillSignedIn(env, await callerOf(env, request));

const callerOf = async (env: Env, request: Request): Promise<Verified | undefined> => {
  // A ticket stands in for the bearer on an upgrade only, and is used up
  // here whether or not the rest of the request goes through.
  if (!request.headers.get("authorization") && isWebSocketUpgrade(request)) {
    const url = new URL(request.url);
    const ticket = url.searchParams.get(TICKET_PARAM);
    if (ticket !== null) return verifyTicket(env, ticket, url);
  }
  const token = bearerFromRequest(request);
  if (!token) return undefined;
  return verifyToken(env, token);
};
