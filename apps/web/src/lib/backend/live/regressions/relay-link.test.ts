// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// Review tests for RelayLink (apps/web/src/lib/protocol/relay-link.ts). Each test asserts the
// CORRECT behaviour, so a failure demonstrates the bug.

import { describe, expect, test } from "bun:test";
import { RelayLink } from "../../../protocol/relay-link";
import { decodeFrame, KIND_ECHO, KIND_RPC } from "../../../protocol/frame";
import { FakeClock, FakeSocket, flush } from "../../../protocol/testing";
import { staticTokenSource } from "../../../protocol/token";

const tokens = staticTokenSource({ accessToken: "t", edgeHttp: "http://edge", edgeWs: "ws://edge", user: { id: "u", email: "" }, org: { id: "o", name: "" } });

/** Every socket opens, and the "host" behind it is offline: each client frame gets host_offline. */
function offlineEdge() {
  const sockets: FakeSocket[] = [];
  const create = (url: string) => {
    const s = new FakeSocket(url);
    sockets.push(s);
    s.onSend = (data) => {
      if (typeof data === "string") return s.text("pong");
      const f = decodeFrame(data);
      if (f.header.k === KIND_ECHO || f.header.k === KIND_RPC) s.relay("host_offline", f.header.s);
    };
    queueMicrotask(() => {
      if (!s.closedByClient) s.open();
    });
    return s;
  };
  return { sockets, create };
}

/** Sockets that never open (connect refused); the device status answer says "unknown". */
function refusingEdge() {
  const sockets: FakeSocket[] = [];
  const create = (url: string) => {
    const s = new FakeSocket(url);
    sockets.push(s);
    queueMicrotask(() => s.fail());
    return s;
  };
  return { sockets, create };
}

describe("RelayLink review", () => {
  test("a link that saw host_offline and that nothing uses any more stops dialing", async () => {
    const clock = new FakeClock();
    const edge = offlineEdge();
    const link = new RelayLink({ deviceId: "old-laptop", tokens, createSocket: edge.create, clock, random: () => 0.5 });
    // One call (e.g. a catalog lookup) to a device that turns out to be offline.
    let failed: unknown;
    void link.call("ListRepos").catch((e: unknown) => (failed = e));
    await clock.advance(5_000);
    expect(String(failed)).toContain("host_offline");
    const afterCall = edge.sockets.length;
    expect(link.status).toBe("offline");

    // Nobody calls or subscribes any more. Ten minutes pass.
    await clock.advance(10 * 60_000);
    await flush();
    console.log(`sockets during the call: ${afterCall}, sockets opened in the next 10 min with no demand: ${edge.sockets.length - afterCall}`);
    // The Rust LinkCache evicts a closed link and never redials on its own (relay-surface §2.9).
    expect(edge.sockets.length - afterCall).toBe(0);
    link.dispose();
  });

  test("a call made while the link is backing off fails within the in-call retry budget, not after the backoff", async () => {
    const clock = new FakeClock();
    const edge = refusingEdge();
    // A subscription keeps the link wanting to connect, so the failure streak grows.
    const link = new RelayLink({ deviceId: "lin", tokens, createSocket: edge.create, clock, random: () => 0.5, deviceStatus: async () => "unknown" });
    link.subscribe("WatchQueue", { chatId: "c" }, { onItem: () => {} });
    await clock.advance(3 * 60_000); // 1.5 s, 3 s, 5 s, 10 s, 20 s, 40 s, 60 s...
    expect(link.status).toBe("backoff");

    let settledAt: number | undefined;
    const started = clock.now();
    void link.call("QueueCommand", { chatId: "c" }).then(
      () => (settledAt = clock.now()),
      () => (settledAt = clock.now()),
    );
    // Step in 1 s increments until the call settles.
    for (let i = 0; i < 120 && settledAt === undefined; i++) await clock.advance(1_000);
    const waited = (settledAt ?? Number.POSITIVE_INFINITY) - started;
    console.log(`call settled after ${waited} ms`);
    // The Rust client gives a call 3 attempts spaced 1.5 s and 3 s (relay-surface §2.9).
    // Here the second attempt waits for reconnectDelay(failures): up to 60 s ± 20 %.
    expect(waited).toBeLessThan(10_000);
    link.dispose();
  });
});
