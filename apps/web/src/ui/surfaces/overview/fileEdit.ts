// Editing RULES.md and CREW.md by hand (crates/ui/src/shell/hive/file_edit.rs): the drafts,
// kept per bug and file while the tab runs, and what Save, Cancel and "Load the new version"
// do to them. Pure of React; FileEditor.tsx draws it.

import { BackendError, userError } from "../../../lib/backend/errors";
import { HIVE_ACTION } from "../../../lib/backend/apis/hive";
import { EDIT_CONFLICT, editOutdated, editable, editedText } from "../../../lib/model/hive-edit";
import { createStore } from "../../../lib/store";

export interface FileDraft {
  /** Which opening this is: a reply touches only the edit it was sent from. */
  id: number;
  /** The text read when editing began (or last saved): the host's `base`. */
  base: string;
  text: string;
  saving: boolean;
  error?: string;
  /** The host said the file changed meanwhile: offer "Load the new version". */
  conflict: boolean;
}

export const drafts = createStore<Readonly<Record<string, FileDraft>>>({});
let nextId = 0;

const key = (chatId: string, file: string) => `${chatId}\n${file}`;

export const draftOf = (all: Readonly<Record<string, FileDraft>>, chatId: string, file: string): FileDraft | undefined => all[key(chatId, file)];

function put(chatId: string, file: string, draft: FileDraft | undefined): void {
  const next = { ...drafts.get() };
  if (draft) next[key(chatId, file)] = draft;
  else delete next[key(chatId, file)];
  drafts.set(next);
}

const patch = (chatId: string, file: string, id: number, change: Partial<FileDraft>): void => {
  const d = draftOf(drafts.get(), chatId, file);
  if (d && d.id === id) put(chatId, file, { ...d, ...change });
};

/** Start editing `file` from `text`, unless a draft is already open. */
export function startEdit(chatId: string, file: string, text: string): void {
  if (!editable(file) || draftOf(drafts.get(), chatId, file)) return;
  put(chatId, file, { id: ++nextId, base: text, text, saving: false, conflict: false });
}

export const setDraftText = (chatId: string, file: string, text: string): void => {
  const d = draftOf(drafts.get(), chatId, file);
  if (d) put(chatId, file, { ...d, text });
};

export const cancelEdit = (chatId: string, file: string): void => put(chatId, file, undefined);

/** Save does something: the text differs from what it started from, and nothing is on its way. */
export const savable = (d: FileDraft): boolean => !d.saving && editedText(d.text) !== d.base;

/** An older host: it doesn't know the RPC, or won't take it from a paired device. */
function isOutdated(error: unknown): boolean {
  const e = userError(HIVE_ACTION.saveRules, error);
  return e.code === "outdated" || `${e.raw ?? ""} ${e.detail ?? ""}`.includes("is not available to paired devices");
}

export interface SaveDeps {
  write: (content: string, base: string) => Promise<unknown>;
  /** The saved or reloaded text, shown at once. */
  show: (text: string) => void;
  /** `place` of the bug's computer, and the bug's name, for an older host's line. */
  computer: string;
  name: string;
}

/** Save the draft. Typed on while it was on its way: what was sent is saved, the rest stays a draft. */
export async function saveEdit(chatId: string, file: string, deps: SaveDeps): Promise<void> {
  const d = draftOf(drafts.get(), chatId, file);
  if (!d || !savable(d)) return;
  const { id, text: content, base } = d;
  const { error: _was, ...rest } = d;
  put(chatId, file, { ...rest, saving: true, conflict: false });
  try {
    await deps.write(content, base);
    const saved = editedText(content);
    const now = draftOf(drafts.get(), chatId, file);
    if (now && now.id === id) {
      if (now.text === content) cancelEdit(chatId, file);
      else put(chatId, file, { id, base: saved, text: now.text, saving: false, conflict: false });
    }
    deps.show(saved);
  } catch (error) {
    const message = isOutdated(error) ? editOutdated(deps.computer, deps.name) : userError(HIVE_ACTION.saveRules, error).message;
    const conflict = (error instanceof BackendError ? `${error.detail ?? ""} ${error.raw ?? ""} ${error.message}` : String(error)).includes(EDIT_CONFLICT);
    const now = draftOf(drafts.get(), chatId, file);
    if (now && now.id === id) put(chatId, file, { ...now, saving: false, conflict, error: message });
  }
}

/** "Load the new version": the file as its host has it now, in place of the draft. */
export async function loadNewVersion(chatId: string, file: string, read: () => Promise<string>, show: (text: string) => void): Promise<void> {
  const d = draftOf(drafts.get(), chatId, file);
  if (!d) return;
  try {
    const text = await read();
    const now = draftOf(drafts.get(), chatId, file);
    if (now && now.id === d.id) put(chatId, file, { id: now.id, base: text, text, saving: now.saving, conflict: false });
    show(text);
  } catch (error) {
    patch(chatId, file, d.id, { error: userError(HIVE_ACTION.readRules, error).message });
  }
}
