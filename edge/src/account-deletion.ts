/**
 * Deleting an account (docs/design/account-deletion.md). Off (404) unless the
 * var ACCOUNT_DELETION is `on`.
 *
 *   POST /account/deletion       {confirm: "delete my account"} → {id}: a sign-in
 *                                younger than [`FRESH_MS`] starts it
 *   GET  /account/deletion/{id}  → {state: running|done|failed}, for whoever
 *                                has the id: by then no sign-in works any more
 *
 * It starts with a mark in the person's directory room (`acct1/{userId}`,
 * deletion-mark.ts), which every request, token refresh and open socket asks
 * about its sign-in (ended-sessions.ts). From then on the answer is that it
 * has ended, for any sign-in and any machine's token, and it stays so: the
 * mark is all that is left there in the end.
 *
 * The work is a Workflow. Each step can run again, and a failure is retried
 * for a week. Its parameters hold the user's id: Cloudflare forgets them a
 * month after it ends.
 */
import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import type { Verified } from "./auth";
import { botIndexStub } from "./bot/bot-index";
import { cloudIndexStub } from "./cloud/cloud-index";
import { DELETION_ID_RE } from "./deletion-mark";
import { AUTH_USER_HEADER, type Env } from "./env";
import { json, readJsonBody } from "./http";
import { eraseRoom, type OwnedRoom, type RoomKind } from "./owned-rooms";
import { ticketRoomName } from "./tickets";
import { deleteUser, leaveWorkspace, signInBegan, workspacesOf } from "./workos-delete";

export interface DeletionParams {
  readonly userId: string;
}

/** How long after signing in a person may delete their account. */
export const FRESH_MS = 10 * 60_000;
export const CONFIRM = "delete my account";
/** Nobody's sign-in is trusted longer than a minute without asking
 * (`SESSION_CHECK_MS`); after this, nothing of the person's is written. */
const SETTLE = "2 minutes";
/** Rooms erased at a time. */
const ROOMS_AT_ONCE = 8;
const BLOB_PAGES_PER_STEP = 20;

/** A week of tries, minutes and then hours apart. */
const STEP = { retries: { limit: 50, delay: "8 minutes", backoff: "linear" }, timeout: "5 minutes" } as const;

const directory = (env: Pick<Env, "REGISTRY_ROOMS">, userId: string, path: string, body?: unknown): Promise<Response> =>
  env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${userId}`)).fetch(`https://registry/account-devices/deletion${path}`, {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
    body: JSON.stringify(body ?? {})
  });

const answered = async <T>(what: string, res: Response): Promise<T> => {
  if (!res.ok) throw new Error(`${what}: HTTP ${res.status}`);
  return (await res.json()) as T;
};

const enabled = (env: Env): boolean => env.ACCOUNT_DELETION === "on" && env.ACCOUNT_DELETE !== undefined;

/** Whether `auth` signed in just now. Local dev has no sign-ins to ask about. */
const justSignedIn = async (env: Env, auth: Verified, now: number): Promise<boolean> => {
  if (env.AUTH_MODE === "dev") return auth.sessionId !== undefined;
  if (!env.WORKOS_API_KEY || !auth.sessionId) return false;
  const began = await signInBegan(env.WORKOS_API_KEY, auth.userId, auth.sessionId);
  return began !== undefined && now - began < FRESH_MS;
};

/** `GET /account/deletion/{id}`, before the bearer gate. */
export const deletionStatusRoute = async (request: Request, env: Env, url: URL): Promise<Response | undefined> => {
  const [root, what, id, ...rest] = url.pathname.split("/").filter(Boolean);
  if (root !== "account" || what !== "deletion" || id === undefined) return undefined;
  if (!enabled(env) || rest.length > 0 || request.method !== "GET" || !DELETION_ID_RE.test(id)) return json({ error: "not_found" }, 404);
  try {
    const { status } = await (await env.ACCOUNT_DELETE!.get(id)).status();
    if (status === "unknown") return json({ error: "not_found" }, 404);
    return json({ state: status === "complete" ? "done" : status === "errored" || status === "terminated" ? "failed" : "running" });
  } catch (e) {
    // The binding throws for an id it doesn't know.
    if (/not.?found/i.test(String(e))) return json({ error: "not_found" }, 404);
    console.warn("account deletion: status failed", String(e));
    return json({ error: "unavailable" }, 503);
  }
};

/** `POST /account/deletion`. */
export const deletionRoute = async (request: Request, env: Env, auth: Verified, url: URL): Promise<Response | undefined> => {
  if (url.pathname !== "/account/deletion") return undefined;
  if (!enabled(env)) return json({ error: "not_found" }, 404);
  if (auth.kind !== "user") return json({ error: "forbidden" }, 403);
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);
  const body = (await readJsonBody(request, 1024)) as { confirm?: unknown } | undefined;
  if (body?.confirm !== CONFIRM) return json({ error: "bad_request", message: "Confirm that the account should be deleted." }, 400);
  try {
    if (!(await justSignedIn(env, auth, Date.now()))) {
      return json({ error: "sign_in_again", message: "Sign in again to delete your account." }, 403);
    }
    // The workflow first, since it also sets the mark: with the mark alone,
    // the person could neither sign in nor try again.
    const id = crypto.randomUUID();
    await env.ACCOUNT_DELETE!.create({ id, params: { userId: auth.userId } });
    try {
      return json({ id: await markAccount(env, auth.userId, id) }, 202);
    } catch (e) {
      console.warn("account deletion: left the mark to the workflow", String(e));
      return json({ id }, 202);
    }
  } catch (e) {
    console.error("account deletion: start failed", String(e));
    return json({ error: "unavailable", message: "Your account couldn’t be deleted just now. Try again." }, 503);
  }
};

/** Mark the account as going; the id of the deletion that does it, which is
 * another one's when that came first. */
const markAccount = async (env: Env, userId: string, id: string): Promise<string> =>
  (await answered<{ id: string }>("marking the account", await directory(env, userId, "/start", { id }))).id;

/** Delete every object under `blob/{userId}/`, some pages at a time; whether
 * more are left. */
export const deleteBlobs = async (bucket: R2Bucket, userId: string, pages = BLOB_PAGES_PER_STEP): Promise<boolean> => {
  for (let i = 0; i < pages; i++) {
    // Each page is gone before the next is read, so every read starts anew.
    const { objects } = await bucket.list({ prefix: `blob/${userId}/`, limit: 1000 });
    if (objects.length === 0) return false;
    await bucket.delete(objects.map((object) => object.key));
  }
  return true;
};

export class AccountDeletionWorkflow extends WorkflowEntrypoint<Env, DeletionParams> {
  override async run(event: WorkflowEvent<DeletionParams>, step: WorkflowStep): Promise<void> {
    const { userId } = event.payload;
    const { WORKOS_API_KEY: apiKey, AUTH_MODE: mode } = this.env;
    if (!apiKey && mode !== "dev") throw new Error("WORKOS_API_KEY isn't set");
    // Started twice: the other one does it.
    if ((await step.do("mark", STEP, () => markAccount(this.env, userId, event.instanceId))) !== event.instanceId) return;
    await step.sleep("settle", SETTLE);

    const member = await step.do("workspaces", STEP, async () => (apiKey ? workspacesOf(apiKey, userId) : []));
    const orgs = await step.do("known-workspaces", STEP, async () => {
      const { orgs: seen } = await answered<{ orgs: string[] }>("reading the workspaces", await directory(this.env, userId, "/orgs"));
      return [...new Set([...member, ...seen, ...((await cloudIndexStub(this.env)?.orgsOf(userId)) ?? [])])];
    });
    await step.do("indexes", STEP, async () => {
      await botIndexStub(this.env)?.forgetPerson(userId);
      await cloudIndexStub(this.env)?.forgetHooks(userId);
    });
    await this.rooms(step, "rooms", userId);
    await this.namedRooms(step, "named-rooms", userId, orgs);
    for (let i = 1; await step.do(`blobs-${i}`, STEP, () => deleteBlobs(this.env.BLOBS, userId)); i++);

    if (apiKey) {
      for (const org of member) await step.do(`leave-${org}`, STEP, () => leaveWorkspace(apiKey, userId, org));
      await step.do("user", STEP, () => deleteUser(apiKey, userId));
    }

    // Once more: an alarm that was already writing a room's backup when the
    // room was erased has finished by now.
    await this.rooms(step, "rooms-again", userId);
    await this.namedRooms(step, "named-rooms-again", userId, orgs);
    await step.do("directory", STEP, async () => {
      await answered("emptying the directory", await directory(this.env, userId, "/finish"));
    });
  }

  /** Erase the rooms named by workspace and person, listed or not, and the
   * person's connection tickets. */
  private async namedRooms(step: WorkflowStep, name: string, userId: string, orgs: readonly string[]): Promise<void> {
    const env = this.env;
    const named = (kind: RoomKind, ns: DurableObjectNamespace, room: string): OwnedRoom => ({ kind, id: ns.idFromName(room).toString() });
    for (const org of orgs) {
      await step.do(`${name}-${org}`, STEP, async () => {
        await Promise.all(
          [
            named("registry", env.REGISTRY_ROOMS, `reg1/${org}/${userId}`),
            named("preview", env.PREVIEW_ROOMS, `preview1/${org}/${userId}`),
            ...(env.SESSION_ROOMS ? ["ws3", "ws4"].map((ws) => named("session", env.SESSION_ROOMS, `${ws}/${org}/${userId}`)) : [])
          ].map((room) => eraseRoom(env, room, userId))
        );
      });
    }
    await step.do(`${name}-tickets`, STEP, async () => eraseRoom(env, named("registry", env.REGISTRY_ROOMS, await ticketRoomName(userId)), userId));
  }

  /** Erase every room on the person's list. The list stays until the end. */
  private async rooms(step: WorkflowStep, name: string, userId: string): Promise<void> {
    let after: OwnedRoom | undefined;
    for (let i = 1; ; i++) {
      const last: OwnedRoom | null = await step.do(`${name}-${i}`, STEP, async () => {
        const { rooms } = await answered<{ rooms: OwnedRoom[] }>("reading the rooms", await directory(this.env, userId, "/rooms", { after }));
        for (let at = 0; at < rooms.length; at += ROOMS_AT_ONCE) {
          await Promise.all(rooms.slice(at, at + ROOMS_AT_ONCE).map((room) => eraseRoom(this.env, room, userId)));
        }
        return rooms.at(-1) ?? null;
      });
      if (last === null) return;
      after = last;
    }
  }
}
