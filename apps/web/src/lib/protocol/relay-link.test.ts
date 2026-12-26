import { describe, expect, test } from "bun:test";
import { reconnectDelay, RelayLink, type DeviceStatusAnswer, type RelayLinkStatus } from "./relay-link";
import { engineBehind, FakeClock, fakeSockets, flush } from "./testing";
import { staticTokenSource, TokenError, type TokenSource } from "./token";

const TOKEN = { accessToken: "rig-user@rig-org", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "u", email: "" }, org: { id: "o", name: "" } };

function setup(extra: { tokens?: TokenSource; deviceStatus?: (id: string) => Promise<DeviceStatusAnswer> } = {}) {
  const clock = new FakeClock();
  const sockets = fakeSockets();
  const statuses: RelayLinkStatus[] = [];
  const devices: unknown[] = [];
  const link = new RelayLink({
    deviceId: "dev-1",
    tokens: extra.tokens ?? staticTokenSource(TOKEN),
    createSocket: sockets.create,
    clock,
    random: () => 0.5,
    deviceStatus: extra.deviceStatus,
    onStatus: (s) => statuses.push(s),
    onDevices: (d) => devices.push(d),
  });
  /** Open the newest socket with an engine behind it. */
  const up = async (options: Parameters<typeof engineBehind>[1] = {}) => {
    await flush();
    const socket = sockets.last();
    const engine = engineBehind(socket, options);
    socket.open();
    await flush();
    return { socket, engine };
  };
  return { clock, sockets, statuses, devices, link, up };
}

describe("RelayLink", () => {
  test("dials with role=client, a connId and the token; echoes, probes, then is connected", async () => {
    const { sockets, statuses, link, up, devices } = setup();
    expect(link.status).toBe("idle");
    const call = link.call<{ deviceId: string }>("EngineInfo");
    const { socket, engine } = await up({ harnesses: [{ id: "mock" }], devices: [{ id: "dev-1" }] });
    expect(socket.url).toMatch(/^ws:\/\/edge\/device\/dev-1\/ws\?role=client&connId=[0-9a-f-]{36}&token=rig-user%40rig-org$/);
    expect(socket.binaryType).toBe("arraybuffer");
    expect(socket.sentKinds().slice(0, 2)).toEqual(["echo", "rpc"]);
    expect(socket.sentRpc()[0]).toEqual({ id: 1, method: "ListHarnesses", params: { readinessProbe: true } });
    expect(link.status).toBe("connected");
    expect(link.harnesses).toEqual([{ id: "mock" }]);
    expect(devices).toEqual([[{ id: "dev-1" }]]);
    expect(statuses).toEqual(["connecting", "connected"]);
    const request = engine.calls.find((c) => c.method === "EngineInfo")!;
    socket.rpc({ id: request.id, ok: { deviceId: "dev-1" } });
    expect(await call).toEqual({ deviceId: "dev-1" });
    expect(sockets.all.length).toBe(1);
  });

  test("a fresh connId for every socket", async () => {
    const { clock, sockets, link, up } = setup();
    link.setKeepAlive(true);
    const { socket } = await up();
    socket.relay("host_closed");
    await clock.advance(2_000);
    await up();
    const ids = sockets.all.map((s) => new URL(s.url).searchParams.get("connId"));
    expect(ids.length).toBe(2);
    expect(ids[0]).not.toBe(ids[1]);
  });

  test("pings and echoes every 10 s", async () => {
    const { clock, link, up } = setup();
    link.setKeepAlive(true);
    const { socket } = await up();
    const before = socket.sentKinds().length;
    await clock.advance(10_000);
    expect(socket.sentKinds().slice(before)).toEqual(["text:ping", "echo"]);
    await clock.advance(20_000);
    expect(socket.sentKinds().filter((k) => k === "text:ping").length).toBe(3);
    expect(link.status).toBe("connected");
  });

  test("host_offline on the probe: offline, pending calls fail, and it retries with backoff", async () => {
    const { clock, sockets, link, statuses } = setup();
    const sub = link.subscribe("WatchQueue", { chatId: "c" }, { onItem: () => {} });
    const call = link.call("EngineInfo").catch((e: Error) => e);
    await flush();
    const first = sockets.last();
    first.open();
    first.relay("host_offline", "echo");
    await flush();
    expect(link.status).toBe("offline");
    expect(first.closedByClient).toBe(true);
    // The call waits for one more attempt (the host's sub-second rejoin), 1.5 s later.
    await clock.advance(1_500);
    const second = sockets.last();
    expect(second).not.toBe(first);
    second.open();
    second.relay("host_offline", "rpc");
    const error = (await call) as Error;
    expect(error.message).toContain("host_offline");
    // Then 3 s, 5 s, 10 s … capped at 60 s.
    await clock.advance(3_000);
    expect(sockets.all.length).toBe(3);
    expect(statuses.filter((s) => s === "offline").length).toBe(2);
    sub.close();
  });

  test("the reconnect schedule is 1.5 s, 3 s, then 5 s doubling to 60 s", () => {
    expect([1, 2, 3, 4, 5, 6, 7, 8].map(reconnectDelay)).toEqual([1_500, 3_000, 5_000, 10_000, 20_000, 40_000, 60_000, 60_000]);
  });

  test("host_closed mid-stream fails calls, tells subscriptions and resubscribes after reconnect", async () => {
    const { clock, link, up } = setup();
    const events: string[] = [];
    link.subscribe<number>("WatchQueue", { chatId: "c" }, {
      onOpen: () => events.push("open"),
      onItem: (i) => events.push(`item:${i}`),
      onDown: (e, retry) => events.push(`down:${e.message}:${retry}`),
    });
    const { socket, engine } = await up();
    const watch = engine.calls.find((c) => c.method === "WatchQueue")!;
    socket.rpc({ id: watch.id, item: 1 });
    const pending = link.call("GetChatCheckout", { chatId: "c" }).catch((e: Error) => e);
    await flush();
    socket.relay("host_closed");
    expect(((await pending) as Error).message).toBe("connection closed (host_closed)");
    expect(link.status).toBe("offline");
    expect(events).toEqual(["open", "item:1", "down:connection closed (host_closed):true"]);
    await clock.advance(1_500);
    const next = await up();
    const again = next.engine.calls.find((c) => c.method === "WatchQueue")!;
    expect(again.params).toEqual({ chatId: "c" });
    next.socket.rpc({ id: again.id, item: 2 });
    expect(events.slice(3)).toEqual(["open", "item:2"]);
    expect(link.status).toBe("connected");
  });

  test("a stream that ends on its own is started again after 2 s; a refused one is not", async () => {
    const { clock, link, up } = setup();
    const downs: boolean[] = [];
    link.subscribe("WatchDocMessages", { chatId: "c" }, { onItem: () => {}, onDown: (_e, retry) => downs.push(retry) });
    link.subscribe("WatchNothing", {}, { onItem: () => {}, onDown: (_e, retry) => downs.push(retry) });
    const { socket, engine } = await up();
    const doc = engine.calls.find((c) => c.method === "WatchDocMessages")!;
    const nothing = engine.calls.find((c) => c.method === "WatchNothing")!;
    socket.rpc({ id: doc.id, item: { reset: [] } });
    socket.rpc({ id: doc.id, done: true });
    socket.rpc({ id: nothing.id, err: "unknown method: WatchNothing" });
    expect(downs).toEqual([true, false]);
    await clock.advance(1_999);
    expect(engine.calls.filter((c) => c.method === "WatchDocMessages").length).toBe(1);
    await clock.advance(1);
    expect(engine.calls.filter((c) => c.method === "WatchDocMessages").length).toBe(2);
    await clock.advance(60_000);
    expect(engine.calls.filter((c) => c.method === "WatchNothing").length).toBe(1);
  });

  test("restart cancels and resubscribes at once; close cancels", async () => {
    const { link, up } = setup();
    const sub = link.subscribe("WatchDocMessages", () => ({ chatId: "c", openingTail: true }), { onItem: () => {} });
    const { engine } = await up();
    sub.restart();
    const watches = engine.calls.filter((c) => c.method === "WatchDocMessages");
    expect(watches.length).toBe(2);
    expect(engine.calls.some((c) => c.id === watches[0]!.id && c.cancel === true)).toBe(true);
    sub.close();
    expect(engine.calls.some((c) => c.id === watches[1]!.id && c.cancel === true)).toBe(true);
  });

  test("silence: no bytes for 25 s is 'connection lost'", async () => {
    const { clock, sockets, link } = setup();
    link.setKeepAlive(true);
    await flush();
    const socket = sockets.last();
    engineBehind(socket);
    socket.open();
    await flush();
    expect(link.status).toBe("connected");
    socket.onSend = undefined; // the far side goes quiet
    await clock.advance(30_000);
    expect(link.status).toBe("backoff");
    expect(link.lastError?.message).toBe("connection lost");
  });

  test("echo deadline: pongs still arrive but the host stopped echoing for 20 s", async () => {
    const { clock, sockets, link } = setup();
    link.setKeepAlive(true);
    await flush();
    const socket = sockets.last();
    engineBehind(socket);
    socket.open();
    await flush();
    socket.onSend = (data) => {
      if (data === "ping") socket.text("pong");
    };
    await clock.advance(30_000);
    expect(link.status).toBe("backoff");
    expect(link.lastError?.message).toBe("host echo silent");
  });

  test("canary: echoes arrive but WatchDevices is silent for 45 s, so the streams are dead", async () => {
    const { clock, link, up, sockets } = setup();
    const events: string[] = [];
    link.subscribe("WatchQueue", { chatId: "c" }, { onOpen: () => events.push("open"), onItem: () => {}, onDown: () => events.push("down") });
    await up();
    await clock.advance(40_000);
    expect(link.status).toBe("connected");
    await clock.advance(10_000);
    expect(link.status).toBe("backoff");
    expect(link.lastError?.message).toContain("streams stalled");
    await clock.advance(1_500);
    await up();
    expect(events).toEqual(["open", "down", "open"]);
    expect(sockets.all.length).toBe(2);
  });

  test("a canary that keeps delivering keeps the link up", async () => {
    const { clock, link, up } = setup();
    link.setKeepAlive(true);
    const { socket } = await up();
    const canary = socket.sentRpc().find((c) => c.method === "WatchDevices")!;
    for (let i = 0; i < 8; i++) {
      await clock.advance(15_000);
      socket.rpc({ id: canary.id, item: [] });
    }
    expect(link.status).toBe("connected");
  });

  test("a socket refused before it opened asks the device status: never hosted reads offline", async () => {
    const asked: string[] = [];
    let invalidated = 0;
    const tokens = { ...staticTokenSource(TOKEN), invalidate: () => void invalidated++ };
    const { sockets, link } = setup({
      tokens,
      deviceStatus: async (id) => {
        asked.push(id);
        return "forbidden";
      },
    });
    const call = link.call("EngineInfo", undefined).catch((e: Error) => e);
    await flush();
    sockets.last().fail();
    await flush();
    expect(asked).toEqual(["dev-1"]);
    expect(invalidated).toBe(1);
    expect(link.status).toBe("offline");
    void call;
  });

  test("a refused socket with no status answer backs off; calls fail fast inside the floor", async () => {
    const { clock, sockets, link } = setup();
    const first = link.call("EngineInfo").catch((e: Error) => e);
    await flush();
    sockets.last().fail();
    await flush();
    expect(link.status).toBe("backoff");
    await clock.advance(1_500);
    sockets.last().fail();
    expect(((await first) as Error).message).toContain("unreachable");
    const fast = (await link.call("EngineInfo").catch((e: Error) => e)) as Error;
    expect(fast.message).toContain("peer dev-1: unreachable");
    expect(sockets.all.length).toBe(2);
  });

  test("a token failure backs off and signed out tells the listener", async () => {
    let signedOut = 0;
    const clock = new FakeClock();
    const link = new RelayLink({
      deviceId: "d",
      tokens: { get: () => Promise.reject(new TokenError("signedOut", "Sign in first.")), peek: () => undefined, invalidate: () => {} },
      createSocket: fakeSockets().create,
      clock,
      onSignedOut: () => signedOut++,
    });
    const call = link.call("EngineInfo").catch((e: Error) => e);
    await clock.advance(2_000);
    expect(((await call) as Error).message).toContain("signed_out");
    expect(signedOut).toBeGreaterThan(0);
    expect(link.status).toBe("backoff");
    link.dispose();
  });

  test("nudge redials an offline link at once", async () => {
    const { sockets, link, up } = setup();
    link.setKeepAlive(true);
    const { socket } = await up();
    socket.relay("host_closed");
    expect(link.status).toBe("offline");
    link.nudge();
    await up();
    expect(link.status).toBe("connected");
    expect(sockets.all.length).toBe(2);
  });

  test("an unused link closes after a minute and dials again on demand", async () => {
    const { clock, sockets, link, up } = setup();
    const call = link.call("EngineInfo");
    const { socket, engine } = await up();
    socket.rpc({ id: engine.calls[0]!.id, ok: 1 });
    await call;
    const canary = socket.sentRpc().find((c) => c.method === "WatchDevices")!;
    for (let i = 0; i < 8 && link.status === "connected"; i++) {
      await clock.advance(10_000);
      socket.rpc({ id: canary.id, item: [] });
    }
    expect(link.status).toBe("idle");
    expect(socket.closedByClient).toBe(true);
    const again = link.call("EngineInfo");
    const next = await up();
    next.socket.rpc({ id: next.engine.calls[0]!.id, ok: 2 });
    expect(await again).toBe(2);
    expect(sockets.all.length).toBe(2);
  });

  test("dispose fails waiters and closes the socket", async () => {
    const { link, up } = setup();
    link.setKeepAlive(true);
    const { socket } = await up();
    const call = link.call("Slow").catch((e: Error) => e);
    await flush();
    link.dispose();
    expect(socket.closedByClient).toBe(true);
    expect(((await call) as Error).message).toContain("connection closed");
    expect(link.status).toBe("idle");
    expect(((await link.call("X").catch((e: Error) => e)) as Error).message).toContain("disposed");
  });
});

