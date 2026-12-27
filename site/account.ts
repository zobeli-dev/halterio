// Sign-in for halterio.com: the same Halterio account the app signs in to for sync (WorkOS
// AuthKit), and its workspace.
//
// The browser never holds a token. The OAuth callback lands here, the edge exchanges the
// code (it holds the WorkOS API key), and the tokens live in one encrypted, HttpOnly
// cookie. Every account call goes through this server, which refreshes the access token
// when it is about to expire.
//
//   GET  /auth/sign-in?next=/account   → WorkOS AuthKit (`for=delete`: delete-account.ts)
//   GET  /auth/callback                → exchange, pick the workspace, → next
//   POST /auth/sign-out                → clear the cookie, → /
//   GET  /api/account                  who is signed in and their workspace
//   POST /api/workspace                {organizationId} | {name}: choose or create one
//
// Env:
//   SESSION_SECRET    encrypts the session cookie (32+ random bytes). Unset ⇒ sign-in is off
//   ACCOUNT_EDGE      the edge for sign-in (default: EDGE)
//   WORKOS_CLIENT_ID  the AuthKit client of that edge's WorkOS environment
//   WORKOS_API_BASE   AuthKit's origin (default https://api.workos.com; tests use a fake)
//   SITE_URL          this site's public origin (default https://halterio.com)

import { handleDeleteAccount, keepConfirmation } from "./delete-account";

export interface AccountConfig {
  readonly edge: string;
  readonly clientId: string;
  readonly workosBase: string;
  readonly siteUrl: string;
  readonly secret: string | undefined;
}

export const accountConfig = (env: Record<string, string | undefined>, port: number): AccountConfig => {
  const trim = (v: string | undefined) => (v ?? "").trim().replace(/\/+$/, "");
  const dev = env.NODE_ENV === "development";
  return {
    edge: trim(env.ACCOUNT_EDGE) || trim(env.EDGE) || "https://api.halterio.com",
    clientId: (env.WORKOS_CLIENT_ID ?? "").trim() || "client_01M5VYEARPK8GTADHY01FMACQX",
    workosBase: trim(env.WORKOS_API_BASE) || "https://api.workos.com",
    siteUrl: trim(env.SITE_URL) || (dev ? `http://localhost:${port}` : "https://halterio.com"),
    secret: env.SESSION_SECRET?.trim() || undefined,
  };
};

// ---------- session cookie ----------

export interface Session {
  readonly user: { readonly id: string; readonly email: string; readonly name?: string };
  readonly org?: { readonly id: string; readonly name: string };
  readonly accessToken: string;
  readonly refreshToken: string;
  /** When the person signed in (ms); the session ends SESSION_DAYS later. */
  readonly signedInAt: number;
}

interface PendingSignIn {
  readonly state: string;
  /** PKCE: only the browser that started the sign-in can finish it with its code. */
  readonly verifier: string;
  readonly next: string;
  readonly at: number;
  /** Made to delete this person's account: its code goes there unspent (delete-account.ts). */
  readonly deleting?: string;
}

const SESSION_DAYS = 30;
const PENDING_MS = 10 * 60_000;
const enc = new TextEncoder();
const dec = new TextDecoder();

const b64url = (bytes: Uint8Array): string => Buffer.from(bytes).toString("base64url");
const unb64url = (text: string): Uint8Array => new Uint8Array(Buffer.from(text, "base64url"));
const randomId = (bytes: number): string => b64url(crypto.getRandomValues(new Uint8Array(bytes)));

/** The PKCE `code_challenge` (RFC 7636, S256) that goes with `verifier`. */
const pkceChallenge = async (verifier: string): Promise<string> => b64url(new Uint8Array(await crypto.subtle.digest("SHA-256", enc.encode(verifier))));

const keys = new Map<string, Promise<CryptoKey>>();
const keyFor = (secret: string, purpose: string): Promise<CryptoKey> => {
  const id = `${purpose}:${secret}`;
  let key = keys.get(id);
  if (!key) {
    key = crypto.subtle
      .digest("SHA-256", enc.encode(`halterio-site/${purpose}/${secret}`))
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

export const cookieNames = (config: AccountConfig) => {
  // __Host- needs Secure, which plain-http localhost can't set.
  const secure = config.siteUrl.startsWith("https://");
  return {
    secure,
    session: secure ? "__Host-halterio_session" : "halterio_session",
    pending: secure ? "__Host-halterio_signin" : "halterio_signin",
    confirmed: secure ? "__Host-halterio_delete" : "halterio_delete",
  };
};

export const readCookie = (request: Request, name: string): string | undefined => {
  for (const part of (request.headers.get("cookie") ?? "").split(";")) {
    const eq = part.indexOf("=");
    if (eq > 0 && part.slice(0, eq).trim() === name) return part.slice(eq + 1).trim();
  }
  return undefined;
};

export const setCookie = (config: AccountConfig, name: string, value: string, maxAgeS: number): string =>
  `${name}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${maxAgeS}${cookieNames(config).secure ? "; Secure" : ""}`;

export const clearCookie = (config: AccountConfig, name: string): string => setCookie(config, name, "", 0);

const readSession = async (config: AccountConfig, request: Request): Promise<Session | undefined> => {
  if (!config.secret) return undefined;
  const session = await unseal<Session>(config.secret, "session", readCookie(request, cookieNames(config).session));
  if (!session || Date.now() - session.signedInAt > SESSION_DAYS * 86_400_000) return undefined;
  return session;
};

/** The session, plus a readable hint (no secret in it) so the site's pages can say
 * "Account" instead of "Sign in" without asking the server. */
const HINT = "halterio_account";

const sessionCookies = async (config: AccountConfig, session: Session): Promise<string[]> => {
  const left = Math.max(0, Math.floor((session.signedInAt + SESSION_DAYS * 86_400_000 - Date.now()) / 1000));
  return [
    setCookie(config, cookieNames(config).session, await seal(config.secret!, "session", session), left),
    setCookie(config, HINT, "1", left).replace("; HttpOnly", ""),
  ];
};

export const clearSession = (config: AccountConfig): string[] => [
  clearCookie(config, cookieNames(config).session),
  clearCookie(config, cookieNames(config).confirmed),
  clearCookie(config, HINT).replace("; HttpOnly", ""),
];

// ---------- the edge ----------

export class EdgeError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    /** All that the edge said. */
    readonly body: Record<string, unknown> = {},
  ) {
    super(message);
  }
}

export const edgeCall = async <T>(config: AccountConfig, method: string, path: string, opts: { token?: string; body?: unknown; timeoutMs?: number } = {}): Promise<T> => {
  let response: Response;
  try {
    response = await fetch(`${config.edge}${path}`, {
      method,
      headers: {
        ...(opts.token ? { authorization: `Bearer ${opts.token}` } : {}),
        ...(opts.body !== undefined ? { "content-type": "application/json" } : {}),
      },
      body: opts.body !== undefined ? JSON.stringify(opts.body) : undefined,
      signal: AbortSignal.timeout(opts.timeoutMs ?? 15_000),
    });
  } catch (err) {
    console.error(`edge ${method} ${path}: ${err}`);
    throw new EdgeError(502, "unreachable", "Halterio's servers can't be reached. Try again in a minute.");
  }
  const text = await response.text();
  let parsed: unknown;
  try {
    parsed = text ? JSON.parse(text) : {};
  } catch {
    parsed = {};
  }
  if (!response.ok) {
    const body = (parsed ?? {}) as Record<string, unknown>;
    const code = typeof body.error === "string" ? body.error : "error";
    const message = typeof body.message === "string" ? body.message : typeof body.error === "string" ? body.error : `The server answered ${response.status}.`;
    throw new EdgeError(response.status, code, message, body);
  }
  return parsed as T;
};

interface Tokens {
  readonly accessToken: string;
  readonly refreshToken: string;
}

interface Org {
  readonly organizationId: string;
  readonly name: string;
}

/** The `exp` and `org_id` claims of an access token (read, not verified: the edge verifies it). */
const claims = (token: string): { exp?: number; org_id?: string } => {
  try {
    return JSON.parse(dec.decode(unb64url(token.split(".")[1] ?? ""))) as { exp?: number; org_id?: string };
  } catch {
    return {};
  }
};

/** An access token scoped to `orgId`, through one refresh. */
const scopedTokens = async (config: AccountConfig, refreshToken: string, orgId: string): Promise<Tokens> => {
  const tokens = await edgeCall<Tokens>(config, "POST", "/auth/refresh", { body: { refreshToken, organizationId: orgId } });
  if (claims(tokens.accessToken).org_id !== orgId) throw new EdgeError(403, "not_a_member", "You're not a member of that workspace any more.");
  return tokens;
};

/** The session with an access token good for at least another minute. */
const fresh = async (config: AccountConfig, session: Session): Promise<{ session: Session; changed: boolean }> => {
  const exp = claims(session.accessToken).exp;
  if (exp !== undefined && exp * 1000 - Date.now() > 60_000) return { session, changed: false };
  const tokens = session.org
    ? await scopedTokens(config, session.refreshToken, session.org.id)
    : await edgeCall<Tokens>(config, "POST", "/auth/refresh", { body: { refreshToken: session.refreshToken } });
  return { session: { ...session, ...tokens }, changed: true };
};

// ---------- responses ----------

const SECURITY = { "cache-control": "no-store", "x-content-type-options": "nosniff", "referrer-policy": "strict-origin-when-cross-origin" };

export const json = (value: unknown, status = 200, cookies: string[] = []): Response => {
  const headers = new Headers({ "content-type": "application/json; charset=utf-8", ...SECURITY });
  for (const c of cookies) headers.append("set-cookie", c);
  return new Response(JSON.stringify(value), { status, headers });
};

const redirect = (location: string, cookies: string[] = [], status = 303): Response => {
  const headers = new Headers({ location, ...SECURITY });
  for (const c of cookies) headers.append("set-cookie", c);
  return new Response(null, { status, headers });
};

export const errorJson = (err: unknown, cookies: string[] = []): Response => {
  if (err instanceof EdgeError) {
    const status = err.status >= 500 ? 502 : err.status;
    return json({ error: err.code, message: err.message }, status, cookies);
  }
  console.error(`account: ${err}`);
  return json({ error: "error", message: "Something went wrong. Try again." }, 500, cookies);
};

/** Only same-site pages may post here (the cookie is SameSite=Lax as well). */
const sameOrigin = (config: AccountConfig, request: Request): boolean => {
  const origin = request.headers.get("origin");
  if (origin) return origin === config.siteUrl;
  return request.headers.get("sec-fetch-site") === "same-origin";
};

/** A path on this site to return to after sign-in: the account's pages and their query only. */
const safeNext = (value: string | null): string => {
  if (!value || !/^\/(delete-)?account(\?[\w=&%.-]*)?$/.test(value)) return "/account";
  return value;
};

export const readBody = async (request: Request, max = 2048): Promise<Record<string, unknown> | undefined> => {
  const text = await request.text();
  if (text.length > max) return undefined;
  try {
    const body = JSON.parse(text) as unknown;
    return typeof body === "object" && body !== null && !Array.isArray(body) ? (body as Record<string, unknown>) : undefined;
  } catch {
    return undefined;
  }
};

// ---------- routes ----------

/** Handle a sign-in or account route; undefined means it isn't one. */
export const handleAccount = async (request: Request, url: URL, config: AccountConfig): Promise<Response | undefined> => {
  const path = url.pathname;
  if (!path.startsWith("/auth/") && !path.startsWith("/api/")) return undefined;
  const names = cookieNames(config);

  if (!config.secret) {
    if (path === "/api/account" && request.method === "GET") return json({ signedIn: false, signInAvailable: false });
    if (path.startsWith("/auth/")) return redirect("/account?error=unavailable", [], 302);
    return json({ error: "unavailable", message: "Sign-in isn't set up on this server." }, 503);
  }
  const secret = config.secret;

  if (path === "/auth/sign-in" && request.method === "GET") {
    const toDelete = url.searchParams.get("for") === "delete";
    // Whoever the page showed. Nobody: they sign in, and see it first.
    const who = toDelete ? (await readSession(config, request))?.user : undefined;
    const pending: PendingSignIn = {
      state: randomId(24),
      verifier: randomId(32),
      next: toDelete ? "/delete-account" : safeNext(url.searchParams.get("next")),
      at: Date.now(),
      ...(who ? { deleting: who.id } : {}),
    };
    const authorize = new URL(`${config.workosBase}/user_management/authorize`);
    authorize.search = new URLSearchParams({
      response_type: "code",
      client_id: config.clientId,
      redirect_uri: `${config.siteUrl}/auth/callback`,
      provider: "authkit",
      state: pending.state,
      code_challenge: await pkceChallenge(pending.verifier),
      code_challenge_method: "S256",
      ...(url.searchParams.get("screen") === "sign-up" ? { screen_hint: "sign-up" } : {}),
      // Asks for the password or code again, however recent the last sign-in, but not for whom.
      ...(who ? { max_age: "0", login_hint: who.email } : {}),
    }).toString();
    return redirect(authorize.toString(), [setCookie(config, names.pending, await seal(secret, "pending", pending), PENDING_MS / 1000)], 302);
  }

  if (path === "/auth/callback" && request.method === "GET") {
    const pending = await unseal<PendingSignIn>(secret, "pending", readCookie(request, names.pending));
    const clear = clearCookie(config, names.pending);
    const code = url.searchParams.get("code");
    const state = url.searchParams.get("state");
    const failed = (error: string, cookies: string[]) => redirect(`${(pending?.next ?? "/account").split("?")[0]}?error=${error}`, cookies);
    if (!pending?.verifier || Date.now() - pending.at > PENDING_MS) return failed("expired", [clear]);
    // Another tab started a sign-in since, or this link isn't ours: the
    // sign-in that is under way goes on.
    if (!state || state !== pending.state) return failed("expired", []);
    if (!code || url.searchParams.get("error")) return failed("denied", [clear]);
    if (pending.deleting) return redirect("/delete-account?step=confirm", [clear, await keepConfirmation(config, secret, { code, verifier: pending.verifier, user: pending.deleting })]);
    try {
      const signedIn = await edgeCall<{ user: { id: string; email: string; firstName: string | null; lastName: string | null } } & Tokens>(
        config,
        "POST",
        "/auth/exchange",
        { body: { code, codeVerifier: pending.verifier } },
      );
      const name = [signedIn.user.firstName, signedIn.user.lastName].filter(Boolean).join(" ") || undefined;
      let session: Session = {
        user: { id: signedIn.user.id, email: signedIn.user.email, ...(name ? { name } : {}) },
        accessToken: signedIn.accessToken,
        refreshToken: signedIn.refreshToken,
        signedInAt: Date.now(),
      };
      // One workspace: that's the one, as in the app. None or several: the page asks.
      const { orgs } = await edgeCall<{ orgs: Org[] }>(config, "GET", "/auth/orgs", { token: session.accessToken });
      if (orgs.length === 1) {
        const only = orgs[0]!;
        session = { ...session, ...(await scopedTokens(config, session.refreshToken, only.organizationId)), org: { id: only.organizationId, name: only.name } };
      }
      // One made to delete an account was for whoever was signed in before.
      return redirect(pending.next, [clear, clearCookie(config, names.confirmed), ...(await sessionCookies(config, session))]);
    } catch (err) {
      // Not the message: it is the sign-in service's, about somebody's sign-in.
      console.error(`sign-in failed: ${err instanceof EdgeError ? `HTTP ${err.status}` : err instanceof Error ? err.name : "unknown"}`);
      return failed("signin", [clear]);
    }
  }

  if (path === "/auth/sign-out" && request.method === "POST") {
    if (!sameOrigin(config, request)) return json({ error: "forbidden", message: "Cross-site request." }, 403);
    return redirect("/", clearSession(config));
  }

  const deletion = await handleDeleteAccount(request, path, config, secret, {
    sameOrigin: () => sameOrigin(config, request),
    session: async () => {
      const stored = await readSession(config, request);
      if (!stored) return undefined;
      const { session, changed } = await fresh(config, stored);
      return { session, cookies: changed ? await sessionCookies(config, session) : [] };
    },
  });
  if (deletion) return deletion;

  if (path !== "/api/account" && path !== "/api/workspace") return json({ error: "not_found", message: "Not found." }, 404);
  if (path === "/api/account" ? request.method !== "GET" : request.method !== "POST") {
    return json({ error: "method_not_allowed", message: "Method not allowed." }, 405);
  }
  if (request.method === "POST" && !sameOrigin(config, request)) return json({ error: "forbidden", message: "Cross-site request." }, 403);

  const stored = await readSession(config, request);
  if (!stored) {
    return path === "/api/account"
      ? json({ signedIn: false, signInAvailable: true })
      : json({ error: "signed_out", message: "Sign in first." }, 401);
  }

  let session = stored;
  const cookies: string[] = [];
  try {
    const refreshed = await fresh(config, session);
    session = refreshed.session;
    if (refreshed.changed) cookies.push(...(await sessionCookies(config, session)));
  } catch (err) {
    // The refresh token was revoked or rotated away: sign in again.
    if (err instanceof EdgeError && err.status < 500) {
      const out = clearSession(config);
      return path === "/api/account" ? json({ signedIn: false, signInAvailable: true, expired: true }, 200, out) : json({ error: "signed_out", message: "Your session ended. Sign in again." }, 401, out);
    }
    return errorJson(err);
  }

  try {
    if (path === "/api/account") {
      const me = { signedIn: true, user: session.user };
      if (!session.org) {
        const { orgs } = await edgeCall<{ orgs: Org[] }>(config, "GET", "/auth/orgs", { token: session.accessToken });
        return json({ ...me, org: null, orgs: orgs.map((o) => ({ id: o.organizationId, name: o.name })) }, 200, cookies);
      }
      return json({ ...me, org: session.org }, 200, cookies);
    }

    const body = await readBody(request);
    if (!body) return json({ error: "bad_request", message: "Expected a JSON object." }, 400, cookies);

    let org: { id: string; name: string };
    if (typeof body.organizationId === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(body.organizationId)) {
      const { orgs } = await edgeCall<{ orgs: Org[] }>(config, "GET", "/auth/orgs", { token: session.accessToken });
      const found = orgs.find((o) => o.organizationId === body.organizationId);
      if (!found) return json({ error: "not_a_member", message: "You're not a member of that workspace." }, 403, cookies);
      org = { id: found.organizationId, name: found.name };
    } else if (typeof body.name === "string" && body.name.trim().length >= 1 && body.name.trim().length <= 80) {
      const name = body.name.trim();
      const created = await edgeCall<{ organizationId: string }>(config, "POST", "/auth/orgs", { token: session.accessToken, body: { name } });
      org = { id: created.organizationId, name };
    } else {
      return json({ error: "bad_request", message: "Pick a workspace, or name a new one (1–80 characters)." }, 400, cookies);
    }
    session = { ...session, ...(await scopedTokens(config, session.refreshToken, org.id)), org };
    return json({ org }, 200, await sessionCookies(config, session));
  } catch (err) {
    return errorJson(err, cookies);
  }
};
