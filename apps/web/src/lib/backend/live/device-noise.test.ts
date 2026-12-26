// The live backend as a device (docs/design/one-connection-model.md §7): it publishes
// this browser to the account directory, reaches a computer that advertises
// `relay-noise-v1` over Direct Link with that computer's key, and revokes itself at
// sign-out. relay-link-dl.test.ts covers the link itself.

import { describe, expect, test } from "bun:test";
import { b64url, InsecureBrowserError } from "../../protocol/device-key";
import { fixedDeviceKeys, scalarDhKey } from "../../protocol/device-key.fixed";
import { decodeFrame, KIND_DL, KIND_RPC } from "../../protocol/frame";
import { dlEngineBehind } from "../../protocol/testing";
import { staticTokenSource } from "../../protocol/token";
import { connectionNotice, INSECURE_BROWSER_NOTICE } from "../backend";
import { createLiveBackend } from "./index";
import { CAPS, chat, device, FakeEdge, HARNESSES, memoryStorage, space, T0 } from "./regressions/helpers";

const hostKey = scalarDhKey(crypto.getRandomValues(new Uint8Array(32)));
const TOKEN = { accessToken: "user@org", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "user", email: "u@example.com" }, org: { id: "org", name: "Org" } };

function directoryFetch() {
  const calls: { method: string; url: string; body?: unknown }[] = [];
  const devices: Record<string, unknown>[] = [{ deviceId: "mac", kind: "computer", name: "Studio", publicKey: b64url(hostKey.publicKey) }];
  const fetch = (async (url: string, init: RequestInit = {}) => {
    const method = init.method ?? "GET";
    const body = init.body ? JSON.parse(String(init.body)) : undefined;
    calls.push({ method, url, body });
    if (url.startsWith("http://edge/account/devices?device=") && method === "GET") return Response.json({ userId: "user", devices });
    if (url === "http://edge/account/devices" && method === "POST") {
      devices.push(body);
      return Response.json({ device: body, changed: true });
    }
    if (/\/account\/devices\/[^/]+\/revoke$/.test(url)) return Response.json({ changed: true });
    if (url === "http://edge/ticket") return Response.json({ ticket: "t1.0123.abcd", expiresAt: 1 });
    return new Response("{}", { status: 404 });
  }) as unknown as typeof globalThis.fetch;
  return { calls, fetch };
}

function edgeWithNoiseMac(): FakeEdge {
  const edge = new FakeEdge();
  edge.rows = [device("mac", "Studio", { capabilities: [...CAPS, "relay-noise-v1"] }), space("sp1", "mac", "/work/app"), chat("c1", "mac", { spaceId: "sp1" })];
  edge.presence = { mac: T0 - 1_000 };
  edge.engine("mac");
  return edge;
}

describe("the web app as a device", () => {
  test("publishes itself, dials a relay-noise-v1 computer over Direct Link with tickets, and revokes itself at sign-out", async () => {
    const edge = edgeWithNoiseMac();
    const dir = directoryFetch();
    const keys = fixedDeviceKeys();
    const engines: ReturnType<typeof dlEngineBehind>[] = [];
    const backend = createLiveBackend({
      tokens: staticTokenSource(TOKEN),
      createSocket: (url) => {
        const socket = edge.create(url);
        if (url.includes("/device/mac/ws")) engines.push(dlEngineBehind(socket, hostKey, { harnesses: HARNESSES }));
        return socket;
      },
      clock: edge.clock,
      storage: memoryStorage(),
      isOnline: () => true,
      deviceStatus: async () => "connected",
      fetch: dir.fetch,
      device: keys,
      tickets: (await import("../../protocol/ticket")).createTicketSource({ via: "direct", fetch: dir.fetch, clock: edge.clock }),
    });
    backend.start();
    await edge.run(100);

    const me = await keys.load("u1");
    const published = dir.calls.find((c) => c.method === "POST" && c.url === "http://edge/account/devices");
    expect(published?.body).toMatchObject({ deviceId: me.deviceId, kind: "browser", platform: "web" });
    expect(edge.registryFrames.find((f) => f.t === "hello")).toMatchObject({ watch: ["devices"] });
    expect(edge.sockets.every((s) => !s.url.includes("token="))).toBe(true);

    const pr = backend.getPullRequest("mac", "https://github.com/acme/app/pull/1");
    for (let i = 0; i < 10 && !engines.some((e) => e.calls.length > 0); i++) await edge.run(50);
    const engine = engines.find((e) => e.calls.some((c) => c.method === "GetChangeRequest"))!;
    expect(engine.clientKey()).toEqual(me.noise.publicKey);
    const call = engine.calls.find((c) => c.method === "GetChangeRequest")!;
    engine.reply({ id: call.id, ok: { url: "https://github.com/acme/app/pull/1", title: "Fix" } });
    expect(await pr).toMatchObject({ title: "Fix" });

    const macSockets = edge.deviceSockets("mac");
    const kinds = macSockets.flatMap((s) => s.sent.filter((d): d is Uint8Array => typeof d !== "string").map((d) => decodeFrame(d).header.k));
    expect(kinds).toContain(KIND_DL);
    expect(kinds).not.toContain(KIND_RPC);

    await backend.signOut();
    expect(dir.calls.some((c) => c.method === "POST" && c.url === `http://edge/account/devices/${me.deviceId}/revoke`)).toBe(true);
    expect(keys.forgotten).toBe(1);
    backend.dispose();
  });

  test("a browser without WebCrypto X25519 says it can’t connect securely", async () => {
    const edge = edgeWithNoiseMac();
    const backend = createLiveBackend({
      tokens: staticTokenSource(TOKEN),
      createSocket: edge.create,
      clock: edge.clock,
      storage: memoryStorage(),
      isOnline: () => true,
      fetch: directoryFetch().fetch,
      device: { load: () => Promise.reject(new InsecureBrowserError("X25519: NotSupportedError")), forget: async () => {} },
    });
    backend.start();
    await edge.run(100);
    expect(backend.connection.get().insecureBrowser).toBe(true);
    expect(connectionNotice(backend.connection.get())).toBe(INSECURE_BROWSER_NOTICE);
    expect(INSECURE_BROWSER_NOTICE.startsWith("This browser can’t connect securely")).toBe(true);
    // Nothing plaintext goes to the computer that takes only Direct Link.
    const error = await backend.getPullRequest("mac", "https://github.com/acme/app/pull/1").catch((e: Error) => e);
    await edge.run(5_000);
    const kinds = edge.deviceSockets("mac").flatMap((s) => s.sent.filter((d): d is Uint8Array => typeof d !== "string").map((d) => decodeFrame(d).header.k));
    expect(kinds).not.toContain(KIND_RPC);
    expect(String(error)).toContain("can’t connect securely");
    backend.dispose();
  });
});

describe("Direct Link is pinned per computer (WB-1)", () => {
  test("a computer once seen with relay-noise-v1 is never dialled plaintext when a later row drops it", async () => {
    const storage = memoryStorage();
    const keys = fixedDeviceKeys();
    const dial = async (edge: FakeEdge) => {
      const engines: ReturnType<typeof dlEngineBehind>[] = [];
      const backend = createLiveBackend({
        tokens: staticTokenSource(TOKEN),
        createSocket: (url) => {
          const socket = edge.create(url);
          if (url.includes("/device/mac/ws")) engines.push(dlEngineBehind(socket, hostKey, { harnesses: HARNESSES }));
          return socket;
        },
        clock: edge.clock,
        storage,
        isOnline: () => true,
        deviceStatus: async () => "connected",
        fetch: directoryFetch().fetch,
        device: keys,
      });
      backend.start();
      await edge.run(100);
      void backend.getPullRequest("mac", "https://github.com/acme/app/pull/1").catch(() => undefined);
      for (let i = 0; i < 10 && !engines.some((e) => e.calls.length > 0); i++) await edge.run(50);
      const kinds = edge.deviceSockets("mac").flatMap((s) => s.sent.filter((d): d is Uint8Array => typeof d !== "string").map((d) => decodeFrame(d).header.k));
      backend.dispose();
      return kinds;
    };
    // Seen speaking Direct Link once.
    expect(await dial(edgeWithNoiseMac())).toContain(KIND_DL);
    // Then the edge serves its row without the capability: still Direct Link, nothing plaintext.
    const stripped = new FakeEdge();
    stripped.rows = [device("mac", "Studio", { capabilities: CAPS }), space("sp1", "mac", "/work/app"), chat("c1", "mac", { spaceId: "sp1" })];
    stripped.presence = { mac: T0 - 1_000 };
    stripped.engine("mac");
    const kinds = await dial(stripped);
    expect(kinds).toContain(KIND_DL);
    expect(kinds).not.toContain(KIND_RPC);
  });
});

describe("the device key outlives the session, not Sign out", () => {
  /** The app server in cookie mode: a session for `user`, the edge behind `/api/edge`, and a switch that ends it. */
  function appServer() {
    const state = { ended: false, expired: false };
    const calls: { method: string; url: string }[] = [];
    const devices: Record<string, unknown>[] = [{ deviceId: "mac", kind: "computer", name: "Studio", publicKey: b64url(hostKey.publicKey) }];
    const fetch = (async (url: string, init: RequestInit = {}) => {
      const method = init.method ?? "GET";
      calls.push({ method, url });
      if (url === "/api/session") {
        if (state.expired) return Response.json({ signedIn: false, signInAvailable: true, expired: true });
        return Response.json({ signedIn: true, user: TOKEN.user, org: TOKEN.org });
      }
      if (state.ended) return Response.json({ error: "signed_out" }, { status: 401 });
      if (url === "/auth/sign-out") return Response.json({});
      if (url === "/api/token") return Response.json({ ...TOKEN, expiresAt: edgeClockNow() + 120_000 });
      if (url.startsWith("/api/edge/account/devices?device=") && method === "GET") return Response.json({ userId: "user", devices });
      if (url === "/api/edge/account/devices" && method === "POST") {
        const body = JSON.parse(String(init.body));
        devices.push(body);
        return Response.json({ device: body, changed: true });
      }
      return new Response("{}", { status: 404 });
    }) as unknown as typeof globalThis.fetch;
    let edgeClockNow = () => T0;
    return { state, calls, fetch, useClock: (now: () => number) => (edgeClockNow = now) };
  }

  test("a 401 from the app server signs out but keeps this browser’s key and its entry", async () => {
    const edge = edgeWithNoiseMac();
    const server = appServer();
    server.useClock(() => edge.clock.now());
    const keys = fixedDeviceKeys();
    const backend = createLiveBackend({ createSocket: edge.create, clock: edge.clock, storage: memoryStorage(), isOnline: () => true, fetch: server.fetch, device: keys });
    backend.start();
    await edge.run(100);
    const me = await keys.load("user");
    expect(server.calls.some((c) => c.method === "POST" && c.url === "/api/edge/account/devices")).toBe(true);
    expect(backend.auth.get().status).toBe("signedIn");

    server.state.ended = true;
    // The token runs out; its refresh gets the 401.
    await edge.run(200_000);
    expect(backend.auth.get().status).toBe("signedOut");
    await edge.run(500);
    expect(server.calls.some((c) => c.url.endsWith("/revoke"))).toBe(false);
    expect(keys.forgotten).toBe(0);
    backend.dispose();

    // Signed in again: the same device, already listed, so nothing new to approve.
    server.state.ended = false;
    const posts = server.calls.filter((c) => c.method === "POST" && c.url === "/api/edge/account/devices").length;
    const again = createLiveBackend({ createSocket: edge.create, clock: edge.clock, storage: memoryStorage(), isOnline: () => true, fetch: server.fetch, device: keys });
    again.start();
    await edge.run(100);
    expect(again.auth.get().status).toBe("signedIn");
    expect((await keys.load("user")).deviceId).toBe(me.deviceId);
    expect(server.calls.filter((c) => c.method === "POST" && c.url === "/api/edge/account/devices").length).toBe(posts);
    again.dispose();
  });

  test("a session that expired while no page was open keeps the key", async () => {
    const edge = edgeWithNoiseMac();
    const server = appServer();
    server.state.expired = true;
    const keys = fixedDeviceKeys();
    const backend = createLiveBackend({ createSocket: edge.create, clock: edge.clock, storage: memoryStorage(), isOnline: () => true, fetch: server.fetch, device: keys });
    backend.start();
    await edge.run(100);
    expect(backend.auth.get()).toMatchObject({ status: "signedOut", message: "Your session ended. Sign in again." });
    expect(keys.forgotten).toBe(0);
    backend.dispose();
  });

  test("Sign out revokes this browser and deletes its key", async () => {
    const edge = edgeWithNoiseMac();
    const server = appServer();
    server.useClock(() => edge.clock.now());
    const keys = fixedDeviceKeys();
    const backend = createLiveBackend({ createSocket: edge.create, clock: edge.clock, storage: memoryStorage(), isOnline: () => true, fetch: server.fetch, device: keys });
    backend.start();
    await edge.run(100);
    const me = await keys.load("user");
    await backend.signOut();
    expect(server.calls.some((c) => c.method === "POST" && c.url === `/api/edge/account/devices/${me.deviceId}/revoke`)).toBe(true);
    expect(keys.forgotten).toBe(1);
    backend.dispose();
  });
});
