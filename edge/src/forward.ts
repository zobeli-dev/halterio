/**
 * Forwarding into Durable Objects. DOs trust the identity headers stamped
 * here blindly — they are only reachable through the Worker (design §2: "DO
 * never sees an unauthenticated frame") — so every Worker-controlled header
 * is cleared from the inbound request before the verified values are set.
 */
import type { Verified } from "./auth";
import { signInOf } from "./ended-sessions";
import { AUTH_USER_HEADER, ROOM_KIND_HEADER, RUNNER_ACCOUNT_HEADER, RUNNER_DEVICE_HEADER, SESSION_HEADER, callerHeaders } from "./env";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

/** Forward into a DO with the verified caller stamped on the request. */
export const forward = (
  ns: DurableObjectNamespace,
  name: string,
  request: Request,
  auth: Verified,
  path: string,
  search?: string,
  roomKind?: "workspace"
): Promise<Response> => {
  const stub = ns.get(ns.idFromName(name));
  const url = new URL(request.url);
  url.pathname = path;
  if (search !== undefined) url.search = search;
  // A WebSocket's `?token=` or `?ticket=` was for this Worker only: the room
  // trusts the headers below, and its request (and invocation log) never
  // sees either.
  if (url.searchParams.has("token")) url.searchParams.delete("token");
  if (url.searchParams.has("ticket")) url.searchParams.delete("ticket");
  // Nothing a caller claims about itself gets through: only the sets below
  // say which kind of room this is (a workspace one relaxes the owner's
  // claim, and is reached solely after the org-membership check) and which
  // machine is calling (RegistryRoom narrows it to the rows it hosts).
  const headers = callerHeaders(request);
  headers.set(AUTH_USER_HEADER, auth.userId);
  if (auth.kind === "user") headers.set(SESSION_HEADER, signInOf(auth));
  if (roomKind) headers.set(ROOM_KIND_HEADER, roomKind);
  // A runner without a device id (never minted) owns nothing: fail closed.
  if (auth.kind === "runner") {
    headers.set(RUNNER_DEVICE_HEADER, auth.deviceId ?? "-");
    if (auth.accountDeviceId) headers.set(RUNNER_ACCOUNT_HEADER, auth.accountDeviceId);
  }
  return stub.fetch(new Request(url.toString(), { method: request.method, body: request.body, headers }));
};

/** Carry the dialing engine's `&device=` through to the DO (socket
 * attribution in logs — the 2026-08-04 deaf socket was only identifiable by
 * reverse-engineering rotating IPv6 privacy addresses). Validated so a
 * hand-crafted value can't inject into log lines or the DO's query. */
export const deviceParam = (url: URL): string => {
  const device = url.searchParams.get("device") ?? "";
  return ID_RE.test(device) ? `&device=${device}` : "";
};
