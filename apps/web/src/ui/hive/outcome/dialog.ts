// Which dialog of an outcome is up (./OutcomeDialogs.tsx draws it). One at a time.

import { useSyncExternalStore } from "react";
import type { HiveOutcome } from "../../../lib/model/hive-outcome";
import { createStore } from "../../../lib/store";

/** `outcome` as it was when the dialog opened: what the person reads doesn't change under them, and the host refuses an answer to a proposal that was replaced since. */
export interface OutcomeDialogMode {
  kind: "approve" | "goal" | "end";
  chatId: string;
  outcome: HiveOutcome;
}

const dialog = createStore<OutcomeDialogMode | null>(null);
export const openOutcomeDialog = (mode: OutcomeDialogMode): void => dialog.set(mode);
export const closeOutcomeDialog = (): void => dialog.set(null);
/** Close `mode`'s own dialog once its host answered; one opened meanwhile stays, with what was typed in it. */
export const closeOutcomeDialogOf = (mode: OutcomeDialogMode): void => {
  if (dialog.get() === mode) dialog.set(null);
};
export const currentOutcomeDialog = (): OutcomeDialogMode | null => dialog.get();
export const useOutcomeDialog = (): OutcomeDialogMode | null => useSyncExternalStore(dialog.subscribe, dialog.get, dialog.get);
