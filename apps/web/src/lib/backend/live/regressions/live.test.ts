// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// Review tests for the LiveBackend (apps/web/src/lib/backend/live). Each test asserts the
// CORRECT behaviour, so a failure demonstrates the bug. Fixtures copied from live.test.ts.

import { describe, expect, test } from "bun:test";
import { boot, chat, device, FakeEdge, flush, keepAlive, oneDesktop, space, steadyCanary, T0 } from "./helpers";

const user = (id: string, text: string) => ({ id, role: "user", parts: [{ kind: "text", id: "t0", text }], createdAt: T0, deviceId: "mac", status: "complete" });
const assistant = (id: string, text: string, status = "complete") => ({ id, role: "assistant", parts: [{ kind: "text", id: "t1", text }], createdAt: T0 + 1, deviceId: "mac", status });

/** Home "mac" pinned, host "lin" online with its own link. */
async function twoDesktops() {
  const edge = oneDesktop();
  edge.rows.push(device("lin", "Tower", { platform: "linux" }), space("sp2", "lin", "/srv/app"), chat("c2", "lin", { cwd: "/srv/app", spaceId: "sp2" }));
  edge.presence.lin = T0 - 2_000;
  edge.presence.mac = T0 - 500;
  const lin = steadyCanary(edge, "lin");
  const mac = steadyCanary(edge, "mac");
  const backend = boot(edge);
  keepAlive(backend.workspace);
  backend.setHomeEngine("mac");
  const session = backend.session("c2");
  keepAlive(session.transcript);
  await edge.run(100);
  return { edge, lin, mac, backend, session };
}

describe("LiveBackend review: sends", () => {
  test("a QueueCommand whose reply was lost is not sent again on another route (no duplicate run)", async () => {
    const { edge, lin, mac, backend, session } = await twoDesktops();
    expect(backend.connection.get().links.get("lin")).toBe("connected");
    lin.last("WatchDocMessages").item({ reset: [user("m1", "hello")], contextUsage: null });
    await flush();

    // The host gets the command, then the socket drops before the reply arrives.
    lin.on("QueueCommand", () => {
      for (const s of edge.deviceSockets("lin")) if (s.readyState === 1) s.fail();
    });
    mac.on("QueueCommand", (c) => c.ok({ commandId: "cmd-home" }));
    const outcome = await session.send({ text: "run the tests" }).then(
      () => "resolved",
      (e: unknown) => `rejected: ${(e as Error).message}`,
    );
    await edge.run(100);
    const onHost = lin.of("QueueCommand").map((c) => (c.params.command as { messageId?: string }).messageId);
    const onHome = mac.of("QueueCommand").map((c) => (c.params.command as { messageId?: string }).messageId);
    console.log(`send ${outcome}; QueueCommand on lin: ${JSON.stringify(onHost)}, on mac: ${JSON.stringify(onHome)}`);
    // The run reached the host already. A second QueueCommand for the same messageId is a
    // second command (the engine dedupes by command id, not message id): the agent runs twice.
    expect(onHost.length + onHome.length).toBe(1);
    backend.dispose();
  });
});

describe("LiveBackend review: transcript", () => {
  test("a resubscribe never replaces a complete transcript with the 128-entry opening tail", async () => {
    const { edge, lin, backend, session } = await twoDesktops();
    const full = Array.from({ length: 300 }, (_, i) => (i % 2 === 0 ? user(`m${i}`, `q${i}`) : assistant(`m${i}`, `a${i}`)));
    const watch = lin.last("WatchDocMessages");
    watch.item({ reset: full.slice(-128), contextUsage: null, historyPending: true });
    watch.item({ reset: full, contextUsage: null });
    await flush();
    expect(session.transcript.get().entries.length).toBe(300);
    expect(session.transcript.get().historyPending).toBe(false);

    // A desync (or a reconnect, or the stream moving to another engine) resubscribes; the
    // new stream opens with the tail again.
    watch.item({ upsert: [], append: [], remove: [], count: 999, contextUsage: null });
    await flush();
    const again = lin.last("WatchDocMessages");
    expect(again.id).not.toBe(watch.id);
    again.item({ reset: full.slice(-128), contextUsage: null, historyPending: true });
    await flush();
    const t = session.transcript.get();
    console.log(`entries after the new stream's opening tail: ${t.entries.length}, historyPending: ${t.historyPending}`);
    // The desktop ignores a historyPending tail once it has the full history (ui/src/state.rs:1822-1830).
    expect(t.entries.length).toBe(300);
    backend.dispose();
    void edge;
  });
});

describe("LiveBackend review: on-demand values", () => {
  test("a catalog lookup that failed is not asked again every 3 s while nothing about routing changed", async () => {
    const { edge, lin, backend } = await twoDesktops();
    lin.on("ListModels", (c) => c.err("harness mock is not installed"));
    const models = backend.catalog("lin").models("mock");
    keepAlive(models);
    await edge.run(100);
    expect(models.get().status).toBe("error");
    const first = lin.of("ListModels").length;
    await edge.run(60_000);
    const later = lin.of("ListModels").length - first;
    console.log(`ListModels calls in the minute after the first failure: ${later}`);
    // loadable(): "After a failure it is fetched again when routing changes (a computer came
    // online)". Nothing changed; Core.recompute() fires the routing listeners every second.
    expect(later).toBe(0);
    backend.dispose();
  });
});

describe("LiveBackend review: seen", () => {
  test("opening a session clears Done even when the browser clock is a little behind the host", async () => {
    const edge = oneDesktop();
    // The host wrote lastMessageAt with its own clock, 2 s ahead of the browser's.
    edge.rows = edge.rows.map((r) => (r.kind === "chats" ? chat("c1", "mac", { spaceId: "sp1", lastMessageAt: T0 + 2_000, lastSeenAt: T0 - 60_000 }) : r));
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);
    expect(backend.workspace.get().byId.get("c1")?.unseen).toBe(true);
    backend.markSeen("c1");
    await edge.run(100);
    const pushed = edge.pushes().map((p) => p.set);
    console.log(`pushed: ${JSON.stringify(pushed)}; unseen now: ${backend.workspace.get().byId.get("c1")?.unseen}`);
    expect(backend.workspace.get().byId.get("c1")?.unseen).toBe(false);
    backend.dispose();
  });
});

describe("LiveBackend review: offline computers", () => {
  test("with nothing online, old computers are not dialed forever", async () => {
    const edge = new FakeEdge();
    // Three computers in the registry, none online (no engines behind the relay), no beats.
    edge.rows = [device("a", "Old A"), device("b", "Old B"), device("c", "Old C")];
    edge.presence = {};
    const backend = boot(edge);
    keepAlive(backend.workspace);
    keepAlive(backend.connection);
    await edge.run(20_000);
    const afterGrace = edge.sockets.filter((s) => s.url.includes("/device/")).length;
    await edge.run(10 * 60_000);
    const total = edge.sockets.filter((s) => s.url.includes("/device/")).length;
    console.log(`device sockets in the first 20 s: ${afterGrace}; in the next 10 min: ${total - afterGrace}; home: ${JSON.stringify(backend.connection.get().home)}`);
    expect(total - afterGrace).toBeLessThan(5);
    backend.dispose();
  });
});
