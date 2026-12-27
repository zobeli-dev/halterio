/**
 * Deleting an account: the work (docs/design/account-deletion.md §5).
 *
 * It starts with a mark in the person's directory room (`acct1/{userId}`,
 * deletion-mark.ts), which every request, token refresh and open socket asks
 * about its sign-in (ended-sessions.ts). From then on the answer is that it
 * has ended, for any sign-in and any machine's token, and no room becomes
 * theirs any more (owned-rooms.ts). The mark is all that is left there in the
 * end.
 *
 * Each step can run again, and a failure is retried for a week. The
 * parameters hold the user's id: Cloudflare forgets them a month after it
 * ends.
 */
import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { MAX_UPLOAD_MS } from "./blob-route";
import { botIndexStub } from "./bot/bot-index";
import { cloudAccountStub } from "./cloud/cloud-account-stub";
import { cloudIndexStub } from "./cloud/cloud-index";
import type { MachineLeft } from "./cloud/leaving";
import { mapLimit } from "./cloud/pace";
import { SESSION_CHECK_MS } from "./ended-sessions";
import { AUTH_USER_HEADER, type Env } from "./env";
import { backupsOf, eraseRoom, type OwnedRoom, type RoomKind } from "./owned-rooms";
import { ticketRoomName } from "./tickets";
import { deleteUser, leaveWorkspace, settleWorkspace, workspacesOf } from "./workos-delete";

export interface DeletionParams {
  readonly userId: string;
  /** The Cloud machines that stay in the person's own accounts. */
  readonly keep: readonly string[];
}

export interface DeletionResult {
  /** Another deletion of the same account does it. */
  readonly by?: string;
  /** Cloud machines that couldn't be deleted. */
  readonly left?: readonly MachineLeft[];
}

/** What was let in just before the mark is over by then: an answer about a
 * sign-in counts for a minute, an upload ends in two, and connecting a Cloud
 * provider in the browser in ten (compute-flow.ts in the vault). */
const SETTLE = Math.max(SESSION_CHECK_MS + MAX_UPLOAD_MS, 10 * 60_000) + 60_000;
/** Something still at work when its room was emptied (a backup) has ended. */
const LAST_WRITES = "1 minute";
/** Rooms at a time. */
const ROOMS_AT_ONCE = 10;
const BLOB_PAGES_PER_STEP = 20;
/** Looks at machines that are being deleted: ten minutes' worth, then six
 * hours'. After that the person is told what is left. */
const QUICK_LOOKS = 20;
const LOOKS = QUICK_LOOKS + 36;

/** A week of tries, minutes and then hours apart. */
const STEP = { retries: { limit: 50, delay: "8 minutes", backoff: "linear" }, timeout: "5 minutes" } as const;

const directory = async <T>(env: Pick<Env, "REGISTRY_ROOMS">, userId: string, what: string, body: unknown = {}): Promise<T> => {
  const res = await env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${userId}`)).fetch(`https://registry/account-devices/deletion/${what}`, {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
    body: JSON.stringify(body)
  });
  if (!res.ok) throw new Error(`the directory's ${what}: HTTP ${res.status}`);
  return (await res.json()) as T;
};

/** Mark the account as going; the id of the deletion that does it, which is
 * another one's when that came first. */
export const markAccount = async (env: Env, userId: string, id: string): Promise<string> => (await directory<{ id: string }>(env, userId, "start", { id })).id;

/** The workspaces the person's devices were last used in. */
export const workspacesSeen = async (env: Env, userId: string): Promise<string[]> => (await directory<{ orgs: string[] }>(env, userId, "orgs")).orgs;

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
  override run(event: WorkflowEvent<DeletionParams>, step: WorkflowStep): Promise<DeletionResult> {
    return new AccountDeletion(this.env, step, event.payload).run(event.instanceId);
  }
}

export class AccountDeletion {
  /** Objects of erased rooms in R2. */
  private readonly backups: string[] = [];
  /** Reads of the person's list. */
  private round = 0;

  constructor(
    private readonly env: Env,
    private readonly step: Pick<WorkflowStep, "do" | "sleep">,
    private readonly params: DeletionParams
  ) {}

  async run(id: string): Promise<DeletionResult> {
    const { env, step } = this;
    const { userId } = this.params;
    // Local dev has no WorkOS, whatever keys are around.
    const apiKey = env.AUTH_MODE === "dev" ? undefined : env.WORKOS_API_KEY;
    if (!apiKey && env.AUTH_MODE !== "dev") throw new Error("WORKOS_API_KEY isn't set");
    const by = await step.do("mark", STEP, () => markAccount(env, userId, id));
    if (by !== id) return { by };
    await step.sleep("settle", SETTLE);

    const workspaces = await step.do("workspaces", STEP, async () => (apiKey ? workspacesOf(apiKey, userId) : []));
    const orgs = await step.do("known-workspaces", STEP, async () => [
      ...new Set([...workspaces.map((w) => w.orgId), ...(await workspacesSeen(env, userId)), ...((await cloudIndexStub(env)?.orgsOf(userId)) ?? [])])
    ]);
    await step.do("indexes", STEP, async () => {
      await botIndexStub(env)?.forgetPerson(userId);
      await cloudIndexStub(env)?.forgetHooks(userId);
    });
    const left = await this.cloud(orgs);
    await this.erase("named-rooms", await this.namedRooms(orgs));
    await this.listedRooms();

    if (apiKey) {
      for (const workspace of workspaces) await step.do(`leave-${workspace.orgId}`, STEP, () => leaveWorkspace(apiKey, userId, workspace));
      await step.do("user", STEP, () => deleteUser(apiKey, userId));
      for (const workspace of workspaces) await step.do(`settle-${workspace.orgId}`, STEP, () => settleWorkspace(apiKey, userId, workspace));
    }

    // Not while its list has a room: one from before the list may have been
    // added since.
    const finish = () => step.do(`finish-${this.round}`, STEP, async () => (await directory<{ finished: boolean }>(env, userId, "finish")).finished);
    while (!(await finish())) await this.listedRooms();
    await step.sleep("last-writes", LAST_WRITES);
    for (let at = 0; at < this.backups.length; at += 1000) {
      await step.do(`backups-${at}`, STEP, () => env.BLOBS.delete(this.backups.slice(at, at + 1000)));
    }
    for (let i = 1; await step.do(`blobs-${i}`, STEP, () => deleteBlobs(env.BLOBS, userId)); i++);
    return left.length > 0 ? { left } : {};
  }

  /** The person's machines as they chose, while the connections still work;
   * then all that is kept of their Cloud. What couldn't be deleted. */
  private async cloud(orgs: readonly string[]): Promise<readonly MachineLeft[]> {
    const { env, step } = this;
    const { userId, keep } = this.params;
    let left: readonly MachineLeft[] = [];
    for (let i = 1; env.CLOUD_ACCOUNTS; i++) {
      const looks = await step.do(`machines-${i}`, STEP, () => Promise.all(orgs.map((orgId) => cloudAccountStub(env, orgId, userId)!.leave({ orgId, userId }, keep))));
      left = looks.flatMap((look) => look.left);
      if (i === LOOKS || !looks.some((look) => look.pending)) break;
      await step.sleep(`machines-wait-${i}`, i < QUICK_LOOKS ? "30 seconds" : "10 minutes");
    }
    await step.do("cloud", STEP, async () => {
      await Promise.all(orgs.map((orgId) => cloudAccountStub(env, orgId, userId)?.erase({ orgId, userId })));
      await cloudIndexStub(env)?.forgetPerson(userId);
    });
    await step.do("vault", STEP, async () => {
      const gone = await env.VAULT?.forgetPerson({ userId, orgId: orgs[0] ?? "", kind: "user" });
      if (gone && !gone.ok) throw new Error(`the vault: ${gone.error}`);
    });
    return left;
  }

  /** The rooms named by workspace and person, listed or not, and the person's
   * connection tickets. */
  private async namedRooms(orgs: readonly string[]): Promise<OwnedRoom[]> {
    const env = this.env;
    const { userId } = this.params;
    const named = (kind: RoomKind, ns: DurableObjectNamespace, room: string): OwnedRoom => ({ kind, id: ns.idFromName(room).toString() });
    return [
      ...orgs.flatMap((org) => [
        named("registry", env.REGISTRY_ROOMS, `reg1/${org}/${userId}`),
        named("preview", env.PREVIEW_ROOMS, `preview1/${org}/${userId}`),
        ...(env.SESSION_ROOMS ? ["ws3", "ws4"].map((ws) => named("session", env.SESSION_ROOMS, `${ws}/${org}/${userId}`)) : [])
      ]),
      named("registry", env.REGISTRY_ROOMS, await ticketRoomName(userId))
    ];
  }

  /** Empty every room on the person's list. */
  private async listedRooms(): Promise<void> {
    const { env, step } = this;
    const { userId } = this.params;
    for (;;) {
      const name = `rooms-${++this.round}`;
      const rooms = await step.do(name, STEP, async () => (await directory<{ rooms: OwnedRoom[] }>(env, userId, "rooms")).rooms);
      if (rooms.length === 0) return;
      await this.erase(name, rooms);
    }
  }

  /** Empty `rooms`, and take them off the list. Their backups are written
   * down first: some rooms alone know where theirs are. */
  private async erase(name: string, rooms: readonly OwnedRoom[]): Promise<void> {
    const { env, step } = this;
    const { userId } = this.params;
    this.backups.push(...(await step.do(`${name}-backups`, STEP, async () => (await mapLimit(rooms, ROOMS_AT_ONCE, (room) => backupsOf(env, room, userId))).flat())));
    await step.do(`${name}-erase`, STEP, async () => {
      await mapLimit(rooms, ROOMS_AT_ONCE, (room) => eraseRoom(env, room, userId));
      await directory(env, userId, "erased", { rooms });
    });
  }
}
