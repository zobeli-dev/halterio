/**
 * Deleting an account: the routes (docs/design/account-deletion.md). Off (404)
 * unless the var ACCOUNT_DELETION is `on`.
 *
 *   GET  /account/deletion       → {machines}: what to ask the person about
 *   POST /account/deletion       {confirm, code, codeVerifier, keep, delete}
 *                                → {id}: it has begun
 *   GET  /account/deletion/{id}  → {state: running|done|failed, left?}, for
 *                                whoever has the id: by then no sign-in works
 *
 * A bearer alone deletes nothing, since one can be copied. `code` is what a
 * sign-in made for this just now came back with: it works once, for ten
 * minutes at most, and only with the verifier of the page that asked. WorkOS
 * also says when the person last proved who they are, so a code from a browser
 * that was still signed in isn't enough.
 *
 * deletion-workflow.ts does the work.
 */
import type { Verified } from "./auth";
import { cloudAccountStub } from "./cloud/cloud-account-stub";
import { cloudIndexStub } from "./cloud/cloud-index";
import type { LeavingMachine } from "./cloud/leaving";
import { DELETION_ID_RE } from "./deletion-mark";
import { holdClouds, markAccount, workspacesSeen, type DeletionResult } from "./deletion-workflow";
import type { Env } from "./env";
import { json, readJsonBody } from "./http";
import { WorkOsAuthFailed, exchange, signedInAt } from "./workos";
import { workspacesOf } from "./workos-delete";

export const CONFIRM = "delete my account";
/** How long ago "just now" may be: the ten minutes of a code, and some for a
 * slow sign-in and clocks that differ. */
const JUST_NOW_MS = 15 * 60_000;
/** Thousands of machines' ids. */
const MAX_BODY = 512 * 1024;

const enabled = (env: Env): boolean => env.ACCOUNT_DELETION === "on" && env.ACCOUNT_DELETE !== undefined;
const unavailable = (what: string, e: unknown): Response => {
  console.error(`account deletion: ${what} failed`, String(e));
  return json({ error: "unavailable", message: "Your account couldn’t be deleted just now. Try again." }, 503);
};

/** `GET /account/deletion/{id}`, before the bearer gate. */
export const deletionStatusRoute = async (request: Request, env: Env, url: URL): Promise<Response | undefined> => {
  const [root, what, id, ...rest] = url.pathname.split("/").filter(Boolean);
  if (root !== "account" || what !== "deletion" || id === undefined) return undefined;
  if (!enabled(env) || rest.length > 0 || request.method !== "GET" || !DELETION_ID_RE.test(id)) return json({ error: "not_found" }, 404);
  try {
    let { status, output } = await (await env.ACCOUNT_DELETE!.get(id)).status();
    // Begun twice at once: the other one does it.
    const { by } = (output ?? {}) as DeletionResult;
    if (status === "complete" && by) ({ status, output } = await (await env.ACCOUNT_DELETE!.get(by)).status());
    if (status === "unknown") return json({ error: "not_found" }, 404);
    if (status === "errored" || status === "terminated") return json({ state: "failed" });
    if (status !== "complete") return json({ state: "running" });
    const { left = [] } = (output ?? {}) as DeletionResult;
    return json({ state: "done", ...(left.length > 0 ? { left } : {}) });
  } catch (e) {
    // The binding throws for an id it doesn't know.
    if (/not.?found/i.test(String(e))) return json({ error: "not_found" }, 404);
    console.warn("account deletion: status failed", String(e));
    return json({ error: "unavailable" }, 503);
  }
};

/** Every Cloud machine of `auth`'s, in any workspace, and those workspaces.
 * Any that can't be asked about throws: none is deleted without the person
 * knowing. */
const cloudOf = async (env: Env, auth: Verified): Promise<{ orgs: string[]; machines: LeavingMachine[] }> => {
  const { userId } = auth;
  if (!env.CLOUD_ACCOUNTS) return { orgs: [], machines: [] };
  const apiKey = env.AUTH_MODE === "dev" ? undefined : env.WORKOS_API_KEY;
  const orgs = new Set([
    ...(auth.orgId ? [auth.orgId] : []),
    ...(apiKey ? (await workspacesOf(apiKey, userId)).map((w) => w.orgId) : []),
    ...(await workspacesSeen(env, userId)),
    ...((await cloudIndexStub(env)?.orgsOf(userId)) ?? [])
  ]);
  const machines = await Promise.all([...orgs].map((orgId) => cloudAccountStub(env, orgId, userId)!.leavingMachines({ orgId, userId })));
  return { orgs: [...orgs], machines: machines.flat() };
};

/** Nothing is written for an account that may have just been deleted: the
 * refusal of a change, or of a socket that could make one, by someone whose
 * sign-in couldn't be checked. */
export const refuseUnchecked = (request: Request, env: Env, auth: Verified): Response | undefined => {
  if (!auth.unchecked || env.ACCOUNT_DELETION !== "on") return undefined;
  const reads = (request.method === "GET" || request.method === "HEAD") && !request.headers.has("upgrade");
  return reads ? undefined : json({ error: "unavailable", message: "Halterio couldn’t check your sign-in just now. Try again." }, 503);
};

const ids = (value: unknown): string[] | undefined => {
  if (value === undefined) return [];
  return Array.isArray(value) && value.every((id) => typeof id === "string" && id.length <= 128) ? (value as string[]) : undefined;
};

/** Whether `code` is `auth`'s own sign-in, made just now. */
const signedInAgain = async (env: Env, auth: Verified, code: string, verifier: string): Promise<boolean> => {
  if (env.AUTH_MODE === "dev") return code === `dev:${auth.userId}`;
  try {
    const { user, accessToken } = await exchange(env, env.WORKOS_API_KEY!, code, verifier);
    return user.id === auth.userId && Date.now() - (signedInAt(accessToken) ?? 0) <= JUST_NOW_MS;
  } catch (e) {
    if (e instanceof WorkOsAuthFailed) return false;
    throw e;
  }
};

/** `GET|POST /account/deletion`. */
export const deletionRoute = async (request: Request, env: Env, auth: Verified, url: URL): Promise<Response | undefined> => {
  if (url.pathname !== "/account/deletion") return undefined;
  if (!enabled(env) || (env.AUTH_MODE !== "dev" && !env.WORKOS_API_KEY)) return json({ error: "not_found" }, 404);
  if (auth.kind !== "user") return json({ error: "forbidden" }, 403);
  if (request.method === "GET") return cloudOf(env, auth).then(({ machines }) => json({ machines }), (e) => unavailable("listing the machines", e));
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);

  const body = ((await readJsonBody(request, MAX_BODY)) ?? {}) as { confirm?: unknown; code?: unknown; codeVerifier?: unknown; keep?: unknown; delete?: unknown };
  const [keep, remove] = [ids(body.keep), ids(body.delete)];
  if (body.confirm !== CONFIRM) return json({ error: "bad_request", message: "Confirm that the account should be deleted." }, 400);
  if (!keep || !remove || typeof body.code !== "string" || typeof body.codeVerifier !== "string") return json({ error: "bad_request" }, 400);
  try {
    // Each machine is somebody's decision: one that isn't in either list was
    // made after the page asked, and one to keep that isn't there any more is
    // being deleted already.
    const { orgs, machines } = await cloudOf(env, auth);
    const there = new Set(machines.map((m) => m.id));
    if (!machines.every((m) => (m.keepable && keep.includes(m.id)) !== remove.includes(m.id)) || !keep.every((id) => there.has(id))) {
      return json({ error: "machines", message: "Say for each of your Cloud machines whether to delete or keep it.", machines }, 409);
    }
    if (!(await signedInAgain(env, auth, body.code, body.codeVerifier))) {
      return json({ error: "sign_in_again", message: "Sign in again to delete your account." }, 403);
    }
    // The workflow first, since it does the other two as well: with the mark
    // alone, the person could neither sign in nor try again.
    const id = crypto.randomUUID();
    const { userId } = auth;
    await env.ACCOUNT_DELETE!.create({ id, params: { userId, orgs, machines: { keep, delete: remove } } });
    const later = (what: string) => (e: unknown) => console.warn(`account deletion: left the ${what} to the workflow`, String(e));
    await Promise.all([holdClouds(env, userId, orgs).catch(later("hold")), markAccount(env, userId, id).catch(later("mark"))]);
    return json({ id }, 202);
  } catch (e) {
    return unavailable("starting", e);
  }
};
