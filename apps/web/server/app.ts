// The app server's request handler: sign-in, the session and token routes, the edge
// proxy, and the static app. README.md documents the HTTP contract.
//
//   GET  /healthz
//   GET  /auth/sign-in?next=          → WorkOS AuthKit (dev mode: signs in at once, or a form)
//   GET  /auth/callback               → exchange, pick the workspace, → next
//   POST /auth/sign-out               → clear the cookie
//   POST /auth/dev                    dev mode only: the sign-in form's target
//   GET  /api/session                 who is signed in
//   GET  /api/token                   the access token for the page's WebSockets
//   GET  /api/workspaces              the person's workspaces
//   POST /api/workspace               {organizationId} | {name}: choose or create one
//   ALL  /api/edge/*                  allowlisted edge routes, with the session's bearer

import { isSignInUrl, matchEdgeRoute, publishesBrowser } from "./allowlist";
import { ID, type Config } from "./config";
import { EdgeError, UNREACHABLE, claims, edgeCall, endSignIn, listOrgs, refreshTokens, scopedTokens, type Tokens } from "./edge";
import {
  clearCookie,
  clearSessionCookie,
  cookieNames,
  lastOrgCookie,
  pendingCookie,
  pkceChallenge,
  randomId,
  readLastOrg,
  readPending,
  readSession,
  safeNext,
  sessionCookie,
  type Session,
  type SessionOrg,
} from "./session";
import { SCREEN_SOURCES } from "./screen-hosts";
import { createStatic } from "./static";

export interface App {
  fetch(request: Request): Promise<Response>;
  /** The Content-Security-Policy of the app's pages. */
  readonly csp: string;
  /** Compress the build ahead of the first visitor. */
  warm(): Promise<void>;
}

/** A token handed out is good for at least this long. */
export const MIN_TTL_MS = 120_000;
const DEV_TOKEN_TTL_MS = 3_600_000;
const MAX_SESSIONS = 10_000;
/** The vault's MAX_BODY_BYTES. */
export const MAX_PROXY_BODY = 64 * 1024;
const PROXY_TIMEOUT_MS = 30_000;
const APP_HEADER = "x-halterio-app";

export const buildCsp = (config: Config): string =>
  [
    "default-src 'self'",
    "script-src 'self'",
    "style-src 'self'",
    "style-src-attr 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "font-src 'self'",
    // The edge has no CORS today; its http origin is listed so adding CORS needs no change here.
    `connect-src 'self' ${config.edgeHttp} ${config.edgeWs}`,
    // A Cloud computer's desktop and browser.
    `frame-src ${SCREEN_SOURCES.join(" ")}`,
    "worker-src 'self' blob:",
    "manifest-src 'self'",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join("; ");

interface Slot {
  /** `refresh` settles with the rotated session; `workspace` with whatever is newest. */
  readonly kind: "refresh" | "workspace";
  readonly promise: Promise<Session>;
}

export const createApp = (config: Config): App => {
  const names = cookieNames(config);
  const dev = config.authMode === "dev";
  const csp = buildCsp(config);

  const base: Record<string, string> = {
    "x-content-type-options": "nosniff",
    "x-frame-options": "DENY",
    "referrer-policy": "strict-origin-when-cross-origin",
    "permissions-policy": "camera=(), microphone=(), geolocation=(), payment=()",
    "cross-origin-opener-policy": "same-origin",
    "x-robots-tag": "noindex",
    ...(names.secure ? { "strict-transport-security": "max-age=31536000; includeSubDomains" } : {}),
  };
  const appHeaders = { ...base, "content-security-policy": csp };
  // JSON and redirects render nothing.
  const apiHeaders = { ...base, "cache-control": "no-store", "content-security-policy": "default-src 'none'; frame-ancestors 'none'" };
  const files = createStatic(config, { app: appHeaders, plain: appHeaders });

  // ---------- responses ----------

  const json = (value: unknown, status = 200, cookies: string[] = []): Response => {
    const headers = new Headers({ "content-type": "application/json; charset=utf-8", ...apiHeaders });
    for (const c of cookies) headers.append("set-cookie", c);
    return new Response(JSON.stringify(value), { status, headers });
  };
  const fail = (status: number, error: string, message: string, cookies: string[] = []): Response => json({ error, message }, status, cookies);
  const redirect = (location: string, cookies: string[] = [], status = 303): Response => {
    const headers = new Headers({ location, ...apiHeaders });
    for (const c of cookies) headers.append("set-cookie", c);
    return new Response(null, { status, headers });
  };
  const errorJson = (err: unknown, cookies: string[] = []): Response => {
    if (err instanceof EdgeError) return fail(err.status >= 500 ? 502 : err.status, err.code, err.message, cookies);
    console.error(`app server: ${err instanceof Error ? (err.stack ?? err.message) : err}`);
    return fail(500, "error", "Something went wrong. Try again.", cookies);
  };
  const FORBIDDEN = () => fail(403, "forbidden", "Cross-site request.");
  const NOT_FOUND = () => fail(404, "not_found", "Not found.");
  const METHOD = () => fail(405, "method_not_allowed", "Method not allowed.");
  const UNAVAILABLE = () => fail(503, "unavailable", "Sign-in isn’t set up on this server.");

  /** Only this site's pages may post here (the cookie is SameSite=Lax as well). */
  const sameOrigin = (request: Request): boolean => {
    const origin = request.headers.get("origin");
    if (origin) return origin === config.siteUrl;
    return request.headers.get("sec-fetch-site") === "same-origin";
  };

  // ---------- sessions in memory ----------

  /** sid → the newest session known, so a request with an older cookie never presents a spent refresh token. */
  const latest = new Map<string, Session>();
  /** sid → the refresh or workspace switch in progress. At most one per session. */
  const inflight = new Map<string, Slot>();
  /** Sessions that signed out or were revoked: their cookies are dead even if replayed. */
  const ended = new Set<string>();

  const remember = (session: Session): void => {
    latest.delete(session.sid);
    latest.set(session.sid, session);
    if (latest.size > MAX_SESSIONS) latest.delete(latest.keys().next().value!);
  };
  const end = (sid: string): void => {
    latest.delete(sid);
    ended.add(sid);
    if (ended.size > MAX_SESSIONS) ended.delete(ended.values().next().value!);
  };
  /** The newest session for a cookie: the cookie's own, unless a later rotation is known. */
  const newest = (cookie: Session): Session => {
    const known = latest.get(cookie.sid);
    if (known && known.gen > cookie.gen) return known;
    if (known !== cookie) remember(cookie);
    return cookie;
  };
  const ttlOk = (session: Session): boolean => {
    if (dev) return true;
    const exp = claims(session.accessToken).exp;
    return exp !== undefined && exp * 1000 - Date.now() > MIN_TTL_MS;
  };

  /** Tokens that arrived after their session signed out: end the sign-in they carry on. */
  const endLate = (tokens: Tokens): never => {
    void endSignIn(config, tokens.refreshToken).catch(() => undefined);
    throw new EdgeError(401, "signed_out", "Signed out.");
  };

  /** The newest session for this cookie, with a token good for MIN_TTL_MS. `changed` ⇒ re-set the cookie. */
  const freshSession = async (cookie: Session): Promise<{ session: Session; changed: boolean }> => {
    for (;;) {
      const current = newest(cookie);
      if (ttlOk(current)) return { session: current, changed: current !== cookie };
      const slot = inflight.get(current.sid);
      if (slot?.kind === "refresh") return { session: await slot.promise, changed: true };
      if (slot) {
        // A workspace switch is rotating the tokens: wait, then look again.
        await slot.promise.catch(() => undefined);
        continue;
      }
      const promise = (async () => {
        const tokens = current.org ? await scopedTokens(config, current.refreshToken, current.org.id) : await refreshTokens(config, current.refreshToken);
        // Signed out while this refresh was on the wire: end what it brought, set no cookie.
        if (ended.has(current.sid)) return endLate(tokens);
        const next: Session = { ...current, ...tokens, gen: current.gen + 1 };
        remember(next);
        return next;
      })().finally(() => inflight.delete(current.sid));
      inflight.set(current.sid, { kind: "refresh", promise });
      return { session: await promise, changed: true };
    }
  };

  /**
   * Scope the session to `org` through one refresh, in the session's single-flight slot
   * (it spends the refresh token too). Answers the session to store and whether the
   * token really is the org's.
   */
  const switchOrg = async (cookie: Session, org: SessionOrg): Promise<{ session: Session; member: boolean }> => {
    for (;;) {
      const slot = inflight.get(cookie.sid);
      if (!slot) break;
      await slot.promise.catch(() => undefined);
    }
    const current = newest(cookie);
    let member = true;
    const promise = (async () => {
      let tokens: Tokens;
      try {
        tokens = await edgeCall<Tokens>(config, "POST", "/auth/refresh", { body: { refreshToken: current.refreshToken, organizationId: org.id } });
      } catch (err) {
        // The edge answers 401 for a workspace the person isn't in; the session is as it was.
        if (err instanceof EdgeError && err.status < 500) {
          member = false;
          return current;
        }
        throw err;
      }
      if (typeof tokens.accessToken !== "string" || typeof tokens.refreshToken !== "string") throw new EdgeError(502, "unreachable", UNREACHABLE);
      if (ended.has(current.sid)) return endLate(tokens);
      // The refresh token rotated either way, so the new pair is kept even when the scope is wrong.
      member = claims(tokens.accessToken).org_id === org.id;
      const { org: _dropped, ...rest } = current;
      const next: Session = { ...rest, ...tokens, gen: current.gen + 1, ...(member ? { org } : {}) };
      remember(next);
      return next;
    })().finally(() => inflight.delete(current.sid));
    inflight.set(current.sid, { kind: "workspace", promise });
    return { session: await promise, member };
  };

  type Authed = { session: Session; cookies: string[] } | { response: Response };

  /** The stored session, alive: not expired, not signed out. */
  const storedSession = async (request: Request): Promise<{ session?: Session; cookies: string[] }> => {
    const session = await readSession(config, request);
    if (session && ended.has(session.sid)) return { cookies: [clearSessionCookie(config)] };
    return { session, cookies: [] };
  };

  /** A session with a fresh token, or the response that says why there is none. */
  const authed = async (request: Request, stored?: Session): Promise<Authed> => {
    let cookie = stored;
    if (!cookie) {
      const read = await storedSession(request);
      if (!read.session) return { response: fail(401, "signed_out", "Sign in first.", read.cookies) };
      cookie = read.session;
    }
    try {
      const { session, changed } = await freshSession(cookie);
      return { session, cookies: changed ? [await sessionCookie(config, session)] : [] };
    } catch (err) {
      // The refresh token was revoked or rotated away: sign in again.
      if (err instanceof EdgeError && err.status < 500) {
        end(cookie.sid);
        return { response: fail(401, "signed_out", "Your session ended. Sign in again.", [clearSessionCookie(config)]) };
      }
      return { response: errorJson(err) };
    }
  };

  const publicConfig = { edgeHttp: config.edgeHttp, edgeWs: config.edgeWs, authMode: config.authMode };

  // ---------- /auth ----------

  const devSession = (user: string, org: string): Session => ({
    sid: randomId(16),
    gen: 0,
    user: { id: user, email: `${user}@dev.local` },
    org: { id: org, name: "Dev" },
    accessToken: `${user}@${org}`,
    refreshToken: "",
    signedInAt: Date.now(),
  });

  const esc = (text: string): string => text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

  /** Dev mode's sign-in form. No script and no style element, so it runs under the app's CSP. */
  const devForm = (next: string, problem?: string, status = 200): Response => {
    const field = "display:block;width:100%;box-sizing:border-box;margin:6px 0 16px;padding:8px 10px;font:inherit";
    const html = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>Sign in · Halterio (dev)</title>
</head>
<body style="font:15px/1.5 system-ui,sans-serif;max-width:340px;margin:18vh auto;padding:0 20px">
<h1 style="font-size:20px;font-weight:600;margin:0 0 4px">Sign in</h1>
<p style="margin:0 0 20px;opacity:.7">Dev mode: any user and workspace of the local edge.</p>
${problem ? `<p role="alert" style="margin:0 0 16px">${esc(problem)}</p>` : ""}
<form method="post" action="/auth/dev">
<input type="hidden" name="next" value="${esc(next)}">
<label for="user">User</label>
<input id="user" name="user" value="dev-user" required pattern="[A-Za-z0-9_\\-]{1,128}" autocomplete="off" autofocus style="${field}">
<label for="org">Workspace</label>
<input id="org" name="org" value="dev-org" required pattern="[A-Za-z0-9_\\-]{1,128}" autocomplete="off" style="${field}">
<button type="submit" style="font:inherit;padding:8px 16px">Sign in</button>
</form>
</body>
</html>
`;
    return new Response(html, { status, headers: { ...appHeaders, "content-type": "text/html; charset=utf-8", "cache-control": "no-store" } });
  };

  const signInAs = async (session: Session, next: string, extra: string[] = []): Promise<Response> => {
    remember(session);
    return redirect(next, [...extra, await sessionCookie(config, session)]);
  };

  const handleAuth = async (request: Request, url: URL): Promise<Response> => {
    const path = url.pathname;
    const method = request.method;
    const expect = path === "/auth/sign-in" || path === "/auth/callback" ? "GET" : path === "/auth/sign-out" || (path === "/auth/dev" && dev) ? "POST" : undefined;
    if (!expect) return NOT_FOUND();
    if (method !== expect) return METHOD();

    if (path === "/auth/sign-out") {
      if (!sameOrigin(request)) return FORBIDDEN();
      const session = await readSession(config, request);
      if (session && !ended.has(session.sid)) {
        const rotating = inflight.get(session.sid);
        const last = newest(session);
        end(session.sid);
        // Make copies of the cookie useless too (WB-5): end the sign-in itself, here and at
        // WorkOS. A refresh already on the wire spends the refresh token, so what it brings
        // back is what ends it (`endLate`).
        if (!rotating && last.refreshToken) void endSignIn(config, last.refreshToken).catch(() => undefined);
      }
      const cookies = [clearSessionCookie(config)];
      // A fetch gets a plain answer; a form post goes home.
      if (request.headers.get(APP_HEADER) === "1") return new Response(null, { status: 204, headers: withCookies(apiHeaders, cookies) });
      return redirect("/", cookies);
    }

    if (!config.secret) return redirect("/?error=unavailable", [], 302);

    if (path === "/auth/sign-in") {
      const next = safeNext(url.searchParams.get("next"));
      if (dev) return config.devBearer ? signInAs(devSession(config.devBearer.user, config.devBearer.org), next) : devForm(next);
      const pending = { state: randomId(24), next, at: Date.now(), verifier: randomId(32) };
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
      }).toString();
      return redirect(authorize.toString(), [await pendingCookie(config, pending)], 302);
    }

    if (path === "/auth/dev") {
      if (!sameOrigin(request)) return FORBIDDEN();
      const form = new URLSearchParams((await readCapped(request, 2048)) ?? "");
      const next = safeNext(form.get("next"));
      const user = (form.get("user") ?? "").trim();
      const org = (form.get("org") ?? "").trim();
      if (!ID.test(user) || !ID.test(org)) return devForm(next, "Use letters, digits, “-” and “_” only.", 400);
      return signInAs(devSession(user, org), next);
    }

    // /auth/callback
    const clear = clearCookie(config, names.pending);
    if (dev) return redirect("/", [clear]);
    const pending = await readPending(config, request);
    const state = url.searchParams.get("state");
    if (!pending || !state || state !== pending.state) return redirect("/?error=expired", [clear]);
    const code = url.searchParams.get("code");
    if (!code || url.searchParams.get("error")) return redirect("/?error=denied", [clear]);
    try {
      const signedIn = await edgeCall<{ user: { id: string; email: string; firstName: string | null; lastName: string | null } } & Tokens>(config, "POST", "/auth/exchange", { body: { code, codeVerifier: pending.verifier } });
      if (typeof signedIn.user?.id !== "string" || typeof signedIn.user?.email !== "string" || typeof signedIn.accessToken !== "string" || typeof signedIn.refreshToken !== "string") {
        throw new Error("the exchange answered without a user or tokens");
      }
      const name = [signedIn.user.firstName, signedIn.user.lastName].filter(Boolean).join(" ") || undefined;
      let session: Session = {
        sid: randomId(16),
        gen: 0,
        user: { id: signedIn.user.id, email: signedIn.user.email, ...(name ? { name } : {}) },
        accessToken: signedIn.accessToken,
        refreshToken: signedIn.refreshToken,
        signedInAt: Date.now(),
      };
      // One workspace: that's the one, as in the desktop app. Several: the one picked last
      // time in this browser. Otherwise the app asks.
      const orgs = await listOrgs(config, session.accessToken);
      const last = orgs.length > 1 ? await readLastOrg(config, request) : undefined;
      const pick = orgs.length === 1 ? orgs[0] : orgs.find((o) => last?.userId === session.user.id && o.organizationId === last.orgId);
      if (pick) {
        session = { ...session, ...(await scopedTokens(config, session.refreshToken, pick.organizationId)), org: { id: pick.organizationId, name: pick.name } };
      }
      return await signInAs(session, pending.next, [clear]);
    } catch (err) {
      console.error(`sign-in failed: ${err instanceof Error ? err.message : err}`);
      return redirect("/?error=signin", [clear]);
    }
  };

  // ---------- /api ----------

  const API_METHODS: Record<string, string> = { "/api/session": "GET", "/api/token": "GET", "/api/workspaces": "GET", "/api/workspace": "POST" };

  const handleApi = async (request: Request, url: URL): Promise<Response> => {
    const path = url.pathname;
    const proxied = path.startsWith("/api/edge/");
    if (!proxied) {
      const expect = API_METHODS[path];
      if (!expect) return NOT_FOUND();
      if (request.method !== expect) return METHOD();
    }
    // A custom header can't be sent cross-site without a preflight, and none is answered.
    if (request.headers.get(APP_HEADER) !== "1") return FORBIDDEN();
    if (request.method !== "GET" && request.method !== "HEAD" && !sameOrigin(request)) return FORBIDDEN();

    if (!config.secret) return path === "/api/session" ? json({ signedIn: false, signInAvailable: false }) : UNAVAILABLE();

    if (path === "/api/session") {
      const stored = await storedSession(request);
      if (!stored.session) return json({ signedIn: false, signInAvailable: true }, 200, stored.cookies);
      const known = newest(stored.session);
      if (known.org) {
        // No refresh here: cheap, and safe to call at boot.
        return json({ signedIn: true, user: known.user, org: known.org, ...publicConfig }, 200, known !== stored.session ? [await sessionCookie(config, known)] : []);
      }
      const auth = await authed(request, stored.session);
      if ("response" in auth) {
        return auth.response.status === 401 ? json({ signedIn: false, signInAvailable: true, expired: true }, 200, [clearSessionCookie(config)]) : auth.response;
      }
      try {
        const orgs = await listOrgs(config, auth.session.accessToken);
        return json({ signedIn: true, user: auth.session.user, org: null, orgs: orgs.map((o) => ({ id: o.organizationId, name: o.name })), ...publicConfig }, 200, auth.cookies);
      } catch (err) {
        return errorJson(err, auth.cookies);
      }
    }

    if (proxied) return handleProxy(request, url);

    const auth = await authed(request);
    if ("response" in auth) return auth.response;
    const { session, cookies } = auth;

    try {
      if (path === "/api/token") {
        if (!session.org) return fail(409, "no_workspace", "Pick a workspace first.", cookies);
        const exp = claims(session.accessToken).exp;
        return json(
          {
            accessToken: session.accessToken,
            expiresAt: dev ? Date.now() + DEV_TOKEN_TTL_MS : exp !== undefined ? exp * 1000 : Date.now() + MIN_TTL_MS,
            edgeHttp: config.edgeHttp,
            edgeWs: config.edgeWs,
            user: session.user,
            org: session.org,
          },
          200,
          cookies,
        );
      }

      if (path === "/api/workspaces") {
        const orgs = dev ? (session.org ? [session.org] : []) : (await listOrgs(config, session.accessToken)).map((o) => ({ id: o.organizationId, name: o.name }));
        return json({ orgs, current: session.org?.id ?? null }, 200, cookies);
      }

      // /api/workspace
      const text = await readCapped(request, 2048);
      let body: Record<string, unknown> | undefined;
      try {
        const parsed = JSON.parse(text ?? "") as unknown;
        if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) body = parsed as Record<string, unknown>;
      } catch {}
      const bad = () => fail(400, "bad_request", "Pick a workspace, or name a new one (1–80 characters).", cookies);
      if (!body) return bad();

      if (dev) {
        if (typeof body.organizationId !== "string" || !ID.test(body.organizationId)) {
          return typeof body.name === "string" ? fail(400, "bad_request", "Workspaces can’t be created in dev mode.", cookies) : bad();
        }
        const org = { id: body.organizationId, name: "Dev" };
        const next: Session = { ...session, org, accessToken: `${session.user.id}@${org.id}`, gen: session.gen + 1 };
        remember(next);
        return json({ org }, 200, [await sessionCookie(config, next)]);
      }

      let org: SessionOrg;
      if (typeof body.organizationId === "string" && ID.test(body.organizationId)) {
        const found = (await listOrgs(config, session.accessToken)).find((o) => o.organizationId === body.organizationId);
        if (!found) return fail(403, "not_a_member", "You’re not a member of that workspace.", cookies);
        org = { id: found.organizationId, name: found.name };
      } else if (typeof body.name === "string" && body.name.trim().length >= 1 && body.name.trim().length <= 80) {
        const name = body.name.trim();
        const created = await edgeCall<{ organizationId: string }>(config, "POST", "/auth/orgs", { token: session.accessToken, body: { name } });
        if (typeof created.organizationId !== "string") throw new EdgeError(502, "unreachable", UNREACHABLE);
        org = { id: created.organizationId, name };
      } else {
        return bad();
      }
      const switched = await switchOrg(session, org);
      const out = [await sessionCookie(config, switched.session)];
      if (!switched.member) return fail(403, "not_a_member", "You’re not a member of that workspace.", out);
      return json({ org }, 200, [...out, await lastOrgCookie(config, { userId: session.user.id, orgId: org.id })]);
    } catch (err) {
      if (err instanceof EdgeError && err.code === "signed_out") return fail(401, "signed_out", "Sign in first.", [clearSessionCookie(config)]);
      return errorJson(err, cookies);
    }
  };

  // ---------- /api/edge ----------

  const handleProxy = async (request: Request, url: URL): Promise<Response> => {
    const stored = await storedSession(request);
    if (!stored.session) return fail(401, "signed_out", "Sign in first.", stored.cookies);
    const org = newest(stored.session).org;
    if (!org) return fail(409, "no_workspace", "Pick a workspace first.");

    const match = matchEdgeRoute(request.method, url.pathname.slice("/api/edge".length), org.id);
    if (match.kind === "notFound") return NOT_FOUND();
    if (match.kind === "forbidden") return fail(403, "forbidden", "Wrong workspace.");
    if (match.kind === "method") return METHOD();

    let body: string | undefined;
    if (request.method !== "GET" && request.method !== "HEAD") {
      body = await readCapped(request, MAX_PROXY_BODY);
      if (body === undefined) return fail(413, "too_large", "That request is too large.");
    }
    if (match.publishes && !publishesBrowser(body ?? "")) return fail(403, "forbidden", "Only a browser can join your account from here.");

    const auth = await authed(request, stored.session);
    if ("response" in auth) return auth.response;
    const { session, cookies } = auth;
    // The workspace changed while this request waited: its path names the old one.
    if (session.org?.id !== org.id) return fail(403, "forbidden", "Wrong workspace.", cookies);

    if (match.signIn) {
      // The provider's sign-in ends where we say, never where the page says.
      let input: Record<string, unknown> = {};
      try {
        const parsed = JSON.parse(body || "{}") as unknown;
        if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) throw new Error("not an object");
        input = { ...(parsed as Record<string, unknown>) };
      } catch {
        return fail(400, "bad_request", "Expected a JSON object.", cookies);
      }
      delete input.returnTo;
      if (config.cloudReturn) input.returnTo = `${config.siteUrl}/computers`;
      body = JSON.stringify(input);
    }

    const query = new URLSearchParams();
    for (const key of match.query) {
      const value = url.searchParams.get(key);
      if (value !== null) query.set(key, value);
    }
    const search = query.size ? `?${query}` : "";

    const forward: Record<string, string> = { authorization: `Bearer ${session.accessToken}` };
    const accept = request.headers.get("accept");
    if (accept) forward.accept = accept;
    if (body !== undefined && body.length) forward["content-type"] = match.signIn ? "application/json" : (request.headers.get("content-type") ?? "application/json");

    let upstream: Response;
    try {
      upstream = await fetch(`${config.edgeHttp}${match.path}${search}`, {
        method: request.method,
        headers: forward,
        body: body !== undefined && body.length ? body : undefined,
        signal: AbortSignal.timeout(PROXY_TIMEOUT_MS),
        redirect: "manual",
      });
    } catch (err) {
      // Never the body: credentials and pairing secrets pass through here.
      console.error(`edge ${request.method} ${match.path}: ${err instanceof Error ? err.message : err}`);
      return fail(502, "unreachable", UNREACHABLE, cookies);
    }
    if (upstream.status >= 300 && upstream.status < 400 && upstream.status !== 304) {
      await upstream.body?.cancel().catch(() => undefined);
      return fail(502, "unreachable", UNREACHABLE, cookies);
    }

    const headers = withCookies(apiHeaders, cookies);
    const type = upstream.headers.get("content-type");
    if (type) headers.set("content-type", type);

    if (match.signIn && upstream.ok) {
      const flow = (await upstream.json().catch(() => undefined)) as { url?: unknown } | null | undefined;
      if (!isSignInUrl(flow?.url, config.edgeHttp)) return fail(502, "bad_redirect", "The sign-in page’s address isn’t one Halterio can open.", cookies);
      return json({ ...flow, url: new URL(flow.url).toString() }, upstream.status, cookies);
    }

    const empty = upstream.status === 204 || upstream.status === 205 || upstream.status === 304 || request.method === "HEAD";
    if (empty) await upstream.body?.cancel().catch(() => undefined);
    return new Response(empty ? null : upstream.body, { status: upstream.status, headers });
  };

  // ---------- everything else ----------

  const viteProxy = async (request: Request, url: URL): Promise<Response> => {
    try {
      const upstream = await fetch(`${config.viteDevServer}${url.pathname}${url.search}`, {
        method: request.method,
        headers: { accept: request.headers.get("accept") ?? "*/*", ...(request.headers.get("if-none-match") ? { "if-none-match": request.headers.get("if-none-match")! } : {}) },
        redirect: "manual",
      });
      const headers = new Headers(upstream.headers);
      // fetch already decoded the body. No CSP: Vite's dev client uses inline script.
      for (const name of ["content-encoding", "content-length", "transfer-encoding", "connection", "keep-alive"]) headers.delete(name);
      return new Response(upstream.body, { status: upstream.status, headers });
    } catch {
      return new Response(`Vite isn’t running at ${config.viteDevServer}.`, { status: 502, headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" } });
    }
  };

  const plain = (text: string, status: number, extra: Record<string, string> = {}): Response =>
    new Response(text, { status, headers: { ...base, "content-type": "text/plain; charset=utf-8", "cache-control": "no-store", ...extra } });

  return {
    csp,
    warm: () => files.warm(),
    async fetch(request) {
      try {
        const url = new URL(request.url);
        if (url.pathname === "/healthz") return new Response("ok", { headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" } });
        // A path that starts with // (or /\) would make a relative redirect protocol-relative,
        // an open redirect to another host. Collapse the leading slashes first.
        const collapsed = url.pathname.replace(/^[/\\]+/, "/");
        if (collapsed !== url.pathname) return new Response(null, { status: 301, headers: { ...base, location: collapsed + url.search, "cache-control": "no-store" } });

        const area = url.pathname === "/auth" || url.pathname.startsWith("/auth/") ? "auth" : url.pathname === "/api" || url.pathname.startsWith("/api/") ? "api" : "app";
        // No CORS, so no preflight is ever answered.
        if (request.method === "OPTIONS") return area === "app" ? plain("Method not allowed", 405, { allow: "GET, HEAD" }) : METHOD();
        if (area === "auth") return await handleAuth(request, url);
        if (area === "api") return await handleApi(request, url);
        if (request.method !== "GET" && request.method !== "HEAD") return plain("Method not allowed", 405, { allow: "GET, HEAD" });
        if (config.viteDevServer) return await viteProxy(request, url);
        return await files.respond(request, url.pathname);
      } catch (err) {
        console.error(`app server: ${err instanceof Error ? (err.stack ?? err.message) : err}`);
        return plain("Something went wrong. Try again.", 500);
      }
    },
  };
};

const withCookies = (base: Record<string, string>, cookies: string[]): Headers => {
  const headers = new Headers(base);
  for (const c of cookies) headers.append("set-cookie", c);
  return headers;
};

/** The request body as text, or undefined when it is longer than `max` bytes. */
const readCapped = async (request: Request, max: number): Promise<string | undefined> => {
  const declared = Number(request.headers.get("content-length") ?? "0");
  if (declared > max) return undefined;
  if (!request.body) return "";
  const chunks: Uint8Array[] = [];
  let size = 0;
  const reader = request.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > max) {
      await reader.cancel().catch(() => undefined);
      return undefined;
    }
    chunks.push(value);
  }
  return Buffer.concat(chunks).toString("utf8");
};
