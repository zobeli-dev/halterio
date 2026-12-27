/**
 * The Cloud machines of a person who deletes their account: each goes or
 * stays as they said, and what a provider wouldn't delete is named.
 */
import { SELF, env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import type { LeavingMachine } from "../../src/cloud/leaving";
import { cloudAccountName } from "../../src/cloud/policy";
import { AccountDeletion } from "../../src/deletion-workflow";
import type { Env } from "../../src/env";
import { boatControl, boatKey, boatState, call, connectBoat, newUser, readySession, requestToken, userBearer, type TestUser } from "./cloud-helpers";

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
const account = (u: TestUser) => env.CLOUD_ACCOUNTS.get(env.CLOUD_ACCOUNTS.idFromName(cloudAccountName(u.orgId, u.userId)));
interface Sandbox { state: string; sandboxId?: string; hostDeviceId: string; stoppedAt?: number }
interface Computer { state: string; sandboxId?: string; deviceId?: string }
interface Inside { sandboxBook: { records: Map<string, Sandbox> }; computers: Map<string, Computer>; alarm(): Promise<void> }
const inside = <T>(u: TestUser, run: (it: Inside) => T | Promise<T>): Promise<T> => runInDurableObject(account(u), (instance) => run(instance as unknown as Inside));
/** A Cloud sandbox of their laptop's, at rest once `stopped`. */
const sandbox = async (u: TestUser, stopped = false) => {
  const made = await call("POST", `/cloud/${u.orgId}/sandboxes`, userBearer(u), { key: crypto.randomUUID(), sessionId: `chat-${crypto.randomUUID().slice(0, 8)}`, hostDeviceId: "mac-1" });
  expect(made.status, await made.clone().text()).toBe(200);
  const { id } = (await made.json()) as { id: string };
  const reaches = (state: string) => vi.waitFor(async () => expect(await inside(u, (it) => it.sandboxBook.records.get(id)?.state)).toBe(state), { timeout: 15_000 });
  await reaches("ready");
  if (stopped) {
    expect((await call("POST", `/cloud/${u.orgId}/sandboxes/${id}/stop`, userBearer(u))).status).toBe(200);
    await reaches("stopped");
  }
  return { id, sandboxId: (await inside(u, (it) => it.sandboxBook.records.get(id)!.sandboxId))! };
};
const computer = async (u: TestUser) => {
  const { id } = (await (await call("POST", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as { id: string };
  await vi.waitFor(async () => expect(await inside(u, (it) => it.computers.get(id)?.state)).toBe("ready"), { timeout: 15_000 });
  return { id, sandboxId: (await inside(u, (it) => it.computers.get(id)!.sandboxId))! };
};
const quick = async () => {
  const runs = await introspectWorkflow(env.ACCOUNT_DELETE);
  await runs.modifyAll(async (m) => {
    await m.disableSleeps();
    await m.disableRetryDelays();
  });
  return runs;
};

describe("the Cloud of someone who deletes their account", () => {
  it("is asked about by name, and nothing begins before every machine has an answer", async () => {
    const [u, other] = [newUser(), newUser()];
    const mine = await readySession(u);
    await readySession(other);
    expect(await machines(u)).toEqual([{ id: mine.deviceId, kind: "session", name: "Cloud chat on acme/app", provider: "Boat", running: true, keepable: true }]);
    for (const choice of [{}, { keep: ["another"] }, { keep: [mine.deviceId], delete: [mine.deviceId] }, { keep: ["gone-already"], delete: [mine.deviceId] }]) {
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

  it("deletes a computer, and leaves the sandbox it hosted that they keep", async () => {
    await using _runs = await quick();
    const u = newUser();
    await connectBoat(u);
    const [host, theirs, other] = [await computer(u), await sandbox(u), await sandbox(u)];
    await inside(u, (it) => {
      it.computers.get(host.id)!.deviceId = "engine-1";
      for (const { id } of [theirs, other]) it.sandboxBook.records.get(id)!.hostDeviceId = "engine-1";
    });
    expect(await done(await start(u, { keep: [theirs.id], delete: [host.id, other.id] }))).toEqual({ state: "done" });
    for (const [machine, deleted] of [[host, true], [other, true], [theirs, false]] as const) expect((await atBoat(machine.sandboxId)).deleted).toBe(deleted);
    expect((await boatState()).calls.filter((c) => c.sandboxId === theirs.sandboxId && c.method === "DELETE")).toEqual([]);
    expect(await kept(u)).toEqual({ account: 0, index: 0 });
  });

  it("does nothing by itself any more, from the first moment on", async () => {
    const u = newUser();
    await connectBoat(u);
    const theirs = await sandbox(u, true);
    // It has been stopped for longer than a stopped one is kept.
    const overdue = () =>
      inside(u, async (it) => {
        it.sandboxBook.records.get(theirs.id)!.stoppedAt = Date.now() - 30 * 86_400_000;
        await it.alarm();
        return it.sandboxBook.records.get(theirs.id)!.state;
      });
    await account(u).hold(u);
    expect(await overdue()).toBe("stopped");
    expect(await runInDurableObject(account(u), (_i, s) => s.storage.getAlarm())).toBeNull();
    // Nor is another one made.
    const more = await call("POST", `/cloud/${u.orgId}/sandboxes`, userBearer(u), { key: "k", sessionId: "chat-1", hostDeviceId: "mac-1" });
    expect(more.status).toBe(403);
    // It is remembered, and one whose delete had begun isn't asked about.
    await runInDurableObject(account(u), async (_i, s) => expect(await s.storage.get("hold")).toBe(true));
    expect(await machines(u)).toMatchObject([{ id: theirs.id, keepable: true }]);
    await inside(u, (it) => Object.assign(it.sandboxBook.records.get(theirs.id)!, { deleteRetryAt: Date.now() }));
    expect(await machines(u)).toEqual([]);
    expect((await start(u, { keep: [theirs.id] })).status).toBe(409);
    expect(await overdue()).toBe("deleting");
  });

  it("doesn't delete what they weren't asked about, and names it", async () => {
    const u = newUser();
    await connectBoat(u);
    const [theirs, late] = [await sandbox(u, true), await sandbox(u, true)];
    const step = { do: async (_name: string, _config: unknown, run: () => Promise<unknown>) => structuredClone(await run()), sleep: () => new Promise((resolve) => setTimeout(resolve, 50)) };
    const machines = { keep: [theirs.id], delete: [] };
    expect(await new AccountDeletion(env as unknown as Env, step as never, { userId: u.userId, orgs: [u.orgId], machines }).run(crypto.randomUUID())).toEqual({
      left: [{ name: expect.stringContaining("Cloud sandbox"), provider: "Boat", id: late.sandboxId }]
    });
    for (const machine of [theirs, late]) expect((await atBoat(machine.sandboxId)).deleted).toBe(false);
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
