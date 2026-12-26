import { describe, expect, test } from "bun:test";
import { Hlc, HLC_PATTERN } from "./hlc";
import { mergeOp, newestClock, RegistryReplica, type RegistryRow } from "./registry-replica";
import { RegistrySocket, type RegistrySocketStatus } from "./registry-socket";
import { FakeClock, fakeSockets, flush } from "./testing";
import { staticTokenSource } from "./token";

const TOKEN = { accessToken: "rig-user@rig-org", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "u", email: "" }, org: { id: "rig-org", name: "" } };
const clockAt = (ms: number, n = 0, who = "host") => `${String(ms).padStart(13, "0")}-${String(n).padStart(6, "0")}-${who}`;
const chat = (id: string, fields: Record<string, unknown> = {}, seq = 1, at = 1000): RegistryRow => ({
  kind: "chats",
  id,
  seq,
  deleted: false,
  fields: { id, deviceId: "d1", ...fields } as RegistryRow["fields"],
  clocks: Object.fromEntries(Object.keys({ id, deviceId: "d1", ...fields }).map((k) => [k, clockAt(at)])),
});

describe("Hlc", () => {
  test("pads, counts within a millisecond and never goes back", () => {
    const hlc = new Hlc("web-3fa9c21d-7b02");
    const a = hlc.next(1_762_850_000_000);
    const b = hlc.next(1_762_850_000_000);
    const c = hlc.next(1_762_849_999_000);
    expect(a).toBe("1762850000000-000000-web-3fa9c21d-7b02");
    expect(b).toBe("1762850000000-000001-web-3fa9c21d-7b02");
    expect(c).toBe("1762850000000-000002-web-3fa9c21d-7b02");
    expect(HLC_PATTERN.test(a)).toBe(true);
    expect(a < b && b < c).toBe(true);
  });

  test("observe: a browser clock behind the host still mints a newer clock", () => {
    const hlc = new Hlc("web-1");
    hlc.observe(clockAt(5_000, 7));
    const next = hlc.next(1_000);
    expect(next > clockAt(5_000, 7)).toBe(true);
    expect(next.startsWith("0000000005000-000008-")).toBe(true);
  });
});

describe("mergeOp (the room's rules)", () => {
  test("a field applies only with a strictly newer clock; null deletes the field", () => {
    const row = chat("c", { title: "A" }, 1, 1000);
    expect(mergeOp(row, { kind: "chats", id: "c", op: "update", set: { title: "B" }, hlc: clockAt(1000) })).toBe(row);
    const newer = mergeOp(row, { kind: "chats", id: "c", op: "update", set: { title: null, archived: true }, hlc: clockAt(2000, 0, "web") })!;
    expect(newer.fields.title).toBeUndefined();
    expect(newer.fields.archived).toBe(true);
    expect(newer.clocks.title).toBe(clockAt(2000, 0, "web"));
    expect(row.fields.title).toBe("A"); // immutable
  });

  test("update never creates or revives; upsert creates and revives only past the delete clock", () => {
    const update = { kind: "chats", id: "c", op: "update" as const, set: { archived: true }, hlc: clockAt(2000) };
    expect(mergeOp(undefined, update)).toBeUndefined();
    const tomb: RegistryRow = { kind: "chats", id: "c", seq: 3, deleted: true, delHlc: clockAt(3000), fields: {}, clocks: {} };
    expect(mergeOp(tomb, update)).toBe(tomb);
    expect(mergeOp(tomb, { ...update, op: "upsert" })).toBe(tomb);
    const revived = mergeOp(tomb, { ...update, op: "upsert", hlc: clockAt(4000) })!;
    expect(revived.deleted).toBe(false);
    expect(revived.fields).toEqual({ archived: true });
    expect(mergeOp(undefined, { ...update, op: "upsert" })!.fields).toEqual({ archived: true });
  });

  test("delete needs a clock newer than everything on the row", () => {
    const row = chat("c", {}, 1, 5000);
    expect(mergeOp(row, { kind: "chats", id: "c", op: "delete", hlc: clockAt(4000) })).toBe(row);
    const gone = mergeOp(row, { kind: "chats", id: "c", op: "delete", hlc: clockAt(6000) })!;
    expect(gone.deleted).toBe(true);
    expect(gone.fields).toEqual({});
    expect(newestClock(gone)).toBe(clockAt(6000));
  });
});

describe("RegistryReplica", () => {
  test("a full state replaces the table, an incremental one upserts, tombstones are kept but hidden", () => {
    const r = new RegistryReplica("web-1-aaaa");
    r.applyState({ t: "state", seq: 5, full: true, rows: [chat("a"), chat("b")], presence: { d1: 100 } }, 1000);
    expect(r.cursor).toBe(5);
    expect(r.list("chats").map((x) => x.id).sort()).toEqual(["a", "b"]);
    r.applyState({ t: "state", seq: 7, full: false, rows: [{ kind: "chats", id: "a", seq: 7, deleted: true, delHlc: clockAt(9000), fields: {}, clocks: {} }] }, 2000);
    expect(r.list("chats").map((x) => x.id)).toEqual(["b"]);
    expect(r.get("chats", "a")).toBeUndefined();
    expect(r.isDeleted("chats", "a")).toBe(true);
    expect(r.rowCount).toBe(2);
    r.applyState({ t: "state", seq: 2, full: true, rows: [chat("z")] }, 3000);
    expect(r.list("chats").map((x) => x.id)).toEqual(["z"]);
    expect(r.cursor).toBe(2);
    // Never re-seeds: nothing is queued to push after a full resync.
    expect(r.takeUnsent()).toEqual([]);
    // Presence already seen survives a state with an empty map.
    expect(r.presence.get("d1")).toBe(100);
  });

  test("rows frames advance the cursor by one and report a gap without advancing", () => {
    const r = new RegistryReplica("w");
    r.applyState({ t: "state", seq: 5, full: true, rows: [] }, 0);
    expect(r.applyRows({ t: "rows", seq: 6, rows: [chat("a", {}, 6)] })).toEqual({ gap: false });
    expect(r.cursor).toBe(6);
    expect(r.applyRows({ t: "rows", seq: 6, rows: [chat("a", { title: "x" }, 6)] })).toEqual({ gap: false });
    expect(r.applyRows({ t: "rows", seq: 9, rows: [chat("b", {}, 9)] })).toEqual({ gap: true });
    expect(r.cursor).toBe(6);
    expect(r.get("chats", "b")).toBeDefined(); // rows always apply
  });

  test("presence keeps the max and a live beat counts by the local clock too", () => {
    const r = new RegistryReplica("w");
    r.notePresence("d", 500, 9_000, false);
    expect(r.presence.get("d")).toBe(500);
    r.notePresence("d", 400, 9_000, false);
    expect(r.presence.get("d")).toBe(500);
    r.notePresence("d", 600, 9_000); // the host's clock runs behind
    expect(r.presence.get("d")).toBe(9_000);
    r.notePresence("", 1, 1);
    expect(r.presence.size).toBe(1);
  });

  test("markChatSeen: an update with a clock that beats the row, overlaid until acked", () => {
    const r = new RegistryReplica("web-1-aaaa");
    const row = chat("c", { lastMessageAt: 50, lastSeenAt: 10 }, 1, 9_999_999_999_999);
    r.applyState({ t: "state", seq: 1, full: true, rows: [row] }, 0);
    expect(r.markChatSeen("missing", 60, 100)).toBeUndefined();
    expect(r.markChatSeen("c", 10, 100)).toBeUndefined();
    const batch = r.markChatSeen("c", 60, 100)!;
    expect(batch.ops).toHaveLength(1);
    const op = batch.ops[0]!;
    expect(op).toMatchObject({ kind: "chats", id: "c", op: "update", set: { lastSeenAt: 60 } });
    expect(op.hlc > clockAt(9_999_999_999_999)).toBe(true); // the browser's clock is far behind
    expect(HLC_PATTERN.test(op.hlc)).toBe(true);
    expect(batch.batch.startsWith("b-")).toBe(true);
    expect(r.get("chats", "c")!.fields.lastSeenAt).toBe(60); // optimistic
    expect(r.takeUnsent()).toEqual([batch]);
    expect(r.takeUnsent()).toEqual([]);
    r.resetInFlight();
    expect(r.takeUnsent()).toEqual([batch]);
    expect(r.ack(batch.batch)).toBe(true);
    expect(r.get("chats", "c")!.fields.lastSeenAt).toBe(10); // the room's rows are the truth again
    expect(r.ack(batch.batch)).toBe(false);
  });

  test("setChatArchived skips a missing row and a no-op; a refused batch is dropped", () => {
    const r = new RegistryReplica("w");
    r.applyState({ t: "state", seq: 1, full: true, rows: [chat("c")] }, 0);
    expect(r.setChatArchived("nope", true, 1)).toBeUndefined();
    expect(r.setChatArchived("c", false, 1)).toBeUndefined();
    const batch = r.setChatArchived("c", true, 1)!;
    expect(batch.ops[0]).toMatchObject({ op: "update", set: { archived: true } });
    expect(r.get("chats", "c")!.fields.archived).toBe(true);
    expect(r.dropOldestInFlight()).toBeUndefined();
    r.takeUnsent();
    expect(r.dropOldestInFlight()).toBe(batch);
    expect(r.get("chats", "c")!.fields.archived).toBeUndefined();
    expect(r.pendingCount).toBe(0);
  });
});

function socketSetup(online = { value: true }) {
  const clock = new FakeClock();
  const sockets = fakeSockets();
  const replica = new RegistryReplica("web-3fa9c21d-7b02");
  const statuses: RegistrySocketStatus[] = [];
  let changes = 0;
  const beats: string[] = [];
  const socket = new RegistrySocket({
    replica,
    tokens: staticTokenSource(TOKEN),
    deviceId: "web-3fa9c21d",
    createSocket: sockets.create,
    clock,
    random: () => 0.5,
    isOnline: () => online.value,
    onChange: () => changes++,
    onStatus: (s) => statuses.push(s),
    onPresence: (d) => beats.push(d),
  });
  const join = async (state: Record<string, unknown> = { seq: 3, full: true, rows: [chat("c", { lastMessageAt: 50 })], presence: {} }) => {
    await flush();
    const ws = sockets.last();
    ws.open();
    ws.json({ t: "state", gcFloor: 0, ...state });
    await flush();
    return ws;
  };
  return { clock, sockets, replica, statuses, socket, join, beats, changes: () => changes, online };
}

describe("RegistrySocket", () => {
  test("hello carries the stable web id and a null cursor; state connects", async () => {
    const { sockets, socket, replica, statuses, join } = socketSetup();
    expect(socket.status).toBe("connecting");
    socket.start();
    const ws = await join();
    expect(ws.url).toBe("ws://edge/registry/rig-org/ws?token=rig-user%40rig-org&device=web-3fa9c21d");
    expect(ws.sentJson()).toEqual([{ t: "hello", cursor: null, device: "web-3fa9c21d" }]);
    expect(socket.connected).toBe(true);
    expect(statuses).toEqual(["connected"]);
    expect(replica.cursor).toBe(3);
    expect(sockets.all.length).toBe(1);
  });

  test("never sends presence, beat or a devices op", async () => {
    const { clock, socket, replica, join } = socketSetup();
    socket.start();
    const ws = await join();
    replica.markChatSeen("c", 60, clock.now());
    socket.flush();
    await clock.advance(200_000);
    for (const frame of ws.sentJson()) {
      expect(["hello", "push", "probe"]).toContain(frame.t as string);
      for (const op of (frame.ops as { kind: string }[] | undefined) ?? []) expect(op.kind).not.toBe("devices");
    }
    expect(ws.url).not.toContain("beat");
  });

  test("frames before state are ignored; no state within 15 s reconnects", async () => {
    const { clock, sockets, socket, replica } = socketSetup();
    socket.start();
    await flush();
    const ws = sockets.last();
    ws.open();
    ws.json({ t: "rows", seq: 9, rows: [chat("stale")] });
    expect(replica.rowCount).toBe(0);
    await clock.advance(15_000);
    expect(ws.closedByClient).toBe(true);
    await clock.advance(300);
    expect(sockets.all.length).toBe(2);
  });

  test("rows, presence and ack apply; an ack never moves the cursor", async () => {
    const { clock, socket, replica, join, beats } = socketSetup();
    socket.start();
    const ws = await join();
    ws.json({ t: "rows", seq: 4, rows: [chat("d", {}, 4)] });
    expect(replica.cursor).toBe(4);
    ws.json({ t: "presence", device: "dev-a", at: clock.now() });
    expect(replica.presence.get("dev-a")).toBe(clock.now());
    expect(beats).toEqual(["dev-a"]);
    const batch = replica.markChatSeen("c", 60, clock.now())!;
    socket.flush();
    expect(ws.sentJson().at(-1)).toEqual({ t: "push", batch: batch.batch, ops: batch.ops });
    ws.json({ t: "ack", batch: batch.batch, seq: 99, applied: 1 });
    expect(replica.pendingCount).toBe(0);
    expect(replica.cursor).toBe(4);
  });

  test("a seq gap reconnects with the old cursor and the backfill is incremental", async () => {
    const { clock, sockets, socket, replica, join } = socketSetup();
    socket.start();
    const ws = await join();
    ws.json({ t: "rows", seq: 7, rows: [chat("late", {}, 7)] });
    expect(ws.closedByClient).toBe(true);
    await clock.advance(300);
    const next = await join({ seq: 7, full: false, rows: [chat("missed", {}, 5)] });
    expect(next.sentJson()[0]).toEqual({ t: "hello", cursor: 3, device: "web-3fa9c21d" });
    expect(replica.cursor).toBe(7);
    expect(replica.list("chats").map((r) => r.id).sort()).toEqual(["c", "late", "missed"]);
    expect(sockets.all.length).toBe(2);
  });

  test("a full resync replaces the rows and pushes only what this tab had pending", async () => {
    const { clock, socket, replica, join } = socketSetup();
    socket.start();
    const ws = await join();
    const batch = replica.markChatSeen("c", 60, clock.now())!;
    socket.flush();
    ws.fail(4410);
    await clock.advance(300);
    const next = await join({ seq: 1, full: true, rows: [chat("c", { lastMessageAt: 50 }), chat("fresh")] });
    const pushes = next.sentJson().filter((f) => f.t === "push");
    expect(pushes).toEqual([{ t: "push", batch: batch.batch, ops: batch.ops }]);
    expect(replica.list("chats").map((r) => r.id).sort()).toEqual(["c", "fresh"]);
  });

  test("an invalid_op error drops the batch in flight instead of replaying it", async () => {
    const { clock, socket, replica, join } = socketSetup();
    socket.start();
    const ws = await join();
    replica.setChatArchived("c", true, clock.now());
    socket.flush();
    const warn = console.warn;
    console.warn = () => {};
    ws.json({ t: "error", code: "invalid_op", message: "chats/c: nope" });
    console.warn = warn;
    expect(replica.pendingCount).toBe(0);
    expect(socket.connected).toBe(true);
  });

  test("probes after 90 s of silence and reconnects when nothing answers in 10 s", async () => {
    const { clock, sockets, socket, join } = socketSetup();
    socket.start();
    const ws = await join();
    await clock.advance(89_000);
    expect(ws.sentJson().some((f) => f.t === "probe")).toBe(false);
    await clock.advance(1_000);
    expect(ws.sentJson().filter((f) => f.t === "probe").length).toBe(1);
    ws.json({ t: "probe-ok", seq: 3 });
    await clock.advance(90_000);
    expect(ws.sentJson().filter((f) => f.t === "probe").length).toBe(2);
    await clock.advance(10_000);
    expect(ws.closedByClient).toBe(true);
    await clock.advance(300);
    expect(sockets.all.length).toBe(2);
  });

  test("backoff doubles from 250 ms to 16 s and the status degrades only after 4 s", async () => {
    const { clock, sockets, socket, statuses, join } = socketSetup();
    socket.start();
    const ws = await join();
    ws.fail();
    expect(socket.status).toBe("connected"); // inside the grace
    const gaps: number[] = [];
    let last = clock.now();
    for (let i = 0; i < 9; i++) {
      const before = sockets.all.length;
      while (sockets.all.length === before) await clock.advance(50);
      gaps.push(clock.now() - last);
      last = clock.now();
      sockets.last().fail();
    }
    expect(gaps[0]).toBeLessThanOrEqual(300);
    expect(gaps[1]! > gaps[0]!).toBe(true);
    expect(Math.max(...gaps)).toBeLessThanOrEqual(16_050);
    expect(gaps.at(-1)).toBeGreaterThanOrEqual(15_900);
    expect(statuses).toEqual(["connected", "reconnecting"]);
    await clock.advance(16_100);
    await join();
    expect(statuses.at(-1)).toBe("connected");
  });

  test("offline: no dial until the network is back", async () => {
    const online = { value: false };
    const { clock, sockets, socket, statuses, join } = socketSetup(online);
    socket.start();
    await clock.advance(120_000);
    expect(sockets.all.length).toBe(0);
    expect(statuses).toEqual(["offline"]);
    online.value = true;
    socket.reconnectNow();
    await join();
    expect(socket.status).toBe("connected");
  });

  test("the presence grace: not warm for 15 s after each state", async () => {
    const { clock, socket, join } = socketSetup();
    expect(socket.presenceWarm()).toBe(false);
    socket.start();
    const ws = await join();
    expect(socket.presenceWarm()).toBe(false);
    await clock.advance(15_000);
    expect(socket.presenceWarm()).toBe(true);
    ws.fail();
    await clock.advance(300);
    await join({ seq: 3, full: false, rows: [] });
    expect(socket.presenceWarm()).toBe(false);
  });

  test("stop closes the socket and nothing dials afterwards; start works again", async () => {
    const { clock, sockets, socket, join } = socketSetup();
    socket.start();
    const ws = await join();
    socket.stop();
    expect(ws.closedByClient).toBe(true);
    await clock.advance(60_000);
    expect(sockets.all.length).toBe(1);
    socket.start();
    await join({ seq: 3, full: false, rows: [] });
    expect(socket.connected).toBe(true);
  });
});
