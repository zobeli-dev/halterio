/** Deleting an account (docs/design/account-deletion.md): the vault keeps
 * nothing of that person, and everything of everybody else. */
import { env, exports } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { COMPUTE_PROVIDERS, VAULT_PROVIDERS, RETIRED_PROVIDERS } from "../../src/api";
import { ComputeVault } from "../../src/compute-vault";
import { accountStub, computeStub, devicesStub } from "../../src/names";
import { COMPUTE_OAUTH } from "../../src/providers/compute-oauth";
import { connectGithub, githubConnectRoutes, json, mockUpstream, runnerCaller, setup, value, vault } from "./helpers";

afterEach(() => vi.restoreAllMocks());

const BOAT = COMPUTE_OAUTH.boat!;
const compute = () => new ComputeVault({ ...env, BOAT_OAUTH_CLIENT_ID: "boatapp_test", BOAT_OAUTH_CLIENT_SECRET: "app-secret" });

const upstream = () => {
  vi.spyOn(BOAT, "client").mockReturnValue({ id: "boatapp_test", secret: "app-secret" });
  let n = 0;
  return mockUpstream({
    ...githubConnectRoutes(),
    [BOAT.tokenUrl]: () => json({ access_token: `boat_${++n}`, expires_in: 3600, refresh_token: `boatrt_${n}`, scope: BOAT.scopes.join(" ") }),
    [BOAT.revokeUrl!]: () => json({})
  });
};

/** Every row and table of all the objects a person has here. */
const stored = async (userId: string) => {
  const dump = (_instance: unknown, state: DurableObjectState) => {
    const { sql } = state.storage;
    return sql
      .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'")
      .toArray()
      .filter(({ name }) => sql.exec<{ n: number }>(`SELECT COUNT(*) AS n FROM "${name}"`).toArray()[0]!.n > 0)
      .map(({ name }) => name);
  };
  const all: Record<string, string[]> = { devices: await runInDurableObject(devicesStub(env, userId), dump) };
  for (const p of [...VAULT_PROVIDERS, ...RETIRED_PROVIDERS]) all[p] = await runInDurableObject(accountStub(env, userId, p), dump);
  for (const p of COMPUTE_PROVIDERS) all[`compute ${p}`] = await runInDurableObject(computeStub(env, userId, p), dump);
  return Object.fromEntries(Object.entries(all).filter(([, tables]) => tables.length > 0));
};

/** Someone with something of every kind: a key, GitHub, a machine, a pasted
 * provider key, and two sign-ins at Boat (one nobody finished). */
const person = async () => {
  const ctx = await setup();
  value(await vault().putCredential(ctx.caller, "openai-key", { material: { key: "sk-proj-0123456789abcdef" }, authorizedDevices: [ctx.device.deviceId] }));
  await connectGithub(ctx.caller, ctx.device.deviceId);
  const key = value(await compute().putComputeKey(ctx.caller, "sprites", "org/key"));
  value(await compute().commitCompute(ctx.caller, "sprites", { credentialId: key.credentialId, connectionId: "cx-s" }));
  for (const finished of [true, false]) {
    const start = value(await compute().startComputeFlow(ctx.caller, "boat", { redirectUri: "https://api.halterio.com/cb", who: "a" }));
    const state = new URL(start.url).searchParams.get("state")!;
    const consent = value(await compute().describeComputeFlow({ provider: "boat", state, code: "c" }));
    const done = value(await compute().finishComputeFlow({ provider: "boat", state, code: "c", confirm: consent.confirm }));
    if (finished) value(await compute().commitCompute(ctx.caller, "boat", { credentialId: done.credentialId, connectionId: "cx-b", signIn: "ada" }));
  }
  return ctx;
};

describe("forgetPerson", () => {
  it("empties every object of that person, ends their sign-ins, and touches nobody else's", async () => {
    const calls = upstream();
    const [me, other] = [await person(), await person()];
    const before = await stored(other.userId);
    // The other key's object only knows whose it is: it was looked at.
    expect(Object.keys(before).sort()).toEqual(["anthropic-key", "compute boat", "compute sprites", "devices", "github", "openai-key"]);

    expect(value(await vault().forgetPerson(me.caller))).toBeNull();
    expect(await stored(me.userId)).toEqual({});
    // Both sign-ins at Boat, whichever account each was with.
    expect(calls.calls.filter((c) => c.url === BOAT.revokeUrl).map((c) => new URLSearchParams(c.body).get("token")).sort()).toEqual(["boatrt_1", "boatrt_2"]);
    expect(await stored(other.userId)).toEqual(before);

    // Again is fine, through the binding too.
    expect(value(await exports.VaultApi.forgetPerson(me.caller))).toBeNull();
    expect(calls.count(BOAT.revokeUrl!)).toBe(2);
  });

  it("goes on when the provider doesn't answer", async () => {
    const calls = upstream();
    const me = await person();
    vi.spyOn(globalThis, "fetch").mockRejectedValue(new Error("down"));
    expect(value(await vault().forgetPerson(me.caller))).toBeNull();
    expect(await stored(me.userId)).toEqual({});
    expect(calls.count(BOAT.revokeUrl!)).toBe(0);
  });

  it("works with the person's vault turned off; never for a machine, nor with the whole vault off", async () => {
    upstream();
    const me = await person();
    expect(await vault().forgetPerson(runnerCaller(me.userId, me.device.deviceId))).toMatchObject({ ok: false, error: "forbidden" });
    expect(await vault({ VAULT_DISABLED: "1" }).forgetPerson(me.caller)).toMatchObject({ ok: false, status: 503 });
    expect(Object.keys(await stored(me.userId))).toContain("github");
    value(await vault().setDisabled(me.caller, true));
    expect(value(await vault().forgetPerson(me.caller))).toBeNull();
    expect(await stored(me.userId)).toEqual({});
  });

  it("refuses an object that belongs to somebody else (a routing bug)", async () => {
    upstream();
    const me = await person();
    const before = await stored(me.userId);
    expect(await devicesStub(env, me.userId).purge("user_x")).toMatchObject({ ok: false, error: "forbidden" });
    expect(await accountStub(env, me.userId, "github").purge("user_x", "github")).toMatchObject({ ok: false, error: "forbidden" });
    expect(await computeStub(env, me.userId, "boat").purge("user_x", "boat")).toMatchObject({ ok: false, error: "forbidden" });
    expect(await stored(me.userId)).toEqual(before);
  });
});
