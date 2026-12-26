// Parity with crates/proto/src/hive.rs (`a_digest_s_needs_are_the_lines_under_its_heading`) and
// crates/proto/src/hive/answers.rs (its whole test module), vector for vector.
import { describe, expect, test } from "bun:test";
import { CHOICE_CHARS, MAX_NEEDS, NEED_CHARS, answerMessage, cleanNeeds, cleanNeedsFrom, digestNeeds, needKey, needLine } from "./hive-needs";

const choices = (line: string) => needLine(line).choices;

describe("a digest's needs (hive.rs)", () => {
  test("are the lines under its heading", () => {
    const digest =
      "# Checkout: digest\n\n## Needs you\n\n- Pick Stripe or Adyen for refunds.\n* 2. Approve the totals PR #412\n- pick stripe or adyen for refunds.\n\n- Nothing\n## New\n- Tax rounding is done.\n\n## In progress\n- Cart drawer UI.\n";
    expect(digestNeeds(digest)).toEqual(["Pick Stripe or Adyen for refunds.", "Approve the totals PR #412"]);
    expect(digestNeeds("# Checkout: digest\n\n## Needs you\n\n## New\n")).toEqual([]);
    expect(digestNeeds("## Needs you\n- Nothing right now.\n- (none)\n")).toEqual([]);
    expect(digestNeeds("- Pick one\n")).toEqual([]);
    expect(digestNeeds("### NEEDS YOU (2)\n1) A\n2) B\n")).toEqual(["A", "B"]);
    const many = Array.from({ length: 20 }, (_, n) => `- Item ${n}`);
    expect(cleanNeeds(many)).toHaveLength(MAX_NEEDS);
    const long = cleanNeeds(["x".repeat(500)]);
    expect(Array.from(long[0] ?? "")).toHaveLength(NEED_CHARS);
    expect(long[0]?.endsWith("…")).toBe(true);
  });

  test("checkboxes and bullets go; repeats differ only in ASCII case", () => {
    expect(cleanNeeds(["- [ ] Review it", "• [x] Ship it", "  * - + Merge"])).toEqual(["Review it", "Ship it", "Merge"]);
    expect(cleanNeeds(["Merge", "MERGE"])).toEqual(["Merge"]);
  });
});

describe("answers (answers.rs)", () => {
  test("a line ending with two or three answers offers them", () => {
    expect(needLine("Ship the Safari fix behind a flag, or to everyone? [Behind a flag | To everyone]")).toEqual({
      text: "Ship the Safari fix behind a flag, or to everyone?",
      choices: ["Behind a flag", "To everyone"],
    });
    expect(choices("Which provider? [Stripe|Adyen|  Both ]")).toEqual(["Stripe", "Adyen", "Both"]);
    expect(needLine("[a] text [B | C]")).toEqual({ text: "[a] text", choices: ["B", "C"] });
  });

  test("anything else is plain text", () => {
    for (const line of [
      "Review the spec [draft]",
      "[WIP]",
      "Pick one [A | B | C | D]",
      "Pick one [A | ]",
      "Pick one [ | B]",
      "Read [the spec](https://example.com/a|b)",
      "Pick one [A | B] please",
      "[A | B]",
      "  [A | B]",
      "Odd [A ] B]",
      "No brackets at all",
    ]) {
      const need = needLine(line);
      expect(need.choices).toEqual([]);
      expect(need.text).toBe(line.trim());
    }
    expect(choices(`Pick one [${"x".repeat(CHOICE_CHARS + 1)} | B]`)).toEqual([]);
    expect(choices(`Pick one [${"x".repeat(CHOICE_CHARS)} | B]`)).toHaveLength(2);
  });

  test("a long line keeps its answers whole", () => {
    const line = `${"word ".repeat(52).trim()} [Retry three times | Page me]`;
    expect(line.length).toBeGreaterThan(250);
    const kept = cleanNeeds([line]);
    expect(Array.from(kept[0] ?? "").length).toBeLessThanOrEqual(NEED_CHARS);
    expect(kept[0]?.endsWith("… [Retry three times | Page me]")).toBe(true);
    expect(choices(kept[0] ?? "")).toEqual(["Retry three times", "Page me"]);
    // One spelling for the same answers.
    expect(cleanNeeds(["x  [A|B]"])).toEqual(["x [A | B]"]);
    expect(cleanNeeds(["- Ship it? [ Yes |No ]"])).toEqual(["Ship it? [Yes | No]"]);
    const plain = cleanNeeds(["y".repeat(500)]);
    expect(Array.from(plain[0] ?? "")).toHaveLength(NEED_CHARS);
    expect(plain[0]?.endsWith("…")).toBe(true);
  });

  test("a digest keeps a line with answers", () => {
    const needs = digestNeeds("## Needs you\n- Merge #281 once ui-tests are green again? [Merge it | Leave it to me]\n- Name the bug\n## New\n");
    expect(needs).toEqual(["Merge #281 once ui-tests are green again? [Merge it | Leave it to me]", "Name the bug"]);
    expect(choices(needs[0] ?? "")).toEqual(["Merge it", "Leave it to me"]);
  });

  test("a tap sends the line quoted and the answer", () => {
    expect(answerMessage("Ship it?", "Yes")).toBe("> Ship it?\n\nYes");
    expect(answerMessage("Ship\nit?", " Not\nyet ")).toBe("> Ship it?\n\nNot yet");
  });

  test("a line's key ignores case, spacing and its answers (hive_notify.rs `key`)", () => {
    expect(needKey("Ship  it? [Yes | No]")).toBe(needKey("ship it? [Later | Never]"));
  });
});

describe("who listed each line (thread.rs)", () => {
  test("cleaning with who asked keeps each beside its line", () => {
    expect(cleanNeedsFrom(["- A", "none", "B", "a"], ["bug", "t1", "t2", "t3"], "bug")).toEqual({ items: ["A", "B"], from: ["bug", "t2"] });
    expect(cleanNeedsFrom(["A", "B"], ["t1"], "bug").from).toEqual(["bug", "bug"]);
  });
});
