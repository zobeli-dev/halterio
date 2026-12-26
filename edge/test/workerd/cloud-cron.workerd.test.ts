import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { PURGE_RETIRED_MIGRATION, purgeRetiredVaultLogins, scanOrphans } from "../../src/cloud/cron";
import { CLOUD_INDEX_NAME } from "../../src/cloud/cloud-index";
import type { Env } from "../../src/env";
import { boatControl, newUser } from "./cloud-helpers";

const ALPHABET = "23456789abcdefghjkmnpqrstuvwxyz";
const boatId = () =>
  `bx_${Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => ALPHABET[b % ALPHABET.length]).join("")}`;
const DAY = 86_400_000;

const index = () => env.CLOUD_INDEX.get(env.CLOUD_INDEX.idFromName(CLOUD_INDEX_NAME));

describe("orphans in Halterio's own Boat account", () => {
  it("flags machines no user has (once they are old enough), clears them on registration, and never looks into a person's account", async () => {
    const stale = boatId();
    const young = boatId();
    await boatControl("__extra", { id: stale, state: "idle", createdAt: new Date(Date.now() - 2 * DAY).toISOString() });
    await boatControl("__extra", { id: young, state: "idle", createdAt: new Date().toISOString() });
    const owned = boatId();
    const theirs = boatId();
    const createdAt = new Date(Date.now() - 2 * DAY).toISOString();
    await boatControl("__extra", { id: owned, state: "idle", createdAt });
    await boatControl("__extra", { id: theirs, state: "idle", createdAt, account: newUser().userId });
    await index().register({ orgId: "org1", userId: newUser().userId, sandboxes: [{ provider: "boat", sandboxId: owned }] });

    const found = await scanOrphans(env as unknown as Env, Date.now());
    expect(found).toContain(`boat/${stale}`);
    expect(found).not.toContain(`boat/${young}`);
    expect(found).not.toContain(`boat/${owned}`);
    expect(found).not.toContain(`boat/${theirs}`);
    expect(await index().orphans()).toEqual(
      expect.arrayContaining([expect.objectContaining({ provider: "boat", sandboxId: stale, state: "ready" })])
    );

    await index().register({ orgId: "org1", userId: "late", sandboxes: [{ provider: "boat", sandboxId: stale }] });
    expect((await index().orphans()).some((o) => o.sandboxId === stale)).toBe(false);
  });
});

describe("retired vault logins", () => {
  const purgeCalls = async () => (await env.VAULT.calls()).filter((c) => c.method === "purgeRetired");
  const resetSweep = () =>
    runInDurableObject(index(), (_instance, state) => {
      state.storage.sql.exec("DELETE FROM migrations WHERE name = ?", PURGE_RETIRED_MIGRATION);
    });

  it("asks the vault once per Cloud user, retries after a failure, then stops", async () => {
    await resetSweep();
    const e = env as unknown as Env;
    const ok = { orgId: "org1", userId: `purge-${crypto.randomUUID()}` };
    const down = { orgId: "org1", userId: `vault-down-${crypto.randomUUID()}` };
    const before = (await purgeCalls()).length;

    // One user's vault call fails: not marked done, so the next hour retries.
    expect(await purgeRetiredVaultLogins(e, [ok, down, ok], 1)).toEqual({ users: 2, removed: 2, failed: 1 });
    expect(await index().migrationDone(PURGE_RETIRED_MIGRATION)).toBeUndefined();
    const calls = (await purgeCalls()).slice(before);
    expect(calls.map((c) => c.args)).toEqual(
      expect.arrayContaining([[{ ...ok, kind: "user" }], [{ ...down, kind: "user" }]])
    );
    expect(calls).toHaveLength(2);

    // Everyone succeeds: marked done, and later runs call nothing.
    expect(await purgeRetiredVaultLogins(e, [ok], 2)).toEqual({ users: 1, removed: 2, failed: 0 });
    expect(await index().migrationDone(PURGE_RETIRED_MIGRATION)).toBe(2);
    const settled = (await purgeCalls()).length;
    expect(await purgeRetiredVaultLogins(e, [ok, down], 3)).toBeUndefined();
    expect((await purgeCalls()).length).toBe(settled);
  });
});
