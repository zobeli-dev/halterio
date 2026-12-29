// Parity with crates/proto/src/hive/outcome.rs: its golden file, case for case, and its
// tests' vectors for a command. The golden file is read here only, never bundled.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  MAX_POINTS,
  askLine,
  budgetLine,
  budgetSpent,
  cleanMeasureSecs,
  cleanWeeklyTurns,
  commandProblem,
  dayOf,
  formatValue,
  metBy,
  outcomeAsk,
  parseOutcome,
  progressLine,
  readNumber,
  weekOf,
} from "./hive-outcome";

interface Golden {
  today: string;
  cases: { ask: string | null; askLine: string | null; progressLine: string | null; budgetLine: string | null; outcome: Record<string, unknown> }[];
  values: { value: number; unit: string | null; text: string }[];
}
const golden = JSON.parse(readFileSync(join(import.meta.dir, "../../../../../crates/proto/src/hive/outcome.golden.json"), "utf8")) as Golden;
const read = (fields: Record<string, unknown>) => {
  const o = parseOutcome(String(fields.sessionId), fields);
  if (!o) throw new Error("unreadable");
  return o;
};

describe("outcomes (outcome.rs)", () => {
  test("every case of the golden file says the same", () => {
    expect(golden.cases.length).toBeGreaterThan(5);
    for (const c of golden.cases) {
      const o = read(c.outcome);
      expect({ ask: outcomeAsk(o, golden.today) ?? null, askLine: askLine(o, golden.today) ?? null, progressLine: progressLine(o) ?? null, budgetLine: budgetLine(o, golden.today) ?? null }).toEqual({
        ask: c.ask as never,
        askLine: c.askLine,
        progressLine: c.progressLine,
        budgetLine: c.budgetLine,
      });
    }
  });

  test("values read as the golden file writes them", () => {
    expect(golden.values.length).toBeGreaterThan(3);
    for (const v of golden.values) expect(formatValue(v.value, v.unit ?? undefined)).toBe(v.text);
  });

  test("a week starts on Monday, and another week's count is no count", () => {
    expect(weekOf("2026-12-28")).toBe("2026-12-28");
    expect(weekOf("2027-01-03")).toBe("2026-12-28");
    expect(weekOf("2027-01-04")).toBe("2027-01-04");
    const o = read({ ...(golden.cases[0]?.outcome ?? {}), status: "active", weeklyTurns: 10, turnsUsed: 10, week: "2026-12-21" });
    expect(budgetSpent(o, "2026-12-27")).toBe(true);
    expect(budgetSpent(o, "2026-12-28")).toBe(false);
    expect(budgetLine(o, "2026-12-28")).toBe("0 of 10 turns this week");
    expect(dayOf(new Date(2026, 11, 28, 23, 59).getTime())).toBe("2026-12-28");
  });

  test("which side meets the target", () => {
    expect(metBy({ better: "lower", target: 5 }, 5)).toBe(true);
    expect(metBy({ better: "lower", target: 5 }, 5.1)).toBe(false);
    expect(metBy({ better: "higher", target: 5 }, 4.9)).toBe(false);
    expect(metBy({ better: "higher" }, 9)).toBe(false);
  });

  test("a row is read defensively", () => {
    const base = golden.cases[0]?.outcome ?? {};
    expect(parseOutcome("c1", null)).toBeUndefined();
    expect(parseOutcome("c1", "x")).toBeUndefined();
    expect(parseOutcome("", base)).toBeUndefined();
    for (const missing of ["id", "title", "command", "status", "better", "proposedAt"]) expect(parseOutcome("c1", { ...base, [missing]: undefined })).toBeUndefined();
    const odd = read({ ...base, status: "somethingNew", every: "minute", timeoutSecs: "x", points: [{ at: "nope", value: 1 }, { at: "2026-12-28T00:00:00Z", value: "2" }, 7, { at: "2026-12-28T00:00:00Z", value: 3 }], turnsUsed: -4, target: "5" });
    expect(odd.status).toBe("other");
    expect(outcomeAsk(odd, golden.today)).toBeUndefined();
    expect(odd).toMatchObject({ every: "day", timeoutSecs: 120, turnsUsed: 0, points: [{ value: 3 }] });
    expect(odd.target).toBeUndefined();
    const many = read({ ...base, points: Array.from({ length: 120 }, (_, i) => ({ at: "2026-12-28T00:00:00Z", value: i })) });
    expect(many.points).toHaveLength(MAX_POINTS);
    expect(many.points[MAX_POINTS - 1]?.value).toBe(119);
  });

  test("a command is refused when a person can't see all of it (`check_command`)", () => {
    expect(commandProblem("python a.py\n\tdone")).toBeUndefined();
    expect(commandProblem("  \n")).toBe("Say which command measures it.");
    expect(commandProblem("x".repeat(2_000))).toBeUndefined();
    expect(commandProblem("x".repeat(2_001))).toContain("at most 2000 characters");
    for (const c of ["\u200b", "\u202e", "\u2066", "\ufeff", "\u0007", "\r", "\u0085"]) expect(commandProblem(`echo ${c}1`)).toBe("The command has characters that can’t be seen.");
  });

  test("what the goal's fields hold", () => {
    expect(readNumber("5")).toBe(5);
    expect(readNumber(" 1,250.5 ")).toBe(1250.5);
    expect(readNumber("92%")).toBe(92);
    expect(readNumber("-3")).toBe(-3);
    for (const no of ["", "five", "1e3", "5 6", "Infinity", "1,2", "10000000000000000"]) expect(readNumber(no)).toBeUndefined();
    expect([cleanWeeklyTurns(undefined), cleanWeeklyTurns(0), cleanWeeklyTurns(5000)]).toEqual([60, 1, 1000]);
    expect([cleanMeasureSecs(undefined), cleanMeasureSecs(0), cleanMeasureSecs(5000)]).toEqual([120, 1, 600]);
  });
});

describe("what an agent or another device can write", () => {
  test("the largest numbers are formatted, never thrown on", () => {
    for (const v of [1e21, 1e307, Number.MAX_VALUE, -Number.MAX_VALUE, 5e-324]) expect(typeof formatValue(v, "ms")).toBe("string");
    expect(formatValue(1e15)).toBe("1,000,000,000,000,000");
    expect(formatValue(Infinity)).toBe("—");
  });
  test("a command with a character that can't be seen, or that only looks like a space, isn't approved", () => {
    for (const c of ["\u00ad", "\u00a0", "\u034f", "\u061c", "\u115f", "\u180e", "\u2028", "\u2029", "\u2003", "\u3000", "\u3164", "\ufe0f", "\u{e0041}", "\u202e", "\u200b", "\r", "\u001b"]) {
      expect(commandProblem(`echo${c}1`)).toBe("The command has characters that can’t be seen.");
    }
    for (const fine of ["echo 1", "a \\\n\t| b", "grep 'año' | wc -l", "printf '日本'"]) expect(commandProblem(fine)).toBeUndefined();
  });
});
