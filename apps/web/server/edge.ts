// Calls to the edge that the server makes itself (sign-in, refresh, workspaces).

import type { Config } from "./config";

export class EdgeError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

export const UNREACHABLE = "Halterio’s servers can’t be reached. Try again in a minute.";

export interface Tokens {
  readonly accessToken: string;
  readonly refreshToken: string;
}

export interface EdgeOrg {
  readonly organizationId: string;
  readonly name: string;
}

export const edgeCall = async <T>(config: Config, method: string, path: string, opts: { token?: string; body?: unknown } = {}): Promise<T> => {
  let response: Response;
  let text: string;
  try {
    response = await fetch(`${config.edgeHttp}${path}`, {
      method,
      headers: {
        ...(opts.token ? { authorization: `Bearer ${opts.token}` } : {}),
        ...(opts.body !== undefined ? { "content-type": "application/json" } : {}),
      },
      body: opts.body !== undefined ? JSON.stringify(opts.body) : undefined,
      signal: AbortSignal.timeout(15_000),
      redirect: "manual",
    });
    text = await response.text();
  } catch (err) {
    console.error(`edge ${method} ${path}: ${err instanceof Error ? err.message : err}`);
    throw new EdgeError(502, "unreachable", UNREACHABLE);
  }
  let parsed: unknown;
  try {
    parsed = text ? JSON.parse(text) : {};
  } catch {
    parsed = {};
  }
  if (!response.ok) {
    const body = (parsed ?? {}) as { error?: unknown; message?: unknown };
    const code = typeof body.error === "string" ? body.error : "error";
    const message = typeof body.message === "string" ? body.message : typeof body.error === "string" ? body.error : `The server answered ${response.status}.`;
    throw new EdgeError(response.status, code, message);
  }
  return parsed as T;
};

/** The `exp` and `org_id` claims of an access token (read, not verified: the edge verifies it). */
export const claims = (token: string): { exp?: number; org_id?: string } => {
  try {
    const parsed = JSON.parse(Buffer.from(token.split(".")[1] ?? "", "base64url").toString("utf8")) as { exp?: unknown; org_id?: unknown };
    return {
      ...(typeof parsed.exp === "number" ? { exp: parsed.exp } : {}),
      ...(typeof parsed.org_id === "string" ? { org_id: parsed.org_id } : {}),
    };
  } catch {
    return {};
  }
};

const tokensOf = (value: Tokens): Tokens => {
  if (typeof value?.accessToken !== "string" || typeof value?.refreshToken !== "string") throw new EdgeError(502, "unreachable", UNREACHABLE);
  return { accessToken: value.accessToken, refreshToken: value.refreshToken };
};

export const refreshTokens = async (config: Config, refreshToken: string): Promise<Tokens> =>
  tokensOf(await edgeCall<Tokens>(config, "POST", "/auth/refresh", { body: { refreshToken } }));

/**
 * End the sign-in behind `refreshToken` for good, here and at WorkOS: any copy of the cookie is
 * worth nothing after it. An edge from before that route has the token spent instead.
 */
export const endSignIn = async (config: Config, refreshToken: string): Promise<void> => {
  try {
    await edgeCall(config, "POST", "/auth/sign-out", { body: { refreshToken } });
  } catch (err) {
    if (err instanceof EdgeError && err.status === 404) await refreshTokens(config, refreshToken);
    else throw err;
  }
};

/** An access token scoped to `orgId`, through one refresh. */
export const scopedTokens = async (config: Config, refreshToken: string, orgId: string): Promise<Tokens> => {
  const tokens = tokensOf(await edgeCall<Tokens>(config, "POST", "/auth/refresh", { body: { refreshToken, organizationId: orgId } }));
  if (claims(tokens.accessToken).org_id !== orgId) throw new EdgeError(403, "not_a_member", "You’re not a member of that workspace any more.");
  return tokens;
};

export const listOrgs = async (config: Config, token: string): Promise<EdgeOrg[]> => {
  const { orgs } = await edgeCall<{ orgs?: EdgeOrg[] }>(config, "GET", "/auth/orgs", { token });
  return (Array.isArray(orgs) ? orgs : []).filter((o) => typeof o?.organizationId === "string" && typeof o?.name === "string");
};
