/**
 * A person's cloud providers end to end (docs/design/cloud-providers.md §3 to
 * §6): the routes, the CloudAccount's connections and the lifecycles leasing
 * through the vault stand-in (fixture.ts), against Boat accounts of the fake
 * Boat API. The vault's own rules are tested in edge/vault.
 */
import { SELF, env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import type { CloudProvidersView } from "../../src/cloud/connections";
import type { ComputerRecord } from "../../src/cloud/computers";
import type { Verified } from "../../src/auth";
import { cloudAccountName } from "../../src/cloud/policy";
import { providerRoute } from "../../src/cloud/provider-routes";
import type { Env } from "../../src/env";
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
  sessions,
  status,
  userBearer,
  type TestUser
} from "./cloud-helpers";

const account = (u: TestUser) => env.CLOUD_ACCOUNTS.get(env.CLOUD_ACCOUNTS.idFromName(cloudAccountName(u.orgId, u.userId)));

const at = (u: TestUser, rest = "") => `/cloud/${u.orgId}/providers${rest}`;
const put = (u: TestUser, provider: string, key: string) => call("PUT", at(u, `/${provider}`), userBearer(u), { key });
const disconnect = (u: TestUser, provider: string, forget = false) => call("DELETE", at(u, `/${provider}${forget ? "?forget=1" : ""}`), userBearer(u));
const errorOf = async (res: Response) => (await res.json()) as { error: string; message: string; [key: string]: unknown };

interface Computer {
  id: string;
  state: string;
  provider: string;
  error?: string;
  sandbox?: { id: string };
}
const computers = async (u: TestUser): Promise<Computer[]> => {
  const res = await call("GET", `/cloud/${u.orgId}/computers`, userBearer(u));
  return res.ok ? ((await res.json()) as { computers: Computer[] }).computers : [];
};
const add = (u: TestUser, body?: unknown) => call("POST", `/cloud/${u.orgId}/computers`, userBearer(u), body);
const act = (u: TestUser, id: string, action: string) => call("POST", `/cloud/${u.orgId}/computers/${id}/${action}`, userBearer(u));
const remove = (u: TestUser, id: string) => call("DELETE", `/cloud/${u.orgId}/computers/${id}`, userBearer(u));
const waitFor = async (u: TestUser, id: string, state: string) => {
  await expect.poll(async () => (await computers(u)).find((c) => c.id === id)?.state ?? "gone", { timeout: 15_000, interval: 50 }).toBe(state);
  return (await computers(u)).find((c) => c.id === id)!;
};
const readyComputer = async (u: TestUser, body?: unknown) => {
  const res = await add(u, body);
  expect(res.status, await res.clone().text()).toBe(200);
  return waitFor(u, ((await res.json()) as Computer).id, "ready");
};

const callsAs = async (boatAccount: string) => (await boatState()).calls.filter((c) => c.account === boatAccount);
const vaultCalls = async (u: TestUser, method: string) =>
  (await env.VAULT.calls()).filter((c) => c.method === method && (c.args[0] as { userId?: string }).userId === u.userId);

/** A provider's last answer is trusted for minutes: forget that it was asked. */
const askAgain = (u: TestUser) =>
  runInDurableObject(account(u), (instance) => {
    const book = (instance as unknown as { connections: { stored: { connections: { verifiedAt: number }[] } } }).connections;
    for (const c of book.stored.connections) c.verifiedAt = 0;
  });

/** A Cloud computer from before connections, on machine `sandboxId`. */
const oldComputer = async (u: TestUser, sandboxId: string, state: ComputerRecord["state"] = "ready"): Promise<string> => {
  const id = `cc-${crypto.randomUUID()}`;
  await status(u);
  await runInDurableObject(account(u), async (instance, ctx) => {
    const record: ComputerRecord = { id, name: "Cloud computer", createdAt: 1, state, generation: 1, machine: "default", provider: "boat", sandboxId, address: `wss://${sandboxId}-28655.on.boat.test` };
    const inside = instance as unknown as { acct: object; computers: Map<string, ComputerRecord> };
    inside.acct = { ...inside.acct, orgId: u.orgId, userId: u.userId };
    inside.computers.set(id, record);
    await ctx.storage.put({ [`computer:${id}`]: record, account: inside.acct });
  });
  return id;
};
const ALPHABET = "23456789abcdefghjkmnpqrstuvwxyz";
const machineIn = async (boatAccount: string, state = "idle") => {
  const id = `bx_${Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => ALPHABET[b % ALPHABET.length]).join("")}`;
  await boatControl("__extra", { id, state, createdAt: new Date().toISOString(), account: boatAccount });
  return id;
};

describe("connecting with a key", () => {
  it("lists what there is and what is connected, exactly as the apps read it", async () => {
    const u = newUser("cp");
    expect(await status(u)).toMatchObject({ provider: "none", available: false });
    const before = await providers(u);
    expect(before.connections).toEqual([]);
    expect(before.defaults).toEqual({});
    expect(before.providers.find((p) => p.id === "boat")).toEqual({
      id: "boat",
      name: "Boat",
      uses: ["computers", "sandboxes"],
      connect: ["browser", "key"],
      about: "Linux machines that sleep when idle. Leave Personal ticked at Boat’s sign-in.",
      costNote: "From $20 a month at Boat.",
      keyUrl: "https://boat.dev/dashboard?tab=api-keys",
      keyHint: "Allow: create, read, update, stop, resume, delete, exec, host, desktop, snapshot read and account read.",
      keyPlaceholder: "boat_…",
      billingUrl: "https://boat.dev/dashboard?tab=billing",
      agentsUrl: "https://boat.dev/dashboard?tab=agents",
      agentsHint: "At Boat, sign in to them under Personal, and leave “Safe for third parties” off in your environment."
    });

    const answer = await put(u, "boat", boatKey(u));
    expect(answer.status).toBe(200);
    const view = (await answer.json()) as CloudProvidersView;
    const [connection] = view.connections;
    expect(view.connections).toEqual([
      {
        id: expect.stringMatching(/^cx-[0-9a-f-]{36}$/),
        provider: "boat",
        account: `${u.userId}@boat.test`,
        kind: "key",
        status: "connected",
        connectedAt: expect.any(Number),
        computers: 0,
        sandboxes: 0,
        machines: [
          { id: "small", vcpu: 2, memoryGb: 4, rate: 1, price: "$0.018 an hour" },
          { id: "default", vcpu: 4, memoryGb: 8, rate: 1, price: "$0.036 an hour" },
          { id: "large", vcpu: 8, memoryGb: 16, rate: 1, price: "$0.072 an hour" },
          { id: "xlarge", vcpu: 16, memoryGb: 32, rate: 1, price: "$0.20 an hour" }
        ]
      }
    ]);
    expect(view.defaults).toEqual({ computers: connection!.id, sandboxes: connection!.id });
    expect(await providers(u)).toEqual(view);
    expect(await status(u)).toMatchObject({ provider: "connected", available: true });
    expect(await status(u)).not.toHaveProperty("credits");
  });

  it("keeps nothing of a key the provider refuses, and says why", async () => {
    const u = newUser("cp");
    const wrong = await put(u, "boat", "nonsense");
    expect(wrong.status).toBe(400);
    expect(await errorOf(wrong)).toEqual({ error: "key_rejected", message: "Boat didn’t accept that key." });
    await boatControl("__fail", { account: u.userId, op: "limits", status: 403, code: "api_key_action_forbidden", action: "account.read" });
    const scoped = await put(u, "boat", boatKey(u));
    expect(scoped.status).toBe(400);
    expect(await errorOf(scoped)).toEqual({
      error: "key_rejected",
      message: "Halterio may not do this in your Boat account. Connect Boat again and allow “account.read”."
    });
    await boatControl("__fail", { account: u.userId, op: "limits", status: 503, code: "sandbox_unavailable" });
    expect((await put(u, "boat", boatKey(u))).status).toBe(502);
    expect((await providers(u)).connections).toEqual([]);
    expect(await vaultCalls(u, "putComputeKey")).toEqual([]);

    // A key is one word: nothing that could end a header, and not endless.
    for (const key of ["two words", "a\r\nx-boat-org: 1", "", "k".repeat(5_000), "clé"]) expect((await put(u, "boat", key)).status, key).toBe(400);
    expect((await call("PUT", at(u, "/boat"), userBearer(u), { token: "x" })).status).toBe(400);
    const unknown = await put(u, "nope", "k");
    expect(unknown.status).toBe(404);
    expect((await errorOf(unknown)).error).toBe("unknown_provider");
  });

  it("is a person's alone, in their own organization", async () => {
    const u = newUser("cp");
    const runner = `Bearer runner:${u.userId}@${u.orgId}:cloud-x`;
    for (const [method, path, body] of [
      ["GET", at(u), undefined],
      ["PUT", at(u, "/boat"), { key: boatKey(u) }],
      ["POST", at(u, "/boat/connect"), {}],
      ["POST", at(u, "/default"), { use: "computers", connectionId: "cx-1" }],
      ["DELETE", at(u, "/boat"), undefined]
    ] as const) {
      expect((await call(method, path, runner, body)).status, `${method} ${path}`).toBe(403);
      expect((await call(method, path, undefined, body)).status).toBe(401);
    }
    expect((await call("GET", "/cloud/org2/providers", userBearer(u))).status).toBe(403);
    // The same person in another organization starts with nothing.
    await connectBoat(u);
    const elsewhere = { ...u, orgId: "org2" };
    expect((await providers(elsewhere)).connections).toEqual([]);
    expect((await add(elsewhere)).status).toBe(402);
  });
});

describe("the person's own account", () => {
  it("holds its machines and only its own; the credential appears in no answer, no param and no storage", async () => {
    const [u, v] = [newUser("cp"), newUser("cp")];
    await connectBoat(u);
    await connectBoat(v);
    // What each lifecycle is started with.
    const params: string[] = [];
    await runInDurableObject(account(u), (instance) => {
      const inside = instance as unknown as { env: { CLOUD_COMPUTER: Workflow } };
      const real = inside.env.CLOUD_COMPUTER;
      inside.env = {
        ...inside.env,
        CLOUD_COMPUTER: { create: (options: WorkflowInstanceCreateOptions) => (params.push(JSON.stringify(options)), real.create(options)), get: (id: string) => real.get(id) } as unknown as Workflow
      };
    });
    const mine = await readyComputer(u);
    const theirs = await readyComputer(v);
    const made = (await boatState()).sandboxes;
    expect(made.find((s) => s.id === mine.sandbox!.id)?.account).toBe(u.userId);
    expect(made.find((s) => s.id === theirs.sandbox!.id)?.account).toBe(v.userId);
    expect((await callsAs(u.userId)).some((c) => c.sandboxId === theirs.sandbox!.id)).toBe(false);

    const secret = boatKey(u);
    expect(params.length).toBeGreaterThan(0);
    expect(params.join()).not.toContain(secret);
    expect(params.join()).toContain((await providers(u)).connections[0]!.id);
    const stored = await runInDurableObject(account(u), async (_instance, ctx) => {
      const tables = ctx.storage.sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_cf%' ESCAPE '\\'").toArray();
      return JSON.stringify([[...(await ctx.storage.list())], ...tables.map((t) => ctx.storage.sql.exec(`SELECT * FROM "${t.name}"`).toArray())]);
    });
    expect(stored).toContain(mine.sandbox!.id);
    expect(stored).not.toContain(secret);
    expect(JSON.stringify([await providers(u), await computers(u), await status(u)])).not.toContain(secret);
    const machine = made.find((s) => s.id === mine.sandbox!.id)!;
    expect(JSON.stringify(machine)).not.toContain(secret);
    expect(JSON.stringify((await callsAs(u.userId)).map((c) => c.body ?? null))).not.toContain(secret);
  });

  it("another key of the same account keeps the connection; another account waits until nothing is left in it", async () => {
    const u = newUser("cp");
    const first = await connectBoat(u);
    const computer = await readyComputer(u);
    const again = await connectBoat(u, `${boatKey(u)}.2`);
    expect(again).toMatchObject({ id: first.id, connectedAt: first.connectedAt, computers: 1 });
    expect((await act(u, computer.id, "stop")).status).toBe(200);
    await waitFor(u, computer.id, "stopped");

    // Another account would take the place of the only credential that can
    // stop or delete what is in this one.
    const other = `${u.userId}-work`;
    const refused = await put(u, "boat", `boat_${other}`);
    expect(refused.status).toBe(409);
    expect(await errorOf(refused)).toEqual({
      error: "machines_left",
      message: `Halterio still has machines in your Boat account (${u.userId}@boat.test). This key is for a different account (${other}@boat.test). Use the first one again, or delete the machines, or disconnect and keep them there: running ones keep running, and Boat bills you for them.`,
      computers: 1,
      sandboxes: 0
    });
    expect((await providers(u)).connections).toMatchObject([{ id: first.id, account: `${u.userId}@boat.test`, status: "connected", computers: 1 }]);
    expect((await callsAs(other)).some((c) => c.sandboxId === computer.sandbox!.id)).toBe(false);
    expect((await act(u, computer.id, "start")).status).toBe(200);
    await waitFor(u, computer.id, "ready");

    // With nothing left it is simply another connection.
    expect((await remove(u, computer.id)).status).toBe(200);
    await expect.poll(async () => (await computers(u)).length, { timeout: 15_000 }).toBe(0);
    const moved = await connectBoat(u, `boat_${other}`);
    expect(moved.id).not.toBe(first.id);
    const next = await readyComputer(u);
    expect((await boatState()).sandboxes.find((s) => s.id === next.sandbox!.id)?.account).toBe(other);
    // The vault learns whose sign-in it holds, to know what a revoke would end.
    expect((await vaultCalls(u, "commitCompute")).map((c) => (c.args[2] as { signIn?: string }).signIn)).toEqual([u.userId, u.userId, other]);
  });

  it("an account that can't say who it is counts as the same once any of its machines is there", async () => {
    const u = newUser("cp");
    const { id } = await connectBoat(u);
    const [first, second] = [await readyComputer(u), await readyComputer(u)];
    const forgetWho = () =>
      runInDurableObject(account(u), (instance) => {
        const book = (instance as unknown as { connections: { stored: { connections: { accountKey?: string }[] } } }).connections;
        for (const c of book.stored.connections) c.accountKey = undefined;
      });
    await forgetWho();
    // The first machine was deleted at the provider: the other one tells.
    await boatControl("__set", { sandboxId: first.sandbox!.id, deleted: true });
    expect(await connectBoat(u, `${boatKey(u)}.2`)).toMatchObject({ id, computers: 2 });

    // No answer about them is no "another account" either.
    await forgetWho();
    await boatControl("__fail", { sandboxId: second.sandbox!.id, op: "get", status: 403, code: "api_key_action_forbidden" });
    const unsure = await put(u, "boat", `${boatKey(u)}.3`);
    expect(unsure.status).toBe(502);
    expect((await errorOf(unsure)).message).toBe("Couldn’t check with Boat whether this is the account your machines are in. Try again.");
    expect((await put(u, "boat", `boat_${u.userId}-work`)).status).toBe(409);
    expect((await providers(u)).connections).toMatchObject([{ id, status: "connected" }]);
  });

  it("a withdrawn provider can still be connected by those who use it", async () => {
    const [u, v] = [newUser("cp"), newUser("cp")];
    await connectBoat(u);
    const withdraw = (who: TestUser) =>
      runInDurableObject(account(who), (instance) => {
        const book = (instance as unknown as { connections: { host: { env: object } } }).connections;
        // This server stopped offering Boat.
        book.host = { ...book.host, env: { ...book.host.env, AUTH_MODE: "workos", CLOUD_PROVIDERS: "" } };
      });
    await providers(v);
    await withdraw(u);
    await withdraw(v);
    const connect = (who: TestUser) => {
      const url = new URL(`https://edge.test${at(who, "/boat/connect")}`);
      const edge = { ...env, AUTH_MODE: "workos", CLOUD_PROVIDERS: "" } as unknown as Env;
      return providerRoute(
        new Request(url, { method: "POST", body: "{}" }),
        // The name on the page is asked for once the provider is allowed.
        new Proxy(edge, { get: (target, key) => (key === "WORKOS_API_KEY" ? undefined : Reflect.get(target, key)) }),
        { kind: "user", userId: who.userId, orgId: who.orgId } as unknown as Verified,
        who.orgId,
        ["providers", "boat", "connect"],
        url
      );
    };
    // Allowed on, it stops at the name this test server can't ask for.
    expect((await connect(u)).status).toBe(503);
    expect((await connect(v)).status).toBe(404);
    expect((await put(u, "boat", `${boatKey(u)}.2`)).status).toBe(200);
    expect((await put(v, "boat", boatKey(v))).status).toBe(404);
  });

  it("a machine a rejected credential can't see is not taken for a deleted one", async () => {
    const u = newUser("cp");
    await connectBoat(u);
    const computer = await readyComputer(u);
    await act(u, computer.id, "stop");
    await waitFor(u, computer.id, "stopped");
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    // Taken on Boat's last answer, minutes old at most.
    expect((await act(u, computer.id, "start")).status).toBe(200);
    expect((await waitFor(u, computer.id, "error")).error).toBe("Reconnect your cloud provider: Boat no longer accepts Halterio’s access.");
    expect((await computers(u)).map((c) => c.id)).toEqual([computer.id]);
    expect((await boatState()).sandboxes.find((s) => s.id === computer.sandbox!.id)?.deleted).toBe(false);
  });
});

describe("a credential that stops working", () => {
  it("is leased fresh once, then the connection needs the person", async () => {
    const u = newUser("cp");
    const { id } = await connectBoat(u);
    const computer = await readyComputer(u);
    // The provider rotated it: the fresh lease works and nobody notices.
    await env.VAULT.setCompute(u.userId, { fresh: `${boatKey(u)}.2` });
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    expect((await act(u, computer.id, "stop")).status).toBe(200);
    await waitFor(u, computer.id, "stopped");
    const fresh = (await vaultCalls(u, "leaseCompute")).filter((c) => (c.args[2] as { fresh?: boolean }).fresh);
    expect(fresh).toHaveLength(1);
    expect(fresh[0]!.args[2]).toMatchObject({ connectionId: id, generation: 1 });
    expect((await status(u)).provider).toBe("connected");

    // Now for good.
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u), `${boatKey(u)}.2`] });
    await askAgain(u);
    const refused = await act(u, computer.id, "start");
    expect(refused.status).toBe(402);
    expect(await errorOf(refused)).toEqual({ error: "provider_needs_reconnect", message: "Reconnect your cloud provider: Boat no longer accepts Halterio’s access." });
    expect((await providers(u)).connections[0]).toMatchObject({ id, status: "needsReconnect", computers: 1 });
    expect((await status(u)).provider).toBe("needsReconnect");
    const create = await add(u);
    expect(create.status).toBe(402);
    expect((await errorOf(create)).error).toBe("provider_needs_reconnect");

    // Connecting again picks everything up where it was.
    expect(await connectBoat(u, `${boatKey(u)}.3`)).toMatchObject({ id, status: "connected" });
    expect((await act(u, computer.id, "start")).status).toBe(200);
    await waitFor(u, computer.id, "ready");
  });

  it("in the middle of a lifecycle fails it with words the apps know, and keeps the record", async () => {
    const u = newUser("cp");
    await connectBoat(u);
    // The create is taken on the provider's last answer; the key went since.
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    const res = await add(u);
    expect(res.status, await res.clone().text()).toBe(200);
    const failed = await waitFor(u, ((await res.json()) as Computer).id, "error");
    expect(failed.error).toBe("Reconnect your cloud provider: Boat no longer accepts Halterio’s access.");
    expect((await providers(u)).connections[0]!.status).toBe("needsReconnect");
  });

  it("a chat's machine answers 402, which keeps the message queued", async () => {
    const u = newUser("cp");
    const project = await enableCloud(u);
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    await askAgain(u);
    const refused = await createSession(u, `chat-${crypto.randomUUID().slice(0, 8)}`, project.spaceId);
    expect(refused.status).toBe(402);
    expect((await errorOf(refused)).error).toBe("provider_needs_reconnect");
    expect(await sessions(u)).toEqual([]);
  });
});

describe("a provider that says no", () => {
  it("passes its own words and where to pay on, before anything is made", async () => {
    const u = newUser("cp");
    await boatControl("__account", { account: u.userId, limits: { canStart: false, checkoutRequired: true } });
    expect(await connectBoat(u)).toMatchObject({ status: "connected", problem: "Your Boat account has no plan or trial yet. Start one at Boat." });
    const refused = await add(u);
    expect(refused.status).toBe(402);
    expect(await errorOf(refused)).toEqual({
      error: "provider_refused",
      message: "Your cloud provider said no: Your Boat account has no plan or trial yet. Start one at Boat.",
      billingUrl: "https://boat.dev/dashboard?tab=billing"
    });
    expect((await callsAs(u.userId)).some((c) => c.method === "POST")).toBe(false);
    // Paid: the next try asks again.
    await boatControl("__account", { account: u.userId, limits: { canStart: true, checkoutRequired: false } });
    await askAgain(u);
    await readyComputer(u);
    expect((await providers(u)).connections[0]).not.toHaveProperty("problem");
  });

  it("a trial account's machines stop themselves in time, and come in its sizes", async () => {
    const u = newUser("cp");
    await boatControl("__account", {
      account: u.userId,
      limits: { trialComputeCapSeconds: 36_000, machineTypes: [{ type: "small", available: true }, { type: "default", available: true }, { type: "large", available: false }, { type: "xlarge", available: false }] }
    });
    await connectBoat(u);
    const large = await add(u, { machine: "large" });
    expect(large.status).toBe(409);
    expect((await errorOf(large)).message).toBe("Your Boat account has no machine of that size for this. It can make: 4 cores, 8 GB.");
    const computer = await readyComputer(u);
    expect((await boatState()).sandboxes.find((s) => s.id === computer.sandbox!.id)?.ttlSeconds).toBe(7_200);
  });
});

describe("disconnecting", () => {
  it("is refused while machines are left, unless they are to stay there", async () => {
    const u = newUser("cp");
    await connectBoat(u);
    const computer = await readyComputer(u);
    const chat = await readySession(u);
    const refused = await disconnect(u, "boat");
    expect(refused.status).toBe(409);
    expect(await errorOf(refused)).toEqual({
      error: "machines_left",
      message: "Halterio still has machines in your Boat account. Delete them first, or disconnect and keep them there: running ones keep running, and Boat bills you for them.",
      computers: 1,
      sandboxes: 1
    });
    expect((await providers(u)).connections).toHaveLength(1);

    const kept = await disconnect(u, "boat", true);
    expect(kept.status, await kept.clone().text()).toBe(200);
    expect(((await kept.json()) as CloudProvidersView).connections).toEqual([]);
    expect(await computers(u)).toEqual([]);
    expect(await sessions(u)).toEqual([]);
    const left = (await boatState()).sandboxes.filter((s) => s.account === u.userId);
    expect(left.map((s) => s.id).sort()).toEqual([computer.sandbox!.id, chat.sandboxId].sort());
    expect(left.every((s) => !s.deleted)).toBe(true);
    // The vault dropped the credential, by the connection's id.
    expect((await vaultCalls(u, "disconnectCompute")).at(-1)?.args[1]).toBe("boat");
    expect((await add(u)).status).toBe(402);
    // Released apps read the 503 alone and hide Cloud; newer ones the reason.
    for (const list of ["computers", "sandboxes"]) {
      const nothing = await call("GET", `/cloud/${u.orgId}/${list}`, userBearer(u));
      expect(nothing.status).toBe(503);
      expect(await errorOf(nothing)).toMatchObject({ error: "unavailable", reason: "provider_not_connected" });
    }
    // Nothing to disconnect is not an error.
    expect((await disconnect(u, "boat")).status).toBe(200);
  });

  it("waits for a create at work: its machine would be left with nobody knowing", async () => {
    const u = newUser("cp");
    await connectBoat(u);
    const res = await add(u);
    expect(res.status).toBe(200);
    const { id } = (await res.json()) as Computer;
    const busy = await disconnect(u, "boat", true);
    expect(busy.status).toBe(409);
    expect(await errorOf(busy)).toEqual({ error: "busy", message: "A machine is being made in your Boat account. Try again in a minute." });
    const { sandbox } = await waitFor(u, id, "ready");
    expect((await disconnect(u, "boat", true)).status).toBe(200);
    expect(await computers(u)).toEqual([]);
    expect((await providers(u)).connections).toEqual([]);
    expect((await boatState()).sandboxes.filter((s) => s.account === u.userId).map((s) => s.id)).toEqual([sandbox!.id]);
  });
});

describe("more than one provider", () => {
  it("each use has a default; a person may pick, and a machine stays where it was made", async () => {
    const u = newUser("cp");
    const boat = await connectBoat(u);
    expect((await put(u, "fake", "fake_ada")).status).toBe(200);
    const view = await providers(u);
    const fake = view.connections.find((c) => c.provider === "fake")!;
    // The first stays the default.
    expect(view.defaults).toEqual({ computers: boat.id, sandboxes: boat.id });
    const chosen = await call("POST", at(u, "/default"), userBearer(u), { use: "computers", connectionId: fake.id });
    expect(((await chosen.json()) as CloudProvidersView).defaults).toEqual({ computers: fake.id, sandboxes: boat.id });
    for (const body of [{ use: "gpus", connectionId: fake.id }, { use: "computers" }, []]) expect((await call("POST", at(u, "/default"), userBearer(u), body)).status).toBe(400);
    expect((await errorOf(await call("POST", at(u, "/default"), userBearer(u), { use: "computers", connectionId: "cx-gone" }))).error).toBe("unknown_connection");

    const onDefault = await readyComputer(u);
    expect(onDefault.provider).toBe("fake");
    const onBoat = await readyComputer(u, { provider: "boat" });
    expect(onBoat.provider).toBe("boat");
    expect((await errorOf(await add(u, { provider: "daytona" }))).error).toBe("provider_not_connected");

    // What a new chat or computer meets is what the status says.
    await boatControl("__account", { account: u.userId, revoked: [boatKey(u)] });
    await askAgain(u);
    expect((await call("POST", `/cloud/${u.orgId}/sandboxes`, userBearer(u), { key: "k-1", sessionId: "chat-1", hostDeviceId: "mac-1" })).status).toBe(402);
    expect((await providers(u)).connections.find((c) => c.provider === "boat")!.status).toBe("needsReconnect");
    expect((await status(u)).provider).toBe("connected");

    // Gone with its provider, the choice falls back to what is left.
    expect((await disconnect(u, "fake", true)).status).toBe(200);
    const after = await providers(u);
    expect(after.defaults).toEqual({ computers: boat.id, sandboxes: boat.id });
    expect((await computers(u)).map((c) => c.id)).toEqual([onBoat.id]);
  });
});

describe("machines from before connections", () => {
  it("run on Halterio's own account alone until the person's Boat turns out to have them", async () => {
    const u = newUser("cp");
    const ours = await machineIn("halterio");
    const theirs = await machineIn(u.userId);
    const [onOurs, onTheirs] = [await oldComputer(u, ours), await oldComputer(u, theirs)];
    // A machine left keeps Cloud in sight with nothing connected.
    expect(await status(u)).toMatchObject({ available: true, provider: "none" });
    expect((await computers(u)).map((c) => c.id).sort()).toEqual([onOurs, onTheirs].sort());
    // Nothing new is made on Halterio's account.
    expect((await add(u)).status).toBe(402);
    expect((await act(u, onOurs, "stop")).status).toBe(200);
    await waitFor(u, onOurs, "stopped");
    expect((await callsAs("halterio")).some((c) => c.sandboxId === ours && c.path.endsWith("/stop"))).toBe(true);

    expect((await connectBoat(u)).computers).toBe(1);
    expect((await act(u, onTheirs, "stop")).status).toBe(200);
    await waitFor(u, onTheirs, "stopped");
    expect((await callsAs(u.userId)).some((c) => c.sandboxId === theirs && c.path.endsWith("/stop"))).toBe(true);
    expect((await callsAs(u.userId)).some((c) => c.sandboxId === ours && c.method !== "GET")).toBe(false);
    // The other is still Halterio's, and can be deleted there.
    expect((await remove(u, onOurs)).status).toBe(200);
    await expect.poll(async () => (await computers(u)).map((c) => c.id), { timeout: 15_000 }).toEqual([onTheirs]);
    expect((await boatState()).sandboxes.find((s) => s.id === ours)?.deleted).toBe(true);
    // It never counted against disconnecting; the adopted one does.
    expect(await errorOf(await disconnect(u, "boat"))).toMatchObject({ error: "machines_left", computers: 1, sandboxes: 0 });
  });
});

describe("the vault turned off", () => {
  it("starts nothing, and still stops and deletes", async () => {
    const u = newUser("cp");
    await connectBoat(u);
    const [one, two] = [await readyComputer(u), await readyComputer(u)];
    await env.VAULT.setCompute(u.userId, { off: true });
    expect((await act(u, one.id, "stop")).status).toBe(200);
    await waitFor(u, one.id, "stopped");
    expect((await remove(u, two.id)).status).toBe(200);
    await expect.poll(async () => (await computers(u)).map((c) => c.id), { timeout: 15_000 }).toEqual([one.id]);
    expect((await boatState()).sandboxes.find((s) => s.id === two.sandbox!.id)?.deleted).toBe(true);

    const resumes = async () => (await callsAs(u.userId)).filter((c) => c.path.endsWith("/resume")).length;
    expect((await act(u, one.id, "start")).status).toBe(200);
    expect((await waitFor(u, one.id, "error")).error).toContain("The vault is turned off.");
    expect(await resumes()).toBe(0);
    await env.VAULT.setCompute(u.userId, { off: false });
  });
});

describe("signing in through the browser", () => {
  const start = async (u: TestUser, provider = "boat", body: unknown = {}) => {
    const res = await call("POST", at(u, `/${provider}/connect`), userBearer(u), body);
    expect(res.status, await res.clone().text()).toBe(200);
    const flow = (await res.json()) as { flowId: string; url: string; intervalSecs: number; expiresAt: number };
    return { ...flow, state: new URL(flow.url).searchParams.get("state")! };
  };
  const poll = async (u: TestUser, flowId: string) => (await call("GET", at(u, `/flows/${flowId}`), userBearer(u))).json();
  const callback = (query: Record<string, string>, provider = "boat") => SELF.fetch(`https://edge.test/cloud/oauth/${provider}/callback?${new URLSearchParams(query)}`, { redirect: "manual" });
  const press = (fields: Record<string, string>, headers: Record<string, string> = {}, provider = "boat") =>
    SELF.fetch(`https://edge.test/cloud/oauth/${provider}/callback`, {
      method: "POST",
      redirect: "manual",
      headers: { "content-type": "application/x-www-form-urlencoded", ...headers },
      body: new URLSearchParams(fields).toString()
    });
  const confirmOf = (html: string) => /name="confirm" value="([^"]+)"/.exec(html)![1]!;

  it("asks whose account it is, connects on the button alone, and goes back where it came from", async () => {
    const u = newUser("cp");
    const { flowId, state, url, intervalSecs, expiresAt } = await start(u, "boat", { returnTo: "https://site.test/computers" });
    expect(new URL(url).searchParams.get("redirect_uri")).toBe("https://edge.test/cloud/oauth/boat/callback");
    expect(intervalSecs).toBe(2);
    expect(expiresAt).toBeGreaterThan(Date.now());
    expect(await poll(u, flowId)).toEqual({ state: "pending" });

    const page = await callback({ state, code: boatKey(u) });
    expect(page.status).toBe(200);
    expect(page.headers.get("content-security-policy")).toContain("frame-ancestors 'none'");
    expect(page.headers.get("content-security-policy")).toContain("default-src 'none'");
    expect(page.headers.get("x-frame-options")).toBe("DENY");
    expect(page.headers.get("cache-control")).toBe("no-store");
    const html = await page.text();
    expect(html).toContain("Connect Boat to Halterio?");
    expect(html).toContain(`<strong>${u.userId}</strong>`);
    expect(html).not.toContain("<script");
    // Looking at it connects nothing.
    expect((await providers(u)).connections).toEqual([]);
    expect(await poll(u, flowId)).toEqual({ state: "pending" });

    const confirm = confirmOf(html);
    // Not from another site's form, and not without this page's token.
    expect((await press({ state, code: boatKey(u), confirm }, { "sec-fetch-site": "cross-site" })).status).toBe(403);
    expect((await press({ state, code: boatKey(u), confirm: "guess" })).status).toBe(400);
    expect((await press({ state, code: "boat_someone-else", confirm })).status).toBe(400);
    expect((await press({ state, confirm })).status).toBe(400);
    expect((await providers(u)).connections).toEqual([]);

    const done = await press({ state, code: boatKey(u), confirm }, { "sec-fetch-site": "same-origin" });
    expect(done.status, await done.clone().text()).toBe(200);
    const said = await done.text();
    expect(said).toContain("Boat is connected");
    expect(said).toContain('<meta http-equiv="refresh" content="1;url=https://site.test/computers">');
    expect(await poll(u, flowId)).toEqual({ state: "connected" });
    expect((await providers(u)).connections).toMatchObject([{ provider: "boat", kind: "browser", account: `${u.userId}@boat.test` }]);
    // Once.
    expect((await press({ state, code: boatKey(u), confirm })).status).toBe(400);
    await readyComputer(u);
  });

  it("the outcome is for the person who asked", async () => {
    const [u, v] = [newUser("cp"), newUser("cp")];
    const { flowId } = await start(u);
    expect((await call("GET", at(v, `/flows/${flowId}`), userBearer(v))).status).toBe(404);
    const elsewhere = { ...u, orgId: "org2" };
    expect((await call("GET", at(elsewhere, `/flows/${flowId}`), userBearer(elsewhere))).status).toBe(404);
  });

  it("says no when the person did, and when they left a permission out", async () => {
    const u = newUser("cp");
    const denied = await start(u);
    const page = await callback({ state: denied.state, error: "access_denied", error_description: "<script>alert(1)</script>" });
    expect(page.status).toBe(400);
    const html = await page.text();
    expect(html).toContain("You didn’t let Halterio into your Boat account.");
    expect(html).not.toContain("alert(1)");
    expect(await poll(u, denied.flowId)).toEqual({ state: "failed", error: "You didn’t let Halterio into your Boat account." });

    const partial = await start(u);
    const asked = await (await callback({ state: partial.state, code: `partial-${u.userId}` })).text();
    const refused = await press({ state: partial.state, code: `partial-${u.userId}`, confirm: confirmOf(asked) });
    expect(refused.status).toBe(400);
    const why = "Boat didn’t allow sandbox.stop. Connect again and leave everything ticked.";
    expect(await refused.text()).toContain(why);
    expect(await poll(u, partial.flowId)).toEqual({ state: "failed", error: why });
    expect((await providers(u)).connections).toEqual([]);
    // Its candidate is not left in the vault.
    expect(await vaultCalls(u, "disconnectCompute")).toHaveLength(1);
  });

  it("wants Personal ticked at Boat, whose machines all start with an environment", async () => {
    const u = newUser("cp");
    const acme = { id: "team_1", name: "acme", type: "org", active: true };
    const personal = { id: "0a1b2c3d-0000-4000-8000-000000000000", name: "Personal", type: "personal" };
    const why = "Boat makes no machine for Halterio while Personal is unticked. Connect Boat again and tick Personal as well as your organization.";
    const signIn = async () => {
      const { state, flowId } = await start(u);
      const confirm = confirmOf(await (await callback({ state, code: boatKey(u) })).text());
      const page = await press({ state, code: boatKey(u), confirm });
      return { status: page.status, text: await page.text(), outcome: await poll(u, flowId) };
    };
    await boatControl("__account", { account: u.userId, orgs: [acme] });
    const refused = await signIn();
    expect(refused).toMatchObject({ status: 400, text: expect.stringContaining(why), outcome: { state: "failed", error: why } });
    expect((await providers(u)).connections).toEqual([]);

    await boatControl("__account", { account: u.userId, orgs: [personal, acme] });
    expect(await signIn()).toMatchObject({ status: 200, outcome: { state: "connected" } });
    const computer = await readyComputer(u);

    // Unticked later: it says what to do, starts nothing, and still stops.
    await boatControl("__account", { account: u.userId, orgs: [acme] });
    await askAgain(u);
    expect((await providers(u)).connections).toMatchObject([{ status: "needsReconnect", problem: why }]);
    expect((await add(u)).status).toBe(402);
    expect((await call("POST", `/cloud/${u.orgId}/computers/${computer.id}/stop`, userBearer(u), {})).status).toBeLessThan(300);
  });

  it("escapes what the address brings, and answers a stale or made-up one with a page", async () => {
    const u = newUser("cp");
    const { state } = await start(u);
    const code = `"><img src=x onerror=alert(1)>`;
    const html = await (await callback({ state, code })).text();
    expect(html).not.toContain("<img");
    expect(html).toContain("&quot;&gt;&lt;img src=x onerror=alert(1)&gt;");
    expect((await callback({ state: "made-up", code: "x" })).status).toBe(400);
    expect((await callback({ state })).status).toBe(400);
    // Another provider's callback is not this flow's.
    expect((await callback({ state, code: "x" }, "fake")).status).toBe(400);
    expect((await callback({ state, code: "x" }, "nope")).status).toBe(404);
    expect((await SELF.fetch("https://edge.test/cloud/oauth/boat/callback", { method: "DELETE" })).status).toBe(405);
  });

  it("goes back only to a page of ours", async () => {
    const u = newUser("cp");
    for (const returnTo of [
      "https://evil.example/computers",
      "https://site.test.evil.example/",
      "https://user@site.test/computers",
      "https://site.test/computers?next=https://evil.example",
      "https://site.test/#x",
      "http://site.test/computers",
      "//evil.example",
      "javascript:alert(1)",
      7
    ]) {
      const res = await call("POST", at(u, "/boat/connect"), userBearer(u), { returnTo });
      expect(res.status, String(returnTo)).toBe(400);
    }
    expect(await vaultCalls(u, "startComputeFlow")).toEqual([]);
    expect((await call("POST", at(u, "/boat/connect"), userBearer(u), { returnTo: "http://localhost:3000/computers" })).status).toBe(200);
  });
});

describe("the fake provider (dev auth)", () => {
  it("runs a computer without any real account, and its sign-in page stands in for the provider's", async () => {
    const u = newUser("cp");
    expect((await providers(u)).providers.map((p) => p.id)).toContain("fake");
    expect((await put(u, "fake", "fake")).status).toBe(200);
    const computer = await readyComputer(u);
    expect(computer.provider).toBe("fake");
    expect(await errorOf(await put(u, "fake", "fake_revoked"))).toMatchObject({ error: "key_rejected" });

    const redirect = "https://edge.test/cloud/oauth/fake/callback";
    const page = await SELF.fetch(`https://edge.test/dev/cloud/fake-oauth?${new URLSearchParams({ state: `"><b>`, redirect_uri: redirect })}`);
    expect(page.status).toBe(200);
    const html = await page.text();
    expect(html).toContain(`action="${redirect}"`);
    expect(html).not.toContain("<b>");
    expect((await SELF.fetch(`https://edge.test/dev/cloud/fake-oauth?${new URLSearchParams({ redirect_uri: "https://evil.example/" })}`)).status).toBe(400);
  });
});

describe("what released apps ask about plans", () => {
  it("answers that there is nothing to pay Halterio", async () => {
    const u = newUser("cp");
    const billing = await call("GET", `/cloud/${u.orgId}/billing`, userBearer(u));
    expect(await billing.json()).toEqual({ available: false });
    const usage = await call("GET", `/cloud/${u.orgId}/usage?from=2026-12-01&to=2026-12-23`, userBearer(u));
    expect(usage.status).toBe(503);
    for (const action of ["checkout", "portal"]) {
      const res = await call("POST", `/cloud/${u.orgId}/billing/${action}`, userBearer(u), {});
      expect(res.status).toBe(410);
      expect(await errorOf(res)).toEqual({ error: "gone", message: "Halterio is free now. Cloud runs in your own provider account." });
    }
  });
});
