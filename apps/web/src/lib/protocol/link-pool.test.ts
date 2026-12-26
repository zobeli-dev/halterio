import { describe, expect, test } from "bun:test";
import { chooseHome, LinkPool } from "./link-pool";
import { engineBehind, FakeClock, fakeSockets, flush } from "./testing";
import { staticTokenSource } from "./token";

const TOKEN = { accessToken: "t", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "u", email: "" }, org: { id: "o", name: "" } };

describe("chooseHome", () => {
  const now = 1_000_000;
  test("no candidates: none", () => {
    expect(chooseHome({ candidates: [], now })).toEqual({ deviceId: null, choices: [], pinned: false });
  });

  test("online before unknown, then the most recently seen", () => {
    const choice = chooseHome({
      candidates: [
        { deviceId: "old", presence: "online", lastSeenAt: 10 },
        { deviceId: "maybe", presence: "unknown", lastSeenAt: 999 },
        { deviceId: "new", presence: "online", lastSeenAt: 20 },
      ],
      now,
    });
    expect(choice.choices).toEqual(["new", "old", "maybe"]);
    expect(choice.deviceId).toBe("new");
  });

  test("the person's pick wins while it is a candidate, and is ignored when it is not", () => {
    const candidates = [{ deviceId: "a", presence: "online" as const, lastSeenAt: 2 }, { deviceId: "b", presence: "online" as const, lastSeenAt: 1 }];
    expect(chooseHome({ candidates, pinned: "b", now })).toMatchObject({ deviceId: "b", pinned: true });
    expect(chooseHome({ candidates, pinned: "gone", now })).toMatchObject({ deviceId: "a", pinned: false });
  });

  test("the current home is kept while it is healthy, even when another is fresher", () => {
    const candidates = [{ deviceId: "a", presence: "online" as const, lastSeenAt: 2 }, { deviceId: "b", presence: "online" as const, lastSeenAt: 1 }];
    expect(chooseHome({ candidates, current: "b", now }).deviceId).toBe("b");
    expect(chooseHome({ candidates, current: "b", penalized: new Map([["b", now + 1]]), now }).deviceId).toBe("a");
    expect(chooseHome({ candidates, current: "b", penalized: new Map([["b", now - 1]]), now }).deviceId).toBe("b");
  });

  test("when every candidate is failing it keeps trying the one whose penalty ends first", () => {
    const candidates = [{ deviceId: "a", presence: "online" as const }, { deviceId: "b", presence: "online" as const }];
    expect(chooseHome({ candidates, penalized: new Map([["a", now + 50], ["b", now + 10]]), now }).deviceId).toBe("b");
  });
});

describe("LinkPool", () => {
  test("one link per device, nothing dialed until used, statuses for dialed devices", async () => {
    const sockets = fakeSockets();
    const events: string[] = [];
    const pool = new LinkPool({ tokens: staticTokenSource(TOKEN), createSocket: sockets.create, clock: new FakeClock(), onStatus: (id, s) => events.push(`${id}:${s}`) });
    const a = pool.get("a");
    expect(pool.get("a")).toBe(a);
    pool.get("b");
    expect(sockets.all.length).toBe(0);
    expect(pool.statuses().size).toBe(0);
    a.setKeepAlive(true);
    await flush();
    engineBehind(sockets.last());
    sockets.last().open();
    await flush();
    expect([...pool.statuses()]).toEqual([["a", "connected"]]);
    expect(pool.status("b")).toBe("idle");
    expect(events).toEqual(["a:connecting", "a:connected"]);
    pool.dispose();
    expect(sockets.last().closedByClient).toBe(true);
    expect(events).toEqual(["a:connecting", "a:connected"]); // silent after dispose
  });
});
