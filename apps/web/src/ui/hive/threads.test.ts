// A bug's other conversations (H13), as crates/ui/src/shell/hive/threads.rs decides them:
// which are live, who they count with, and what they can't do. On the demo's Checkout with
// its "Morning check" conversation.
import { describe, expect, test } from "bun:test";
import { createDemoBackend } from "../../lib/backend/demo";
import { S } from "../../lib/backend/demo/data";
import { inConversation, parseHiveThreadRow, validThreadId } from "../../lib/model/hive";
import { bugThreads, isThread, threadBug, threadIds } from "../../lib/model/hive-threads";
import type { WorkspaceSnapshot } from "../../lib/model/view";
import { crewChoices, crewConversation, crewLeadOf, crewUnion, hiveCandidate } from "./logic";

const ws = () => createDemoBackend({ speed: 0 }).workspace.get();

describe("conversations (thread.rs, threads.rs)", () => {
  test("a row is a conversation only with a valid id, a bug and a date", () => {
    expect(parseHiveThreadRow("c-1_x", { bugId: "b", createdAt: "2026-11-24T10:00:00Z" })).toEqual({ sessionId: "c-1_x", bugId: "b", createdAt: Date.parse("2026-11-24T10:00:00Z") });
    for (const id of ["", "a b", "a/b", "a".repeat(129), "é"]) expect(validThreadId(id)).toBe(false);
    expect(parseHiveThreadRow("c", { bugId: "", createdAt: "2026-11-24T10:00:00Z" })).toBeUndefined();
    expect(parseHiveThreadRow("c", { bugId: "b", createdAt: "soon" })).toBeUndefined();
    expect(inConversation("  Morning check ")).toBe("· in “Morning check”");
  });

  test("a live conversation goes with its bug; a deleted bug's is a plain session", () => {
    const w = ws();
    expect(bugThreads(w, S.lead).map((s) => s.id)).toEqual([S.leadThread]);
    expect(threadBug(w, S.leadThread)).toBe(S.lead);
    expect(threadIds(w, [S.lead])).toEqual(new Set([S.leadThread]));
    const gone: WorkspaceSnapshot = { ...w, hive: w.hive.filter((b) => b.sessionId !== S.lead) };
    expect(bugThreads(gone, S.lead)).toEqual([]);
    expect(isThread(gone, S.leadThread)).toBe(false);
    expect(hiveCandidate(gone, S.leadThread)).toBe(S.leadThread);
  });

  test("a conversation can't join a crew or become a bug; its crew is the bug's", () => {
    const w = ws();
    expect(isThread(w, S.leadThread)).toBe(true);
    expect(hiveCandidate(w, S.leadThread)).toBeUndefined();
    expect(crewChoices(w, S.leadThread)).toEqual([]);
    expect(crewLeadOf(w, S.threadCrew)).toBe(S.lead);
    expect(crewConversation(w, S.threadCrew)).toBe("Morning check");
    expect(crewConversation(w, S.crewTax)).toBeUndefined();
    expect(crewUnion(w, S.lead).map((s) => s.id)).toContain(S.threadCrew);
  });
});
