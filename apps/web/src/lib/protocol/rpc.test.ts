import { describe, expect, test } from "bun:test";
import { RpcClient, RpcError } from "./rpc";
import { FakeClock, flush } from "./testing";

function setup() {
  const clock = new FakeClock();
  const sent: Record<string, unknown>[] = [];
  const rpc = new RpcClient((line) => {
    expect(line.includes("\n")).toBe(false);
    sent.push(JSON.parse(line) as Record<string, unknown>);
  }, clock);
  return { clock, sent, rpc };
}

describe("RpcClient", () => {
  test("ids start at 1 and a unary call resolves with ok, null included", async () => {
    const { sent, rpc } = setup();
    const a = rpc.call("EngineInfo");
    const b = rpc.call("ListModels", { harness: "mock" });
    expect(sent).toEqual([{ id: 1, method: "EngineInfo" }, { id: 2, method: "ListModels", params: { harness: "mock" } }]);
    rpc.receive('{"id":2,"ok":[{"id":"m"}]}');
    rpc.receive('{"id":1,"ok":null}');
    expect(await b).toEqual([{ id: "m" }]);
    expect(await a).toBeNull();
    expect(rpc.pendingCount).toBe(0);
  });

  test("an err reply rejects with the host's text", async () => {
    const { rpc } = setup();
    const call = rpc.call("Nope");
    rpc.receive('{"id":1,"err":"unknown method: Nope"}');
    const error = await call.catch((e: unknown) => e);
    expect(error).toBeInstanceOf(RpcError);
    expect((error as RpcError).kind).toBe("remote");
    expect((error as RpcError).message).toBe("unknown method: Nope");
  });

  test("a call times out, cancels on the host and ignores a late reply", async () => {
    const { clock, sent, rpc } = setup();
    const call = rpc.call("ListModels", {}, { timeoutMs: 100_000 }).catch((e: unknown) => e);
    await clock.advance(99_999);
    expect(rpc.pendingCount).toBe(1);
    await clock.advance(1);
    const error = (await call) as RpcError;
    expect(error.kind).toBe("timeout");
    expect(error.message).toContain("timed out");
    expect(sent.at(-1)).toEqual({ id: 1, cancel: true });
    rpc.receive('{"id":1,"ok":1}');
  });

  test("a stream delivers items, ignores the ok readiness frame and ends on done", async () => {
    const { rpc } = setup();
    const items: unknown[] = [];
    const ends: (RpcError | undefined)[] = [];
    rpc.stream("WatchCheckoutChangeRequest", { cwd: "/x" }, { onItem: (i) => items.push(i), onEnd: (e) => ends.push(e) });
    rpc.receive('{"id":1,"ok":{"stream":true}}');
    rpc.receive('{"id":1,"item":{"n":1}}\n{"id":1,"item":{"n":2}}\n');
    expect(items).toEqual([{ n: 1 }, { n: 2 }]);
    expect(ends).toEqual([]);
    rpc.receive('{"id":1,"done":true}');
    expect(ends).toEqual([undefined]);
    rpc.receive('{"id":1,"item":{"n":3}}');
    expect(items.length).toBe(2);
  });

  test("a stream that fails at start ends with the error", () => {
    const { rpc } = setup();
    const ends: (RpcError | undefined)[] = [];
    rpc.stream("WatchQueue", { chatId: "c" }, { onItem: () => {}, onEnd: (e) => ends.push(e) });
    rpc.receive('{"id":1,"err":"bad params: missing chatId"}');
    expect(ends[0]?.message).toBe("bad params: missing chatId");
  });

  test("cancel sends cancel, drops local state and never calls onEnd", () => {
    const { sent, rpc } = setup();
    let ended = false;
    const items: unknown[] = [];
    const stream = rpc.stream("WatchChats", {}, { onItem: (i) => items.push(i), onEnd: () => (ended = true) });
    stream.cancel();
    stream.cancel();
    expect(sent).toEqual([{ id: 1, method: "WatchChats", params: {} }, { id: 1, cancel: true }]);
    rpc.receive('{"id":1,"item":[]}');
    expect(items).toEqual([]);
    expect(ended).toBe(false);
  });

  test("a stream method called as a unary call takes the first item and cancels", async () => {
    const { sent, rpc } = setup();
    const call = rpc.call("WatchChats", {});
    rpc.receive('{"id":1,"item":["a"]}');
    expect(await call).toEqual(["a"]);
    expect(sent.at(-1)).toEqual({ id: 1, cancel: true });
  });

  test("close fails pending calls, ends streams, and later calls fail at once", async () => {
    const { clock, rpc } = setup();
    const call = rpc.call("EngineInfo").catch((e: unknown) => e);
    const ends: (RpcError | undefined)[] = [];
    rpc.stream("WatchChats", {}, { onItem: () => {}, onEnd: (e) => ends.push(e) });
    rpc.close("host_closed");
    const error = (await call) as RpcError;
    expect(error.kind).toBe("closed");
    expect(error.message).toBe("connection closed (host_closed)");
    expect(ends[0]?.kind).toBe("closed");
    const later = (await rpc.call("EngineInfo").catch((e: unknown) => e)) as RpcError;
    expect(later.kind).toBe("closed");
    const lateEnds: unknown[] = [];
    rpc.stream("WatchChats", {}, { onItem: () => {}, onEnd: (e) => lateEnds.push(e) });
    expect(lateEnds.length).toBe(0); // never synchronously
    await clock.advance(1);
    expect(lateEnds.length).toBe(1);
  });

  test("malformed and unknown frames are dropped", async () => {
    const { rpc } = setup();
    const call = rpc.call("EngineInfo");
    rpc.receive("not json");
    rpc.receive('{"id":99,"ok":1}');
    rpc.receive('{"ok":1}');
    rpc.receive('[1,2]');
    await flush();
    expect(rpc.pendingCount).toBe(1);
    rpc.receive('{"id":1,"ok":{"deviceId":"d"}}');
    expect(await call).toEqual({ deviceId: "d" });
  });

  test("a send that throws rejects the call", async () => {
    const rpc = new RpcClient(() => {
      throw new Error("socket gone");
    }, new FakeClock());
    const error = (await rpc.call("EngineInfo").catch((e: unknown) => e)) as RpcError;
    expect(error.kind).toBe("closed");
  });
});
