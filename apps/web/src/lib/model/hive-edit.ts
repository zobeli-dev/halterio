// Editing RULES.md and CREW.md by hand in the Overview (docs/design/hive.md §6). Word for
// word with crates/proto/src/hive/edit.rs (the files, the sentences, `edited_text`) and
// crates/ui/src/shell/hive/file_edit.rs (`placeholder`, `hint`, `outdated`).

/** The only files a view may write into a bug's home. */
export const EDITABLE_FILES = ["RULES.md", "CREW.md"] as const;

/** The largest file an edit may save, in bytes. */
export const EDIT_MAX = 128 * 1024;

export const EDIT_NOT_EDITABLE = "Only RULES.md and CREW.md can be edited here.";
export const EDIT_NOT_A_BUG = "That session isn’t in the Hive on this computer.";
export const EDIT_TOO_LARGE = "That is more than 128 KB. Make it shorter.";
export const EDIT_CONFLICT = "It changed since you opened it. Load the new version, then make your edit again.";

export const editable = (name: string): boolean => (EDITABLE_FILES as readonly string[]).includes(name);

/** What the host saves for `content`: trailing whitespace off, one newline at the end. */
export const editedText = (content: string): string => `${content.replace(/\s+$/u, "")}\n`;

/** The editor's placeholder. */
export const editPlaceholder = (file: string, name: string): string =>
  file === "CREW.md" ? `One rule a line for ${name}’s crew. Every brief carries them.` : `One rule a line. ${name} and its crew follow them all.`;

/** The line under the editor. */
export const editHint = (name: string): string => `${name} reads the new rules at its next turn. Its crew get them with their next message.`;

/** What an older host says instead of saving: `computer` is `place` (src/ui/hive/where.ts). */
export const editOutdated = (computer: string, name: string): string => `Update ${computer} to edit rules here. Or ask ${name} to change them.`;
