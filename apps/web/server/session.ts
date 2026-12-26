// Sealed cookies: the session, the pending sign-in and the last workspace.
// Adapted from site/account.ts; the key prefix differs so the website and the app can
// never read each other's cookies, even with one secret.

import type { Config } from "./config";

export interface SessionUser {
  readonly id: string;
  readonly email: string;
  readonly name?: string;
}

export interface SessionOrg {
  readonly id: string;
  readonly name: string;
}

export interface Session {
  /** 16 random bytes, base64url. The single-flight key. */
  readonly sid: string;
  /** 0 at sign-in, +1 on every token rotation. */
  readonly gen: number;
  readonly user: SessionUser;
  readonly org?: SessionOrg;
  readonly accessToken: string;
  readonly refreshToken: string;
  /** When the person signed in (ms); the session ends SESSION_DAYS later. */
  readonly signedInAt: number;
}

export interface PendingSignIn {
  readonly state: string;
  readonly next: string;
  readonly at: number;
  /** The PKCE verifier; only its challenge goes to WorkOS through the browser. */
  readonly verifier: string;
}

export interface LastOrg {
  readonly userId: string;
  readonly orgId: string;
}

export const SESSION_DAYS = 30;
export const PENDING_MS = 10 * 60_000;
const LAST_ORG_S = 365 * 86_400;
/** Browsers drop a cookie over 4,096 bytes (name, value and attributes). */
const COOKIE_WARN_BYTES = 3800;

const enc = new TextEncoder();
const dec = new TextDecoder();

export const b64url = (bytes: Uint8Array): string => Buffer.from(bytes).toString("base64url");
const unb64url = (text: string): Uint8Array<ArrayBuffer> => {
  const raw = Buffer.from(text, "base64url");
  const out = new Uint8Array(raw.length);
  out.set(raw);
  return out;
};
export const randomId = (bytes: number): string => b64url(crypto.getRandomValues(new Uint8Array(bytes)));

/** The PKCE `code_challenge` (RFC 7636, S256) that goes with `verifier`. */
export const pkceChallenge = async (verifier: string): Promise<string> => b64url(new Uint8Array(await crypto.subtle.digest("SHA-256", enc.encode(verifier))));

const keys = new Map<string, Promise<CryptoKey>>();
const keyFor = (secret: string, purpose: string): Promise<CryptoKey> => {
  const id = `${purpose}:${secret}`;
  let key = keys.get(id);
  if (!key) {
    key = crypto.subtle
      .digest("SHA-256", enc.encode(`halterio-app/${purpose}/${secret}`))
      .then((raw) => crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]));
    keys.set(id, key);
  }
  return key;
};

export const seal = async (secret: string, purpose: string, value: unknown): Promise<string> => {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, await keyFor(secret, purpose), enc.encode(JSON.stringify(value)));
  return `v1.${b64url(iv)}.${b64url(new Uint8Array(data))}`;
};

export const unseal = async <T>(secret: string, purpose: string, sealed: string | undefined): Promise<T | undefined> => {
  if (!sealed) return undefined;
  const [v, iv, data] = sealed.split(".");
  if (v !== "v1" || !iv || !data) return undefined;
  try {
    const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: unb64url(iv) }, await keyFor(secret, purpose), unb64url(data));
    return JSON.parse(dec.decode(plain)) as T;
  } catch {
    return undefined;
  }
};

export const cookieNames = (config: Config) => {
  // __Host- needs Secure, which plain-http localhost can't set.
  const secure = config.siteUrl.startsWith("https://");
  const prefix = secure ? "__Host-" : "";
  return { secure, session: `${prefix}halterio_app`, pending: `${prefix}halterio_app_signin`, lastOrg: `${prefix}halterio_app_org` };
};

export const readCookie = (request: Request, name: string): string | undefined => {
  for (const part of (request.headers.get("cookie") ?? "").split(";")) {
    const eq = part.indexOf("=");
    if (eq > 0 && part.slice(0, eq).trim() === name) return part.slice(eq + 1).trim();
  }
  return undefined;
};

export const setCookie = (config: Config, name: string, value: string, maxAgeS: number): string => {
  const cookie = `${name}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${maxAgeS}${cookieNames(config).secure ? "; Secure" : ""}`;
  if (cookie.length > COOKIE_WARN_BYTES) console.warn(`cookie ${name} is ${cookie.length} bytes; browsers drop cookies over 4096`);
  return cookie;
};

export const clearCookie = (config: Config, name: string): string => setCookie(config, name, "", 0);

const isSession = (v: Session | undefined): v is Session =>
  !!v &&
  typeof v.sid === "string" &&
  typeof v.gen === "number" &&
  typeof v.accessToken === "string" &&
  typeof v.refreshToken === "string" &&
  typeof v.signedInAt === "number" &&
  typeof v.user?.id === "string" &&
  typeof v.user?.email === "string";

export const sessionExpired = (session: Session): boolean => Date.now() - session.signedInAt > SESSION_DAYS * 86_400_000;

export const readSession = async (config: Config, request: Request): Promise<Session | undefined> => {
  if (!config.secret) return undefined;
  const session = await unseal<Session>(config.secret, "session", readCookie(request, cookieNames(config).session));
  if (!isSession(session) || sessionExpired(session)) return undefined;
  return session;
};

export const sessionCookie = async (config: Config, session: Session): Promise<string> => {
  const left = Math.max(0, Math.floor((session.signedInAt + SESSION_DAYS * 86_400_000 - Date.now()) / 1000));
  return setCookie(config, cookieNames(config).session, await seal(config.secret!, "session", session), left);
};

export const clearSessionCookie = (config: Config): string => clearCookie(config, cookieNames(config).session);

export const pendingCookie = async (config: Config, pending: PendingSignIn): Promise<string> =>
  setCookie(config, cookieNames(config).pending, await seal(config.secret!, "pending", pending), PENDING_MS / 1000);

export const readPending = async (config: Config, request: Request): Promise<PendingSignIn | undefined> => {
  const pending = await unseal<PendingSignIn>(config.secret!, "pending", readCookie(request, cookieNames(config).pending));
  if (!pending || typeof pending.state !== "string" || typeof pending.next !== "string" || typeof pending.at !== "number" || typeof pending.verifier !== "string") return undefined;
  return Date.now() - pending.at > PENDING_MS ? undefined : pending;
};

export const lastOrgCookie = async (config: Config, last: LastOrg): Promise<string> =>
  setCookie(config, cookieNames(config).lastOrg, await seal(config.secret!, "last-org", last), LAST_ORG_S);

export const readLastOrg = async (config: Config, request: Request): Promise<LastOrg | undefined> => {
  const last = await unseal<LastOrg>(config.secret!, "last-org", readCookie(request, cookieNames(config).lastOrg));
  return last && typeof last.userId === "string" && typeof last.orgId === "string" ? last : undefined;
};

/** A path on this site to return to after sign-in; anything else is `/`. */
export const safeNext = (value: string | null | undefined): string =>
  value && value.length <= 512 && /^\/(?![/\\])[A-Za-z0-9\-._~%!$&'()*+,;=:@/?]*$/.test(value) && !value.startsWith("/auth/") && !value.startsWith("/api/") ? value : "/";
