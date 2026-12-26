import { describe, expect, test } from "bun:test";
import { createStore } from "../store";
import type { Session, SessionStatus } from "../model/types";
import type { SessionView, WorkspaceSnapshot } from "../model/view";
import { watchSessions, type DigestPing } from "./notifier";
import { duePings, needsYouCount, notificationTitle, pingFor, pingSince, titleWithCount, type DuePing, type NotifyBaseline } from "./rule";

const NOW = 1_800_000_000_000;

interface Opts {
  status?: SessionStatus;
  turn?: string;
  updatedAt?: number;
  title?: string;
  untitled?: boolean;
  parent?: string;
  sendState?: SessionView["sendState"];
  indicator?: SessionView["indicator"];
  settled?: boolean;
  noSession?: boolean;
}

function view(id: string, o: Opts = {}): SessionView {
  const session: Session | undefined = o.noSession
    ? undefined
    : { chatId: id, deviceId: "mac", status: o.status ?? "idle", lastCompletedTurn: o.turn, updatedAt: o.updatedAt ?? NOW, runningSubagents: 0 };
  return {
    id,
    chat: { id, parentChatId: o.parent } as SessionView["chat"],
    session,
    title: o.title ?? `Session ${id}`,
    untitled: o.untitled ?? false,
    indicator: o.indicator ?? (o.status === "awaitingInput" ? "awaitingInput" : "idle"),
    sendState: o.sendState,
    topLevel: o.parent === undefined,
    active: true,
    settled: o.settled ?? false,
  } as SessionView;
}

function ws(views: SessionView[], now = NOW, loaded = true): WorkspaceSnapshot {
  return { loaded, now, sessions: views, byId: new Map(views.map((v) => [v.id, v])), hive: [] } as unknown as WorkspaceSnapshot;
}

const base = (status: SessionStatus, turn?: string, fresh = true): NotifyBaseline => ({ status, lastCompletedTurn: turn, fresh });

describe("which change notifies", () => {
  test("starting to wait on the person is “needs you”", () => {
    expect(pingSince(base("awaitingInput"), base("working"), false)).toBe("request");
    // Still waiting: nothing new.
    expect(pingSince(base("awaitingInput"), base("awaitingInput"), false)).toBeUndefined();
  });
  test("a newly completed turn on a fresh row is “done”", () => {
    expect(pingSince(base("idle", "t2"), base("working", "t1"), false)).toBe("done");
    expect(pingSince(base("idle", "t1"), base("working"), false)).toBe("done");
    expect(pingSince(base("idle", "t1"), base("working", "t1"), false)).toBeUndefined();
  });
  test("no “done” for a stale row, a pending send or a run that just started", () => {
    expect(pingSince(base("idle", "t2", false), base("working", "t1"), false)).toBeUndefined();
    expect(pingSince(base("idle", "t2"), base("working", "t1"), true)).toBeUndefined();
    expect(pingSince(base("working", "t1"), base("idle", "t1"), false)).toBeUndefined();
  });
  test("failures don’t notify", () => {
    expect(pingSince(base("errored"), base("working"), false)).toBeUndefined();
  });
  test("a side chat notifies only when it needs you", () => {
    expect(pingFor(true, "done")).toBe("done");
    expect(pingFor(false, "done")).toBeUndefined();
    expect(pingFor(false, "request")).toBe("request");
  });
});

describe("a stream of workspace snapshots", () => {
  test("the first sight of a session is silent; then each change notifies once", () => {
    const baselines = new Map<string, NotifyBaseline>();
    // Not loaded yet: nothing, and no baseline.
    expect(duePings(ws([view("a", { status: "awaitingInput" })], NOW, false), baselines)).toEqual([]);
    expect(baselines.size).toBe(0);
    // Loaded with a session already waiting and one already done: silent.
    expect(duePings(ws([view("a", { status: "awaitingInput" }), view("b", { turn: "t1" })]), baselines)).toEqual([]);
    // b runs and finishes a new turn; a stays waiting.
    expect(duePings(ws([view("a", { status: "awaitingInput" }), view("b", { status: "working", turn: "t1" })]), baselines)).toEqual([]);
    expect(duePings(ws([view("a", { status: "awaitingInput" }), view("b", { turn: "t2", title: "Fix login" })]), baselines)).toEqual([{ chatId: "b", title: "Fix login", body: "Run finished", ping: "done" }]);
    // The same snapshot again: nothing.
    expect(duePings(ws([view("a", { status: "awaitingInput" }), view("b", { turn: "t2" })]), baselines)).toEqual([]);
    // A new session appears already waiting: silent (first sight). Then it asks again later.
    expect(duePings(ws([view("c", { status: "awaitingInput" })]), baselines)).toEqual([]);
    expect(duePings(ws([view("c", { status: "working" })]), baselines)).toEqual([]);
    expect(duePings(ws([view("c", { status: "awaitingInput", untitled: true })]), baselines)).toEqual([{ chatId: "c", title: "New session", body: "Waiting on your input", ping: "request" }]);
  });

  test("a live row older than 45 s counts as idle, so it doesn’t ask again when it wakes", () => {
    const baselines = new Map<string, NotifyBaseline>();
    duePings(ws([view("a", { status: "awaitingInput", updatedAt: NOW - 60_000 })]), baselines);
    expect(baselines.get("a")?.status).toBe("idle");
    expect(duePings(ws([view("a", { status: "awaitingInput", updatedAt: NOW })]), baselines).map((p) => p.ping)).toEqual(["request"]);
  });

  test("a side chat’s question is titled with its parent; its finished turn is quiet", () => {
    const baselines = new Map<string, NotifyBaseline>();
    const parent = view("p", { title: "Release train" });
    duePings(ws([parent, view("s", { parent: "p", status: "working", title: "Check CI" })]), baselines);
    expect(duePings(ws([parent, view("s", { parent: "p", status: "awaitingInput", title: "Check CI" })]), baselines)).toEqual([{ chatId: "s", title: "Release train › Check CI", body: "Waiting on your input", ping: "request" }]);
    expect(duePings(ws([parent, view("s", { parent: "p", turn: "t1", title: "Check CI" })]), baselines)).toEqual([]);
  });

  test("a pending send swallows the completion without replaying it later", () => {
    const baselines = new Map<string, NotifyBaseline>();
    duePings(ws([view("a", { status: "working" })]), baselines);
    expect(duePings(ws([view("a", { turn: "t1", sendState: "pending" })]), baselines)).toEqual([]);
    expect(duePings(ws([view("a", { turn: "t1" })]), baselines)).toEqual([]);
  });
});

describe("titles", () => {
  test("side chat without a listed parent keeps its own title", () => {
    const orphan = view("s", { parent: "gone", untitled: true });
    expect(notificationTitle(orphan, new Map())).toBe("Side chat");
  });
  test("the page title carries what needs you", () => {
    const views = [view("a", { indicator: "awaitingInput" }), view("b", { indicator: "awaitingInput", settled: true }), view("c", { indicator: "working" }), view("d", { indicator: "awaitingInput" })];
    expect(needsYouCount(ws(views))).toBe(2);
    expect(titleWithCount("Halterio", 2)).toBe("(2) Halterio");
    expect(titleWithCount("Settings · Halterio", 0)).toBe("Settings · Halterio");
  });
});

describe("watchSessions", () => {
  test("posts only while allowed and hidden, and never replays what it held back", () => {
    const store = createStore<WorkspaceSnapshot>(ws([view("a", { status: "working" })]));
    const posted: (DuePing | DigestPing)[] = [];
    let allowed = true;
    let hidden = false;
    const stop = watchSessions(store, { allowed: () => allowed, hidden: () => hidden, post: (p) => posted.push(p) });
    // Visible tab: held back.
    store.set(ws([view("a", { status: "awaitingInput" })]));
    expect(posted).toEqual([]);
    hidden = true;
    store.set(ws([view("a", { status: "awaitingInput" })]));
    expect(posted).toEqual([]);
    store.set(ws([view("a", { turn: "t1" })]));
    expect(posted.map((p) => p.body)).toEqual(["Run finished"]);
    // Turned off: nothing.
    allowed = false;
    store.set(ws([view("a", { status: "awaitingInput", turn: "t1" })]));
    expect(posted.length).toBe(1);
    allowed = true;
    stop();
    store.set(ws([view("a", { turn: "t2" })]));
    expect(posted.length).toBe(1);
  });
});
