import { describe, expect, test } from "bun:test";
import { followUpFailure, historyOf, outcomeOf, refusal } from "./commit";

describe("commit errors as sentences", () => {
  test("the engine's refusals become sentences; its raw text stays on raw", () => {
    const e = refusal("commit the changes", new Error("an agent is active in this working tree"));
    expect(e.message).toBe("Couldn’t commit the changes. An agent is working in this checkout. Wait for its turn to end, or stop it.");
    expect(e.raw).toBe("an agent is active in this working tree");
    expect(refusal("commit the changes", "the working tree changed since you opened the commit dialog").message).toBe("Couldn’t commit the changes. The changes moved since you opened this. Look them over again.");
    expect(refusal("discard the changes", "working tree changed since the confirmation was opened").message).toContain("The changes moved");
    expect(refusal("commit the changes", "Halterio never pushes the default branch (main); commit only, or move the work to a branch of its own").message).toBe(
      "Couldn’t commit the changes. Halterio never pushes the default branch. Commit only, or move the work to a branch of its own.",
    );
    expect(refusal("discard the changes", "cannot safely discard a partial diff snapshot").message).toContain("too large to check");
    expect(refusal("discard the changes", "cannot safely discard a truncated working-tree status").message).toContain("too large to check");
    expect(refusal("commit the changes", "chat checkout changed since the confirmation was opened").message).toBe("Couldn’t commit the changes. The session moved to another checkout. Open Changes again.");
    expect(refusal("discard the changes", "cannot discard submodule or directory changes safely").message).toBe(
      "Couldn’t discard the changes. The working tree has a submodule or a nested repository, so it can’t be discarded from here.",
    );
    expect(refusal("discard the changes", "cannot discard an untracked nested repository safely").message).toContain("nested repository");
  });

  test("a draft the agent couldn't write reads once", () => {
    expect(refusal("write a commit message", "Could not write a commit message. Write one, or try again.").message).toBe(
      "Couldn’t write a commit message. The agent didn’t return one. Write it yourself, or try again.",
    );
  });

  test("transport failures keep their usual sentences", () => {
    expect(refusal("commit the changes", new Error("connection closed")).message).toBe("Couldn’t commit the changes because the connection dropped. Try again in a moment.");
    expect(refusal("commit the changes", "unknown method: CommitCheckout").code).toBe("outdated");
  });

  test("git's output after an unknown failure is never shown", () => {
    const e = refusal("commit the changes", "fatal: something odd /Users/x/repo: error 0x12");
    expect(e.message).toBe("Couldn’t commit the changes. Try again.");
  });

  test("a failed push or pull request says why, without git's text", () => {
    expect(followUpFailure("the push failed: this repository has no remote to push to")).toBe("Couldn’t push the branch because this repository has no remote to push to.");
    expect(followUpFailure("the push failed: ! [rejected] x -> x (fetch first)\nerror: failed to push some refs")).toBe("Couldn’t push the branch because the remote has commits this branch doesn’t have. Pull them first.");
    expect(followUpFailure("the push failed: fatal: could not read Username for 'https://github.com': terminal prompts disabled")).toBe("Couldn’t push the branch because Git couldn’t sign in to the remote on that computer.");
    expect(followUpFailure("the pull request failed: gh is not installed or not on PATH")).toBe("Couldn’t open the pull request because GitHub CLI (gh) isn’t installed on that computer.");
    expect(followUpFailure("the pull request failed: To get started with GitHub CLI, please run:  gh auth login")).toBe("Couldn’t open the pull request because GitHub CLI (gh) isn’t signed in on that computer.");
    expect(followUpFailure("the push failed: weird")).toBe("Couldn’t push the branch. The remote refused it.");
  });

  test("outcomes and history pages are read defensively", () => {
    expect(outcomeOf({ sha: "abc", branch: "b", pushed: true, pullRequestUrl: "javascript:alert(1)", error: "the push failed: no remote to push to" })).toEqual({
      sha: "abc",
      branch: "b",
      pushed: true,
      pullRequestExisted: false,
      error: "Couldn’t push the branch because this repository has no remote to push to.",
    });
    const page = historyOf({ commits: [{ sha: "a", parentShas: ["b"], subject: "s", authorName: "n", authoredAt: "2026-01-01T00:00:00Z", refs: [{ kind: "branch", label: "main" }, { kind: "bogus", label: "x" }] }, { nope: 1 }], nextCursor: 50 });
    expect(page.commits).toHaveLength(1);
    expect(page.commits[0]?.refs).toEqual([{ kind: "branch", label: "main" }]);
    expect(page.nextCursor).toBe(50);
    expect(page.headSha).toBeNull();
  });
});
