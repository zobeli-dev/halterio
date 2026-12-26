// Regression tests from the protocol review of the live backend (before the first PR):
// each asserts the behaviour a review found missing.
// Memory: sessions opened and closed keep their whole transcript for the life of the tab.

import { describe, expect, test } from "bun:test";
import { boot, chat, flush, keepAlive, oneDesktop, steadyCanary, T0 } from "./helpers";

describe("LiveBackend review: memory", () => {
  test("closing a session's views releases its transcript (or at least caps how many are kept)", async () => {
    const edge = oneDesktop();
    const N = 40;
    for (let i = 0; i < N; i++) edge.rows.push(chat(`s${i}`, "mac", { spaceId: "sp1" }));
    const mac = steadyCanary(edge, "mac");
    const big = "x".repeat(10_000);
    mac.on("WatchDocMessages", (c) =>
      c.item({ reset: Array.from({ length: 50 }, (_, k) => ({ id: `${c.params.chatId}-${k}`, role: "assistant", parts: [{ kind: "text", id: "t1", text: big }], createdAt: T0, deviceId: "mac" })), contextUsage: null }),
    );
    const backend = boot(edge);
    keepAlive(backend.workspace);
    await edge.run(100);

    // Both views are mounted for an open chat. Either can accidentally
    // retain the whole transcript after the feed evicts it.
    const snapshots: WeakRef<readonly unknown[]>[] = [];
    for (let i = 0; i < N; i++) {
      const session = backend.session(`s${i}`);
      const un = session.transcript.subscribe(() => {});
      const stopQuestion = session.question.subscribe(() => {});
      await edge.run(10);
      const entries = session.transcript.get().entries;
      expect(entries.length).toBe(50);
      snapshots.push(new WeakRef(entries));
      stopQuestion();
      un();
    }
    // The last stream remains available for a quick remount, then closes.
    const active = () => mac.of("WatchDocMessages").filter((c) => !c.cancelled).length;
    await edge.run(2_999);
    expect(active()).toBe(1);
    await edge.run(1);
    expect(active()).toBe(0);
    await edge.run(10 * 60_000);
    await flush();
    expect(active()).toBe(0);
    // Reading a stopped store recomputes its snapshot. Check reachability
    // first, after leaving the JS job in which the weak references were made.
    await new Promise<void>((resolve) => setImmediate(resolve));
    Bun.gc(true);
    expect(snapshots.filter((ref) => ref.deref() !== undefined).length).toBeLessThanOrEqual(10);
    for (let i = 0; i < N; i++) {
      expect(backend.session(`s${i}`).transcript.get().entries).toHaveLength(i < N - 8 ? 0 : 50);
    }

    // Reopening an evicted chat fetches it again. Clearing the workspace
    // releases both the idle snapshots and the last stream as its timer ends.
    const reopened = backend.session("s0").transcript;
    const cached = backend.session(`s${N - 1}`).transcript;
    const close = keepAlive(reopened);
    await edge.run(10);
    expect(reopened.get().entries).toHaveLength(50);
    close();
    await backend.signOut();
    await edge.run(3_000);
    expect(cached.get().entries).toHaveLength(0);
    expect(reopened.get().entries).toHaveLength(0);
    backend.dispose();
  }, 20_000);
});
