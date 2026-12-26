/**
 * OAuth with the Cloud providers that have it (docs/design/cloud-providers.md
 * §3): authorization code + PKCE S256, with refresh tokens that rotate on
 * every use. Boat ends the connection when an old refresh token comes back
 * after a minute, or when two refreshes run at once, so only VaultCompute
 * calls `refreshTokens`, one at a time.
 *
 * Every URL is a constant of this file; nothing a caller sends picks one.
 * Another provider is one more entry in `COMPUTE_OAUTH`.
 */
import type { ComputeProviderId } from "../api";
import type { Env } from "../env";
import { nonEmptyString, readJsonObject, upstream, type FetchFn } from "./types";

export interface ComputeOauth {
  /** Absolute, or a path on the callback's own origin (`fake`). */
  readonly authorizeUrl: string;
  readonly tokenUrl: string;
  readonly revokeUrl?: string;
  readonly scopes: readonly string[];
  /** More query parameters the provider's consent page needs. */
  readonly extra?: Readonly<Record<string, string>>;
  client(env: Env): { readonly id: string; readonly secret: string } | undefined;
  /** Stands in for the network (`fake`). */
  readonly fetch?: FetchFn;
}

const client = (id: string | undefined, secret: string | undefined) => (id && secret ? { id, secret } : undefined);

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

/** The dev edge's fake provider signs in without a network: the code is the
 * account's name (the page is `/dev/cloud/fake-oauth` on the edge). */
const fakeOauth: FetchFn = async (_url, init) => {
  const fields = new URLSearchParams(String(init?.body ?? ""));
  const account = (fields.get("code") ?? fields.get("refresh_token")?.split(":")[1] ?? "").replace(/[^A-Za-z0-9_-]/g, "");
  if (!account) return json({ error: "invalid_grant" }, 400);
  return json({
    access_token: `fake_${account}`,
    expires_in: 3600,
    refresh_token: `fakert:${account}:${crypto.randomUUID()}`
  });
};

export const COMPUTE_OAUTH: Partial<Record<ComputeProviderId, ComputeOauth>> = {
  // https://docs.boat.dev/oauth-apps
  boat: {
    authorizeUrl: "https://boat.dev/api/boat/oauth2/authorize",
    tokenUrl: "https://boat.dev/api/boat/oauth2/token",
    revokeUrl: "https://boat.dev/api/boat/oauth2/revoke",
    scopes: [
      "account.read",
      "sandbox.create",
      "sandbox.read",
      "sandbox.update",
      "sandbox.stop",
      "sandbox.resume",
      // Not only `delete-own`: machines made with a key, or adopted, too.
      "sandbox.delete",
      "exec",
      "host",
      "desktop",
      "snapshot.read"
    ],
    client: (env) => client(env.BOAT_OAUTH_CLIENT_ID, env.BOAT_OAUTH_CLIENT_SECRET)
  },
  // https://docs.railway.com/integrations/oauth (no revocation endpoint; the
  // person removes Halterio in Railway). A refresh token needs offline_access
  // and prompt=consent.
  railway: {
    authorizeUrl: "https://backboard.railway.com/oauth/auth",
    tokenUrl: "https://backboard.railway.com/oauth/token",
    scopes: ["openid", "email", "profile", "offline_access", "workspace:member"],
    extra: { prompt: "consent" },
    client: (env) => client(env.RAILWAY_OAUTH_CLIENT_ID, env.RAILWAY_OAUTH_CLIENT_SECRET)
  },
  fake: {
    authorizeUrl: "/dev/cloud/fake-oauth",
    tokenUrl: "https://fake.invalid/token",
    scopes: [],
    client: () => ({ id: "fake", secret: "fake" }),
    fetch: fakeOauth
  }
};

export interface OauthTokens {
  readonly accessToken: string;
  readonly expiresAt?: number;
  readonly refreshToken?: string;
}

/** `invalid`: the provider says the code or refresh token is dead.
 * `failed`: our client was refused, a timeout, a 5xx: nothing is known about
 * the person's grant. Reasons carry a status or an error code, never a
 * token or a body. */
export type TokenOutcome =
  | { readonly kind: "ok"; readonly tokens: OauthTokens; readonly scope?: readonly string[] }
  | { readonly kind: "invalid"; readonly reason: string }
  | { readonly kind: "failed"; readonly reason: string };

export const authorizeUrl = (
  config: ComputeOauth,
  clientId: string,
  flow: { readonly redirectUri: string; readonly state: string; readonly challenge: string }
): string => {
  const url = new URL(config.authorizeUrl, flow.redirectUri);
  const params: Record<string, string> = {
    response_type: "code",
    client_id: clientId,
    redirect_uri: flow.redirectUri,
    scope: config.scopes.join(" "),
    state: flow.state,
    code_challenge: flow.challenge,
    code_challenge_method: "S256",
    ...config.extra
  };
  for (const [key, value] of Object.entries(params)) url.searchParams.set(key, value);
  return url.href;
};

/** An OAuth error code, when the body carries one that looks like one. */
const errorCode = (body: Record<string, unknown> | undefined): string | undefined =>
  typeof body?.error === "string" && /^[a-z_]{1,64}$/.test(body.error) ? body.error : undefined;

const post = async (
  config: ComputeOauth,
  url: string,
  fields: Record<string, string>,
  fetchFn: FetchFn
): Promise<Response | undefined> =>
  upstream(config.fetch ?? fetchFn, url, {
    method: "POST",
    headers: { accept: "application/json", "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams(fields).toString(),
    redirect: "manual"
  });

const tokenRequest = async (
  config: ComputeOauth,
  fields: Record<string, string>,
  now: number,
  fetchFn: FetchFn
): Promise<TokenOutcome> => {
  const response = await post(config, config.tokenUrl, fields, fetchFn);
  if (!response) return { kind: "failed", reason: "no answer" };
  const body = await readJsonObject(response);
  const code = errorCode(body);
  if (code === "invalid_grant") return { kind: "invalid", reason: code };
  if (!response.ok || code) return { kind: "failed", reason: code ?? `HTTP ${response.status}` };
  if (!nonEmptyString(body?.access_token)) return { kind: "failed", reason: "unexpected token response" };
  const expiresIn = body.expires_in;
  return {
    kind: "ok",
    tokens: {
      accessToken: body.access_token,
      ...(typeof expiresIn === "number" && Number.isFinite(expiresIn) && expiresIn > 0
        ? { expiresAt: now + expiresIn * 1000 }
        : {}),
      ...(nonEmptyString(body.refresh_token) ? { refreshToken: body.refresh_token } : {})
    },
    ...(typeof body.scope === "string" ? { scope: body.scope.split(/[\s,]+/).filter(Boolean) } : {})
  };
};

export const exchangeCode = (
  config: ComputeOauth,
  app: { readonly id: string; readonly secret: string },
  flow: { readonly code: string; readonly redirectUri: string; readonly verifier: string },
  now: number,
  fetchFn: FetchFn
): Promise<TokenOutcome> =>
  tokenRequest(
    config,
    {
      grant_type: "authorization_code",
      code: flow.code,
      redirect_uri: flow.redirectUri,
      code_verifier: flow.verifier,
      client_id: app.id,
      client_secret: app.secret
    },
    now,
    fetchFn
  );

export const refreshTokens = (
  config: ComputeOauth,
  app: { readonly id: string; readonly secret: string },
  refreshToken: string,
  now: number,
  fetchFn: FetchFn
): Promise<TokenOutcome> =>
  tokenRequest(
    config,
    { grant_type: "refresh_token", refresh_token: refreshToken, client_id: app.id, client_secret: app.secret },
    now,
    fetchFn
  );

/** Best effort: the credential is already deleted here. */
export const revokeTokens = async (
  config: ComputeOauth,
  app: { readonly id: string; readonly secret: string },
  refreshToken: string,
  fetchFn: FetchFn
): Promise<boolean> => {
  if (!config.revokeUrl) return false;
  const response = await post(
    config,
    config.revokeUrl,
    { token: refreshToken, client_id: app.id, client_secret: app.secret },
    fetchFn
  );
  return response?.ok ?? false;
};
