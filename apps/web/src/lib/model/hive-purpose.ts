// What a bug is for (H6, docs/design/hive.md §2, §5): one line in the bug's row
// (`purpose`), shown under its name, and the kickoff a new bug with one gets. Pure, and word
// for word with crates/proto/src/hive/purpose.rs (`clean_purpose`; `kickoff_prompt_for` is hive.ts `kickoffPromptFor`) and
// crates/ui/src/shell/hive/dialog.rs (`purpose_to_send`).

import { oneLine } from "./hive-needs";

/** How long a purpose may be. */
export const PURPOSE_CHARS = 200;

/** The dialog's field, New, Add and Edit alike (no label). */
export const PURPOSE_PLACEHOLDER = "What is it for? (optional)";

/**
 * `text` as a row keeps it: one line, trimmed, without one pair of wrapping quotes (only a
 * pair whose inside holds neither quote of the pair), at most `PURPOSE_CHARS` characters.
 * Undefined when nothing is left.
 */
export function cleanPurpose(text: string | undefined): string | undefined {
  if (text === undefined) return undefined;
  let line = oneLine(text);
  for (const [open, close] of [
    ['"', '"'],
    ["“", "”"],
  ] as const) {
    if (!line.startsWith(open)) continue;
    const rest = line.slice(open.length);
    if (!rest.endsWith(close)) continue;
    const inner = rest.slice(0, rest.length - close.length);
    if (inner.includes(open) || inner.includes(close)) continue;
    line = inner.trim();
    break;
  }
  if (line === "") return undefined;
  const all = Array.from(line);
  if (all.length <= PURPOSE_CHARS) return line;
  return `${all
    .slice(0, PURPOSE_CHARS - 1)
    .join("")
    .replace(/\p{White_Space}+$/u, "")}…`;
}

/**
 * What an Edit or an Add sends as `purpose` (dialog.rs `purpose_to_send`): the cleaned field
 * when it differs from what the dialog opened with ("" clears it); when untouched, again only
 * when it is not empty and still the row's (a host that missed it is repaired). Undefined: leave
 * the row's purpose alone.
 */
export function purposeToSend(opened: string, now: string, row: string): string | undefined {
  return now !== opened || (now !== "" && now === row) ? now : undefined;
}
