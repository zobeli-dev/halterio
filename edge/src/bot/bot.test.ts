import { describe, expect, it } from "vitest";
import {
  MAX_CONTEXT_BYTES,
  MAX_REQUEST_BYTES,
  OUTCOME_TASK_OUTDATED,
  TASK_ID_RE,
  buildTask,
  capContext,
  cutBytes,
  newReplyToken,
  newTaskId,
  parseBotEvent,
  parseVerdict,
  readTaskDelivery,
  replyUrl,
  utf8Bytes,
  type TaskInput
} from "./bot";

const exec = (stdout: string, stderr = "", exitCode: number | null = 0, timedOut = false) => ({ stdout, stderr, exitCode, timedOut });

const input = (over: Partial<TaskInput> = {}): TaskInput => ({
  source: "linear",
  conversation: "linear:s1",
  kind: "new",
  title: "DAN-1 Fix it",
  sender: { name: "Ada" },
  request: "Fix the flaky test",
  context: [{ label: "Issue DAN-1", text: "# Fix it\n\nIt flakes." }],
  reply: { source: "linear", organizationId: "o1", agentSessionId: "s1" },
  ...over
});

describe("ids and tokens", () => {
  it("task ids and reply tokens have their shapes", () => {
    expect(newTaskId()).toMatch(TASK_ID_RE);
    expect(newReplyToken()).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(newReplyToken()).not.toBe(newReplyToken());
    expect(replyUrl("https://api.halterio.com/", "tsk_1")).toBe("https://api.halterio.com/bot/tasks/tsk_1/events");
  });
});

describe("size caps", () => {
  it("cut by UTF-8 bytes, never inside a character", () => {
    const text = "é".repeat(100); // 200 bytes
    const cut = cutBytes(text, 51);
    expect(utf8Bytes(cut)).toBeLessThanOrEqual(51);
    expect(cut.endsWith("[…cut]")).toBe(true);
    expect(cut).not.toContain("�");
    expect(cutBytes("short", 100)).toBe("short");
  });

  it("the request is at most 16 KiB", () => {
    const task = buildTask("tsk_" + "a".repeat(32), input({ request: "x".repeat(MAX_REQUEST_BYTES * 2) }), { url: "u", token: "t" });
    expect(utf8Bytes(task.request)).toBeLessThanOrEqual(MAX_REQUEST_BYTES);
  });

  it("the context is at most 64 KiB: the oldest comments go first, the issue stays", () => {
    const items = [
      { label: "Issue DAN-1", text: "the issue" },
      ...Array.from({ length: 10 }, (_, i) => ({ label: "Comment", author: `c${i}`, text: `${i}`.repeat(10_000) }))
    ];
    const capped = capContext(items);
    const total = capped.reduce((n, c) => n + utf8Bytes(c.text) + utf8Bytes(c.label) + utf8Bytes(c.author ?? ""), 0);
    expect(total).toBeLessThanOrEqual(MAX_CONTEXT_BYTES);
    expect(capped[0]!.text).toBe("the issue");
    expect(capped.at(-1)!.author).toBe("c9");
    expect(capped.some((c) => c.author === "c0")).toBe(false);
  });

  it("a huge issue alone is cut to fit", () => {
    const capped = capContext([{ label: "Issue", text: "y".repeat(200_000) }]);
    expect(utf8Bytes(capped[0]!.text)).toBeLessThanOrEqual(MAX_CONTEXT_BYTES);
  });
});

describe("buildTask", () => {
  it("makes the v1 task of §11.2", () => {
    const task = buildTask("tsk_" + "b".repeat(32), input({ links: { thread: "https://linear.app/x" } }), { url: "https://e/bot/tasks/t/events", token: "tok" });
    expect(task).toEqual({
      v: 1,
      taskId: "tsk_" + "b".repeat(32),
      conversation: "linear:s1",
      source: "linear",
      kind: "new",
      sender: { name: "Ada" },
      request: "Fix the flaky test",
      context: [{ label: "Issue DAN-1", text: "# Fix it\n\nIt flakes." }],
      repository: null,
      hints: { names: [], repositories: [] },
      links: { thread: "https://linear.app/x" },
      reply: { url: "https://e/bot/tasks/t/events", token: "tok" }
    });
  });
});

describe("verdicts", () => {
  it("reads the CLI's lines", () => {
    expect(readTaskDelivery(exec("Accepted\n"))).toEqual({ final: true, taken: true, outcome: "Accepted" });
    expect(readTaskDelivery(exec("noise\nAlready received\n"))).toEqual({ final: true, taken: true, outcome: "Already received" });
    expect(readTaskDelivery(exec("Refused: tasks are off on this computer\n", "", 1))).toEqual({
      final: true,
      taken: false,
      outcome: "tasks are off on this computer"
    });
  });

  it("an old engine is final; nothing or an error is tried again", () => {
    expect(readTaskDelivery(exec("", "error: unrecognized subcommand 'bot'", 2))).toEqual({ final: true, taken: false, outcome: OUTCOME_TASK_OUTDATED });
    expect(readTaskDelivery(exec("", "connection refused", 1)).final).toBe(false);
    expect(readTaskDelivery(exec("", "", null, true))).toEqual({ final: false, why: "timed out" });
    expect(parseVerdict("Accepted later")).toBeUndefined();
  });
});

describe("events", () => {
  it("parses one and drops what isn't allowed", () => {
    expect(
      parseBotEvent({
        seq: 3,
        type: "finished",
        text: "done",
        chatId: "c1",
        sessionUrl: "https://app.halterio.com/s/c1",
        pullRequestUrl: "https://github.com/acme/app/pull/7",
        extra: 1
      })
    ).toEqual({ seq: 3, type: "finished", text: "done", chatId: "c1", sessionUrl: "https://app.halterio.com/s/c1", pullRequestUrl: "https://github.com/acme/app/pull/7" });
    expect(parseBotEvent({ seq: 1, type: "progress", pullRequestUrl: "https://evil.example/pull/1", sessionUrl: "javascript:alert(1)" })).toEqual({
      seq: 1,
      type: "progress"
    });
    expect(parseBotEvent({ seq: -1, type: "started" })).toBeUndefined();
    expect(parseBotEvent({ seq: 1, type: "deleted" })).toBeUndefined();
    expect(parseBotEvent({ seq: 1, type: "finished", text: "z".repeat(10_000) })!.text!.length).toBe(4000);
  });
});
