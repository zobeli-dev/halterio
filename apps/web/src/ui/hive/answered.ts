// Answering from the list (H10, docs/design/hive.md §6; crates/ui/src/shell/hive/answer.rs):
// what this tab sent for a "Needs you" line, so the chosen button stays lit, the line says
// "Sent: …" and its buttons take no second tap until the lead has had its turn with it.
//
// Kept in memory for the tab's life, by bug and line (case and spacing aside), never stored:
// - it goes when the line leaves the row;
// - while the answer is on its way (no reply yet, or its queue row isn't a message of the
//   bug's transcript yet) it stays, and the row's `needsAt` it last saw moves along;
// - once its message is in the transcript (or the reply named no row), it goes when the row's
//   `needsAt` differs from that one while the bug isn't working.
// Where the transcript can't be seen (the bug isn't the open session), an entry is kept as it is.

import { needKey, oneLine } from "../../lib/model/hive-needs";

/** A line's words (already without its answers) as a key: case and spacing aside (answer.rs `key`). */
const textKey = (text: string): string => oneLine(text).toLowerCase();
import type { ChatIndicator } from "../../lib/model/types";
import { createStore } from "../../lib/store";

export type Delivery = { kind: "sending" } | { kind: "queued"; id: string } | { kind: "delivered" };

export interface Sent {
  choice: string;
  /** The row's `needsAt` while the answer was still on its way. */
  needsAt: number | undefined;
  at: Delivery;
}

/** By bug, then by line key. */
export type Answered = ReadonlyMap<string, ReadonlyMap<string, Sent>>;

/** What the bug's row and session say now. */
export interface BugNow {
  /** The row's lines. */
  needs: readonly string[];
  needsAt?: number;
  indicator: ChatIndicator;
  /** The bug's transcript's message ids, when this tab can see them. */
  transcriptIds?: ReadonlySet<string>;
}

/** `bug`'s entries after `now` (answer.rs `prune_answered`). The same map when nothing changed. */
export function prune(entries: ReadonlyMap<string, Sent>, now: BugNow): ReadonlyMap<string, Sent> {
  if (entries.size === 0) return entries;
  const lines = new Set(now.needs.map(needKey));
  const working = now.indicator === "working";
  const out = new Map<string, Sent>();
  let changed = false;
  for (const [line, sent] of entries) {
    if (!lines.has(line)) {
      changed = true;
      continue;
    }
    let next = sent;
    if (next.at.kind === "queued" && now.transcriptIds?.has(next.at.id) === true) next = { ...next, at: { kind: "delivered" } };
    if (next.at.kind !== "delivered") {
      // Still on its way: whatever the lead does meanwhile isn't its turn with this answer.
      if ((now.transcriptIds !== undefined || next.at.kind === "sending") && next.needsAt !== now.needsAt) next = { ...next, needsAt: now.needsAt };
      out.set(line, next);
      if (next !== sent) changed = true;
      continue;
    }
    if (working || next.needsAt === now.needsAt) {
      out.set(line, next);
      if (next !== sent) changed = true;
    } else changed = true;
  }
  return changed ? out : entries;
}

/** How a line's buttons are drawn (answer.rs `Choices`). */
export type Choices = { kind: "open" } | { kind: "asking" } | { kind: "sent"; choice: string };

export function choicesState(entries: ReadonlyMap<string, Sent> | undefined, text: string, bugIndicator: ChatIndicator): Choices {
  const sent = entries?.get(textKey(text));
  if (sent) return { kind: "sent", choice: sent.choice };
  if (bugIndicator === "awaitingInput") return { kind: "asking" };
  return { kind: "open" };
}

/** This tab's answers. */
export const answered = createStore<Answered>(new Map());

function update(bug: string, change: (entries: ReadonlyMap<string, Sent>) => ReadonlyMap<string, Sent>): void {
  answered.update((all) => {
    const was = all.get(bug) ?? new Map<string, Sent>();
    const next = change(was);
    if (next === was) return all;
    const out = new Map(all);
    if (next.size === 0) out.delete(bug);
    else out.set(bug, next);
    return out;
  });
}

export function pruneAnswered(bug: string, now: BugNow): void {
  if (!answered.get().has(bug)) return;
  update(bug, (entries) => prune(entries, now));
}

/** A tap: on its way. */
export function markSending(bug: string, text: string, choice: string, needsAt: number | undefined): void {
  update(bug, (entries) => new Map(entries).set(textKey(text), { choice, needsAt, at: { kind: "sending" } }));
}

/** The host took it as queue row `id` (none: it is as good as delivered). */
export function markQueued(bug: string, text: string, id: string | undefined): void {
  update(bug, (entries) => {
    const key = textKey(text);
    const sent = entries.get(key);
    if (!sent) return entries;
    return new Map(entries).set(key, { ...sent, at: id !== undefined ? { kind: "queued", id } : { kind: "delivered" } });
  });
}

/** It failed: the buttons come back. */
export function forget(bug: string, text: string): void {
  update(bug, (entries) => {
    const key = textKey(text);
    if (!entries.has(key)) return entries;
    const out = new Map(entries);
    out.delete(key);
    return out;
  });
}
