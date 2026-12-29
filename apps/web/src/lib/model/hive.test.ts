// The Hive's pure model, against the desktop's own tests: crates/proto/src/hive.rs,
// crates/ui/src/shell/hive/face.rs and shell/hive/tests.rs (`bug_line`, `bug_status`).
import { describe, expect, test } from "bun:test";
import {
  FACE_CELLS,
  KICKOFF_MARK,
  MAX_EXTRA_SPACES,
  SPECIES,
  FACE_HUES,
  HUE_LABEL,
  OWN_HUE,
  SPECIES_HUE,
  cleanHue,
  faceHue,
  parseHiveRow as parseRow,
  bugLine,
  bugStatus,
  cardLines,
  cleanGithubRepos,
  cleanSpaceIds,
  faceDotMetrics,
  faceDots,
  fileLabel,
  fileLines,
  freshSpecies,
  halfRows,
  isKickoff,
  kickoffPrompt,
  kickoffPromptFor,
  parseHiveRow,
  pausedLine,
  withPaused,
  parseHomeFiles,
  parseSpecies,
  playbookParts,
  shownText,
  sortBugs,
  validPlaybookName,
  cardNote,
  type HiveBug,
} from "./hive";

const crew = (live: number, needsYou = 0, running = 0) => ({ live, needsYou, running });

describe("rows", () => {
  test("a member row reads as a bug; an unknown species is the ant", () => {
    expect(parseHiveRow("c1", { member: true, species: "bee", spaceIds: ["web", 3], githubRepos: ["me/api"], createdAt: "2026-11-18T00:00:00Z" })).toEqual({
      sessionId: "c1",
      species: "bee",
      spaceIds: ["web"],
      githubRepos: ["me/api"],
      createdAt: Date.parse("2026-11-18T00:00:00Z"),
    });
    expect(parseHiveRow("c1", { member: true, species: "cicada", createdAt: "2026-11-18T00:00:00Z" })?.species).toBe("ant");
    expect(parseSpecies(undefined)).toBe("ant");
  });

  test("the fields later steps added read as their old behaviour when missing (registry/hive.rs `parse`)", () => {
    const at = "2026-11-18T00:00:00Z";
    const bare = parseHiveRow("c1", { member: true, species: "bee", createdAt: at });
    expect(bare).toEqual({ sessionId: "c1", species: "bee", spaceIds: [], githubRepos: [], createdAt: Date.parse(at) });
    const full = parseHiveRow("c1", {
      member: true,
      species: "bee",
      createdAt: at,
      needs: ["- Pick Stripe or Adyen", 7, "nothing"],
      needsFrom: ["c1"],
      needsAt: "2026-11-24T10:00:00Z",
      pullRequestNews: false,
      purpose: "  Keep\n the checkout green ",
      paused: true,
      held: 3,
      tidyNotes: true,
    });
    expect(full).toEqual({
      sessionId: "c1",
      species: "bee",
      spaceIds: [],
      githubRepos: [],
      createdAt: Date.parse(at),
      needs: ["Pick Stripe or Adyen"],
      needsAt: Date.parse("2026-11-24T10:00:00Z"),
      pullRequestNews: false,
      purpose: "Keep the checkout green",
      paused: true,
      held: 3,
      tidyNotes: true,
    });
    expect(parseHiveRow("c1", { member: true, species: "bee", createdAt: at, tidyNotes: "yes" })).toEqual(bare as HiveBug);
    // A switch left on, a blank purpose, a nonsense count: as before.
    const odd = parseHiveRow("c1", { member: true, species: "bee", createdAt: at, needs: [], pullRequestNews: true, purpose: " “ ” ", paused: "yes", held: -2 });
    expect(odd).toEqual(bare as HiveBug);
    // Needs without a readable date still show.
    expect(parseHiveRow("c1", { member: true, species: "bee", createdAt: at, needs: ["A"] })?.needsAt).toBe(0);
  });

  test("not a member, no species, or no readable date: no bug", () => {
    expect(parseHiveRow("c1", { member: false, species: "bee", createdAt: "2026-11-18T00:00:00Z" })).toBeUndefined();
    expect(parseHiveRow("c1", { species: "bee", createdAt: "2026-11-18T00:00:00Z" })).toBeUndefined();
    expect(parseHiveRow("c1", { member: true, createdAt: "2026-11-18T00:00:00Z" })).toBeUndefined();
    expect(parseHiveRow("c1", { member: true, species: "bee", createdAt: "yesterday" })).toBeUndefined();
    expect(parseHiveRow("", { member: true, species: "bee", createdAt: "2026-11-18T00:00:00Z" })).toBeUndefined();
    // A list this build can't read costs the list, not the bug.
    expect(parseHiveRow("c1", { member: true, species: "bee", spaceIds: "web", createdAt: "2026-11-18T00:00:00Z" })?.spaceIds).toEqual([]);
  });

  test("the oldest first, the id breaking a tie", () => {
    const b = (id: string, at: number) => ({ sessionId: id, createdAt: at });
    expect(sortBugs([b("c", 5), b("b", 1), b("a", 5)]).map((x) => x.sessionId)).toEqual(["b", "a", "c"]);
  });

  test("extra projects and repositories are cleaned as the row keeps them", () => {
    expect(cleanSpaceIds(["b", " a ", "b", "", "own"], "own")).toEqual(["b", "a"]);
    expect(cleanSpaceIds(Array.from({ length: 100 }, (_, n) => `s${n}`))).toHaveLength(MAX_EXTRA_SPACES);
    expect(cleanGithubRepos(["zobeli-dev/halterio", " Zobeli-Dev/Halterio ", "not a repo", "a/b/c", "/x", "me/site.github.io"])).toEqual(["zobeli-dev/halterio", "me/site.github.io"]);
  });

  test("a new bug gets the first face no bug wears", () => {
    expect(freshSpecies([])).toBe("ant");
    expect(freshSpecies([{ species: "ant" }, { species: "bee" }])).toBe("ladybug");
    expect(freshSpecies(SPECIES.map((species) => ({ species })))).toBe("ant");
  });
});

describe("the kickoff", () => {
  test("is told from what a person types", () => {
    const kickoff = kickoffPrompt("Checkout");
    expect(isKickoff(kickoff)).toBe(true);
    expect(isKickoff(`  ${kickoff}`)).toBe(true);
    expect(kickoff).toContain("Checkout, a lead in the Hive");
    expect(kickoff.startsWith(KICKOFF_MARK)).toBe(true);
    expect(isKickoff("Ship the checkout")).toBe(false);
    expect(isKickoff("[Message from Halterio chat Alpha]")).toBe(false);
    expect(isKickoff(undefined)).toBe(false);
  });

  test("is the desktop's text, word for word", () => {
    expect(kickoffPrompt("Ant")).toBe(
      "[Halterio: the person just made you, Ant, a lead in the Hive. Nobody typed this.]\n\n" +
        "Say hello in two or three sentences: who you are, that you plan the work, keep the notes and run a crew of sessions that do the building, reviewing and research, and that the person steers. Then ask two things: what you are for (which project or area of work), and what to start on first. Start nothing yet, and don't mention this message.",
    );
  });
});

describe("the kickoff with a purpose (purpose.rs `kickoff_prompt_for`)", () => {
  test("is the desktop's text, word for word, and asks only what to start on", () => {
    expect(kickoffPromptFor("Checkout", undefined)).toBe(kickoffPrompt("Checkout"));
    expect(kickoffPromptFor("Checkout", "  ")).toBe(kickoffPrompt("Checkout"));
    expect(kickoffPromptFor("Checkout", "Keep the\ncheckout green")).toBe(
      "[Halterio: the person just made you, Checkout, a lead in the Hive. Nobody typed this.]\n\n" +
        "The person said what you are for: “Keep the checkout green”. Say hello in two or three sentences: who you are, that you plan the work, keep the notes and run a crew of sessions that do the building, reviewing and research, and that the person steers. Say in one sentence what you take your purpose to mean, then ask what to start on first. Start nothing yet, and don't mention this message.",
    );
    expect(isKickoff(kickoffPromptFor("Checkout", "x"))).toBe(true);
  });
});

describe("a paused bug (proto `paused_line`, paused.rs `with_paused`)", () => {
  test("its line counts what waits and keeps what needs the person", () => {
    expect(pausedLine(0)).toBe("Paused");
    expect(pausedLine(1)).toBe("Paused · 1 waiting");
    expect(pausedLine(3)).toBe("Paused · 3 waiting");
    expect(withPaused({ quiet: "2 running" }, undefined)).toEqual({ quiet: "2 running" });
    expect(withPaused({ quiet: "2 running" }, 3)).toEqual({ quiet: "Paused · 3 waiting" });
    expect(withPaused({ attention: "2 need you", quiet: "1 running" }, 0)).toEqual({ attention: "2 need you", quiet: "Paused" });
    expect(withPaused({ attention: "Answer its question" }, 0)).toEqual({ attention: "Answer its question", quiet: "Paused" });
    // It asks, and its crew wait on the person too: they stay (paused.rs `needs_part`).
    expect(withPaused({ attention: "Answer its question", quiet: "2 more need you" }, 1)).toEqual({ attention: "Answer its question", quiet: "2 more need you · Paused · 1 waiting" });
    expect(withPaused({ attention: "Answer its question", quiet: "1 more needs you" }, 0)).toEqual({ attention: "Answer its question", quiet: "1 more needs you · Paused" });
  });
});

describe("a bug's line (shell/hive.rs bug_line_with)", () => {
  test("alone, it says what the bug is doing", () => {
    expect(bugLine("awaitingInput", crew(0), "x")).toEqual({ attention: "Answer its question" });
    expect(bugLine("working", crew(0), "x")).toEqual({ quiet: "Running" });
    expect(bugLine("errored", crew(0), "x")).toEqual({ quiet: "Failed" });
    expect(bugLine("completed", crew(0), "x")).toEqual({ quiet: "Done" });
  });

  test("alone and idle, its last message on one line; never the kickoff", () => {
    expect(bugLine("idle", crew(0), "Noted:\n  every release")).toEqual({ quiet: "Noted: every release" });
    expect(bugLine("idle", crew(0), undefined)).toEqual({ quiet: "No messages yet" });
    expect(bugLine("idle", crew(0), "   ")).toEqual({ quiet: "No messages yet" });
    expect(bugLine("idle", crew(0), kickoffPrompt("Ant"))).toEqual({ quiet: "No messages yet" });
  });

  test("with a crew, everyone counted, the bug included", () => {
    expect(bugLine("idle", crew(4, 1, 3), undefined)).toEqual({ attention: "1 needs you", quiet: "3 running" });
    expect(bugLine("awaitingInput", crew(4, 1, 0), undefined)).toEqual({ attention: "Answer its question", quiet: "1 more needs you" });
    expect(bugLine("working", crew(2, 0, 1), undefined)).toEqual({ quiet: "2 running" });
    expect(bugLine("idle", crew(3), "x")).toEqual({ quiet: "3 in the crew" });
    // The desktop's cases (shell/hive/tests.rs); its rollup's `running` counts the waiting ones too.
    expect(bugLine("working", crew(5, 1, 2), undefined)).toEqual({ attention: "1 needs you", quiet: "3 running" });
    expect(bugLine("awaitingInput", crew(2, 1, 0), undefined)).toEqual({ attention: "Answer its question", quiet: "1 more needs you" });
    expect(bugLine("idle", crew(3, 0, 2), undefined)).toEqual({ quiet: "2 running" });
  });

  test("its digest counts with its crew (needs.rs `a_bug_s_row_counts_its_digest_and_says_when_it_asks`)", () => {
    // The desktop's rollup(3, 1, 2) counts the waiting one among the running; the web's doesn't.
    const withCrew = crew(3, 1, 1);
    expect(bugLine("idle", crew(0), "x", 2)).toEqual({ attention: "2 need you" });
    expect(bugLine("working", withCrew, undefined, 1)).toEqual({ attention: "2 need you", quiet: "2 running" });
    expect(bugLine("awaitingInput", withCrew, undefined, 1)).toEqual({ attention: "Answer its question", quiet: "2 more need you" });
    expect(bugLine("awaitingInput", crew(0), undefined, 0)).toEqual({ attention: "Answer its question" });
    expect(bugStatus("idle", crew(0), 1)).toBe("awaitingInput");
    expect(bugStatus("idle", crew(0), 0)).toBe("idle");
  });

  test("the face wears the crew's need first", () => {
    expect(bugStatus("idle", crew(2, 1, 0))).toBe("awaitingInput");
    expect(bugStatus("working", crew(2, 1, 0))).toBe("awaitingInput");
    expect(bugStatus("idle", crew(2, 0, 1))).toBe("working");
    expect(bugStatus("errored", crew(2))).toBe("errored");
    expect(bugStatus("completed", crew(0))).toBe("completed");
  });
});

describe("faces (face.rs)", () => {
  test("every face is a mirrored nine by nine with a body", () => {
    for (const species of SPECIES) {
      for (const half of halfRows(species)) {
        expect(half).toHaveLength(Math.floor(FACE_CELLS / 2) + 1);
        expect(/^[.XxoG]+$/.test(half)).toBe(true);
      }
      const dots = faceDots(species);
      expect(dots).toHaveLength(FACE_CELLS);
      for (const row of dots) expect(row).toEqual([...row].reverse());
      // The moth is the slimmest: seven dots down its centre line.
      expect(dots.flat().filter((d) => d === "X").length).toBeGreaterThanOrEqual(7);
    }
  });

  test("no two species share a face or a hue; only the firefly glows", () => {
    expect(new Set(SPECIES.map((s) => halfRows(s).join(""))).size).toBe(SPECIES.length);
    const hues = SPECIES.map((s) => SPECIES_HUE[s]).sort((a, b) => a - b);
    for (let i = 1; i < hues.length; i++) expect((hues[i] as number) - (hues[i - 1] as number)).toBeGreaterThanOrEqual(20);
    for (const s of SPECIES) expect(faceDots(s).flat().includes("G")).toBe(s === "firefly");
  });

  test("the ant is the desktop's ant", () => {
    expect(faceDots("ant")[0]?.join("")).toBe(".o.....o.");
    expect(faceDots("ant")[7]?.join("")).toBe("o.XXXXX.o");
  });

  test("dots are whole device pixels with a gap at every scale", () => {
    for (const cell of [3, 4, 5, 8, 9]) {
      for (const scale of [1, 1.25, 1.5, 2, 3]) {
        const [pitch, dot] = faceDotMetrics(cell, scale);
        expect(Number.isInteger(pitch) && Number.isInteger(dot)).toBe(true);
        expect(dot >= 1 && pitch - dot >= 1).toBe(true);
      }
    }
    // A Retina sidebar row at 3 px a cell: 5 px dots, 1 px gaps.
    expect(faceDotMetrics(3, 2)).toEqual([6, 5]);
  });
});

describe("the Overview's files (overview.rs)", () => {
  test("a card shows the first lines that aren't a heading or blank", () => {
    expect(cardLines("# Rules\n\n- Never merge without a review.\n* Ask first.\n\nThird\nFourth")).toEqual(["Never merge without a review.", "Ask first.", "Third"]);
    expect(cardLines("# Only a heading\n")).toEqual([]);
  });

  test("a report reads by its name", () => {
    expect(fileLabel("reports/fix-it-0f3a91c2.md")).toEqual({ label: "fix-it-0f3a91c2", report: true, kind: "report" });
    expect(fileLabel("RULES.md")).toEqual({ label: "RULES.md", report: false, kind: "own" });
  });

  test("a playbook reads by its name, and only a valid one (H17, playbook.rs `playbook_names`)", () => {
    expect(fileLabel("playbooks/release/SKILL.md")).toEqual({ label: "release", report: false, kind: "playbook" });
    for (const name of ["release", "a", "0", "cut-a-release-2", "a".repeat(64)]) expect(validPlaybookName(name)).toBe(true);
    for (const name of ["", "Release", "../x", "a b", "-x", "a_b", "a.b", "a/b", "é", "nul", "com1", "a".repeat(65)]) expect(validPlaybookName(name)).toBe(false);
    expect(fileLabel("playbooks/Bad/SKILL.md").kind).toBe("own");
    expect(cardNote("playbook", "4h ago")).toBe("playbook · 4h ago");
    expect(cardNote("playbook", undefined)).toBe("playbook");
    expect(cardNote("report", "30m ago")).toBe("report · 30m ago");
    expect(cardNote("own", "2d ago")).toBe("2d ago");
    expect(cardNote("own", undefined)).toBe("");
  });

  test("a playbook is shown without its front matter (`front_matter_is_read_only_when_closed`)", () => {
    const file = '---\nname: release\ndescription: "Bump the version."\n---\n\n# Release\n\n- Bump the version.\n- Tag from main.\n';
    expect(playbookParts(file)).toEqual({ frontMatter: true, name: "release", description: "Bump the version.", body: "# Release\n\n- Bump the version.\n- Tag from main.\n" });
    expect(playbookParts('---\nname: quote\ndescription: "Say \\"ship it\\" with C:\\\\path"\n---\n').description).toBe('Say "ship it" with C:\\path');
    expect(playbookParts("---\nname: x\nno end")).toEqual({ frontMatter: false, body: "---\nname: x\nno end" });
    expect(playbookParts("---\nA rule, a line, a rule\n---\nBody")).toEqual({ frontMatter: false, body: "---\nA rule, a line, a rule\n---\nBody" });
    expect(playbookParts("Just a body\n")).toEqual({ frontMatter: false, body: "Just a body\n" });
    expect(playbookParts("---\r\nname: 'it''s'\r\ndescription:\r\n---\r\n\r\nBody")).toEqual({ frontMatter: true, name: "it's", body: "Body" });
    expect(shownText("playbooks/release/SKILL.md", file)).toBe("# Release\n\n- Bump the version.\n- Tag from main.\n");
    expect(shownText("RULES.md", file)).toBe(file);
  });

  test("headings are set apart", () => {
    expect(fileLines("## Plan\n- one")).toEqual([
      { text: "Plan", heading: true },
      { text: "- one", heading: false },
    ]);
  });

  test("a listing reads what it can", () => {
    expect(parseHomeFiles({ home: "/h", files: [{ name: "RULES.md", bytes: 3, modifiedMs: 9, preview: "x" }, { bytes: 1 }, null] })).toEqual({
      home: "/h",
      files: [{ name: "RULES.md", bytes: 3, modifiedMs: 9, preview: "x" }],
    });
    expect(parseHomeFiles(null)).toEqual({ home: "", files: [] });
  });
});

describe("a row's needsFrom (H13)", () => {
  const at = "2026-11-18T00:00:00Z";
  test("is kept beside its lines, and only when another conversation listed one", () => {
    const row = parseHiveRow("b", { member: true, species: "bee", createdAt: at, needs: ["- A", "none", "B"], needsFrom: ["b", "t1", "t2"], needsAt: at });
    expect(row?.needs).toEqual(["A", "B"]);
    expect(row?.needsFrom).toEqual(["b", "t2"]);
    expect(parseHiveRow("b", { member: true, species: "bee", createdAt: at, needs: ["A"], needsFrom: ["b"] })?.needsFrom).toBeUndefined();
    expect(parseHiveRow("b", { member: true, species: "bee", createdAt: at, needs: ["A", "B"], needsFrom: ["t1"] })?.needsFrom).toBeUndefined();
    expect(parseHiveRow("b", { member: true, species: "bee", createdAt: at, needs: ["A"] })?.needsFrom).toBeUndefined();
  });
});

describe("a face's colour (H18)", () => {
  test("nine hues, each some species' own, each with a name", () => {
    expect<number[]>([...FACE_HUES]).toEqual(SPECIES.map((s) => SPECIES_HUE[s]).sort((a, b) => a - b));
    expect(new Set(FACE_HUES.map((h) => HUE_LABEL[h])).size).toBe(9);
  });
  test("the picked one, else the species' own; anything that is no whole degree is the species' own", () => {
    expect(faceHue("bee", 262)).toBe(262);
    expect(faceHue("bee")).toBe(SPECIES_HUE.bee);
    for (const bad of [OWN_HUE, 360, 12.5, "18", null, NaN]) {
      expect(cleanHue(bad)).toBeUndefined();
      expect(faceHue("bee", bad as number)).toBe(SPECIES_HUE.bee);
    }
    expect(cleanHue(0)).toBe(0);
  });
  test("a row's hue, template and put-off lines are read; what can't be is left out", () => {
    const base = { member: true, species: "bee", spaceIds: [], githubRepos: [], createdAt: "2027-01-15T08:00:00Z" };
    expect(parseRow("c", { ...base, hue: 262, template: "metric-optimizer", needs: ["A"], needsSnoozed: [{ item: "a" }, 3] })).toMatchObject({ hue: 262, template: "metric-optimizer", snoozed: [{ item: "a" }] });
    const plain = parseRow("c", { ...base, hue: -1, template: 4, needsSnoozed: "x" });
    expect(plain && ("hue" in plain || "template" in plain || (plain.snoozed?.length ?? 0) > 0)).toBe(false);
  });
});
