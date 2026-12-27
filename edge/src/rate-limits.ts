/**
 * Rate limits (E-08) on what a caller reaches before showing a bearer, and on
 * making workspaces. Cloudflare's rate limiting binding counts per location
 * and approximately: enough to stop a flood, not a quota.
 *
 * The web app's server signs everyone in from one address, so the per-address
 * limits are far above what one address needs for itself.
 */
import type { Env } from "./env";
import { json } from "./http";

/** What each limiter covers, and what it counts by. */
const rule = (method: string, path: string): "sign-in" | "workspace" | undefined => {
  // Listing them costs one WorkOS read and needs a bearer.
  if (path === "/auth/orgs") return method === "POST" ? "workspace" : undefined;
  if (path.startsWith("/auth/") || path.startsWith("/runner/")) return path === "/runner/heartbeat" ? undefined : "sign-in";
  if (path.startsWith("/account/deletion/")) return "sign-in";
  return undefined;
};

/** The refusal for a caller over its limit; undefined to go on. */
export const rateLimited = async (request: Request, env: Pick<Env, "RATE_SIGN_IN" | "RATE_WORKSPACES">, url: URL): Promise<Response | undefined> => {
  const which = rule(request.method, url.pathname.replace(/\/+$/, ""));
  if (!which) return undefined;
  const limiter = which === "workspace" ? env.RATE_WORKSPACES : env.RATE_SIGN_IN;
  if (!limiter) return undefined;
  const key = request.headers.get("cf-connecting-ip") ?? "unknown";
  try {
    if ((await limiter.limit({ key })).success) return undefined;
  } catch (e) {
    // The limiter being down must not keep people from signing in.
    console.warn("rate limiter failed", String(e));
    return undefined;
  }
  const res = json({ error: "Too many requests. Try again in a minute." }, 429);
  res.headers.set("retry-after", "60");
  return res;
};
