import { env, exports } from "cloudflare:workers";
import { createExecutionContext, createScheduledController, runInDurableObject, waitOnExecutionContext } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import worker from "../../src/index";
import { runCanary } from "../../src/canary";
import { accountStub, devicesStub } from "../../src/names";
import { RETIRED_PROVIDERS, VAULT_PROVIDERS } from "../../src/api";
import { DEVICE_GRANT_TYPE, GITHUB_DEVICE_CODE_URL, GITHUB_TOKEN_URL, GITHUB_USER_URL } from "../../src/providers/github";
import { grantFor, json, mockUpstream, setup, signedGrant, value, vault } from "./helpers";

afterEach(() => vi.restoreAllMocks());

/** Every table of an object, flattened to one string. */
const dumpStorage = (stub: DurableObjectStub) =>
  runInDurableObject(stub, (_instance, state) => {
    const tables = state.storage.sql
      .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'")
      .toArray();
    return JSON.stringify(tables.map(({ name }) => state.storage.sql.exec(`SELECT * FROM "${name}"`).toArray()));
  });

describe("status", () => {
  it("never contains secret material (nor does the audit log or storage)", async () => {
    const { userId, caller, device } = await setup();
    const anthropicKey = "sk-ant-api03-SECRETSECRETSECRET-wxyz";
    const openaiKey = "sk-proj-SECRETSECRETSECRET-9876";
    const github = {
      access: "ghu_SECRETSECRETSECRET_gh",
      refresh: "ghr_SECRETSECRETSECRET_gh",
      installation: "ghs_SECRETSECRETSECRET_inst"
    };
    const deviceCode = "dc_SECRETSECRETSECRET_flow";
    mockUpstream({
      [GITHUB_DEVICE_CODE_URL]: () =>
        json({ device_code: deviceCode, user_code: "ABCD-EFGH", verification_uri: "https://github.com/login/device", expires_in: 900, interval: 5 }),
      [GITHUB_TOKEN_URL]: () =>
        json({ access_token: github.access, expires_in: 28800, refresh_token: github.refresh, refresh_token_expires_in: 15897600 }),
      [GITHUB_USER_URL]: () => json({ login: "octocat" }),
      "https://api.github.com/user/installations?per_page=100": () =>
        json({ installations: [{ id: 9, account: { login: "octocat" }, suspended_at: null }] }),
      "https://api.github.com/app/installations/9/access_tokens": () =>
        json({ token: github.installation, expires_at: new Date(Date.now() + 60 * 60_000).toISOString() }, 201)
    });

    const devices = [device.deviceId];
    value(await vault().putCredential(caller, "anthropic-key", { material: { key: anthropicKey }, authorizedDevices: devices }));
    value(await vault().putCredential(caller, "openai-key", { material: { key: openaiKey }, authorizedDevices: devices }));
    const start = value(await vault().githubDeviceStart(caller, devices));
    expect(value(await vault().githubDevicePoll(caller, start.flowId)).state).toBe("connected");
    for (const provider of VAULT_PROVIDERS) {
      const repo = provider === "github" ? "octocat/app" : undefined;
      value(await grantFor(caller, await signedGrant(device, userId, provider, undefined, repo)));
    }

    const status = value(await vault().status(caller));
    expect(status.available).toBe(true);
    expect(status.devices).toEqual([expect.objectContaining({ deviceId: device.deviceId, kind: "cloud" })]);
    expect(Object.fromEntries(status.connections.map((c) => [c.provider, c.account]))).toEqual({
      github: "octocat",
      "anthropic-key": "…wxyz",
      "openai-key": "…9876"
    });

    const secrets = [
      anthropicKey,
      openaiKey,
      github.access,
      github.refresh,
      github.installation,
      deviceCode,
      "SECRETSECRETSECRET"
    ];
    const audit = value(await devicesStub(env, userId).auditLog(userId));
    expect(audit.map((entry) => entry.event)).toEqual(
      expect.arrayContaining(["enroll", "upload", "github_connect", "grant"])
    );
    const surfaces: Record<string, string> = {
      status: JSON.stringify(status),
      viaEntrypoint: JSON.stringify(await exports.VaultApi.status(caller)),
      audit: JSON.stringify(audit),
      devicesStorage: await dumpStorage(devicesStub(env, userId)),
      ...Object.fromEntries(
        await Promise.all(
          [...VAULT_PROVIDERS, ...RETIRED_PROVIDERS].map(async (provider) => [
            `${provider}Storage`,
            await dumpStorage(accountStub(env, userId, provider))
          ])
        )
      )
    };
    for (const [surface, text] of Object.entries(surfaces)) {
      for (const secret of secrets) expect(text.includes(secret), `${surface} leaks ${secret.slice(0, 12)}…`).toBe(false);
    }
  });

  it("disconnect wipes the record; generations never repeat", async () => {
    const { userId, caller, device } = await setup();
    const put = () =>
      vault().putCredential(caller, "openai-key", { material: { key: "sk-proj-abcdefgh1234" }, authorizedDevices: [device.deviceId] });
    value(await put());
    const after = value(await vault().disconnect(caller, "openai-key"));
    expect(after.connections.find((c) => c.provider === "openai-key")).toBeUndefined();
    expect(await grantFor(caller, await signedGrant(device, userId, "openai-key"))).toMatchObject({
      ok: false,
      error: "not_found"
    });
    value(await put());
    expect(value(await grantFor(caller, await signedGrant(device, userId, "openai-key"))).generation).toBe(2);
    value(await vault().disconnect(caller, "openai-key"));
    value(await vault().disconnect(caller, "openai-key"));
  });
});

describe("worker surface", () => {
  it("has no HTTP surface", async () => {
    for (const path of ["/", "/vault/org/grant", "/status"]) {
      const response = await exports.default.fetch(`https://vault.internal${path}`, { method: "POST" });
      expect(response.status).toBe(404);
    }
  });
});

describe("canary", () => {
  it("force-refreshes github, checks the GitHub App, records and logs results", async () => {
    const { userId, caller, device } = await setup();
    const tokenAnswers = [
      { access_token: "ghu_first", expires_in: 28800, refresh_token: "ghr_first", refresh_token_expires_in: 15897600 },
      { access_token: "ghu_canary", expires_in: 28800, refresh_token: "ghr_canary", refresh_token_expires_in: 15897600 }
    ];
    const upstream = mockUpstream({
      [GITHUB_DEVICE_CODE_URL]: () =>
        json({ device_code: "dc", user_code: "ABCD-EFGH", verification_uri: "https://github.com/login/device", expires_in: 900, interval: 5 }),
      [GITHUB_TOKEN_URL]: () => json(tokenAnswers.shift()),
      [GITHUB_USER_URL]: () => json({ login: "octocat" }),
      "https://api.github.com/app": () => json({ slug: "halterio-test" }),
      "https://api.github.com/user/installations?per_page=100": () =>
        json({ installations: [{ id: 3, account: { login: "octocat" }, suspended_at: null }] }),
      "https://api.github.com/app/installations/3/access_tokens": () =>
        json({ token: "ghs_canary", expires_at: new Date(Date.now() + 60 * 60_000).toISOString() }, 201)
    });
    const start = value(await vault().githubDeviceStart(caller, [device.deviceId]));
    expect(value(await vault().githubDevicePoll(caller, start.flowId)).state).toBe("connected");
    const logs: string[] = [];
    vi.spyOn(console, "log").mockImplementation((line: unknown) => void logs.push(String(line)));

    const results = await runCanary({ ...env, CANARY_USER_ID: userId });
    expect(results.map(({ provider, ok, status }) => ({ provider, ok, status }))).toEqual([
      { provider: "github", ok: true, status: "refreshed" },
      { provider: "github", ok: true, status: "app_valid" }
    ]);
    const refreshes = upstream.calls.filter(
      (call) => call.url === GITHUB_TOKEN_URL && new URLSearchParams(call.body).get("grant_type") !== DEVICE_GRANT_TYPE
    );
    expect(refreshes).toHaveLength(1);
    const appCall = upstream.calls.find((call) => call.url === "https://api.github.com/app")!;
    expect(new Headers(appCall.init?.headers).get("authorization")).toMatch(/^Bearer ey[\w-]+\.[\w-]+\.[\w-]+$/);
    const canaryLines = logs.map((line) => JSON.parse(line)).filter((entry) => entry.event === "vault.canary");
    expect(canaryLines).toEqual([
      { event: "vault.canary", provider: "github", ok: true, status: "refreshed" },
      { event: "vault.canary", provider: "github", ok: true, status: "app_valid" }
    ]);
    expect(value(await accountStub(env, userId, "github").canaryLog(userId, "github"))[0]).toMatchObject({
      ok: true,
      status: "refreshed"
    });
    // The canary's refresh is a real generation bump.
    const grant = value(await grantFor(caller, await signedGrant(device, userId, "github", undefined, "octocat/app")));
    expect(grant.generation).toBe(2);
    const lookup = upstream.calls.find((call) => call.url === "https://api.github.com/user/installations?per_page=100")!;
    expect(new Headers(lookup.init?.headers).get("authorization")).toBe("Bearer ghu_canary");
  });

  it("the cron handler is a no-op without CANARY_USER_ID", async () => {
    const logs: string[] = [];
    vi.spyOn(console, "log").mockImplementation((line: unknown) => void logs.push(String(line)));
    const ctx = createExecutionContext();
    await worker.scheduled(createScheduledController({ cron: "0 6 * * *", scheduledTime: Date.now() }), env, ctx);
    await waitOnExecutionContext(ctx);
    expect(logs.map((line) => JSON.parse(line))).toContainEqual({
      event: "vault.canary",
      skipped: "CANARY_USER_ID not set"
    });
  });
});
