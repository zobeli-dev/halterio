/**
 * The /auth/* HTTP surface absorbed from halterio's apps/server:
 *
 *  - POST /auth/exchange     — WorkOS code + its PKCE verifier → tokens
 *                              (see `workos.ts`).
 *  - POST /auth/refresh      — WorkOS refresh → fresh tokens (org-scopable).
 *  - POST /auth/sign-out     — end the caller's sign-in: by its bearer, or by
 *                              its refresh token when that has expired.
 *  - GET  /auth/orgs         — the caller's active org memberships.
 *  - POST /auth/orgs         — create an org + first (admin) membership.
 *  - GET  /auth/cli/callback — headless sign-in: shows a paste-able code;
 *                              a phone's sign-in goes back to its app.
 *  - GET  /auth/mobile/start — a phone app's sign-in: on to WorkOS with PKCE.
 *
 * Exchange/refresh/callback run BEFORE the bearer gate (the caller has no
 * access token yet); the org routes verify the bearer themselves — the user
 * id is ALWAYS the token's `sub`, never request input: users manage their own
 * memberships and no one else's. Error mapping matches the old server: bad
 * body 400, missing bearer 401, WorkOS-off 501, rejected exchange/refresh 401.
 */
import { bearerFromRequest, stillSignedIn, verifyToken } from "./auth";
import type { Env } from "./env";
import { endSession, signInEnded } from "./ended-sessions";
import { readJsonBody } from "./http";
import { WorkOsAuthFailed, createOrg, exchange, listOrgs, refresh, revokeSession } from "./workos";

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });

const notConfigured = (): Response => json({ error: "workos not configured" }, 501);

const authFailed = (e: unknown): Response =>
  json({ error: e instanceof WorkOsAuthFailed ? e.message : "authentication failed" }, 401);

/** These routes take codes, tokens and a workspace's name: a few KB. */
const MAX_BODY = 32 * 1024;
const bodyJson = async <T>(request: Request): Promise<T | undefined> => (await readJsonBody(request, MAX_BODY)) as T | undefined;

/** Workspaces one person can be in before they can't make another (E-08). */
export const MAX_ORGS_PER_USER = 20;

/** Handle an /auth/* route; undefined means "not an auth route". */
export const handleAuthRoute = async (
  request: Request,
  env: Env,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "auth") return undefined;
  const apiKey = env.WORKOS_API_KEY;

  if (parts[1] === "exchange" && parts.length === 2 && request.method === "POST") {
    if (!apiKey) return notConfigured();
    const body = await bodyJson<{ code?: string; codeVerifier?: string }>(request);
    if (typeof body?.code !== "string") return json({ error: "missing code" }, 400);
    // Every sign-in is PKCE: a code alone (a stolen one, or an app from before
    // this) is refused here, never tried without its verifier.
    if (body.codeVerifier === undefined) return json({ error: PKCE_REQUIRED }, 400);
    if (typeof body.codeVerifier !== "string" || !VERIFIER_RE.test(body.codeVerifier)) {
      return json({ error: "bad codeVerifier" }, 400);
    }
    try {
      return json(await exchange(env, apiKey, body.code, body.codeVerifier));
    } catch (e) {
      return authFailed(e);
    }
  }

  if (parts[1] === "refresh" && parts.length === 2 && request.method === "POST") {
    if (!apiKey) return notConfigured();
    const body = await bodyJson<{ refreshToken?: string; organizationId?: string }>(request);
    if (typeof body?.refreshToken !== "string") return json({ error: "missing refreshToken" }, 400);
    if (body.organizationId !== undefined && typeof body.organizationId !== "string") {
      return json({ error: "missing refreshToken" }, 400);
    }
    try {
      const tokens = await refresh(env, apiKey, body.refreshToken, body.organizationId);
      // An ended sign-in WorkOS hasn't heard about yet gets no new token, and
      // WorkOS hears about it now (E-04). One that can't be checked does get
      // them: its old one is spent, so it would be signed out for good, and
      // whatever it asks for with these is checked (`stillSignedIn`).
      const caller = await verifyToken(env, tokens.accessToken);
      if (caller?.sessionId && (await signInEnded(env, caller.userId, caller.sessionId, true))) {
        await revokeSession(apiKey, caller.sessionId);
        throw new WorkOsAuthFailed("this sign-in has ended");
      }
      return json(tokens);
    } catch (e) {
      // Identify repeat offenders: a client with a rotated-out session
      // retries every 30s forever and is otherwise anonymous in the tail
      // (the Worker outcome is "ok" — only the 401 body says it failed).
      // The token fingerprint is safe: single-use, and this one is dead.
      console.warn(
        "auth/refresh failed",
        request.headers.get("cf-connecting-ip") ?? "unknown-ip",
        `token:${body.refreshToken.slice(0, 6)}…len${body.refreshToken.length}`,
        e instanceof WorkOsAuthFailed ? e.message : String(e)
      );
      return authFailed(e);
    }
  }

  if (parts[1] === "sign-out" && parts.length === 2 && request.method === "POST") {
    const token = bearerFromRequest(request);
    let caller = token ? await verifyToken(env, token) : undefined;
    if (!caller) {
      // Signed out long after the last call: the refresh token is spent for
      // an access token, which names the sign-in to end.
      const body = await bodyJson<{ refreshToken?: string }>(request);
      if (typeof body?.refreshToken !== "string") return json({ error: "invalid or missing bearer token" }, 401);
      if (!apiKey) return notConfigured();
      try {
        caller = await verifyToken(env, (await refresh(env, apiKey, body.refreshToken)).accessToken);
      } catch (e) {
        return authFailed(e);
      }
    }
    if (!caller || caller.kind !== "user") return json({ error: "invalid or missing bearer token" }, 401);
    if (caller.sessionId && !(await endSession(env, caller.userId, caller.sessionId))) return json({ error: "unavailable" }, 503);
    return json({ ok: true });
  }

  if (parts[1] === "orgs" && parts.length === 2) {
    if (!apiKey) return notConfigured();
    const token = bearerFromRequest(request);
    const caller = token ? await stillSignedIn(env, await verifyToken(env, token)) : undefined;
    if (!caller) return json({ error: "invalid or missing bearer token" }, 401);
    // A Cloud device's runner token acts for its user inside the sandbox, but
    // never manages memberships (runner-policy.ts covers the post-bearer routes).
    if (caller.kind === "runner") return json({ error: "forbidden" }, 403);
    if (request.method === "GET") {
      try {
        return json({ orgs: await listOrgs(apiKey, caller.userId) });
      } catch (e) {
        return authFailed(e);
      }
    }
    if (request.method === "POST") {
      const body = await bodyJson<{ name?: string }>(request);
      if (typeof body?.name !== "string") return json({ error: "missing name" }, 400);
      const trimmed = body.name.trim();
      if (trimmed.length === 0 || trimmed.length > 80) {
        return json({ error: "name must be 1-80 characters" }, 400);
      }
      try {
        if ((await listOrgs(apiKey, caller.userId)).length >= MAX_ORGS_PER_USER) {
          return json({ error: `You’re in ${MAX_ORGS_PER_USER} workspaces already, the most one account can have.` }, 403);
        }
        return json(await createOrg(apiKey, caller.userId, trimmed));
      } catch (e) {
        return authFailed(e);
      }
    }
  }

  if (parts[1] === "cli" && parts[2] === "callback" && request.method === "GET") {
    return mobileCallback(url) ?? cliCallback(url);
  }

  if (parts[1] === "mobile" && parts[2] === "start" && parts.length === 3 && request.method === "GET") {
    if (!apiKey) return notConfigured();
    return mobileStart(env, url);
  }

  return undefined;
};

// ---------------------------------------------------------------------------
// Headless sign-in callback
// ---------------------------------------------------------------------------

/** Query params land verbatim in the page — escape them. (WorkOS codes/states
 * are URL-safe tokens, but this URL accepts anything.) */
export const escapeHtml = (s: string): string =>
  s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");

const cliPage = (body: string): string => `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<meta name="robots" content="noindex" />
<title>Halterio — sign in</title>
<style>
  body { margin: 0; min-height: 100vh; display: grid; place-items: center;
         background: #0a0a0a; color: #ededed;
         font: 15px/1.6 ui-sans-serif, system-ui, sans-serif; }
  main { max-width: 34rem; padding: 2rem; text-align: center; }
  h1 { font-size: 1.05rem; font-weight: 600; margin: 0 0 0.75rem; }
  p { color: #a1a1a1; margin: 0.25rem 0; }
  code#paste { display: block; margin: 1.25rem 0 0.75rem; padding: 0.9rem 1rem;
         background: #171717; border: 1px solid #2e2e2e; border-radius: 8px;
         font: 13px/1.5 ui-monospace, monospace; word-break: break-all;
         user-select: all; cursor: pointer; }
  button { margin-top: 0.25rem; padding: 0.45rem 1rem; border-radius: 8px;
         border: 1px solid #2e2e2e; background: #ededed; color: #0a0a0a;
         font: 500 13px ui-sans-serif, system-ui, sans-serif; cursor: pointer; }
</style>
</head>
<body><main>${body}</main></body>
</html>`;

const html = (body: string, status = 200): Response =>
  new Response(body, { status, headers: { "content-type": "text/html; charset=utf-8" } });

/**
 * The hosted OAuth callback for headless (paste-code) sign-in. Registered as a
 * WorkOS redirect URI; it does NOT exchange the code — it renders `state.code`
 * for the user to paste into the device that started the flow (`halterio login`),
 * where the exchange runs so the tokens land on that machine. The state half
 * must match the pending sign-in there, so the paste is CSRF-checked at the
 * same point the loopback flow is.
 */
const cliCallback = (url: URL): Response => {
  const code = url.searchParams.get("code");
  const state = url.searchParams.get("state");
  const denied = url.searchParams.get("error");
  if (denied || !code || !state) {
    const detail = denied
      ? `Sign-in was not completed (${escapeHtml(denied)}).`
      : "This link is missing its sign-in code.";
    return html(
      cliPage(`<h1>Sign-in failed</h1><p>${detail}</p><p>Start again from your terminal.</p>`),
      400
    );
  }
  const paste = `${escapeHtml(state)}.${escapeHtml(code)}`;
  return html(
    cliPage(
      `<h1>Almost there</h1>
<p>Paste this code into the terminal that asked for it:</p>
<code id="paste">${paste}</code>
<button onclick="navigator.clipboard.writeText(document.getElementById('paste').textContent).then(()=>{this.textContent='Copied'})">Copy code</button>
<p style="margin-top:1rem;font-size:13px">This code expires in a few minutes and only works on the device that started sign-in.</p>`
    )
  );
};

// ---------------------------------------------------------------------------
// Phone sign-in (docs/design/mobile-app.md §4.10)
// ---------------------------------------------------------------------------

/** What marks a sign-in as a phone's in the OAuth `state`. */
const MOBILE_STATE = "m.";
/** Where a phone's sign-in ends: the apps' own URL scheme. */
const MOBILE_CALLBACK = "halterio://auth/callback";
const PKCE_REQUIRED = "this version of Halterio is too old to sign in: update it and try again";
/** A PKCE verifier (RFC 7636 §4.1) and its S256 challenge, base64url. */
const VERIFIER_RE = /^[A-Za-z0-9._~-]{43,128}$/;
const CHALLENGE_RE = /^[A-Za-z0-9_-]{43}$/;
/** The app's own nonce, and the only characters a code or state may have on
 * the way back: nothing that needs escaping in a URL, HTML or script. */
const NONCE_RE = /^[A-Za-z0-9_-]{16,128}$/;
const TOKEN_RE = /^[A-Za-z0-9._~-]{1,512}$/;

/**
 * Start a phone app's sign-in: send the browser on to WorkOS with this
 * deployment's client id, the paste-code callback as the redirect (the one
 * redirect URI every deployment already has registered) and the app's PKCE
 * challenge. The app only needs to know the edge.
 */
const mobileStart = (env: Env, url: URL): Response => {
  const state = url.searchParams.get("state") ?? "";
  const challenge = url.searchParams.get("challenge") ?? "";
  if (!NONCE_RE.test(state) || !CHALLENGE_RE.test(challenge)) {
    return json({ error: "bad state or challenge" }, 400);
  }
  const authorize = new URL("https://api.workos.com/user_management/authorize");
  authorize.searchParams.set("response_type", "code");
  authorize.searchParams.set("client_id", env.WORKOS_CLIENT_ID);
  authorize.searchParams.set("redirect_uri", `${url.origin}/auth/cli/callback`);
  authorize.searchParams.set("provider", "authkit");
  authorize.searchParams.set("state", `${MOBILE_STATE}${state}`);
  authorize.searchParams.set("code_challenge", challenge);
  authorize.searchParams.set("code_challenge_method", "S256");
  return new Response(null, {
    status: 302,
    headers: { location: authorize.toString(), "cache-control": "no-store" }
  });
};

/**
 * The callback of a sign-in a phone started (`state` begins with `m.`): hand
 * the code back to the app through its URL scheme. The code is useless
 * without the PKCE verifier, which never left the phone. The page goes to the
 * app by itself and keeps a button, for a browser that wants a tap first.
 * Undefined means the sign-in isn't a phone's.
 */
const mobileCallback = (url: URL): Response | undefined => {
  const state = url.searchParams.get("state");
  if (!state?.startsWith(MOBILE_STATE)) return undefined;
  const nonce = state.slice(MOBILE_STATE.length);
  const code = url.searchParams.get("code");
  const denied = url.searchParams.get("error");
  if (!NONCE_RE.test(nonce) || (!denied && !(code && TOKEN_RE.test(code)))) {
    return html(
      cliPage(
        `<h1>Sign-in failed</h1><p>This link is missing its sign-in code.</p><p>Start again from the Halterio app.</p>`
      ),
      400
    );
  }
  const back = new URL(MOBILE_CALLBACK);
  back.searchParams.set("state", nonce);
  if (denied) back.searchParams.set("error", TOKEN_RE.test(denied) ? denied : "access_denied");
  else back.searchParams.set("code", code as string);
  // Every part matched TOKEN_RE or NONCE_RE: the link needs no escaping.
  const link = back.toString();
  return html(
    cliPage(
      `<h1>${denied ? "Sign-in was not completed" : "Signed in"}</h1>
<p>Going back to Halterio…</p>
<p style="margin-top:1.25rem"><a id="back" href="${escapeHtml(link)}"><button>Open Halterio</button></a></p>
<script>location.replace(document.getElementById("back").href)</script>`
    )
  );
};
