// What the person does about a bug's outcome (H20), from "Needs you", the Overview's card and
// the dialogs: which dialog is up, and the calls that need none. Approving the measurement is
// not here: only the dialog that shows the command can (OutcomeDialogs.tsx).

import { useSyncExternalStore } from "react";
import type { Backend } from "../../../lib/backend/backend";
import { ADD_TURNS, type HiveOutcome } from "../../../lib/model/hive-outcome";
import { createStore } from "../../../lib/store";
import { toastError } from "../../primitives";

/** `outcome` as it was when the dialog opened: what the person reads doesn't change under them, and the host refuses an answer to a proposal that was replaced since. */
export interface OutcomeDialogMode {
  kind: "approve" | "goal" | "end";
  chatId: string;
  outcome: HiveOutcome;
}

const dialog = createStore<OutcomeDialogMode | null>(null);
export const openOutcomeDialog = (mode: OutcomeDialogMode): void => dialog.set(mode);
export const closeOutcomeDialog = (): void => dialog.set(null);
export const useOutcomeDialog = (): OutcomeDialogMode | null => useSyncExternalStore(dialog.subscribe, dialog.get, dialog.get);

/** Measure now, add turns to this week, or say no to a proposal. A failure is said in a toast. */
export function changeOutcome(backend: Backend, chatId: string, outcome: Pick<HiveOutcome, "id">, what: "measure" | "addTurns" | "decline"): Promise<void> {
  const { id } = outcome;
  return backend.hive.changeOutcome(chatId, what === "measure" ? { kind: "measureNow", id } : what === "addTurns" ? { kind: "addTurns", id, turns: ADD_TURNS } : { kind: "end", id }).catch(toastError);
}
