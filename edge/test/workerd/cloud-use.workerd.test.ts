/**
 * No limits but the person's own (docs/design/cloud-providers.md §5): the
 * setting, its maximum for what agents run, the idle windows that follow it
 * at once, the warning, and an account with hundreds of machines that asks
 * its provider a few things at a time.
 */
import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { cloudAccountName } from "../../src/cloud/policy";
import {
  boatControl,
  boatState,
  call,
  connectBoat,
  createSession,
  DEFAULT_USE,
  enableCloud,
  newUser,
  readySession,
  runnerToken,
  session,
  setUse,
  status,
  userBearer,
  waitForSession,
  type TestUser
} from "./cloud-helpers";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

interface Rec {
  id?: string;
  state: string;
  sandboxId?: string;
  connectionId?: string;
  idleCheckAt?: number;
  lastActiveAt?: number;
  lastActivityAt?: number;
  lastHeartbeatAt?: number;
  awakeSince?: number;
  stoppedAt?: number;
  retentionDays?: number;
  goneCheckAt?: number;
  ttlSeconds?: number;
  ttlExtendedAt?: number;
  lastTtlExtendAt?: number;
  idleMisses?: number;
  activeRuns?: number;
  clients?: number;
  busy?: boolean;
}
interface Inside {
  env: Record<string, unknown>;
  sessions: Map<string, Rec>;
  computers: Map<string, Rec>;
  sandboxBook: { records: Map<string, Rec> };
  connections: { stored: { connections: { id: string }[] } };
  alarm(): Promise<void>;
}
const account = (u: TestUser) => env.CLOUD_ACCOUNTS!.get(env.CLOUD_ACCOUNTS!.idFromName(cloudAccountName(u.orgId, u.userId)));
const inside = <T>(u: TestUser, fn: (self: Inside, state: DurableObjectState) => T | Promise<T>) =>
  runInDurableObject(account(u), (instance, state) => fn(instance as unknown as Inside, state));

const base = (u: TestUser) => `/cloud/${u.orgId}`;
const get = async <T>(u: TestUser, rest: string) => (await (await call("GET", `${base(u)}${rest}`, userBearer(u))).json()) as T;
interface Machine {
  id: string;
  state: string;
  warning?: string;
}
type Use = typeof DEFAULT_USE & { warning?: string; note?: string };
const sandboxes = (u: TestUser) => get<{ sandboxes: Machine[]; use: Use; running: number; limit: number }>(u, "/sandboxes");
const computers = (u: TestUser) => get<{ computers: Machine[]; use: Use; limit: number }>(u, "/computers");
const askSandbox = (u: TestUser, body: Record<string, unknown> = {}) =>
  call("POST", `${base(u)}/sandboxes`, userBearer(u), { key: `k-${crypto.randomUUID()}`, sessionId: `chat-${crypto.randomUUID().slice(0, 8)}`, hostDeviceId: "mac-1", ...body });
const askComputer = (u: TestUser) => call("POST", `${base(u)}/computers`, userBearer(u), {});
const made = async (res: Response): Promise<Machine> => {
  expect(res.status, await res.clone().text()).toBe(200);
  return (await res.json()) as Machine;
};
const settled = async (list: () => Promise<Machine[]>, id: string, state: string) =>
  expect.poll(async () => (await list()).find((m) => m.id === id)?.state ?? "gone", { timeout: 20_000, interval: 50 }).toBe(state);
const readySandbox = async (u: TestUser, body: Record<string, unknown> = {}) => {
  const { id } = await made(await askSandbox(u, body));
  await settled(async () => (await sandboxes(u)).sandboxes, id, "ready");
  return { id, machine: await inside(u, (self) => self.sandboxBook.records.get(id)!.sandboxId!) };
};
const readyComputer = async (u: TestUser) => {
  const { id } = await made(await askComputer(u));
  await settled(async () => (await computers(u)).computers, id, "ready");
  return { id, machine: await inside(u, (self) => self.computers.get(id)!.sandboxId!) };
};
const callsOf = async (u: TestUser) => (await boatState()).calls.filter((c) => c.account === u.userId);
const patches = async (machine: string) => (await boatState()).calls.filter((c) => c.sandboxId === machine && c.method === "PATCH").map((c) => c.body);
/** `count` sandboxes that run in the person's account, all as `rec` says. */
const crowd = async (u: TestUser, count: number, rec: Partial<Rec>) => {
  const tag = crypto.randomUUID().slice(0, 6);
  const machines = Array.from({ length: count }, (_, n) => `bx_${tag}${String(n).padStart(4, "0")}`);
  for (const id of machines) await boatControl("__extra", { id, account: u.userId, state: "idle", createdAt: new Date().toISOString() });
  await inside(u, async (self, ctx) => {
    const connectionId = self.connections.stored.connections[0]!.id;
    for (const [n, sandboxId] of machines.entries()) {
      const id = `sb-${tag}-${n}`;
      const now = Date.now();
      const record = { id, key: id, sessionId: `chat-${n}`, hostDeviceId: "mac-1", state: "ready", generation: 1, createdAt: n, machine: "default", provider: "boat", connectionId, sandboxId, awakeSince: now, lastActivityAt: now, ...rec };
      self.sandboxBook.records.set(id, record);
      await ctx.storage.put(`sandbox:${id}`, record);
    }
  });
  return machines;
};

describe("how agents use Cloud", () => {
  it("is the person's to set, whole or in part, in bounds", async () => {
    const u = newUser("use");
    // Also before a provider is connected, and for an account from before.
    expect((await status(u)).use).toEqual(DEFAULT_USE);
    expect(await setUse(u, { maxRunning: 3, sandboxIdleMinutes: null })).toEqual({ maxRunning: 3, warnAt: 8, computerIdleMinutes: 30, sandboxIdleMinutes: null, deleteStoppedDays: 7 });
    expect(await setUse(u, { maxRunning: null, deleteStoppedDays: 30 })).toMatchObject({ maxRunning: null, sandboxIdleMinutes: null, deleteStoppedDays: 30 });
    await connectBoat(u);
    // Boat has agent sign-ins to give; before it there was nothing to set.
    const use = { ...DEFAULT_USE, sandboxIdleMinutes: null, deleteStoppedDays: 30, providerSignIns: true, note: "Boat deletes a stopped machine after 14 days." };
    expect((await status(u)).use).toEqual(use);
    expect((await sandboxes(u)).use).toEqual(use);
    expect((await computers(u)).use).toEqual(use);
    // Only what was set is stored: the rest follows its default.
    expect(await inside(u, (_self, ctx) => ctx.storage.get("use"))).toEqual({ maxRunning: null, sandboxIdleMinutes: null, deleteStoppedDays: 30 });

    const put = (body: unknown, bearer = userBearer(u)) => call("PUT", `${base(u)}/use`, bearer, body);
    for (const bad of [{ maxRunning: 0 }, { warnAt: 1001 }, { sandboxIdleMinutes: 4 }, { computerIdleMinutes: 1441 }, { deleteStoppedDays: 366 }, { maxRunning: "3" }, {}, []]) {
      const refused = await put(bad);
      expect(refused.status, JSON.stringify(bad)).toBe(400);
      expect(((await refused.json()) as { error: string }).error).toBe("bad_request");
    }
    expect((await status(u)).use).toEqual(use);
    expect((await put({ maxRunning: 3 }, `Bearer ${u.userId}@other-org`)).status).toBe(403);
    expect((await call("PUT", `${base(u)}/use`, undefined, { maxRunning: 3 })).status).toBe(401);
  });

  it("can't be changed by a machine: a session's engine, or any other scope of a runner token", async () => {
    const u = newUser("use");
    const { deviceId, key } = await readySession(u);
    for (const bearer of [`Bearer ${await runnerToken(u, deviceId, key)}`, `Bearer runner:${u.userId}@${u.orgId}:cloud-x`]) {
      expect((await call("PUT", `${base(u)}/use`, bearer, { maxRunning: null })).status).toBe(403);
    }
    // Were the route to let one through, the account wouldn't.
    const answer = await account(u).changeUse({ orgId: u.orgId, userId: u.userId, deviceId }, { maxRunning: 1 });
    expect(answer).toMatchObject({ ok: false, status: 403 });
    expect((await status(u)).use.maxRunning).toBeNull();
  });
});

describe("the person's maximum", () => {
  it("counts sessions and sandboxes together, not Cloud computers, and holds however many start at once", async () => {
    const u = newUser("max");
    const project = await enableCloud(u);
    await setUse(u, { maxRunning: 3 });
    await readySession(u, "chat-1", project);
    const computer = await made(await askComputer(u));
    const answers = await Promise.all([askSandbox(u), createSession(u, "chat-2", project.spaceId), askSandbox(u), createSession(u, "chat-3", project.spaceId), askSandbox(u)]);
    expect(answers.map((r) => r.status).sort()).toEqual([200, 200, 409, 409, 409]);
    const refused = (await answers.find((r) => r.status === 409)!.json()) as Record<string, unknown> & { running: { id: string }[] };
    expect(refused).toMatchObject({ error: "sandbox_limit", code: "agent_maximum", maximum: 3, limit: 3 });
    expect(refused.running).toHaveLength(3);
    expect(refused.running.map((m) => m.id)).toContain("chat-1");
    expect(refused.running.map((m) => m.id)).not.toContain(computer.id);
    // A Cloud computer is the person's own choice, at the maximum too.
    await made(await askComputer(u));
    expect((await status(u)).use.running).toBe(5);
    expect((await sandboxes(u)).running).toBe(3);
  });

  it("an idle machine of either kind gives way to either; lowering it stops nothing", async () => {
    const u = newUser("max");
    const project = await enableCloud(u);
    await readySession(u, "chat-1", project);
    const sandbox = await readySandbox(u, { sessionTitle: "Tests" });
    const other = await readySandbox(u);
    const idle = (ms: number) =>
      inside(u, (self) => {
        const now = Date.now();
        Object.assign(self.sessions.get("chat-1")!, { awakeSince: now - 2 * HOUR, lastActiveAt: now - ms, lastHeartbeatAt: now, activeRuns: 0, clients: 0 });
        Object.assign(self.sandboxBook.records.get(sandbox.id)!, { lastActivityAt: now - 10 * MIN, busy: false });
        Object.assign(self.sandboxBook.records.get(other.id)!, { lastActivityAt: now, busy: true });
      });
    await idle(20 * MIN);
    await setUse(u, { maxRunning: 2 });
    // Three run, and go on running.
    expect((await status(u)).use).toMatchObject({ maxRunning: 2, running: 3 });
    // The next start needs two of them gone.
    await made(await askSandbox(u, { sessionId: "chat-new" }));
    await waitForSession(u, "chat-1", "sleeping");
    await settled(async () => (await sandboxes(u)).sandboxes, sandbox.id, "stopped");
    expect((await sandboxes(u)).running).toBe(2);

    // At 1, one idle of two isn't enough: nothing is stopped for nothing.
    await inside(u, (self) => Object.assign(self.sandboxBook.records.get(other.id)!, { lastActivityAt: Date.now() - 10 * MIN, busy: false }));
    await setUse(u, { maxRunning: 1 });
    const refused = await createSession(u, "chat-2", project.spaceId);
    expect(refused.status).toBe(409);
    // It names what is in use, not the idle one.
    const named = ((await refused.json()) as { running: { id: string }[] }).running.map((m) => m.id);
    expect(named).toHaveLength(1);
    expect(named).not.toContain(other.id);
    expect((await sandboxes(u)).sandboxes.find((s) => s.id === other.id)!.state).toBe("ready");
    // Without a maximum nothing gives way.
    await setUse(u, { maxRunning: null });
    expect((await createSession(u, "chat-2", project.spaceId)).status).toBe(200);
    expect((await sandboxes(u)).sandboxes.find((s) => s.id === other.id)!.state).toBe("ready");
  });
});

describe("a message at the person's maximum", () => {
  /** A sandbox takes the only place, busy, and the session sleeps. */
  const full = async (u: TestUser) => {
    const project = await enableCloud(u);
    const { chatId, deviceId } = await readySession(u, "chat-1", project);
    const sandbox = await readySandbox(u);
    const busy = (yes: boolean) =>
      inside(u, async (self) => {
        Object.assign(self.sandboxBook.records.get(sandbox.id)!, yes ? { busy: true, lastActivityAt: Date.now() } : { busy: false, lastActivityAt: Date.now() - MIN });
      });
    await busy(true);
    await setUse(u, { maxRunning: 1 });
    return { chatId, deviceId, sandbox, busy, nudge: () => call("POST", `/device/${deviceId}/nudge`, userBearer(u), { chatId }) };
  };
  const waiting = async (u: TestUser) => ((await session(u, "chat-1")) as { waiting?: string } | undefined)?.waiting;

  it("is told why its session doesn't wake, which it does by itself once a machine stops", async () => {
    const u = newUser("wait");
    const { chatId, sandbox, nudge } = await full(u);
    await call("POST", `${base(u)}/sessions/${chatId}/sleep`, userBearer(u), {});
    await waitForSession(u, chatId, "sleeping");
    expect(await waiting(u)).toBeUndefined();
    const refused = await nudge();
    expect(refused.status).toBe(409);
    expect(await refused.json()).toMatchObject({ error: "sandbox_limit", code: "agent_maximum", maximum: 1 });
    expect(await waiting(u)).toContain("Agents may run 1 machine at once");
    // Nothing changed: it goes on sleeping, and the alarm doesn't spin.
    const alarm = await inside(u, async (self, ctx) => (await self.alarm(), ctx.storage.getAlarm()));
    expect(alarm!).toBeGreaterThan(Date.now() + 30_000);
    expect((await session(u, chatId))!.state).toBe("sleeping");
    // Nobody asks again: the place alone wakes it.
    await call("POST", `${base(u)}/sandboxes/${sandbox.id}/stop`, userBearer(u));
    await waitForSession(u, chatId, "starting");
    expect(await waiting(u)).toBeUndefined();
  });

  it("sent while the session was falling asleep waits the same way, until a machine falls idle", async () => {
    const u = newUser("wait");
    const { chatId, nudge, busy } = await full(u);
    await inside(u, (self) => {
      self.sessions.get(chatId)!.state = "stopping";
    });
    expect((await nudge()).status).toBe(200);
    await inside(u, (self) => {
      const s = self.sessions.get(chatId)! as Rec & { generation: number };
      return (self as unknown as { wfStopped(id: string, generation: number): Promise<boolean> }).wfStopped(chatId, s.generation);
    });
    expect((await session(u, chatId))!.state).toBe("sleeping");
    expect(await waiting(u)).toContain("Agents may run 1 machine at once");
    await busy(false);
    await inside(u, (self) => self.alarm());
    await waitForSession(u, chatId, "starting");
  });

  it("no longer waits when the person puts the session to sleep, and wakes at once without a maximum", async () => {
    const u = newUser("wait");
    const { chatId, nudge } = await full(u);
    const sleep = () => call("POST", `${base(u)}/sessions/${chatId}/sleep`, userBearer(u), {});
    await sleep();
    await waitForSession(u, chatId, "sleeping");
    expect((await nudge()).status).toBe(409);
    await sleep();
    expect(await waiting(u)).toBeUndefined();
    expect((await nudge()).status).toBe(409);
    await setUse(u, { maxRunning: null });
    await waitForSession(u, chatId, "starting");
  });
});

describe("the warning", () => {
  it("comes with every answer from the count the person set on", async () => {
    const u = newUser("warn");
    await connectBoat(u);
    await setUse(u, { warnAt: 2 });
    expect((await made(await askComputer(u))).warning).toBeUndefined();
    expect((await status(u)).use).toMatchObject({ running: 1 });
    expect((await status(u)).use.warning).toBeUndefined();
    const warning = "2 machines are running in your Boat account. Boat bills you for each one.";
    const { id, ...second } = await made(await askSandbox(u));
    expect(second.warning).toBe(warning);
    await settled(async () => (await sandboxes(u)).sandboxes, id, "ready");
    for (const { use } of [await status(u), await sandboxes(u), await computers(u)]) expect(use).toMatchObject({ running: 2, warning });
    const stopped = (await (await call("POST", `${base(u)}/sandboxes/${id}/stop`, userBearer(u))).json()) as Machine;
    expect(stopped.warning).toBeUndefined();
    await settled(async () => (await sandboxes(u)).sandboxes, id, "stopped");
    expect((await status(u)).use.warning).toBeUndefined();
    const started = await made(await call("POST", `${base(u)}/sandboxes/${id}/start`, userBearer(u)));
    expect(started.warning).toBe(warning);
    await setUse(u, { warnAt: null });
    expect((await status(u)).use).toMatchObject({ running: 2 });
    expect((await status(u)).use.warning).toBeUndefined();
  });
});

describe("idle windows", () => {
  it("a changed one holds at once for what runs, both ways", async () => {
    const u = newUser("idle");
    const project = await enableCloud(u);
    const session = await readySession(u, "chat-1", project);
    const { id } = await readySandbox(u);
    const computer = await readyComputer(u);
    await boatControl("__set", { sandboxId: computer.machine, idle: { busy: false, idleSinceMs: Date.now() - 10 * MIN } });
    const quietSince = Date.now() - 10 * MIN;
    await inside(u, (self) => {
      Object.assign(self.sessions.get("chat-1")!, { lastActiveAt: quietSince, lastHeartbeatAt: Date.now(), activeRuns: 0, clients: 0 });
      Object.assign(self.sandboxBook.records.get(id)!, { lastActivityAt: quietSince, busy: false });
      Object.assign(self.computers.get(computer.id)!, { lastActiveAt: quietSince });
    });
    const dues = () => inside(u, async (self, ctx) => [self.sessions.get("chat-1")!.idleCheckAt, self.sandboxBook.records.get(id)!.idleCheckAt, self.computers.get(computer.id)!.idleCheckAt, await ctx.storage.getAlarm()]);
    await setUse(u, { sandboxIdleMinutes: 60, computerIdleMinutes: 120 });
    const [s, b, c, alarm] = await dues();
    expect([s, b, c]).toEqual([quietSince + HOUR, quietSince + HOUR, quietSince + 2 * HOUR]);
    expect(alarm).toBeGreaterThan(Date.now() + MIN);
    // Shorter than they have been idle: due now.
    await setUse(u, { sandboxIdleMinutes: 5, computerIdleMinutes: 5 });
    for (const at of await dues()) expect(at).toBeLessThanOrEqual(Date.now() + 2_000);
    await inside(u, (self) => self.alarm());
    await waitForSession(u, "chat-1", "sleeping");
    await settled(async () => (await sandboxes(u)).sandboxes, id, "stopped");
    await settled(async () => (await computers(u)).computers, computer.id, "stopped");
    expect((await boatState()).sandboxes.find((x) => x.id === session.sandboxId)?.state).toBe("archived");
  });

  it("never lets them run on, without asking their engines; a day of silence ends it for what agents run", async () => {
    const u = newUser("never");
    await enableCloud(u);
    const { chatId } = await readySession(u);
    const { id, machine } = await readySandbox(u);
    const computer = await readyComputer(u);
    await setUse(u, { sandboxIdleMinutes: null, computerIdleMinutes: null });
    const idle = { busy: false, idleSinceMs: Date.now() - 5 * DAY };
    for (const sandboxId of [machine, computer.machine]) await boatControl("__set", { sandboxId, idle });
    const quiet = (ms: number) =>
      inside(u, async (self) => {
        const at = Date.now() - ms;
        Object.assign(self.sessions.get(chatId)!, { lastActiveAt: at, lastHeartbeatAt: at, activeRuns: 0, clients: 0, idleCheckAt: 0 });
        Object.assign(self.sandboxBook.records.get(id)!, { lastActivityAt: at, busy: false, idleCheckAt: 0 });
        Object.assign(self.computers.get(computer.id)!, { lastActiveAt: at });
        await self.alarm();
        return [self.sessions.get(chatId)!, self.sandboxBook.records.get(id)!, self.computers.get(computer.id)!].map((r) => r.state);
      });
    const commands = async () => (await callsOf(u)).filter((c) => c.path.endsWith("/commands")).length;
    const before = await commands();
    expect(await quiet(23 * HOUR)).toEqual(["ready", "ready", "ready"]);
    expect(await commands()).toBe(before);
    const [s, b, c] = await quiet(25 * HOUR);
    expect([s, b]).toEqual(["stopping", "stopping"]);
    // The person added that one, and said never.
    expect(c).toBe("ready");
    // Back to a window: asked again, and stopped.
    await settled(async () => (await sandboxes(u)).sandboxes, id, "stopped");
    await setUse(u, { computerIdleMinutes: 30 });
    await inside(u, (self) => self.alarm());
    await settled(async () => (await computers(u)).computers, computer.id, "stopped");
  });

  it("never holds while the host says it is there, which is no use of the sandbox", async () => {
    const u = newUser("alive");
    await connectBoat(u);
    const { id, machine } = await readySandbox(u);
    await setUse(u, { sandboxIdleMinutes: null });
    const record = () => inside(u, (self) => ({ ...self.sandboxBook.records.get(id)! }) as Rec & { heardAt?: number });
    const alive = () => call("POST", `${base(u)}/sandboxes/${id}/activity`, userBearer(u), { alive: true });
    const quiet = Date.now() - 25 * HOUR;
    await inside(u, (self) => {
      Object.assign(self.sandboxBook.records.get(id)!, { awakeSince: quiet, lastActivityAt: quiet, ttlExtendedAt: quiet, busy: false, idleCheckAt: 0 });
    });
    const pushed = (await patches(machine)).length;
    expect((await alive()).status).toBe(204);
    expect(await record()).toMatchObject({ lastActivityAt: quiet, busy: false });
    // The provider's own auto-stop is put off with it.
    await expect.poll(async () => (await patches(machine)).length, { timeout: 5_000 }).toBe(pushed + 1);
    await inside(u, (self) => self.alarm());
    const kept = await record();
    expect(kept.state).toBe("ready");
    expect(kept.idleCheckAt).toBe(kept.heardAt! + DAY);
    // It makes room all the same, and is idle by a window set later.
    await setUse(u, { maxRunning: 1 });
    await made(await askSandbox(u));
    await settled(async () => (await sandboxes(u)).sandboxes, id, "stopped");
    expect((await call("POST", `${base(u)}/sandboxes/${id}/activity`, userBearer(u), { alive: "yes" })).status).toBe(400);
  });

  it("changing it back and forth doesn't stop a computer whose engine can't answer", async () => {
    const u = newUser("flip");
    await connectBoat(u);
    const { id } = await readyComputer(u);
    for (let n = 0; n < 6; n++) {
      await setUse(u, { computerIdleMinutes: 5 + (n % 2) });
      await inside(u, async (self) => {
        self.computers.get(id)!.lastActiveAt = 0;
        await self.alarm();
      });
    }
    expect((await computers(u)).computers[0]!.state).toBe("ready");
  });

  it("where a provider insists on an auto-stop, never pushes it out again and again, and says so", async () => {
    const u = newUser("ttl");
    // A Boat trial needs one; the test server's cap makes it two hours.
    await boatControl("__account", { account: u.userId, limits: { trialComputeCapSeconds: 36_000 } });
    await enableCloud(u);
    const { chatId, sandboxId } = await readySession(u);
    const { id, machine } = await readySandbox(u);
    const computer = await readyComputer(u);
    expect((await status(u)).use.note).toBeUndefined();
    await setUse(u, { sandboxIdleMinutes: null, computerIdleMinutes: null });
    expect((await status(u)).use.note).toBe("Your Boat account stops every machine after a while. Halterio keeps putting that off, but can’t rule it out.");
    const told = async () => Promise.all([sandboxId, machine, computer.machine].map(async (m) => (await patches(m)).length));
    const before = await told();
    const aged = (ms: number) =>
      inside(u, async (self) => {
        const at = Date.now() - ms;
        Object.assign(self.sessions.get(chatId)!, { lastTtlExtendAt: at, awakeSince: at });
        Object.assign(self.sandboxBook.records.get(id)!, { ttlExtendedAt: at, awakeSince: at });
        Object.assign(self.computers.get(computer.id)!, { ttlExtendedAt: at, awakeSince: at });
        await self.alarm();
      });
    await aged(30 * MIN);
    const [, box, comp] = await told();
    expect([box, comp]).toEqual(before.slice(1));
    await aged(41 * MIN);
    const [, box2, comp2] = await told();
    expect([box2, comp2]).toEqual([before[1]! + 1, before[2]! + 1]);
    expect((await patches(machine)).at(-1)).toEqual({ ttlSeconds: 7200 });
    // Done for now: the alarm doesn't spin.
    expect((await inside(u, (_s, ctx) => ctx.storage.getAlarm()))!).toBeGreaterThan(Date.now() + 30_000);
  });

  it("a longer window is told to the provider that was given six hours", async () => {
    const u = newUser("told");
    await connectBoat(u);
    await inside(u, (self) => {
      self.env = { ...self.env, CLOUD_TTL_SECONDS: undefined };
      const book = self.sandboxBook as unknown as { host: { env: Record<string, unknown> } };
      book.host = { ...book.host, env: self.env };
    });
    const { id, machine } = await readySandbox(u);
    expect((await callsOf(u)).find((c) => c.path === "/sandboxes" && c.method === "POST")!.body).toMatchObject({ ttlSeconds: 6 * 3600 });
    await setUse(u, { sandboxIdleMinutes: null });
    await inside(u, async (self) => {
      self.sandboxBook.records.get(id)!.awakeSince = Date.now() - 10 * MIN;
      self.sandboxBook.records.get(id)!.ttlExtendedAt = undefined;
      await self.alarm();
    });
    expect((await patches(machine)).at(-1)).toEqual({ ttlSeconds: 24 * 3600 });
    const count = (await patches(machine)).length;
    await inside(u, async (self) => {
      self.sandboxBook.records.get(id)!.ttlExtendedAt = Date.now() - 10 * MIN;
      await self.alarm();
    });
    expect((await patches(machine)).length).toBe(count);
  });
});

describe("stopped sandboxes", () => {
  it("kept longer than a connected provider does come with a word on it", async () => {
    const u = newUser("note");
    await connectBoat(u);
    const note = async () => (await sandboxes(u)).use.note;
    expect(await note()).toBeUndefined();
    await setUse(u, { deleteStoppedDays: 14 });
    expect(await note()).toBeUndefined();
    for (const deleteStoppedDays of [30, null]) {
      await setUse(u, { deleteStoppedDays });
      expect(await note()).toBe("Boat deletes a stopped machine after 14 days.");
    }
  });

  it("are kept as long as the person says; the record goes when the provider no longer has the machine", async () => {
    const u = newUser("keep");
    await connectBoat(u);
    const { id, machine } = await readySandbox(u);
    expect((await call("POST", `${base(u)}/sandboxes/${id}/stop`, userBearer(u))).status).toBe(200);
    await settled(async () => (await sandboxes(u)).sandboxes, id, "stopped");
    const left = (days: number) =>
      inside(u, async (self) => {
        Object.assign(self.sandboxBook.records.get(id)!, { stoppedAt: Date.now() - days * DAY, retentionDays: 14, goneCheckAt: undefined });
        await self.alarm();
        return { ...self.sandboxBook.records.get(id) };
      });
    await setUse(u, { deleteStoppedDays: null });
    expect(await left(13)).toMatchObject({ state: "stopped", goneCheckAt: undefined });
    // Its provider may have let go of it by now: looked at, once a day.
    const kept = await left(40);
    expect(kept.state).toBe("stopped");
    expect(kept.goneCheckAt).toBeGreaterThan(Date.now() + 23 * HOUR);
    await boatControl("__set", { sandboxId: machine, deleted: true });
    expect(await left(41)).toEqual({});
    expect((await sandboxes(u)).sandboxes).toEqual([]);

    // A shorter time holds at once.
    const other = await readySandbox(u);
    expect((await call("POST", `${base(u)}/sandboxes/${other.id}/stop`, userBearer(u))).status).toBe(200);
    await settled(async () => (await sandboxes(u)).sandboxes, other.id, "stopped");
    await inside(u, (self) => {
      self.sandboxBook.records.get(other.id)!.stoppedAt = Date.now() - 2 * DAY;
    });
    await setUse(u, { deleteStoppedDays: 1 });
    await inside(u, (self) => self.alarm());
    await settled(async () => (await sandboxes(u)).sandboxes, other.id, "gone");
  });
});

describe("hundreds of machines", () => {
  it("are checked a few at a time, and all in the end", async () => {
    const u = newUser("many");
    await connectBoat(u);
    const machines = await crowd(u, 100, { idleCheckAt: 0, busy: true });
    for (const id of machines) await boatControl("__set", { sandboxId: id, idle: { busy: true } });
    const asked = async () => new Set((await callsOf(u)).filter((c) => c.path.endsWith("/commands")).map((c) => c.sandboxId)).size;
    const counts: number[] = [];
    for (let n = 0; n < 7; n++) {
      const before = (await callsOf(u)).length;
      const alarm = await inside(u, async (self, ctx) => {
        await self.alarm();
        const at = (await ctx.storage.getAlarm())!;
        // It fires here only when this test says so.
        await ctx.storage.deleteAlarm();
        return at;
      });
      // At most a look and a question for fifteen of them.
      expect((await callsOf(u)).length - before).toBeLessThanOrEqual(30);
      counts.push(await asked());
      if (counts.at(-1)! < 100) expect(alarm).toBeLessThan(Date.now() + 5_000);
      // All asked: with this many, not again for a while.
      else expect(alarm).toBeGreaterThan(Date.now() + 4 * MIN);
    }
    expect(counts.slice(0, 3)).toEqual([15, 30, 45]);
    expect(counts.at(-1)).toBe(100);

    // A list asks after a few of them, and one polled in a loop no more.
    const before = (await callsOf(u)).length;
    const { sandboxes: listed, use } = await sandboxes(u);
    expect(listed).toHaveLength(100);
    expect(use.warning).toBe("100 machines are running in your Boat account. Boat bills you for each one.");
    for (let n = 0; n < 5; n++) await sandboxes(u);
    expect((await callsOf(u)).length - before).toBeLessThanOrEqual(60);
    // One more is no trouble.
    await made(await askSandbox(u));
    // The refusal names some, not all.
    await inside(u, (self) => {
      for (const s of self.sandboxBook.records.values()) if (s.state === "ready") Object.assign(s, { busy: true, lastActivityAt: Date.now() });
    });
    await setUse(u, { maxRunning: 1 });
    const refused = await askSandbox(u);
    expect(refused.status).toBe(409);
    expect(((await refused.json()) as { running: unknown[] }).running).toHaveLength(20);
  }, 60_000);

  it("a changed setting reaches them all, and is stored", async () => {
    const u = newUser("many");
    await connectBoat(u);
    await crowd(u, 300, {});
    await setUse(u, { sandboxIdleMinutes: 600 });
    const dues = await inside(u, async (_self, ctx) => [...(await ctx.storage.list<Rec>({ prefix: "sandbox:" })).values()].map((s) => s.idleCheckAt! - s.lastActivityAt!));
    expect(new Set(dues)).toEqual(new Set([600 * MIN]));
    expect(dues).toHaveLength(300);
  }, 60_000);

  it("turning Cloud off deletes some at once and the rest right after", async () => {
    const u = newUser("many");
    const { chatId } = await readySession(u);
    const machines = Array.from({ length: 24 }, (_, n) => `bx_${crypto.randomUUID().slice(0, 6)}${n}`);
    for (const id of machines) await boatControl("__extra", { id, account: u.userId, state: "archived", createdAt: new Date().toISOString() });
    await inside(u, async (self, ctx) => {
      const one = self.sessions.get(chatId)!;
      for (const [n, sandboxId] of machines.entries()) {
        const s = { ...one, chatId: `${chatId}-${n}`, deviceId: `cloud-many-${n}`, state: "sleeping", sandboxId, workflow: undefined };
        self.sessions.set(s.chatId, s);
        await ctx.storage.put(`session:${s.chatId}`, s);
      }
    });
    expect((await call("DELETE", base(u), userBearer(u))).status).toBe(200);
    await expect.poll(async () => (await status(u)).state, { timeout: 45_000, interval: 200 }).toBe("off");
    const left = (await boatState()).sandboxes.filter((x) => x.account === u.userId && !x.deleted);
    expect(left).toEqual([]);
    expect(await inside(u, async (_self, ctx) => (await ctx.storage.list({ prefix: "session:" })).size)).toBe(0);
  }, 60_000);
});
