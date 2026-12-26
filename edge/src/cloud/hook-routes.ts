/**
 * HTTP surface of outside calls (hooks.ts, H15 / HB1). Every route here
 * answers 404 unless `HOOKS_INTAKE` is `on`.
 *
 *   POST   /hooks/{hookId}                              pre-bearer: a call (≤ 256 KiB)
 *   GET    /cloud/{orgId}/hooks                         the caller's webhooks + recent calls (user)
 *   PUT    /cloud/{orgId}/computers/{id}/hooks/{hookId} calls to it go to that computer → {hookId, computerId, url} (user)
 *   DELETE /cloud/{orgId}/computers/{id}/hooks/{hookId} stop taking calls for it (user)
 *
 * Replies to a call: 202 kept (it reaches the computer later), 200 a retried
 * delivery already kept, 404 no such webhook (or the switch is off), 413 too
 * large, 429 too many waiting, 503 the computer can't take it now.
 */
import type { Verified } from "../auth";
import type { Env } from "../env";
import { json, jsonError } from "../http";
import type { CloudIndex } from "./cloud-index";
import { cloudAccountName } from "./policy";
import { COMPUTER_ID_RE } from "./computers";
import { HOOK_ID_RE, MAX_HOOK_BODY, hookHeaders, hookUrl, hooksOn } from "./hooks";
import type { CloudResult } from "./cloud-account";

type HookEnv = Pick<Env, "HOOKS_INTAKE" | "CLOUD_ACCOUNTS" | "CLOUD_INDEX" | "CLOUD_EDGE_URL">;

/** cloud-index.ts's `cloudIndexStub`, by its name (`CLOUD_INDEX_NAME`):
 * not imported, because routes.ts imports this module and must stay
 * loadable in Node, where `cloudflare:workers` isn't (test/unit). */
const cloudIndexStub = (env: Pick<Env, "CLOUD_INDEX">): DurableObjectStub<CloudIndex> | undefined =>
  env.CLOUD_INDEX ? env.CLOUD_INDEX.get(env.CLOUD_INDEX.idFromName("index1")) : undefined;

const notFound = () => jsonError(404, "not_found", "Not found.");

const accountStub = (ns: NonNullable<Env["CLOUD_ACCOUNTS"]>, orgId: string, userId: string) =>
  ns.get(ns.idFromName(cloudAccountName(orgId, userId)));

const reply = <T>(result: CloudResult<T>, map: (value: T) => Response = (v) => json(v)): Response =>
  result.ok ? map(result.value) : jsonError(result.status, result.error, result.message, result.details);

/** The body, or undefined when it is over the cap (checked before and while
 * reading, so a large body is never held whole). */
const readBody = async (request: Request): Promise<Uint8Array | undefined> => {
  if (Number(request.headers.get("content-length") ?? "0") > MAX_HOOK_BODY) return undefined;
  if (!request.body) return new Uint8Array(0);
  const reader = request.body.getReader();
  const parts: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > MAX_HOOK_BODY) {
      await reader.cancel().catch(() => undefined);
      return undefined;
    }
    parts.push(value);
  }
  const body = new Uint8Array(size);
  let at = 0;
  for (const part of parts) {
    body.set(part, at);
    at += part.byteLength;
  }
  return body;
};

/** `POST /hooks/{hookId}` — routed BEFORE the bearer gate. */
export const handleHookPublicRoute = async (request: Request, env: HookEnv, url: URL): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "hooks") return undefined;
  if (!hooksOn(env)) return notFound();
  const hookId = parts[1];
  if (parts.length !== 2 || !hookId || !HOOK_ID_RE.test(hookId)) return notFound();
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
  const index = cloudIndexStub(env);
  const ns = env.CLOUD_ACCOUNTS;
  if (!index || !ns) return notFound();
  const body = await readBody(request);
  if (!body) return jsonError(413, "too_large", "Body too large: at most 256 KB.");
  try {
    const owner = await index.hookOwner(hookId);
    if (!owner) return notFound();
    const result = await accountStub(ns, owner.orgId, owner.userId).receiveHook(hookId, body, hookHeaders(request.headers));
    if (!result.ok && result.error === "unknown_hook") {
      await index.unbindHook(hookId, owner.orgId, owner.userId);
      return notFound();
    }
    return reply(result, (v) => json({ received: true, id: v.id, ...(v.duplicate ? { duplicate: true } : {}) }, v.duplicate ? 200 : 202));
  } catch (e) {
    console.error("webhook intake failed", hookId, String(e));
    return jsonError(503, "unavailable", "Try again.");
  }
};

/**
 * `/cloud/{orgId}/hooks` and `/cloud/{orgId}/computers/{id}/hooks/{hookId}`
 * (user bearer; `rest` is the path after the org). Undefined for any other
 * path.
 */
export const handleHookManageRoute = async (
  request: Request,
  env: HookEnv,
  auth: Verified,
  caller: { orgId: string; userId: string },
  rest: string[],
  url: URL
): Promise<Response | undefined> => {
  const list = rest.length === 1 && rest[0] === "hooks";
  const one = rest.length === 4 && rest[0] === "computers" && rest[2] === "hooks";
  if (!list && !one) return undefined;
  if (!hooksOn(env)) return notFound();
  if (auth.kind !== "user") return jsonError(403, "forbidden", "Only a person manages webhooks.");
  const ns = env.CLOUD_ACCOUNTS;
  const index = cloudIndexStub(env);
  if (!ns || !index) return jsonError(503, "unavailable", "Cloud is not available on this server.");
  const stub = accountStub(ns, caller.orgId, caller.userId);
  const edgeUrl = env.CLOUD_EDGE_URL ?? url.origin;
  try {
    if (list) {
      if (request.method !== "GET") return jsonError(405, "method_not_allowed", "GET only.");
      return reply(await stub.listHooks(caller), (v) =>
        json({ hooks: v.hooks.map((h) => ({ ...h, url: hookUrl(edgeUrl, h.hookId) })), calls: v.calls })
      );
    }
    const computerId = rest[1]!;
    const hookId = rest[3]!;
    if (!COMPUTER_ID_RE.test(computerId) || !HOOK_ID_RE.test(hookId)) return notFound();
    if (request.method === "PUT") {
      if (!(await index.bindHook(hookId, caller.orgId, caller.userId))) {
        return jsonError(409, "hook_taken", "That webhook belongs to another account.");
      }
      const result = await stub.registerHook(caller, computerId, hookId);
      if (!result.ok) {
        // Not kept here: no account may hold it on its behalf.
        const kept = await stub.listHooks(caller);
        if (!(kept.ok && kept.value.hooks.some((h) => h.hookId === hookId))) {
          await index.unbindHook(hookId, caller.orgId, caller.userId);
        }
      }
      return reply(result, (v) => json({ ...v, url: hookUrl(edgeUrl, v.hookId) }));
    }
    if (request.method === "DELETE") {
      const result = await stub.removeHook(caller, computerId, hookId);
      if (result.ok) {
        const kept = await stub.listHooks(caller);
        if (kept.ok && !kept.value.hooks.some((h) => h.hookId === hookId)) {
          await index.unbindHook(hookId, caller.orgId, caller.userId);
        }
      }
      return reply(result);
    }
    return jsonError(405, "method_not_allowed", "PUT or DELETE.");
  } catch (e) {
    console.error("webhook route failed", String(e));
    return jsonError(503, "unavailable", "Cloud is temporarily unavailable; try again.");
  }
};
