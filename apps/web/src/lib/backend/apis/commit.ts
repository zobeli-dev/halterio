// The Changes pane's git actions (WA15): commit with a drafted message, push and open a
// pull request, discard the working tree, and the checkout's history. The same engine
// RPCs as the desktop's Changes pane (crates/ui/src/shell/commit_dialog.rs, Q9 in
// docs/design/quality-of-life.md), with the same rules, which the host checks again:
//   - a commit is of the whole working tree the person was shown (`expectedChecksum`),
//   - nothing runs while an agent works in that checkout,
//   - a push names the branch on both sides and never lands on the default branch,
//   - discard restores tracked files to HEAD and removes only the untracked ones git listed.
//
// Every method rejects with a `BackendError` whose message is the sentence to show.

/** How far `commit` goes after the commit. `CommitFollowUp` in crates/proto/src/commit_checkout.rs. */
export type CommitFollowUp = "commit" | "push" | "pullRequest";

/** The working tree a commit or a discard is about: what the person was shown. */
export interface WorkingTreeRef {
  chatId: string;
  /** `CheckoutDiff.checkoutId` of the working-tree diff on screen. */
  checkoutId: string;
  /** `CheckoutDiff.checksum` of that diff. The host refuses when the tree has moved since. */
  expectedChecksum: string;
}

export interface CommitRequest extends WorkingTreeRef {
  /** Subject, then a blank line and the body. Trimmed; must not be empty. */
  message: string;
  then: CommitFollowUp;
}

/** `CommitCheckoutOutcome`, with the failure after the commit turned into a sentence. */
export interface CommitOutcome {
  /** The new commit. */
  sha: string;
  /** The branch it landed on; null when HEAD is detached. */
  branch: string | null;
  pushed: boolean;
  pullRequestUrl?: string;
  /** The branch already had this open pull request, so none was created. */
  pullRequestExisted: boolean;
  /**
   * The commit landed, then the push or the pull request failed: one sentence ("Couldn’t
   * push the branch because the remote has commits it doesn’t have."). The commit stays.
   */
  error?: string;
}

/** A drafted commit message. */
export interface CommitDraft {
  message: string;
  /** The repository's recent subjects follow Conventional Commits, so the draft does too. */
  conventional: boolean;
}

/** A ref drawn beside a commit in History. */
export interface HistoryRef {
  kind: "branch" | "remote" | "tag";
  label: string;
}

/** `GitHistoryCommit`. */
export interface HistoryCommit {
  sha: string;
  parentShas: string[];
  subject: string;
  authorName: string;
  /** RFC 3339. */
  authoredAt: string;
  refs: HistoryRef[];
}

/** `GitHistoryPage`, trimmed to what the web app shows. */
export interface HistoryPage {
  commits: HistoryCommit[];
  headSha: string | null;
  /** Pass as `cursor` for the next page; null at the end. */
  nextCursor: number | null;
  totalCount: number | null;
  /** The branch against the repository's integration branch, from local refs only. */
  comparison?: { base: string; ahead: number; behind: number };
}

export interface CommitApi {
  /**
   * Write a commit message for the working tree with the session's own agent (text only:
   * the model sees the diff, never the files). Up to 90 s.
   * RPC: `DraftCommitMessage {chatId, checkoutId}` (host).
   */
  draftMessage(tree: Pick<WorkingTreeRef, "chatId" | "checkoutId">): Promise<CommitDraft>;
  /**
   * Commit every change in the working tree, then push the branch and open (or reuse) its
   * pull request when `then` asks. Rejects when nothing was committed; once the commit
   * lands it resolves, and a failed push or pull request is `outcome.error`. The pull
   * request is linked to the session. RPC: `CommitCheckout {chatId, checkoutId,
   * expectedChecksum, message, then}` (host; up to 6 minutes for hooks, push and `gh`).
   *
   * The host runs the commit only while the call is open: when the page closes or the
   * relay drops mid-call, the engine drops the work with the call, which can leave the
   * changes staged with no commit made (unlike DiscardWorkingTree, which the engine runs
   * in a task of its own). Keep the page open while it runs. A call that was on the wire
   * when the link failed rejects with code `connection`, `timeout` or `deviceOffline` and
   * `notSent` false: the commit may have landed with only the reply lost, so the UI must
   * not say "Try again" (ui/surfaces/changes/commit.ts `commitFailure`).
   */
  commit(request: CommitRequest): Promise<CommitOutcome>;
  /**
   * Restore tracked files to HEAD and remove the untracked ones git listed, in the
   * session's own checkout only. Refused for a truncated diff, a tree that moved, and
   * while an agent works there. RPC: `DiscardWorkingTree {chatId, checkoutId, expectedChecksum}` (host).
   */
  discard(tree: WorkingTreeRef): Promise<void>;
  /**
   * The commits of the session's checkout, newest first, a page at a time.
   * RPC: `ListGitHistory {cwd, cursor, limit}` (host).
   */
  history(chatId: string, page?: { cursor?: number; limit?: number }): Promise<HistoryPage>;
}
