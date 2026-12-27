/**
 * The Cloud machines of a person who deletes their account: each goes or
 * stays as they said, and what a provider wouldn't delete is named.
 */
import { SELF, env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import { deletionRoute } from "../../src/account-deletion";
import type { Hold, LeavingMachine } from "../../src/cloud/leaving";
import { cloudAccountName } from "../../src/cloud/policy";
import { providerMachineName } from "../../src/cloud/sandbox-provider";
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
interface Sandbox { state: string; sandboxId?: string; connectionId?: string; hostDeviceId: string; stoppedAt?: number; deleteRetryAt?: number }
interface Computer { state: string; sandboxId?: string; deviceId?: string }
type Answer = { ok: boolean; error?: string };
interface Inside {
  sandboxBook: { records: Map<string, Sandbox> };
  computers: Map<string, Computer>;
  creates: { open: Map<string, unknown> };
  connections: { forNew(...args: unknown[]): Promise<unknown> };
  env: Env;
  revokeComputerVault(...args: unknown[]): Promise<void>;
  hold(caller: TestUser, hold: Hold): Promise<boolean>;
  release(caller: TestUser, id: string): Promise<void>;
  computerAction(caller: TestUser, id: string, action: string): Promise<Answer>;
  createCloudSandbox(caller: TestUser, req: object, releasesUrl: string): Promise<Answer>;
  destroy(caller: TestUser): Promise<Answer>;
  register(): void;
  erase(caller: TestUser): Promise<void>;
  alarm(): Promise<void>;
}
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
/** `hold` as the route asks for it: for a while, if the answers fit. */
const held = (choice: Partial<Hold["choice"]>, ms = 60_000): Hold => ({ id: "deletion-1", choice: { keep: [], delete: [], ...choice }, until: Date.now() + ms });
const holdOf = (u: TestUser) => runInDurableObject(account(u), (_i, s) => s.storage.get<Hold>("hold"));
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
    const { until: _, ...forGood } = held({ keep: [theirs.id] });
    await account(u).hold(u, forGood);
    expect(await overdue()).toBe("stopped");
    expect(await runInDurableObject(account(u), (_i, s) => s.storage.getAlarm())).toBeNull();
    // Nor is another one made.
    const more = await call("POST", `/cloud/${u.orgId}/sandboxes`, userBearer(u), { key: "k", sessionId: "chat-1", hostDeviceId: "mac-1" });
    expect(more.status).toBe(403);
    // It is remembered, and one whose delete had begun isn't asked about.
    expect(await holdOf(u)).toEqual(forGood);
    expect(await machines(u)).toMatchObject([{ id: theirs.id, keepable: true }]);
    await inside(u, (it) => Object.assign(it.sandboxBook.records.get(theirs.id)!, { deleteRetryAt: Date.now() }));
    expect(await machines(u)).toEqual([]);
    expect((await start(u, { keep: [theirs.id] })).status).toBe(409);
    expect(await overdue()).toBe("deleting");
  });

  it("deletes nothing that they keep, whoever asks, and gives nothing new", async () => {
    const u = newUser();
    const chat = await readySession(u);
    const [host, theirs, other] = [await computer(u), await sandbox(u, true), await sandbox(u, true)];
    expect(await account(u).hold(u, held({ keep: [chat.deviceId, host.id, theirs.id], delete: [other.id] }))).toBe(true);
    const ask = async (method: string, path: string, body?: object) => {
      const res = await call(method, `/cloud/${u.orgId}${path}`, userBearer(u), body);
      return [res.status, (JSON.parse((await res.text()) || "{}") as { error?: string }).error];
    };
    for (const path of [`/sandboxes/${theirs.id}`, `/computers/${host.id}`, `/sessions/${chat.chatId}`, "", "/providers/boat?forget=1"]) {
      expect(await ask("DELETE", path), path).toEqual(path.startsWith("/providers") ? [403, "forbidden"] : [409, "account_leaving"]);
    }
    expect(await inside(u, (it) => it.computers.get(host.id)!.state)).toBe("ready");
    for (const id of [chat.sandboxId, host.sandboxId, theirs.sandboxId]) expect((await atBoat(id)).deleted).toBe(false);
    expect((await boatState()).calls.filter((c) => [chat.sandboxId, host.sandboxId, theirs.sandboxId].includes(c.sandboxId!) && c.method === "DELETE")).toEqual([]);
    // What they said to delete may go before the work gets to it.
    expect((await ask("DELETE", `/sandboxes/${other.id}`))[0]).toBeLessThan(300);
  });

  it("isn't overtaken by something that had been asked for just before", async () => {
    const u = newUser();
    await connectBoat(u);
    const [host, theirs] = [await computer(u), await sandbox(u, true)];
    const hold = held({ keep: [host.id, theirs.id] });
    const answers = await inside(u, async (it) => {
      const { revokeComputerVault, connections } = it;
      const forNew = connections.forNew;
      // Each was let in, and waits for something else when the answers come.
      it.revokeComputerVault = async () => void (await it.hold(u, hold));
      const deleted = await it.computerAction(u, host.id, "delete");
      it.revokeComputerVault = revokeComputerVault;
      await it.release(u, hold.id);
      connections.forNew = async (...args) => {
        const connection = await forNew.apply(connections, args);
        await it.hold(u, hold);
        return connection;
      };
      const made = await it.createCloudSandbox(u, { key: "late", sessionId: "chat-1", hostDeviceId: "mac-1" }, "https://edge.test");
      connections.forNew = forNew;
      return [deleted, made, it.computers.get(host.id)!.state, it.sandboxBook.records.size];
    });
    expect(answers).toMatchObject([{ error: "account_leaving" }, { error: "account_leaving" }, "ready", 1]);
  });

  it("begins only if the answers still fit at that moment, and goes on as before otherwise", async () => {
    const u = newUser();
    await connectBoat(u);
    const theirs = await sandbox(u, true);
    const created: unknown[] = [];
    const url = new URL("https://edge.test/account/deletion");
    const post = (during: () => Promise<unknown>, create: () => Promise<unknown>) => {
      const get = (id: DurableObjectId) => {
        const stub = env.CLOUD_ACCOUNTS.get(id);
        return {
          // Its delete begins by itself right after the last look.
          leavingMachines: async (caller: TestUser) => {
            const machines = await stub.leavingMachines(caller);
            await during();
            return machines;
          },
          hold: (caller: TestUser, hold: Hold) => stub.hold(caller, hold),
          release: (caller: TestUser, id: string) => stub.release(caller, id)
        };
      };
      const there = { ...env, CLOUD_ACCOUNTS: { idFromName: (name: string) => env.CLOUD_ACCOUNTS.idFromName(name), get }, ACCOUNT_DELETE: { create } } as unknown as Env;
      const body = JSON.stringify({ confirm: "delete my account", code: `dev:${u.userId}`, codeVerifier: "v", keep: [theirs.id] });
      return deletionRoute(new Request(url, { method: "POST", body }), there, { ...u, kind: "user" }, url);
    };
    const record = (change: Partial<Sandbox>) => inside(u, (it) => void Object.assign(it.sandboxBook.records.get(theirs.id)!, change));
    const late = (await post(() => record({ deleteRetryAt: Date.now() + 60_000 }), async (it?: unknown) => void created.push(it)))!;
    expect([late.status, await late.json()]).toMatchObject([409, { error: "machines", machines: [] }]);
    expect(created).toEqual([]);
    expect(await holdOf(u)).toBeUndefined();
    await record({ deleteRetryAt: undefined });
    // Nor does it stay held when the work can't begin, or anything be marked.
    vi.spyOn(console, "error").mockImplementationOnce(() => undefined);
    expect((await post(async () => undefined, () => Promise.reject(new Error("Workflows are down"))))!.status).toBe(503);
    expect(await holdOf(u)).toBeUndefined();
    expect((await call("GET", "/account/devices", userBearer(u))).status).toBe(200);
    expect(await inside(u, (it) => it.sandboxBook.records.get(theirs.id)!.state)).toBe("stopped");
  });

  it("lets go by itself of what no deletion came for, and never of what one did", async () => {
    const u = newUser();
    await connectBoat(u);
    const theirs = await sandbox(u, true);
    const hold = held({ keep: [theirs.id] }, 1_000);
    expect(await account(u).hold(u, hold)).toBe(true);
    // The alarm is set for that moment.
    expect(await runInDurableObject(account(u), (_i, s) => s.storage.getAlarm())).toBeGreaterThanOrEqual(hold.until!);
    await vi.waitFor(async () => {
      await inside(u, (it) => it.alarm());
      expect(await holdOf(u)).toBeUndefined();
    }, { timeout: 5_000 });
    const { until: _, ...forGood } = hold;
    await account(u).hold(u, forGood);
    await account(u).release(u, hold.id);
    expect(await account(u).hold(u, { ...held({ delete: [theirs.id] }), id: "deletion-2" })).toBe(true);
    expect(await holdOf(u)).toEqual(forGood);
  });

  it("isn't asked about machines that Cloud's own end has begun to take", async () => {
    const u = newUser();
    const mine = await readySession(u);
    // Turning Cloud off waits for the vault before it gets to the machines.
    const fits = await inside(u, async (it) => {
      const vault = it.env.VAULT!;
      let answer: boolean | undefined;
      const slow = { revokeDevice: async () => ((answer ??= await it.hold(u, held({ keep: [mine.deviceId] }))), { ok: true, value: null }) };
      it.env = { ...it.env, VAULT: slow } as unknown as Env;
      await it.destroy(u);
      it.env = { ...it.env, VAULT: vault } as Env;
      return answer;
    });
    expect(fits).toBe(false);
    expect(await holdOf(u)).toBeUndefined();
  });

  it("tells the index nothing any more once it is emptied", async () => {
    const u = newUser();
    await connectBoat(u);
    const order: string[] = [];
    const wait = () => new Promise((resolve) => setTimeout(resolve, 60));
    await inside(u, async (it) => {
      const register = async () => void (await wait(), order.push("told"));
      it.env = { ...it.env, CLOUD_INDEX: { idFromName: () => "index1", get: () => ({ register }) } } as unknown as Env;
      it.register();
      await it.erase(u);
      order.push("emptied");
      it.register();
    });
    await wait();
    await wait();
    expect(order).toEqual(["told", "emptied"]);
  });

  it("says where a machine may be that nobody heard of", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const u = newUser();
    await connectBoat(u);
    const theirs = await sandbox(u, true);
    await inside(u, (it) => {
      const { connectionId } = it.sandboxBook.records.get(theirs.id)!;
      it.creates.open.set("cs-lost-1", { key: "cs-lost-1", kind: "sandbox", recordId: "cs-lost", provider: "boat", connectionId, at: Date.now(), endedAt: Date.now(), lookAt: Date.now() + 60_000 });
    });
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    const step = { do: async (_name: string, _config: unknown, run: () => Promise<unknown>) => structuredClone(await run()), sleep: () => new Promise((resolve) => setTimeout(resolve, 50)) };
    const params = { userId: u.userId, orgs: [u.orgId], machines: { keep: [theirs.id], delete: [] } };
    expect(await new AccountDeletion(env as unknown as Env, step as never, params).run(crypto.randomUUID())).toEqual({
      left: [{ name: "Cloud sandbox", provider: "Boat", id: providerMachineName("cs-lost-1"), unsure: true }]
    });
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
