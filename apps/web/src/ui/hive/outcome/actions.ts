// What the person does about a bug's outcome (H20) from "Needs you" and the Overview's card,
// without a dialog (./dialog.ts). Approving the measurement is
// not here: only the dialog that shows the command can (OutcomeDialogs.tsx).

import type { Backend } from "../../../lib/backend/backend";
import { ADD_TURNS, type HiveOutcome } from "../../../lib/model/hive-outcome";
import { toastError } from "../../primitives";

/** Measure now, add turns to this week, or say no to a proposal. A failure is said in a toast. */
export function changeOutcome(backend: Backend, chatId: string, outcome: Pick<HiveOutcome, "id">, what: "measure" | "addTurns" | "decline"): Promise<void> {
  const { id } = outcome;
  return backend.hive.changeOutcome(chatId, what === "measure" ? { kind: "measureNow", id } : what === "addTurns" ? { kind: "addTurns", id, turns: ADD_TURNS } : { kind: "end", id }).catch(toastError);
}
