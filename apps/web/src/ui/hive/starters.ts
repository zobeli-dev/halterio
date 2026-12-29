// A new bug's first jobs (H18, docs/design/hive.md §4): its template's lines as buttons under
// its first reply, until the person says something. Pure.

import { isKickoff } from "../../lib/model/hive";
import { findTemplate } from "../../lib/model/hive-templates";
import type { ChatIndicator, SessionMessageEntry } from "../../lib/model/types";

const saidByPerson = (e: Pick<SessionMessageEntry, "role" | "parts">): boolean => e.role === "user" && !e.parts.some((p) => p.kind === "text" && isKickoff(p.text));

export function startersToShow(input: { template: string | undefined; entries: readonly Pick<SessionMessageEntry, "role" | "parts">[]; pendingSends: number; queued: number; indicator: ChatIndicator | undefined }): readonly string[] {
  const starters = findTemplate(input.template)?.starters ?? [];
  if (starters.length === 0 || input.pendingSends > 0 || input.queued > 0) return [];
  // At rest: not working, not waiting on an answer, not failed.
  if (input.indicator !== "idle" && input.indicator !== "completed") return [];
  if (input.entries.some(saidByPerson)) return [];
  return input.entries.some((e) => e.role === "assistant" && e.parts.some((p) => p.kind === "text" && p.text.trim() !== "")) ? starters : [];
}
