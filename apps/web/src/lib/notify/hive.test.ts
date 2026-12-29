// A bug's digest rings (crates/engine/src/hive_notify.rs's tests, as far as the web has them),
// and the tab's notifier wiring.
import { describe, expect, test } from "bun:test";
import type { HiveBug } from "../model/hive";
import type { SessionView, WorkspaceSnapshot } from "../model/view";
import { createStore } from "../store";
import { COVERS_DONE_MS, HiveBanners, RECENT_MS, SETTLE_MS, digestBody, digestTitle } from "./hive";
import { watchSessions, type DigestPing } from "./notifier";
import type { DuePing } from "./rule";

const WALL = 1_794_388_443_000;
const bug = (id: string, needs: string[], needsAt = WALL): Pick<HiveBug, "sessionId" | "needs" | "needsAt"> => ({ sessionId: id, needs, needsAt });

describe("the digest's rule (hive_notify.rs)", () => {
  test("what is there at first is seeded silently; a new item rings once, after it settles", () => {
    const b = new HiveBanners();
    expect(b.observe([bug("c", ["Pick a provider"])], 0, WALL)).toBeUndefined();
    expect(b.due(10_000)).toEqual([]);
    const due = b.observe([bug("c", ["Pick a provider", "Approve #412"])], 1_000, WALL);
    expect(due).toBe(1_000 + SETTLE_MS);
    // A second rewrite inside the wait moves it on: one turn, one notification.
    expect(b.observe([bug("c", ["Pick a provider", "Approve #412", "Name it"])], 2_000, WALL)).toBe(2_000 + SETTLE_MS);
    expect(b.due(2_000 + SETTLE_MS - 1)).toEqual([]);
    expect(b.due(2_000 + SETTLE_MS)).toEqual([{ chatId: "c", count: 3, new: ["Approve #412", "Name it"], runDone: false }]);
    expect(b.due(99_000)).toEqual([]);
  });

  test("an item that leaves never rings; one that came and went in the wait rings not at all", () => {
    const b = new HiveBanners();
    b.observe([bug("c", ["A", "B"])], 0, WALL);
    expect(b.observe([bug("c", ["A"])], 1, WALL)).toBeUndefined();
    b.observe([bug("c", ["A", "C"])], 2, WALL);
    b.observe([bug("c", ["A"])], 3, WALL);
    expect(b.due(3 + SETTLE_MS)).toEqual([]);
  });

  test("old news and re-worded answers don't ring", () => {
    const b = new HiveBanners();
    b.observe([], 0, WALL);
    expect(b.observe([bug("c", ["A"], WALL - RECENT_MS - 1)], 1, WALL)).toBeUndefined();
    const c = new HiveBanners();
    c.observe([bug("c", ["Ship it? [Yes | No]"])], 0, WALL);
    expect(c.observe([bug("c", ["ship  it? [Now | Later]"])], 1, WALL)).toBeUndefined();
  });

  test("its run's end stays quiet once (covers_done)", () => {
    const b = new HiveBanners();
    b.observe([], 0, WALL);
    b.observe([bug("c", ["A"])], 0, WALL);
    // The run ends while the change waits: quiet, and the banner says so.
    expect(b.coversDone("c", 1)).toBe(true);
    const [banner] = b.due(SETTLE_MS);
    expect(banner?.runDone).toBe(true);
    if (banner) b.rang(banner, SETTLE_MS);
    expect(b.coversDone("c", SETTLE_MS + 1)).toBe(false);
    // Rang first, the run ends later: quiet within half an hour, once.
    b.observe([bug("c", ["A", "B"])], 10_000, WALL);
    const [next] = b.due(10_000 + SETTLE_MS);
    if (next) b.rang(next, 10_000 + SETTLE_MS);
    expect(b.coversDone("c", 10_000 + SETTLE_MS + COVERS_DONE_MS - 1)).toBe(true);
    expect(b.coversDone("c", 10_000 + SETTLE_MS + 1)).toBe(false);
  });

  test("its words", () => {
    expect(digestTitle("Checkout", 1)).toBe("Checkout: 1 needs you");
    expect(digestTitle("Checkout", 2)).toBe("Checkout: 2 need you");
    expect(digestBody(["Ship it? [Yes | No]"])).toBe("Ship it?");
    expect(digestBody(["A", "B", "C"])).toBe("A (and 2 more)");
  });
});

describe("the tab rings for a digest", () => {
  const view = (id: string, indicator: SessionView["indicator"] = "idle"): SessionView =>
    ({ id, chat: { id }, title: "Checkout", untitled: false, indicator, topLevel: true, active: true, settled: false }) as unknown as SessionView;
  const ws = (needs: string[], indicator: SessionView["indicator"] = "idle"): WorkspaceSnapshot =>
    ({ loaded: true, now: WALL, sessions: [view("c", indicator)], byId: new Map([["c", view("c", indicator)]]), hive: [{ sessionId: "c", species: "bee", spaceIds: [], githubRepos: [], createdAt: 1, needs, needsAt: WALL }], hiveOutcomes: [] }) as unknown as WorkspaceSnapshot;

  function rig() {
    let now = 0;
    let pending: { fn: () => void; at: number } | undefined;
    const clock = {
      now: () => now,
      setTimeout: (fn: () => void, ms: number) => (pending = { fn, at: now + ms }),
      clearTimeout: () => (pending = undefined),
    };
    const advance = (ms: number) => {
      now += ms;
      if (pending && pending.at <= now) {
        const run = pending.fn;
        pending = undefined;
        run();
      }
    };
    return { clock, advance, armed: () => pending !== undefined };
  }

  test("after the settle wait, while hidden; not while the bug asks its own question", () => {
    const store = createStore<WorkspaceSnapshot>(ws(["A"]));
    const posted: (DuePing | DigestPing)[] = [];
    const { clock, advance, armed } = rig();
    const stop = watchSessions(store, { allowed: () => true, hidden: () => true, post: (p) => posted.push(p), clock });
    expect(armed()).toBe(false);
    store.set(ws(["A", "Approve #412 [Merge | Wait]"]));
    expect(armed()).toBe(true);
    advance(SETTLE_MS);
    expect(posted).toEqual([{ chatId: "c", title: "Checkout: 2 need you", body: "Approve #412", ping: "digest" }]);
    // Asking its own question: that rang already.
    store.set(ws(["A", "Approve #412 [Merge | Wait]", "Name it"], "awaitingInput"));
    advance(SETTLE_MS);
    expect(posted.filter((p) => p.ping === "digest")).toHaveLength(1);
    stop();
    expect(armed()).toBe(false);
  });

  test("a banner held while the tab is in view doesn't quiet the bug's next Run finished", () => {
    const store = createStore<WorkspaceSnapshot>(ws(["A"]));
    const posted: (DuePing | DigestPing)[] = [];
    let hidden = false;
    const { clock, advance } = rig();
    const stop = watchSessions(store, { allowed: () => true, hidden: () => hidden, post: (p) => posted.push(p), clock });
    const turn = (snap: WorkspaceSnapshot, lastCompletedTurn?: string) => {
      const v = { ...(snap.byId.get("c") as SessionView), session: { status: lastCompletedTurn ? "idle" : "working", updatedAt: WALL, ...(lastCompletedTurn ? { lastCompletedTurn } : {}) } } as unknown as SessionView;
      return { ...snap, sessions: [v], byId: new Map([["c", v]]) } as WorkspaceSnapshot;
    };
    store.set(turn(ws(["A"])));
    // A turn adds a line; the banner is held (the tab is in view).
    store.set(turn(ws(["A", "B"])));
    advance(SETTLE_MS);
    expect(posted).toEqual([]);
    // The person goes to another tab; the turn ends a minute later.
    hidden = true;
    advance(60_000);
    store.set(turn(ws(["A", "B"]), "t1"));
    expect(posted.map((p) => p.ping)).toEqual(["done"]);
    stop();
  });

  test("an untitled bug is A bug, as the desktop's banner says", () => {
    const store = createStore<WorkspaceSnapshot>(ws(["A"]));
    const posted: (DuePing | DigestPing)[] = [];
    const { clock, advance } = rig();
    const untitled = (needs: string[]) => {
      const snap = ws(needs);
      const v = { ...(snap.byId.get("c") as SessionView), untitled: true, title: "New session" } as SessionView;
      return { ...snap, sessions: [v], byId: new Map([["c", v]]) } as WorkspaceSnapshot;
    };
    store.set(untitled(["A"]));
    const stop = watchSessions(store, { allowed: () => true, hidden: () => true, post: (p) => posted.push(p), clock });
    store.set(untitled(["A", "B"]));
    advance(SETTLE_MS);
    expect(posted[0]?.title).toBe("A bug: 2 need you");
    stop();
  });
});

describe("put off and outcomes (H19, H20)", () => {
  const HOUR = 3_600_000;
  test("a line put off doesn't ring or count; it rings when its time is up, however old the digest", () => {
    const b = new HiveBanners();
    const old = WALL - 2 * HOUR;
    const row = { ...bug("c", ["Pick a provider", "Name it"], old), snoozed: [{ item: "name it", untilMs: WALL + HOUR }] };
    expect(b.observe([row], 0, WALL)).toBeUndefined();
    expect(b.observe([row], 1, WALL + 1)).toBeUndefined();
    // The workspace drops a snooze that is over (view.ts).
    expect(b.observe([bug("c", ["Pick a provider", "Name it"], old)], 2, WALL + HOUR)).toBe(2 + SETTLE_MS);
    expect(b.due(2 + SETTLE_MS)).toEqual([{ chatId: "c", count: 2, new: ["Name it"], runDone: false }]);
  });

  test("one the person brings back doesn't ring, nor does one just put off or let go", () => {
    const b = new HiveBanners();
    const lines = ["Pick a provider", "Name it"];
    b.observe([bug("c", lines)], 0, WALL);
    expect(b.observe([{ ...bug("c", lines), snoozed: [{ item: "name it", untilMs: WALL + HOUR }, { item: "pick a provider" }] }], 1, WALL)).toBeUndefined();
    expect(b.observe([bug("c", lines)], 2, WALL + 5)).toBeUndefined();
    expect(b.due(99_000)).toEqual([]);
  });

  test("what an outcome asks rings once, whatever its words count up to, and again for another ask", () => {
    const b = new HiveBanners();
    b.observe([bug("c", [])], 0, WALL);
    expect(b.observe([{ ...bug("c", []), ask: { key: "o:measureFailing", text: "3 failed" } }], 1, WALL)).toBe(1 + SETTLE_MS);
    expect(b.due(1 + SETTLE_MS)).toEqual([{ chatId: "c", count: 1, new: ["3 failed"], runDone: false }]);
    expect(b.observe([{ ...bug("c", []), ask: { key: "o:measureFailing", text: "4 failed" } }], 9_000, WALL)).toBeUndefined();
    expect(b.observe([{ ...bug("c", []), ask: { key: "o:reached", text: "Reached 5", at: WALL } }], 9_001, WALL)).toBe(9_001 + SETTLE_MS);
    // One that began long ago is old news.
    const c = new HiveBanners();
    c.observe([], 0, WALL);
    expect(c.observe([{ ...bug("c", []), ask: { key: "o:approveMeasure", text: "Track it?", at: WALL - RECENT_MS } }], 1, WALL)).toBeUndefined();
  });
});
