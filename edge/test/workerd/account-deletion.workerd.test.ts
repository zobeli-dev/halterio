import { SELF, env, introspectWorkflow, runInDurableObject } from "cloudflare:test";
import { describe, expect, it, vi } from "vitest";
import { deletionRoute, deletionStatusRoute } from "../../src/account-deletion";
import type { Verified } from "../../src/auth";
import { OwnedRooms, eraseRoom, type OwnedRoom } from "../../src/owned-rooms";
import { ticketRoomName } from "../../src/tickets";

const newUser = () => `del-${crypto.randomUUID().slice(0, 8)}`;
const newId = () => crypto.randomUUID().slice(0, 13);
const bearer = (user: string, sid = "s1") => ({ authorization: `Bearer ${user}@org1#${sid}` });
const get = (path: string, user: string, sid?: string) => SELF.fetch(`https://edge.test${path}`, { headers: bearer(user, sid) });
const start = (user: string, body: unknown = { confirm: "delete my account" }, sid?: string) =>
  SELF.fetch("https://edge.test/account/deletion", { method: "POST", headers: bearer(user, sid), body: JSON.stringify(body) });
const state = async (id: string) => ((await (await SELF.fetch(`https://edge.test/account/deletion/${id}`)).json()) as { state?: string }).state;

const namespaces = { chat: env.CHAT_ROOMS, device: env.DEVICE_ROOMS, registry: env.REGISTRY_ROOMS, preview: env.PREVIEW_ROOMS };
type Kind = keyof typeof namespaces;
const inRoom = <T>(kind: Kind, name: string, run: (state: DurableObjectState) => T): Promise<T> =>
  runInDurableObject(namespaces[kind].get(namespaces[kind].idFromName(name)), (_instance, s) => run(s));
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
  await vi.waitFor(async () => expect(await inRoom("registry", `acct1/${user}`, (s) => new OwnedRooms(s.storage.sql).page(10).length)).toBe(4));
  return { user, names, device, chat, sockets, left };
};

describe("deleting an account", () => {
  it("empties every store of that person, and nobody else's", async () => {
    await using runs = await introspectWorkflow(env.ACCOUNT_DELETE);
    await runs.modifyAll((m) => m.disableSleeps());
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
    // first is still trusted for its minute, and the directory refuses it.)
    expect((await get("/account/devices", me.user)).status).toBe(401);
    expect((await get("/account/devices", me.user, "s2")).status).toBe(401);
    expect((await get(`/chat2/${newId()}/stats`, me.user, "s3")).status).toBe(401);
    expect((await SELF.fetch(`https://edge.test/device/${me.device}/status`, { headers: { authorization: `Bearer runner:${me.user}@org1:${me.device}` } })).status).toBe(401);
    // And nothing puts anything back.
    const directory = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`acct1/${me.user}`));
    for (const path of ["/account-devices", "/account-devices/rooms", "/account-devices/system-publish"]) {
      const late = await directory.fetch(`https://registry${path}`, { method: "POST", headers: { "x-halterio-auth-user": me.user }, body: JSON.stringify({ kind: "chat", id: "a".repeat(64) }) });
      expect(late.status, path).toBe(410);
    }
    expect((await me.left()).directory).toEqual({ account_deletion: 1 });
  });

  it("is one deletion however often it is started", async () => {
    await using runs = await introspectWorkflow(env.ACCOUNT_DELETE);
    await runs.modifyAll((m) => m.disableSleeps());
    const user = newUser();
    const answers = await Promise.all([start(user), start(user)]);
    expect(answers.map((r) => r.status)).toEqual([202, 202]);
    const ids = (await Promise.all(answers.map((r) => r.json()))) as { id: string }[];
    expect(ids[0]!.id).toBe(ids[1]!.id);
    await vi.waitFor(async () => expect(await state(ids[0]!.id)).toBe("done"), { timeout: 20_000 });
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
    for (const body of [{}, { confirm: true }, { confirm: "yes" }, null]) expect((await start(user, body)).status).toBe(400);
    expect((await SELF.fetch("https://edge.test/account/deletion", { headers: bearer(user) })).status).toBe(405);
    // A machine can't, and neither can a token without a sign-in behind it.
    const machine = await SELF.fetch("https://edge.test/account/deletion", { method: "POST", headers: { authorization: `Bearer runner:${user}@org1:m1` }, body: JSON.stringify({ confirm: "delete my account" }) });
    expect(machine.status).toBe(403);
    const bare = await SELF.fetch("https://edge.test/account/deletion", { method: "POST", headers: { authorization: `Bearer ${user}@org1` }, body: JSON.stringify({ confirm: "delete my account" }) });
    expect(bare.status).toBe(403);
    expect((await get("/account/devices", user)).status).toBe(200);

    expect(await state(crypto.randomUUID())).toBeUndefined();
    expect((await SELF.fetch("https://edge.test/account/deletion/nonsense")).status).toBe(404);
    const caller: Verified = { userId: user, kind: "user", sessionId: "s1" };
    for (const off of [undefined, "", "off", "true"]) {
      const there = new URL("https://edge.test/account/deletion");
      const post = new Request(there, { method: "POST", body: JSON.stringify({ confirm: "delete my account" }) });
      expect((await deletionRoute(post, { ...env, ACCOUNT_DELETION: off } as never, caller, there))?.status).toBe(404);
      const one = new URL(`https://edge.test/account/deletion/${crypto.randomUUID()}`);
      expect((await deletionStatusRoute(new Request(one), { ...env, ACCOUNT_DELETION: off } as never, one))?.status).toBe(404);
    }
  });

  it("asks WorkOS how fresh the sign-in is", async () => {
    const caller: Verified = { userId: newUser(), kind: "user", sessionId: "s1" };
    const there = new URL("https://edge.test/account/deletion");
    const ask = (began: string | undefined) => {
      vi.stubGlobal("fetch", async () => Response.json({ data: began === undefined ? [] : [{ id: "s1", created_at: began }] }));
      const post = new Request(there, { method: "POST", body: JSON.stringify({ confirm: "delete my account" }) });
      const created: unknown[] = [];
      const workflow = { create: async (options: unknown) => void created.push(options) };
      return deletionRoute(post, { ...env, AUTH_MODE: "workos", WORKOS_API_KEY: "sk", ACCOUNT_DELETE: workflow } as never, caller, there).then((res) => ({ status: res?.status, created: created.length }));
    };
    try {
      expect(await ask(undefined)).toEqual({ status: 403, created: 0 });
      expect(await ask(new Date(Date.now() - 11 * 60_000).toISOString())).toEqual({ status: 403, created: 0 });
      expect(await ask(new Date(Date.now() - 60_000).toISOString())).toEqual({ status: 202, created: 1 });
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("erasing a room", () => {
  it("leaves one alone that somebody else has, and can't be asked from outside", async () => {
    const [owner, other] = [newUser(), newUser()];
    const chat = newId();
    expect((await get(`/chat2/${chat}/stats`, owner)).status).toBe(200);
    const room: OwnedRoom = { kind: "chat", id: idOf("chat", `chat2/${chat}`) };
    await eraseRoom(env as never, room, other);
    expect((await stored("chat", `chat2/${chat}`)).meta).toBe(1);
    expect((await SELF.fetch(`https://edge.test/chat2/${chat}/erase`, { method: "POST", headers: bearer(owner) })).status).toBe(404);
    const direct = await env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chat}`)).fetch("https://room/erase", { method: "POST", headers: { "x-halterio-auth-user": owner }, body: JSON.stringify({ owner }) });
    expect(direct.status).toBe(404);
    expect((await stored("chat", `chat2/${chat}`)).meta).toBe(1);

    await eraseRoom(env as never, room, owner);
    expect(await stored("chat", `chat2/${chat}`)).toEqual({});
    // Again is fine, and it answers nothing else until it starts anew.
    await eraseRoom(env as never, room, owner);
    expect((await get(`/chat2/${chat}/stats`, owner)).status).toBe(410);
  });
});
