// RelayLink over Direct Link through the relay (`dl` frames): the handshake with the
// computer's key from the directory, sealed RPC, link.rs's keepalive, and the ways a
// computer turns the browser down. The engine side is noise.ts's test responder, which
// noise.test.ts holds to the Rust host's transcript.

import { describe, expect, test } from "bun:test";
import { scalarDhKey, nobleEphemeral } from "./device-key.fixed";
import { decodeFrame, KIND_DL, KIND_RPC } from "./frame";
import { RelayLink, SECURE_REFUSED, SECURE_REVOKED, type SecureRoute } from "./relay-link";
import { dlEngineBehind, FakeClock, fakeSockets, flush } from "./testing";
import { createTicketSource } from "./ticket";
import { staticTokenSource } from "./token";

const TOKEN = { accessToken: "rig-user@rig-org", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "u", email: "" }, org: { id: "o", name: "" } };
const host = scalarDhKey(crypto.getRandomValues(new Uint8Array(32)));
const browser = scalarDhKey(crypto.getRandomValues(new Uint8Array(32)));

function setup(route: () => SecureRoute = () => ({ kind: "noise", key: browser, hostKey: host.publicKey, ephemeral: nobleEphemeral })) {
  const clock = new FakeClock();
  const sockets = fakeSockets();
  const refused: string[] = [];
  const link = new RelayLink({
    deviceId: "mac",
    tokens: staticTokenSource(TOKEN),
    createSocket: sockets.create,
    clock,
    random: () => 0.5,
    secure: async () => route(),
    onSecureRefused: (_id, why) => refused.push(why),
  });
  const up = async (options: Parameters<typeof dlEngineBehind>[2] = {}) => {
    await flush();
    const socket = sockets.last();
    const engine = dlEngineBehind(socket, host, options);
    socket.open();
    await settle();
    return { socket, engine };
  };
  return { clock, sockets, link, up, refused };
}

const settle = async () => {
  for (let i = 0; i < 30; i++) await flush();
};

describe("RelayLink over Direct Link", () => {
  test("handshakes with the computer's key, then carries every call sealed; nothing goes plaintext", async () => {
    const { link, up } = setup();
    const call = link.call<{ deviceId: string }>("EngineInfo");
    const { socket, engine } = await up({ harnesses: [{ id: "mock" }] });
    await settle();
    expect(link.status).toBe("connected");
    expect(link.secured).toBe(true);
    expect(engine.clientKey()).toEqual(browser.publicKey);
    // The first transport message is the keepalive (the host starts the session on it).
    expect(engine.opened[0]).toBe('{"remote":"echo"}');
    expect(link.harnesses).toEqual([{ id: "mock" }]);
    const request = engine.calls.find((c) => c.method === "EngineInfo")!;
    engine.reply({ id: request.id, ok: { deviceId: "mac" } });
    expect(await call).toEqual({ deviceId: "mac" });
    const kinds = socket.sent.filter((d): d is Uint8Array => typeof d !== "string").map((d) => decodeFrame(d).header.k);
    expect(kinds).not.toContain(KIND_RPC);
    expect(kinds.filter((k) => k === KIND_DL).length).toBeGreaterThan(3);
  });

  test("takes no plaintext reply from a computer it reached over Direct Link", async () => {
    const { link, up } = setup();
    const call = link.call("EngineInfo", {}, { timeoutMs: 5_000 });
    const { engine } = await up();
    await settle();
    const request = engine.calls.find((c) => c.method === "EngineInfo")!;
    engine.plaintext({ id: request.id, ok: { forged: true } });
    await settle();
    engine.reply({ id: request.id, ok: { real: true } });
    expect(await call).toEqual({ real: true });
  });

  test("sends link.rs's sealed echo every 10 s, so the computer's 25 s lease holds", async () => {
    const { clock, link, up } = setup();
    link.setKeepAlive(true);
    const { engine } = await up();
    await settle();
    const echoes = () => engine.opened.filter((e) => e === '{"remote":"echo"}').length;
    const before = echoes();
    await clock.advance(30_000);
    await settle();
    expect(echoes()).toBeGreaterThanOrEqual(before + 3);
    expect(link.status).toBe("connected");
  });

  test("a computer that doesn't list this browser closes the handshake: refused, and the directory is read again", async () => {
    const { link, up, refused } = setup();
    link.setKeepAlive(true);
    await up({ accept: () => false });
    await settle();
    expect(link.status).toBe("backoff");
    expect(link.lastError?.message).toContain(SECURE_REFUSED);
    expect(refused).toEqual([SECURE_REFUSED]);
  });

  test("a host without the key the directory lists can't read message one, and the link never connects", async () => {
    const impostor = scalarDhKey(crypto.getRandomValues(new Uint8Array(32)));
    const { link, sockets } = setup();
    link.setKeepAlive(true);
    await flush();
    const socket = sockets.last();
    const engine = dlEngineBehind(socket, impostor);
    socket.open();
    await settle();
    expect(link.status).toBe("backoff");
    expect(engine.ready()).toBe(false);
    expect(String(link.lastError?.message)).toContain(SECURE_REFUSED);
  });

  test("`revoked` from the computer ends the link and says so", async () => {
    const { link, up, refused } = setup();
    link.setKeepAlive(true);
    const { engine } = await up();
    await settle();
    expect(link.status).toBe("connected");
    engine.revoke();
    await settle();
    expect(link.status).toBe("backoff");
    expect(link.lastError?.message).toContain(SECURE_REVOKED);
    expect(refused).toEqual([SECURE_REVOKED]);
  });

  test("a refused route never dials", async () => {
    const { link, sockets, clock } = setup(() => ({ kind: "refuse", reason: "insecure_browser: no X25519" }));
    const pending = link.call("EngineInfo").catch((e: Error) => e);
    await clock.advance(10_000);
    const error = await pending;
    expect(sockets.all.length).toBe(0);
    expect(String(error)).toContain("insecure_browser");
  });

  test("dials with a single-use ticket, not the token", async () => {
    const clock = new FakeClock();
    const sockets = fakeSockets();
    const asked: unknown[] = [];
    const tickets = createTicketSource({
      via: "direct",
      clock,
      fetch: (async (url: string, init: RequestInit) => {
        asked.push({ url, body: JSON.parse(String(init.body)), auth: (init.headers as Record<string, string>).authorization });
        return new Response(JSON.stringify({ ticket: "t1.abc.def", expiresAt: 1 }), { status: 200 });
      }) as unknown as typeof fetch,
    });
    const link = new RelayLink({ deviceId: "mac", tokens: staticTokenSource(TOKEN), createSocket: sockets.create, clock, tickets });
    link.setKeepAlive(true);
    await settle();
    expect(sockets.last().url).toMatch(/^ws:\/\/edge\/device\/mac\/ws\?role=client&connId=[0-9a-f-]{36}&ticket=t1\.abc\.def$/);
    expect(sockets.last().url).not.toContain("token=");
    expect(asked).toEqual([{ url: "http://edge/ticket", body: { path: "/device/mac/ws" }, auth: "Bearer rig-user@rig-org" }]);
    link.dispose();
  });

  test("an edge without tickets (404) gets the token, as before", async () => {
    const clock = new FakeClock();
    const sockets = fakeSockets();
    const tickets = createTicketSource({ via: "proxy", clock, fetch: (async () => new Response("{}", { status: 404 })) as unknown as typeof fetch });
    const link = new RelayLink({ deviceId: "mac", tokens: staticTokenSource(TOKEN), createSocket: sockets.create, clock, tickets });
    link.setKeepAlive(true);
    await settle();
    expect(sockets.last().url).toContain("&token=rig-user%40rig-org");
    link.dispose();
  });
});
