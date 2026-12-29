// What needs the person, for a bug (docs/design/hive.md §5–§6; crates/ui/src/shell/hive/needs.rs):
// the "Needs you" lines of its digest, then the crew sessions that wait on an answer or
// failed. One thing is said once: a digest line that names a crew session (its title, four
// letters or more, whatever the case) stands for it, keeps the lead's words and opens that
// session, which isn't listed again. Pure.

import { needLine } from "../../lib/model/hive-needs";
import type { CrewRow } from "./logic";

/** One thing that needs the person. */
export type Need =
  /** A line of the bug's digest: its words, the answers it offers (and which one the bug suggests, H19), and the crew session it names. */
  | { kind: "digest"; text: string; choices: string[]; suggested?: number; crew?: string; from?: string }
  /** A crew session that waits on an answer or failed, which no line names. */
  | { kind: "crew"; row: CrewRow };

const crewNeeds = (row: CrewRow): boolean => row.status === "awaitingInput" || row.status === "errored";

/** The crew session `line` names: the longest title it contains, whatever the case. A title shorter than four letters names nothing. */
export function namedCrew(line: string, crew: readonly CrewRow[]): CrewRow | undefined {
  const lower = line.toLowerCase();
  let best: CrewRow | undefined;
  for (const row of crew) {
    const title = row.title.trim().toLowerCase();
    if (Array.from(title).length < 4 || !lower.includes(title)) continue;
    // Rust's `max_by_key`: the last of equals wins; byte length, as `row.title.len()`.
    if (best === undefined || new TextEncoder().encode(row.title).length >= new TextEncoder().encode(best.title).length) best = row;
  }
  return best;
}

/**
 * The digest's lines first, then the crew sessions that need the person and that no line
 * names (`merged_needs`). `from` (the row's `needsFrom`, H13) says which conversation listed
 * each line: a line another conversation listed carries that one's id (threads.rs `needs_from`).
 */
export function mergedNeeds(digest: readonly string[], crew: readonly CrewRow[], from?: { bug: string; ids: readonly string[] | undefined }): Need[] {
  const named = new Set<string>();
  const ids = from?.ids !== undefined && from.ids.length === digest.length ? from.ids : undefined;
  const needs: Need[] = digest.map((item, ix) => {
    const line = needLine(item);
    const row = namedCrew(line.text, crew);
    if (row) named.add(row.chatId);
    const by = ids?.[ix];
    return { kind: "digest", text: line.text, choices: line.choices, ...(line.suggested !== undefined ? { suggested: line.suggested } : {}), ...(row ? { crew: row.chatId } : {}), ...(by !== undefined && by !== from?.bug ? { from: by } : {}) };
  });
  for (const row of crew) if (crewNeeds(row) && !named.has(row.chatId)) needs.push({ kind: "crew", row });
  return needs;
}

/** The digest lines that don't stand for a crew session already waiting on the person: what the bug's row adds to its crew's count (`digest_only`). */
export function digestOnly(digest: readonly string[], crew: readonly CrewRow[]): number {
  return digest.filter((item) => namedCrew(needLine(item).text, crew)?.status !== "awaitingInput").length;
}
