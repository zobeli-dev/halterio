// Parity with crates/proto/src/hive/own_templates.rs, test for test.
import { describe, expect, test } from "bun:test";
import { isKickoff } from "./hive";
import { BUG_TEMPLATES } from "./hive-templates";
import { OWN_NO_NAME, OWN_TOO_LONG, checkOwnTemplate, newOwnId, ownKickoff, parseOwnTemplate, rulesOf, sortOwnTemplates, validOwnId, type OwnTemplate } from "./hive-own-templates";

const own = (): OwnTemplate => ({
  id: "my-0a1b",
  name: " Shop\nkeeper ",
  description: "Keeps the shop green",
  purpose: "“Keep the shop green”",
  rules: ["Never push.", " ", "Never push.", "Ask  first."],
  crew: ["Run the tests."],
  createdAt: 0,
});
const clean = (): OwnTemplate => {
  const checked = checkOwnTemplate(own());
  if (!("template" in checked)) throw new Error(checked.problem);
  return checked.template;
};

describe("own templates (own_templates.rs)", () => {
  test("a template is tidied and its rules are never cut", () => {
    expect(clean()).toMatchObject({ name: "Shop keeper", purpose: "Keep the shop green", rules: ["Never push.", "Ask first."] });
    expect(checkOwnTemplate(clean())).toEqual({ template: clean() });
    const bad = (change: Partial<OwnTemplate>) => checkOwnTemplate({ ...own(), ...change });
    expect(bad({ rules: ["x".repeat(401)] })).toEqual({ problem: OWN_TOO_LONG });
    expect(bad({ crew: Array.from({ length: 41 }, (_, n) => `Rule ${n}`) })).toEqual({ problem: OWN_TOO_LONG });
    // 10 KB of bytes, not of characters.
    expect(bad({ rules: Array.from({ length: 39 }, (_, n) => `${n} ${"é".repeat(150)}`) })).toEqual({ problem: OWN_TOO_LONG });
    expect(bad({ name: "  " })).toEqual({ problem: OWN_NO_NAME });
    for (const id of ["qa-tester", "my-", "my-A", "", "my-x/y"]) expect(validOwnId(id)).toBe(false);
    expect(BUG_TEMPLATES.every((t) => !validOwnId(t.id))).toBe(true);
    expect(validOwnId(newOwnId())).toBe(true);
  });

  test("a file gives its rules", () => {
    expect(rulesOf("# Rules for Shop\n\n- Never push.\r\n* Ask first.\nPlain line\n- \n")).toEqual(["Never push.", "Ask first.", "Plain line"]);
  });

  test("its first message carries the rules", () => {
    const kickoff = ownKickoff("Till", clean());
    expect(isKickoff(kickoff)).toBe(true);
    expect(kickoff).toBe(
      "[Halterio: the person just made you, Till, a lead in the Hive, from the person’s “Shop keeper” template. Nobody typed this.]\n\n" +
        "You are for this: Keep the shop green\n\n" +
        "Halterio put your rules in RULES.md and your crew’s in CREW.md (the Halterio `hive_file` tool reads them). If either lacks any of these, save them there before anything else.\n" +
        "Your rules:\n- Never push.\n- Ask first.\nYour crew’s rules:\n- Run the tests.\n\n" +
        "Say hello in two or three sentences: who you are and what you are for, and that the person steers. Then ask one thing: what to start on first. Start nothing yet, and don’t mention this message.",
    );
    expect(ownKickoff("Till", clean(), "Count the till")).toContain("You are for this: Count the till\n");
    const bare = ownKickoff("Till", { ...clean(), purpose: "", rules: [] });
    expect(bare).not.toContain("You are for this");
    expect(bare).toContain("Your rules:\n- (none yet)\n");
    expect(bare).toContain("what you are for (which project or area of work)");
  });

  test("a row that can't be read is no template", () => {
    const row = { name: "Shop keeper", purpose: "", rules: ["Never push."], createdAt: "2026-12-28T00:00:00Z" };
    expect(parseOwnTemplate("my-a", row)).toMatchObject({ id: "my-a", description: "", crew: [], rules: ["Never push."] });
    expect(parseOwnTemplate("qa-tester", row)).toBeUndefined();
    expect(parseOwnTemplate("my-a", { ...row, createdAt: "?" })).toBeUndefined();
    expect(parseOwnTemplate("my-a", { ...row, rules: "Never push." })).toBeUndefined();
    expect(parseOwnTemplate("my-a", { ...row, name: 4 })).toBeUndefined();
    const at = (id: string, createdAt: number): OwnTemplate => ({ ...clean(), id, createdAt });
    expect(sortOwnTemplates([at("my-c", 9), at("my-b", 5), at("my-a", 5)]).map((t) => t.id)).toEqual(["my-a", "my-b", "my-c"]);
  });
});
