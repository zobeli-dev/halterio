// A bug's notes tidied at night (H14, docs/design/hive.md §6): the bug menu's switch and the
// words on the NOTES.md card ("Tidied today · 18 KB → 7 KB"). Word for word with
// crates/ui/src/shell/hive/tidy.rs (`tidy_label`, `kb`, `tidy_line_in`, `tidy_note_in`,
// `card_lines_for`, `card_note_for`); its tests are the vectors in hive-tidy.test.ts.

import { cardLines, type HomeFile } from "./hive";

/** When and how much its host's last tidy-up changed (`HomeTidy`, the listing's `tidied`). */
export interface HomeTidy {
  atMs: number;
  before: number;
  after: number;
}

/** The `tidied` of a listed file, when it reads as one. */
export function parseTidy(value: unknown): HomeTidy | undefined {
  if (!value || typeof value !== "object") return undefined;
  const v = value as Record<string, unknown>;
  const num = (x: unknown) => (typeof x === "number" && Number.isFinite(x) ? x : undefined);
  const atMs = num(v.atMs);
  const before = num(v.before);
  const after = num(v.after);
  return atMs !== undefined && before !== undefined && after !== undefined ? { atMs, before, after } : undefined;
}

/** The bug menu's switch: what clicking it does. */
export const tidyLabel = (on: boolean): string => (on ? "Stop tidying its notes" : "Tidy its notes at night");

/** A size as a person reads it: "18 KB", "under 1 KB". */
export const kb = (bytes: number): string => (bytes < 1024 ? "under 1 KB" : `${Math.floor((bytes + 512) / 1024)} KB`);

/** Midnight of `ms`'s day, in this browser's zone. */
const dayOf = (ms: number): number => {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
};

/** "today", "yesterday" or "3d ago", by the dates here. */
function when(tidied: HomeTidy, nowMs: number): string {
  const days = Math.round((dayOf(nowMs) - dayOf(tidied.atMs)) / 86_400_000);
  return days <= 0 ? "today" : days === 1 ? "yesterday" : `${days}d ago`;
}

/** The card's first line for a tidied NOTES.md. */
export const tidyLine = (tidied: HomeTidy, nowMs: number): string => `Tidied ${when(tidied, nowMs)} · ${kb(tidied.before)} → ${kb(tidied.after)}`;

/** What the card's note adds: "tidied today". */
export const tidyNote = (tidied: HomeTidy, nowMs: number): string => `tidied ${when(tidied, nowMs)}`;

/** A card's lines: a tidied NOTES.md says so first. */
export function cardLinesFor(file: Pick<HomeFile, "preview" | "tidied">, nowMs: number): string[] {
  const lines = cardLines(file.preview);
  return file.tidied ? [tidyLine(file.tidied, nowMs), ...lines.slice(0, 2)] : lines;
}

/** A card's note, with the tidy-up after it ("4h · tidied today"). */
export function cardNoteFor(note: string, file: Pick<HomeFile, "preview" | "tidied">, nowMs: number): string {
  if (!file.tidied) return note;
  return note === "" ? tidyNote(file.tidied, nowMs) : `${note} · ${tidyNote(file.tidied, nowMs)}`;
}
