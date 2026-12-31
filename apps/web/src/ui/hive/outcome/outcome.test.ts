// The outcome's chart and dialogs (H20): what a chart of one, two or ninety points draws, what
// "Track it" sends, and that nothing else can approve a command.
import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { BackendError } from "../../../lib/backend/errors";
import type { HiveOutcome } from "../../../lib/model/hive-outcome";
import { closeOutcomeDialog, closeOutcomeDialogOf, currentOutcomeDialog, openOutcomeDialog, type OutcomeDialogMode } from "./dialog";
import { alreadyMet, approvalOf, approveForm, approveProblem, goalForm, goalOf, outcomeFolder } from "./form";
import { TREND_PAD, nearestDot, pointTime, targetLabel, trendOf, trendWords, valueRange } from "./trend";

const DAY = 86_400_000;
const T0 = new Date(2026, 11, 1, 9, 30).getTime();
const BOX = { width: 320, height: 132 };
const outcome = (values: number[], over: Partial<HiveOutcome> = {}): HiveOutcome => ({
  sessionId: "b",
  id: "o1",
  title: "Flaky failures a week",
  better: "lower",
  status: "active",
  command: "gh run list | count",
  every: "day",
  timeoutSecs: 180,
  proposedAt: T0,
  turnsUsed: 0,
  extraTurns: 0,
  points: values.map((value, ix) => ({ at: T0 + ix * DAY, value })),
  measuring: false,
  failures: 0,
  ...over,
});
const inside = (o: HiveOutcome) => {
  const t = trendOf(o, BOX);
  if (!t) throw new Error("no trend");
  for (const y of [...t.dots.map((d) => d.y), ...t.ticks.map((k) => k.y), ...(t.targetY !== undefined ? [t.targetY] : [])]) {
    expect(Number.isFinite(y)).toBe(true);
    expect(y).toBeGreaterThanOrEqual(TREND_PAD.top);
    expect(y).toBeLessThanOrEqual(BOX.height - TREND_PAD.bottom);
  }
  for (const d of t.dots) {
    expect(d.x).toBeGreaterThanOrEqual(TREND_PAD.left);
    expect(d.x).toBeLessThanOrEqual(BOX.width - TREND_PAD.right);
  }
  return t;
};

describe("the trend", () => {
  test("none, one, two and ninety points; with and without a target", () => {
    expect(trendOf(outcome([]), BOX)).toBeUndefined();
    const one = inside(outcome([14]));
    expect(one.line).toBe("");
    expect(one.dots[0]?.x).toBe((TREND_PAD.left + BOX.width - TREND_PAD.right) / 2);
    expect(one.targetY).toBeUndefined();
    const two = inside(outcome([14, 8], { target: 5 }));
    expect(two.line.split(" ")).toHaveLength(2);
    expect(two.dots[1]!.y).toBeGreaterThan(two.dots[0]!.y);
    expect(two.targetY!).toBeGreaterThan(two.dots[1]!.y);
    const ninety = inside(outcome(Array.from({ length: 90 }, (_, ix) => 100 - ix)));
    expect(ninety.dots).toHaveLength(90);
    expect(ninety.dots[0]?.x).toBe(TREND_PAD.left);
    expect(ninety.dots[89]?.x).toBe(BOX.width - TREND_PAD.right);
  });

  test("flat data, zeros, negatives and huge numbers stay on the chart", () => {
    const flat = inside(outcome([8, 8, 8]));
    expect(new Set(flat.dots.map((d) => d.y)).size).toBe(1);
    expect(flat.dots[0]!.y).toBeGreaterThan(TREND_PAD.top + 10);
    inside(outcome([0, 0]));
    inside(outcome([-3, 4], { target: -5 }));
    inside(outcome([1e300, 5]));
    inside(outcome([0.0001, 0.0002]));
    expect(valueRange([2, 10])[0]).toBeGreaterThanOrEqual(0);
  });

  test("two measured at one moment don't divide by nothing; the pointer reads the nearest", () => {
    const o = outcome([1, 2]);
    inside({ ...o, points: o.points.map((p) => ({ ...p, at: T0 })) });
    const t = inside(outcome([3, 2, 1]));
    expect([0, 150, 999].map((x) => nearestDot(t, x))).toEqual([0, 1, 2]);
  });

  test("in words, with the numbers", () => {
    expect(trendWords(outcome([14, 16, 8], { target: 5 }))).toBe("Flaky failures a week: 3 measurements, from 14 on Dec 1 to 8 on Dec 3. Lowest 8, highest 16. Target 5 or less, not met yet.");
    expect(trendWords(outcome([14], { unit: "%" }))).toBe("Flaky failures a week: one measurement, 14% on Dec 1. No target yet.");
    expect(trendWords(outcome([]))).toBe("Flaky failures a week: not measured yet.");
    expect(pointTime(T0, "hour")).toBe("Dec 1, 9:30");
  });
});

describe("Track it", () => {
  const COMMAND = "  gh run list --limit 200 \\\n  | python scripts/flaky.py --days 7 --count  \n";
  test("sends the text shown to the letter, edited or not", () => {
    const o = outcome([], { command: COMMAND, status: "proposed" });
    expect(approvalOf(o, approveForm(o))).toEqual({ approval: { id: "o1", command: COMMAND, every: "day", timeoutSecs: 180 } });
    expect(approvalOf(o, { command: `${COMMAND}# more`, every: "hour", timeoutSecs: " 60 " })).toEqual({ approval: { id: "o1", command: `${COMMAND}# more`, every: "hour", timeoutSecs: 60 } });
  });

  test("not an empty command, one with characters that can't be seen, or a time limit the host doesn't keep", () => {
    const o = outcome([]);
    const form = approveForm(o);
    for (const bad of [{ command: " \n" }, { command: "echo 1\u202e2" }, { timeoutSecs: "" }, { timeoutSecs: "0" }, { timeoutSecs: "601" }, { timeoutSecs: "1.5" }]) expect("problem" in approvalOf(o, { ...form, ...bad })).toBe(true);
  });

  test("without admin it says to approve it on that computer; any other refusal is the host's own words", () => {
    expect(approveProblem(new BackendError("scope", "track the number", { detail: "admin" }), "Laptop")).toBe("This browser can’t approve commands on Laptop. Open Halterio on Laptop and approve it there.");
    expect(approveProblem(new Error("That proposal was replaced."), "Laptop")).toBe("That proposal was replaced.");
  });

  test("only the dialog that shows the command can approve it", () => {
    const root = join(import.meta.dir, "../../..");
    const files = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : /\.tsx?$/.test(e.name) && !e.name.includes(".test.") ? [join(dir, e.name)] : []));
    const having = (text: string, under: string) => files(join(root, under)).filter((f) => readFileSync(f, "utf8").includes(text)).map((f) => f.replaceAll("\\", "/").split("/").at(-1));
    expect(having("approveOutcome(", "ui")).toEqual(["OutcomeDialogs.tsx"]);
    expect(having('"Track it"}', "ui")).toEqual(["OutcomeDialogs.tsx"]);
    expect(having("approveOutcome", "app")).toEqual([]);
  });
});

describe("the goal", () => {
  test("starts from what it has, else what the bug suggests, else 60 turns", () => {
    expect(goalForm(outcome([14], { suggestedTarget: 5, suggestedWeeklyTurns: 40 }))).toEqual({ target: "5", weeklyTurns: "40" });
    expect(goalForm(outcome([14], { target: 3, weeklyTurns: 20, suggestedTarget: 5, suggestedWeeklyTurns: 40 }))).toEqual({ target: "3", weeklyTurns: "20" });
    expect(goalForm(outcome([14]))).toEqual({ target: "", weeklyTurns: "60" });
  });
  test("is a number and a budget the host keeps", () => {
    expect(goalOf({ target: "1,500", weeklyTurns: "60" })).toEqual({ target: 1500, weeklyTurns: 60 });
    for (const bad of [{ target: "", weeklyTurns: "60" }, { target: "five", weeklyTurns: "60" }, { target: "5", weeklyTurns: "0" }, { target: "5", weeklyTurns: "1001" }]) expect("problem" in goalOf(bad)).toBe(true);
  });
  test("one the number already meets is said before it is set", () => {
    expect(alreadyMet(outcome([4]), 5, 4)).toBe(true);
    expect(alreadyMet(outcome([4], { better: "higher" }), 5, 4)).toBe(false);
    expect(alreadyMet(outcome([]), 5, undefined)).toBe(false);
  });
});

test("the target's words stand where the trend doesn't run", () => {
  const at = (values: number[], target: number) => {
    const points = values.map((value, ix) => ({ at: ix * 86_400_000, value }));
    return targetLabel(trendOf({ points, target }, { width: 320, height: 132 }, 40)!, 110, 40, 312, 132);
  };
  // Far from the line: the right end, over the target.
  expect(at([48, 45, 41], 35)).toMatchObject({ x: 312, end: "end" });
  // It climbs to the target at the right end, so the words go to the left.
  expect(at([64, 70, 76, 83, 90, 95], 95)).toMatchObject({ x: 40, end: "start" });
  // Nowhere is clear: still inside the chart.
  const crowded = at([5, 5, 5, 5], 5)!;
  expect(crowded.y).toBeGreaterThan(10);
  expect(crowded.y).toBeLessThan(113);
  expect(targetLabel(trendOf({ points: [{ at: 0, value: 1 }] }, { width: 320, height: 132 })!, 110, 40, 312, 132)).toBeUndefined();
});

describe("which folder, and whose dialog", () => {
  test("the folder said is the project's, where the host runs it, not the session's worktree", () => {
    const projects = [{ spaces: [{ id: "s1", path: "/src/kestrel" }] }] as unknown as Parameters<typeof outcomeFolder>[0]["projects"];
    expect(outcomeFolder({ projects }, { spaceId: "s1", cwd: "/src/worktrees/foo" })).toBe("/src/kestrel");
    expect(outcomeFolder({ projects }, { spaceId: "gone", cwd: "/src/worktrees/foo" })).toBeUndefined();
    expect(outcomeFolder({ projects }, { cwd: "/scratch/b" })).toBe("/scratch/b");
  });

  test("a late answer closes only its own dialog", () => {
    const mode = (chatId: string): OutcomeDialogMode => ({ kind: "approve", chatId, outcome: outcome([]) });
    const [a, b] = [mode("a"), mode("b")];
    openOutcomeDialog(a);
    openOutcomeDialog(b);
    closeOutcomeDialogOf(a);
    expect(currentOutcomeDialog()).toBe(b);
    closeOutcomeDialogOf(b);
    expect(currentOutcomeDialog()).toBeNull();
    closeOutcomeDialog();
  });
});
