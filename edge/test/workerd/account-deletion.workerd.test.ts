import { SELF, env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { deletionRoute, deletionStatusRoute } from "../../src/account-deletion";
import { SignInUnchecked, authenticate, unlessUnchecked, type Verified } from "../../src/auth";
import { handleAuthRoute } from "../../src/auth-routes";
import { chatRoute } from "../../src/chat-route";
import { claimDeletion, deletionState, dropClaim, markAccount } from "../../src/deletion-directory";
import { deletionRoomRoute } from "../../src/deletion-mark";
import { AccountDeletion, type DeletionParams } from "../../src/deletion-workflow";
import type { Env } from "../../src/env";
import { readBody } from "../../src/http";
import { OwnedRooms, backupsOf, eraseRoom, type OwnedRoom } from "../../src/owned-rooms";
import { ticketRoomName } from "../../src/tickets";
import { workspacesOf } from "../../src/workos-delete";
import { admin, member, workos, type World } from "../workos-fake";

const newUser = () => `del-${crypto.randomUUID().slice(0, 8)}`;
const newId = () => crypto.randomUUID().slice(0, 13);
const bearer = (user: string, sid = "s1") => ({ authorization: `Bearer ${user}@org1#${sid}` });
const get = (path: string, user: string, sid?: string) => SELF.fetch(`https://edge.test${path}`, { headers: bearer(user, sid) });
/** What the page sends: the words, and a sign-in made for this. */
const wanted = (user: string, more: object = {}) => ({ confirm: "delete my account", code: `dev:${user}`, codeVerifier: "v", ...more });
const start = (user: string, body: unknown = wanted(user), sid?: string) =>
  SELF.fetch("https://edge.test/account/deletion", { method: "POST", headers: bearer(user, sid), body: JSON.stringify(body) });
const state = async (id: string) => ((await (await SELF.fetch(`https://edge.test/account/deletion/${id}`)).json()) as { state?: string }).state;

/** What was emptied starts anew right after it has said so. */
const anew = () => new Promise((resolve) => setTimeout(resolve, 50));
/** An edge with the WorkOS of `workos()`. */
const real = { ...env, AUTH_MODE: "workos", WORKOS_API_KEY: "sk" } as unknown as Env;
/** The work, one step after another, without waiting, once it has the claim.
 * `names`: its steps. */
const work = (params: Partial<DeletionParams> & { userId: string }, id: string, at: (name: string) => unknown = () => undefined) => {
  const names: string[] = [];
  const step = {
    do: async (name: string, _config: unknown, run: () => Promise<unknown>) => {
      names.push(name);
      await at(name);
      // As Cloudflare keeps it.
      return structuredClone(await run());
    },
    sleep: async (name: string) => (names.push(name), anew())
  };
  const run = () => new AccountDeletion(real, step as never, { orgs: [], machines: { keep: [], delete: [] }, ...params }).run(id);
  return { names, run: claimDeletion(env, params.userId, id).then(run) };
};
/** The time of whichever deletion has the claim is over. */
const expire = (user: string) => inRoom("registry", `acct1/${user}`, (s) => void s.storage.sql.exec("UPDATE deletion_claim SET until = ?", Date.now() - 1));

afterEach(() => vi.unstubAllGlobals());

const namespaces = { chat: env.CHAT_ROOMS, device: env.DEVICE_ROOMS, registry: env.REGISTRY_ROOMS, preview: env.PREVIEW_ROOMS };
type Kind = keyof typeof namespaces;
const inRoom = <T>(kind: Kind, name: string, run: (state: DurableObjectState, room: unknown) => T | Promise<T>): Promise<T> =>
  runInDurableObject(namespaces[kind].get(namespaces[kind].idFromName(name)), (instance, s) => run(s, instance));
const idOf = (kind: Kind, name: string) => namespaces[kind].idFromName(name).toString();
/** The rows of every table a room has. */
const stored = (kind: Kind, name: string) =>
  inRoom(kind, name, ({ storage: { sql } }) => {
    const tables = [...sql.exec("SELECT name FROM sqlite_master WHERE type = 'table'")].map((t) => t.name as string).filter((t) => !t.startsWith("_cf_") && !t.startsWith("sqlite_"));
    return Object.fromEntries(tables.map((t) => [t, [...sql.exec(`SELECT COUNT(*) AS n FROM "${t}"`)][0]!.n as number]).filter(([, n]) => n !== 0));
  });

const open = async (path: string, user: string) => {
  const res = await SELF.fetch(`https://edge.test${path}`, { headers: { ...bearer(user), upgrade: "websocket" } });
  expect(res.status, path).toBe(101);
  const ws = res.webSocket!;
  ws.accept();
  const closed = new Promise<number>((resolve) => ws.addEventListener("close", (e) => resolve(e.code)));
  return { ws, closed };
};

/** A person with something in every store this deletes. */
const person = async () => {
  const user = newUser();
  const [chat, device, hook, task] = [newId(), newId(), newId(), newId()];
  const names = { chat: `chat2/${chat}`, device: `d2/${device}`, registry: `reg1/org1/${user}`, preview: `preview1/org1/${user}` };
  const sockets = {
    chat: await open(`/chat2/${chat}/ws?device=${device}`, user),
    device: await open(`/device/${device}/ws?role=host`, user),
    registry: await open(`/registry/org1/ws?device=${device}`, user),
    preview: await open(`/preview/org1/ws?device=${device}`, user)
  };
  expect((await get("/account/devices", user)).status).toBe(200);
  expect((await SELF.fetch(`https://edge.test/blob/${chat}/p1`, { method: "PUT", headers: bearer(user), body: "tool output" })).status).toBe(200);
  expect((await SELF.fetch("https://edge.test/ticket", { method: "POST", headers: bearer(user), body: JSON.stringify({ path: `/device/${device}/ws` }) })).status).toBe(200);
  const backups = [`backup/chat2/${idOf("chat", names.chat)}/latest.json`, `backup/registry/${idOf("registry", names.registry)}/latest.json`];
  for (const key of backups) await env.BLOBS.put(key, "backup");
  await env.CLOUD_INDEX.get(env.CLOUD_INDEX.idFromName("index1")).bindHook(hook, "org1", user);
  await runInDurableObject(env.BOT_INDEX.get(env.BOT_INDEX.idFromName("bot1")), (_i, s) => {
    s.storage.sql.exec("INSERT INTO tasks (task_id, org_id, user_id, created_at) VALUES (?, 'org1', ?, 1)", task, user);
    s.storage.sql.exec("INSERT INTO linear_links (organization_id, linear_user_id, org_id, user_id, created_at) VALUES (?, 'l1', 'org1', ?, 1)", `lin-${user}`, user);
    s.storage.sql.exec("INSERT INTO linear_installs (organization_id, envelope, by_org, by_user, updated_at) VALUES (?, 'sealed', 'org1', ?, 1)", `lin-${user}`, user);
  });
  const tickets = await ticketRoomName(user);
  // Its own Cloud machine, and one of an app from before the list.
  const runner = await SELF.fetch(`https://edge.test/device/${device}-cloud/ws?role=host`, { headers: { authorization: `Bearer runner:${user}@org1:${device}-cloud`, upgrade: "websocket" } });
  expect(runner.status).toBe(101);
  runner.webSocket!.accept();
  const closing = (ws: WebSocket) => ({ ws, closed: new Promise<number>((resolve) => ws.addEventListener("close", (e) => resolve(e.code))) });
  const machine = closing(runner.webSocket!);
  // And that machine in the chat it hosts.
  const host = await chatRoute(new Request(`https://edge.test/chat2/${chat}/ws?device=${device}-cloud`, { headers: { upgrade: "websocket" } }), env as never, { userId: user, kind: "runner", deviceId: `${device}-cloud` });
  expect(host!.status).toBe(101);
  host!.webSocket!.accept();
  const machineInChat = closing(host!.webSocket!);
  /** What is left of all that. */
  const left = async () => {
    const rooms: Record<string, unknown> = {};
    for (const kind of ["chat", "device", "registry", "preview"] as const) rooms[kind] = await stored(kind, names[kind]);
    return {
      ...rooms,
      tickets: await stored("registry", tickets),
      directory: await stored("registry", `acct1/${user}`),
      blobs: [...(await env.BLOBS.list({ prefix: `blob/${user}/` })).objects.map((o) => o.key), ...(await Promise.all(backups.map(async (key) => ((await env.BLOBS.head(key)) ? key : ""))))].filter(Boolean).length,
      hook: (await env.CLOUD_INDEX.get(env.CLOUD_INDEX.idFromName("index1")).hookOwner(hook))?.userId === user,
      bot: await runInDurableObject(env.BOT_INDEX.get(env.BOT_INDEX.idFromName("bot1")), (_i, s) =>
        ["tasks WHERE user_id", "linear_links WHERE user_id", "linear_installs WHERE by_user"].reduce((n, where) => n + ([...s.storage.sql.exec(`SELECT COUNT(*) AS n FROM ${where} = ?`, user)][0]!.n as number), 0)
      )
    };
  };
  // Each room has put itself on the list.
  await vi.waitFor(async () => expect(await inRoom("registry", `acct1/${user}`, (s) => new OwnedRooms(s.storage.sql).page(10).length)).toBe(5));
  return { user, names, device, chat, sockets: { ...sockets, machine, machineInChat }, left };
};

describe("deleting an account", () => {
  it("empties every store of that person, and nobody else's", async () => {
    await using runs = await introspectWorkflow(env.ACCOUNT_DELETE);
    await runs.modifyAll(async (m) => {
      await m.disableSleeps();
      await m.disableRetryDelays();
    });
    const [me, other] = [await person(), await person()];
    const before = await other.left();
    expect(before).toMatchObject({ blobs: 3, hook: true, bot: 3 });

    const res = await start(me.user);
    expect(res.status).toBe(202);
    const { id } = (await res.json()) as { id: string };
    // Signed out at once, wherever it was connected and noted who it is.
    expect(await me.sockets.registry.closed).toBe(4401);
    await vi.waitFor(async () => expect(await state(id)).toBe("done"), { timeout: 20_000 });
    for (const { closed } of Object.values(me.sockets)) expect(await closed).toBe(4401);

    expect(await me.left()).toEqual({ chat: {}, device: {}, registry: {}, preview: {}, tickets: {}, directory: { account_deletion: 1 }, blobs: 0, hook: false, bot: 0 });
    // The other person noticed nothing.
    expect(await other.left()).toEqual(before);
    expect((await get(`/chat2/${other.chat}/stats`, other.user)).status).toBe(200);
    for (const { ws } of Object.values(other.sockets)) ws.close();

    // No sign-in works any more, a new one and a machine's included. (The
    // first is still trusted for its minute, and what it asks refuses it. The
    // machine's too: its room has started anew, and finds no account.)
    expect((await get("/account/devices", me.user)).status).toBe(401);
    expect((await get("/account/devices", me.user, "s2")).status).toBe(401);
    expect((await get(`/chat2/${newId()}/stats`, me.user, "s3")).status).toBe(401);
    expect((await SELF.fetch(`https://edge.test/device/${me.device}/status`, { headers: { authorization: `Bearer runner:${me.user}@org1:${me.device}` } })).status).toBe(404);
    expect(await stored("device", me.names.device)).toEqual({});
    // The vault was asked to forget them, and only them.
    const forgotten = (await (env.VAULT as unknown as { calls(): Promise<{ method: string; args: { userId: string }[] }[]> }).calls()).filter((c) => c.method === "forgetPerson").map((c) => c.args[0]!.userId);
    expect(forgotten).toContain(me.user);
    expect(forgotten).not.toContain(other.user);
    // And nothing puts anything back.
    const directory = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${me.user}`));
    for (const path of ["/account-devices", "/account-devices/rooms", "/account-devices/rooms?fresh=1", "/account-devices/system-publish"]) {
      const late = await directory.fetch(`https://registry${path}`, { method: "POST", headers: { "x-halterio-auth-user": me.user }, body: JSON.stringify({ kind: "chat", id: "a".repeat(64) }) });
      expect(late.status, path).toBe(410);
    }
    expect((await me.left()).directory).toEqual({ account_deletion: 1 });
  });

  it("is one deletion however often it is started", async () => {
    await using runs = await introspectWorkflow(env.ACCOUNT_DELETE);
    await runs.modifyAll(async (m) => {
      await m.disableSleeps();
      await m.disableRetryDelays();
    });
    const user = newUser();
    // Another one is just beginning, and then doesn't.
    const other = crypto.randomUUID();
    expect(await claimDeletion(env, user, other)).toEqual({ id: other });
    const refused = await start(user);
    expect([refused.status, await refused.json()]).toMatchObject([409, { error: "under_way" }]);
    expect(await deletionState(env, user, other)).toBe("claimed");
    await dropClaim(env, user, other);
    expect(await deletionState(env, user, other)).toBe("gone");

    // The page names it, to know what to ask about whatever it hears.
    const names = [crypto.randomUUID(), crypto.randomUUID()];
    const answers = await Promise.all(names.map((id) => start(user, wanted(user, { id }))));
    const bodies = (await Promise.all(answers.map((r) => r.json()))) as { id?: string; error?: string }[];
    const id = bodies.find((b) => b.id !== undefined)!.id!;
    expect(names).toContain(id);
    // The other is told so, or is given the one that does it, as whoever
    // comes later is.
    for (const body of bodies) expect([{ id }, expect.objectContaining({ error: "under_way" })]).toContainEqual(body);
    expect(await (await start(user)).json()).toEqual({ id });
    await vi.waitFor(async () => expect(await state(id)).toBe("done"), { timeout: 20_000 });
    expect((await (await env.ACCOUNT_DELETE.get(id)).status()).output).toEqual({});
  });

  it("does nothing at all when it comes too late to begin", async () => {
    const user = newUser();
    const [late, id] = [crypto.randomUUID(), crypto.randomUUID()];
    // Its time is over before the work gets to it, and another one begins.
    const { names, run } = work({ userId: user }, late, () => expire(user));
    expect(await run).toEqual({ begun: false });
    expect(names).toEqual(["mark"]);
    expect(await deletionState(env, user, late)).toBe("gone");
    expect((await get("/account/devices", user)).status).toBe(200);
    expect(await claimDeletion(env, user, id)).toEqual({ id });
    expect(await markAccount(env, user, late)).toBe(false);
    expect(await markAccount(env, user, id)).toBe(true);
    expect([await deletionState(env, user, late), await deletionState(env, user, id)]).toEqual(["gone", "started"]);
    // One that has begun has no claim to lose, and the late one says so.
    await dropClaim(env, user, id);
    expect(await claimDeletion(env, user, late)).toEqual({ id, started: true });

    const there = new URL(`https://edge.test/account/deletion/${late}`);
    const at = async (status: object) => (await deletionStatusRoute(new Request(there), { ...env, ACCOUNT_DELETE: { get: async () => ({ status: async () => status }) } } as never, there))!.json();
    expect(await at({ status: "complete", output: { begun: false } })).toEqual({ state: "not_begun" });
    expect(await at({ status: "errored" })).toEqual({ state: "failed" });
  });

  it("never begins in the place of another, with the answers it was given", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const user = newUser();
    const id = crypto.randomUUID();
    const caller: Verified = { userId: user, kind: "user", sessionId: "s1", orgId: "org1" };
    const there = new URL("https://edge.test/account/deletion");
    /** Asked for, and nobody hears that the work will come. */
    const lost: { id: string; params: DeletionParams }[] = [];
    const ask = async () => {
      const create = async (options: (typeof lost)[number]) => {
        lost.push(options);
        throw new Error("lost");
      };
      const res = (await deletionRoute(new Request(there, { method: "POST", body: JSON.stringify(wanted(user, { id })) }), { ...env, ACCOUNT_DELETE: { create } } as never, caller, there))!;
      return [res.status, await res.json()];
    };
    expect(await ask()).toMatchObject([503, { error: "unavailable" }]);
    expect(lost).toMatchObject([{ id }]);

    // Asked again under that name, with a new sign-in: it isn't given again,
    // before the work turns up or after.
    expect(await claimDeletion(env, user, id)).toEqual({});
    expect(await ask()).toMatchObject([403, { error: "sign_in_again" }]);
    const step = { do: async (_name: string, _config: unknown, run: () => Promise<unknown>) => run(), sleep: async () => undefined };
    expect(await new AccountDeletion(real, step as never, lost[0]!.params).run(id)).toEqual({ begun: false });
    expect(await ask()).toMatchObject([403, { error: "sign_in_again" }]);
    expect(lost).toHaveLength(1);
    expect((await get("/account/devices", user)).status).toBe(200);

    // Nor to two who ask at once, and the second doesn't call off the first.
    const twice = crypto.randomUUID();
    const both = await Promise.all([claimDeletion(env, user, twice), claimDeletion(env, user, twice)]);
    expect(both.map((one) => one.id).sort()).toEqual([twice, undefined]);
    expect((await start(user, wanted(user, { id: twice }))).status).toBe(403);
    expect(await deletionState(env, user, twice)).toBe("claimed");
    // Its time being over is the same.
    await expire(user);
    for (const used of [id, twice]) expect([await claimDeletion(env, user, used), await markAccount(env, user, used)]).toEqual([{}, false]);
    const next = crypto.randomUUID();
    expect(await claimDeletion(env, user, next)).toEqual({ id: next });
    expect(await claimDeletion(env, user, id)).toEqual({ id: next });
    expect(await markAccount(env, user, next)).toBe(true);
  });

  it("is left alone by another request under its name", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const [user, id] = [newUser(), crypto.randomUUID()];
    const caller: Verified = { userId: user, kind: "user", sessionId: "s1", orgId: "org1" };
    const there = new URL("https://edge.test/account/deletion");
    const done: string[] = [];
    const cloud = { leavingMachines: async () => [], hold: async () => done.push("hold") > 0, release: async () => void done.push("release") };
    /** `lost`: the directory's answer about the claim. */
    const ask = async (lost: boolean) => {
      const rooms = {
        idFromName: (name: string) => env.REGISTRY_ROOMS.idFromName(name),
        get: (room: DurableObjectId) => ({
          fetch: async (url: string, init: RequestInit) => {
            const answer = await env.REGISTRY_ROOMS.get(room).fetch(url, init);
            if (!lost || !url.endsWith("/deletion/claim")) return answer;
            await answer.text();
            throw new Error("lost");
          }
        })
      };
      const workflow = { create: async () => void done.push("create") };
      const request = new Request(there, { method: "POST", body: JSON.stringify(wanted(user, { id })) });
      const res = (await deletionRoute(request, { ...env, REGISTRY_ROOMS: rooms, CLOUD_ACCOUNTS: { idFromName: () => "x", get: () => cloud }, ACCOUNT_DELETE: workflow } as never, caller, there))!;
      return [res.status, await res.json()];
    };
    // The first has the claim, and this one doesn't hear that it was refused.
    expect(await claimDeletion(env, user, id)).toEqual({ id });
    expect(await ask(true)).toMatchObject([503, { error: "unavailable" }]);
    expect(await deletionState(env, user, id)).toBe("claimed");
    // The first has begun: with its own answers, whatever this one says.
    expect(await markAccount(env, user, id)).toBe(true);
    expect(await ask(false)).toEqual([202, { id }]);
    expect(done).toEqual([]);
  });

  it("waits for a room that comes to the list last", async () => {
    const user = newUser();
    const ask = async (path: string, body: unknown = {}) => {
      const directory = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${user}`));
      const res = await directory.fetch(`https://registry/account-devices/${path}`, { method: "POST", headers: { "x-halterio-auth-user": user }, body: JSON.stringify(body) });
      return { status: res.status, body: (await res.json()) as Record<string, unknown> };
    };
    // Nothing of it can be asked of an account that isn't marked.
    const id = crypto.randomUUID();
    expect((await ask("deletion/claim", { id })).body).toEqual({ id });
    for (const step of ["rooms", "erased", "finish", "note", "notes", "drop-notes", "forget-notes"]) expect((await ask(`deletion/${step}`, { kind: "backup" })).status, step).toBe(409);
    for (const step of ["claim", "start", "drop", "state"]) expect((await ask(`deletion/${step}`, { id: "x" })).status, step).toBe(400);
    expect((await ask("deletion/start", { id })).body).toEqual({ id });
    expect((await ask("deletion/rooms")).body).toEqual({ rooms: [] });
    // A room from before the list, found by the sweep; a new one is refused.
    const old: OwnedRoom = { kind: "chat", id: "a".repeat(64) };
    expect((await ask("rooms", old)).status).toBe(200);
    expect((await ask("rooms?fresh=1", { kind: "chat", id: "b".repeat(64) })).status).toBe(410);
    expect((await ask("deletion/finish")).body).toEqual({ finished: false });
    expect((await ask("deletion/rooms")).body).toEqual({ rooms: [old] });
    await ask("deletion/erased", { rooms: [old] });
    expect((await ask("deletion/finish")).body).toEqual({ finished: true });
    await anew();
    expect((await ask("rooms", old)).status).toBe(410);
    expect((await ask("deletion/finish")).body).toEqual({ finished: true });
  });

  // Cloudflare holds an answer back until what was written before it is on
  // disk. The room started anew first, so nobody ever heard that it was done,
  // and the work asked for ever. Here a write is on disk at once.
  it("says that it is done before the room starts anew", async () => {
    const user = newUser();
    const id = crypto.randomUUID();
    await claimDeletion(env, user, id);
    await markAccount(env, user, id);
    await inRoom("registry", `acct1/${user}`, async ({ storage }) => {
      const order: string[] = [];
      const ctx = {
        storage: {
          sql: storage.sql,
          transactionSync: <T>(run: () => T) => storage.transactionSync(run),
          sync: async () => {
            await anew();
            order.push("on disk");
          }
        },
        blockConcurrencyWhile: <T>(run: () => Promise<T>) => run(),
        abort: () => void order.push("anew")
      };
      const finish = () => deletionRoomRoute("/deletion/finish", new Request("https://registry/", { method: "POST" }), { ctx: ctx as never, orgs: () => [], endSignIns: async () => undefined });
      expect(await (await finish())!.json()).toEqual({ finished: true });
      order.push("answered");
      await vi.waitFor(() => expect(order).toEqual(["on disk", "answered", "on disk", "anew"]));
    });
  });

  it("says so again to work that didn't hear it, without starting the room anew once more", async () => {
    const user = newUser();
    const id = crypto.randomUUID();
    const finish = async () => (await env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${user}`)).fetch("https://registry/account-devices/deletion/finish", { method: "POST", headers: { "x-halterio-auth-user": user } })).json();
    await claimDeletion(env, user, id);
    await markAccount(env, user, id);
    expect(await finish()).toEqual({ finished: true });
    await anew();
    await inRoom("registry", `acct1/${user}`, (_s, room) => void Object.assign(room as object, { same: true }));
    expect(await finish()).toEqual({ finished: true });
    await anew();
    expect(await inRoom("registry", `acct1/${user}`, (_s, room) => (room as { same?: true }).same)).toBe(true);
  });

  it("leaves WorkOS last, and what they shared to the others", async () => {
    const [user, id] = [newUser(), crypto.randomUUID()];
    const chat = newId();
    expect((await get(`/chat2/${chat}/stats`, user)).status).toBe(200);
    // The last one had only invited them: it isn't theirs to delete.
    const world: World = { members: [member("m1", user, "org1", admin), member("m2", "x", "org1"), member("m3", user, "org2", admin), member("m4", user, "org3", { status: "pending" })] };
    const calls = workos(world);
    // The page says which workspace a machine is in; nothing else keeps its name.
    world.members[0] = member("m1", user, "org1", { ...admin, organization_name: "Fennel" });
    expect(await workspacesOf("sk", user)).toEqual([{ orgId: "org1", invited: false, name: "Fennel" }, { orgId: "org2", invited: false }, { orgId: "org3", invited: true }]);
    const { names: steps, run } = work({ userId: user }, id);
    expect(await run).toEqual({});
    expect(world.members).toEqual([member("m2", "x", "org1", admin)]);
    expect(calls.filter((c) => c.startsWith("DELETE /organizations"))).toEqual(["DELETE /organizations/org2"]);
    expect(steps.slice(0, 3)).toEqual(["mark", "hold", "settle"]);
    expect(calls).toContain(`DELETE /user_management/users/${user}`);
    expect(await stored("chat", `chat2/${chat}`)).toEqual({});
    expect(steps.indexOf("vault")).toBeLessThan(steps.indexOf("named-rooms-erase"));
    expect(steps.indexOf("rooms-1-erase")).toBeLessThan(steps.indexOf("user"));
    expect(steps.indexOf("rooms-1-backups")).toBeLessThan(steps.indexOf("rooms-1-erase"));
  });

  it("knows what it needs still when it is started over", async () => {
    const [user, id, chat] = [newUser(), crypto.randomUUID(), newId()];
    expect((await get(`/chat2/${chat}/stats`, user)).status).toBe(200);
    const backup = `backup/chat2/${idOf("chat", `chat2/${chat}`)}/latest.json`;
    await env.BLOBS.put(backup, "backup");
    const world: World = { members: [member("m1", user, "org1", admin), member("m2", "x", "org1"), member("m3", user, "org2", admin)] };
    const own = `backup/chat2/${idOf("chat", `chat2/${chat}`)}/${user}/latest.json`;
    await env.BLOBS.put(own, "backup");
    const gone = { "GET /user_management/organization_memberships": () => (world.gone?.length && !world.members.length ? new Response("{}", { status: 404 }) : undefined) };
    workos(world, gone);
    // Rooms are erased and the user deleted, and then it fails for good.
    const first = work({ userId: user }, id, (name) => {
      if (name === "settle-org1") throw new Error("WorkOS is down");
    });
    await expect(first.run).rejects.toThrow("WorkOS is down");
    expect(world.gone).toEqual([user]);
    expect(await stored("chat", `chat2/${chat}`)).toEqual({});
    expect(await env.BLOBS.head(backup)).not.toBeNull();
    // Somebody else has a chat of that id by the time it goes on.
    const next = newUser();
    expect((await get(`/chat2/${chat}/stats`, next)).status).toBe(200);
    const theirs = own.replace(user, next);
    await inRoom("chat", `chat2/${chat}`, async (s, room) => {
      s.storage.sql.exec("INSERT INTO meta (key, value) VALUES ('backupDirty', '1'), ('backupDue', '0'), ('backupSeq', '-1')");
      await (room as unknown as { alarm(): Promise<void> }).alarm();
    });
    expect([await env.BLOBS.head(theirs), await env.BLOBS.head(backup)].map((it) => it !== null)).toEqual([true, false]);

    const calls = workos(world, gone);
    expect(await work({ userId: user }, id).run).toEqual({});
    expect(world.members).toEqual([member("m2", "x", "org1", admin)]);
    expect(calls).toContain("DELETE /organizations/org2");
    expect(await env.BLOBS.head(own)).toBeNull();
    expect(await env.BLOBS.head(theirs)).not.toBeNull();
    expect(await stored("registry", `acct1/${user}`)).toEqual({ account_deletion: 1 });
  });

  it("goes on after a step failed", async () => {
    await using runs = await introspectWorkflow(env.ACCOUNT_DELETE);
    await runs.modifyAll(async (m) => {
      await m.disableSleeps();
      await m.disableRetryDelays();
      await m.mockStepError({ name: "rooms-1" }, new Error("the room is overloaded"), 2);
    });
    const user = newUser();
    const chat = newId();
    expect((await get(`/chat2/${chat}/stats`, user)).status).toBe(200);
    const { id } = (await (await start(user)).json()) as { id: string };
    await vi.waitFor(async () => expect(await state(id)).toBe("done"), { timeout: 20_000 });
    expect(await stored("chat", `chat2/${chat}`)).toEqual({});
  });

  it("wants the words, a person's own sign-in, and to be switched on", async () => {
    const user = newUser();
    for (const body of [{}, wanted(user, { confirm: true }), wanted(user, { confirm: "yes" }), { confirm: "delete my account" }, wanted(user, { codeVerifier: 1 }), wanted(user, { keep: "all" }), wanted(user, { delete: [1] }), wanted(user, { id: "mine" }), wanted(user, { id: 1 }), null]) {
      expect((await start(user, body)).status, JSON.stringify(body)).toBe(400);
    }
    expect((await SELF.fetch("https://edge.test/account/deletion", { method: "DELETE", headers: bearer(user) })).status).toBe(405);
    expect(await (await get("/account/deletion", user)).json()).toEqual({ machines: [] });
    // Someone else's sign-in, or none; a machine can't at all.
    for (const code of ["", "dev:someone-else"]) expect((await start(user, wanted(user, { code }))).status).toBe(403);
    const machine = await SELF.fetch("https://edge.test/account/deletion", { method: "POST", headers: { authorization: `Bearer runner:${user}@org1:m1` }, body: JSON.stringify(wanted(user)) });
    expect(machine.status).toBe(403);
    expect((await get("/account/devices", user)).status).toBe(200);

    expect(await state(crypto.randomUUID())).toBeUndefined();
    expect((await SELF.fetch("https://edge.test/account/deletion/nonsense")).status).toBe(404);
    const caller: Verified = { userId: user, kind: "user", sessionId: "s1" };
    for (const off of [undefined, "", "off", "true"]) {
      const there = new URL("https://edge.test/account/deletion");
      const post = new Request(there, { method: "POST", body: JSON.stringify(wanted(user)) });
      expect((await deletionRoute(post, { ...env, ACCOUNT_DELETION: off } as never, caller, there))?.status).toBe(404);
      // One that is under way goes on, and can be asked about.
      const one = new URL(`https://edge.test/account/deletion/${crypto.randomUUID()}`);
      const status = async (more: object) => (await deletionStatusRoute(new Request(one), { ...env, ACCOUNT_DELETION: off, ...more } as never, one))!;
      expect(await (await status({ ACCOUNT_DELETE: { get: async () => ({ status: async () => ({ status: "running" }) }) } })).json()).toEqual({ state: "running" });
      for (const more of [{}, { ACCOUNT_DELETE: undefined }]) expect((await status(more)).status).toBe(404);
    }
  });

  it("needs a sign-in made for it, whatever the token says", async () => {
    const user = newUser();
    const caller: Verified = { userId: user, kind: "user", sessionId: "s1", orgId: "org1" };
    const there = new URL("https://edge.test/account/deletion");
    const world: World = { members: [member("m1", user, "org1", admin)], codes: { theirs: "someone-else", mine: user } };
    const created: unknown[] = [];
    const ask = async (code: string, more: Record<string, () => Response> = {}) => {
      workos(world, more);
      const post = new Request(there, { method: "POST", body: JSON.stringify(wanted(user, { code })) });
      const workflow = { create: async (options: unknown) => void created.push(options) };
      return (await deletionRoute(post, { ...env, AUTH_MODE: "workos", WORKOS_API_KEY: "sk", ACCOUNT_DELETE: workflow } as never, caller, there))?.status;
    };
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    for (const code of ["", `dev:${user}`, "theirs"]) expect(await ask(code), code).toBe(403);
    // Their own, from a browser where they had signed in long ago.
    for (const at of [Date.now() - 3_600_000, null]) {
      world.signedInAt = at;
      expect(await ask("mine"), String(at)).toBe(403);
      world.codes!.mine = user;
    }
    world.signedInAt = Date.now() - 5 * 60_000;
    // A code is spent last: not while the machines can't be listed.
    expect(await ask("mine", { "GET /user_management/organization_memberships": () => new Response("{}", { status: 500 }) })).toBe(503);
    expect(created).toEqual([]);
    expect(await ask("mine")).toBe(202);
    expect(created).toMatchObject([{ params: { userId: user, orgs: ["org1"], machines: { keep: [], delete: [] } } }]);
    expect(await ask("mine")).toBe(403);
    expect(created).toHaveLength(1);
  });
});

describe("while an account may just have been deleted", () => {
  it("nobody writes whose sign-in can't be checked", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const user = newUser();
    const down = { idFromName: () => "x", get: () => ({ fetch: () => Promise.reject(new Error("moved")) }) };
    const away = { ...env, REGISTRY_ROOMS: down } as unknown as Env;
    // A person's, a machine's, and tokens that name no sign-in.
    for (const authorization of [`Bearer ${user}@org1#s1`, `Bearer runner:${user}@org1:m1`, `Bearer ${user}@org1`, `Bearer ${user}@org1#not a name`]) {
      const request = () => new Request("https://edge.test/chat2/c1/stats", { headers: { authorization } });
      await expect(authenticate(away, request())).rejects.toThrow(SignInUnchecked);
      // Where accounts can't be deleted, it has the benefit of the doubt.
      expect(await authenticate({ ...away, ACCOUNT_DELETION: undefined } as Env, request())).toMatchObject({ userId: user });
    }
    expect((await unlessUnchecked(Promise.reject(new SignInUnchecked()))).status).toBe(503);
    await expect(unlessUnchecked(Promise.reject(new Error("another")))).rejects.toThrow("another");
    // The routes that look at the sign-in themselves say so too.
    const orgs = new URL("https://edge.test/auth/orgs");
    const make = new Request(orgs, { method: "POST", headers: { authorization: `Bearer ${user}@org1#s1` }, body: JSON.stringify({ name: "New" }) });
    const calls = workos({ members: [] });
    await expect(handleAuthRoute(make, { ...away, WORKOS_API_KEY: "sk" } as Env, orgs)).rejects.toThrow(SignInUnchecked);
    expect(calls).toEqual([]);
  });

  it("a token that names no sign-in ends with the account", async () => {
    const [user, id] = [newUser(), crypto.randomUUID()];
    await claimDeletion(env, user, id);
    await markAccount(env, user, id);
    for (const token of [`${user}@org1`, `${user}@org1#not a name`]) {
      expect(await authenticate(env as never, new Request("https://edge.test/chat2/c1/stats", { headers: { authorization: `Bearer ${token}` } })), token).toBeUndefined();
    }
  });

  it("so does every socket of one", async () => {
    const [user, id, mac] = [newUser(), crypto.randomUUID(), newId()];
    const nameless = async (path: string) => {
      const res = await SELF.fetch(`https://edge.test${path}`, { headers: { authorization: `Bearer ${user}@org1`, upgrade: "websocket" } });
      expect(res.status, path).toBe(101);
      const ws = res.webSocket!;
      ws.accept();
      return { ws, closed: new Promise<number>((resolve) => ws.addEventListener("close", (e) => resolve(e.code))) };
    };
    const chat = newId();
    const told = [await nameless(`/registry/org1/ws?device=${mac}`), await nameless(`/preview/org1/ws?device=${mac}`)];
    const later = await nameless(`/chat2/${chat}/ws?device=${mac}`);
    // The directory learns of the workspace.
    expect((await SELF.fetch("https://edge.test/account/devices", { headers: { authorization: `Bearer ${user}@org1` } })).status).toBe(200);
    await claimDeletion(env, user, id);
    await markAccount(env, user, id);
    for (const { closed } of told) expect(await closed).toBe(4401);
    // A chat finds out when something is asked of it next.
    await inRoom("chat", `chat2/${chat}`, (_s, room) => (room as { sessions: { checkDue(): void } }).sessions.checkDue());
    expect(await later.closed).toBe(4401);
  });

  it("no room begins without its place on the list", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const [user, chat] = [newUser(), newId()];
    await inRoom("registry", `acct1/${user}`, (s) => void s.storage.sql.exec("CREATE VIEW owned_rooms AS SELECT '' AS kind, '' AS id"));
    expect((await get(`/chat2/${chat}/stats`, user)).status).toBe(503);
    expect(await stored("chat", `chat2/${chat}`)).toEqual({});
    await inRoom("registry", `acct1/${user}`, (s) => void s.storage.sql.exec("DROP VIEW owned_rooms"));
    expect((await get(`/chat2/${chat}/stats`, user)).status).toBe(200);
    expect(await inRoom("registry", `acct1/${user}`, (s) => new OwnedRooms(s.storage.sql).page(9))).toEqual([{ kind: "chat", id: idOf("chat", `chat2/${chat}`) }]);
  });

  it("an upload ends in its time", async () => {
    const body = new ReadableStream<Uint8Array>({ start: (c) => c.enqueue(new Uint8Array(3)) });
    const slow = new Request("https://edge.test/x", { method: "PUT", body, duplex: "half" } as RequestInit);
    expect(await readBody(slow, 100, 30)).toBeUndefined();
    expect(await readBody(new Request("https://edge.test/x", { method: "PUT", body: "abc" }), 100, 30_000)).toHaveLength(3);
  });

  it("nothing that was under way in a room outlives it", async () => {
    const [user, chat] = [newUser(), newId()];
    expect((await get(`/chat2/${chat}/stats`, user)).status).toBe(200);
    let more!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({ start: (c) => void (more = c).enqueue(new TextEncoder().encode("[")) });
    const upload = env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chat}`)).fetch(
      new Request(`https://room/tail?chatId=${chat}`, { method: "PUT", headers: { "x-halterio-auth-user": user }, body, duplex: "half" } as RequestInit)
    );
    const ended = upload.then((res) => res.status, () => "cut off");
    // It is there, and waits for the rest.
    await new Promise((resolve) => setTimeout(resolve, 100));
    await eraseRoom(env as never, { kind: "chat", id: idOf("chat", `chat2/${chat}`) }, user);
    await anew();
    try {
      more.enqueue(new TextEncoder().encode("]"));
      more.close();
    } catch {
      /* the other end is gone */
    }
    expect(await ended).toBe("cut off");
    expect(await stored("chat", `chat2/${chat}`)).toEqual({});
  });
});

describe("erasing a room", () => {
  it("leaves one alone that somebody else has, and can't be asked from outside", async () => {
    const [owner, other] = [newUser(), newUser()];
    const chat = newId();
    expect((await get(`/chat2/${chat}/stats`, owner)).status).toBe(200);
    const room: OwnedRoom = { kind: "chat", id: idOf("chat", `chat2/${chat}`) };
    await eraseRoom(env as never, room, other);
    expect(await backupsOf(env as never, room, other)).toEqual([]);
    expect((await stored("chat", `chat2/${chat}`)).meta).toBe(1);
    expect((await SELF.fetch(`https://edge.test/chat2/${chat}/erase`, { method: "POST", headers: bearer(owner) })).status).toBe(404);
    const direct = await env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chat}`)).fetch("https://room/erase", { method: "POST", headers: { "x-halterio-auth-user": owner }, body: JSON.stringify({ owner }) });
    expect(direct.status).toBe(404);
    expect((await stored("chat", `chat2/${chat}`)).meta).toBe(1);

    // Again is fine.
    for (let i = 0; i < 2; i++) {
      await eraseRoom(env as never, room, owner);
      await anew();
      expect(await stored("chat", `chat2/${chat}`)).toEqual({});
    }
  });
});
