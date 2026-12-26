import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../../lib/backend/demo";
import { S } from "../../../lib/backend/demo/data";
import { settle } from "../../../lib/backend/demo/test-helpers";
import type { Chat } from "../../../lib/model/types";
import type { SessionView, WorkspaceSnapshot } from "../../../lib/model/view";
import { contextKey } from "../context";
import { EMPTY_PANE, closeTab, openTab, type PaneTabs, type SurfaceTab } from "../tabs";
import { checkSurfaces, launcherEntries, surfaceById } from "../registry";
import type { SurfaceContext } from "../types";
import { BackendError } from "../../../lib/backend/backend";
import { forkHistory } from "../../../lib/backend/demo/apis/sideChat";
import { blockedSideChat, liveSideChatsBelow } from "../../../lib/model/side-chats";
import type { ChatIndicator, SessionMessageEntry } from "../../../lib/model/types";
import { NEW_SIDE_CHAT, forkMayHaveLanded, parseSideChatParams, placeLine, runningSideChats, sideChatConfig, sideChatInstanceKey, sideChatRows, sideChatTarget, sideChatTitle, startBlocked, startFailure, statusPill, type SideChatParams } from "./logic";

function demoWorkspace(): WorkspaceSnapshot {
  const backend = createDemoBackend({ speed: 0 });
  const ws = backend.workspace.get();
  backend.dispose();
  return ws;
}

function sessionContext(ws: WorkspaceSnapshot, chatId: string): SurfaceContext {
  const session = ws.byId.get(chatId) as SessionView;
  return { kind: "session", key: contextKey({ chatId }), chatId, session, project: undefined, deviceId: session.deviceId, device: ws.deviceById.get(session.deviceId) };
}

const chat = (over: Partial<Chat>): Chat => ({ id: "p", deviceId: "mac", archived: false, createdAt: 0, ...over });

describe("side chat params", () => {
  test("a side chat, a fork on its way, the list, or just opened; well-formed ids only", () => {
    expect(parseSideChatParams({})).toEqual({});
    expect(parseSideChatParams({ chatId: null })).toEqual({});
    expect(parseSideChatParams({ chatId: "d0c1a7e2-side-port", other: 1 })).toEqual({ chatId: "d0c1a7e2-side-port" });
    expect(parseSideChatParams({ chatId: "d0c1a7e2-side-port", fork: "f-1", list: true })).toEqual({ chatId: "d0c1a7e2-side-port" });
    expect(parseSideChatParams({ fork: "f-1", list: true })).toEqual({ fork: "f-1" });
    expect(parseSideChatParams({ list: true })).toEqual({ list: true });
    expect(parseSideChatParams({ list: "yes" })).toEqual({});
    expect(parseSideChatParams({ chatId: "../etc" })).toBeUndefined();
    expect(parseSideChatParams({ fork: "<script>" })).toBeUndefined();
    expect(parseSideChatParams({ chatId: 4 })).toBeUndefined();
  });

  test("one tab per side chat, the fork keeps its tab, and there is one list", () => {
    expect(sideChatInstanceKey({ chatId: "a" })).toBe("a");
    // The fork's id becomes the side chat's: the same tab before and after.
    expect(sideChatInstanceKey({ fork: "a" })).toBe("a");
    expect(sideChatInstanceKey({ list: true })).toBe("list");
    // Just opened from the launcher: a new tab every time.
    expect(sideChatInstanceKey({})).toBeUndefined();
  });

  test("forks that fail hand over to the one list tab instead of becoming more lists", () => {
    const instanceOf = (t: SurfaceTab) => sideChatInstanceKey(t.params as SideChatParams);
    const open = (pane: PaneTabs, params: SideChatParams) => openTab(pane, { surface: "sideChat", params, multiple: true, instance: sideChatInstanceKey(params) }, 1, instanceOf);
    let pane = open(EMPTY_PANE, { list: true });
    for (const id of ["f1", "f2"]) {
      pane = open(pane, { fork: id });
      const forking = pane.active as string;
      // SideChat.tsx `onFailed`: open (focus) the list, then close the fork's tab.
      pane = closeTab(open(pane, { list: true }), forking, 2);
    }
    expect(pane.tabs.map((t) => t.params)).toEqual([{ list: true }]);
    expect(pane.active).toBe(pane.tabs[0]?.key as string);
  });

  test("a failure to start is one sentence about the side chat", () => {
    expect(startFailure(new BackendError("rejected", "start the side chat", { detail: "Wait for a completed response before starting a side chat" }))).toBe(
      "Couldn’t start the side chat. Wait for a completed response before starting a side chat.",
    );
    expect(startFailure(new BackendError("deviceOffline", "start the session", { deviceName: "rig-b" }))).toBe("Couldn’t start the side chat because rig-b is offline.");
    expect(startFailure("boom")).toBe("Couldn’t start the side chat.");
  });
});

describe("a new side chat copies its parent", () => {
  test("in a project: the parent's folder (a worktree) and branch", () => {
    expect(sideChatTarget(chat({ spaceId: "sp", cwd: "/w/quiet-otter", branch: "halterio/quiet-otter" }))).toEqual({
      kind: "project",
      spaceId: "sp",
      checkout: { kind: "existingWorktree", path: "/w/quiet-otter", branch: "halterio/quiet-otter" },
    });
  });

  test("in a project with no folder known: the project's current checkout", () => {
    expect(sideChatTarget(chat({ spaceId: "sp", branch: " " }))).toEqual({ kind: "project", spaceId: "sp", checkout: { kind: "current", branch: undefined } });
  });

  test("without a project: the parent's computer and scratch folder", () => {
    expect(sideChatTarget(chat({ deviceId: "box", cwd: "~/.halterio/scratch/x" }))).toEqual({ kind: "none", deviceId: "box", cwd: "~/.halterio/scratch/x" });
    expect(sideChatTarget(chat({ deviceId: "box" }))).toEqual({ kind: "none", deviceId: "box" });
  });

  test("its agent, model and effort, else the fallback", () => {
    const fallback = { harness: "claude-code", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" } as const;
    expect(sideChatConfig(undefined, fallback)).toBe(fallback);
    expect(sideChatConfig(chat({ config: { harness: "codex", model: "gpt-5.1-codex", reasoning: "medium", modelOptions: {}, sandbox: "read-only" } }), fallback)).toMatchObject({ harness: "codex", model: "gpt-5.1-codex", reasoning: "medium", sandbox: "read-only" });
  });
});

describe("the list", () => {
  const ws = demoWorkspace();

  test("live side chats, the one that needs you first", () => {
    const rows = sideChatRows(ws, S.relay);
    expect(rows.map((r) => r.view.id)).toEqual([S.relaySideA, S.relaySideB]);
    expect(rows.map((r) => statusPill(r.view.indicator))).toEqual(["Needs you", undefined]);
    // Both share the parent's worktree: no branch of their own to show.
    expect(rows.map((r) => r.branch)).toEqual([undefined, undefined]);
    expect(runningSideChats(ws, S.relay)).toEqual([S.relaySideA]);
    expect(sideChatRows(ws, S.audit)).toEqual([]);
  });

  test("titles: the title, else the last message, else New side chat", () => {
    const view = ws.byId.get(S.relaySideA) as SessionView;
    expect(sideChatTitle(view)).toBe("Why does the port collide?");
    expect(sideChatTitle({ ...view, untitled: true, chat: { ...view.chat, lastMessagePreview: "Look at the helper" } })).toBe("Look at the helper");
    expect(sideChatTitle({ ...view, untitled: true, chat: { ...view.chat, lastMessagePreview: undefined } })).toBe(NEW_SIDE_CHAT);
    expect(sideChatTitle(undefined)).toBe(NEW_SIDE_CHAT);
  });

  test("where a new one runs, and when it cannot start", () => {
    const parent = ws.byId.get(S.relay) as SessionView;
    expect(placeLine(parent)).toBe(`On ${parent.deviceName}, in halterio/quiet-otter`);
    expect(startBlocked(parent, true)).toBeUndefined();
    expect(startBlocked(undefined, false)).toBe("Loading the session…");
    const offline = ws.byId.get(S.coldStart) as SessionView;
    expect(startBlocked(offline, true)).toBe(`${offline.deviceName} is offline. Side chats run on the session’s computer.`);
  });
});

describe("the surfaces", () => {
  const ws = demoWorkspace();

  test("Side chat is in the launcher for a session, not on a computer; Subagent never is", () => {
    const ids = (context: SurfaceContext) => launcherEntries(context).map((e) => e.surface.id);
    expect(ids(sessionContext(ws, S.relay))).toContain("sideChat");
    expect(ids(sessionContext(ws, S.relay))).not.toContain("subagent");
    const computer: SurfaceContext = { kind: "computer", key: contextKey({ computer: "mac" }), deviceId: "mac", device: undefined };
    expect(ids(computer)).not.toContain("sideChat");
    expect(surfaceById("subagent")?.availability(sessionContext(ws, S.relay))).toEqual({ state: "available" });
  });

  test("a surface out of the launcher needs no shortcut; one in it does", () => {
    const component = surfaceById("subagent")?.component as never;
    const base = { label: "X", icon: "bot" as const, availability: () => ({ state: "available" as const }), component };
    expect(checkSurfaces([{ id: "x", launcher: false, ...base }])).toEqual([]);
    expect(checkSurfaces([{ id: "x", ...base }])).toEqual(['surface "x" is in the launcher and needs a shortcut']);
  });
});

describe("starting one on the demo backend", () => {
  test("it lands under its parent, in the parent's folder, and runs a turn", async () => {
    const b = createDemoBackend({ speed: 0 });
    b.start();
    const parent = b.workspace.get().byId.get(S.relay) as SessionView;
    const made = await b.createSession({ prompt: "Which other tests bind a fixed port?", config: sideChatConfig(parent.chat, parent.chat.config!), target: sideChatTarget(parent.chat), parentChatId: S.relay, chatId: "side-new-1" });
    expect(made.chatId).toBe("side-new-1");
    await settle();
    const ws = b.workspace.get();
    const side = ws.byId.get("side-new-1") as SessionView;
    expect(side.chat).toMatchObject({ parentChatId: S.relay, deviceId: parent.deviceId, spaceId: parent.chat.spaceId, cwd: parent.chat.cwd });
    expect(side.topLevel).toBe(false);
    expect(sideChatRows(ws, S.relay).map((r) => r.view.id)).toContain("side-new-1");
    const transcript = b.session("side-new-1").transcript.get();
    expect(transcript.entries.some((e) => e.role === "assistant")).toBe(true);
    b.dispose();
  });

  test("a side chat of a session without a project runs in its folder", async () => {
    const b = createDemoBackend({ speed: 0 });
    b.start();
    const parent = b.workspace.get().byId.get(S.sqlite) as SessionView;
    await b.createSession({ prompt: "hi", config: parent.chat.config!, target: sideChatTarget(parent.chat), parentChatId: S.sqlite, chatId: "side-new-2" });
    expect(b.workspace.get().byId.get("side-new-2")?.chat.cwd).toBe(parent.chat.cwd as string);
    b.dispose();
  });
});

// A workspace of bare rows: `id` under `parent`, with its own status.
function tree(rows: { id: string; parent?: string; indicator?: ChatIndicator; settled?: boolean; at?: number }[]): Pick<WorkspaceSnapshot, "byId"> {
  const byId = new Map<string, SessionView>();
  for (const r of rows) {
    byId.set(r.id, {
      id: r.id,
      indicator: r.indicator ?? "idle",
      settled: r.settled ?? false,
      topLevel: r.parent === undefined,
      chat: { id: r.id, deviceId: "mac", archived: r.settled ?? false, createdAt: r.at ?? 0, parentChatId: r.parent },
      sideChats: { total: 0, needsYou: 0, running: 0, childIds: rows.filter((c) => c.parent === r.id).map((c) => c.id) },
    } as unknown as SessionView);
  }
  return { byId };
}

describe("the whole tree, as on the desktop (side_chat_attention.rs)", () => {
  test("Stop all covers side chats of side chats, under a settled one too", () => {
    const ws = tree([
      { id: "p", indicator: "working" },
      { id: "a", parent: "p" },
      { id: "g", parent: "a", indicator: "working" },
      { id: "s", parent: "p", settled: true, indicator: "working" },
      { id: "sg", parent: "s", indicator: "awaitingInput" },
      { id: "other", indicator: "working" },
    ]);
    expect(liveSideChatsBelow(ws, "p").map((v) => v.id)).toEqual(["a", "g", "sg"]);
    // Only a grandchild runs: the button still shows, and stops it.
    expect(runningSideChats(ws, "p")).toEqual(["g", "sg"]);
    expect(runningSideChats(ws, "other")).toEqual([]);
  });

  test("a session in Needs you only for a side chat opens with the one that waited longest", () => {
    const rows = [
      { id: "p", indicator: "working" as const },
      { id: "a", parent: "p", indicator: "awaitingInput" as const, at: 20 },
      { id: "g", parent: "a", indicator: "awaitingInput" as const, at: 10 },
      { id: "b", parent: "p", indicator: "working" as const },
    ];
    expect(blockedSideChat(tree(rows), "p")).toBe("g");
    // It needs the person itself: it opens alone.
    expect(blockedSideChat(tree([{ ...rows[0]!, indicator: "awaitingInput" }, ...rows.slice(1)]), "p")).toBeUndefined();
    expect(blockedSideChat(tree([{ ...rows[0]!, indicator: "completed" }, ...rows.slice(1)]), "p")).toBeUndefined();
    // A side chat is not a session the sidebar opens this way.
    expect(blockedSideChat(tree(rows), "a")).toBeUndefined();
    expect(blockedSideChat(tree(rows.filter((r) => r.indicator !== "awaitingInput")), "p")).toBeUndefined();
  });

  test("in the demo, the working relay session opens with its waiting side chat", () => {
    expect(blockedSideChat(demoWorkspace(), S.relay)).toBe(S.relaySideA);
  });
});

describe("forking on the demo backend", () => {
  test("the copy runs through the latest completed response, answered, then the seam", () => {
    const entry = (id: string, role: SessionMessageEntry["role"], status?: SessionMessageEntry["status"]): SessionMessageEntry => ({
      id,
      role,
      status,
      createdAt: 0,
      deviceId: "mac",
      parts: [{ kind: "input", id: `${id}-q`, requestId: `${id}-q`, resolved: false, questions: [] }],
    });
    const fork = { chatId: "f", sourceChatId: "p", sourceTitle: "Parent", at: 5, deviceId: "mac" };
    expect(forkHistory([entry("u", "user"), entry("s", "assistant", "streaming")], fork)).toBeUndefined();
    const copied = forkHistory([entry("u", "user"), entry("a", "assistant", "complete"), entry("u2", "user"), entry("s", "assistant", "streaming")], fork)!;
    expect(copied.map((e) => e.id)).toEqual(["u", "a", "fork:f"]);
    expect(copied.slice(0, 2).every((e) => e.parts.every((p) => p.kind !== "input" || p.resolved))).toBe(true);
    expect(copied[2]?.parts[0]).toEqual({ kind: "fork", id: "fork:f", sourceChatId: "p", sourceTitle: "Parent" });
  });

  test("it lands under its session with the conversation, and asking again gives the same one", async () => {
    const b = createDemoBackend({ speed: 0 });
    b.start();
    const parent = b.workspace.get().byId.get(S.relay) as SessionView;
    const made = await b.sideChat.fork({ sourceChatId: S.relay, parentChatId: S.relay, chatId: "fork-1" });
    expect(made).toEqual({ chatId: "fork-1", deviceId: parent.deviceId });
    const side = b.workspace.get().byId.get("fork-1") as SessionView;
    expect(side.chat).toMatchObject({ parentChatId: S.relay, deviceId: parent.deviceId, spaceId: parent.chat.spaceId, cwd: parent.chat.cwd, branch: parent.chat.branch, config: parent.chat.config });
    expect(side.indicator).not.toBe("working");
    expect(sideChatRows(b.workspace.get(), S.relay).map((r) => r.view.id)).toContain("fork-1");
    const entries = b.session("fork-1").transcript.get().entries;
    expect(entries.at(-1)?.parts[0]?.kind).toBe("fork");
    expect(entries.filter((e) => e.role === "assistant").every((e) => e.status === "complete")).toBe(true);
    // A reload mid-fork asks again with the same id: no second side chat.
    await b.sideChat.fork({ sourceChatId: S.relay, parentChatId: S.relay, chatId: "fork-1" });
    expect(sideChatRows(b.workspace.get(), S.relay).filter((r) => r.view.id === "fork-1")).toHaveLength(1);
    b.dispose();
  });

  test("with no completed response yet it says to wait; ?demoFail=fork fails", async () => {
    const b = createDemoBackend({ speed: 0 });
    b.start();
    // The side chat's only reply is still waiting on its question.
    const early = await b.sideChat.fork({ sourceChatId: S.relaySideA, chatId: "fork-2" }).catch((e: unknown) => e);
    expect(startFailure(early)).toBe("Couldn’t start the side chat. Wait for a completed response before starting a side chat.");
    expect(b.workspace.get().byId.has("fork-2")).toBe(false);
    b.dispose();
    const failing = createDemoBackend({ speed: 0, fail: ["fork"] });
    const failed = await failing.sideChat.fork({ sourceChatId: S.relay, chatId: "fork-3" }).catch((e: unknown) => e);
    expect(failed).toBeInstanceOf(BackendError);
    expect(failing.workspace.get().byId.has("fork-3")).toBe(false);
    failing.dispose();
  });
});

describe("a fork that fails", () => {
  test("cut off on the way, it may have landed: keep the id; a definite answer drops it", () => {
    expect(forkMayHaveLanded(new BackendError("connection", "start the side chat"))).toBe(true);
    expect(forkMayHaveLanded(new BackendError("timeout", "start the side chat"))).toBe(true);
    expect(forkMayHaveLanded(new BackendError("network", "start the side chat"))).toBe(true);
    expect(forkMayHaveLanded(new BackendError("unknown", "start the side chat"))).toBe(true);
    expect(forkMayHaveLanded(new Error("boom"))).toBe(true);
    expect(forkMayHaveLanded(new BackendError("rejected", "start the side chat", { detail: "Wait for a completed response before starting a side chat" }))).toBe(false);
    expect(forkMayHaveLanded(new BackendError("notFound", "start the side chat"))).toBe(false);
    expect(forkMayHaveLanded(new BackendError("outdated", "start the side chat"))).toBe(false);
    expect(forkMayHaveLanded(new BackendError("noComputer", "start the side chat"))).toBe(false);
  });

  test("Try again with the same id makes one side chat, whether the first try was dropped or its reply lost", async () => {
    for (const kind of ["forkDrop", "forkLost"]) {
      const b = createDemoBackend({ speed: 0, fail: [kind] });
      b.start();
      const first = await b.sideChat.fork({ sourceChatId: S.relay, parentChatId: S.relay, chatId: "fork-x" }).catch((e: unknown) => e);
      expect(forkMayHaveLanded(first)).toBe(true);
      // Dropped before the copy: nothing yet. Lost after it: the copy is there.
      expect(b.workspace.get().byId.has("fork-x")).toBe(kind === "forkLost");
      expect(await b.sideChat.fork({ sourceChatId: S.relay, parentChatId: S.relay, chatId: "fork-x" })).toMatchObject({ chatId: "fork-x" });
      expect(sideChatRows(b.workspace.get(), S.relay).filter((r) => r.view.id === "fork-x")).toHaveLength(1);
      b.dispose();
    }
  });
});

describe("a subagent on the demo backend", () => {
  test("its transcript follows it, and finishes", async () => {
    const b = createDemoBackend({ speed: 0 });
    b.start();
    const store = b.subagentTranscript(S.relay, "sub-relay-map");
    expect(b.subagentTranscript(S.relay, "sub-relay-map")).toBe(store);
    const seen = new Set<number>();
    const stop = store.subscribe(() => seen.add(store.get().entries.at(-1)?.parts.length ?? 0));
    await settle();
    stop();
    const last = store.get().entries.at(-1);
    expect(last?.role).toBe("assistant");
    expect(last?.status).toBe("complete");
    // It grew a step at a time.
    expect(seen.size).toBeGreaterThan(3);
    b.dispose();
  });
});
