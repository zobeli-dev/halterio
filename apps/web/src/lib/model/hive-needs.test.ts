// Parity with crates/proto/src/hive.rs (`a_digest_s_needs_are_the_lines_under_its_heading`) and
// crates/proto/src/hive/{answers,needs}.rs (their whole test modules), vector for vector.
import { describe, expect, test } from "bun:test";
import {
  CHOICE_CHARS,
  MAX_NEEDS,
  NEED_CHARS,
  answerMessage,
  cleanNeeds,
  cleanNeedsFrom,
  cleanSnoozed,
  digestNeeds,
  needKey,
  needLine,
  needPull,
  needPullUrl,
  nextReturn,
  openNeeds,
  parseSnoozed,
  withPutOff,
} from "./hive-needs";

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

describe("the answer the bug suggests (answers.rs)", () => {
  test("one marked answer is the suggested one, without its mark", () => {
    expect(needLine("Fix them, or set them aside? [Fix first (Suggested) | Set aside]")).toEqual({ text: "Fix them, or set them aside?", choices: ["Fix first", "Set aside"], suggested: 0 });
    expect(needLine("Which? [A | B (recommended)]")).toEqual({ text: "Which?", choices: ["A", "B"], suggested: 1 });
    expect(needLine("Which? [A | B]").suggested).toBeUndefined();
  });

  test("two marks suggest none, and a mark alone is no answer", () => {
    const two = needLine("Which? [A (suggested) | B (suggested)]");
    expect(two.choices).toEqual(["A", "B"]);
    expect(two.suggested).toBeUndefined();
    expect(needLine("Which? [(suggested) | B]").choices).toEqual([]);
  });

  test("a row keeps the mark, in one spelling", () => {
    expect(cleanNeeds(["Which? [A|B (Recommended)]"])).toEqual(["Which? [A | B (suggested)]"]);
    // What a tap sends never carries it.
    expect(answerMessage("Which?", needLine("Which? [A | B (suggested)]").choices[1] ?? "")).toBe("> Which?\n\nB");
  });
});

describe("put off and let go (needs.rs)", () => {
  const items = ["Merge #412", "Pick a name [A | B]", "Sign the form"];
  const snoozed = [
    { item: needKey("Pick a name [B | C]"), untilMs: 100 },
    { item: needKey("sign  the FORM") },
  ];

  test("a line put off comes back and one let go stays away", () => {
    expect(openNeeds(items, snoozed, 50)).toEqual(["Merge #412"]);
    expect(nextReturn(snoozed, 50)).toBe(100);
    expect(openNeeds(items, snoozed, 100)).toEqual(["Merge #412", "Pick a name [A | B]"]);
    expect(nextReturn(snoozed, 100)).toBeUndefined();
    expect(openNeeds(undefined, undefined, 0)).toEqual([]);
    // Said in other words, it asks again.
    expect(openNeeds(["Sign the new form"], [{ item: needKey("Sign the form") }], 0)).toEqual(["Sign the new form"]);
  });

  test("a row drops snoozes of lines that are gone", () => {
    const all = [{ item: "a line", untilMs: 10 }, { item: "b line" }, { item: "b line", untilMs: 99 }, { item: "gone" }];
    expect(cleanSnoozed(all, ["A line", "B line"], 10)).toEqual([{ item: "b line" }]);
  });

  test("putting off, letting go and bringing back", () => {
    const later = withPutOff([], items, "Merge #412", { until: 500 }, 10);
    expect(later).toEqual([{ item: "merge #412", untilMs: 500 }]);
    expect(withPutOff(later, items, "MERGE  #412", "letGo", 10)).toEqual([{ item: "merge #412" }]);
    expect(withPutOff(later, items, "Merge #412", "restore", 10)).toEqual([]);
    expect(withPutOff([], items, "Not listed", "letGo", 10)).toEqual([]);
  });

  test("a row's list is read defensively", () => {
    expect(parseSnoozed([{ item: "a" }, { item: "b", untilMs: 5 }, { item: "c", untilMs: null }, { item: "d", untilMs: "x" }, { untilMs: 5 }, "e", null])).toEqual([
      { item: "a" },
      { item: "b", untilMs: 5 },
      { item: "c" },
    ]);
    expect(parseSnoozed({ item: "a" })).toEqual([]);
  });
});

describe("the pull request a line names (needs.rs)", () => {
  test("a line names one pull request", () => {
    expect(needPull("Review #418, cart rounding")).toBe(418);
    expect(needPull("Merge (#7)?")).toBe(7);
    expect(needPull("See #9 at https://github.com/acme/shop/pull/418/files.")).toBe("https://github.com/acme/shop/pull/418");
    for (const none of ["Pick C# or F#", "colour #fff", "item#4", "#0", "https://github.com/acme/shop/issues/4", "https://evil.example/github.com/a/b/pull/4"]) {
      expect(needPull(none)).toBeUndefined();
    }
  });

  test("a number opens only a pull request the bug knows", () => {
    const linked = ["https://github.com/acme/shop/pull/418", "https://github.com/acme/shop/pull/18", "https://github.com/acme/api/pull/7", "https://github.com/acme/shop/pull/7"];
    expect(needPullUrl("Review #418", linked)).toBe("https://github.com/acme/shop/pull/418");
    expect(needPullUrl("Review #18", linked)).toBe("https://github.com/acme/shop/pull/18");
    // Two repositories have a #7.
    expect(needPullUrl("Review #7", linked)).toBeUndefined();
    expect(needPullUrl("Review #99", linked)).toBeUndefined();
  });
});
