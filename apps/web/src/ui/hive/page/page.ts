// What the Hive page lists (H21, docs/design/hive.md §4): every bug the sidebar does, the ones
// that need the person first or in the sidebar's order, and what each card says. Pure.

import type { BugNeeds } from "../bugNeeds";
import { bugNeeds, bugQuestions } from "../bugNeeds";
import { hiveRows, type BugRow, type CrewRow } from "../logic";
import { budgetLine, budgetOf, budgetSpent, dayOf, progressLine, turnsUsed } from "../../../lib/model/hive-outcome";
import type { WorkspaceSnapshot } from "../../../lib/model/view";

export type PageOrder = "needs" | "sidebar";
export const isPageOrder = (v: unknown): v is PageOrder => v === "needs" || v === "sidebar";
/** Crew lines on a card. */
export const CARD_CREW = 3;

export interface BugCard {
  row: BugRow;
  crew: CrewRow[];
  /** Crew and conversations beyond those listed. */
  more: number;
  /** Where it is paused: what waits (`held`). */
  paused: boolean;
  outcome?: { title: string; line: string | undefined; budget?: { line: string; share: number; spent: boolean } };
}

export interface HivePageModel {
  cards: BugCard[];
  needs: BugNeeds[];
  /** Every open line, across the bugs. */
  count: number;
}

export function hivePage(ws: WorkspaceSnapshot, order: PageOrder): HivePageModel {
  const today = dayOf(ws.now);
  const all = hiveRows(ws).map((row) => {
    const needs = bugNeeds(ws, row.chatId);
    return { row, needs: { ...needs, needs: [...bugQuestions(ws, row.chatId), ...needs.needs] } };
  });
  // The sort is stable: within each half, the sidebar's order.
  const sorted = order === "needs" ? [...all].sort((a, b) => Number(b.needs.needs.length > 0) - Number(a.needs.needs.length > 0)) : all;
  const cards = sorted.map(({ row }): BugCard => {
    const o = ws.hiveOutcomes.find((x) => x.sessionId === row.chatId);
    const line = o ? budgetLine(o, today) : undefined;
    const budget = o ? budgetOf(o) : undefined;
    return {
      row,
      crew: row.crew.slice(0, CARD_CREW),
      more: row.more + Math.max(0, row.crew.length - CARD_CREW),
      paused: ws.byId.get(row.chatId)?.bug?.paused === true,
      ...(o
        ? {
            outcome: {
              title: o.title,
              // One not approved yet has no number to show, only its name.
              line: progressLine(o),
              ...(line !== undefined && budget !== undefined ? { budget: { line, share: budget > 0 ? Math.min(1, turnsUsed(o, today) / budget) : 1, spent: budgetSpent(o, today) } } : {}),
            },
          }
        : {}),
    };
  });
  const needs = sorted.map((x) => x.needs);
  return { cards, needs, count: needs.reduce((n, b) => n + b.needs.length, 0) };
}
