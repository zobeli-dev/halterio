import type { WorkspaceSnapshot } from "../../lib/model/view";
import { hiveRows, type BugRow } from "../hive/logic";
import { matchesSession } from "./model";

/** Search the whole crew, including rows behind “more”. A lead can be shown for context
 * without becoming a result. Keep the unfiltered list for the Hive-wide pause action. */
export function sidebarHive(ws: WorkspaceSnapshot, projectKey: string | undefined, tokens: readonly string[]) {
  const all = hiveRows(ws, projectKey, tokens.length ? "all" : "summary");
  const matches: string[] = [];
  if (tokens.length === 0) return { all, rows: all, matches };

  const hit = (chatId: string, title: string) => {
    const session = ws.byId.get(chatId);
    if (!session || !matchesSession(session, tokens, title)) return false;
    matches.push(chatId);
    return true;
  };
  const rows: BugRow[] = [];
  for (const row of all) {
    const lead = hit(row.chatId, row.name);
    const threads = row.threads.filter((t) => hit(t.chatId, t.title));
    const crew = row.crew.filter((c) => hit(c.chatId, c.title));
    if (lead || threads.length || crew.length) rows.push({ ...row, threads, crew });
  }
  return { all, rows, matches };
}
