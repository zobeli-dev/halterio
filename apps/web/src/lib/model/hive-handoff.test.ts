// Parity with crates/proto/src/hive_handoff.rs's tests, the same vectors.
import { describe, expect, test } from "bun:test";
import { TITLE_CHARS, display, handoffMessage, isHandoff, mentionLink, mentionedBug, mentions, onlyChips, preview } from "./hive-handoff";

describe("a hand-off to a bug (hive_handoff.rs)", () => {
  test("a chip names its bug and escapes the name", () => {
    expect(mentionLink("Scout", "bug-1")).toBe("[@Scout](halterio-hive:bug-1)");
    const odd = mentionLink("Fix [v2]\nnow", "bug-2") as string;
    expect(odd).toBe("[@Fix \\[v2\\] now](halterio-hive:bug-2)");
    const found = mentions(`hi ${odd}`);
    expect(found).toHaveLength(1);
    expect(found[0]?.name).toBe("Fix [v2] now");
    expect(found[0]?.chatId).toBe("bug-2");
    expect(mentionLink("Scout", "../x")).toBeUndefined();
    expect(mentionLink("Scout", "")).toBeUndefined();
    expect(mentions("[@*nightly*](halterio-hive:b)")[0]?.name).toBe("*nightly*");
  });

  test("the first bug chip is the destination", () => {
    const text = "See [notes](halterio-file:docs/notes.md) and [@Scout](halterio-hive:bug-1), then [@Ant](halterio-hive:bug-2).";
    const bug = mentionedBug(text);
    expect([bug?.chatId, bug?.name]).toEqual(["bug-1", "Scout"]);
    expect(text.slice(bug?.start, bug?.end)).toBe("[@Scout](halterio-hive:bug-1)");
    expect(mentionedBug("[notes](halterio-file:docs/notes.md)")).toBeUndefined();
    expect(mentionedBug("[Scout](halterio-hive:bug-1)")).toBeUndefined();
    expect(mentionedBug("\\[@Scout\\](halterio-hive:bug-1)")).toBeUndefined();
    expect(mentionedBug("`[@Scout](halterio-hive:bug-1)`")).toBeUndefined();
    expect(mentionedBug("[@Scout](halterio-hive:a/b)")).toBeUndefined();
  });

  test("the message says where it came from", () => {
    const sent = handoffMessage("[@Scout](halterio-hive:bug-1) look at the flaky test.\n", { title: "Fix login", chatId: "0123abcd-ef" });
    expect(sent).toBe(
      "[Handed to you by the person from Halterio chat “Fix login” (0123abcd). Read that session with the Halterio `read_chat` tool, chat 0123abcd-ef, if you need more.]\n\nScout look at the flaky test.",
    );
    expect(isHandoff(sent)).toBe(true);
    expect(display(sent)).toBe("From Fix login\n\nScout look at the flaky test.");
    const canvas = handoffMessage("Ask [@Scout](halterio-hive:bug-1) about it");
    expect(canvas).toBe("[Handed to you by the person in Halterio.]\n\nAsk Scout about it");
    expect(display(canvas)).toBe("Ask Scout about it");
    expect(handoffMessage("[@Scout](halterio-hive:b) read [notes](halterio-file:docs/my%20notes.md) and [src](halterio-file:src/)")).toBe(
      "[Handed to you by the person in Halterio.]\n\nScout read docs/my notes.md and src/",
    );
  });

  test("a title can't break the header", () => {
    const sent = handoffMessage("Go.", { title: "Fix ] the\nlogin ”now”", chatId: "c1" });
    expect(sent.startsWith("[Handed to you by the person from Halterio chat “Fix the login now” (c1).")).toBe(true);
    expect(display(sent)).toBe("From Fix the login now\n\nGo.");
    const long = handoffMessage("Go.", { title: "a".repeat(200), chatId: "c1" });
    const title = (display(long) ?? "").slice("From ".length).split("\n")[0] ?? "";
    expect(Array.from(title)).toHaveLength(TITLE_CHARS);
    expect(title.endsWith("…")).toBe(true);
    expect(display(handoffMessage("Go.", { title: "  ", chatId: "c1" }))).toBe("From Untitled session\n\nGo.");
  });

  test("other messages are left alone", () => {
    expect(display("Do it.")).toBeUndefined();
    expect(isHandoff("Do it.")).toBe(false);
    expect(isHandoff("[Handed to you by the person, they said]")).toBe(false);
    expect(display("[Message from Halterio chat x]\n\nhi")).toBeUndefined();
    expect(preview("Do it.")).toBeUndefined();
  });

  test("a row's preview is one line, an older host's cut header too", () => {
    const sent = handoffMessage("Look at\nthis.", { title: "Fix login", chatId: "0123abcd-ef" });
    expect(preview(sent)).toBe("From Fix login: Look at this.");
    expect(preview(handoffMessage("Go."))).toBe("Go.");
    const cut = Array.from(sent).slice(0, 120).join("");
    expect(preview(cut)).toBe("From Fix login");
    expect(isHandoff(cut)).toBe(false);
    const long = `Refactor ${"the session list ".repeat(4)}`;
    const cutLong = Array.from(handoffMessage("Go.", { title: long, chatId: "0123abcd-ef" })).slice(0, 120).join("");
    expect(preview(cutLong)?.startsWith("From Refactor the session list")).toBe(true);
  });

  test("only chips: nothing to hand over", () => {
    expect(onlyChips(" [@Scout](halterio-hive:b) ")).toBe(true);
    expect(onlyChips("[@Scout](halterio-hive:b) go")).toBe(false);
  });
});
