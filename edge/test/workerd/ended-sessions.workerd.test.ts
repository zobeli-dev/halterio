import { SELF, env, runInDurableObject } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { revocationMessage } from "../../src/account-lock";
import { proofMessage } from "../../src/account-devices";
import { FRAME, encodeFrame } from "../../src/chat-frames";
import { encodeDeviceFrame } from "../../src/device-room";
import { ENDED_RETAIN_MS, MAX_SESSIONS_PER_DEVICE, RUNNER_SIGN_IN, SESSION_CHECK_MS, SIGNED_OUT_CLOSE, SessionStore } from "../../src/ended-sessions";

/** Dev auth: `user@org#sid` is that user, signed in as `sid`. */
const bearer = (user: string, sid?: string, org = "org1") => ({ authorization: `Bearer ${user}@${org}${sid ? `#${sid}` : ""}` });
const user = () => `end-${crypto.randomUUID().slice(0, 8)}`;
const b64url = (bytes: ArrayBuffer | Uint8Array): string => {
  let text = "";
  for (const b of new Uint8Array(bytes as ArrayBuffer)) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

interface Device {
  deviceId: string;
  kind: "computer" | "phone" | "browser";
  publicKey: string;
  signingKey: string;
  sign: (message: string) => Promise<string>;
}
const newDevice = async (deviceId: string, kind: Device["kind"] = "computer"): Promise<Device> => {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  return {
    deviceId,
    kind,
    publicKey: b64url(crypto.getRandomValues(new Uint8Array(32))),
    signingKey: b64url((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer),
    sign: async (message) => b64url(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, new TextEncoder().encode(message)))
  };
};
const send = (path: string, headers: Record<string, string>, body: unknown) =>
  SELF.fetch(`https://edge.test${path}`, { method: "POST", headers: { ...headers, "content-type": "application/json" }, body: JSON.stringify(body) });
const publish = async (u: string, device: Device, sid?: string) =>
  send("/account/devices", bearer(u, sid), {
    deviceId: device.deviceId,
    kind: device.kind,
    name: device.deviceId,
    platform: "macos",
    publicKey: device.publicKey,
    signingKey: device.signingKey,
    addresses: [],
    proof: await device.sign(proofMessage(u, device))
  });
const remove = (u: string, sid: string, id: string, body: unknown = {}) => send(`/account/devices/${id}/revoke`, bearer(u, sid), body);
const list = (u: string, sid?: string, self?: string) => SELF.fetch(`https://edge.test/account/devices${self ? `?device=${self}` : ""}`, { headers: bearer(u, sid) });

interface Socket {
  ws: WebSocket;
  frames: unknown[];
  closed: Promise<number>;
  isClosed: () => boolean;
}
const open = async (path: string, headers: Record<string, string>): Promise<Socket> => {
  const res = await SELF.fetch(`https://edge.test${path}`, { headers: { ...headers, upgrade: "websocket" } });
  expect(res.status, path).toBe(101);
  const ws = res.webSocket!;
  const frames: unknown[] = [];
  let shut = false;
  ws.addEventListener("message", (e) => void frames.push(e.data));
  const closed = new Promise<number>((resolve) =>
    ws.addEventListener("close", (e) => {
      shut = true;
      resolve(e.code);
    })
  );
  ws.accept();
  return { ws, frames, closed, isClosed: () => shut };
};
const hello = (s: Socket) => s.ws.send(JSON.stringify({ t: "hello", cursor: null, watch: ["devices"] }));
const until = async (what: () => boolean) => {
  for (let i = 0; i < 200 && !what(); i++) await new Promise((r) => setTimeout(r, 10));
  expect(what()).toBe(true);
};
const settle = () => new Promise((r) => setTimeout(r, 150));

afterEach(() => void vi.restoreAllMocks());

/** As if every check of the chat's sockets were a minute old. */
const checksDue = (chat: string) =>
  runInDurableObject(env.CHAT_ROOMS.get(env.CHAT_ROOMS.idFromName(`chat2/${chat}`)), (instance, state) => {
    for (const ws of state.getWebSockets()) {
      const a = ws.deserializeAttachment() as { session: { checkedAt: number } };
      ws.serializeAttachment({ ...a, session: { ...a.session, checkedAt: Date.now() - SESSION_CHECK_MS } });
    }
    (instance as unknown as { sessions: { sweptAt: number } }).sessions.sweptAt = 0;
  });

describe("removing a device ends its sign-in (E-04)", () => {
  it("closes its registry, preview and device sockets at once, and no one else's", async () => {
    const u = user();
    const [mac, phone] = [await newDevice(`mac-${u}`), await newDevice(`phone-${u}`, "phone")];
    expect((await publish(u, mac, "s-mac")).status).toBe(200);
    expect((await publish(u, phone, "s-phone")).status).toBe(200);
    const host = await open(`/device/${mac.deviceId}/ws?role=host`, bearer(u, "s-mac"));
    const mine = await open(`/registry/org1/ws?device=${mac.deviceId}`, bearer(u, "s-mac"));
    const theirs = [
      await open(`/registry/org1/ws?device=${phone.deviceId}`, bearer(u, "s-phone")),
      await open(`/device/${mac.deviceId}/ws?role=client`, bearer(u, "s-phone")),
      await open(`/preview/org1/ws?device=${phone.deviceId}`, bearer(u, "s-phone"))
    ];
    hello(mine);
    hello(theirs[0]!);
    await until(() => mine.frames.length > 0 && theirs[0]!.frames.length > 0);

    expect((await remove(u, "s-mac", phone.deviceId, { by: mac.deviceId })).status).toBe(200);
    for (const s of theirs) expect(await s.closed).toBe(SIGNED_OUT_CLOSE);
    // It heard that it was removed before the line went dead.
    expect(theirs[0]!.frames.some((f) => typeof f === "string" && f.includes('"devices"') && f.includes("revokedAt"))).toBe(true);
    await settle();
    expect(mine.isClosed() || host.isClosed()).toBe(false);

    // Its access token outlives the sign-in by minutes; the directory is shut
    // to it, so it can't come back as another device.
    expect((await list(u, "s-phone")).status).toBe(401);
    expect((await publish(u, await newDevice(`other-${u}`), "s-phone")).status).toBe(401);
    expect((await list(u, "s-mac")).status).toBe(200);
  });

  it("closes its sockets whatever they claimed to be when they were opened", async () => {
    const u = user();
    const [mac, phone] = [await newDevice(`mac-${u}`), await newDevice(`phone-${u}`, "phone")];
    await publish(u, mac, "s-mac");
    await publish(u, phone, "s-phone");
    // Only the Worker says these; a caller's are dropped on every route.
    const claims = {
      ...bearer(u, "s-phone"),
      "x-halterio-auth-user": "someone-else",
      "x-halterio-session": "s-mac",
      "x-halterio-room-kind": "workspace",
      "x-halterio-runner-device": "cloud-1",
      "x-halterio-runner-account": "cloud",
      "x-halterio-preview-publisher": "1"
    };
    const chat = `chat-${u}`;
    const host = await open(`/device/${mac.deviceId}/ws?role=host`, bearer(u, "s-mac"));
    const sockets = [
      await open(`/preview/org1/ws?device=${phone.deviceId}`, claims),
      await open(`/registry/org1/ws?device=${phone.deviceId}`, claims),
      await open(`/device/${mac.deviceId}/ws?role=client`, claims)
    ];
    const listener = await open(`/chat2/${chat}/ws?device=${phone.deviceId}`, claims);
    listener.ws.send(encodeFrame(FRAME.hello, { device: phone.deviceId, cursor: 0 }, new Uint8Array(0)));
    await until(() => listener.frames.length > 0);
    expect((await remove(u, "s-mac", phone.deviceId, { by: mac.deviceId })).status).toBe(200);
    for (const s of sockets) expect(await s.closed).toBe(SIGNED_OUT_CLOSE);
    expect(host.isClosed()).toBe(false);
    await checksDue(chat);
    await SELF.fetch(`https://edge.test/chat2/${chat}/tail`, { headers: bearer(u, "s-mac") });
    expect(await listener.closed).toBe(SIGNED_OUT_CLOSE);
  });

  it("finds a device's sign-in from its registry socket or its reads, not only from publishing", async () => {
    const u = user();
    const [a, b, c] = [await newDevice(`a-${u}`), await newDevice(`b-${u}`), await newDevice(`c-${u}`)];
    for (const d of [a, b, c]) await publish(u, d);
    // An app from before this: the registry socket names the device.
    const socket = await open(`/registry/org1/ws?device=${a.deviceId}`, bearer(u, "s-a"));
    hello(socket);
    await settle();
    // One that says who it is when it reads the directory.
    await list(u, "s-b", b.deviceId);
    // A name that isn't on the account is nobody's.
    await list(u, "s-x", "nobody");
    await remove(u, "s-c", a.deviceId);
    await remove(u, "s-c", b.deviceId);
    expect(await socket.closed).toBe(SIGNED_OUT_CLOSE);
    expect((await list(u, "s-a")).status).toBe(401);
    expect((await list(u, "s-b")).status).toBe(401);
    expect((await list(u, "s-x")).status).toBe(200);
  });

  it("ends nobody else's when the removed device's token names no sign-in", async () => {
    const u = user();
    const [mac, phone] = [await newDevice(`mac-${u}`), await newDevice(`phone-${u}`, "phone")];
    for (const d of [mac, phone]) await publish(u, d);
    const sockets = [await open(`/registry/org1/ws?device=${mac.deviceId}`, bearer(u)), await open(`/registry/org1/ws?device=${phone.deviceId}`, bearer(u))];
    for (const s of sockets) hello(s);
    await until(() => sockets.every((s) => s.frames.length > 0));
    for (const d of [mac, phone]) expect((await list(u, undefined, d.deviceId)).status).toBe(200);
    expect((await remove(u, "s-x", phone.deviceId)).status).toBe(200);
    await settle();
    expect(sockets.map((s) => s.isClosed())).toEqual([false, false]);
    expect((await list(u, undefined, mac.deviceId)).status).toBe(200);
  });

  it("a chat's socket is found out at its next check, even one that only listens", async () => {
    const u = user();
    const phone = await newDevice(`phone-${u}`, "phone");
    await publish(u, phone, "s-phone");
    const chat = `chat-${u}`;
    const listener = await open(`/chat2/${chat}/ws?device=${phone.deviceId}`, bearer(u, "s-phone"));
    const speaker = await open(`/chat2/${chat}/ws?device=mac`, bearer(u, "s-mac"));
    const greet = (s: Socket, device: string) => s.ws.send(encodeFrame(FRAME.hello, { device, cursor: 0 }, new Uint8Array(0)));
    greet(listener, phone.deviceId);
    greet(speaker, "mac");
    await until(() => listener.frames.length > 0 && speaker.frames.length > 0);
    await remove(u, "s-mac", phone.deviceId);
    await settle();
    expect(listener.isClosed()).toBe(false);
    // A minute on, somebody else's message is enough.
    await checksDue(chat);
    speaker.ws.send(encodeFrame(FRAME.probe, {}, new Uint8Array(0)));
    expect(await listener.closed).toBe(SIGNED_OUT_CLOSE);
    await settle();
    expect(speaker.isClosed()).toBe(false);
    // Dialing again with what is left of the access token ends the same way.
    const again = await open(`/chat2/${chat}/ws?device=${phone.deviceId}`, bearer(u, "s-phone"));
    greet(again, phone.deviceId);
    expect(await again.closed).toBe(SIGNED_OUT_CLOSE);
  });

  it("a chat's socket is found out by a request to the chat as well", async () => {
    const u = user();
    const phone = await newDevice(`phone-${u}`, "phone");
    await publish(u, phone, "s-phone");
    const chat = `chat-${u}`;
    const listener = await open(`/chat2/${chat}/ws?device=${phone.deviceId}`, bearer(u, "s-phone"));
    listener.ws.send(encodeFrame(FRAME.hello, { device: phone.deviceId, cursor: 0 }, new Uint8Array(0)));
    await until(() => listener.frames.length > 0);
    await remove(u, "s-mac", phone.deviceId);
    await checksDue(chat);
    await SELF.fetch(`https://edge.test/chat2/${chat}/tail`, { headers: bearer(u, "s-mac") });
    expect(await listener.closed).toBe(SIGNED_OUT_CLOSE);
  });

  it("is refused on every route within a minute, while its access token still lives", async () => {
    const u = user();
    const phone = await newDevice(`phone-${u}`, "phone");
    await publish(u, phone, "s-phone");
    const routes: [string, string][] = [
      ["GET", `/chat2/chat-${u}/tail`],
      ["POST", `/chat2/chat-${u}/rows`],
      ["GET", "/registry/org1/rows"],
      ["GET", "/auth/orgs"]
    ];
    const statuses = (sid: string) =>
      Promise.all(routes.map(async ([method, path]) => (await SELF.fetch(`https://edge.test${path}`, { method, headers: bearer(u, sid) })).status));
    expect(await statuses("s-phone")).not.toContain(401);
    await remove(u, "s-mac", phone.deviceId);
    const later = Date.now() + SESSION_CHECK_MS;
    vi.spyOn(Date, "now").mockImplementation(() => later);
    expect(await statuses("s-phone")).toEqual(routes.map(() => 401));
    expect(await statuses("s-mac")).not.toContain(401);
  });

  it("keeps the caller signed in when it removes an old entry it once used", async () => {
    const u = user();
    const [old, now] = [await newDevice(`old-${u}`, "browser"), await newDevice(`now-${u}`, "browser")];
    await publish(u, old, "s-web");
    await publish(u, now, "s-web");
    expect((await remove(u, "s-web", old.deviceId, { by: now.deviceId })).status).toBe(200);
    expect((await list(u, "s-web")).status).toBe(200);
  });
});

describe("signing out ends the sign-in (M-04)", () => {
  it("with the device's own signed removal", async () => {
    const u = user();
    const mac = await newDevice(`mac-${u}`);
    await publish(u, mac);
    const sig = await mac.sign(revocationMessage(u, mac.deviceId, 1, mac.deviceId));
    expect((await remove(u, "s-mac", mac.deviceId, { by: mac.deviceId, admission: 1, sig })).status).toBe(200);
    expect((await list(u, "s-mac")).status).toBe(401);
    // Signed in again, it is welcome.
    expect((await publish(u, mac, "s-mac-2")).status).toBe(200);
    expect((await list(u, "s-mac-2")).status).toBe(200);
  });

  it("only the internal routes take a sign-in's name", async () => {
    const u = user();
    await publish(u, await newDevice(`mac-${u}`), "s-mac");
    for (const path of ["session", "end-session"]) {
      expect((await send(`/account/devices/${path}`, bearer(u, "s-other"), { sid: "s-mac" })).status).toBe(404);
      expect((await send(`/account-devices/${path}`, bearer(u, "s-other"), { sid: "s-mac" })).status).toBe(404);
    }
    expect((await send("/sessions-ended", bearer(u, "s-other"), { sids: ["s-mac"] })).status).toBe(404);
    // Nor can a caller claim one with a header of its own.
    const forged = await SELF.fetch("https://edge.test/account/devices", { headers: { ...bearer(u), "x-halterio-session": "s-mac" } });
    expect(forged.status).toBe(200);
    expect((await list(u, "s-mac")).status).toBe(200);
  });
});

describe("a device room's connection ids (E-07)", () => {
  it("refuses an id that is in use", async () => {
    const id = `mac-${user()}`;
    const room = env.DEVICE_ROOMS.get(env.DEVICE_ROOMS.idFromName(`d2/${id}`));
    const dial = (query: string) => room.fetch(`https://device/ws?${query}`, { headers: { "x-halterio-auth-user": "owner", upgrade: "websocket" } });
    const host = (await dial("role=host")).webSocket!;
    const heard: ArrayBuffer[] = [];
    host.addEventListener("message", (e) => void heard.push(e.data as ArrayBuffer));
    host.accept();
    const first = await dial("role=client&connId=c1");
    expect(first.status).toBe(101);
    first.webSocket!.accept();
    expect((await dial("role=client&connId=c1")).status).toBe(409);
    expect((await dial("role=client&connId=c2")).status).toBe(101);
    // The first one still works.
    first.webSocket!.send(encodeDeviceFrame({ s: "1", k: "dl" }, new Uint8Array([1])));
    await until(() => heard.length > 0);
  });
});

describe("SessionStore", () => {
  const inStore = <T>(name: string, fn: (store: SessionStore) => T): Promise<T> =>
    runInDurableObject(env.TEST_LOG.get(env.TEST_LOG.idFromName(`sessions-${name}`)), (_i, state) => fn(new SessionStore(state.storage.sql)));

  it("ends a sign-in once, and waits for WorkOS to confirm it", async () => {
    await inStore("end", (store) => {
      store.note("mac", "s1", 1);
      store.note("mac", "s2", 2);
      expect(store.sessionsOf("mac")).toEqual(["s2", "s1"]);
      expect(store.end(["s1", "s1", "not a sid"], 10)).toEqual(["s1"]);
      expect(store.end(["s1"], 11)).toEqual([]);
      expect([store.ended("s1"), store.ended("s2")]).toEqual([true, false]);
      expect(store.sessionsOf("mac")).toEqual(["s2"]);
      expect(store.untold()).toEqual(["s1"]);
      // Unconfirmed, it is never forgotten.
      store.end(["s3"], 10 + 2 * ENDED_RETAIN_MS);
      expect(store.ended("s1")).toBe(true);
      store.told("s1");
      expect(store.untold()).toEqual(["s3"]);
      store.end(["s4"], 10 + 2 * ENDED_RETAIN_MS);
      expect([store.ended("s1"), store.ended("s3")]).toEqual([false, true]);
    });
  });

  it("keeps no name that isn't a sign-in's", async () => {
    await inStore("names", (store) => {
      store.note("mac", RUNNER_SIGN_IN, 1);
      expect(store.all()).toEqual([]);
      expect(store.end([RUNNER_SIGN_IN, "not a name", "s1"], 2)).toEqual(["s1"]);
    });
  });

  it(`keeps the last ${MAX_SESSIONS_PER_DEVICE} sign-ins of a device`, async () => {
    await inStore("cap", (store) => {
      for (let i = 0; i < MAX_SESSIONS_PER_DEVICE + 3; i++) store.note("mac", `s${i}`, i);
      store.note("mac", "bad sid", 99);
      const kept = store.sessionsOf("mac");
      expect(kept).toHaveLength(MAX_SESSIONS_PER_DEVICE);
      expect(kept[0]).toBe(`s${MAX_SESSIONS_PER_DEVICE + 2}`);
    });
  });
});
