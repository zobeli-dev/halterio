// What this tab just did to a bug that only its row will say (H19, H20): a line put off, and
// the outcome its host answered an action with. Shown at once, over the registry's rows, and
// forgotten when the row says so, when the write fails, or a while after it returned: the
// row stands then, whatever it says.

import type { HiveBug } from "../../model/hive";
import type { NeedSnooze } from "../../model/hive-needs";
import type { HiveOutcome } from "../../model/hive-outcome";

/** How long a write that returned is shown while the registry hasn't caught up. */
export const LOCAL_FOR_MS = 15_000;

interface Local<T> {
  want: T;
  /** The row's own value when this was first shown: any other later means the registry moved on. */
  over?: string;
  /** When to stop, once the write returned. */
  until?: number;
}

const text = (v: unknown): string => JSON.stringify(v ?? null);

/** Whether `local` still stands over a row that says `have`. */
function stands<T>(local: Local<T>, have: string, now: number): boolean {
  local.over ??= have;
  return have === local.over && have !== text(local.want) && (local.until === undefined || local.until > now);
}

export class HiveLocal {
  private snoozes = new Map<string, Local<NeedSnooze[]>>();
  private outcomes = new Map<string, Local<HiveOutcome | null>>();

  clear(): void {
    this.snoozes.clear();
    this.outcomes.clear();
  }

  /** Show `want` as `chatId`'s put-off lines. Returns what to call when the write ends. */
  snooze(chatId: string, want: NeedSnooze[]): { returned(now: number): void; failed(): void } {
    const local: Local<NeedSnooze[]> = { want };
    const before = this.snoozes.get(chatId);
    this.snoozes.set(chatId, local);
    return {
      returned: (now) => void (local.until = now + LOCAL_FOR_MS),
      failed: () => {
        if (this.snoozes.get(chatId) !== local) return;
        // An earlier write that took may not be in the row yet.
        if (before?.until !== undefined) this.snoozes.set(chatId, before);
        else this.snoozes.delete(chatId);
      },
    };
  }

  /** `chatId`'s outcome as its host just answered it (null: none). */
  outcome(chatId: string, want: HiveOutcome | null, now: number): void {
    this.outcomes.set(chatId, { want, until: now + LOCAL_FOR_MS });
  }

  overSnoozes(hive: readonly HiveBug[], now: number): readonly HiveBug[] {
    if (this.snoozes.size === 0) return hive;
    return hive.map((bug) => {
      const local = this.snoozes.get(bug.sessionId);
      if (!local) return bug;
      if (!stands(local, text(bug.snoozed), now)) {
        this.snoozes.delete(bug.sessionId);
        return bug;
      }
      const { snoozed: _was, ...rest } = bug;
      return local.want.length > 0 ? { ...rest, snoozed: local.want } : rest;
    });
  }

  overOutcomes(outcomes: readonly HiveOutcome[], now: number): readonly HiveOutcome[] {
    if (this.outcomes.size === 0) return outcomes;
    let out = [...outcomes];
    for (const [chatId, local] of [...this.outcomes]) {
      const have = out.find((o) => o.sessionId === chatId);
      if (!stands(local, text(have), now)) {
        this.outcomes.delete(chatId);
        continue;
      }
      out = out.filter((o) => o.sessionId !== chatId);
      if (local.want !== null) out.push(local.want);
    }
    return out;
  }
}
