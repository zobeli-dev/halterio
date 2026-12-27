/**
 * Deleting an account: the routes (docs/design/account-deletion.md). Off (404)
 * unless the var ACCOUNT_DELETION is `on`, but for the last: one that has
 * begun goes on when it is switched off.
 *
 *   GET  /account/deletion       → {machines}: what to ask the person about
 *   POST /account/deletion       {confirm, code, codeVerifier, keep, delete,
 *                                id?} → {id}: it has begun. The page names it
 *                                beforehand, to ask about it even if it never
 *                                hears this answer
 *   GET  /account/deletion/{id}  → {state: running|done|failed|not_begun,
 *                                left?}, for whoever has the id: by then no
 *                                sign-in works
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
import { answered, type LeavingMachine } from "./cloud/leaving";
import { claimDeletion, markAccount, workspacesSeen } from "./deletion-directory";
import { CLAIM_MS, DELETION_ID_RE } from "./deletion-mark";
import { callOff, holdClouds, type DeletionResult } from "./deletion-workflow";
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
  if (!env.ACCOUNT_DELETE || rest.length > 0 || request.method !== "GET" || !DELETION_ID_RE.test(id)) return json({ error: "not_found" }, 404);
  try {
    const { status, output } = await (await env.ACCOUNT_DELETE.get(id)).status();
    if (status === "unknown") return json({ error: "not_found" }, 404);
    if (status === "errored" || status === "terminated") return json({ state: "failed" });
    if (status !== "complete") return json({ state: "running" });
    const { left = [], begun } = (output ?? {}) as DeletionResult;
    if (begun === false) return json({ state: "not_begun" });
    return json({ state: "done", ...(left.length > 0 ? { left } : {}) });
  } catch (e) {
    // The binding throws for an id it doesn't know.
    if (/not.?found/i.test(String(e))) return json({ error: "not_found" }, 404);
    console.warn("account deletion: status failed", String(e));
    return json({ error: "unavailable" }, 503);
  }
};

/** `auth`'s Cloud in each of their workspaces, with its machines. Any that
 * can't be asked about throws: none is deleted without the person knowing. */
const cloudsOf = async (env: Env, auth: Verified): Promise<{ orgId: string; machines: LeavingMachine[] }[]> => {
  const { userId } = auth;
  if (!env.CLOUD_ACCOUNTS) return [];
  const apiKey = env.AUTH_MODE === "dev" ? undefined : env.WORKOS_API_KEY;
  const names = new Map(apiKey ? (await workspacesOf(apiKey, userId)).map((w) => [w.orgId, w.name]) : []);
  const orgs = new Set([...(auth.orgId ? [auth.orgId] : []), ...names.keys(), ...(await workspacesSeen(env, userId)), ...((await cloudIndexStub(env)?.orgsOf(userId)) ?? [])]);
  const clouds = await Promise.all([...orgs].map(async (orgId) => ({ orgId, machines: await cloudAccountStub(env, orgId, userId)!.leavingMachines({ orgId, userId }) })));
  // Each workspace may have a machine of the same name at the same provider.
  if (clouds.filter((cloud) => cloud.machines.length > 0).length < 2) return clouds;
  return clouds.map(({ orgId, machines }) => ({ orgId, machines: machines.map((m) => ({ ...m, workspace: names.get(orgId) ?? orgId })) }));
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
  const machinesIn = (clouds: Awaited<ReturnType<typeof cloudsOf>>) => clouds.flatMap((cloud) => cloud.machines);
  if (request.method === "GET") return cloudsOf(env, auth).then((clouds) => json({ machines: machinesIn(clouds) }), (e) => unavailable("listing the machines", e));
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);

  const body = ((await readJsonBody(request, MAX_BODY)) ?? {}) as { confirm?: unknown; code?: unknown; codeVerifier?: unknown; keep?: unknown; delete?: unknown; id?: unknown };
  const [keep, remove] = [ids(body.keep), ids(body.delete)];
  const { code, codeVerifier, id = crypto.randomUUID() } = body;
  if (body.confirm !== CONFIRM) return json({ error: "bad_request", message: "Confirm that the account should be deleted." }, 400);
  if (!keep || !remove || typeof code !== "string" || typeof codeVerifier !== "string" || typeof id !== "string" || !DELETION_ID_RE.test(id)) return json({ error: "bad_request" }, 400);
  // Each machine is somebody's decision: one that isn't in either list was
  // made after the page asked, and one to keep that isn't there any more is
  // being deleted already.
  const undecided = (machines: LeavingMachine[]) =>
    machines.some((m) => m.replacing)
      ? json({ error: "busy", message: "A Cloud sandbox is moving to a machine of another size. Try again in a few minutes, or delete that sandbox first.", machines }, 409)
      : json({ error: "machines", message: "Say for each of your Cloud machines whether to delete or keep it.", machines }, 409);
  const { userId } = auth;
  /** What there is to call off unless it begins: the claim, with the Clouds
   * that may be held by it, and the work, once somebody asked for that. */
  const open: { clouds?: string[]; work?: true } = {};
  const signInAgain = () => json({ error: "sign_in_again", message: "Sign in again to delete your account." }, 403);
  const begin = async (): Promise<Response> => {
    const clouds = await cloudsOf(env, auth);
    if (!answered(machinesIn(clouds), { keep, delete: remove })) return undecided(machinesIn(clouds));
    if (!(await signedInAgain(env, auth, code, codeVerifier))) return signInAgain();
    // One at a time, or two sets of answers would be true at once. Without an
    // answer there is nothing to call off: the claim may be somebody else's,
    // who asked under the same name, and one nobody uses ends by itself.
    const claimed = await claimDeletion(env, userId, id);
    // Begun already, even if under this name: with the answers given then.
    if (claimed.started) return json({ id: claimed.id }, 202);
    // Each sign-in made for this has one name, and one try.
    if (claimed.id === undefined) return signInAgain();
    if (claimed.id !== id) return json({ error: "under_way", message: "Your account is being deleted from another page. If it isn’t in a quarter of an hour, try again." }, 409);
    open.clouds = [];
    // Things may have moved meanwhile. Each Cloud checks the answers about
    // its machines and sticks to them in one go.
    const orgs = (open.clouds = clouds.map((cloud) => cloud.orgId));
    const until = Date.now() + CLAIM_MS;
    const fits = await holdClouds(env, userId, clouds.map(({ orgId, machines }) => {
      const here = (ids: readonly string[]) => ids.filter((id) => machines.some((m) => m.id === id));
      return { orgId, hold: { id, until, choice: { keep: here(keep), delete: here(remove) } } };
    }));
    if (!fits) return undecided(machinesIn(await cloudsOf(env, auth)));
    // Then the workflow, which marks the account as well: with the mark
    // alone, the person could neither sign in nor try again.
    open.work = true;
    await env.ACCOUNT_DELETE!.create({ id, params: { userId, orgs, machines: { keep, delete: remove } } });
    const begun = await markAccount(env, userId, id).catch((e: unknown) => {
      console.warn("account deletion: left the mark to the workflow", String(e));
      return true;
    });
    if (!begun) throw new Error("it took longer than its claim");
    open.clouds = undefined;
    return json({ id }, 202);
  };
  const answer = await begin().catch((e: unknown) => unavailable("starting", e));
  if (!open.clouds) return answer;
  const off = await callOff(env, userId, open.clouds, id);
  // The work may have been told to begin though nobody heard that it was.
  if (off === false) return json({ id }, 202);
  if (off === undefined && open.work) {
    return json({ error: "unsure", message: "It isn’t clear yet whether your account is being deleted. Look here again in a quarter of an hour." }, 503);
  }
  return answer;
};
