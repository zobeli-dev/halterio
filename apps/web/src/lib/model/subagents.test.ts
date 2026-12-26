import { describe, expect, test } from "bun:test";
import { sideChatRoot } from "./side-chats";
import { findSubagent, subagentSpawns } from "./subagents";
import type { SessionMessageEntry, ToolPart } from "./types";

const tool = (id: string, over: Partial<ToolPart>): ToolPart => ({ kind: "tool", id, call: { kind: "unknown", name: "Agent: scan", input: null }, isError: false, resolved: true, ...over });
const entry = (id: string, createdAt: number, parts: ToolPart[]): SessionMessageEntry => ({ id, role: "assistant", parts, createdAt, deviceId: "mac", status: "complete" });

describe("subagent spawns", () => {
  test("running first (longest running leading), then settled, most recent first", () => {
    const spawns = subagentSpawns([
      entry("e1", 100, [tool("a", { subagentRef: "sub-a", subagentStatus: "done", output: "found 4" })]),
      entry("e2", 200, [tool("b", { call: { kind: "unknown", name: "Agent: tests" }, subagentRef: "sub-b", subagentStatus: "running", subagentTail: "Reading…" })]),
      entry("e3", 300, [tool("c", { call: { kind: "unknown", name: "Agent", input: { description: "Agent: audit" } }, subagentRef: "sub-c", subagentStatus: "running" })]),
      entry("e4", 400, [tool("d", { subagentRef: "sub-d", resolved: true, isError: true })]),
    ]);
    expect(spawns.map((s) => [s.ref, s.title, s.status])).toEqual([
      ["sub-b", "tests", "running"],
      ["sub-c", "audit", "running"],
      ["sub-d", "scan", "failed"],
      ["sub-a", "scan", "done"],
    ]);
    expect(spawns[0]?.tail).toBe("Reading…");
    expect(spawns[3]?.tail).toBe("found 4");
  });

  test("a stray ref on another tool is not a subagent; a later chip for the same doc wins", () => {
    const entries = [
      entry("e1", 100, [tool("run", { call: { kind: "exec", command: "ls" } as ToolPart["call"], subagentRef: "stray" })]),
      entry("e2", 200, [tool("a", { subagentRef: "sub-a", subagentStatus: "running" })]),
      entry("e3", 300, [tool("a2", { subagentRef: "sub-a", subagentStatus: "done" })]),
    ];
    expect(subagentSpawns(entries).map((s) => s.ref)).toEqual(["sub-a"]);
    expect(findSubagent(entries, "sub-a")?.status).toBe("done");
    expect(findSubagent(entries, "stray")).toBeUndefined();
  });
});

describe("side chat root", () => {
  const byId = new Map(
    [
      { id: "top", parent: undefined },
      { id: "side", parent: "top" },
      { id: "grand", parent: "side" },
      { id: "orphan", parent: "gone" },
      { id: "loop-a", parent: "loop-b" },
      { id: "loop-b", parent: "loop-a" },
    ].map(({ id, parent }) => [id, { chat: { parentChatId: parent } }]),
  ) as never;

  test("a side chat (of a side chat) opens beside the top of its tree", () => {
    expect(sideChatRoot({ byId }, "side")).toBe("top");
    expect(sideChatRoot({ byId }, "grand")).toBe("top");
  });

  test("a session, an orphan or a loop has none", () => {
    expect(sideChatRoot({ byId }, "top")).toBeUndefined();
    expect(sideChatRoot({ byId }, "orphan")).toBeUndefined();
    expect(sideChatRoot({ byId }, "missing")).toBeUndefined();
    expect(["loop-a", "loop-b"]).toContain(sideChatRoot({ byId }, "loop-a") as string);
  });
});
