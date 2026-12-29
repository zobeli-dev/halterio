// A bug's outcome (H20, docs/design/hive.md §10): one number it tries to move, how its host
// measures it, where it should get to and how many turns a week it may spend on it. A mirror
// of crates/proto/src/hive/outcome.rs, word for word; hive-outcome.test.ts checks it against
// outcome.golden.json, which the Rust test writes.
//
// What is here is the copy the host publishes in the `hive-outcome:<chatId>` row, for every
// device to show. The command in it is for reading: a host never runs one it took from a row.

import { oneLine } from "./hive-needs";

/** Prefix of the `preferences` rows (outcome.rs `OUTCOME_PREFIX`). */
export const OUTCOME_PREFIX = "hive-outcome:";
export const OUTCOME_COMMAND_CHARS = 2_000;
/** How many measurements a row keeps, the newest last. */
export const MAX_POINTS = 90;
export const DEFAULT_WEEKLY_TURNS = 60;
export const MAX_WEEKLY_TURNS = 1_000;
/** What "Add 20 turns" adds, to this week only. */
export const ADD_TURNS = 20;
export const DEFAULT_MEASURE_SECS = 120;
export const MAX_MEASURE_SECS = 600;
/** Measurements in a row that fail before the person is asked about it. */
export const FAILURES_BEFORE_ASKING = 3;

export type Better = "lower" | "higher";
export const MEASURE_EVERY = ["hour", "day", "week"] as const;
export type MeasureEvery = (typeof MEASURE_EVERY)[number];
/** `other`: written by a newer engine. */
export type OutcomeStatus = "proposed" | "tracking" | "active" | "reached" | "other";

export interface OutcomePoint {
  /** Epoch ms. */
  at: number;
  value: number;
}

export interface HiveOutcome {
  sessionId: string;
  /** New with each proposal: an answer names the one it was given to. */
  id: string;
  title: string;
  unit?: string;
  better: Better;
  status: OutcomeStatus;
  /** How it is measured, in the bug's words. */
  why?: string;
  /** The command its host runs, for the person to read. */
  command: string;
  every: MeasureEvery;
  timeoutSecs: number;
  proposedAt: number;
  /** The first measurement. */
  baseline?: number;
  target?: number;
  weeklyTurns?: number;
  suggestedTarget?: number;
  suggestedWeeklyTurns?: number;
  /** The Monday the count below belongs to, `YYYY-MM-DD`. */
  week?: string;
  turnsUsed: number;
  extraTurns: number;
  /** The newest last. */
  points: OutcomePoint[];
  measuring: boolean;
  /** Why the last measurement failed, and how many in a row have. */
  failure?: string;
  failures: number;
}

/** What an outcome waits on the person for (outcome.rs `OutcomeAsk`). */
export type OutcomeAsk = "approveMeasure" | "setGoal" | "budgetSpent" | "reached" | "measureFailing";

const finite = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
/** A `u32`. */
const count = (v: unknown): number | undefined => (typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : undefined);
const text = (v: unknown): string | undefined => (typeof v === "string" && v.trim() !== "" ? v : undefined);
const time = (v: unknown): number | undefined => {
  const at = typeof v === "string" ? Date.parse(v) : NaN;
  return Number.isFinite(at) ? at : undefined;
};

/**
 * An outcome as a row or an `HiveOutcome` reply holds it; undefined for anything it can't be
 * told from (no id, title, command or side). A point that can't be read costs the point.
 */
export function parseOutcome(sessionId: string, value: unknown): HiveOutcome | undefined {
  if (sessionId === "" || typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const f = value as Record<string, unknown>;
  const proposedAt = time(f.proposedAt);
  if (typeof f.id !== "string" || f.id === "" || typeof f.title !== "string" || typeof f.command !== "string" || typeof f.status !== "string" || proposedAt === undefined) return undefined;
  if (f.better !== "lower" && f.better !== "higher") return undefined;
  const points: OutcomePoint[] = [];
  for (const raw of Array.isArray(f.points) ? (f.points as unknown[]) : []) {
    const p = (typeof raw === "object" && raw !== null ? raw : {}) as Record<string, unknown>;
    const at = time(p.at);
    const v = finite(p.value);
    if (at !== undefined && v !== undefined) points.push({ at, value: v });
  }
  const out: HiveOutcome = {
    sessionId,
    id: f.id,
    title: f.title,
    better: f.better,
    status: f.status === "proposed" || f.status === "tracking" || f.status === "active" || f.status === "reached" ? f.status : "other",
    command: f.command,
    every: f.every === "hour" || f.every === "week" ? f.every : "day",
    timeoutSecs: count(f.timeoutSecs) ?? DEFAULT_MEASURE_SECS,
    proposedAt,
    turnsUsed: count(f.turnsUsed) ?? 0,
    extraTurns: count(f.extraTurns) ?? 0,
    points: points.slice(-MAX_POINTS),
    measuring: f.measuring === true,
    failures: count(f.failures) ?? 0,
  };
  const unit = text(f.unit);
  if (unit !== undefined) out.unit = unit;
  const why = text(f.why);
  if (why !== undefined) out.why = why;
  const failure = text(f.failure);
  if (failure !== undefined) out.failure = failure;
  if (typeof f.week === "string" && /^\d{4}-\d{2}-\d{2}$/.test(f.week)) out.week = f.week;
  for (const key of ["baseline", "target", "suggestedTarget"] as const) {
    const v = finite(f[key]);
    if (v !== undefined) out[key] = v;
  }
  for (const key of ["weeklyTurns", "suggestedWeeklyTurns"] as const) {
    const v = count(f[key]);
    if (v !== undefined) out[key] = v;
  }
  return out;
}

// ───────────────────────────── days ─────────────────────────────

const pad = (n: number): string => String(n).padStart(2, "0");
/** The day `ms` is in, on this computer's calendar, `YYYY-MM-DD`. */
export function dayOf(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** The Monday of the week `day` (`YYYY-MM-DD`) is in. */
export function weekOf(day: string): string {
  const at = new Date(`${day}T00:00:00Z`);
  at.setUTCDate(at.getUTCDate() - ((at.getUTCDay() + 6) % 7));
  return at.toISOString().slice(0, 10);
}

// ───────────────────────────── the rules ─────────────────────────────

export const latestValue = (o: HiveOutcome): number | undefined => o.points[o.points.length - 1]?.value;

/** This week's budget, with what was added to it; undefined before the person set one. */
export const budgetOf = (o: HiveOutcome): number | undefined => (o.weeklyTurns === undefined ? undefined : o.weeklyTurns + o.extraTurns);

/** The turns used in the week `today` is in: the count of another week is no count. */
export const turnsUsed = (o: HiveOutcome, today: string): number => (o.week !== undefined && o.week === weekOf(today) ? o.turnsUsed : 0);

export function budgetSpent(o: HiveOutcome, today: string): boolean {
  const budget = budgetOf(o);
  return budget !== undefined && turnsUsed(o, today) >= budget;
}

/** Whether `value` meets the target. */
export const metBy = (o: Pick<HiveOutcome, "target" | "better">, value: number): boolean =>
  o.target !== undefined && (o.better === "lower" ? value <= o.target : value >= o.target);

/** What it waits on the person for. */
export function outcomeAsk(o: HiveOutcome, today: string): OutcomeAsk | undefined {
  if (o.status === "proposed") return "approveMeasure";
  if (o.status === "other") return undefined;
  if (o.failures >= FAILURES_BEFORE_ASKING) return "measureFailing";
  if (o.status === "tracking") return o.baseline !== undefined ? "setGoal" : undefined;
  if (o.status === "active") return budgetSpent(o, today) ? "budgetSpent" : undefined;
  return "reached";
}

/** At most two decimals, none that say nothing, thousands apart, and the unit: "8", "4.2%", "310 ms". */
export function formatValue(value: number, unit?: string): string {
  if (!Number.isFinite(value)) return "—";
  // From 1e15 on, a number has no decimals to round, and times 100 it could pass the largest one.
  const abs = Math.abs(value);
  const rounded = abs < 1e15 ? Math.round(abs * 100) / 100 : abs;
  const fixed = rounded < 1e21 ? rounded.toFixed(2) : BigInt(rounded).toString();
  const [whole = "0", decimals = ""] = fixed.split(".");
  const kept = decimals.replace(/0+$/, "");
  const number = `${value < 0 && rounded !== 0 ? "-" : ""}${whole.replace(/\B(?=(\d{3})+$)/g, ",")}${kept !== "" ? `.${kept}` : ""}`;
  const u = unit?.trim() ?? "";
  return u === "" ? number : u === "%" ? `${number}%` : `${number} ${u}`;
}

export const outcomeValue = (o: Pick<HiveOutcome, "unit">, value: number): string => formatValue(value, o.unit);

/** `outcomeAsk` as the line a view shows. */
export function askLine(o: HiveOutcome, today: string): string | undefined {
  switch (outcomeAsk(o, today)) {
    case "approveMeasure":
      return `Track “${o.title}”? See how it’s measured first.`;
    case "setGoal": {
      const now = latestValue(o) ?? o.baseline;
      return now === undefined ? undefined : `${o.title}: ${outcomeValue(o, now)} now. Set where it should get to.`;
    }
    case "budgetSpent":
      return `${o.title}: this week’s ${budgetOf(o) ?? 0} turns are used. Work on it waits until Monday.`;
    case "reached": {
      const now = latestValue(o);
      return now === undefined ? undefined : `${o.title}: reached ${outcomeValue(o, now)}.`;
    }
    case "measureFailing":
      return `${o.title}: the last ${o.failures} measurements failed.`;
    default:
      return undefined;
  }
}

/** "target 5 or less". */
export const targetWords = (o: HiveOutcome): string | undefined =>
  o.target === undefined ? undefined : `target ${outcomeValue(o, o.target)} ${o.better === "lower" ? "or less" : "or more"}`;

/** The line under the title: "8 · from 14 · target 5 or less". */
export function progressLine(o: HiveOutcome): string | undefined {
  const now = latestValue(o);
  if (now === undefined) return undefined;
  const parts = [outcomeValue(o, now)];
  if (o.baseline !== undefined && o.points.length > 1) parts.push(`from ${outcomeValue(o, o.baseline)}`);
  const target = targetWords(o);
  if (target !== undefined) parts.push(target);
  return parts.join(" · ");
}

/** "31 of 60 turns this week". */
export function budgetLine(o: HiveOutcome, today: string): string | undefined {
  const budget = budgetOf(o);
  return budget === undefined ? undefined : `${turnsUsed(o, today)} of ${budget} turns this week`;
}

/** "every day" (`MeasureEvery::words`). */
export const everyWords = (every: MeasureEvery): string => `every ${every}`;

// ───────────────────────────── what the person sends ─────────────────────────────

/**
 * A character that can't be seen, reorders text or passes for a space: a person approves what
 * they see. By Unicode property; outcome.rs `unseen` lists the same characters as ranges.
 */
const UNSEEN = /(?![\n\t ])[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Zs}\p{Default_Ignorable_Code_Point}\u{2800}]/u;

/** Why `command` can't be tracked, or undefined (outcome.rs `check_command`). */
export function commandProblem(command: string): string | undefined {
  const trimmed = command.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
  if (trimmed === "") return "Say which command measures it.";
  if (Array.from(trimmed).length > OUTCOME_COMMAND_CHARS) {
    return `The command can be at most ${OUTCOME_COMMAND_CHARS} characters long. Put it in a script in the project and run that.`;
  }
  return UNSEEN.test(trimmed) ? "The command has characters that can’t be seen." : undefined;
}

/** The largest number a target may be, either way (outcome.rs `MAX_VALUE`). */
export const MAX_VALUE = 1e15;

export const TARGET_NOT_A_NUMBER = "The target must be a number.";

/** What a number field holds: commas between digits and a trailing "%" dropped; undefined when it isn't one. */
export function readNumber(typed: string): number | undefined {
  const digits = oneLine(typed).replace(/%$/, "").replace(/,(?=\d{3}(\D|$))/g, "").trim();
  if (!/^[+-]?(\d+\.?\d*|\.\d+)$/.test(digits)) return undefined;
  const n = Number(digits);
  return Math.abs(n) <= MAX_VALUE ? n : undefined;
}

/** A weekly budget as it is kept (outcome.rs `clean_weekly_turns`). */
export const cleanWeeklyTurns = (turns: number | undefined): number => Math.min(MAX_WEEKLY_TURNS, Math.max(1, Math.trunc(turns ?? DEFAULT_WEEKLY_TURNS)));

/** A time limit as it is kept: 1 to 600 seconds. */
export const cleanMeasureSecs = (secs: number | undefined): number => Math.min(MAX_MEASURE_SECS, Math.max(1, Math.trunc(secs ?? DEFAULT_MEASURE_SECS)));

/** What the person's answers to an outcome are on the wire (rpc `HiveOutcome {action}`). */
export type OutcomeAction =
  | { kind: "setGoal"; id: string; target: number; weeklyTurns: number }
  | { kind: "addTurns"; id: string; turns: number }
  | { kind: "measureNow"; id: string }
  | { kind: "end"; id: string };

/** What "Track it" sends: exactly what the dialog shows. */
export interface OutcomeApproval {
  id: string;
  command: string;
  every: MeasureEvery;
  timeoutSecs: number;
  /** The folder the dialog says it runs in, when this view knows it: the host refuses for another. */
  folder?: string;
}

/** What "Track a number…" puts in the bug's composer. */
export const TRACK_PREFILL = "Propose one number for you to work on: what it is, the command that measures it, and where it could get to.";

// ───────────────────────────── its line in "Needs you" ─────────────────────────────

/** What an outcome waits on the person for, as one line of "Needs you". */
export interface OutcomeNeed {
  kind: "outcome";
  ask: OutcomeAsk;
  text: string;
  outcome: HiveOutcome;
}

/** What `outcome` asks at `now`; undefined when it asks nothing. */
export function outcomeNeed(outcome: HiveOutcome | undefined, now: number): OutcomeNeed | undefined {
  if (!outcome) return undefined;
  const ask = outcomeAsk(outcome, dayOf(now));
  const text = askLine(outcome, dayOf(now));
  return ask !== undefined && text !== undefined ? { kind: "outcome", ask, text, outcome } : undefined;
}

/** When it began to ask, as far as its row says; undefined for an ask no time is kept for. */
export function askedAt({ ask, outcome }: Pick<OutcomeNeed, "ask" | "outcome">): number | undefined {
  if (ask === "approveMeasure") return outcome.proposedAt;
  return ask === "setGoal" || ask === "reached" ? outcome.points[outcome.points.length - 1]?.at : undefined;
}
