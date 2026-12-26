// Calls to the edge's HTTP routes through the app server's allowlisted proxy
// (server/allowlist.ts), with no engine in between. With a token source of its own (the
// test rig) it calls the edge directly with the bearer, as `Core.deviceStatus` does.
// Used by the screen API (apis/screen.ts) and by Cloud when no computer is online
// (cloud-edge.ts).
//
// Some replies carry a secret (a screen page's URL). Nothing here logs, stores or
// rethrows a body: errors carry the edge's own sentence and the HTTP status only.

import { APP_HEADER } from "../../protocol/token";
import { BackendError } from "../backend";
import type { Refusal } from "../errors";
import { onTheWeb } from "../../model/cloud-use";
import type { Core } from "./core";

export interface EdgeReply {
  status: number;
  body: unknown;
}

/** One call to an edge route, through the proxy or (rig) directly. `route` gets the signed-in workspace's id. */
export async function edgeCall(core: Core, action: string, method: "GET" | "POST" | "PUT" | "DELETE", route: (org: string) => string, body: unknown, timeoutMs: number): Promise<EdgeReply> {
  const doFetch = core.options.fetch ?? globalThis.fetch.bind(globalThis);
  let response: Response;
  try {
    const signal = AbortSignal.timeout(timeoutMs);
    const json = body !== undefined ? JSON.stringify(body) : undefined;
    if (core.options.tokens) {
      const token = await core.options.tokens.get();
      const headers: Record<string, string> = { authorization: `Bearer ${token.accessToken}` };
      if (json !== undefined) headers["content-type"] = "application/json";
      response = await doFetch(`${token.edgeHttp}${route(token.org.id)}`, { method, headers, body: json, signal });
    } else {
      const auth = core.auth.get();
      if (auth.status !== "signedIn") throw new BackendError("signedOut", action);
      const headers: Record<string, string> = { ...APP_HEADER };
      if (json !== undefined) headers["content-type"] = "application/json";
      response = await doFetch(`/api/edge${route(auth.org.id)}`, { method, headers, body: json, credentials: "same-origin", cache: "no-store", signal });
    }
  } catch (error) {
    if (error instanceof BackendError) throw error;
    const name = error instanceof Error ? error.name : "";
    if (name === "TimeoutError" || name === "AbortError") throw new BackendError("timeout", action, { raw: name });
    throw new BackendError("network", action, { raw: error instanceof Error ? error.message : String(error) });
  }
  let parsed: unknown;
  try {
    parsed = await response.json();
  } catch {
    parsed = undefined;
  }
  return { status: response.status, body: parsed };
}

export const field = (body: unknown, key: string): unknown => (typeof body === "object" && body !== null ? (body as Record<string, unknown>)[key] : undefined);

/** A page the person can be sent to: https only. */
export const httpsUrl = (value: unknown): string | undefined => (typeof value === "string" && value.startsWith("https://") && URL.canParse(value) ? value : undefined);

const LOOPBACK = /^(localhost|127\.0\.0\.1)$/;

/**
 * A cloud provider's sign-in page: https. On a page that is itself served from this computer
 * (development), also one on this computer: the local edge's fake provider. The app server
 * has checked it the same way (server/allowlist.ts `isSignInUrl`).
 */
export function signInPage(value: unknown, here = globalThis.location?.hostname): string | undefined {
  if (typeof value !== "string" || !URL.canParse(value)) return undefined;
  const url = new URL(value);
  const local = url.protocol === "http:" && LOOPBACK.test(url.hostname) && LOOPBACK.test(here ?? "");
  return httpsUrl(value) ?? (local ? value : undefined);
}

/** `/computers` and `/sandboxes` with no cloud provider connected and no machine left (docs/design/cloud-providers.md §6). */
export const nothingConnected = (reply: EdgeReply): boolean => reply.status === 503 && field(reply.body, "reason") === "provider_not_connected";

/** What the edge said beside its sentence, for the UI to act on. */
function refusalOf(body: unknown): Refusal | undefined {
  const code = field(body, "error");
  if (typeof code !== "string") return undefined;
  const refusal: Refusal = { code };
  const billingUrl = httpsUrl(field(body, "billingUrl"));
  if (billingUrl !== undefined) refusal.billingUrl = billingUrl;
  for (const key of ["computers", "sandboxes"] as const) {
    const n = field(body, key);
    if (typeof n === "number" && n >= 0) refusal[key] = n;
  }
  return refusal;
}

/** The edge's answer to an older app: it has no screen route yet (cloud_client.rs `screen_route_missing`). */
export const EDGE_NEEDS_UPDATE = "Halterio’s servers can’t show a Cloud computer’s screen yet. They need an update.";
const GONE = "This Cloud computer isn’t on your account any more.";

/** A failed reply as the sentence to show. `route` names what was asked, for a 404. */
export function edgeFailure(action: string, reply: EdgeReply, route: "list" | "start" | "page" | "other"): BackendError {
  const code = field(reply.body, "error");
  const message = field(reply.body, "message");
  const raw = `HTTP ${reply.status} ${typeof code === "string" ? code : ""}`.trim();
  const said = typeof message === "string" && message.trim() !== "" ? onTheWeb(message) : undefined;
  if (reply.status === 401) return new BackendError("signedOut", action, { raw });
  // The proxy's own 502: the edge did not answer. The edge's 502s carry its sentence.
  if ((reply.status === 502 && code === "unreachable") || reply.status === 504) return new BackendError("network", action, { raw });
  if (code === "unknown_computer") return new BackendError("rejected", action, { detail: GONE, raw });
  // The app server's allowlist or an older edge: no such route.
  if (reply.status === 404 && route === "page") return new BackendError("rejected", action, { detail: EDGE_NEEDS_UPDATE, raw });
  if (reply.status === 404) return new BackendError("notFound", action, { raw });
  return new BackendError(said ? "rejected" : "unknown", action, { detail: said, raw, refusal: refusalOf(reply.body) });
}
