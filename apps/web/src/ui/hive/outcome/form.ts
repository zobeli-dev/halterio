// What the outcome dialogs check and send. Pure.

import { DEFAULT_WEEKLY_TURNS, MAX_MEASURE_SECS, MAX_WEEKLY_TURNS, TARGET_NOT_A_NUMBER, commandProblem, metBy, readNumber, type HiveOutcome, type MeasureEvery, type OutcomeApproval } from "../../../lib/model/hive-outcome";
import type { BackendError } from "../../../lib/backend/errors";
import type { WorkspaceSnapshot } from "../../../lib/model/view";
import type { Chat } from "../../../lib/model/types";

export interface ApproveForm {
  command: string;
  every: MeasureEvery;
  /** As typed. */
  timeoutSecs: string;
}

export const approveForm = (o: HiveOutcome): ApproveForm => ({ command: o.command, every: o.every, timeoutSecs: String(o.timeoutSecs) });

/**
 * Where the bug's host runs it: its project's folder, or its own when it has no project
 * (hive_outcome.rs `project_folder`). Not where its session works, which may be a worktree.
 * Undefined when this view doesn't know.
 */
export function outcomeFolder(ws: Pick<WorkspaceSnapshot, "projects">, chat: Pick<Chat, "spaceId" | "cwd">): string | undefined {
  const folder = chat.spaceId === undefined ? chat.cwd : ws.projects.flatMap((p) => p.spaces).find((s) => s.id === chat.spaceId)?.path;
  return folder === "" ? undefined : folder;
}

const whole = (typed: string, max: number): number | undefined => {
  const n = readNumber(typed);
  return n !== undefined && Number.isInteger(n) && n >= 1 && n <= max ? n : undefined;
};

/** What "Track it" sends, or why it can't yet. The command is the field's text to the letter: never trimmed, joined or tidied. */
export function approvalOf(o: Pick<HiveOutcome, "id">, form: ApproveForm): { approval: OutcomeApproval } | { problem: string } {
  const problem = commandProblem(form.command);
  if (problem !== undefined) return { problem };
  const timeoutSecs = whole(form.timeoutSecs, MAX_MEASURE_SECS);
  if (timeoutSecs === undefined) return { problem: `The time limit is 1 to ${MAX_MEASURE_SECS} seconds.` };
  return { approval: { id: o.id, command: form.command, every: form.every, timeoutSecs } };
}

export interface GoalForm {
  target: string;
  weeklyTurns: string;
}

/** What it has now, else what the bug suggests, else an empty target and 60 turns. */
export const goalForm = (o: HiveOutcome): GoalForm => ({
  target: String(o.target ?? o.suggestedTarget ?? ""),
  weeklyTurns: String(o.weeklyTurns ?? o.suggestedWeeklyTurns ?? DEFAULT_WEEKLY_TURNS),
});

export function goalOf(form: GoalForm): { target: number; weeklyTurns: number } | { problem: string } {
  const target = readNumber(form.target);
  if (target === undefined) return { problem: TARGET_NOT_A_NUMBER };
  const weeklyTurns = whole(form.weeklyTurns, MAX_WEEKLY_TURNS);
  if (weeklyTurns === undefined) return { problem: `The weekly budget is 1 to ${MAX_WEEKLY_TURNS.toLocaleString("en-US")} turns.` };
  return { target, weeklyTurns };
}

/** Whether the number now already meets the target being typed. */
export const alreadyMet = (o: HiveOutcome, target: number, now: number | undefined): boolean => now !== undefined && metBy({ better: o.better, target }, now);

/** A refusal for missing `admin` is said as where to go; any other as it came. */
export const approveProblem = (error: unknown, computer: string): string =>
  (error as Partial<BackendError> | undefined)?.code === "scope"
    ? `This browser can’t approve commands on ${computer}. Open Halterio on ${computer} and approve it there.`
    : error instanceof Error && error.message !== ""
      ? error.message
      : "Couldn’t track the number. Try again.";
