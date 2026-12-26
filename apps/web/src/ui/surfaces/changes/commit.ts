// The commit dialog's rules and words, from crates/ui/src/shell/commit_dialog.rs (Q9) and
// the Changes pane's `commit_request` / `discard_request` (crates/ui/src/changes.rs).

import { BackendError, userError } from "../../../lib/backend/backend";
import type { CommitFollowUp, CommitOutcome } from "../../../lib/backend/apis/commit";
import { isDefaultBranchName } from "../../../lib/model/git";
import type { CheckoutDiff } from "../../../lib/model/types";

/** The working tree a commit or discard acts on: the snapshot the person is looking at. */
export interface TreeSnapshot {
  chatId: string;
  checkoutId: string;
  checksum: string;
  fileCount: number;
  additions: number;
  deletions: number;
  /** The session's branch; null when detached or unknown. */
  branch: string | null;
  truncated: boolean;
}

export function snapshotOf(chatId: string, diff: CheckoutDiff, branch: string | null | undefined): TreeSnapshot {
  return {
    chatId,
    checkoutId: diff.checkoutId,
    checksum: diff.checksum,
    fileCount: diff.files.length,
    additions: diff.additions,
    deletions: diff.deletions,
    branch: branch?.trim() ? branch : null,
    truncated: diff.truncated,
  };
}

/** Commit is offered on the working tree with changes. A truncated diff can be committed: the checksum still pins it. */
export function canCommit(tree: TreeSnapshot | null): boolean {
  return tree !== null && tree.fileCount > 0;
}

/** Discard needs the whole diff: a truncated one can't be checked, so the host refuses it. */
export function canDiscard(tree: TreeSnapshot | null): boolean {
  return tree !== null && tree.fileCount > 0 && !tree.truncated;
}

/** A branch to push, and not the default one: the host refuses those before committing, so the dialog doesn't offer them. */
export function canPush(tree: TreeSnapshot): boolean {
  return tree.branch !== null && !isDefaultBranchName(tree.branch);
}

export const short = (sha: string): string => sha.slice(0, 7);

/** "3 files, +12 −4 on halterio/swift". */
export function summary(tree: TreeSnapshot): string {
  const files = tree.fileCount === 1 ? "1 file" : `${tree.fileCount} files`;
  return `${files}, +${tree.additions} −${tree.deletions}${tree.branch ? ` on ${tree.branch}` : ""}`;
}

export function runningCopy(then: CommitFollowUp): string {
  return then === "commit" ? "Committing…" : then === "push" ? "Committing and pushing…" : "Committing, pushing and opening a pull request…";
}

/** How far a commit got before its push or pull request failed: "Committed 3f2a9c1 and pushed it". */
export function partialTitle(outcome: CommitOutcome): string {
  return outcome.pushed ? `Committed ${short(outcome.sha)} and pushed it` : `Committed ${short(outcome.sha)}`;
}

/** What a finished commit says in a toast, and the pull request to open from it. */
export function successCopy(then: CommitFollowUp, outcome: CommitOutcome): { text: string; url?: string } {
  const sha = short(outcome.sha);
  const branch = outcome.branch ?? "HEAD";
  if (then === "pullRequest" && outcome.pullRequestUrl) {
    return outcome.pullRequestExisted
      ? { text: `Pushed ${sha} to the open pull request`, url: outcome.pullRequestUrl }
      : { text: `Opened a pull request for ${branch}`, url: outcome.pullRequestUrl };
  }
  if (then !== "commit" && outcome.pushed) return { text: `Committed and pushed ${sha} to ${branch}` };
  return { text: `Committed ${sha} on ${branch}` };
}

export const DISCARD_COPY = {
  title: "Discard working tree changes?",
  body: "Discard all uncommitted changes in this working tree? This can’t be undone.",
  confirm: "Discard changes",
  failed: "Couldn’t discard changes",
} as const;

/** The commit was sent, then the link failed before its reply: whether it landed is unknown. */
export const COMMIT_UNKNOWN = {
  dropped: "Couldn’t tell whether the commit was made, because the connection to that computer dropped while it ran. Check Changes and History before you commit again.",
  slow: "Couldn’t tell whether the commit was made, because that computer took too long to answer. Check Changes and History before you commit again.",
} as const;

/**
 * A failed commit as the sentence to show, and whether it may have landed anyway. A call
 * that left the browser and then lost its link (dropped, timed out, the computer went
 * offline) may have committed with only its reply lost, so it never says "Try again": a
 * retry would be refused because the tree moved, or would find the changes staged.
 */
export function commitFailure(cause: unknown): { message: string; unknown: boolean } {
  const error = userError("commit the changes", cause);
  const sent = !(cause instanceof BackendError && cause.notSent);
  if (sent && (error.code === "connection" || error.code === "deviceOffline")) return { message: COMMIT_UNKNOWN.dropped, unknown: true };
  if (sent && error.code === "timeout") return { message: COMMIT_UNKNOWN.slow, unknown: true };
  return { message: error.message, unknown: false };
}
