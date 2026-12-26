/**
 * The account device directory's Worker routes (account-devices.ts):
 *
 *   GET  /account/devices[?device=]    → {userId, devices}; `device` is the
 *                                       caller's own entry, whose sign-in
 *                                       ends with it (ended-sessions.ts)
 *   POST /account/devices              {deviceId, kind, name, platform,
 *                                       publicKey, signingKey, proof, addresses?}
 *   POST /account/devices/{id}/revoke  {by?, admission?, sig?}
 *   POST /account/devices/{id}/approve {approval}
 *   POST /account/lock                 {lock, approvals?}
 *   POST /account/lock/decline         {deviceId, sig}
 *
 * The account lock's rules (P5) are in account-lock-routes.ts.
 *
 * The directory is the user's, not an org's: the room is `acct1/{userId}`,
 * named from the verified token's subject only. Runner bearers are refused
 * (runner-policy.ts, and again here); a Cloud computer's entry is published
 * by its CloudAccount DO ([`publishCloudComputer`]).
 */
import type { AccountDevice } from "./account-devices";
import { approvedIds, type LockRecord } from "./account-lock";
import type { Verified } from "./auth";
import type { Env } from "./env";
import { AUTH_USER_HEADER } from "./env";
import { forward } from "./forward";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

/** The directory room of `userId`. */
export const directoryRoom = (userId: string): string => `acct1/${userId}`;

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

export const accountRoute = (request: Request, env: Env, auth: Verified, url: URL): Promise<Response> | Response | undefined => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "account" || (parts[1] !== "devices" && parts[1] !== "lock")) return undefined;
  // A Cloud computer reads it with its link token (runner-policy.ts), and
  // only reads: its own entry is published here, by its CloudAccount DO.
  const cloudRead = auth.kind === "runner" && auth.scope === "link" && parts[1] === "devices" && parts.length === 2 && request.method === "GET";
  if (auth.kind !== "user" && !cloudRead) return json({ error: "forbidden", message: "runner tokens cannot use the device directory" }, 403);
  // The org only tells the directory which registry rooms to push changes to.
  const org = auth.orgId && ID_RE.test(auth.orgId) ? `?org=${auth.orgId}` : "";
  const room = directoryRoom(auth.userId);
  if (parts[1] === "lock") {
    if (request.method !== "POST") return json({ error: "not_found" }, 404);
    if (parts.length === 2) return forward(env.REGISTRY_ROOMS, room, request, auth, "/account-devices/lock", org);
    if (parts.length === 3 && parts[2] === "decline") return forward(env.REGISTRY_ROOMS, room, request, auth, "/account-devices/lock/decline", org);
    return json({ error: "not_found" }, 404);
  }
  if (parts.length === 2 && (request.method === "GET" || request.method === "POST")) {
    const self = url.searchParams.get("device") ?? "";
    const search = ID_RE.test(self) ? `${org === "" ? "?" : `${org}&`}self=${self}` : org;
    return forward(env.REGISTRY_ROOMS, room, request, auth, "/account-devices", search);
  }
  if (parts.length === 4 && (parts[3] === "revoke" || parts[3] === "approve") && request.method === "POST" && ID_RE.test(parts[2] ?? "")) {
    const search = `${org === "" ? "?" : `${org}&`}device=${parts[2]}`;
    return forward(env.REGISTRY_ROOMS, room, request, auth, `/account-devices/${parts[3]}`, search);
  }
  return json({ error: "not_found" }, 404);
};

/** A Cloud computer's entry, from the key its machine reported once
 * (cloud-account.ts `pairComputer`). Best effort: the directory is a
 * convenience on top of the pairing the person's app makes anyway. */
export const publishCloudComputer = async (
  env: Env,
  userId: string,
  orgId: string | undefined,
  entry: { deviceId: string; name: string; publicKey: string; addresses?: readonly string[] }
): Promise<void> => {
  const ns = env.REGISTRY_ROOMS;
  const org = orgId && ID_RE.test(orgId) ? `?org=${orgId}` : "";
  const res = await ns.get(ns.idFromName(directoryRoom(userId))).fetch(`https://registry/account-devices/system-publish${org}`, {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
    body: JSON.stringify({ ...entry, kind: "cloud", platform: "linux" })
  });
  if (!res.ok) console.warn("cloud computer: directory publish failed", entry.deviceId, res.status, await res.text().catch(() => ""));
};

/** `userId`'s directory and its account lock record; `undefined` when it
 * can't be read. */
export const directoryListing = async (
  env: Env,
  userId: string
): Promise<{ devices: AccountDevice[]; lock?: LockRecord } | undefined> => {
  const ns = env.REGISTRY_ROOMS;
  try {
    const res = await ns.get(ns.idFromName(directoryRoom(userId))).fetch("https://registry/account-devices", {
      headers: { [AUTH_USER_HEADER]: userId }
    });
    if (!res.ok) return undefined;
    const { devices, lock } = (await res.json()) as { devices?: AccountDevice[]; lock?: LockRecord };
    return { devices: devices ?? [], ...(lock ? { lock } : {}) };
  } catch (e) {
    console.warn("cloud computer: directory read failed", String(e));
    return undefined;
  }
};

/** One entry of `userId`'s directory, revoked ones included; `undefined`
 * when it has none by that id or the directory can't be read. */
export const directoryEntry = async (env: Env, userId: string, deviceId: string): Promise<AccountDevice | undefined> => {
  if (!ID_RE.test(deviceId)) return undefined;
  return (await directoryListing(env, userId))?.devices.find((d) => d.deviceId === deviceId);
};

/** Whether `userId`'s registry in `orgId` has a device row named
 * `deviceId` (any computer that ever synced there). Undefined when it can't
 * be read. */
export const registryListsDevice = async (env: Env, userId: string, orgId: string | undefined, deviceId: string): Promise<boolean | undefined> => {
  if (!orgId || !ID_RE.test(orgId) || !ID_RE.test(deviceId)) return undefined;
  const ns = env.REGISTRY_ROOMS;
  try {
    const res = await ns
      .get(ns.idFromName(`reg1/${orgId}/${userId}`))
      .fetch(`https://registry/device-listed?device=${deviceId}`, { headers: { [AUTH_USER_HEADER]: userId } });
    if (!res.ok) return undefined;
    return ((await res.json()) as { listed?: boolean }).listed === true;
  } catch (e) {
    console.warn("cloud computer: registry read failed", String(e));
    return undefined;
  }
};

/** Take a deleted Cloud computer out of the directory. */
export const revokeCloudComputer = async (env: Env, userId: string, orgId: string | undefined, deviceId: string): Promise<void> => {
  if (!ID_RE.test(deviceId)) return;
  const ns = env.REGISTRY_ROOMS;
  const org = orgId && ID_RE.test(orgId) ? `org=${orgId}&` : "";
  const res = await ns.get(ns.idFromName(directoryRoom(userId))).fetch(
    `https://registry/account-devices/system-revoke?${org}device=${deviceId}`,
    { method: "POST", headers: { [AUTH_USER_HEADER]: userId }, body: "{}" }
  );
  if (!res.ok && res.status !== 404) console.warn("cloud computer: directory revoke failed", deviceId, res.status);
};

/** EC-3, F3-11: whether phone `deviceId` may have a push target: a live
 * `phone` entry of `userId`'s directory, approved by the account lock while
 * it's on. `forDelete` also lets a revoked phone's target go (the room drops
 * it anyway). Fails closed when the directory can't be read. */
export const pushTargetAllowed = async (env: Env, userId: string, deviceId: string, forDelete = false): Promise<boolean> => {
  if (!ID_RE.test(deviceId)) return false;
  const listing = await directoryListing(env, userId);
  const entry = listing?.devices.find((d) => d.deviceId === deviceId);
  if (!listing || !entry || entry.kind !== "phone") return false;
  if (entry.revokedAt !== undefined) return forDelete;
  if (!listing.lock?.enabled) return true;
  return (await approvedIds(userId, listing.lock, listing.devices)).has(deviceId);
};

/** `POST|DELETE /registry/{org}/push-target?device=`: a phone's APNs target
 * (EC-3, F3-11), checked against the directory, then handed to the user's
 * registry room `room`. */
export const pushTargetRoute = async (request: Request, env: Env, auth: Verified, url: URL, room: string): Promise<Response> => {
  const device = url.searchParams.get("device") ?? "";
  if (!(await pushTargetAllowed(env, auth.userId, device, request.method === "DELETE"))) {
    return json({ error: "not_in_directory", message: "This phone isn’t listed on your Halterio account." }, 403);
  }
  return forward(env.REGISTRY_ROOMS, room, request, auth, "/push-target", url.search);
};
