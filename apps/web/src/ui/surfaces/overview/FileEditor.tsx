// The editor for RULES.md and CREW.md in the file view (file_edit.rs
// `render_hive_file_editor`): a text area in place of the body, Save / Saving… and Cancel,
// the hint under it, and the host's refusal, with "Load the new version" when the file
// changed meanwhile. Nothing is sent but by Save.

import { useSyncExternalStore } from "react";
import { editHint, editPlaceholder } from "../../../lib/model/hive-edit";
import { Button } from "../../primitives";
import { cancelEdit, draftOf, drafts, loadNewVersion, savable, saveEdit, setDraftText, startEdit, type SaveDeps } from "./fileEdit";

export const useDraft = (chatId: string, file: string) => {
  const all = useSyncExternalStore(drafts.subscribe, drafts.get, drafts.get);
  return draftOf(all, chatId, file);
};

/** The header's "Edit", once the text is read and while no edit is open. */
export function EditButton({ chatId, file, text }: { chatId: string; file: string; text: string }) {
  return (
    <button type="button" className="ov-file-action" data-testid="hive-file-edit" onClick={() => startEdit(chatId, file, text)}>
      Edit
    </button>
  );
}

export function FileEditor({ chatId, file, deps, read }: { chatId: string; file: string; deps: SaveDeps; read: () => Promise<string> }) {
  const draft = useDraft(chatId, file);
  if (!draft) return null;
  return (
    <div className="ov-edit">
      <textarea
        className="ov-edit-text"
        aria-label={`Edit ${file}`}
        placeholder={editPlaceholder(file, deps.name)}
        value={draft.text}
        spellCheck={false}
        data-autofocus=""
        data-testid="hive-file-editor"
        onChange={(e) => setDraftText(chatId, file, e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
            e.preventDefault();
            void saveEdit(chatId, file, deps);
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            cancelEdit(chatId, file);
          }
        }}
      />
      <p className="ov-edit-hint">{editHint(deps.name)}</p>
      {draft.error !== undefined ? (
        <p className="ov-error" role="alert">
          {draft.error}{" "}
          {draft.conflict ? (
            <button type="button" className="ov-link" onClick={() => void loadNewVersion(chatId, file, read, deps.show)}>
              Load the new version
            </button>
          ) : null}
        </p>
      ) : null}
      <div className="ov-edit-actions">
        <Button size="sm" onClick={() => cancelEdit(chatId, file)}>
          Cancel
        </Button>
        <Button size="sm" variant="primary" disabled={!savable(draft)} onClick={() => void saveEdit(chatId, file, deps)} data-testid="hive-file-save">
          {draft.saving ? "Saving…" : "Save"}
        </Button>
      </div>
    </div>
  );
}
