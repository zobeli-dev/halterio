// Parity with crates/proto/src/hive_done.rs, vector for vector.
import { describe, expect, test } from "bun:test";
import { reportFor, reportKey, reportLine, reportPullRequest } from "./hive-done";

const file = (name: string, modifiedMs: number) => ({ name, modifiedMs });

describe("reports (hive_done.rs)", () => {
  test("the key is the first eight letters and digits", () => {
    expect(reportKey("0f3a91c2-aa77-4e1b")).toBe("0f3a91c2");
    expect(reportKey("ab-cd-ef-gh-ij")).toBe("abcdefgh");
    expect(reportKey("77aa")).toBe("77aa");
    expect(reportKey("--")).toBe("");
  });

  test("a report is found by its key and the newest wins", () => {
    const files = [file("NOTES.md", 9), file("reports/x0f3a91c2.md", 9), file("reports/fix-it-0f3a91c2.md", 1), file("reports/0f3a91c2.md", 2), file("reports/other-77aa0000.md", 9)];
    expect(reportFor(files, "0f3a91c2-aa")?.name).toBe("reports/0f3a91c2.md");
    expect(reportFor(files.slice(0, 3), "0f3a91c2-aa")?.name).toBe("reports/fix-it-0f3a91c2.md");
    expect(reportFor(files.slice(0, 2), "0f3a91c2-aa")).toBeUndefined();
    expect(reportFor(files, "--")).toBeUndefined();
  });

  test("the line skips headings and the engine's labels", () => {
    expect(reportLine("# Fix it\n\nIts result: done\nGreen now.\nPull request: https://x/pull/1\n")).toBe("Green now.");
    expect(reportLine("# T\n\nIts last reply:\nI fixed it.\n")).toBe("I fixed it.");
    expect(reportLine("# T\n\n- Totals round half up\n")).toBe("Totals round half up");
    const cut = reportLine("a".repeat(200)) ?? "";
    expect(Array.from(cut)).toHaveLength(160);
    expect(cut.endsWith("…")).toBe(true);
    expect(reportLine("# Only\n\n## Headings\n")).toBeUndefined();
    expect(reportLine("# T\n\n**Done.** Totals round half up.\n")).toBe("**Done.** Totals round half up.");
    expect(reportLine("#412 is merged, CI is green\n")).toBe("#412 is merged, CI is green");
    expect(reportLine("  - * nested\n")).toBe("nested");
    expect(reportLine("Its result: done\nBranch: x\n")).toBeUndefined();
  });

  test("the pull request is read from its line", () => {
    expect(reportPullRequest("# Coupons\n\nIts result: done\nApplied.\nPull request: https://github.com/acme/fieldnotes/pull/412\n")).toEqual({
      url: "https://github.com/acme/fieldnotes/pull/412",
      number: 412,
    });
    expect(reportPullRequest("Pull request: https://example.com/review\n")).toEqual({ url: "https://example.com/review" });
  });

  test("only a whole http link is a pull request", () => {
    expect(reportPullRequest("Pull request: not opened, tests still fail\n")).toBeUndefined();
    expect(reportPullRequest("Pull request: none yet\n")).toBeUndefined();
    expect(reportPullRequest("Pull request: file:///x/412\n")).toBeUndefined();
    expect(reportPullRequest("Pull request: \\\\host\\share\\tool.exe\n")).toBeUndefined();
    expect(reportPullRequest("Pull request: https://x/pull/1 rm -rf\n")).toBeUndefined();
    // The preview was cut inside the line: no chip rather than #41.
    expect(reportPullRequest("Applied.\nPull request: https://github.com/acme/app/pull/41")).toBeUndefined();
    expect(reportPullRequest("Pull request: none\nPull request: https://g/p/pull/7\n")).toEqual({ url: "https://g/p/pull/7", number: 7 });
    expect(reportPullRequest("Its result: done\nNo pull request.")).toBeUndefined();
  });
});
