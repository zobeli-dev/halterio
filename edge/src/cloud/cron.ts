/**
 * The hourly walk of every Cloud account (`scheduled`, `17 * * * *`):
 *
 * - arm each CloudAccount's alarm again, in case one was lost: the alarm is
 *   what stops idle machines;
 * - once a day (the 00:17 UTC run) list the machines on Halterio's own Boat
 *   account and flag any that no user owns as an `orphan`;
 * - until it has succeeded once for everyone, delete every Cloud user's
 *   subscription logins an earlier vault stored (`purgeRetiredVaultLogins`).
 */
import type { Env } from "../env";
import { cloudIndexStub } from "./cloud-index";
import { mapLimit } from "./pace";
import { cloudAccountName } from "./policy";
import { legacyBoat, type ListedSandbox } from "./providers/boat";

/** A sandbox younger than this may simply not be registered yet (the
 * create → register window), so it is not an orphan. */
const ORPHAN_MIN_AGE_MS = 60 * 60_000;
const FANOUT = 20;

const accountStub = (env: Env, orgId: string, userId: string) => {
  const ns = env.CLOUD_ACCOUNTS!;
  return ns.get(ns.idFromName(cloudAccountName(orgId, userId)));
};

/** Machines that no user's CloudAccount ever registered. */
export const findOrphans = (
  sandboxes: readonly ListedSandbox[],
  known: ReadonlySet<string>,
  now: number
): { sandboxId: string; state: string }[] =>
  sandboxes
    .filter((s) => !known.has(s.sandboxId) && s.state !== "deleted")
    .filter((s) => s.createdAt === undefined || now - s.createdAt >= ORPHAN_MIN_AGE_MS)
    .map((s) => ({ sandboxId: s.sandboxId, state: s.state }));

/** Daily, while Halterio's own Boat account is still set up here: its
 * machines vs. the index. A person's own account is never listed: it holds
 * other things. Returns `provider/sandboxId` of every orphan found. */
export const scanOrphans = async (env: Env, now: number): Promise<string[]> => {
  const index = cloudIndexStub(env);
  const provider = legacyBoat(env);
  if (!index || !provider) return [];
  const listed: ListedSandbox[] = [];
  for await (const sandbox of provider.list()) listed.push(sandbox);
  const known = new Set(await index.knownSandboxes(provider.name));
  const found = findOrphans(listed, known, now).map((o) => ({ provider: provider.name, ...o }));
  await index.recordOrphans(found, now);
  for (const orphan of found) {
    console.log(JSON.stringify({ event: "cloud.orphan", provider: orphan.provider, sandboxId: orphan.sandboxId, state: orphan.state }));
  }
  return found.map((o) => `${o.provider}/${o.sandboxId}`);
};

export const runCloudCron = async (env: Env, scheduledTime: number): Promise<void> => {
  const index = cloudIndexStub(env);
  if (!index || !env.CLOUD_ACCOUNTS) return;
  const entries = await index.accounts();
  await mapLimit(entries, FANOUT, async (entry) => {
    try {
      await accountStub(env, entry.orgId, entry.userId).tend();
    } catch (e) {
      console.warn("cloud cron: account failed", entry.orgId, entry.userId, String(e));
    }
  });
  if (new Date(scheduledTime).getUTCHours() === 0) {
    try {
      await scanOrphans(env, scheduledTime);
    } catch (e) {
      console.warn("cloud cron: orphan scan failed", String(e));
    }
  }
  try {
    await purgeRetiredVaultLogins(env, entries, scheduledTime);
  } catch (e) {
    console.warn("cloud cron: vault purge failed", String(e));
  }
};

/** CloudIndex `migrations` row of the sweep below. */
export const PURGE_RETIRED_MIGRATION = "vault-purge-retired-v1";

/**
 * One-off sweep (docs/design/agent-sign-in.md §3.4): ask the vault to delete
 * every Cloud user's stored Claude and ChatGPT logins (`purgeRetired`, which
 * only removes, never touches GitHub or API keys, and is idempotent). Marked
 * done in CloudIndex only when every user succeeded, so a failure (an older
 * vault without the method, an outage) is retried on the next hourly run.
 * The vault also runs it for a user on their first `status`.
 */
export const purgeRetiredVaultLogins = async (
  env: Env,
  entries: readonly { readonly orgId: string; readonly userId: string }[],
  at: number
): Promise<{ readonly users: number; readonly removed: number; readonly failed: number } | undefined> => {
  const index = cloudIndexStub(env);
  const vault = env.VAULT;
  if (!index || !vault || (await index.migrationDone(PURGE_RETIRED_MIGRATION)) !== undefined) return undefined;
  const users = [...new Map(entries.map((entry) => [entry.userId, entry])).values()];
  const outcomes = await mapLimit(users, FANOUT, async (entry) => {
    try {
      const result = await vault.purgeRetired({ userId: entry.userId, orgId: entry.orgId, kind: "user" });
      if (result.ok) return result.value.removed;
      console.warn("cloud cron: vault purge refused", entry.userId, result.error, result.message);
    } catch (e) {
      console.warn("cloud cron: vault purge failed", entry.userId, String(e));
    }
    return undefined;
  });
  const failed = outcomes.filter((removed) => removed === undefined).length;
  const removed = outcomes.reduce<number>((sum, n) => sum + (n ?? 0), 0);
  console.log(JSON.stringify({ event: "cloud.purge_retired", users: users.length, removed, failed }));
  if (failed === 0) await index.markMigration(PURGE_RETIRED_MIGRATION, at, `users=${users.length} removed=${removed}`);
  return { users: users.length, removed, failed };
};
