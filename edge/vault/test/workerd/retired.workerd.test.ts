/**
 * The SI3 migration (docs/design/agent-sign-in.md §3.4): subscription logins
 * an earlier vault stored (`codex`, `claude`) are deleted, nothing serves
 * them any more, and GitHub and API keys are untouched.
 *
 * The objects are seeded exactly as the previous vault left them: the same
 * object names, its tables, sealed envelopes under the test KEK, canary rows,
 * and (for one) the pre-accounts `record` layout.
 */
import { env, exports } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RETIRED_PROVIDERS, type RetiredProviderId } from "../../src/api";
import { loadKeyring, recordAad, sealJson } from "../../src/crypto";
import { accountStub, devicesStub } from "../../src/names";
import { RETIRED_MESSAGE } from "../../src/vault";
import { connectGithub, githubConnectRoutes, grantFor, json, mockUpstream, runnerCaller, setup, signedGrant, value, vault } from "./helpers";

afterEach(() => vi.restoreAllMocks());

const CLAUDE_LOGIN = {
  claudeAiOauth: {
    accessToken: "sk-ant-oat01-SECRET-access",
    refreshToken: "sk-ant-ort01-SECRET-refresh",
    expiresAt: Date.now() + 8 * 60 * 60_000,
    scopes: ["user:inference"],
    subscriptionType: "max"
  }
};
const CODEX_LOGIN = { idToken: "eyJ.id.SECRET", accessToken: "eyJ.at.SECRET", refreshToken: "rt-SECRET", lastRefresh: 1 };

/** Seed `provider`'s object for `userId` as the old vault wrote it. */
const seedRetired = async (
  userId: string,
  provider: RetiredProviderId,
  logins: number,
  options: { readonly legacyRecord?: boolean } = {}
) => {
  const keyring = await loadKeyring(env);
  const secret = provider === "claude" ? CLAUDE_LOGIN : CODEX_LOGIN;
  const envelopes = await Promise.all(
    Array.from({ length: logins }, (_, i) => sealJson(keyring, secret, recordAad(userId, provider, i + 1)))
  );
  await runInDurableObject(accountStub(env, userId, provider), (_instance, state) => {
    const sql = state.storage.sql;
    // The constructor has created the current tables already.
    sql.exec("INSERT INTO meta (key, value) VALUES ('owner', ?), ('provider', ?), ('last_generation', ?)", userId, provider, String(logins));
    if (options.legacyRecord) {
      sql.exec(
        `CREATE TABLE record (id INTEGER PRIMARY KEY CHECK (id = 1), generation INTEGER NOT NULL, status TEXT NOT NULL,
           account TEXT, authorized_devices TEXT NOT NULL, envelope TEXT NOT NULL, updated_at INTEGER NOT NULL)`
      );
      sql.exec(
        "INSERT INTO record (id, generation, status, account, authorized_devices, envelope, updated_at) VALUES (1, 1, 'connected', 'ada@example.com', '[]', ?, 1)",
        envelopes[0]!
      );
      return;
    }
    envelopes.forEach((envelope, i) => {
      sql.exec(
        `INSERT INTO accounts (slot, generation, status, kind, identity, account, profile, authorized_devices, envelope,
           created_at, updated_at, hard_expires_at, last_refresh_at, last_attempt_at, last_error, failures)
         VALUES (?, ?, 'connected', 'oauth', ?, 'ada@example.com', '{"email":"ada@example.com"}', '["cloud-1"]', ?, 1, 1, NULL, NULL, NULL, NULL, 0)`,
        `a${provider}${i}`,
        i + 1,
        `${provider}:ada${i}@example.com`,
        envelope
      );
    });
    sql.exec("INSERT INTO meta (key, value) VALUES ('active', ?)", `a${provider}0`);
    sql.exec("INSERT INTO canary (at, ok, status) VALUES (1, 1, 'refreshed')");
  });
};

/** Every user table of an object with its row count; `{}` = nothing stored. */
const tablesOf = (userId: string, provider: RetiredProviderId | "github" | "openai-key") =>
  runInDurableObject(accountStub(env, userId, provider), (_instance, state) => {
    const sql = state.storage.sql;
    const names = sql
      .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'")
      .toArray()
      .map((row) => row.name);
    return Object.fromEntries(
      names.map((name) => [name, sql.exec<{ n: number }>(`SELECT COUNT(*) AS n FROM "${name}"`).toArray()[0]!.n])
    );
  });

/** A user with an API key, GitHub, and both retired logins stored. */
const seededUser = async () => {
  const ctx = await setup();
  mockUpstream({
    ...githubConnectRoutes(),
    "https://api.github.com/user/installations?per_page=100": () =>
      json({ installations: [{ id: 5, account: { login: "octocat" }, suspended_at: null }] }),
    "https://api.github.com/app/installations/5/access_tokens": () =>
      json({ token: "ghs_after_purge", expires_at: new Date(Date.now() + 60 * 60_000).toISOString() }, 201)
  });
  value(
    await vault().putCredential(ctx.caller, "openai-key", {
      material: { key: "sk-proj-kept-0123456789" },
      authorizedDevices: [ctx.device.deviceId]
    })
  );
  await connectGithub(ctx.caller, ctx.device.deviceId);
  await seedRetired(ctx.userId, "claude", 2);
  await seedRetired(ctx.userId, "codex", 1);
  return ctx;
};

const expectKeysAndGithubWork = async (ctx: Awaited<ReturnType<typeof setup>>) => {
  expect(value(await grantFor(ctx.caller, await signedGrant(ctx.device, ctx.userId, "openai-key"))).accessToken).toBe(
    "sk-proj-kept-0123456789"
  );
  expect(
    value(await grantFor(ctx.caller, await signedGrant(ctx.device, ctx.userId, "github", undefined, "octocat/app")))
      .accessToken
  ).toBe("ghs_after_purge");
};

describe("purgeRetired", () => {
  it("deletes every stored Claude and ChatGPT login and keeps GitHub and API keys", async () => {
    const ctx = await seededUser();
    expect(await tablesOf(ctx.userId, "claude")).toMatchObject({ accounts: 2, canary: 1 });
    const keysBefore = await tablesOf(ctx.userId, "openai-key");
    const githubBefore = await tablesOf(ctx.userId, "github");

    expect(value(await vault().purgeRetired(ctx.caller))).toEqual({ removed: 3 });

    // Nothing at all is left in the retired objects: no rows, no tables.
    for (const provider of RETIRED_PROVIDERS) expect(await tablesOf(ctx.userId, provider)).toEqual({});
    expect(await tablesOf(ctx.userId, "openai-key")).toEqual(keysBefore);
    expect(await tablesOf(ctx.userId, "github")).toEqual(githubBefore);
    await expectKeysAndGithubWork(ctx);

    const audit = value(await devicesStub(env, ctx.userId).auditLog(ctx.userId));
    expect(audit.filter((entry) => entry.event === "purge_retired").map((e) => [e.provider, e.detail])).toEqual(
      expect.arrayContaining([
        ["claude", "logins=2"],
        ["codex", "logins=1"]
      ])
    );
  });

  it("is idempotent, and safe for a user who never stored a subscription login", async () => {
    const ctx = await seededUser();
    expect(value(await vault().purgeRetired(ctx.caller))).toEqual({ removed: 3 });
    expect(value(await vault().purgeRetired(ctx.caller))).toEqual({ removed: 0 });
    expect(value(await exports.VaultApi.purgeRetired(ctx.caller))).toEqual({ removed: 0 });
    for (const provider of RETIRED_PROVIDERS) expect(await tablesOf(ctx.userId, provider)).toEqual({});

    const fresh = await setup();
    expect(value(await vault().purgeRetired(fresh.caller))).toEqual({ removed: 0 });
    for (const provider of RETIRED_PROVIDERS) expect(await tablesOf(fresh.userId, provider)).toEqual({});
  });

  it("empties the pre-accounts layout too", async () => {
    const { userId, caller } = await setup();
    await seedRetired(userId, "codex", 1, { legacyRecord: true });
    expect(value(await vault().purgeRetired(caller))).toEqual({ removed: 1 });
    expect(await tablesOf(userId, "codex")).toEqual({});
  });

  it("touches only the caller's own objects", async () => {
    const a = await setup();
    const b = await setup();
    await seedRetired(a.userId, "claude", 1);
    await seedRetired(b.userId, "claude", 1);
    value(await vault().purgeRetired(a.caller));
    expect(await tablesOf(a.userId, "claude")).toEqual({});
    expect(await tablesOf(b.userId, "claude")).toMatchObject({ accounts: 1 });
  });

  it("refuses an object that belongs to someone else (a routing bug) and leaves it", async () => {
    const { userId } = await setup();
    await seedRetired(userId, "claude", 1);
    const stranger = `user_${crypto.randomUUID()}`;
    expect(await accountStub(env, userId, "claude").purgeRetired(stranger, "claude")).toMatchObject({
      ok: false,
      error: "forbidden"
    });
    expect(await accountStub(env, userId, "github").purgeRetired(userId, "github" as RetiredProviderId)).toMatchObject({
      ok: false,
      error: "bad_request"
    });
    expect(await tablesOf(userId, "claude")).toMatchObject({ accounts: 1 });
  });

  it("works behind the per-user kill switch, never for runners", async () => {
    const ctx = await seededUser();
    value(await vault().setDisabled(ctx.caller, true));
    expect(value(await vault().purgeRetired(ctx.caller))).toEqual({ removed: 3 });
    const runner = runnerCaller(ctx.userId, ctx.device.deviceId);
    expect(await vault().purgeRetired(runner)).toMatchObject({ ok: false, error: "forbidden" });
  });

  it("runs on a user's first status after the upgrade, once", async () => {
    const ctx = await seededUser();
    const status = value(await vault().status(ctx.caller));
    expect(status.connections.map((c) => c.provider).sort()).toEqual(["github", "openai-key"]);
    for (const provider of RETIRED_PROVIDERS) expect(await tablesOf(ctx.userId, provider)).toEqual({});
    expect(value(await devicesStub(env, ctx.userId).retiredPurged(ctx.userId))).toBe(true);
    await expectKeysAndGithubWork(ctx);
  });
});

describe("retired providers are refused", () => {
  it("uploads, grants and account calls answer bad_request and store nothing", async () => {
    const { userId, caller, device } = await setup();
    const retired = (provider: string) => provider as unknown as "openai-key";
    for (const provider of RETIRED_PROVIDERS) {
      const put = await vault().putCredential(caller, retired(provider), {
        material: provider === "claude" ? (CLAUDE_LOGIN as never) : ({ authJson: { tokens: {} } } as never),
        authorizedDevices: [device.deviceId]
      });
      expect(put).toMatchObject({ ok: false, error: "bad_request", message: RETIRED_MESSAGE });
      const ts = Date.now();
      const grant = await grantFor(caller, {
        provider: retired(provider),
        deviceId: device.deviceId,
        ts,
        sig: await device.grantSig(userId, retired(provider), ts)
      });
      expect(grant).toMatchObject({ ok: false, error: "bad_request", message: RETIRED_MESSAGE });
      expect(await vault().accounts(caller, retired(provider))).toMatchObject({ ok: false, error: "bad_request" });
      expect(await vault().disconnect(caller, retired(provider))).toMatchObject({ ok: false, error: "bad_request" });
    }
    // Even an object an earlier vault left behind is never served.
    await seedRetired(userId, "claude", 1);
    expect(await accountStub(env, userId, "claude").accounts(userId, retired("claude"))).toMatchObject({
      ok: false,
      error: "bad_request"
    });
  });

  it("no longer has a usage view", () => {
    expect("accountUsage" in vault()).toBe(false);
  });
});
