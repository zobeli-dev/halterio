import { SELF, env, runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AUTH_USER_HEADER } from "../../src/env";
import { OwnedRooms, maintenanceRoute, type OwnedRoom, type RoomKind } from "../../src/owned-rooms";

const bearer = (user: string, org = "org1") => ({ authorization: `Bearer ${user}@${org}` });
const newUser = () => `own-${crypto.randomUUID().slice(0, 8)}`;
const newId = () => crypto.randomUUID().slice(0, 13);

const namespaces = {
  chat: env.CHAT_ROOMS,
  device: env.DEVICE_ROOMS,
  registry: env.REGISTRY_ROOMS,
  preview: env.PREVIEW_ROOMS
};
type Kind = keyof typeof namespaces;
const room = (kind: Kind, name: string): OwnedRoom => ({ kind, id: namespaces[kind].idFromName(name).toString() });
const inRoom = <T>(kind: Kind, name: string, run: (state: DurableObjectState, instance: unknown) => T | Promise<T>): Promise<T> =>
  runInDurableObject(namespaces[kind].get(namespaces[kind].idFromName(name)), (instance, state) => run(state, instance));

const listOf = (user: string): Promise<OwnedRoom[]> => inRoom("registry", `acct1/${user}`, (state) => new OwnedRooms(state.storage.sql).page(1000));
const sorted = (rooms: OwnedRoom[]) => rooms.map((r) => `${r.kind}/${r.id}`).sort();
/** The list once it holds `want` (a room adds itself in the background). */
const expectList = (user: string, want: OwnedRoom[]) => vi.waitFor(async () => expect(sorted(await listOf(user))).toEqual(sorted(want)));

const open = async (path: string, user: string, org?: string) => {
  const res = await SELF.fetch(`https://edge.test${path}`, { headers: { ...bearer(user, org), upgrade: "websocket" } });
  expect(res.status, path).toBe(101);
  res.webSocket!.accept();
  return res.webSocket!;
};
const stats = (chat: string, user: string) => SELF.fetch(`https://edge.test/chat2/${chat}/stats`, { headers: bearer(user) });

const KEY = "test-maintenance-key-0123456789abcdef";
const sweep = (body: unknown, key = KEY, method = "POST") =>
  SELF.fetch("https://edge.test/maintenance/rooms", { method, headers: { authorization: `Bearer ${key}` }, ...(method === "POST" ? { body: JSON.stringify(body) } : {}) });
const ownership = async (kind: RoomKind, ids: string[], write?: boolean) => {
  const res = await sweep({ kind, ids, ...(write === undefined ? {} : { write }) });
  expect(res.status).toBe(200);
  const text = await res.text();
  const { rooms } = JSON.parse(text) as { rooms: { id: string; ownership: string }[] };
  expect(rooms.map((r) => r.id)).toEqual(ids);
  return { text, ownership: rooms.map((r) => r.ownership) };
};
/** A room as it was before the list: owned, and on nobody's. */
const oldRoom = (kind: "chat" | "device", name: string, owner: string) =>
  inRoom(kind, name, (state) => void state.storage.sql.exec("INSERT INTO meta (key, value) VALUES ('owner', ?)", owner));

afterEach(() => void vi.restoreAllMocks());

describe("a person's list of rooms", () => {
  it("has every room they use, once, and no one else's", async () => {
    const [u, other] = [newUser(), newUser()];
    const [chat, device, theirs] = [newId(), newId(), newId()];
    const sockets = [await open(`/chat2/${chat}/ws?device=${device}`, u), await open(`/device/${device}/ws?role=host`, u), await open(`/registry/org1/ws?device=${device}`, u), await open(`/preview/org1/ws?device=${device}`, u)];
    expect((await stats(theirs, other)).status).toBe(200);
    // Somebody else's rooms refuse, and aren't listed for who asked.
    expect((await stats(chat, other)).status).toBe(403);
    expect((await SELF.fetch(`https://edge.test/device/${device}/status`, { headers: bearer(other) })).status).toBe(403);
    expect((await stats(chat, u)).status).toBe(200);
    const mine = [room("chat", `chat2/${chat}`), room("device", `d2/${device}`), room("registry", `reg1/org1/${u}`), room("preview", `preview1/org1/${u}`)];
    await expectList(u, mine);
    await expectList(other, [room("chat", `chat2/${theirs}`)]);
    for (const ws of sockets) ws.close();
  });

  it("tries again after a failure, a minute later", async () => {
    const [u, chat] = [newUser(), newId()];
    const warned = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    // In use since before the list, which has no table to write to.
    await oldRoom("chat", `chat2/${chat}`, u);
    await inRoom("registry", `acct1/${u}`, (state) => void state.storage.sql.exec("CREATE VIEW owned_rooms AS SELECT '' AS kind, '' AS id"));
    expect((await stats(chat, u)).status).toBe(200);
    await vi.waitFor(() => expect(warned).toHaveBeenCalledWith("owner's room list", expect.any(String)));
    await inRoom("registry", `acct1/${u}`, (state) => void state.storage.sql.exec("DROP VIEW owned_rooms"));
    expect((await stats(chat, u)).status).toBe(200);
    expect(await listOf(u)).toEqual([]);
    await inRoom("chat", `chat2/${chat}`, (_state, instance) => void ((instance as { listing: { notBefore: number } }).listing.notBefore = 0));
    expect((await stats(chat, u)).status).toBe(200);
    await expectList(u, [room("chat", `chat2/${chat}`)]);
  });

  it("leaves a trace for the sweep when it fails and nobody comes back", async () => {
    const [u, org] = [newUser(), newId()];
    const warned = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await inRoom("registry", `acct1/${u}`, (state) => void state.storage.sql.exec("CREATE VIEW owned_rooms AS SELECT '' AS kind, '' AS id"));
    // One with rows from before the list.
    await inRoom("registry", `reg1/${org}/${u}`, (state) => void state.storage.sql.exec("INSERT INTO meta (key, value) VALUES ('seq', '1')"));
    const ws = await open(`/registry/${org}/ws?device=d1`, u, org);
    await vi.waitFor(() => expect(warned).toHaveBeenCalled());
    await inRoom("registry", `acct1/${u}`, (state) => void state.storage.sql.exec("DROP VIEW owned_rooms"));
    ws.close();
    const mine = room("registry", `reg1/${org}/${u}`);
    expect((await ownership(mine.kind, [mine.id])).ownership).toEqual(["unlisted"]);
    expect((await ownership(mine.kind, [mine.id], true)).ownership).toEqual(["listed"]);
    expect(await listOf(u)).toEqual([mine]);
  });

  it("is read a page at a time, as the rooms before are taken off", async () => {
    const u = newUser();
    const all: OwnedRoom[] = [];
    for (const kind of ["session", "chat", "device"] as const) for (let i = 0; i < 3; i++) all.push({ kind, id: `${i}`.repeat(64) });
    await inRoom("registry", `acct1/${u}`, (state) => {
      const list = new OwnedRooms(state.storage.sql);
      for (const r of [...all, ...all]) list.add(r);
      const read: OwnedRoom[] = [];
      for (let page = list.page(2); page.length > 0; page = list.page(2)) {
        read.push(...page);
        for (const r of page) list.remove(r);
      }
      expect(read).toHaveLength(all.length);
      expect(sorted(read)).toEqual(sorted(all));
    });
  });

  it("can't be written from outside", async () => {
    const u = newUser();
    const body = JSON.stringify({ kind: "chat", id: "a".repeat(64) });
    for (const path of ["/account/devices/rooms", "/account/rooms", "/account-devices/rooms"]) {
      const res = await SELF.fetch(`https://edge.test${path}`, { method: "POST", headers: bearer(u), body });
      expect(res.status, path).toBe(404);
    }
    expect((await SELF.fetch(`https://edge.test/chat2/${newId()}/owner`, { method: "POST", headers: bearer(u) })).status).toBe(404);
    expect(await listOf(u)).toEqual([]);
    // Even one that reached a room as a person gets no answer about it.
    for (const kind of ["chat", "device"] as const) {
      const rooms = namespaces[kind];
      const direct = await rooms.get(rooms.idFromName(`direct/${newId()}`)).fetch("https://room/owner", { method: "POST", headers: { [AUTH_USER_HEADER]: newUser() } });
      expect(await direct.text(), kind).not.toContain("ownership");
    }
  });
});

describe("the sweep for older rooms", () => {
  it("reports without writing, then lists, and names no one", async () => {
    const u = newUser();
    const [chat, device, nobodys] = [`chat2/${newId()}`, `d2/${newId()}`, `chat2/${newId()}`];
    await oldRoom("chat", chat, u);
    await oldRoom("device", device, u);
    await inRoom("chat", nobodys, () => undefined);
    const chats = [room("chat", chat).id, room("chat", nobodys).id];

    const look = await ownership("chat", chats);
    expect(look.ownership).toEqual(["unlisted", "none"]);
    expect(look.text).not.toContain(u);
    expect(await listOf(u)).toEqual([]);

    expect((await ownership("chat", chats, true)).ownership).toEqual(["listed", "none"]);
    expect((await ownership("device", [room("device", device).id], true)).ownership).toEqual(["listed"]);
    expect(sorted(await listOf(u))).toEqual(sorted([room("chat", chat), room("device", device)]));
    expect((await ownership("chat", chats)).ownership).toEqual(["listed", "none"]);
  });

  it("knows no owner for a directory or a ticket room", async () => {
    const u = newUser();
    expect((await SELF.fetch("https://edge.test/account/devices", { headers: bearer(u) })).status).toBe(200);
    expect((await ownership("registry", [room("registry", `acct1/${u}`).id], true)).ownership).toEqual(["none"]);
    expect(await listOf(u)).toEqual([]);
  });

  it("says which ids it couldn't ask", async () => {
    const elsewhere = room("device", `d2/${newId()}`).id;
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect((await ownership("chat", ["nonsense", elsewhere])).ownership).toEqual(["failed", "failed"]);
  });

  it("needs its key, and is off without one", async () => {
    const ids = [room("chat", `chat2/${newId()}`).id];
    expect((await sweep({ kind: "chat", ids }, "wrong")).status).toBe(401);
    expect((await sweep(undefined, KEY, "GET")).status).toBe(405);
    for (const body of [{ kind: "chat" }, { kind: "chat", ids: [] }, { kind: "cloud", ids }, { kind: "chat", ids: Array(101).fill(ids[0]) }, null]) {
      expect((await sweep(body)).status, JSON.stringify(body)?.slice(0, 60)).toBe(400);
    }
    for (const key of [undefined, "", "short"]) {
      const request = new Request("https://edge.test/maintenance/rooms", { method: "POST", headers: { authorization: `Bearer ${key ?? ""}` }, body: "{}" });
      expect((await maintenanceRoute(request, { ...env, MAINTENANCE_KEY: key } as never, new URL(request.url)))?.status).toBe(404);
    }
  });
});
