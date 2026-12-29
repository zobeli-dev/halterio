// Parity with crates/proto/src/hive/templates.rs: the table against the golden file its test
// writes (`the_web_mirror_matches`), and its kickoff and timer words with the Rust tests'
// vectors. The golden file is read here only, never bundled (the Docker build copies apps/web).
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { isKickoff } from "./hive";
import { BUG_TEMPLATES, REPORT_FIRST, describeTimer, findTemplate, purposeAfterPick, templateKickoff, templateLine, timerPhrase } from "./hive-templates";

const golden = join(import.meta.dir, "../../../../../crates/proto/src/hive/templates.golden.json");

describe("templates (templates.rs)", () => {
  test("the mirror is the golden file, field for field", () => {
    const json = JSON.parse(readFileSync(golden, "utf8")) as unknown;
    expect(JSON.parse(JSON.stringify(BUG_TEMPLATES))).toEqual(json as object);
  });

  test("nine, each reporting first, with an example and first jobs", () => {
    expect(BUG_TEMPLATES.map((t) => t.id)).toEqual([
      "bug-investigation",
      "pull-request-review",
      "ci-failures",
      "release-notes",
      "morning-summary",
      "qa-tester",
      "metric-optimizer",
      "pull-request-shepherd",
      "code-reaper",
    ]);
    for (const t of BUG_TEMPLATES) {
      expect(t.rules[0]).toBe(REPORT_FIRST);
      expect(findTemplate(` ${t.id} `)).toBe(t);
      expect(t.example).not.toBe("");
      expect(t.starters.length).toBeGreaterThan(0);
      for (const s of t.starters) expect(s).toBe(s.split(/\s+/).join(" "));
    }
    expect(findTemplate("nope")).toBeUndefined();
  });

  test("a timer in words", () => {
    const review = findTemplate("pull-request-review")?.timers[0];
    const notes = findTemplate("release-notes")?.timers[0];
    if (!review || !notes) throw new Error("missing");
    expect(describeTimer(review)).toBe("Weekdays at 10:00");
    expect(timerPhrase(review)).toBe("weekdays at 10:00");
    expect(describeTimer(notes)).toBe("Fri at 15:00");
    expect(timerPhrase(notes)).toBe("on Fri at 15:00");
  });

  test("the dialog's line (dialog/templates.rs `template_line`)", () => {
    const review = findTemplate("pull-request-review");
    const notes = findTemplate("release-notes");
    const plain = findTemplate("bug-investigation");
    if (!review || !notes || !plain) throw new Error("missing");
    expect(templateLine(review, "Europe/Zurich")).toBe(
      "Reviews the pull requests waiting on you and drafts the comments. It reports first and changes nothing until you say so. It proposes a timer, weekdays at 10:00, which waits for your approval and starts paused.",
    );
    expect(templateLine(notes, "UTC")).toContain("a timer, on Fri at 15:00 UTC, which");
    expect(templateLine(plain, "UTC")).toBe("Finds out why something breaks and proposes a fix. It reports first and changes nothing until you say so.");
  });

  test("picking fills the purpose only while it holds nothing the person typed", () => {
    const review = findTemplate("pull-request-review");
    const notes = findTemplate("release-notes");
    if (!review || !notes) throw new Error("missing");
    expect(purposeAfterPick("  ", undefined, review)).toBe(review.purpose);
    expect(purposeAfterPick(review.purpose, review, notes)).toBe(notes.purpose);
    expect(purposeAfterPick(review.purpose, review, undefined)).toBe("");
    expect(purposeAfterPick("My own words", review, notes)).toBe("My own words");
  });

  test("the kickoff is hidden and carries the rules (`a_templates_kickoff_is_hidden_and_carries_its_rules`)", () => {
    const t = findTemplate("pull-request-review");
    if (!t) throw new Error("missing");
    const kickoff = templateKickoff("Reviewer", t);
    expect(isKickoff(kickoff)).toBe(true);
    expect(kickoff).toContain("Reviewer, a lead in the Hive, from the “Pull request review” template");
    expect(kickoff).toContain(`You are for this: ${t.purpose}`);
    for (const line of [...t.rules, ...t.crew]) expect(kickoff).toContain(`- ${line}\n`);
    expect(kickoff).toContain("weekdays at 10:00: “Pull requests to review”");
    expect(kickoff).toContain("Halterio proposes a timer");
    expect(kickoff).toContain("offer to set it up with create_automation");
    expect(kickoff).toContain("ask one thing: what to start on first");
    const given = templateKickoff("Reviewer", t, "  Review the\napi pull requests ");
    expect(given).toContain("You are for this: Review the api pull requests\n");
    expect(given).not.toContain(t.purpose);
    expect(templateKickoff("Reviewer", t, " ")).toBe(kickoff);
    const plain = templateKickoff("Fixer", findTemplate("bug-investigation") as NonNullable<ReturnType<typeof findTemplate>>);
    expect(plain).not.toContain("timer");
  });

  test("the kickoff, whole (format! in `kickoff_prompt`)", () => {
    const t = findTemplate("morning-summary");
    if (!t) throw new Error("missing");
    expect(templateKickoff("Mornings", t)).toBe(
      "[Halterio: the person just made you, Mornings, a lead in the Hive, from the “Morning summary” template. Nobody typed this.]\n\n" +
        `You are for this: ${t.purpose}\n\n` +
        "Halterio put your rules in RULES.md and your crew’s in CREW.md (the Halterio `hive_file` tool reads them). If either lacks any of these, save them there before anything else.\n" +
        "Your rules:\n" +
        t.rules.map((l) => `- ${l}\n`).join("") +
        "Your crew’s rules:\n" +
        t.crew.map((l) => `- ${l}\n`).join("") +
        "Halterio proposes a timer for this, weekdays at 08:45: “Morning summary”, which waits for the person’s approval and starts paused. Mention it in one sentence. If the person can’t find it waiting on the Automations page, offer to set it up with create_automation.\n" +
        "\nSay hello in two or three sentences: who you are, what you are for, and that you report first and change nothing outside a crew session’s worktree until the person says so. Then ask one thing: what to start on first. Start nothing yet, and don’t mention this message.",
    );
  });
});
