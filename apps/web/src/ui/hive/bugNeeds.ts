// Everything a bug needs the person for, for the Overview and the Hive page (H19, H20,
// docs/design/hive.md §5, §10): its outcome's ask first, then its digest's lines that still
// ask (./needs.ts), then its crew that wait or failed; and apart, the lines the person put off
// or let go. The one place both views, the sidebar's count and the notifications agree on
// what is open. Pure.

import type { HiveBug } from "../../lib/model/hive";
import { hiddenBy, needLine, needPullUrl } from "../../lib/model/hive-needs";
import { outcomeNeed, type HiveOutcome, type OutcomeAsk, type OutcomeNeed } from "../../lib/model/hive-outcome";
import type { SessionView, WorkspaceSnapshot } from "../../lib/model/view";
import { safeUrl } from "../../lib/url";
import { bugThreads, threadTitle } from "../../lib/model/hive-threads";
import { crewRow, crewUnion, type CrewRow } from "./logic";
import { mergedNeeds } from "./needs";

export type LineNeed = {
  kind: "digest";
  /** The line as the row lists it: what "Later" names. */
  item: string;
  text: string;
  choices: string[];
  suggested?: number;
  /** The crew session it names. */
  crew?: string;
  /** The conversation that listed it (H13), where it is answered. */
  from?: string;
  /** The pull request it names, when the bug or its crew has linked it. */
  pull?: string;
};
/** The bug's own session, or one of its conversations, waits on the answer to a question it asked there. */
export type QuestionNeed = { kind: "question"; chatId: string; thread?: string };
export type BugNeed = OutcomeNeed | LineNeed | { kind: "crew"; row: CrewRow } | QuestionNeed;

/** A line the person put off, or let go. */
export interface HiddenLine {
  item: string;
  text: string;
  /** When it comes back; undefined: let go. */
  until?: number;
}

export interface BugNeeds {
  chatId: string;
  needs: BugNeed[];
  putOff: HiddenLine[];
}

type Ws = Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads" | "hiveOutcomes" | "now">;

/** The bug's lines that still ask, and who listed each of them, side by side. */
export function openLines(bug: Pick<HiveBug, "needs" | "needsFrom" | "snoozed">, now: number): { items: string[]; from: string[] | undefined } {
  const all = bug.needs ?? [];
  const from = bug.needsFrom?.length === all.length ? bug.needsFrom : undefined;
  const open = all.flatMap((item, ix) => (hiddenBy(item, bug.snoozed, now) === undefined ? [ix] : []));
  return { items: open.map((ix) => all[ix] as string), from: from ? open.map((ix) => from[ix] as string) : undefined };
}

/** The pull requests linked to the bug, its conversations and their crew, the settled ones too. */
export function linkedPulls(ws: Pick<Ws, "byId" | "hiveThreads">, bugId: string): string[] {
  const urls = new Set<string>();
  const add = (s: SessionView | undefined) => {
    if (!s) return;
    if (s.pullRequest) urls.add(s.pullRequest.url);
    if (s.pullRequestUrl !== undefined) urls.add(s.pullRequestUrl);
    for (const link of s.pullRequestLinks ?? []) urls.add(link.url);
  };
  for (const id of [bugId, ...ws.hiveThreads.filter((t) => t.bugId === bugId).map((t) => t.sessionId)]) {
    const s = ws.byId.get(id);
    add(s);
    for (const child of s?.sideChats.childIds ?? []) add(ws.byId.get(child));
  }
  return [...urls];
}

/** The questions `bugId` and its conversations wait on, for the Hive page: beside its Overview the session shows its own (page.rs `Question`). */
export function bugQuestions(ws: Pick<Ws, "byId" | "hive" | "hiveThreads">, bugId: string): QuestionNeed[] {
  const own: QuestionNeed[] = ws.byId.get(bugId)?.indicator === "awaitingInput" ? [{ kind: "question", chatId: bugId }] : [];
  return [...own, ...bugThreads(ws, bugId).flatMap((t): QuestionNeed[] => (t.indicator === "awaitingInput" ? [{ kind: "question", chatId: t.id, thread: threadTitle(t) }] : []))];
}

/** `outcome` is the one the Overview asked the host for, when no row says one. */
export function bugNeeds(ws: Ws, bugId: string, outcome: HiveOutcome | undefined = ws.hiveOutcomes.find((o) => o.sessionId === bugId)): BugNeeds {
  const bug = ws.hive.find((b) => b.sessionId === bugId);
  if (!bug) return { chatId: bugId, needs: [], putOff: [] };
  const crew = crewUnion(ws, bugId).map((s) => crewRow(s, ws.now));
  const open = openLines(bug, ws.now);
  let linked: string[] | undefined;
  const lines = mergedNeeds(open.items, crew, { bug: bugId, ids: open.from }).map((need, ix): BugNeed => {
    if (need.kind === "crew") return need;
    // The digest's lines come first and in their order, so they stand beside `items`.
    const pull = safeUrl(needPullUrl(need.text, (linked ??= linkedPulls(ws, bugId))));
    return { ...need, item: open.items[ix] as string, ...(pull !== undefined ? { pull } : {}) };
  });
  const ask = outcomeNeed(outcome, ws.now);
  const putOff = (bug.needs ?? []).flatMap((item): HiddenLine[] => {
    const by = hiddenBy(item, bug.snoozed, ws.now);
    return by ? [{ item, text: needLine(item).text, ...(by.untilMs !== undefined ? { until: by.untilMs } : {}) }] : [];
  });
  return { chatId: bugId, needs: ask ? [ask, ...lines] : lines, putOff };
}

/** The buttons an outcome's line has, the first one filled. Approving is never one of them: "Review…" opens the dialog that shows the command. */
export type AskButton = "review" | "decline" | "setGoal" | "newTarget" | "addTurns" | "measure" | "end";
export const ASK_BUTTONS: Readonly<Record<OutcomeAsk, readonly AskButton[]>> = {
  approveMeasure: ["review", "decline"],
  setGoal: ["setGoal", "end"],
  budgetSpent: ["addTurns", "setGoal"],
  reached: ["newTarget", "end"],
  measureFailing: ["measure", "end"],
};
export const ASK_BUTTON_LABEL: Readonly<Record<AskButton, string>> = {
  review: "Review…",
  decline: "No thanks",
  setGoal: "Set goal…",
  newTarget: "New target…",
  addTurns: "Add 20 turns",
  measure: "Measure again",
  end: "End outcome…",
};
/** With a goal already, "Set goal…" changes it. */
export const askButtonLabel = (button: AskButton, o: Pick<HiveOutcome, "target">): string => (button === "setGoal" && o.target !== undefined ? "Edit goal…" : ASK_BUTTON_LABEL[button]);
