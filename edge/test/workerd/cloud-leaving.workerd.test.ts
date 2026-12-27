/**
 * The Cloud machines of a person who deletes their account: each goes or
 * stays as they said, and what a provider wouldn't delete is named.
 */
import { SELF, env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import type { LeavingMachine } from "../../src/cloud/leaving";
import { cloudAccountName } from "../../src/cloud/policy";
import { boatControl, boatKey, boatState, call, newUser, readySession, requestToken, userBearer, type TestUser } from "./cloud-helpers";

const machines = async (u: TestUser) => ((await (await call("GET", "/account/deletion", userBearer(u))).json()) as { machines: LeavingMachine[] }).machines;
const start = (u: TestUser, choice: object) =>
  call("POST", "/account/deletion", userBearer(u), { confirm: "delete my account", code: `dev:${u.userId}`, codeVerifier: "v", ...choice });
const done = async (res: Response) => {
  expect(res.status, await res.clone().text()).toBe(202);
  const { id } = (await res.json()) as { id: string };
  const status = async () => (await SELF.fetch(`https://edge.test/account/deletion/${id}`)).json() as Promise<{ state: string; left?: unknown }>;
  await vi.waitFor(async () => expect((await status()).state).toBe("done"), { timeout: 20_000 });
  return status();
};
const atBoat = async (id: string) => (await boatState()).sandboxes.find((s) => s.id === id)!;
/** The rows the edge still has of this person's Cloud. */
const kept = async (u: TestUser) => {
  const account = await runInDurableObject(env.CLOUD_ACCOUNTS.get(env.CLOUD_ACCOUNTS.idFromName(cloudAccountName(u.orgId, u.userId))), async (_i, s) => (await s.storage.list()).size);
  const index = await runInDurableObject(env.CLOUD_INDEX.get(env.CLOUD_INDEX.idFromName("index1")), (_i, s) =>
    ["devices", "sandboxes", "hooks"].reduce((n, t) => n + ([...s.storage.sql.exec(`SELECT COUNT(*) AS n FROM ${t} WHERE user_id = ?`, u.userId)][0]!.n as number), 0)
  );
  return { account, index };
};
const quick = async () => {
  const runs = await introspectWorkflow(env.ACCOUNT_DELETE);
  await runs.modifyAll((m) => m.disableSleeps());
  return runs;
};

describe("the Cloud of someone who deletes their account", () => {
  it("is asked about by name, and nothing begins before every machine has an answer", async () => {
    const [u, other] = [newUser(), newUser()];
    const mine = await readySession(u);
    await readySession(other);
    expect(await machines(u)).toEqual([{ id: mine.deviceId, kind: "session", name: "Cloud chat on acme/app", provider: "Boat", running: true, keepable: true }]);
    for (const choice of [{}, { keep: ["another"] }, { keep: [mine.deviceId], delete: [mine.deviceId] }]) {
      const res = await start(u, choice);
      expect(res.status).toBe(409);
      expect(await res.json()).toMatchObject({ error: "machines", machines: [{ id: mine.deviceId }] });
    }
    expect((await call("GET", "/account/devices", userBearer(u))).status).toBe(200);
  });

  it("deletes a machine at its provider, then all that is kept of it", async () => {
    await using _runs = await quick();
    const [u, other] = [newUser(), newUser()];
    const [mine, theirs] = [await readySession(u), await readySession(other)];
    expect(await done(await start(u, { delete: [mine.deviceId] }))).toEqual({ state: "done" });
    expect((await atBoat(mine.sandboxId)).deleted).toBe(true);
    expect(await kept(u)).toEqual({ account: 0, index: 0 });
    // Its machine's key opens nothing any more.
    expect((await requestToken(u, mine.deviceId, mine.key)).status).toBeGreaterThanOrEqual(400);
    expect((await atBoat(theirs.sandboxId)).deleted).toBe(false);
    expect((await kept(other)).index).toBeGreaterThan(0);
  });

  it("leaves one that they keep alone, running in their own account", async () => {
    await using _runs = await quick();
    const u = newUser();
    const mine = await readySession(u);
    expect(await done(await start(u, { keep: [mine.deviceId] }))).toEqual({ state: "done" });
    expect(await atBoat(mine.sandboxId)).toMatchObject({ deleted: false, account: u.userId });
    expect((await boatState()).calls.filter((c) => c.sandboxId === mine.sandboxId && c.method === "DELETE")).toEqual([]);
    expect(await kept(u)).toEqual({ account: 0, index: 0 });
  });

  it("goes on without a provider that lets Halterio in no more, and says what is left there", async () => {
    await using _runs = await quick();
    const u = newUser();
    const mine = await readySession(u);
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    expect(await done(await start(u, { delete: [mine.deviceId] }))).toEqual({
      state: "done",
      left: [{ name: "Cloud chat on acme/app", provider: "Boat", id: mine.sandboxId }]
    });
    expect(await kept(u)).toEqual({ account: 0, index: 0 });
  });

  it("keeps trying one that the provider refuses, for a while", async () => {
    await using _runs = await quick();
    const u = newUser();
    const mine = await readySession(u);
    await boatControl("__fail", { sandboxId: mine.sandboxId, op: "delete", status: 403, code: "api_key_action_forbidden", action: "sandbox.delete-own", times: 50 });
    expect(await done(await start(u, { delete: [mine.deviceId] }))).toEqual({
      state: "done",
      left: [{ name: "Cloud chat on acme/app", provider: "Boat", id: mine.sandboxId }]
    });
  });
});
