// "@Scout" in a composer (H16; crates/ui/src/shell/hive/handoff.rs, composer/hive_mention.rs):
// which bugs the "@" list offers, and what a send with a bug chip does instead of sending to
// the session: the message goes to the bug as a hand-off, queued for its turn's end.

import { userError, type Backend } from "../../lib/backend/backend";
import { sortBugs, type Species } from "../../lib/model/hive";
import { handoffMessage, mentionedBug, onlyChips } from "../../lib/model/hive-handoff";
import { isThread, threadBug } from "../../lib/model/hive-threads";
import type { WorkspaceSnapshot } from "../../lib/model/view";
import { toast, toastError } from "../primitives/toast-store";
import { bugName } from "./logic";

export interface BugMentionRow {
  chatId: string;
  name: string;
  species: Species;
  hue?: number;
}

/** At most this many bugs in the "@" list. */
export const BUG_ROWS_MAX = 5;

/**
 * The bugs the "@" list offers for `query` (hive_mention.rs `bug_rows`): every bug whose
 * session this view knows, the oldest first, whose name holds the query (any case); none when
 * the query has a `/` or `.` (a path). Leaves out the bug the composer is (`own`) and the bug
 * `own` is a conversation of.
 */
export function bugRows(ws: Pick<WorkspaceSnapshot, "hive" | "hiveThreads" | "byId">, own: string | undefined, query: string): BugMentionRow[] {
  if (query.includes("/") || query.includes(".")) return [];
  const q = query.toLowerCase();
  const ownBug = own !== undefined ? threadBug(ws, own) : undefined;
  const rows: BugMentionRow[] = [];
  for (const bug of sortBugs(ws.hive)) {
    if (bug.sessionId === own || bug.sessionId === ownBug) continue;
    const s = ws.byId.get(bug.sessionId);
    if (!s) continue;
    const name = bugName(s);
    if (!name.toLowerCase().includes(q)) continue;
    rows.push({ chatId: bug.sessionId, name, species: bug.species, ...(bug.hue !== undefined ? { hue: bug.hue } : {}) });
    if (rows.length === BUG_ROWS_MAX) break;
  }
  return rows;
}

/** Thrown when there is nothing to hand over: the draft stays and nothing is said. */
export class NothingToHand extends Error {}

/**
 * Hand `text` to the bug its first chip names, when it has one; resolves false when it has
 * none (send as usual). `source` is the session the composer belongs to; none from the
 * new-session canvas. Refusals are sentences, thrown before anything is sent.
 */
export async function handOff(backend: Backend, text: string, opts: { source?: string; attachments: number }): Promise<boolean> {
  const bug = mentionedBug(text);
  // A chip naming the composer's own session is an ordinary message (hive_mention.rs `submit_hive_handoff`).
  if (!bug || bug.chatId === opts.source) return false;
  if (opts.attachments > 0) throw new Error(`Images, files and comments can’t go to ${bug.name} yet. Send them in the session.`);
  if (onlyChips(text)) throw new NothingToHand();
  const ws = backend.workspace.get();
  if (!ws.hive.some((b) => b.sessionId === bug.chatId) || !ws.byId.has(bug.chatId)) throw new Error(`${bug.name} isn’t in the Hive any more`);
  const from = opts.source !== undefined ? ws.byId.get(opts.source) : undefined;
  const message = handoffMessage(text, from ? { title: from.chat.title ?? "", chatId: from.id } : undefined);
  try {
    await backend.session(bug.chatId).queueMessage({ text: message });
  } catch (e) {
    throw userError(`send this to ${bug.name}`, e);
  }
  // Offered only for a session of its own (top level, not settled, not a bug or a conversation).
  const movable = from !== undefined && from.topLevel && !from.settled && !ws.hive.some((b) => b.sessionId === from.id) && !isThread(ws, from.id);
  toast(`Sent to ${bug.name}`, movable ? { action: { label: `Move this session to ${bug.name}’s crew`, run: () => void backend.hive.adopt(from.id, bug.chatId).catch(toastError) } } : {});
  return true;
}
