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
 * Each step can run again, and a failure is retried for a week. All of it can
 * be started over too, which forgets what the steps answered: what can't be
 * found any more by then is in the directory room's notes (deletion-mark.ts).
 * The parameters hold the user's id: Cloudflare forgets them a month after it
 * ends.
 */
import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { botIndexStub } from "./bot/bot-index";
import { cloudAccountStub } from "./cloud/cloud-account-stub";
import { cloudIndexStub } from "./cloud/cloud-index";
import type { Choice, Hold, MachineLeft } from "./cloud/leaving";
import { mapLimit } from "./cloud/pace";
import { NOTES_AT_ONCE, type Note, type NoteKind } from "./deletion-mark";
import { SESSION_CHECK_MS } from "./ended-sessions";
import { AUTH_USER_HEADER, type Env } from "./env";
import { MAX_BODY_MS } from "./http";
import { backupsOf, eraseRoom, type OwnedRoom, type RoomKind } from "./owned-rooms";
import { ticketRoomName } from "./tickets";
import { deleteUser, leaveWorkspace, settleWorkspace, workspacesOf, type LeavingWorkspace } from "./workos-delete";

export interface DeletionParams {
  readonly userId: string;
  /** The workspaces they had when they asked. */
  readonly orgs: readonly string[];
  /** What becomes of their Cloud machines. */
  readonly machines: Choice;
}

export interface DeletionResult {
  /** Another deletion of the same account does it. */
  readonly by?: string;
  /** Cloud machines that are still at their provider, though the person
   * didn't say to keep them. */
  readonly left?: readonly MachineLeft[];
}

/** What was let in just before the mark is over by then: an answer about a
 * sign-in counts for a minute, a request's body is in after two, and
 * connecting a Cloud provider in the browser takes ten (compute-flow.ts in
 * the vault). */
const SETTLE = Math.max(SESSION_CHECK_MS + MAX_BODY_MS, 10 * 60_000) + 60_000;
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

/** Hold the person's Clouds (leaving.ts); whether the answers fit each. */
export const holdClouds = async (env: Env, userId: string, clouds: readonly { readonly orgId: string; readonly hold: Hold }[]): Promise<boolean> => {
  // All of them are through before anybody lets go of one again.
  const held = await Promise.allSettled(clouds.map(async ({ orgId, hold }) => (await cloudAccountStub(env, orgId, userId)?.hold({ orgId, userId }, hold)) ?? true));
  for (const one of held) if (one.status === "rejected") throw one.reason;
  return held.every((one) => one.status === "fulfilled" && one.value);
};

/** The deletion `id` doesn't begin. A Cloud that can't be told lets go of it
 * by itself within the hour. */
export const releaseClouds = async (env: Env, userId: string, orgs: readonly string[], id: string): Promise<void> => {
  const told = await Promise.allSettled(orgs.map((orgId) => cloudAccountStub(env, orgId, userId)?.release({ orgId, userId }, id)));
  for (const one of told) if (one.status === "rejected") console.warn("account deletion: a Cloud is still held", String(one.reason));
};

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
    // First of all, and by itself: nothing else has to work for the machines
    // they keep to be safe. From here on it is for good.
    const hold: Hold = { id, choice: this.params.machines };
    await step.do("hold", STEP, () => holdClouds(env, userId, this.params.orgs.map((orgId) => ({ orgId, hold }))));
    const by = await step.do("mark", STEP, () => markAccount(env, userId, id));
    if (by !== id) return { by };
    await step.sleep("settle", SETTLE);

    const { orgs, workspaces } = await step.do("workspaces", STEP, () => this.workspaces(apiKey));
    await step.do("indexes", STEP, async () => {
      await botIndexStub(env)?.forgetPerson(userId);
      await cloudIndexStub(env)?.forgetHooks(userId);
    });
    await this.cloud(orgs, hold);
    await this.erase("named-rooms", await this.namedRooms(orgs));
    await this.listedRooms();

    if (apiKey) {
      for (const { orgId } of workspaces) await step.do(`leave-${orgId}`, STEP, () => leaveWorkspace(apiKey, userId, orgId));
      await step.do("user", STEP, () => deleteUser(apiKey, userId));
      for (const { orgId, invited } of workspaces) if (!invited) await step.do(`settle-${orgId}`, STEP, () => settleWorkspace(apiKey, userId, orgId));
    }

    // Not while its list has a room: one from before the list may have been
    // added since.
    const finish = () => step.do(`finish-${this.round}`, STEP, async () => (await directory<{ finished: boolean }>(env, userId, "finish")).finished);
    while (!(await finish())) await this.listedRooms();
    await step.sleep("last-writes", LAST_WRITES);
    for (let i = 1; await step.do(`backups-${i}`, STEP, () => this.deleteBackups()); i++);
    for (let i = 1; await step.do(`blobs-${i}`, STEP, () => deleteBlobs(env.BLOBS, userId)); i++);
    const left = await step.do("left", STEP, async () => (await this.notes("left")).map((note) => JSON.parse(note.value) as MachineLeft));
    await step.do("forget-notes", STEP, () => directory<{ ok: boolean }>(env, userId, "forget-notes"));
    return left.length > 0 ? { left } : {};
  }

  private async note(kind: NoteKind, notes: readonly Note[]): Promise<void> {
    for (let at = 0; at < notes.length; at += NOTES_AT_ONCE) {
      await directory(this.env, this.params.userId, "note", { kind, notes: notes.slice(at, at + NOTES_AT_ONCE) });
    }
  }

  private async someNotes(kind: NoteKind, after = ""): Promise<Note[]> {
    return (await directory<{ notes: Note[] }>(this.env, this.params.userId, "notes", { kind, after })).notes;
  }

  private async notes(kind: NoteKind): Promise<Note[]> {
    const all: Note[] = [];
    for (;;) {
      const some = await this.someNotes(kind, all.at(-1)?.id);
      all.push(...some);
      if (some.length < NOTES_AT_ONCE) return all;
    }
  }

  /** Every workspace that may hold something of theirs, and those they are in
   * or invited to at WorkOS, or were when this ran before. */
  private async workspaces(apiKey: string | undefined): Promise<{ orgs: string[]; workspaces: LeavingWorkspace[] }> {
    const { env } = this;
    const { userId, orgs } = this.params;
    const now = apiKey ? await workspacesOf(apiKey, userId) : [];
    const found = new Map<string, LeavingWorkspace | null>();
    for (const orgId of [...orgs, ...(await workspacesSeen(env, userId)), ...((await cloudIndexStub(env)?.orgsOf(userId)) ?? [])]) found.set(orgId, null);
    for (const { id, value } of await this.notes("workspace")) found.set(id, JSON.parse(value) as LeavingWorkspace | null);
    for (const workspace of now) {
      // Once in it, always: they may have left it already.
      found.set(workspace.orgId, { ...workspace, invited: workspace.invited && found.get(workspace.orgId)?.invited !== false });
    }
    await this.note("workspace", [...found].map(([id, value]) => ({ id, value: JSON.stringify(value) })));
    return { orgs: [...found.keys()], workspaces: [...found.values()].filter((w) => w !== null) };
  }

  /** The erased rooms' objects, some at a time; whether more are left. */
  private async deleteBackups(): Promise<boolean> {
    const some = await this.someNotes("backup");
    if (some.length === 0) return false;
    await this.env.BLOBS.delete(some.map((note) => note.id));
    await directory(this.env, this.params.userId, "drop-notes", { kind: "backup", notes: some });
    return true;
  }

  /** The person's machines as they chose, while the connections still work;
   * then all that is kept of their Cloud. */
  private async cloud(orgs: readonly string[], hold: Hold): Promise<void> {
    const { env, step } = this;
    const { userId } = this.params;
    let left: readonly MachineLeft[] = [];
    for (let i = 1; env.CLOUD_ACCOUNTS; i++) {
      const looks = await step.do(`machines-${i}`, STEP, () => Promise.all(orgs.map((orgId) => cloudAccountStub(env, orgId, userId)!.leave({ orgId, userId }, hold))));
      left = looks.flatMap((look) => look.left);
      if (i === LOOKS || !looks.some((look) => look.pending)) break;
      await step.sleep(`machines-wait-${i}`, i < QUICK_LOOKS ? "30 seconds" : "10 minutes");
    }
    await step.do("cloud", STEP, async () => {
      // Before the records of them go.
      await this.note("left", left.map((machine) => ({ id: `${machine.provider}/${machine.id}`, value: JSON.stringify(machine) })));
      await Promise.all(orgs.map((orgId) => cloudAccountStub(env, orgId, userId)?.erase({ orgId, userId })));
      await cloudIndexStub(env)?.forgetPerson(userId);
    });
    await step.do("vault", STEP, async () => {
      const gone = await env.VAULT?.forgetPerson({ userId, orgId: orgs[0] ?? "", kind: "user" });
      if (gone && !gone.ok) throw new Error(`the vault: ${gone.error}`);
    });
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
    await step.do(`${name}-backups`, STEP, async () => {
      const keys = (await mapLimit(rooms, ROOMS_AT_ONCE, (room) => backupsOf(env, room, userId))).flat();
      await this.note("backup", keys.map((id) => ({ id, value: "" })));
    });
    await step.do(`${name}-erase`, STEP, async () => {
      await mapLimit(rooms, ROOMS_AT_ONCE, (room) => eraseRoom(env, room, userId));
      await directory(env, userId, "erased", { rooms });
    });
  }
}
