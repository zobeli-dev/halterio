// Editing RULES.md and CREW.md by hand, as file_edit.rs does it (file_edit_tests.rs): only the
// two files open an edit; Save sends the whole text and closes only when nothing was typed
// meanwhile; a conflict offers the new version; an older host says to update it; a reply to
// an edit that was cancelled is dropped.
import { beforeEach, describe, expect, test } from "bun:test";
import { BackendError } from "../../../lib/backend/errors";
import { EDIT_CONFLICT, editHint, editOutdated, editPlaceholder, editable, editedText } from "../../../lib/model/hive-edit";
import { cancelEdit, draftOf, drafts, loadNewVersion, savable, saveEdit, setDraftText, startEdit, type SaveDeps } from "./fileEdit";

const draft = () => draftOf(drafts.get(), "bug", "RULES.md");

function deps(write: SaveDeps["write"]): SaveDeps & { shown: string[] } {
  const shown: string[] = [];
  return { write, show: (t) => shown.push(t), computer: "Studio", name: "Checkout", shown };
}

beforeEach(() => drafts.set({}));

describe("edit RULES.md and CREW.md (edit.rs, file_edit.rs)", () => {
  test("only the two rule files, and the words", () => {
    expect(editable("RULES.md") && editable("CREW.md")).toBe(true);
    for (const name of ["NOTES.md", "DIGEST.md", "LEAD.md", "reports/a.md", "../RULES.md", "./RULES.md", "RULES.md/", "rules.md", "RULES.md\0", ""]) expect(editable(name)).toBe(false);
    startEdit("bug", "NOTES.md", "x");
    expect(drafts.get()).toEqual({});
    expect(editedText("# Rules\n- Never push.\n\n\n")).toBe("# Rules\n- Never push.\n");
    expect(editedText("- One")).toBe("- One\n");
    expect(editedText("")).toBe("\n");
    expect(editPlaceholder("RULES.md", "Checkout")).toBe("One rule a line. Checkout and its crew follow them all.");
    expect(editPlaceholder("CREW.md", "Checkout")).toBe("One rule a line for Checkout’s crew. Every brief carries them.");
    expect(editHint("Checkout")).toBe("Checkout reads the new rules at its next turn. Its crew get them with their next message.");
    expect(editOutdated("the Cloud computer", "Checkout")).toBe("Update the Cloud computer to edit rules here. Or ask Checkout to change them.");
  });

  test("Save sends the whole text with its base, and closes the editor", async () => {
    startEdit("bug", "RULES.md", "# Rules\n- one\n");
    expect(savable(draft() as NonNullable<ReturnType<typeof draft>>)).toBe(false);
    setDraftText("bug", "RULES.md", "# Rules\n- one\n\n");
    // Only trailing blank lines: what the host would save is the same.
    expect(savable(draft() as NonNullable<ReturnType<typeof draft>>)).toBe(false);
    setDraftText("bug", "RULES.md", "# Rules\n- one\n- two");
    const sent: [string, string][] = [];
    const d = deps(async (content, base) => void sent.push([content, base]));
    await saveEdit("bug", "RULES.md", d);
    expect(sent).toEqual([["# Rules\n- one\n- two", "# Rules\n- one\n"]]);
    expect(draft()).toBeUndefined();
    expect(d.shown).toEqual(["# Rules\n- one\n- two\n"]);
  });

  test("typed on while saving: the draft stays, from the saved text", async () => {
    startEdit("bug", "RULES.md", "a\n");
    setDraftText("bug", "RULES.md", "b");
    let finish = () => {};
    const d = deps(() => new Promise<void>((resolve) => (finish = resolve)));
    const saving = saveEdit("bug", "RULES.md", d);
    expect(draft()?.saving).toBe(true);
    setDraftText("bug", "RULES.md", "bc");
    finish();
    await saving;
    expect(draft()).toMatchObject({ base: "b\n", text: "bc", saving: false, conflict: false });
  });

  test("a conflict keeps the draft and offers the new version; loading it replaces the draft", async () => {
    startEdit("bug", "RULES.md", "a\n");
    setDraftText("bug", "RULES.md", "mine");
    const d = deps(async () => {
      throw new BackendError("rejected", "save the rules", { detail: EDIT_CONFLICT });
    });
    await saveEdit("bug", "RULES.md", d);
    expect(draft()).toMatchObject({ text: "mine", conflict: true, error: `Couldn’t save the rules. ${EDIT_CONFLICT}` });
    await loadNewVersion("bug", "RULES.md", async () => "theirs\n", d.show);
    expect(draft()).toMatchObject({ base: "theirs\n", text: "theirs\n", conflict: false });
    expect(draft()?.error).toBeUndefined();
  });

  test("an older host: update it, or ask the bug", async () => {
    startEdit("bug", "RULES.md", "a\n");
    setDraftText("bug", "RULES.md", "b");
    await saveEdit("bug", "RULES.md", deps(async () => Promise.reject(new Error("unknown method: WriteHiveFile"))));
    expect(draft()?.error).toBe("Update Studio to edit rules here. Or ask Checkout to change them.");
    await saveEdit("bug", "RULES.md", deps(async () => Promise.reject(new Error("WriteHiveFile is not available to paired devices"))));
    expect(draft()?.error).toBe("Update Studio to edit rules here. Or ask Checkout to change them.");
  });

  test("a reply for an edit that was cancelled, or opened again, is dropped", async () => {
    startEdit("bug", "RULES.md", "a\n");
    setDraftText("bug", "RULES.md", "b");
    let fail = (_: Error) => {};
    const saving = saveEdit("bug", "RULES.md", deps(() => new Promise<void>((_, reject) => (fail = reject))));
    cancelEdit("bug", "RULES.md");
    startEdit("bug", "RULES.md", "fresh\n");
    fail(new Error("Couldn’t write it."));
    await saving;
    expect(draft()).toMatchObject({ base: "fresh\n", text: "fresh\n", saving: false });
    expect(draft()?.error).toBeUndefined();
  });
});
