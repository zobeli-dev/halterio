import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { call, newUser, userBearer } from "./cloud-helpers";

const lastCall = async (method: string) => (await env.VAULT.calls()).filter((c) => c.method === method).at(-1)!;

describe("/vault routes → VAULT service binding", () => {
  it("maps each route to its RPC with the verified caller", async () => {
    const u = newUser();
    const bearer = userBearer(u);
    const caller = { userId: u.userId, orgId: "org1", kind: "user" };

    expect(await (await call("GET", "/vault/org1", bearer)).json()).toEqual({ connections: [], devices: [], available: true });
    expect((await lastCall("status")).args).toEqual([caller]);

    const put = { material: { key: "sk-ant-api03-abcd" }, authorizedDevices: ["cloud-1"] };
    expect((await call("PUT", "/vault/org1/credentials/anthropic-key", bearer, put)).status).toBe(200);
    expect((await lastCall("putCredential")).args).toEqual([caller, "anthropic-key", put]);
    expect((await call("PATCH", "/vault/org1/credentials/github", bearer, { authorizedDevices: ["cloud-1", "cloud-2"] })).status).toBe(200);
    expect((await lastCall("authorize")).args).toEqual([caller, "github", ["cloud-1", "cloud-2"]]);
    expect((await call("DELETE", "/vault/org1/credentials/openai-key", bearer)).status).toBe(200);
    expect((await lastCall("disconnect")).args).toEqual([caller, "openai-key"]);

    expect((await call("POST", "/vault/org1/devices/cloud-2/revoke", bearer)).status).toBe(200);
    expect((await lastCall("revokeDevice")).args).toEqual([caller, "cloud-2"]);
    expect((await call("POST", "/vault/org1/disable", bearer, { disabled: true })).status).toBe(200);
    expect((await lastCall("setDisabled")).args).toEqual([caller, true]);

    expect(await (await call("POST", "/vault/org1/github/device", bearer, { authorizedDevices: ["cloud-1"] })).json()).toMatchObject({ flowId: "f1" });
    expect((await call("POST", "/vault/org1/github/device/f1", bearer)).status).toBe(200);
    expect((await lastCall("githubDevicePoll")).args).toEqual([caller, "f1"]);

    expect(await (await call("GET", "/vault/org1/github/branches?repo=acme/app", bearer)).json()).toEqual({
      branches: ["main", "dev"]
    });
    expect((await lastCall("githubBranches")).args).toEqual([caller, "acme/app"]);

    expect(await (await call("GET", "/vault/org1/accounts/anthropic-key", bearer)).json()).toMatchObject({
      accounts: [{ slot: "a1", active: true }]
    });
    expect((await lastCall("accounts")).args).toEqual([caller, "anthropic-key"]);
    expect((await call("POST", "/vault/org1/accounts/openai-key/active", bearer, { slot: "a1" })).status).toBe(200);
    expect((await lastCall("activateAccount")).args).toEqual([caller, "openai-key", "a1"]);
    expect((await call("POST", "/vault/org1/accounts/openai-key/active", bearer, { slot: null })).status).toBe(200);
    expect((await lastCall("activateAccount")).args).toEqual([caller, "openai-key", null]);
    expect(await (await call("DELETE", "/vault/org1/accounts/anthropic-key/a1", bearer)).json()).toEqual({ accounts: [] });
    expect((await lastCall("forgetAccount")).args).toEqual([caller, "anthropic-key", "a1"]);
  });

  // C-01 (docs/security/account-remote-review.md): one user token must not
  // be enough to pull vault secrets.
  it("serves no laptop enrollment, refuses user grants, and authorizes Cloud devices only", async () => {
    const bearer = userBearer(newUser());
    const before = (await env.VAULT.calls()).length;
    const enroll = { deviceId: "laptop-2", kind: "laptop", publicKey: "a".repeat(43) };
    expect((await call("POST", "/vault/org1/devices/enroll", bearer, enroll)).status).toBe(404);
    const grant = { provider: "anthropic-key", deviceId: "cloud-1", ts: 1_800_000_000_000, sig: "c2ln" };
    const refused = await call("POST", "/vault/org1/grant", bearer, grant);
    expect(refused.status).toBe(403);
    expect(await refused.json()).toMatchObject({ error: "forbidden" });
    for (const [method, path, body] of [
      ["PATCH", "/vault/org1/credentials/openai-key", { authorizedDevices: ["cloud-1", "laptop-2"] }],
      ["PUT", "/vault/org1/credentials/openai-key", { material: { key: "sk-proj-abcdefgh" }, authorizedDevices: ["laptop-2"] }],
      ["POST", "/vault/org1/github/device", { authorizedDevices: ["attacker"] }]
    ] as const) {
      expect((await call(method, path, bearer, body)).status, `${method} ${path}`).toBe(400);
    }
    expect((await env.VAULT.calls()).length).toBe(before);
  });

  it("refuses Claude and ChatGPT logins before the vault, saying where sign-in happens", async () => {
    const bearer = userBearer(newUser());
    const before = (await env.VAULT.calls()).length;
    for (const [method, path, body] of [
      ["PUT", "/vault/org1/credentials/claude", { material: { claudeAiOauth: { accessToken: "a" } }, authorizedDevices: [] }],
      ["PUT", "/vault/org1/credentials/codex", { material: { authJson: {} }, authorizedDevices: [] }],
      ["GET", "/vault/org1/accounts/claude", undefined],
      ["GET", "/vault/org1/accounts/codex/a1/usage", undefined],
      ["POST", "/vault/org1/grant", { provider: "claude", deviceId: "d", ts: 1, sig: "c2ln" }]
    ] as const) {
      const response = await call(method, path, bearer, body);
      expect(response.status, `${method} ${path}`).toBe(400);
      expect(((await response.json()) as { message: string }).message).toContain("no longer stored in the vault");
    }
    expect((await env.VAULT.calls()).length).toBe(before);
    // The usage route is gone for every provider.
    expect((await call("GET", "/vault/org1/accounts/openai-key/a1/usage", bearer)).status).toBe(404);
  });

  it("validates shapes before calling the vault", async () => {
    const bearer = userBearer(newUser());
    const bad = async (method: string, path: string, body?: unknown) =>
      expect((await call(method, path, bearer, body)).status, `${method} ${path}`).toBe(400);
    await bad("PUT", "/vault/org1/credentials/bogus", { material: {}, authorizedDevices: [] });
    await bad("PUT", "/vault/org1/credentials/openai-key", { material: {} });
    await bad("PUT", "/vault/org1/credentials/openai-key", { material: "x", authorizedDevices: [] });
    await bad("PATCH", "/vault/org1/credentials/openai-key", { authorizedDevices: ["bad id!"] });
    await bad("POST", "/vault/org1/disable", { disabled: "yes" });
    await bad("POST", "/vault/org1/grant", { provider: "nope", deviceId: "d", ts: 1, sig: "s" });
    await bad("POST", "/vault/org1/grant", { provider: "openai-key", deviceId: "d", ts: "1", sig: "s" });
    await bad("POST", "/vault/org1/grant", { provider: "github", deviceId: "d", ts: 1, sig: "c2ln", repo: 7 });
    await bad("GET", "/vault/org1/github/branches");
    await bad("GET", "/vault/org1/accounts/bogus");
    await bad("POST", "/vault/org1/accounts/openai-key/active", { slot: "bad id!" });
    await bad("POST", "/vault/org1/accounts/openai-key/active", {});
    await bad("DELETE", "/vault/org1/accounts/openai-key/bad%20id");
    await bad("PUT", "/vault/org1/credentials/openai-key", { material: { key: "x".repeat(70_000) }, authorizedDevices: [] });
    expect((await call("GET", "/vault/other-org", bearer)).status).toBe(403);
    expect((await call("GET", "/vault/org1/nope", bearer)).status).toBe(404);
  });

  it("translates vault results into HTTP status + {error, message}", async () => {
    const failing = await call("GET", "/vault/org1", userBearer(newUser("vault-fail")));
    expect(failing.status).toBe(409);
    expect(await failing.json()).toEqual({ error: "needs_reconnect", message: "Reconnect GitHub." });

    const down = await call("GET", "/vault/org1", userBearer(newUser("vault-down")));
    expect(down.status).toBe(503);
    expect(await down.json()).toEqual({ error: "unavailable", message: "KMS down" });

    const thrown = await call("GET", "/vault/org1", userBearer(newUser("vault-throw")));
    expect(thrown.status).toBe(503);
    expect(await thrown.json()).toMatchObject({ error: "unavailable" });

    // A non-error status on a failed result is a contract bug: bad gateway.
    expect((await call("GET", "/vault/org1", userBearer(newUser("vault-weird")))).status).toBe(502);
  });
});
