// The Changes pane's git actions in the demo (apis/commit.ts), with the host's rules:
// a tree that moved, an agent at work, nothing to commit and a push of the default branch
// are refused as the engine refuses them.
//
// `?demoFail=` kinds:
//   commitDraft   the message can't be drafted (the field stays empty, with a note)
//   commit        the commit itself is refused (a hook)
//   commitLost    the commit lands, then the link drops before its reply (the result is unknown)
//   push          the commit lands, then the push fails
//   openPr        the commit and push land, then opening the pull request fails
//   discard       the discard is refused (the tree moved)
//   history       History can't be read

import { BackendError } from "../../errors";
import type { CommitApi, CommitOutcome, HistoryPage } from "../../apis/commit";
import { isDefaultBranchName } from "../../../model/git";
import type { CheckoutDiff } from "../../../model/types";
import type { DemoApiDeps } from "./deps";

const ACTION = {
  draft: "write a commit message",
  commit: "commit the changes",
  discard: "discard the changes",
  history: "load the history",
} as const;

const REFUSED = {
  agent: "An agent is working in this checkout. Wait for its turn to end, or stop it.",
  moved: "The changes moved since you opened this. Look them over again.",
  nothing: "There’s nothing to commit.",
  defaultBranch: "Halterio never pushes the default branch. Commit only, or move the work to a branch of its own.",
  detached: "HEAD is detached, so there’s no branch to push.",
  truncated: "The changes are too large to check, so they can’t be discarded from here.",
};

const FAIL = {
  commitDraft: "The agent didn’t return one. Write it yourself, or try again.",
  commit: "A Git hook on that computer refused the commit.",
  push: "Couldn’t push the branch because the remote has commits this branch doesn’t have. Pull them first.",
  openPr: "Couldn’t open the pull request because GitHub CLI (gh) isn’t signed in on that computer.",
  discard: REFUSED.moved,
  history: "Git couldn’t read this checkout’s history.",
};

/** A message in the repository's style, from the files the diff touches. */
function draftFor(tree: CheckoutDiff): string {
  const paths = tree.files.map((f) => f.path);
  if (paths.some((p) => p.includes("audit"))) {
    return "feat(audit): paginate the audit log API\n\n- Add a cursor page type with a clamped limit\n- Return next_cursor from GET /audit\n- Cover the first, middle and empty pages in tests";
  }
  if (paths.includes("src/cli.rs")) return "refactor(cli): port the argument parser to clap 5\n\n- Builder API: Command, Arg::new, num_args\n- Add -v for verbosity";
  if (paths.some((p) => p.startsWith("tests/"))) return "test(relay): bind the test relay before spawning it\n\nThe listener was dropped and rebound, so a parallel test could take the port.";
  const first = paths[0] ?? "the working tree";
  return `chore: update ${first}${paths.length > 1 ? ` and ${paths.length - 1} more` : ""}`;
}

export function commit(deps: DemoApiDeps): CommitApi {
  const refuse = (action: string, detail: string) => new BackendError("rejected", action, { detail });
  let nextPr = 214;

  const precheck = (action: string, chatId: string, expectedChecksum: string): CheckoutDiff => {
    deps.checkHost(chatId, action);
    if (deps.agentActive(chatId)) throw refuse(action, REFUSED.agent);
    const tree = deps.workingTree(chatId);
    if (tree.checksum !== expectedChecksum) throw refuse(action, REFUSED.moved);
    return tree;
  };

  return {
    async draftMessage({ chatId }) {
      deps.check(ACTION.draft, "commitDraft", FAIL.commitDraft);
      deps.checkHost(chatId, ACTION.draft);
      const tree = deps.workingTree(chatId);
      // Drafting takes a few seconds on a real host: long enough to see "Writing a message…".
      await deps.sleep(1600);
      return { message: draftFor(tree), conventional: true };
    },

    async commit({ chatId, expectedChecksum, message, then }): Promise<CommitOutcome> {
      const action = ACTION.commit;
      deps.check(action);
      if (!message.trim()) throw refuse(action, "Write a commit message first.");
      const tree = precheck(action, chatId, expectedChecksum);
      if (tree.files.length === 0) throw refuse(action, REFUSED.nothing);
      const branch = deps.chat(chatId)?.branch ?? null;
      const pushes = then !== "commit";
      // A push that can't happen stops before the commit.
      if (pushes && !branch) throw refuse(action, REFUSED.detached);
      if (pushes && branch && isDefaultBranchName(branch)) throw refuse(action, REFUSED.defaultBranch);
      deps.check(action, "commit", FAIL.commit);
      await deps.sleep(900);
      const sha = deps.git.commit(chatId, tree, message, branch, deps.now());
      if (deps.failing("commitLost")) throw new BackendError("connection", action);
      const outcome: CommitOutcome = { sha, branch, pushed: false, pullRequestExisted: false };
      if (!pushes) return outcome;
      await deps.sleep(900);
      if (deps.failing("push")) return { ...outcome, error: FAIL.push };
      outcome.pushed = true;
      if (then !== "pullRequest") return outcome;
      await deps.sleep(1200);
      if (deps.failing("openPr")) return { ...outcome, error: FAIL.openPr };
      const existing = deps.pullRequestOf(chatId);
      if (existing) return { ...outcome, pullRequestUrl: existing, pullRequestExisted: true };
      const number = nextPr++;
      const url = `https://github.com/fennel-labs-halterio-demo/kestrel/pull/${number}`;
      const subject = message.trim().split("\n")[0] ?? "";
      deps.linkPullRequest(chatId, { provider: "github", number, title: subject.replace(/^[a-z]+(\([^)]*\))?!?:\s*/, "").replace(/^./, (c) => c.toUpperCase()), url, state: "open", baseRef: "main", headRef: branch ?? "" });
      return { ...outcome, pullRequestUrl: url };
    },

    async discard({ chatId, expectedChecksum }) {
      const action = ACTION.discard;
      deps.check(action);
      const tree = precheck(action, chatId, expectedChecksum);
      if (tree.truncated) throw refuse(action, REFUSED.truncated);
      deps.check(action, "discard", FAIL.discard);
      await deps.sleep(500);
      deps.git.discard(chatId);
    },

    async history(chatId, page = {}): Promise<HistoryPage> {
      const action = ACTION.history;
      deps.check(action, "history", FAIL.history);
      deps.checkHost(chatId, action);
      const all = deps.git.history(chatId, deps.chat(chatId)?.branch ?? null);
      const from = page.cursor ?? 0;
      const to = from + (page.limit ?? 50);
      await deps.sleep(300);
      return { commits: all.slice(from, to), headSha: all[0]?.sha ?? null, nextCursor: to < all.length ? to : null, totalCount: all.length, comparison: { base: "origin/main", ahead: Math.max(0, all.length - 6), behind: 0 } };
    },
  };
}
