// Parity with crates/proto/src/hive_schedule.rs's tests (the same vectors), plus the trigger
// words of automations.rs and H15's webhook trigger on the wire.
import { describe, expect, test } from "bun:test";
import { askLine, describeTrigger, emptyLine, nextWords, parseTimersSnapshot, proposedFor, runHeadline, stateLine, stateLinePaused, timerRows, timersOf, whenWords, type TimerView } from "./hive-schedule";

const H = 3_600_000;
const iso = (hours: number) => new Date(hours * H).toISOString();
const automation = (id: string, name: string, chat: string | null, kind = "message_chat", extra: Record<string, unknown> = {}) => ({
  id,
  name,
  enabled: true,
  projectId: "space",
  triggers: [{ kind: "schedule", preset: "weekdays", time: "09:00", tz: "UTC" }],
  action: { kind, ...(chat !== null ? { chat } : {}), harness: "mock", prompt: "" },
  ...extra,
});
const none = () => undefined;
const base: TimerView = { id: "a", name: "A", enabled: true, actionKind: "message_chat", chat: "bug", prompt: "", triggers: [], running: 0 };

describe("a bug's timers (hive_schedule.rs)", () => {
  test("only automations that message the bug are its timers", () => {
    const s = parseTimersSnapshot({
      automations: [
        { automation: automation("mine", "Morning check", "bug") },
        { automation: automation("new", "Nightly", "bug", "new_chat") },
        { automation: automation("other", "Other bug", "other") },
        { automation: automation("none", "No target", null) },
        { nonsense: true },
      ],
    });
    expect(timersOf(s, "bug").map((t) => t.id)).toEqual(["mine"]);
    expect(timersOf(s, "nobody")).toEqual([]);
  });

  test("timers on come first, then the next to run, then by name", () => {
    const s = parseTimersSnapshot({
      automations: [
        { automation: automation("off", "Aaa off", "bug", "message_chat", { enabled: false }), nextRunAt: iso(1) },
        { automation: automation("mb", "B on demand", "bug") },
        { automation: automation("later", "Later", "bug"), nextRunAt: iso(10) },
        { automation: automation("ma", "A on demand", "bug") },
        { automation: automation("soon", "Soon", "bug"), nextRunAt: iso(2) },
      ],
    });
    expect(timersOf(s, "bug").map((t) => t.id)).toEqual(["soon", "later", "ma", "mb", "off"]);
  });

  test("a proposed timer for the bug waits for approval", () => {
    const change = (id: string, chat: string, kind: string) => ({ id, proposed: automation("", "Proposed", chat, kind), createdAt: iso(0) });
    const s = parseTimersSnapshot({ automations: [], pending: [change("p1", "bug", "message_chat"), change("p2", "bug", "new_chat"), change("p3", "other", "message_chat")] });
    expect(proposedFor(s, "bug").map((p) => p.id)).toEqual(["p1"]);
    expect(timerRows({ ...s, pending: [{ id: "p4", name: " ", actionKind: "message_chat", chat: "bug" }] }, "bug", 0).pending).toEqual([{ id: "p4", name: "A new timer" }]);
  });

  test("when words say the triggers, and on demand without any", () => {
    const weekdays = { triggers: [{ kind: "schedule", preset: "weekdays", time: "09:00", tz: "UTC" }] };
    expect(whenWords(weekdays, none)).toBe("Weekdays at 09:00");
    const weekly = { triggers: [{ kind: "schedule", preset: "weekly", time: "16:00", days: ["fri"], tz: "Europe/Zurich" }, { kind: "manual" }] };
    expect(whenWords(weekly, none)).toBe("Fri at 16:00 (Europe/Zurich)");
    expect(whenWords({ triggers: [...weekdays.triggers, weekly.triggers[0] as Record<string, unknown>] }, none)).toBe("Weekdays at 09:00 · Fri at 16:00 (Europe/Zurich)");
    expect(whenWords({ triggers: [{ kind: "manual" }] }, none)).toBe("On demand");
  });

  test("a webhook rides on Run now and reads as itself; an unknown kind is passed over (H15)", () => {
    expect(whenWords({ triggers: [{ kind: "manual", webhook: { hookId: "whk_1", signed: true } }] }, none)).toBe("When its webhook is called");
    expect(whenWords({ triggers: [{ kind: "webhook", hookId: "whk_1" }] }, none)).toBe("When its webhook is called");
    expect(whenWords({ triggers: [{ kind: "from_the_future" }] }, none)).toBe("On demand");
  });

  test("the other triggers in plain words (automations.rs `describe`)", () => {
    const names = (id: string) => (id === "up" ? "Upstream" : undefined);
    expect(describeTrigger({ kind: "automation", automationId: "up", outcomes: ["done"] }, names)).toBe("After “Upstream” is done");
    expect(describeTrigger({ kind: "automation", automationId: "gone", outcomes: ["failed", "blocked"] }, names)).toBe("After a deleted automation finishes: failed or needs you");
    expect(describeTrigger({ kind: "pr", events: ["ci_failed"], filters: [{ field: "author", op: "equals", value: "@me" }] }, names)).toBe("CI failed on my PRs");
    expect(describeTrigger({ kind: "git", events: ["branch_updated"], branches: ["main"] }, names)).toBe("When main is updated");
    expect(describeTrigger({ kind: "schedule", preset: "hourly", minute: 5 }, names)).toBe("Hourly at :05");
  });

  test("a paused bug's timer says it skips (H11)", () => {
    const line = (v: TimerView) => stateLinePaused(v, "tomorrow 09:00").text;
    expect(line(base)).toBe("Skips while paused");
    const done = { ...base, lastRun: { status: "settled", outcome: "done" } };
    expect(line(done)).toBe("Skips while paused · last: done");
    expect(line({ ...done, enabled: false })).toBe("Off");
    expect(line({ ...done, running: 1 })).toBe("Running now");
    expect(line({ ...done, error: "the project is gone" })).toBe("Stopped: the project is gone");
  });

  test("the state line says what the timer does next", () => {
    const line = (v: TimerView, next?: string) => stateLine(v, next).text;
    expect(line(base, "tomorrow 09:00")).toBe("Next tomorrow 09:00");
    expect(line(base)).toBe("No runs yet");
    const done = { ...base, lastRun: { status: "settled", outcome: "done" } };
    expect(line(done, "tomorrow 09:00")).toBe("Next tomorrow 09:00 · last: done");
    expect(line(done)).toBe("Last: done");
    // A skip shows when nothing ran since (the engine names a run that ran first).
    expect(line({ ...base, lastRun: { status: "skipped" } }, "today 16:00")).toBe("Next today 16:00 · last: skipped");
    expect(line({ ...base, lastRun: { status: "skipped", skipReason: { code: "preflight", detail: "no new commits on main since the last run" } } }, "Mon 09:00")).toBe(
      "Next Mon 09:00 · last: skipped, no new commits on main since the last run",
    );
    expect(line({ ...base, lastRun: { status: "skipped", skipReason: { code: "paused" } } })).toBe("Last: skipped, the bug it messages is paused");
    expect(line({ ...base, lastRun: { status: "running" } }, "today 16:00")).toBe("Next today 16:00");
    expect(line({ ...done, running: 1 }, "today 16:00")).toBe("Running now");
    const off = { ...done, enabled: false };
    expect(line(off)).toBe("Off");
    expect(stateLine(off, undefined).danger).toBe(false);
    expect(line({ ...off, stoppedReason: "Every test passes" })).toBe("Stopped: Every test passes");
    const paused = stateLine({ ...off, error: "The chat this automation messages is archived or gone" }, undefined);
    expect(paused).toEqual({ text: "Stopped: The session it messages is settled or gone", danger: true });
    expect(line({ ...base, error: "Paused after 5 failures in a row. Last error: no such folder" })).toBe(
      "Stopped after 5 failures in a row. Last error: no such folder",
    );
    expect(line({ ...base, error: "the project is gone" })).toBe("Stopped: the project is gone");
    // One that waits for the person hasn't stopped.
    expect(line({ ...base, error: "Needs your choice: Claude Code can’t be held" })).toBe("Needs your choice: Claude Code can’t be held");
    expect(runHeadline({ status: "skipped", skipReason: { code: "paused" } })).toBe("Skipped: the bug it messages is paused");
    expect(runHeadline({ status: "skipped", skipReason: { code: "preflight", detail: "the bug it messages is paused", paused: true } })).toBe("Skipped: the bug it messages is paused");
    expect(runHeadline({ status: "settled", outcome: "no_action" })).toBe("Nothing to do");
  });

  test("the block's lines name the bug and its computer", () => {
    expect(emptyLine("Checkout")).toBe("No timers. Add one, or ask Checkout: “Every weekday at 9, tell me what’s stuck.”");
    expect(askLine("Checkout", "Studio")).toBe("Ask Checkout to set one up on Studio");
  });

  test("a run's time in this browser's words", () => {
    const now = new Date(2026, 10, 24, 12, 0).getTime();
    expect(nextWords(new Date(2026, 10, 24, 16, 5).getTime(), now)).toBe("today 16:05");
    expect(nextWords(new Date(2026, 10, 25, 9, 0).getTime(), now)).toBe("tomorrow 09:00");
    expect(nextWords(new Date(2026, 11, 1, 9, 0).getTime(), now)).toBe("Tue Dec 1, 09:00");
  });

  test("a switch is on only while enabled, not paused and not stopped", () => {
    const s = parseTimersSnapshot({
      automations: [
        { automation: automation("ok", "Ok", "bug") },
        { automation: automation("err", "Err", "bug"), error: "gone" },
        { automation: automation("stop", "Stop", "bug"), stopped: { reason: "done", at: iso(0), runId: "r" } },
      ],
      webhooks: true,
    });
    expect(s.webhooks).toBe(true);
    expect(Object.fromEntries(timerRows(s, "bug", 0).rows.map((r) => [r.id, r.on]))).toEqual({ ok: true, err: false, stop: false });
  });
});
