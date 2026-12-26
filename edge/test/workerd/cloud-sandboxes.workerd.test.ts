import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { proofMessage } from "../../src/account-devices";
import { approvalMessage, lockMessage } from "../../src/account-lock";
import { runnerTokenMessage } from "../../src/cloud/crypto";
import { listSandboxes } from "../../src/cloud/ledger";
import { cloudAccountName } from "../../src/cloud/policy";
import {
  boatControl,
  boatState,
  call,
  connectBoat,
  BOAT_USE,
  enableCloud,
  enroll,
  fakeHostKey,
  newUser,
  readySession,
  runnerKey,
  runnerToken,
  setUse,
  userBearer,
  type TestUser
} from "./cloud-helpers";

const DAY = 86_400_000;

interface Sandbox {
  id: string;
  sessionId: string;
  sessionTitle?: string;
  name?: string;
  hostDeviceId: string;
  hostName?: string;
  state: string;
  machine: string;
  size: { id: string; vcpu: number; memoryGb: number; rate: number };
  clamped?: true;
  error?: string;
  failedAction?: string;
  address?: string;
  deviceId?: string;
  version?: string;
  awakeSince?: number;
  stoppedAt?: number;
  stopReason?: string;
  seconds: number;
  provider?: string;
  run?: { id: string; command: string; startedAt: number; endedAt?: number; exitCode?: number | null };
  ports?: { port: number; url: string }[];
}
interface Sandboxes {
  sandboxes: Sandbox[];
  limit: number;
  running: number;
  sessionLimit: number;
  machines: { id: string; vcpu: number; memoryGb: number; rate: number }[];
  gpu: boolean;
}
interface ErrorBody {
  error: string;
  message: string;
  limit?: number;
  running?: { id: string; sessionTitle?: string; hostName?: string }[];
}

const b64url = (bytes: ArrayBuffer | Uint8Array): string => {
  const raw = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = "";
  for (const b of raw) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

/** A computer of `u`'s in the account directory; returns its Direct Link key. */
const publishComputer = async (u: TestUser, deviceId: string): Promise<string> => (await publishSigner(u, deviceId)).publicKey;

const publishSigner = async (u: TestUser, deviceId: string) => {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const signingKey = b64url((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  const publicKey = b64url(crypto.getRandomValues(new Uint8Array(32)));
  const message = proofMessage(u.userId, { deviceId, kind: "computer", publicKey, signingKey });
  const proof = b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(message)));
  const res = await call("POST", "/account/devices", userBearer(u), { deviceId, kind: "computer", name: deviceId, platform: "macos", publicKey, signingKey, proof });
  expect(res.status, await res.clone().text()).toBe(200);
  const sign = async (text: string) => b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(text)));
  return { publicKey, sign };
};

/** Turns `u`'s account lock on with the computer `deviceId` as its root. */
const lockAccount = async (u: TestUser, deviceId: string, sign: (text: string) => Promise<string>) => {
  type Entry = Parameters<typeof approvalMessage>[3] & { deviceId: string };
  const { devices } = (await (await call("GET", "/account/devices", userBearer(u))).json()) as { devices: Entry[] };
  const lock = { enabled: true, generation: 1, seq: 1, rootDeviceId: deviceId, by: deviceId };
  const approval = { deviceId, generation: 1, sig: await sign(approvalMessage(u.userId, 1, deviceId, devices.find((d) => d.deviceId === deviceId)!)) };
  const on = await call("POST", "/account/lock", userBearer(u), { lock: { ...lock, sig: await sign(lockMessage(u.userId, lock)) }, approvals: [{ deviceId, approval }] });
  expect(on.status, await on.clone().text()).toBe(200);
};

const account = (u: TestUser) => env.CLOUD_ACCOUNTS!.get(env.CLOUD_ACCOUNTS!.idFromName(cloudAccountName(u.orgId, u.userId)));

const path = (u: TestUser, rest = "") => `/cloud/${u.orgId}/sandboxes${rest}`;
const list = async (u: TestUser, bearer = userBearer(u)) => (await (await call("GET", path(u), bearer)).json()) as Sandboxes;
const create = (u: TestUser, body: Record<string, unknown>, bearer = userBearer(u)) =>
  call("POST", path(u), bearer, { key: `k-${crypto.randomUUID()}`, sessionId: `chat-${crypto.randomUUID().slice(0, 8)}`, hostDeviceId: "mac-1", ...body });
const made = async (u: TestUser, body: Record<string, unknown> = {}, bearer = userBearer(u)) => {
  const res = await create(u, body, bearer);
  expect(res.status, await res.clone().text()).toBe(200);
  return (await res.json()) as Sandbox;
};
const act = (u: TestUser, id: string, action: string, body?: unknown, bearer = userBearer(u)) => call("POST", path(u, `/${id}/${action}`), bearer, body);

const waitFor = async (u: TestUser, id: string, state: string, timeout = 15_000) => {
  await expect
    .poll(async () => (await list(u)).sandboxes.find((s) => s.id === id)?.state ?? "gone", { timeout, interval: 50 })
    .toBe(state);
  return (await list(u)).sandboxes.find((s) => s.id === id);
};

const providerId = async (u: TestUser, id: string): Promise<string> =>
  runInDurableObject(account(u), (instance) => {
    const book = (instance as unknown as { sandboxBook: { records: Map<string, { sandboxId?: string }> } }).sandboxBook;
    return book.records.get(id)!.sandboxId!;
  });

describe("Cloud sandboxes", () => {
  it("need a connected cloud provider; come from the edge with nothing of the account in them; one per key", async () => {
    const u = newUser("sb");
    const hidden = await call("GET", path(u), userBearer(u));
    expect(hidden.status).toBe(503);
    expect(((await hidden.json()) as ErrorBody).error).toBe("unavailable");
    const refused = await create(u, {});
    expect(refused.status).toBe(402);
    expect((await refused.json()) as ErrorBody).toEqual({ error: "provider_not_connected", message: "Connect a cloud provider to use Cloud." });

    await connectBoat(u);
    expect(await list(u)).toEqual({
      sandboxes: [],
      limit: 1000,
      running: 0,
      sessionLimit: 1000,
      use: BOAT_USE,
      gpu: false,
      machines: [
        { id: "small", vcpu: 2, memoryGb: 4, rate: 1, price: "$0.018 an hour" },
        { id: "default", vcpu: 4, memoryGb: 8, rate: 1, price: "$0.036 an hour" },
        { id: "large", vcpu: 8, memoryGb: 16, rate: 1, price: "$0.072 an hour" },
        { id: "xlarge", vcpu: 16, memoryGb: 32, rate: 1, price: "$0.20 an hour" }
      ]
    });
    const key = "session-1:a";
    const first = await made(u, { key, sessionId: "chat-1", sessionTitle: "Fix\nthe tests", hostName: "Studio" });
    expect(first).toMatchObject({
      sessionId: "chat-1",
      sessionTitle: "Fix the tests",
      hostDeviceId: "mac-1",
      hostName: "Studio",
      state: "provisioning",
      machine: "default",
      size: { id: "default", vcpu: 4, memoryGb: 8, rate: 1 },
      provider: "boat",
      seconds: 0
    });
    expect(first.id).toMatch(/^sb-[0-9a-f-]{36}$/);
    // The same key, again and again: the same sandbox, whatever its state.
    expect((await made(u, { key, sessionId: "chat-1" })).id).toBe(first.id);
    const ready = (await waitFor(u, first.id, "ready"))!;
    expect((await made(u, { key, sessionId: "chat-1" })).id).toBe(first.id);
    // A second ask for the same session on the same host: still that one.
    expect((await made(u, { sessionId: "chat-1" })).id).toBe(first.id);
    // The key belongs to that session.
    const clash = await create(u, { key, sessionId: "chat-2" });
    expect(clash.status).toBe(409);
    expect(((await clash.json()) as ErrorBody).error).toBe("key_conflict");

    const sandboxId = await providerId(u, first.id);
    const machine = (await boatState()).sandboxes.find((s) => s.id === sandboxId)!;
    // No vault enrollment, no link, nothing of the account: only its id.
    expect(machine.env).toEqual({ HALTERIO_CLOUD_SANDBOX: first.id });
    expect(ready).toMatchObject({ address: `wss://${sandboxId}-28655.on.boat.test`, version: "0.5.0" });
    const commands = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId && c.path.endsWith("/commands")).map((c) => String(c.body?.command));
    expect(commands.some((c) => c.includes("HALTERIO_RELEASES_URL=") && c.includes("HALTERIO_DEVICE_NAME='Cloud sandbox'"))).toBe(true);
    // The engine's unit carries the id, so it answers the sandbox RPCs.
    expect(commands.some((c) => c.includes(`HALTERIO_CLOUD_SANDBOX='${first.id}'`))).toBe(true);
    expect(commands.some((c) => c.includes("vault-enroll"))).toBe(false);
    // Created noEnv, with an auto-stop (as long as a silent host has; the test
    // server's CLOUD_TTL_SECONDS is shorter, so that wins).
    const createCall = (await boatState()).calls.find((c) => c.method === "POST" && c.path === "/sandboxes" && (c.body as { env?: Record<string, string> })?.env?.HALTERIO_CLOUD_SANDBOX === first.id)!;
    expect(createCall.body).toMatchObject({ type: "default", noEnv: true, ttlSeconds: 7200 });

    // In the ledger and known to the index, so no scan calls it an orphan.
    const rows = await runInDurableObject(account(u), () => undefined).then(() =>
      runInDurableObject(account(u), (_i, state) => listSandboxes(state.storage.sql))
    );
    expect(rows).toEqual([expect.objectContaining({ provider: "boat", sandboxId, chatId: first.id, type: "default" })]);
    const index = env.CLOUD_INDEX!.get(env.CLOUD_INDEX!.idFromName("index1"));
    await expect.poll(async () => (await index.knownSandboxes("boat")).includes(sandboxId)).toBe(true);
  });

  it("place by needs, clamp to what the account can make, refuse a GPU", async () => {
    const u = newUser("sb");
    // A trial: Boat has the bigger machines off, and wants an auto-stop.
    await boatControl("__account", {
      account: u.userId,
      limits: {
        trialComputeCapSeconds: 36_000,
        machineTypes: [{ type: "small", available: true }, { type: "default", available: true }, { type: "large", available: false }, { type: "xlarge", available: false }]
      }
    });
    await connectBoat(u);
    expect((await made(u, { needs: { vcpu: 1, memoryGb: 2 } })).machine).toBe("small");
    const clamped = await made(u, { needs: { vcpu: 16 } });
    expect(clamped).toMatchObject({ machine: "default", clamped: true });
    const gpu = await create(u, { needs: { gpu: true } });
    expect(gpu.status).toBe(422);
    expect((await gpu.json()) as ErrorBody).toEqual({ error: "gpu_unavailable", message: "No GPU machines are available yet." });
    const big = await create(u, { machine: "large" });
    expect(big.status).toBe(409);
    expect((await big.json()) as ErrorBody).toEqual({
      error: "machine_unavailable",
      message: "Your Boat account has no machine of that size for this. It can make: 2 cores, 4 GB; 4 cores, 8 GB."
    });
    expect((await create(u, { machine: "huge" })).status).toBe(400);
    expect((await create(u, { needs: { vcpu: -1 } })).status).toBe(400);
    expect((await create(u, { key: "bad key" })).status).toBe(400);
  });

  /** Sandboxes that are up and in use, up to `leave` below 16. Only
   * records: what counts is how many run. */
  const fill = (u: TestUser, leave: number) =>
    runInDurableObject(account(u), (instance) => {
      const { records } = (instance as unknown as { sandboxBook: { records: Map<string, Record<string, unknown>> } }).sandboxBook;
      for (let n = records.size; n < 16 - leave; n++) {
        const id = `sb-00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
        records.set(id, { id, key: id, sessionId: `chat-full-${n}`, hostDeviceId: "mac-1", state: "ready", generation: 1, createdAt: n, machine: "default", provider: "boat", busy: true, lastActivityAt: Date.now() });
      }
    });

  it("run at most as many at once as the person set; an idle one gives way, busy ones don't", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    await setUse(u, { maxRunning: 16 });
    const a = await made(u, { sessionTitle: "First", hostName: "Studio" });
    const b = await made(u, { sessionTitle: "Second" });
    const c = await made(u, {});
    const d = await made(u, {});
    await fill(u, 0);
    // All on their way up or busy: none can give way, so one more is refused.
    const over = await create(u, {});
    expect(over.status).toBe(409);
    const body = (await over.json()) as ErrorBody;
    expect(body).toMatchObject({
      error: "sandbox_limit",
      code: "agent_maximum",
      maximum: 16,
      limit: 16,
      message: "Agents may run 16 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, on the Cloud page of Settings."
    });
    expect(body.running).toHaveLength(16);
    expect(body.running).toEqual(
      expect.arrayContaining([{ id: a.id, sessionTitle: "First", hostName: "Studio" }, { id: b.id, sessionTitle: "Second" }, { id: c.id }, { id: d.id }])
    );
    expect((await list(u)).running).toBe(16);
    for (const s of [a, b, c, d]) await waitFor(u, s.id, "ready");
    // Up, their hosts at work or not heard from yet: still none gives way.
    expect((await act(u, a.id, "activity", { busy: true })).status).toBe(204);
    expect((await create(u, {})).status).toBe(409);

    type Rec = { lastActivityAt?: number; busy?: boolean; state: string };
    const quiet = (id: string, ms: number) =>
      runInDurableObject(account(u), (instance) => {
        const book = (instance as unknown as { sandboxBook: { records: Map<string, Rec> } }).sandboxBook;
        book.records.get(id)!.lastActivityAt = Date.now() - ms;
      });
    // a's host is done with it, and has been for a moment; b's said so just
    // now. a gives way to the next one, and keeps its machine.
    expect((await act(u, a.id, "activity", { busy: false })).status).toBe(204);
    expect((await act(u, b.id, "activity", { busy: false })).status).toBe(204);
    await quiet(a.id, 20_000);
    const e = await made(u, {});
    expect((await list(u)).sandboxes.find((s) => s.id === a.id)!.state).toMatch(/^stopp(ing|ed)$/);
    expect((await list(u)).running).toBe(16);
    // It says why it stopped, so its host can tell its agent.
    expect((await waitFor(u, a.id, "stopped"))!.stopReason).toBe("room");
    await waitFor(u, e.id, "ready");
    const machine = await providerId(u, a.id);
    expect((await boatState()).sandboxes.find((s) => s.id === machine)?.deleted ?? false).toBe(false);

    // a starts again: of the two idle ones, the one idle longer stops. c's
    // host went silent (no post for minutes), which counts as idle too.
    await quiet(b.id, 30_000);
    await quiet(c.id, 10 * 60_000);
    expect((await act(u, a.id, "start")).status).toBe(200);
    await waitFor(u, c.id, "stopped");
    expect((await waitFor(u, a.id, "ready"))!.stopReason).toBeUndefined();
    expect((await list(u)).sandboxes.find((s) => s.id === b.id)!.state).toBe("ready");
    // A start forgets what the host said before: a is in use until it speaks.
    await quiet(a.id, 20_000);
    await quiet(b.id, 0);
    const refused = await act(u, c.id, "start");
    expect(refused.status).toBe(409);
    expect(((await refused.json()) as ErrorBody).error).toBe("sandbox_limit");
    // A stopped one doesn't count.
    expect((await act(u, b.id, "stop")).status).toBe(200);
    expect((await waitFor(u, b.id, "stopped"))!.stopReason).toBe("person");
    expect((await act(u, c.id, "start")).status).toBe(200);
    await waitFor(u, c.id, "ready");
  });

  it("give one session as many as it names", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const first = await made(u, { sessionId: "chat-1", sessionTitle: "Split the tests" });
    expect(first.name).toBeUndefined();
    const second = await made(u, { sessionId: "chat-1", name: "shard-2" });
    expect(second.id).not.toBe(first.id);
    expect(second).toMatchObject({ sessionId: "chat-1", name: "shard-2", state: "provisioning" });
    // The same name again: the same sandbox. No name: the first.
    expect((await made(u, { sessionId: "chat-1", name: "shard-2" })).id).toBe(second.id);
    expect((await made(u, { sessionId: "chat-1" })).id).toBe(first.id);
    for (let n = 3; n <= 10; n++) await made(u, { sessionId: "chat-1", name: `more-${n}` });
    // Another session has its own.
    expect((await made(u, { sessionId: "chat-2", name: "shard-3" })).name).toBe("shard-3");
    for (const name of ["Shard", "-a", "a b", "x".repeat(25), 3]) {
      expect((await create(u, { sessionId: "chat-1", name })).status, String(name)).toBe(400);
    }
    // Deleted, its name is free.
    await waitFor(u, second.id, "ready");
    expect((await call("DELETE", path(u, `/${second.id}`), userBearer(u))).status).toBe(204);
    expect((await made(u, { sessionId: "chat-1", name: "shard-2" })).id).not.toBe(second.id);
  });

  it("stop, start, resize up keeping the disk, and delete", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const s = await made(u, {});
    await waitFor(u, s.id, "ready");
    const sandboxId = await providerId(u, s.id);
    // Busy while a lifecycle runs.
    expect((await act(u, s.id, "stop")).status).toBe(200);
    const busy = await act(u, s.id, "start");
    expect([200, 409]).toContain(busy.status);
    const stopped = (await waitFor(u, s.id, "stopped"))!;
    expect(stopped.stoppedAt).toBeGreaterThan(0);
    expect((await act(u, s.id, "start")).status).toBe(200);
    await waitFor(u, s.id, "ready");

    // The same or a smaller size: nothing happens.
    const same = await act(u, s.id, "resize", { machine: "small" });
    expect(same.status).toBe(200);
    expect((await same.json()) as Sandbox & { fresh: boolean }).toMatchObject({ state: "ready", machine: "default", fresh: false });
    expect((await act(u, s.id, "resize", {})).status).toBe(400);

    // Up: stopped, then resumed on the new size with its disk.
    const up = await act(u, s.id, "resize", { needs: { memoryGb: 12 } });
    expect(up.status, await up.clone().text()).toBe(200);
    expect((await up.json()) as Sandbox & { fresh: boolean }).toMatchObject({ state: "starting", machine: "large", fresh: false });
    const resized = (await waitFor(u, s.id, "ready"))!;
    expect(resized.size).toMatchObject({ id: "large", vcpu: 8, memoryGb: 16, rate: 1 });
    expect(await providerId(u, s.id)).toBe(sandboxId);
    const fake = await boatState();
    expect((fake.sandboxes.find((x) => x.id === sandboxId) as unknown as { type: string }).type).toBe("large");
    expect(fake.calls.some((c) => c.sandboxId === sandboxId && c.path.endsWith("/resume") && (c.body as { type?: string })?.type === "large")).toBe(true);

    expect((await call("DELETE", path(u, `/${s.id}`), userBearer(u))).status).toBe(204);
    await waitFor(u, s.id, "gone");
    const calls = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId);
    expect(calls.filter((c) => c.method === "DELETE")).toHaveLength(1);
    // Idempotent.
    expect((await call("DELETE", path(u, `/${s.id}`), userBearer(u))).status).toBe(204);
    expect((await act(u, s.id, "start")).status).toBe(404);
  });

  it("aren't made for a computer the account lock hasn't approved: it could never use one", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const { sign } = await publishSigner(u, "mac-1");
    await lockAccount(u, "mac-1", sign);
    await publishComputer(u, "mac-2");
    const refused = await create(u, { hostDeviceId: "mac-2" });
    expect(refused.status).toBe(403);
    expect(((await refused.json()) as ErrorBody).error).toBe("not_approved");
    expect((await list(u)).sandboxes).toEqual([]);
    await made(u, { hostDeviceId: "mac-1" });
  });

  it("pair only with its host, by the key the directory lists, pinning its identity", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const s = await made(u, { hostDeviceId: "mac-1" });
    await waitFor(u, s.id, "ready");
    const sandboxId = await providerId(u, s.id);
    const pairPath = `/${s.id}/pair`;
    const notHost = await call("POST", path(u, pairPath), userBearer(u), { deviceId: "mac-2" });
    expect(notHost.status).toBe(403);
    expect(((await notHost.json()) as ErrorBody).error).toBe("not_host");
    const unlisted = await call("POST", path(u, pairPath), userBearer(u), { deviceId: "mac-1" });
    expect(unlisted.status).toBe(409);
    expect(((await unlisted.json()) as ErrorBody).error).toBe("not_in_directory");

    const key = await publishComputer(u, "mac-1");
    const paired = await call("POST", path(u, pairPath), userBearer(u), { deviceId: "mac-1" });
    expect(paired.status, await paired.clone().text()).toBe(200);
    expect(await paired.json()).toEqual({
      link: `halterio://pair?v=1&d=dev-${sandboxId}&k=${fakeHostKey(sandboxId)}&s=secret`,
      address: `wss://${sandboxId}-28655.on.boat.test`,
      name: "Cloud sandbox"
    });
    const pairCommand = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId && String(c.body?.command).includes("HALTERIO_CONTROLLER_NAME=")).at(-1)!;
    expect(String(pairCommand.body?.command)).toContain(`HALTERIO_APPROVE_KEY='${key}'`);
    // The host gets what the sandbox engine's RPCs need, nothing more.
    expect(String(pairCommand.body?.command)).toContain("HALTERIO_SCOPES='observe,terminal'");
    expect((await list(u)).sandboxes[0]!.deviceId).toBe(`dev-${sandboxId}`);
    // Not listed in the account directory: only its host knows it.
    const devices = (await (await call("GET", "/account/devices", userBearer(u))).json()) as { devices: { deviceId: string }[] };
    expect(devices.devices.map((d) => d.deviceId)).toEqual(["mac-1"]);

    // An engine that reports another identity later is refused.
    await boatControl("__set", { sandboxId, offerId: "someone-else" });
    const swapped = await call("POST", path(u, pairPath), userBearer(u), { deviceId: "mac-1" });
    expect(swapped.status).toBe(409);
    expect(((await swapped.json()) as ErrorBody).error).toBe("identity_changed");
  });

  it("record the host's activity and publish ports it may show", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const s = await made(u, {});
    await waitFor(u, s.id, "ready");
    const sandboxId = await providerId(u, s.id);
    const run = { id: "run-1", command: `npm test ${"-v ".repeat(600)}`, startedAt: Date.now() };
    expect((await act(u, s.id, "activity", { run, sessionTitle: "Renamed" })).status).toBe(204);
    const seen = (await list(u)).sandboxes[0]!;
    expect(seen.sessionTitle).toBe("Renamed");
    expect(seen.run).toMatchObject({ id: "run-1", startedAt: run.startedAt });
    expect(seen.run!.command.length).toBe(1000);

    const port = await act(u, s.id, "port", { port: 3000 });
    expect(port.status, await port.clone().text()).toBe(200);
    const minted = (await port.json()) as { port: number; url: string; public: boolean };
    expect(minted).toEqual({ port: 3000, url: `https://${sandboxId}-3000.on.boat.test`, public: true });
    // The same port again: the same URL, no new call.
    expect(await (await act(u, s.id, "port", { port: 3000 })).json()).toEqual(minted);
    // A server on every interface (python3 -m http.server): Boat's loopback
    // relay can't take the port, so it is relayed to the machine's address.
    await boatControl("__set", { sandboxId, boundPorts: [8000] });
    const wide = await act(u, s.id, "port", { port: 8000 });
    expect(wide.status, await wide.clone().text()).toBe(200);
    expect(await wide.json()).toEqual({ port: 8000, url: `https://${sandboxId}-8000.on.boat.test`, public: true });
    const hosted = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId && c.method === "HOSTED").map((c) => [c.path, c.body?.localhost]);
    expect(hosted).toEqual([["28655", true], ["3000", true], ["8000", false]]);
    expect((await act(u, s.id, "port", { port: 28655 })).status).toBe(400);
    expect((await act(u, s.id, "port", { port: 0 })).status).toBe(400);

    const bad = await act(u, s.id, "activity", { ports: [{ port: 3000, url: "https://evil.example" }] });
    expect(bad.status).toBe(400);
    expect(((await bad.json()) as ErrorBody).error).toBe("unknown_port");
    expect((await act(u, s.id, "activity", { run: { ...run, endedAt: Date.now(), exitCode: 1 }, ports: [{ port: 3000, url: minted.url }] })).status).toBe(204);
    expect((await list(u)).sandboxes[0]).toMatchObject({ run: { exitCode: 1 }, ports: [{ port: 3000, url: minted.url }] });
    expect((await act(u, s.id, "activity", { run: { id: "x" } })).status).toBe(400);

    // Stopped: nothing answers there, so no port is shown; after a start the
    // same port is published again with the same URL, without the provider.
    expect((await act(u, s.id, "stop")).status).toBe(200);
    const asleep = (await waitFor(u, s.id, "stopped"))!;
    expect(asleep.ports ?? []).toEqual([]);
    expect((await act(u, s.id, "start")).status).toBe(200);
    await waitFor(u, s.id, "ready");
    const hostedBefore = (await boatState()).calls.filter((c) => c.sandboxId === sandboxId && c.method === "HOSTED").length;
    expect(await (await act(u, s.id, "port", { port: 3000 })).json()).toEqual(minted);
    expect((await boatState()).calls.filter((c) => c.sandboxId === sandboxId && c.method === "HOSTED").length).toBe(hostedBefore);
  });

  it("say how long they have been awake in all", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const s = await made(u, {});
    await waitFor(u, s.id, "ready");
    await runInDurableObject(account(u), (instance) => {
      const book = (instance as unknown as { sandboxBook: { records: Map<string, { awakeSince?: number }> } }).sandboxBook;
      book.records.get(s.id)!.awakeSince = Date.now() - 90_000;
    });
    expect((await list(u)).sandboxes[0]!.seconds).toBeGreaterThanOrEqual(90);
    expect((await act(u, s.id, "stop")).status).toBe(200);
    const { seconds } = (await waitFor(u, s.id, "stopped"))!;
    expect(seconds).toBeGreaterThanOrEqual(90);
    // Stopped, it no longer counts.
    await new Promise((r) => setTimeout(r, 1100));
    expect((await list(u)).sandboxes[0]!.seconds).toBe(seconds);
  });

  it("stop when idle, stop when the host went silent, delete when left stopped", async () => {
    const u = newUser("sb");
    await connectBoat(u);
    const s = await made(u, {});
    await waitFor(u, s.id, "ready");
    const sandboxId = await providerId(u, s.id);
    type Rec = { idleCheckAt?: number; lastActivityAt?: number; stoppedAt?: number; state: string };
    type Account = { sandboxBook: { records: Map<string, Rec> }; alarm(): Promise<void> };
    const due = (patch: Partial<Rec>) =>
      runInDurableObject(account(u), async (instance) => {
        const self = instance as unknown as Account;
        Object.assign(self.sandboxBook.records.get(s.id)!, patch);
        await self.alarm();
        return { ...self.sandboxBook.records.get(s.id) } as Rec;
      });
    const set = (body: Record<string, unknown>) => boatControl("__set", { sandboxId, ...body });

    // The host posted a minute ago: the engine's idleness alone doesn't stop it.
    await set({ idle: { busy: false, idleSinceMs: Date.now() - 3_600_000 } });
    const kept = await due({ idleCheckAt: 0, lastActivityAt: Date.now() - 60_000 });
    expect(kept.state).toBe("ready");
    expect(kept.idleCheckAt).toBeGreaterThan(Date.now() + 10 * 60_000);
    // Busy, the host quiet for an hour: still up, checked again soon.
    await set({ idle: { busy: true } });
    const busy = await due({ idleCheckAt: 0, lastActivityAt: Date.now() - 3_600_000 });
    expect(busy.state).toBe("ready");
    expect(busy.idleCheckAt).toBeLessThan(Date.now() + 6 * 60_000);
    // Busy, but nothing from the host for six hours: stopped.
    expect((await due({ idleCheckAt: 0, lastActivityAt: Date.now() - 7 * 3_600_000 })).state).toBe("stopping");
    expect((await waitFor(u, s.id, "stopped"))!.stopReason).toBe("idle");

    // Started again, then idle on both counts: stopped.
    expect((await act(u, s.id, "start")).status).toBe(200);
    await waitFor(u, s.id, "ready");
    await set({ idle: { busy: false, idleSinceMs: Date.now() - 3_600_000 } });
    expect((await due({ idleCheckAt: 0, lastActivityAt: Date.now() - 20 * 60_000 })).state).toBe("stopping");
    await waitFor(u, s.id, "stopped");
    // An activity post on a stopped one starts nothing.
    expect((await act(u, s.id, "activity", { sessionTitle: "still here" })).status).toBe(204);
    expect((await list(u)).sandboxes[0]!.state).toBe("stopped");

    // Left stopped past the keep window: deleted.
    expect((await due({ stoppedAt: Date.now() - 8 * DAY })).state).toBe("deleting");
    await waitFor(u, s.id, "gone");
    expect((await boatState()).sandboxes.find((x) => x.id === sandboxId)!.deleted).toBe(true);
  });
});

describe("Cloud sandboxes for a Cloud computer's engine", () => {
  /** A ready, paired, vault-enrolled Cloud computer and its engine's
   * `sandbox` token request. */
  const computerEngine = async (u: TestUser) => {
    await enableCloud(u);
    const added = (await (await call("POST", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as { id: string };
    await expect
      .poll(async () => ((await (await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as { computers: { id: string; state: string }[] }).computers.find((c) => c.id === added.id)?.state, { timeout: 15_000, interval: 50 })
      .toBe("ready");
    const computers = (await (await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u))).json()) as { computers: { id: string; sandbox: { id: string } }[] };
    const machineId = computers.computers.find((c) => c.id === added.id)!.sandbox.id;
    const enrollment = (await boatState()).calls
      .filter((c) => c.sandboxId === machineId && c.path.endsWith("/commands"))
      .map((c) => /HALTERIO_VAULT_ENROLL='([^']+)'/.exec(String(c.body?.command)))
      .find((m) => m !== null)!;
    const [, , vaultDevice, code] = enrollment[1]!.split(".");
    const key = await runnerKey();
    expect((await enroll(u, vaultDevice!, code!, key.publicKey)).status).toBe(200);
    const token = async (scope: string | undefined, ts = Date.now()) =>
      call("POST", "/runner/token", undefined, {
        ...u,
        deviceId: vaultDevice,
        ts,
        ...(scope ? { scope } : {}),
        sig: await key.sign(runnerTokenMessage(u.orgId, u.userId, vaultDevice!, ts))
      });
    return { computerId: added.id, machineId, engineId: `dev-${machineId}`, vaultDevice: vaultDevice!, key, token };
  };

  it("reach only the sandboxes that computer hosts, while it lives", async () => {
    const u = newUser("sbc");
    const cc = await computerEngine(u);
    // Not before the computer reported its Direct Link id.
    expect((await cc.token("sandbox")).status).toBe(409);
    expect((await call("POST", `/cloud/${u.orgId}/computers/${cc.computerId}/pair`, userBearer(u), { name: "Mac" })).status).toBe(200);
    const minted = await cc.token("sandbox", Date.now() + 1);
    expect(minted.status, await minted.clone().text()).toBe(200);
    const bearer = `Bearer ${((await minted.json()) as { accessToken: string }).accessToken}`;
    const claims = JSON.parse(atob(bearer.split(".")[1]!.replace(/-/g, "+").replace(/_/g, "/"))) as { dev: string; scp: string; sub: string };
    expect(claims).toMatchObject({ dev: cc.engineId, scp: "sandbox", sub: u.userId });

    // The person's own sandbox, on their laptop.
    const mine = await made(u, { hostDeviceId: "mac-1" });
    // The computer makes one for itself, and only for itself.
    const own = await made(u, { hostDeviceId: cc.engineId, sessionTitle: "On the computer" }, bearer);
    expect(own.hostDeviceId).toBe(cc.engineId);
    const forOther = await create(u, { hostDeviceId: "mac-1" }, bearer);
    expect(forOther.status).toBe(403);
    // It lists its own; the person lists both.
    expect((await list(u, bearer)).sandboxes.map((s) => s.id)).toEqual([own.id]);
    expect((await list(u)).sandboxes.map((s) => s.id).sort()).toEqual([mine.id, own.id].sort());
    // Another host's sandbox doesn't exist for it.
    for (const action of ["start", "stop", "activity", "port", "screen"]) {
      expect((await act(u, mine.id, action, { port: 3000, view: "desktop" }, bearer)).status, action).toBe(404);
    }
    expect((await act(u, mine.id, "pair", { deviceId: "mac-1" }, bearer)).status).toBe(404);
    expect((await call("DELETE", path(u, `/${mine.id}`), bearer)).status).toBe(404);
    await waitFor(u, own.id, "ready");
    expect((await act(u, own.id, "activity", { sessionTitle: "Mine" }, bearer)).status).toBe(204);
    // Its own pairing: the computer is a Cloud entry the edge itself listed.
    const pair = await act(u, own.id, "pair", { deviceId: cc.engineId }, bearer);
    expect(pair.status, await pair.clone().text()).toBe(200);
    // The offer approves only the key the computer pinned at its first
    // pairing, and grants only what the sandbox engine's RPCs need.
    const ownMachine = await providerId(u, own.id);
    const ownPair = (await boatState()).calls.filter((c) => c.sandboxId === ownMachine && String(c.body?.command).includes("HALTERIO_CONTROLLER_NAME=")).at(-1)!;
    expect(String(ownPair.body?.command)).toContain(`HALTERIO_APPROVE_KEY='${fakeHostKey(cc.machineId)}'`);
    expect(String(ownPair.body?.command)).toContain("HALTERIO_SCOPES='observe,terminal'");

    // Nothing else of the account.
    expect((await call("GET", `/cloud/${u.orgId}/computers`, bearer)).status).toBe(403);
    expect((await call("GET", `/cloud/${u.orgId}`, bearer)).status).toBe(403);
    expect((await call("GET", `/cloud/${u.orgId}/billing`, bearer)).status).toBe(403);
    expect((await call("POST", `/cloud/${u.orgId}/billing/portal`, bearer, {})).status).toBe(403);
    expect((await call("POST", "/vault/org1/grant", bearer, { provider: "anthropic-key", deviceId: cc.vaultDevice, ts: 1, sig: "c2ln" })).status).toBe(403);
    expect((await call("GET", "/account/devices", bearer)).status).toBe(403);
    expect((await call("GET", `/device/${cc.engineId}/ws?role=host`, bearer)).status).toBe(403);
    // Another user's sandboxes are another account's: it can't name them.
    const other = newUser("sbo");
    await connectBoat(other);
    const theirs = await made(other, {});
    expect((await call("GET", `/cloud/${other.orgId}/sandboxes/${theirs.id}/start`, bearer)).status).toBe(404);
    expect((await call("POST", `/cloud/${other.orgId}/sandboxes/${theirs.id}/stop`, bearer)).status).toBe(404);

    // Its other tokens don't reach sandboxes.
    const vault = `Bearer ${await runnerToken(u, cc.vaultDevice, cc.key)}`;
    expect((await call("GET", path(u), vault)).status).toBe(403);
    const link = await cc.token("link", Date.now() + 2);
    const linkBearer = `Bearer ${((await link.json()) as { accessToken: string }).accessToken}`;
    expect((await call("GET", path(u), linkBearer)).status).toBe(403);

    // Deleting the computer ends its access and deletes what it hosted.
    expect((await call("DELETE", `/cloud/${u.orgId}/computers/${cc.computerId}`, userBearer(u))).status).toBe(200);
    expect((await call("GET", path(u), bearer)).status).toBe(403);
    await waitFor(u, own.id, "gone");
    expect((await list(u)).sandboxes.map((s) => s.id)).toEqual([mine.id]);
  });

  it("refuse a session machine's runner token", async () => {
    const u = newUser("sbr");
    const { deviceId, key } = await readySession(u);
    const bearer = `Bearer ${await runnerToken(u, deviceId, key)}`;
    expect((await call("GET", path(u), bearer)).status).toBe(403);
    expect((await create(u, { hostDeviceId: deviceId }, bearer)).status).toBe(403);
    // Asking for a sandbox token as a session runner: refused.
    const ts = Date.now() + 10;
    const asked = await call("POST", "/runner/token", undefined, {
      ...u,
      deviceId,
      ts,
      scope: "sandbox",
      sig: await key.sign(runnerTokenMessage(u.orgId, u.userId, deviceId, ts))
    });
    expect(asked.status).toBe(400);
  });
});
