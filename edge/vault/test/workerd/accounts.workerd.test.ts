import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { accountStub } from "../../src/names";
import { grantFor, runnerCaller, setup, signedGrant, value, vault } from "./helpers";

afterEach(() => vi.restoreAllMocks());

const ADA = "sk-proj-ada-0123456789abcdef";
const BOB = "sk-proj-bob-0123456789abcdef";

const putKey = async (ctx: Awaited<ReturnType<typeof setup>>, key: string) =>
  value(
    await vault().putCredential(ctx.caller, "openai-key", {
      material: { key },
      authorizedDevices: [ctx.device.deviceId]
    })
  );

const grantedToken = async (ctx: Awaited<ReturnType<typeof setup>>) =>
  grantFor(ctx.caller, await signedGrant(ctx.device, ctx.userId, "openai-key"));

describe("a Claude plan token", () => {
  const KEY = "sk-ant-api03-0123456789abcdef";
  const TOKEN = "sk-ant-oat01-0123456789abcdefghij";
  const put = async (ctx: Awaited<ReturnType<typeof setup>>, material: { key: string; plan?: string }) =>
    value(
      await vault().putCredential(ctx.caller, "anthropic-key", { material, authorizedDevices: [ctx.device.deviceId] })
    );
  const granted = async (ctx: Awaited<ReturnType<typeof setup>>) =>
    grantFor(ctx.caller, await signedGrant(ctx.device, ctx.userId, "anthropic-key"));

  it("sits next to an API key as its own kind, and its grant says what it is", async () => {
    const ctx = await setup();
    await put(ctx, { key: KEY });
    await put(ctx, { key: TOKEN, plan: "max" });

    const accounts = value(await vault().accounts(ctx.caller, "anthropic-key"));
    expect(accounts.map((a) => [a.account, a.active, a.kind])).toEqual([
      ["…cdef", false, "api-key"],
      ["…ghij", true, "claude-plan"]
    ]);
    expect(JSON.stringify(accounts)).not.toContain("sk-ant");
    expect(value(await granted(ctx))).toMatchObject({ accessToken: TOKEN, kind: "claude-plan", plan: "max" });

    // Back on the key, the grant is a plain key again.
    const key = accounts.find((a) => a.kind === "api-key")!;
    value(await vault().activateAccount(ctx.caller, "anthropic-key", key.slot));
    const grant = value(await granted(ctx));
    expect(grant.accessToken).toBe(KEY);
    expect(grant.kind).toBeUndefined();
    expect(grant.plan).toBeUndefined();
  });

  it("stops being granted after its year", async () => {
    const ctx = await setup();
    await put(ctx, { key: TOKEN });
    expect(value(await granted(ctx)).accessToken).toBe(TOKEN);

    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 361 * 24 * 60 * 60_000);
    const accounts = value(await vault().accounts(ctx.caller, "anthropic-key"));
    expect(accounts[0]?.status).toBe("needsReconnect");
  });
});

describe("multiple accounts per provider", () => {
  it("keeps each key as its own account; a new one becomes active", async () => {
    const ctx = await setup();
    await putKey(ctx, ADA);
    await putKey(ctx, BOB);

    const accounts = value(await vault().accounts(ctx.caller, "openai-key"));
    expect(accounts.map((a) => [a.account, a.active, a.kind])).toEqual([
      ["…cdef", false, "api-key"],
      ["…cdef", true, "api-key"]
    ]);
    expect(value(await grantedToken(ctx)).accessToken).toBe(BOB);

    // The connection summary counts them and reads from the active one.
    const status = value(await vault().status(ctx.caller));
    expect(status.connections.find((c) => c.provider === "openai-key")).toMatchObject({
      account: "…cdef",
      accounts: 2,
      hasActive: true
    });
  });

  it("the same key stored again replaces its own account, not a new one", async () => {
    const ctx = await setup();
    await putKey(ctx, ADA);
    await putKey(ctx, BOB);
    await putKey(ctx, ADA);

    const accounts = value(await vault().accounts(ctx.caller, "openai-key"));
    expect(accounts).toHaveLength(2);
    const grant = value(await grantedToken(ctx));
    expect(grant.accessToken).toBe(ADA);
    // Generations stay unique across accounts.
    expect(grant.generation).toBe(3);
    // Never anything secret in the listing.
    expect(JSON.stringify(accounts)).not.toContain("sk-proj");
  });

  it("switching picks the account grants come from; none active issues none", async () => {
    const ctx = await setup();
    await putKey(ctx, ADA);
    await putKey(ctx, BOB);
    const adaSlot = value(await vault().accounts(ctx.caller, "openai-key")).find((a) => !a.active)!.slot;

    const switched = value(await vault().activateAccount(ctx.caller, "openai-key", adaSlot));
    expect(switched.find((a) => a.active)?.slot).toBe(adaSlot);
    expect(value(await grantedToken(ctx)).accessToken).toBe(ADA);

    value(await vault().activateAccount(ctx.caller, "openai-key", null));
    const none = await grantedToken(ctx);
    expect(!none.ok && none.message).toBe("no openai-key account is active");

    const missing = await vault().activateAccount(ctx.caller, "openai-key", "a000000000");
    expect(!missing.ok && missing.error).toBe("not_found");
  });

  it("forgetting the active account leaves none active; the others stay", async () => {
    const ctx = await setup();
    await putKey(ctx, ADA);
    await putKey(ctx, BOB);
    const bobSlot = value(await vault().accounts(ctx.caller, "openai-key")).find((a) => a.active)!.slot;

    const left = value(await vault().forgetAccount(ctx.caller, "openai-key", bobSlot));
    expect(left.map((a) => a.active)).toEqual([false]);
    // Idempotent.
    expect(value(await vault().forgetAccount(ctx.caller, "openai-key", bobSlot))).toHaveLength(1);
    const none = await grantedToken(ctx);
    expect(!none.ok && none.error).toBe("not_found");
  });

  it("only users manage accounts", async () => {
    const ctx = await setup();
    const runner = runnerCaller(ctx.userId, ctx.device.deviceId);
    for (const result of [
      await vault().accounts(runner, "openai-key"),
      await vault().activateAccount(runner, "openai-key", null),
      await vault().forgetAccount(runner, "openai-key", "a000000000"),
      await vault().purgeRetired(runner)
    ]) {
      expect(!result.ok && result.error).toBe("forbidden");
    }
  });

  it("the single-record layout migrates into one active account that still opens", async () => {
    const ctx = await setup();
    await putKey(ctx, ADA);
    // Rewind the object to the old layout: one `record` row, no accounts.
    await runInDurableObject(accountStub(env, ctx.userId, "openai-key"), (instance, state) => {
      const sql = state.storage.sql;
      const row = sql.exec<Record<string, SqlStorageValue>>("SELECT * FROM accounts").toArray()[0]!;
      sql.exec(
        `CREATE TABLE record (id INTEGER PRIMARY KEY CHECK (id = 1), generation INTEGER NOT NULL, status TEXT NOT NULL,
           account TEXT, authorized_devices TEXT NOT NULL, envelope TEXT NOT NULL, updated_at INTEGER NOT NULL,
           hard_expires_at INTEGER, last_refresh_at INTEGER, last_attempt_at INTEGER, last_error TEXT,
           failures INTEGER NOT NULL DEFAULT 0)`
      );
      sql.exec(
        "INSERT INTO record (id, generation, status, account, authorized_devices, envelope, updated_at) VALUES (1, ?, ?, ?, ?, ?, ?)",
        row.generation,
        row.status,
        row.account,
        row.authorized_devices,
        row.envelope,
        row.updated_at
      );
      sql.exec("DELETE FROM accounts");
      sql.exec("DELETE FROM meta WHERE key = 'active'");
      (instance as unknown as { migrateSingleRecord(): void }).migrateSingleRecord();
      expect(sql.exec("SELECT name FROM sqlite_master WHERE name = 'record'").toArray()).toHaveLength(0);
    });

    const accounts = value(await vault().accounts(ctx.caller, "openai-key"));
    expect(accounts.map((a) => [a.account, a.active])).toEqual([["…cdef", true]]);
    // Same generation and envelope, so the same AAD: it still opens.
    const grant = value(await grantedToken(ctx));
    expect(grant).toMatchObject({ accessToken: ADA, generation: 1 });
  });
});
