import { describe, expect, test } from "bun:test";
import { BackendError } from "../../../lib/backend/backend";
import type { CommitOutcome } from "../../../lib/backend/apis/commit";
import { COMMIT_UNKNOWN, commitFailure, canCommit, canDiscard, canPush, partialTitle, snapshotOf, successCopy, summary, type TreeSnapshot } from "./commit";

const tree = (patch: Partial<TreeSnapshot> = {}): TreeSnapshot => ({ chatId: "c", checkoutId: "k", checksum: "s", fileCount: 3, additions: 12, deletions: 4, branch: "halterio/swift", truncated: false, ...patch });
const outcome = (patch: Partial<CommitOutcome> = {}): CommitOutcome => ({ sha: "0123456789abcdef", branch: "halterio/swift", pushed: false, pullRequestExisted: false, ...patch });

describe("the commit dialog's rules (commit_dialog.rs)", () => {
  test("the summary names files, lines and branch", () => {
    expect(summary(tree())).toBe("3 files, +12 −4 on halterio/swift");
    expect(summary(tree({ fileCount: 1, branch: null }))).toBe("1 file, +12 −4");
  });

  test("the default branch and a detached HEAD offer no push", () => {
    expect(canPush(tree())).toBe(true);
    expect(canPush(tree({ branch: "main" }))).toBe(false);
    expect(canPush(tree({ branch: "master" }))).toBe(false);
    expect(canPush(tree({ branch: null }))).toBe(false);
    expect(snapshotOf("c", { checkoutId: "k", deviceId: "d", cwd: "/", patch: "", files: [], additions: 0, deletions: 0, truncated: false, checksum: "x", updatedAt: "" }, "  ").branch).toBeNull();
  });

  test("commit needs changes; discard also needs the whole diff", () => {
    expect(canCommit(null)).toBe(false);
    expect(canCommit(tree({ fileCount: 0 }))).toBe(false);
    expect(canCommit(tree({ truncated: true }))).toBe(true);
    expect(canDiscard(tree({ truncated: true }))).toBe(false);
    expect(canDiscard(tree())).toBe(true);
  });

  test("a partial failure says what landed", () => {
    expect(partialTitle(outcome({ pushed: true }))).toBe("Committed 0123456 and pushed it");
    expect(partialTitle(outcome())).toBe("Committed 0123456");
  });

  test("toasts say how far the commit went", () => {
    expect(successCopy("commit", outcome()).text).toBe("Committed 0123456 on halterio/swift");
    expect(successCopy("push", outcome({ pushed: true })).text).toBe("Committed and pushed 0123456 to halterio/swift");
    const url = "https://github.com/o/r/pull/7";
    expect(successCopy("pullRequest", outcome({ pushed: true, pullRequestUrl: url }))).toEqual({ text: "Opened a pull request for halterio/swift", url });
    expect(successCopy("pullRequest", outcome({ pushed: true, pullRequestUrl: url, pullRequestExisted: true })).text).toBe("Pushed 0123456 to the open pull request");
  });

  test("a commit that was sent when the link failed may have landed: no \"Try again\"", () => {
    const sent = (code: "connection" | "timeout" | "deviceOffline") => new BackendError(code, "commit the changes");
    expect(commitFailure(sent("connection"))).toEqual({ message: COMMIT_UNKNOWN.dropped, unknown: true });
    expect(commitFailure(sent("deviceOffline"))).toEqual({ message: COMMIT_UNKNOWN.dropped, unknown: true });
    expect(commitFailure(sent("timeout"))).toEqual({ message: COMMIT_UNKNOWN.slow, unknown: true });
    expect(COMMIT_UNKNOWN.dropped).toBe("Couldn’t tell whether the commit was made, because the connection to that computer dropped while it ran. Check Changes and History before you commit again.");
    expect(COMMIT_UNKNOWN.dropped + COMMIT_UNKNOWN.slow).not.toContain("Try again");
    // Never sent, or the host said what happened: the usual sentence stands.
    const unsent = sent("connection");
    unsent.notSent = true;
    expect(commitFailure(unsent)).toEqual({ message: "Couldn’t commit the changes because the connection dropped. Try again in a moment.", unknown: false });
    const refused = new BackendError("rejected", "commit the changes", { detail: "There’s nothing to commit." });
    expect(commitFailure(refused)).toEqual({ message: "Couldn’t commit the changes. There’s nothing to commit.", unknown: false });
  });
});
