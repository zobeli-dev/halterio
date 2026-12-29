// What the Hive keeps per browser tab: which bug dialog is up, and which bugs have shown
// their Overview once (so opening one again doesn't bring back a pane the person closed).

import { useSyncExternalStore } from "react";
import type { Species } from "../../lib/model/hive";
import { createStore } from "../../lib/store";
import type { BugPick } from "./logic";

/** What a New bug dialog starts with when a bug proposed it (ProposalCard.tsx): nothing is made until Create. */
export interface BugPrefill {
  name: string;
  species: Species;
  purpose: string;
  picks: BugPick[];
}

export type BugDialogMode = { kind: "new"; prefill?: BugPrefill } | { kind: "adopt"; chatId: string } | { kind: "edit"; chatId: string };

const dialog = createStore<BugDialogMode | null>(null);

export const openBugDialog = (mode: BugDialogMode): void => dialog.set(mode);
export const closeBugDialog = (): void => dialog.set(null);
export const useBugDialog = (): BugDialogMode | null => useSyncExternalStore(dialog.subscribe, dialog.get, dialog.get);

/** The bug "Save as template…" is open for (H18). */
const saving = createStore<string | null>(null);
export const openTemplateDialog = (chatId: string): void => saving.set(chatId);
export const closeTemplateDialog = (): void => saving.set(null);
export const useTemplateDialog = (): string | null => useSyncExternalStore(saving.subscribe, saving.get, saving.get);

const SHOWN_KEY = "halterio.hive.overviewShown";
/** At most this many bugs are remembered; the oldest are forgotten first. */
const SHOWN_MAX = 200;

function readShown(): string[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(SHOWN_KEY) ?? "[]");
    return Array.isArray(raw) ? raw.filter((v): v is string => typeof v === "string") : [];
  } catch {
    return [];
  }
}

/** True the first time a bug is opened in this browser, and remembers it. */
export function firstOpen(chatId: string): boolean {
  const shown = readShown();
  if (shown.includes(chatId)) return false;
  try {
    localStorage.setItem(SHOWN_KEY, JSON.stringify([...shown, chatId].slice(-SHOWN_MAX)));
  } catch {
    // Storage blocked: every open counts as the first. The pane is still the person's to close.
  }
  return true;
}
