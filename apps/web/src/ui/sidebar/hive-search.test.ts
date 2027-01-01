import { expect, test } from "bun:test";
import type { Chat } from "../../lib/model/types";
import { buildWorkspace } from "../../lib/model/view";
import { sidebarHive } from "./hive-search";
import { searchTokens } from "./model";

const now = 1_800_000_000_000;
const chat = (id: string, title: string, parentChatId?: string): Chat => ({
  id, title, parentChatId, deviceId: "mac", archived: false, createdAt: now - 60_000, lastMessageAt: now - 1000, lastSeenAt: now,
});
const ws = buildWorkspace({
  now,
  devices: [{ id: "mac", name: "Studio", platform: "macos", capabilities: [] }],
  spaces: [],
  sessions: [],
  presence: new Map([["mac", now]]),
  chats: [
    { ...chat("lead", "Checkout"), branch: "fix/tax" },
    chat("other", "Docs"),
    chat("thread", "Round totals"),
    ...Array.from({ length: 6 }, (_, i) => chat(`c${i}`, `Test currency ${i}`, "lead")),
  ],
  hive: ["lead", "other"].map((sessionId) => ({ sessionId, species: "bee", spaceIds: [], githubRepos: [], createdAt: now })),
  hiveThreads: [{ sessionId: "thread", bugId: "lead", createdAt: now }],
});

test("Hive and session search use the same matching and keep pause-all scoped to the project", () => {
  const result = sidebarHive(ws, undefined, searchTokens("checkOUT tax"));
  expect(result.matches).toEqual(["lead"]);
  expect(result.all).toHaveLength(2);
  expect(result.rows.map((row) => row.chatId)).toEqual(["lead"]);
  expect(sidebarHive(ws, "elsewhere", ["checkout"]).rows).toEqual([]);
});

test("search reaches conversations and crew behind More without counting their lead", () => {
  const summary = sidebarHive(ws, undefined, []);
  expect(summary.rows.find((row) => row.chatId === "lead")?.more).toBe(2);
  const result = sidebarHive(ws, undefined, ["currency"]);
  expect(result.matches).toHaveLength(6);
  expect(result.rows[0]?.crew.map((row) => row.chatId)).toEqual(result.matches);
  expect(result.rows[0]?.more).toBe(0);
  expect(sidebarHive(ws, undefined, ["totals"]).matches).toEqual(["thread"]);
  expect(sidebarHive(ws, undefined, ["absent"]).rows).toEqual([]);
});
