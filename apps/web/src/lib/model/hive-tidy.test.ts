// Parity with crates/ui/src/shell/hive/tidy.rs (`the_card_says_when_and_how_much`,
// `a_tidied_notes_card_leads_with_the_tidy_up`, the menu label).
import { describe, expect, test } from "bun:test";
import { parseHomeFiles } from "./hive";
import { cardLinesFor, cardNoteFor, kb, parseTidy, tidyLabel, tidyLine, tidyNote } from "./hive-tidy";

const local = (y: number, mo: number, d: number, h: number, mi = 0) => new Date(y, mo - 1, d, h, mi).getTime();
const tidy = (atMs: number) => ({ atMs, before: 18 * 1024, after: 7 * 1024 + 100 });

describe("the notes tidy-up (tidy.rs)", () => {
  test("the card says when and how much", () => {
    const now = local(2026, 11, 24, 12);
    expect(tidyLine(tidy(local(2026, 11, 24, 2, 15)), now)).toBe("Tidied today · 18 KB → 7 KB");
    expect(tidyNote(tidy(local(2026, 11, 24, 2, 15)), now)).toBe("tidied today");
    expect(tidyLine(tidy(local(2026, 11, 23, 3)), now)).toBe("Tidied yesterday · 18 KB → 7 KB");
    expect(tidyNote(tidy(local(2026, 11, 23, 3)), now)).toBe("tidied yesterday");
    expect(tidyNote(tidy(local(2026, 11, 21, 3)), now)).toBe("tidied 3d ago");
    expect(kb(900)).toBe("under 1 KB");
    expect(kb(1024)).toBe("1 KB");
    expect(kb(12 * 1024 + 600)).toBe("13 KB");
  });

  test("a tidied notes card leads with the tidy-up", () => {
    const now = Date.now();
    const file = { preview: "# Notes\n\n- one\n- two\n- three\n" };
    expect(cardLinesFor(file, now)).toEqual(["one", "two", "three"]);
    expect(cardNoteFor("4h", file, now)).toBe("4h");
    const tidied = { ...file, tidied: { atMs: now, before: 18 * 1024, after: 7 * 1024 } };
    expect(cardLinesFor(tidied, now)).toEqual(["Tidied today · 18 KB → 7 KB", "one", "two"]);
    expect(cardNoteFor("4h", tidied, now)).toBe("4h · tidied today");
    expect(cardNoteFor("", tidied, now)).toBe("tidied today");
  });

  test("the menu's switch, and a listing's tidied read when it can be", () => {
    expect(tidyLabel(false)).toBe("Tidy its notes at night");
    expect(tidyLabel(true)).toBe("Stop tidying its notes");
    expect(parseTidy({ atMs: 5, before: 9, after: 2 })).toEqual({ atMs: 5, before: 9, after: 2 });
    expect(parseTidy({ atMs: "5", before: 9, after: 2 })).toBeUndefined();
    expect(parseHomeFiles({ files: [{ name: "NOTES.md", bytes: 2, modifiedMs: 1, preview: "", tidied: { atMs: 5, before: 9, after: 2 } }, { name: "RULES.md", tidied: null }] }).files).toEqual([
      { name: "NOTES.md", bytes: 2, modifiedMs: 1, preview: "", tidied: { atMs: 5, before: 9, after: 2 } },
      { name: "RULES.md", bytes: 0, modifiedMs: 0, preview: "" },
    ]);
  });
});
