import { describe, expect, test } from "bun:test";
import { DEFAULT_USE, USE_BOUNDS } from "../../lib/model/cloud-use";
import type { CloudProviders } from "../../lib/model/types";
import { USE_CHOICES, choiceText, choicesFor, minutesText, parseMaximum, signInWords, type UseChoice } from "./use-rules";

describe("how agents use Cloud", () => {
  test("values in words", () => {
    expect(choiceText("warnAt", 1)).toBe("From 1 machine");
    expect(choiceText("computerIdleMinutes", 90)).toBe("After 1 hour 30 minutes");
    expect(minutesText(1440)).toBe("24 hours");
    expect(choiceText("deleteStoppedDays", 1)).toBe("After 1 day");
    expect(choiceText("sandboxIdleMinutes", null)).toBe("Never");
  });

  test("every choice is one the edge takes, the default among them", () => {
    for (const key of Object.keys(USE_CHOICES) as UseChoice[]) {
      const [least, most] = USE_BOUNDS[key];
      expect(USE_CHOICES[key].offered.every((n) => n >= least && n <= most)).toBe(true);
      expect(choicesFor(key, null)).toContain(DEFAULT_USE[key]);
      expect(choicesFor(key, null).at(-1)).toBeNull();
    }
  });

  test("sign-ins are named by their provider", () => {
    const list = (...connected: string[]) =>
      ({
        providers: [
          { id: "boat", name: "Boat", agentsUrl: "https://boat.example", agentsHint: "Under Personal." },
          { id: "tug", name: "Tug", agentsUrl: "https://tug.example" },
          { id: "sprites", name: "Sprites" },
        ],
        connections: connected.map((provider) => ({ provider })),
      }) as unknown as CloudProviders;
    expect(signInWords(list("sprites", "boat")).title).toBe("Start Cloud computers with my Boat sign-ins");
    expect(signInWords(list("boat")).on).toEndWith("Under Personal.");
    expect(signInWords(list("boat", "tug")).title).toBe("Start Cloud computers with my cloud provider sign-ins");
    expect(signInWords(list("boat", "tug")).on).not.toContain("Under Personal");
    expect(signInWords(undefined).off).toContain("cloud provider account");
  });

  // crates/ui/src/settings/cloud/agent_use.rs and crates/mobile-link/src/cloud_use.rs have the same.
  test("words and choices are the other apps'", () => {
    expect(USE_CHOICES.warnAt.label).toBe("Warn me when many run");
    expect(USE_CHOICES.warnAt.note).toStartWith("Counts every machine that runs");
    expect(choicesFor("warnAt", null)).toEqual([2, 3, 5, 8, 12, 16, 50, null]);
    expect(choicesFor("sandboxIdleMinutes", null)).toEqual([5, 15, 30, 60, 120, 240, 1440, null]);
    // Boat, for one, deletes a stopped machine after 14 days.
    expect(USE_CHOICES.deleteStoppedDays.never).toEndWith("Your provider may delete them sooner.");
  });

  test("a number set in another app is offered in its place", () => {
    expect(choicesFor("deleteStoppedDays", 10)).toEqual([1, 3, 7, 10, 14, 30, 90, 365, null]);
  });

  test("the typed maximum", () => {
    expect(parseMaximum(" 12 ")).toBe(12);
    for (const bad of ["", "0", "1001", "2.5", "-3", "1e2"]) expect(parseMaximum(bad)).toBeUndefined();
  });
});
