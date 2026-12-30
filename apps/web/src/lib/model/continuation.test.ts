import { describe, expect, test } from "bun:test";
import { continuedSeam, linkCopy, wentOn } from "./continuation";
import type { Chat, ChatLink, ForkPart } from "./types";
import { buildWorkspace } from "./view";

const T = Date.parse("2026-12-30T10:00:00Z");
const link = (over: Partial<ChatLink> = {}): ChatLink => ({ chatId: "old", deviceId: "mini", deviceName: "Mac mini", title: "Fix login", at: T, ...over });
const chat = (id: string, over: Partial<Chat> = {}): Chat => ({ id, deviceId: "studio", archived: false, createdAt: T, title: id, ...over });
const ws = (...chats: Chat[]) =>
  buildWorkspace({
    devices: [
      { id: "mini", name: "Mac mini", platform: "macos", capabilities: [] },
      { id: "studio", name: "Studio", platform: "macos", capabilities: [] },
    ],
    spaces: [],
    chats,
    sessions: [],
    now: T,
  });
const went = (original: Chat, ...others: Chat[]) => wentOn(original, ws(original, ...others).sessions);

describe("where a session's work went on", () => {
  test("its own row says so, before anything worked out", () => {
    const own = link({ chatId: "new", deviceId: "studio", deviceName: "Studio" });
    expect(went(chat("old", { continuedTo: own }), chat("later", { continuedFrom: link({ at: T + 5 }) }))).toEqual(own);
  });

  test("nothing was written there: the newest session that continues it", () => {
    const made = went(chat("old"), chat("first", { continuedFrom: link() }), chat("second", { continuedFrom: link({ at: T + 5 }) }), chat("other", { continuedFrom: link({ chatId: "elsewhere", at: T + 9 }) }));
    expect(made).toEqual({ chatId: "second", deviceId: "studio", deviceName: "Studio", title: "second", at: T + 5 });
    expect(went(chat("old"), chat("other"))).toBeUndefined();
  });

  test("dismissed stays dismissed, with the continuation still in the list", () => {
    expect(went(chat("old", { continuedTo: link({ chatId: "new", dismissedAt: T + 1 }) }), chat("new", { continuedFrom: link() }))).toBeUndefined();
  });
});

describe("a link's words", () => {
  test("the title and computer of now while the session is here, else as they were", () => {
    const now = ws(chat("old", { deviceId: "mini", title: "Fix the login" }));
    expect(linkCopy(now, link({ deviceName: "Mac mini (old name)" }))).toEqual({ title: "Fix the login", computer: "Mac mini", known: true });
    expect(linkCopy(ws(), link())).toEqual({ title: "Fix login", computer: "Mac mini", known: false });
    expect(linkCopy(ws(), link({ title: " ", deviceName: "" }))).toEqual({ title: "New session", computer: "another computer", known: false });
  });

  test("another computer's text is one line and cut", () => {
    const copy = linkCopy(ws(), link({ title: `a\n${"b".repeat(99)}`, deviceName: "c".repeat(99) }));
    expect(copy.title).toBe(`a ${"b".repeat(57)}…`);
    expect([...copy.computer]).toHaveLength(40);
  });

  test("the seam: whose session stays where, and what was left out", () => {
    const part = (omitted: number): ForkPart => ({
      kind: "fork",
      id: "fork:new",
      sourceChatId: "old",
      sourceTitle: "Fix login",
      seam: { kind: "continued", resume: "summary", harness: "codex", origin: { deviceId: "mini", deviceName: "Mac mini", root: "/a", cwd: "/a", commit: "a".repeat(40), omitted } },
    });
    const note = "Codex’s own session stays on Mac mini. With your first message, it gets a summary and the messages above.";
    expect(continuedSeam(ws(), part(0))).toEqual({ title: "Fix login", computer: "Mac mini", known: false, note });
    expect(continuedSeam(ws(), part(1)).note).toBe(`${note} 1 earlier message is only in the original.`);
    expect(continuedSeam(ws(), part(12)).note).toBe(`${note} 12 earlier messages are only in the original.`);
  });
});
