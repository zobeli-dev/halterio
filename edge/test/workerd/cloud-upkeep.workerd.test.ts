/**
 * No machine is left running for nobody (docs/design/cloud-providers.md §4):
 * the person pays their provider for each. What fails on the way up or down
 * is stopped, what a lost answer left is found again, and what can't be
 * reached now is tried again later; none of it waits for the person, and none
 * of it spins.
 */
import { env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { cloudAccountName } from "../../src/cloud/policy";
import {
  boatControl,
  boatKey,
  boatState,
  call,
  connectBoat,
  createSession,
  enableCloud,
  newUser,
  providers,
  readySession,
  session,
  sessions,
  setUse,
  status,
  userBearer,
  waitForSession,
  type TestUser
} from "./cloud-helpers";

const account = (u: TestUser) => env.CLOUD_ACCOUNTS.get(env.CLOUD_ACCOUNTS.idFromName(cloudAccountName(u.orgId, u.userId)));

interface Rec {
  workflow?: { begun?: true };
  deviceId?: string;
  generation?: number;
  deletingSince?: number;
  silentSince?: number;
  error?: string;
  id?: string;
  chatId?: string;
  state: string;
  sandboxId?: string;
  connectionId?: string;
  idleCheckAt?: number;
  lastActiveAt?: number;
  lastActivityAt?: number;
  lastHeartbeatAt?: number;
  stopRetryAt?: number;
  deleteRetryAt?: number;
  lookAt?: number;
}
interface Inside {
  env: Record<string, unknown>;
  sessions: Map<string, Rec>;
  computers: Map<string, Rec>;
  sandboxBook: { records: Map<string, Rec>; host: { env: Record<string, unknown> } };
  creates: { open: Map<string, Rec>; begin(create: Record<string, unknown>): Promise<void>; making(provider: string): boolean };
  connections: {
    host: { env: Record<string, unknown> };
    stored: { connections: { verifiedAt: number; askAgainAt?: number; accountKey?: string; status: string; capabilities: Record<string, unknown> }[] };
  };
  alarm(): Promise<void>;
  wfFailed(chatId: string, generation: number, message: string): Promise<boolean>;
  wfComputerFailed(id: string, generation: number, message: string): Promise<boolean>;
}
const inside = <T>(u: TestUser, fn: (self: Inside, state: DurableObjectState) => T | Promise<T>) =>
  runInDurableObject(account(u), (instance, state) => fn(instance as unknown as Inside, state));

/** The alarm, as if everything it waits for were due. */
const due = (u: TestUser) =>
  inside(u, async (self) => {
    for (const r of [...self.sessions.values(), ...self.computers.values(), ...self.sandboxBook.records.values(), ...self.creates.open.values()]) {
      for (const at of ["stopRetryAt", "deleteRetryAt", "lookAt"] as const) if (r[at] !== undefined) r[at] = 0;
    }
    await self.alarm();
  });
/** The idle window of every running machine is over. */
const idleDue = (u: TestUser) =>
  inside(u, async (self) => {
    for (const r of [...self.sessions.values(), ...self.computers.values()]) {
      if (r.state !== "ready") continue;
      r.lastActiveAt = 0;
      r.idleCheckAt = 0;
    }
    await self.alarm();
  });
const long = (u: TestUser) =>
  inside(u, (self) => {
    for (const c of self.connections.stored.connections) c.verifiedAt = 0;
  });

const machine = async (id: string) => (await boatState()).sandboxes.find((s) => s.id === id)!;
const machinesOf = async (u: TestUser) => (await boatState()).sandboxes.filter((s) => s.account === u.userId && !s.deleted);
const callsTo = async (id: string, end: string) => (await boatState()).calls.filter((c) => c.sandboxId === id && c.path.endsWith(end)).length;
const refuse = (where: string | TestUser, op: string, times = 1) =>
  boatControl("__fail", { ...(typeof where === "string" ? { sandboxId: where } : { account: where.userId }), op, status: 403, code: "api_key_action_forbidden", action: `sandbox.${op}`, times });

const base = (u: TestUser) => `/cloud/${u.orgId}`;
interface Computer {
  id: string;
  state: string;
  error?: string;
  failedAction?: string;
  sandbox?: { id: string };
}
const computers = async (u: TestUser) => ((await (await call("GET", `${base(u)}/computers`, userBearer(u))).json()) as { computers: Computer[] }).computers;
const computerAct = (u: TestUser, id: string, action: string) => call("POST", `${base(u)}/computers/${id}/${action}`, userBearer(u));
const waitComputer = async (u: TestUser, id: string, state: string) => {
  await expect.poll(async () => (await computers(u)).find((c) => c.id === id)?.state ?? "gone", { timeout: 20_000, interval: 50 }).toBe(state);
  return (await computers(u)).find((c) => c.id === id)!;
};
const addComputer = async (u: TestUser) => {
  const res = await call("POST", `${base(u)}/computers`, userBearer(u));
  expect(res.status, await res.clone().text()).toBe(200);
  return ((await res.json()) as Computer).id;
};
const readyComputer = async (u: TestUser) => waitComputer(u, await addComputer(u), "ready");
const sessionAct = (u: TestUser, chatId: string, action: string) => call("POST", `${base(u)}/sessions/${chatId}/${action}`, userBearer(u), {});

describe("a machine whose lifecycle failed", () => {
  it("is stopped after a failed wake, counts as awake until then, and is woken by Retry", async () => {
    const u = newUser("up");
    const { chatId, sandboxId } = await readySession(u);
    await sessionAct(u, chatId, "sleep");
    await waitForSession(u, chatId, "sleeping");
    // The machine is up and its engine isn't; the workflow's own stop is
    // refused.
    {
      await using wakes = await introspectWorkflow(env.CLOUD_WAKE);
      await wakes.modifyAll(async (m) => {
        await m.disableRetryDelays();
        await m.mockStepError({ name: "start-engine" }, new Error("no engine"));
      });
      await refuse(sandboxId, "stop");
      await sessionAct(u, chatId, "wake");
      await waitForSession(u, chatId, "error");
    }
    await expect.poll(async () => (await machine(sandboxId)).state, { timeout: 15_000 }).toBe("idle");
    await expect.poll(() => callsTo(sandboxId, "/stop"), { timeout: 15_000 }).toBe(2);
    expect((await status(u)).awakeSessions).toBe(1);

    await due(u);
    expect((await machine(sandboxId)).state).toBe("archiving");
    await due(u);
    expect((await machine(sandboxId)).state).toBe("archived");
    expect((await status(u)).awakeSessions).toBe(0);
    expect(await session(u, chatId)).toMatchObject({ state: "error", failedAction: "wake" });
    // Settled: the alarm leaves it alone.
    const asked = await callsTo(sandboxId, "");
    await due(u);
    expect(await callsTo(sandboxId, "")).toBe(asked);
    expect((await sessionAct(u, chatId, "wake")).status).toBe(200);
    await expect.poll(async () => (await machine(sandboxId)).state, { timeout: 15_000 }).toBe("idle");
  });

  it("reads asleep once a refused sleep went through after all", async () => {
    const u = newUser("up");
    const { chatId, sandboxId } = await readySession(u);
    await refuse(sandboxId, "stop");
    await sessionAct(u, chatId, "sleep");
    expect(await waitForSession(u, chatId, "error")).toMatchObject({ failedAction: "sleep" });
    await due(u);
    await due(u);
    const settled = await session(u, chatId);
    expect(settled?.state).toBe("sleeping");
    expect(settled).not.toHaveProperty("error");
    expect((await status(u)).awakeSessions).toBe(0);
  });

  it("a computer's failed stop and failed delete are asked for again", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    await refuse(sandbox!.id, "stop");
    await computerAct(u, id, "stop");
    expect(await waitComputer(u, id, "error")).toMatchObject({ failedAction: "stop" });
    await due(u);
    await due(u);
    expect((await computers(u))[0]).toMatchObject({ id, state: "stopped" });

    await refuse(sandbox!.id, "delete");
    await call("DELETE", `${base(u)}/computers/${id}`, userBearer(u));
    expect(await waitComputer(u, id, "error")).toMatchObject({ failedAction: "delete" });
    // Not at once, and not only when somebody asks.
    expect(await inside(u, (self) => self.computers.get(id)!.deleteRetryAt)).toBeGreaterThan(Date.now() + 30_000);
    await due(u);
    await waitComputer(u, id, "gone");
    expect((await machine(sandbox!.id)).deleted).toBe(true);
  });

  it("a sandbox that didn't stop to make room still counts", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const made = await call("POST", `${base(u)}/sandboxes`, userBearer(u), { key: "k-1", sessionId: "chat-1", hostDeviceId: "mac-1" });
    expect(made.status, await made.clone().text()).toBe(200);
    const { id } = (await made.json()) as { id: string };
    const list = async () => (await (await call("GET", `${base(u)}/sandboxes`, userBearer(u))).json()) as { running: number; sandboxes: { id: string; state: string }[] };
    const state = async () => (await list()).sandboxes.find((s) => s.id === id)?.state;
    await expect.poll(state, { timeout: 15_000 }).toBe("ready");
    const sandboxId = await inside(u, (self) => self.sandboxBook.records.get(id)!.sandboxId!);
    await refuse(sandboxId, "stop");
    await call("POST", `${base(u)}/sandboxes/${id}/stop`, userBearer(u));
    await expect.poll(state, { timeout: 15_000 }).toBe("error");
    expect((await list()).running).toBe(1);
    await due(u);
    await due(u);
    expect(await state()).toBe("stopped");
    expect((await list()).running).toBe(0);
    expect((await machine(sandboxId)).state).toBe("archived");
  });
});

describe("a machine that ran before, and whose start failed", () => {
  it("counts until its stop got through, however long ago its last auto-stop was pushed out", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const computer = await readyComputer(u);
    const made = (await (await call("POST", `${base(u)}/sandboxes`, userBearer(u), { key: "k-1", sessionId: "chat-1", hostDeviceId: "mac-1" })).json()) as { id: string };
    const list = async () => (await (await call("GET", `${base(u)}/sandboxes`, userBearer(u))).json()) as { running: number; sandboxes: { id: string; state: string }[]; use: { running: number } };
    const state = async () => (await list()).sandboxes[0]?.state;
    await expect.poll(state, { timeout: 15_000 }).toBe("ready");
    await call("POST", `${base(u)}/sandboxes/${made.id}/stop`, userBearer(u));
    await computerAct(u, computer.id, "stop");
    await expect.poll(state, { timeout: 15_000 }).toBe("stopped");
    await waitComputer(u, computer.id, "stopped");
    expect((await list()).use.running).toBe(0);
    const machines = await inside(u, (self) => {
      const records = [self.sandboxBook.records.get(made.id)!, self.computers.get(computer.id)!];
      // Both ran yesterday.
      for (const r of records) r.ttlExtendedAt = Date.now() - 24 * 3_600_000;
      return records.map((r) => r.sandboxId!);
    });
    await using boxes = await introspectWorkflow(env.CLOUD_SANDBOX);
    await using pcs = await introspectWorkflow(env.CLOUD_COMPUTER);
    for (const runs of [boxes, pcs]) {
      await runs.modifyAll(async (m) => {
        await m.disableRetryDelays();
        await m.mockStepError({ name: "mark-ready" }, new Error("no answer"));
      });
    }
    for (const id of machines) await refuse(id, "stop");
    await call("POST", `${base(u)}/sandboxes/${made.id}/start`, userBearer(u));
    await computerAct(u, computer.id, "start");
    await expect.poll(state, { timeout: 15_000 }).toBe("error");
    await waitComputer(u, computer.id, "error");
    expect(await list()).toMatchObject({ running: 1, use: { running: 2 } });
  });
});

describe("a computer that may be in use after a failure", () => {
  const hoursAgo = (n: number) => Date.now() - n * 3_600_000;
  const set = (sandboxId: string, body: Record<string, unknown>) => boatControl("__set", { sandboxId, ...body });
  /** Its engine's own words don't count while its provider won't run them. */
  const noExec = (sandboxId: string, times = 1, status = 503) => boatControl("__fail", { sandboxId, op: "commands", status, code: status === 403 ? "api_key_action_forbidden" : "upstream", action: "exec", times });
  const quiesces = async (id: string) => (await boatState()).calls.filter((c) => c.sandboxId === id && c.body?.command === "halterio quiesce").length;
  const recordOf = (u: TestUser, id: string) => inside(u, (self) => ({ ...self.computers.get(id)! }));

  const failedUpdate = async (u: TestUser) => {
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    await using runs = await introspectWorkflow(env.CLOUD_COMPUTER);
    await runs.modifyAll((m) => m.disableRetryDelays());
    await set(sandbox!.id, { idle: { busy: false, idleSinceMs: Date.now() }, installExit: 22 });
    expect((await computerAct(u, id, "update")).status).toBe(200);
    expect(await waitComputer(u, id, "error")).toMatchObject({ failedAction: "update" });
    return { id, sandboxId: sandbox!.id };
  };
  /** An idle stop the provider refuses. */
  const failedIdleStop = async (u: TestUser) => {
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    await set(sandbox!.id, { idle: { busy: false, idleSinceMs: hoursAgo(9) } });
    await refuse(sandbox!.id, "stop");
    await idleDue(u);
    expect(await waitComputer(u, id, "error")).toMatchObject({ failedAction: "stop" });
    return { id, sandboxId: sandbox!.id };
  };

  it("a failed update's isn't stopped in a pause between two turns, and is stopped as any idle one is", async () => {
    const u = newUser("up");
    const { id, sandboxId } = await failedUpdate(u);
    await set(sandboxId, { idle: { busy: false, idleSinceMs: Date.now() } });
    await due(u);
    expect(await callsTo(sandboxId, "/stop")).toBe(0);
    // Its engine runs: so does the computer.
    const back = await recordOf(u, id);
    expect(back).toMatchObject({ state: "ready", error: undefined, stopRetryAt: undefined });
    expect(back.idleCheckAt).toBeGreaterThan(Date.now() + 25 * 60_000);

    await set(sandboxId, { idle: { busy: false, idleSinceMs: hoursAgo(9) } });
    await idleDue(u);
    await waitComputer(u, id, "stopped");
    expect(await quiesces(sandboxId)).toBe(1);
  });

  it("a failed update's isn't stopped because one question didn't get through", async () => {
    const u = newUser("up");
    const { id, sandboxId } = await failedUpdate(u);
    await set(sandboxId, { idle: { busy: true }, quiesceExit: 75 });
    await noExec(sandboxId);
    await due(u);
    expect(await callsTo(sandboxId, "/stop")).toBe(0);
    expect((await recordOf(u, id)).stopRetryAt).toBeGreaterThan(Date.now() + 25 * 60_000);
    await due(u);
    expect(await recordOf(u, id)).toMatchObject({ state: "ready" });
    expect(await callsTo(sandboxId, "/stop")).toBe(0);
  });

  it("a failed update whose engine is gone is stopped after three windows", async () => {
    const u = newUser("up");
    const { id, sandboxId } = await failedUpdate(u);
    await set(sandboxId, { idle: { unsupported: true } });
    await due(u);
    await due(u);
    expect(await recordOf(u, id)).toMatchObject({ state: "error" });
    expect(await callsTo(sandboxId, "/stop")).toBe(0);
    await due(u);
    await waitComputer(u, id, "stopped");
  });

  it("one whose idle stop failed is asked again before the next try", async () => {
    const u = newUser("up");
    const { id, sandboxId } = await failedIdleStop(u);
    const stops = await callsTo(sandboxId, "/stop");
    // A message came once its engine took work again.
    await set(sandboxId, { idle: { busy: true }, quiesceExit: 75 });
    await due(u);
    await due(u);
    expect(await callsTo(sandboxId, "/stop")).toBe(stops);
    expect(await recordOf(u, id)).toMatchObject({ state: "ready", error: undefined });
  });

  it("one still idle is stopped by the next try, which its engine may decline", async () => {
    const u = newUser("up");
    const { id, sandboxId } = await failedIdleStop(u);
    const stops = await callsTo(sandboxId, "/stop");
    await set(sandboxId, { quiesceExit: 75 });
    await due(u);
    await waitComputer(u, id, "ready");
    expect(await callsTo(sandboxId, "/stop")).toBe(stops);
    await set(sandboxId, { quiesceExit: 0 });
    await refuse(sandboxId, "stop");
    await idleDue(u);
    await waitComputer(u, id, "error");
    // Refused again and again, it is tried ever less often.
    const first = (await recordOf(u, id)).stopRetryAt!;
    await refuse(sandboxId, "stop");
    await due(u);
    await expect.poll(async () => (await recordOf(u, id)).stopRetryAt ?? 0, { timeout: 15_000 }).toBeGreaterThan(first + 2 * 60_000);
    await due(u);
    await waitComputer(u, id, "stopped");
  });

  it.each([503, 403])("three checks its provider didn't run (%i) say nothing about the engine", async (status) => {
    const u = newUser("up");
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    await set(sandbox!.id, { idle: { busy: true }, quiesceExit: 75 });
    await noExec(sandbox!.id, 1_000, status);
    for (let i = 0; i < 4; i++) await idleDue(u);
    expect(await recordOf(u, id)).toMatchObject({ state: "ready", silentSince: expect.any(Number) });
    expect(await callsTo(sandbox!.id, "/stop")).toBe(0);
    // Not for ever: nobody could reach it for a day.
    await inside(u, (self) => {
      self.computers.get(id)!.silentSince = hoursAgo(25);
    });
    await idleDue(u);
    await waitComputer(u, id, "stopped");
  });

  it("an engine that said nothing isn't stopped when the stop can't ask it either", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    await idleDue(u);
    await idleDue(u);
    {
      await using runs = await introspectWorkflow(env.CLOUD_COMPUTER);
      await runs.modifyAll((m) => m.mockStepResult({ name: "quiesce-engine" }, { exitCode: null, output: "upstream" }));
      await idleDue(u);
      await waitComputer(u, id, "ready");
    }
    expect(await callsTo(sandbox!.id, "/stop")).toBe(0);
    expect(await recordOf(u, id)).toMatchObject({ silentSince: expect.any(Number) });
    await idleDue(u);
    await waitComputer(u, id, "stopped");
  });
});

describe("a create nobody heard the end of", () => {
  /** Boat made it and said it didn't; asked by name, it says no too. */
  const loseCreate = async (u: TestUser, lookups = 1) => {
    await boatControl("__fail", { account: u.userId, op: "create", late: true, status: 409, code: "create_conflict" });
    if (lookups) await refuse(u, "list", lookups);
  };

  it("is looked up at once, and its machine used", async () => {
    const u = newUser("up");
    await connectBoat(u);
    await loseCreate(u, 0);
    const { sandbox } = await readyComputer(u);
    expect((await machinesOf(u)).map((s) => s.id)).toEqual([sandbox!.id]);
    expect(await inside(u, (self) => self.creates.open.size)).toBe(0);
  });

  it("goes to its record, which Start brings up", async () => {
    const u = newUser("up");
    await connectBoat(u);
    await loseCreate(u);
    const id = await addComputer(u);
    const failed = await waitComputer(u, id, "error");
    expect(failed.sandbox).toBeUndefined();
    const [left] = await machinesOf(u);
    expect(left).toBeDefined();
    // Not just disconnected: there is a machine, and it is Halterio's.
    await expect.poll(() => inside(u, (self) => [...self.creates.open.values()].filter((c) => c.lookAt !== undefined).length), { timeout: 10_000 }).toBe(1);

    expect((await computerAct(u, id, "start")).status).toBe(200);
    expect((await waitComputer(u, id, "ready")).sandbox!.id).toBe(left!.id);
    expect(await machinesOf(u)).toHaveLength(1);
    expect(await inside(u, (self) => self.creates.open.size)).toBe(0);
  });

  it("is deleted when its chat is gone meanwhile", async () => {
    const u = newUser("up");
    const project = await enableCloud(u);
    await loseCreate(u);
    const chatId = `chat-${crypto.randomUUID().slice(0, 8)}`;
    expect((await createSession(u, chatId, project.spaceId)).status).toBe(200);
    await waitForSession(u, chatId, "error");
    const [left] = await machinesOf(u);
    await expect.poll(() => inside(u, (self) => [...self.creates.open.values()].filter((c) => c.lookAt !== undefined).length), { timeout: 10_000 }).toBe(1);
    await call("DELETE", `${base(u)}/sessions/${chatId}`, userBearer(u));
    await waitForSession(u, chatId, "gone");
    expect((await machine(left!.id)).deleted).toBe(false);
    await due(u);
    expect((await machine(left!.id)).deleted).toBe(true);
    expect(await inside(u, (self, state) => [self.creates.open.size, state.storage.kv ? [...state.storage.kv.list({ prefix: "create:" })].length : 0])).toEqual([0, 0]);
  });

  it("a plain no leaves nothing to look for", async () => {
    const u = newUser("up");
    await connectBoat(u);
    await refuse(u, "create");
    await waitComputer(u, await addComputer(u), "error");
    await expect.poll(() => inside(u, (self) => self.creates.open.size), { timeout: 10_000 }).toBe(0);
    expect((await call("DELETE", `${base(u)}/providers/boat`, userBearer(u))).status).toBe(200);
  });
});

describe("a create that is over before it began", () => {
  const sandboxes = async (u: TestUser) => ((await (await call("GET", `${base(u)}/sandboxes`, userBearer(u))).json()) as { sandboxes: { id: string; state: string }[] }).sandboxes;
  /** A sandbox at a provider that resizes by making another machine. */
  const sandboxToReplace = async (u: TestUser) => {
    await connectBoat(u);
    await inside(u, (self) => {
      for (const c of self.connections.stored.connections) c.capabilities = { ...c.capabilities, resizeOnResume: false };
    });
    const made = await call("POST", `${base(u)}/sandboxes`, userBearer(u), { key: "k-1", sessionId: "chat-1", hostDeviceId: "mac-1", machine: "small" });
    expect(made.status, await made.clone().text()).toBe(200);
    const { id } = (await made.json()) as { id: string };
    const wait = (state: string) => expect.poll(async () => (await sandboxes(u)).find((s) => s.id === id)?.state, { timeout: 15_000 }).toBe(state);
    await wait("ready");
    const sandboxId = await inside(u, (self) => self.sandboxBook.records.get(id)!.sandboxId!);
    const resize = () => call("POST", `${base(u)}/sandboxes/${id}/resize`, userBearer(u), { machine: "large" });
    return { id, sandboxId, wait, resize };
  };

  it("a resize that couldn't delete the old machine doesn't hold the provider", async () => {
    const u = newUser("up");
    const { sandboxId, wait, resize } = await sandboxToReplace(u);
    await refuse(sandboxId, "delete");
    expect((await resize()).status).toBe(200);
    await wait("error");
    expect(await inside(u, (self) => self.creates.making("boat"))).toBe(false);
    expect(((await (await call("DELETE", `${base(u)}/providers/boat`, userBearer(u))).json()) as { error: string }).error).toBe("machines_left");
    expect((await call("DELETE", `${base(u)}/providers/boat?forget=1`, userBearer(u))).status).toBe(200);
  });

  it("a resize that made another machine leaves nothing open", async () => {
    const u = newUser("up");
    const { id, sandboxId, wait, resize } = await sandboxToReplace(u);
    expect((await resize()).status).toBe(200);
    await wait("ready");
    const now = await inside(u, (self) => self.sandboxBook.records.get(id)!.sandboxId!);
    expect(now).not.toBe(sandboxId);
    expect((await machinesOf(u)).map((s) => s.id)).toEqual([now]);
    expect(await inside(u, (self) => self.creates.open.size)).toBe(0);
  });

  /** The next workflow's start gets through, but nobody hears so. */
  const unheard = (u: TestUser, create: (options: WorkflowInstanceCreateOptions, self: Inside) => unknown) =>
    inside(u, (self) => {
      const { host } = self.sandboxBook;
      const { env: before } = host;
      const lost = async (options: WorkflowInstanceCreateOptions) => {
        host.env = before;
        await create(options, self);
        throw new Error("lost");
      };
      host.env = { ...before, CLOUD_SANDBOX: { create: lost } };
    });

  it("a resize that was given up deletes nothing when it comes after all", async () => {
    const u = newUser("up");
    const { id, sandboxId, wait, resize } = await sandboxToReplace(u);
    let late!: WorkflowInstanceCreateOptions;
    await unheard(u, (options) => (late = options));
    expect((await resize()).status).toBe(503);
    await wait("error");
    await env.CLOUD_SANDBOX.create(late as never);
    await expect.poll(async () => (await (await env.CLOUD_SANDBOX.get(late.id!)).status()).status, { timeout: 15_000 }).toBe("complete");
    expect((await machinesOf(u)).map((s) => s.id)).toEqual([sandboxId]);
    expect(await inside(u, (self) => self.sandboxBook.records.get(id))).toMatchObject({ state: "error", sandboxId });
  });

  it("a resize that has begun isn't given up, though nobody heard so", async () => {
    const u = newUser("up");
    const { id, sandboxId, wait, resize } = await sandboxToReplace(u);
    await unheard(u, async (options, self) => {
      await env.CLOUD_SANDBOX.create(options as never);
      await expect.poll(() => self.sandboxBook.records.get(id)!.workflow?.begun, { timeout: 10_000 }).toBe(true);
    });
    expect((await resize()).status).toBe(200);
    await wait("ready");
    const now = await inside(u, (self) => self.sandboxBook.records.get(id)!.sandboxId!);
    expect(now).not.toBe(sandboxId);
    expect((await machinesOf(u)).map((s) => s.id)).toEqual([now]);
  });

  it("a workflow that failed without a word about its create ends it", async () => {
    const u = newUser("up");
    const { chatId, deviceId } = await readySession(u);
    const { id } = await readyComputer(u);
    await inside(u, async (self) => {
      const [s, c] = [self.sessions.get(chatId)!, self.computers.get(id)!];
      const connectionId = s.connectionId;
      await self.creates.begin({ key: `${deviceId}-g${s.generation}`, kind: "session", recordId: chatId, provider: "boat", connectionId });
      await self.creates.begin({ key: `${id}-${c.generation}`, kind: "computer", recordId: id, provider: "boat", connectionId });
      expect(self.creates.making("boat")).toBe(true);
      await self.wfFailed(chatId, s.generation!, "x");
      await self.wfComputerFailed(id, c.generation!, "x");
      expect(self.creates.making("boat")).toBe(false);
      // Looked up all the same: its report may be what was lost.
      expect([...self.creates.open.values()].map((x) => x.lookAt! > Date.now())).toEqual([true, true]);
    });
  });
});

describe("the idle stop of a computer", () => {
  it("asks whether it runs before asking its engine", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    // A machine that sleeps by itself would wake for a command.
    await boatControl("__set", { sandboxId: sandbox!.id, state: "archived" });
    const before = await callsTo(sandbox!.id, "/commands");
    await idleDue(u);
    expect(await inside(u, (self) => self.computers.get(id)!.state)).toBe("stopped");
    expect(await callsTo(sandbox!.id, "/commands")).toBe(before);
  });

  it("doesn't let one that never answers run on for ever", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    // Its engine can't say (an old one, or a broken one).
    await idleDue(u);
    await idleDue(u);
    expect((await computers(u))[0]!.state).toBe("ready");
    // One answer in between starts the count over.
    await boatControl("__set", { sandboxId: sandbox!.id, idle: { busy: true } });
    await idleDue(u);
    await boatControl("__set", { sandboxId: sandbox!.id, idle: { unsupported: true } });
    await idleDue(u);
    await idleDue(u);
    expect((await computers(u))[0]!.state).toBe("ready");
    await idleDue(u);
    await waitComputer(u, id, "stopped");
  });

  it("asks a rejected account again in time", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { id, sandbox } = await readyComputer(u);
    await boatControl("__set", { sandboxId: sandbox!.id, idle: { busy: false, idleSinceMs: Date.now() - 3 * 3_600_000 } });
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    await long(u);
    expect((await call("POST", `${base(u)}/computers`, userBearer(u))).status).toBe(402);
    expect((await providers(u)).connections[0]!.status).toBe("needsReconnect");
    // Still refused: tried again within the hour or so, not in a loop.
    await idleDue(u);
    const next = await inside(u, (self) => self.computers.get(id)!.idleCheckAt!);
    expect(next).toBeGreaterThan(Date.now() + 10 * 60_000);
    expect(next).toBeLessThanOrEqual(Date.now() + 61 * 60_000);
    // The provider had a bad moment.
    await boatControl("__account", { account: u.userId, revoked: [] });
    await long(u);
    await idleDue(u);
    await waitComputer(u, id, "stopped");
    expect((await providers(u)).connections[0]!.status).toBe("connected");
  });
});

describe("a connection that needs reconnecting", () => {
  const connection = (u: TestUser) => inside(u, (self) => ({ ...self.connections.stored.connections[0]! }));
  const reject = (u: TestUser) =>
    inside(u, (self) => {
      Object.assign(self.connections.stored.connections[0]!, { status: "needsReconnect", verifiedAt: 0 });
    });

  it("is asked ever less often while its provider gives no answer", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { id } = await readyComputer(u);
    await reject(u);
    await boatControl("__fail", { account: u.userId, op: "limits", status: 503, code: "upstream", times: 1_000 });
    const waits: number[] = [];
    for (let i = 0; i < 5; i++) {
      await inside(u, (self) => {
        self.connections.stored.connections[0]!.askAgainAt &&= 1;
      });
      await idleDue(u);
      waits.push(Math.ceil((await inside(u, (self) => self.computers.get(id)!.idleCheckAt! - Date.now())) / 60_000));
      // Not asked again before that.
      const { askAgainAt } = await connection(u);
      await idleDue(u);
      expect((await connection(u)).askAgainAt).toBe(askAgainAt);
    }
    expect(waits).toEqual([1, 2, 10, 60, 60]);
    // An answer starts it over.
    await boatControl("__clear", { account: u.userId });
    await inside(u, (self) => {
      self.connections.stored.connections[0]!.askAgainAt = 1;
    });
    await idleDue(u);
    expect(await connection(u)).toMatchObject({ status: "connected", askAgainAt: undefined, silent: undefined });
  });

  it("works again when the account was renamed", async () => {
    const u = newUser("up");
    const { id } = await connectBoat(u);
    await readyComputer(u);
    await reject(u);
    await boatControl("__account", { account: u.userId, login: `${u.userId}-new` });
    await idleDue(u);
    expect(await connection(u)).toMatchObject({ status: "connected", accountKey: `${u.userId}-new/personal` });
    expect(await connectBoat(u, `${boatKey(u)}.2`)).toMatchObject({ id, computers: 1 });
  });

  it("takes another key of a renamed account for the same one", async () => {
    const [u, v] = [newUser("up"), newUser("up")];
    const { id } = await connectBoat(u);
    await readyComputer(u);
    await reject(u);
    await boatControl("__account", { account: u.userId, login: `${u.userId}-new` });
    expect(await connectBoat(u, `${boatKey(u)}.2`)).toMatchObject({ id, computers: 1, status: "connected" });

    // Known by its id, it needs no answer about the old key.
    await boatControl("__account", { account: v.userId, id: "usr_1" });
    const before = await connectBoat(v);
    await readyComputer(v);
    await boatControl("__account", { account: v.userId, login: `${v.userId}-new`, revoked: [boatKey(v)] });
    expect(await connectBoat(v, `${boatKey(v)}.2`)).toMatchObject({ id: before.id, computers: 1, status: "connected" });
  });

  it("a stuck delete waits for it without keeping the alarm firing", async () => {
    const u = newUser("up");
    const { chatId, sandboxId } = await readySession(u);
    await reject(u);
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    const next = await inside(u, async (self, ctx) => {
      Object.assign(self.sessions.get(chatId)!, { state: "deleting", deletingSince: Date.now() - 6 * 60_000 });
      const alarms: number[] = [];
      for (let i = 0; i < 3; i++) {
        // Each time what the last pass waited for is due.
        if (i > 0) self.sessions.get(chatId)!.deleteRetryAt = Date.now() - 1;
        await self.alarm();
        alarms.push((await ctx.storage.getAlarm())! - Date.now());
      }
      return alarms;
    });
    for (const ms of next) expect(ms).toBeGreaterThan(5_000);
    // And goes on once the account is back.
    await boatControl("__account", { account: u.userId, revoked: [] });
    await long(u);
    await due(u);
    await waitForSession(u, chatId, "gone");
    expect((await machine(sandboxId)).deleted).toBe(true);
  });
});

describe("the account", () => {
  it("never has more awake than allowed, however many start at once", async () => {
    const u = newUser("up");
    const project = await enableCloud(u);
    await setUse(u, { maxRunning: 2 });
    await readySession(u, "chat-1", project);
    await readySession(u, "chat-2", project);
    await inside(u, (self) => {
      for (const s of self.sessions.values()) Object.assign(s, { lastActiveAt: Date.now() - 3_600_000, lastHeartbeatAt: Date.now(), activeRuns: 0, clients: 0 });
    });
    const answers = await Promise.all(["chat-3", "chat-4", "chat-5", "chat-6"].map((chatId) => createSession(u, chatId, project.spaceId)));
    expect(answers.map((r) => r.status).sort()).toEqual([200, 200, 409, 409]);
    expect((await status(u)).awakeSessions).toBe(2);
    await waitForSession(u, "chat-1", "sleeping");
    await waitForSession(u, "chat-2", "sleeping");
    expect(await sessions(u)).toHaveLength(4);
  });

  it("asks for room before a failed start is tried again", async () => {
    const u = newUser("up");
    const project = await enableCloud(u);
    await refuse(u, "create");
    await createSession(u, "chat-0", project.spaceId);
    await waitForSession(u, "chat-0", "error");
    await readySession(u, "chat-1", project);
    await readySession(u, "chat-2", project);
    await inside(u, (self) => {
      for (const s of self.sessions.values()) if (s.state === "ready") Object.assign(s, { lastHeartbeatAt: Date.now(), activeRuns: 1 });
    });
    await setUse(u, { maxRunning: 2 });
    const refused = await sessionAct(u, "chat-0", "retry");
    expect(refused.status).toBe(409);
    expect(await refused.json()).toMatchObject({ error: "sandbox_limit", code: "agent_maximum", maximum: 2 });
    expect(await session(u, "chat-0")).toMatchObject({ state: "error" });
  });

  it("a send whose machine can't wake is told so, and stays queued", async () => {
    const u = newUser("up");
    const { chatId, deviceId } = await readySession(u);
    await sessionAct(u, chatId, "sleep");
    await waitForSession(u, chatId, "sleeping");
    const nudge = () => call("POST", `/device/${deviceId}/nudge`, userBearer(u), { chatId });
    await boatControl("__account", { account: u.userId, limits: { canStart: false, checkoutRequired: true } });
    await long(u);
    const refused = await nudge();
    expect(refused.status).toBe(402);
    expect(await refused.json()).toMatchObject({ error: "provider_refused", billingUrl: "https://boat.dev/dashboard?tab=billing" });
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${deviceId}`));
    const queued = await runInDurableObject(room, (_i, state) => [...state.storage.sql.exec("SELECT chat_id FROM pending_nudges")].map((r) => r.chat_id));
    expect(queued).toContain(chatId);

    await boatControl("__account", { account: u.userId, limits: { canStart: true, checkoutRequired: false } });
    await long(u);
    expect((await nudge()).status).toBe(200);
    await waitForSession(u, chatId, "starting");
  });

  it("says which account keeps Cloud from being off", async () => {
    const u = newUser("up");
    const { chatId } = await readySession(u);
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    await call("DELETE", base(u), userBearer(u));
    await waitForSession(u, chatId, "error");
    await expect.poll(async () => (await providers(u)).connections[0]!.status, { timeout: 15_000 }).toBe("needsReconnect");
    expect(await status(u)).toMatchObject({
      state: "deleting",
      error: `Reconnect your cloud provider: Cloud isn’t off yet, because a machine is left in your Boat account (${u.userId}@boat.test). Connect that account again, or disconnect it and keep the machine there.`
    });
    // Either way out finishes it.
    expect((await call("DELETE", `${base(u)}/providers/boat?forget=1`, userBearer(u))).status).toBe(200);
    await expect.poll(async () => (await status(u)).state, { timeout: 15_000 }).toBe("off");
  });

  it("a session on Halterio's own account, now closed, doesn't keep the alarm firing", async () => {
    const u = newUser("up");
    const { chatId } = await readySession(u);
    await inside(u, (self) => {
      self.sessions.get(chatId)!.connectionId = undefined;
      const { BOAT_API_KEY: _closed, ...rest } = self.connections.host.env;
      self.connections.host = { ...self.connections.host, env: rest };
    });
    await idleDue(u);
    const [state, next, alarm] = await inside(u, async (self, ctx) => [self.sessions.get(chatId)!.state, self.sessions.get(chatId)!.idleCheckAt!, (await ctx.storage.getAlarm())!] as const);
    expect(state).toBe("ready");
    expect(next).toBeGreaterThan(Date.now() + 60_000);
    expect(alarm).toBeGreaterThan(Date.now() + 500);
  });

  it("a trial that became a plan takes the auto-stop off what runs, once", async () => {
    const u = newUser("up");
    await boatControl("__account", { account: u.userId, limits: { trialComputeCapSeconds: 36_000 } });
    const { sandboxId, chatId } = await readySession(u);
    const { sandbox } = await readyComputer(u);
    // Without a cap from this server, a plan needs none.
    const patches = async (id: string) => (await boatState()).calls.filter((c) => c.sandboxId === id && c.method === "PATCH").map((c) => c.body);
    const [mine, theirs] = [(await patches(sandboxId)).length, (await patches(sandbox!.id)).length];
    await inside(u, (self) => {
      self.env = { ...self.env, CLOUD_TTL_SECONDS: undefined };
    });
    await boatControl("__account", { account: u.userId, limits: { trialComputeCapSeconds: null } });
    await long(u);
    await sessionAct(u, chatId, "retry"); // asks nothing of a ready one
    await addComputer(u);
    await expect.poll(async () => (await patches(sandboxId)).slice(mine), { timeout: 10_000 }).toEqual([{ ttlSeconds: null }]);
    await expect.poll(async () => (await patches(sandbox!.id)).slice(theirs), { timeout: 10_000 }).toEqual([{ ttlSeconds: null }]);
    await long(u);
    await addComputer(u);
    expect((await patches(sandboxId)).slice(mine)).toHaveLength(1);
  });

  it("looks at a machine only as often as its provider likes", async () => {
    const u = newUser("up");
    await connectBoat(u);
    const { sandbox } = await readyComputer(u);
    const gets = async () => (await boatState()).calls.filter((c) => c.sandboxId === sandbox!.id && c.method === "GET").length;
    const often = await gets();
    await computers(u);
    await computers(u);
    expect(await gets()).toBe(often + 2);
    await inside(u, (self) => {
      for (const c of self.connections.stored.connections) c.capabilities = { ...c.capabilities, pollSeconds: 60 };
    });
    await computers(u);
    await computers(u);
    expect(await gets()).toBe(often + 2);
  });
});

