/**
 * What the Worker, the work and the Clouds ask of a person's directory room
 * (`acct1/{userId}`) about deleting their account. The room's own side is
 * deletion-mark.ts.
 */
import { AUTH_USER_HEADER, type Env } from "./env";

type Rooms = Pick<Env, "REGISTRY_ROOMS">;

/** One of the room's `/deletion/` steps. */
export const askDirectory = async <T>(env: Rooms, userId: string, what: string, body: unknown = {}): Promise<T> => {
  const res = await env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${userId}`)).fetch(`https://registry/account-devices/deletion/${what}`, {
    method: "POST",
    headers: { [AUTH_USER_HEADER]: userId, "content-type": "application/json" },
    body: JSON.stringify(body)
  });
  if (!res.ok) throw new Error(`the directory's ${what}: HTTP ${res.status}`);
  return (await res.json()) as T;
};

/** Ask for deletion `id` to be the one that may begin. The answer names the
 * one that is: another, when that came first, which may have `started`. No
 * name: `id` was used before, and is no other deletion's any more. */
export const claimDeletion = (env: Rooms, userId: string, id: string): Promise<{ id?: string; started?: true }> => askDirectory(env, userId, "claim", { id });

/** `id` doesn't begin: from now on it can't, whoever asks. False: it already
 * has. */
export const dropClaim = async (env: Rooms, userId: string, id: string): Promise<boolean> => {
  const { started } = await askDirectory<{ started?: boolean }>(env, userId, "drop", { id });
  // A room that still runs the code from before doesn't say.
  if (started === undefined) throw new Error("the directory's drop: it didn't say whether it has begun");
  return !started;
};

/** Mark the account as going, by deletion `id`; whether it is. Not if that
 * had no claim any more. */
export const markAccount = async (env: Rooms, userId: string, id: string): Promise<boolean> => (await askDirectory<{ id?: string }>(env, userId, "start", { id })).id === id;

/** `claimed`: it may begin still. `gone`: it never will. */
export type DeletionState = "claimed" | "started" | "gone";
export const deletionState = async (env: Rooms, userId: string, id: string): Promise<DeletionState> => (await askDirectory<{ state: DeletionState }>(env, userId, "state", { id })).state;

/** The workspaces the person's devices were last used in. */
export const workspacesSeen = async (env: Rooms, userId: string): Promise<string[]> => (await askDirectory<{ orgs: string[] }>(env, userId, "orgs")).orgs;
