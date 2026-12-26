// Unsaved edits, in page memory only (never in browser storage: a file's text stays on
// its computer). A tab's editor unmounts when the session or the tab changes; its edits
// wait here until it mounts again, until they are saved or discarded, or until the page
// goes. Leaving the page with edits asks first; closing the tab asks through the surface's
// `confirmClose`.

import { createStore, useStore } from "../../../lib/store";
import type { FileText } from "../../../lib/backend/apis/files";

export interface Draft {
  /** The snapshot the edits started from: what a save names as the expected content. */
  base: FileText;
  text: string;
  /**
   * The file on the computer is no longer `base`: a save was refused (`conflict`), or the
   * file changed while the edits were open and the person chose to keep editing. Saving is
   * off until they reload (the desktop's rule: Halterio never overwrites a change it has
   * not shown).
   */
  conflict?: "changed" | "deleted" | "replaced" | "notRegularFile";
}

/** `contextKey` + path: a file's edits belong to the session whose pane opened it. */
export const draftKey = (paneKey: string, path: string): string => `${paneKey}\n${path}`;

const drafts = createStore<ReadonlyMap<string, Draft>>(new Map());

export function getDraft(key: string): Draft | undefined {
  return drafts.get().get(key);
}

export function useDraft(key: string): Draft | undefined {
  return useStore(drafts, (all) => all.get(key));
}

export function setDraft(key: string, draft: Draft | undefined): void {
  const prev = drafts.get();
  if (prev.get(key) === draft) return;
  const next = new Map(prev);
  if (draft === undefined) next.delete(key);
  else next.set(key, draft);
  drafts.set(next);
}

/** Edits that differ from what they started from. */
export const isDirty = (draft: Draft | undefined): boolean => draft !== undefined && draft.text !== (draft.base.text ?? "");

/**
 * "Reload" on a file that changed on the computer: right away, or ask "Discard unsaved
 * changes?" first. The desktop's `PreviewState::request_reload` (preview.rs): with edits
 * that differ from what they started from, a reload waits for "Discard & reload".
 */
export const reloadDecision = (draft: Draft | undefined): "reloadNow" | "awaitDiscardConfirmation" => (isDirty(draft) ? "awaitDiscardConfirmation" : "reloadNow");

export function hasDirtyDrafts(): boolean {
  for (const d of drafts.get().values()) if (isDirty(d)) return true;
  return false;
}

// ───────────────────────────── closing ─────────────────────────────

export interface CloseRequest {
  key: string;
  resolve: (close: boolean) => void;
}

const closeRequest = createStore<CloseRequest | null>(null);

export function useCloseRequest(key: string): CloseRequest | null {
  return useStore(closeRequest, (r) => (r?.key === key ? r : null));
}

/** Answer the open close request: true closes the tab (and drops the edits). */
export function answerClose(close: boolean): void {
  const request = closeRequest.get();
  if (!request) return;
  closeRequest.set(null);
  if (close) setDraft(request.key, undefined);
  request.resolve(close);
}

/**
 * Whether a file's tab may close. Without unsaved edits: yes. With some, `show()` brings the
 * tab up and its editor asks "Discard unsaved changes?". The editor is mounted by then; if
 * it is not within a moment, the browser's own dialog asks instead.
 */
export function confirmCloseFile(key: string, show: () => void): boolean | Promise<boolean> {
  if (!isDirty(getDraft(key))) {
    setDraft(key, undefined);
    return true;
  }
  closeRequest.get()?.resolve(false);
  return new Promise<boolean>((resolve) => {
    closeRequest.set({ key, resolve });
    show();
    setTimeout(() => {
      if (closeRequest.get()?.key !== key || answered.has(key)) return;
      // Nobody picked the request up: no editor mounted.
      const ok = typeof window !== "undefined" && typeof window.confirm === "function" ? window.confirm("Discard unsaved changes?") : false;
      answerClose(ok);
    }, 1_500);
  });
}

/** Keys whose editor is showing the request (so the fallback stays out). */
const answered = new Set<string>();
export function markShowingClose(key: string, showing: boolean): void {
  if (showing) answered.add(key);
  else answered.delete(key);
}

// ───────────────────────────── leaving the page ─────────────────────────────

if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("beforeunload", (event) => {
    if (!hasDirtyDrafts()) return;
    event.preventDefault();
    // Older browsers want a value; the text is the browser's own.
    event.returnValue = "";
  });
}

/** Tests only. */
export function resetDrafts(): void {
  drafts.set(new Map());
  closeRequest.set(null);
  answered.clear();
}
