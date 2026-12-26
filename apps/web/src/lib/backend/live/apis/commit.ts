// The Changes pane's git actions over the session's host (backend.ts `SurfaceApis.commit`,
// apis/commit.ts). The engine's refusals are lowercase clauses meant for the app to
// complete ("an agent is active in this working tree"); the known ones become sentences
// here, and git's or gh's own output never reaches the UI (it stays on `BackendError.raw`).

import { BackendError, userError } from "../../errors";
import type { Chat } from "../../../model/types";
import type { CommitApi, CommitDraft, CommitOutcome, HistoryPage, HistoryRef } from "../../apis/commit";
import type { LiveApiDeps } from "./deps";

export const COMMIT_ACTION = {
  draft: "write a commit message",
  commit: "commit the changes",
  discard: "discard the changes",
  history: "load the history",
} as const;

/** Hooks and signing get 5 minutes on the host, a push 3 and `gh` 1: wait for all of them. */
const COMMIT_TIMEOUT_MS = 10 * 60_000;
const DRAFT_TIMEOUT_MS = 100_000;

export function commit(deps: LiveApiDeps): CommitApi {
  const { core } = deps;

  const chatOf = (chatId: string, action: string): Chat => {
    const chat = core.workspace.get().byId.get(chatId)?.chat ?? core.localChats.get(chatId);
    if (chat) return chat;
    if (core.auth.get().status !== "signedIn") throw new BackendError("signedOut", action);
    throw new BackendError("notFound", action);
  };

  const call = async <T>(chatId: string, action: string, method: string, params: Record<string, unknown>, timeoutMs: number): Promise<T> => {
    const chat = chatOf(chatId, action);
    const route = core.routeTo(chat.deviceId, "host");
    if (!route) {
      // Nothing was sent: no link reaches the session's computer.
      const error = core.noRoute(action, chat.deviceId);
      error.notSent = true;
      throw error;
    }
    try {
      return await core.callRoute<T>(route, action, method, params, { timeoutMs });
    } catch (cause) {
      throw refusal(action, cause);
    }
  };

  return {
    async draftMessage({ chatId, checkoutId }): Promise<CommitDraft> {
      const reply = await call<Partial<CommitDraft>>(chatId, COMMIT_ACTION.draft, "DraftCommitMessage", { chatId, checkoutId }, DRAFT_TIMEOUT_MS);
      return { message: typeof reply?.message === "string" ? reply.message : "", conventional: reply?.conventional === true };
    },

    async commit({ chatId, checkoutId, expectedChecksum, message, then }): Promise<CommitOutcome> {
      const text = message.trim();
      if (!text) throw new BackendError("rejected", COMMIT_ACTION.commit, { detail: "Write a commit message first." });
      // A transport failure keeps its code and `notSent`: the UI words a sent call as "may have landed".
      const reply = await call<WireOutcome>(chatId, COMMIT_ACTION.commit, "CommitCheckout", { chatId, checkoutId, expectedChecksum, message: text, then }, COMMIT_TIMEOUT_MS);
      return outcomeOf(reply);
    },

    async discard({ chatId, checkoutId, expectedChecksum }): Promise<void> {
      await call(chatId, COMMIT_ACTION.discard, "DiscardWorkingTree", { chatId, checkoutId, expectedChecksum }, 120_000);
    },

    async history(chatId, page = {}): Promise<HistoryPage> {
      const action = COMMIT_ACTION.history;
      const chat = chatOf(chatId, action);
      const cwd = chat.cwd ?? (await core.hostCall<{ path: string }>(chat.deviceId, action, "GetChatCheckout", { chatId })).path;
      const reply = await call<WireHistory>(chatId, action, "ListGitHistory", { cwd, cursor: page.cursor ?? 0, limit: page.limit ?? 50 }, 60_000);
      return historyOf(reply);
    },
  };
}

// ───────────────────────────── wire → model ─────────────────────────────

interface WireOutcome {
  sha?: string;
  branch?: string | null;
  pushed?: boolean;
  pullRequestUrl?: string;
  pullRequestExisted?: boolean;
  error?: string;
}

export function outcomeOf(reply: WireOutcome | null | undefined): CommitOutcome {
  const url = typeof reply?.pullRequestUrl === "string" && reply.pullRequestUrl.startsWith("https://") ? reply.pullRequestUrl : undefined;
  return {
    sha: typeof reply?.sha === "string" ? reply.sha : "",
    branch: typeof reply?.branch === "string" && reply.branch ? reply.branch : null,
    pushed: reply?.pushed === true,
    ...(url ? { pullRequestUrl: url } : {}),
    pullRequestExisted: reply?.pullRequestExisted === true,
    ...(typeof reply?.error === "string" && reply.error.trim() ? { error: followUpFailure(reply.error) } : {}),
  };
}

interface WireHistory {
  commits?: unknown;
  headSha?: string | null;
  nextCursor?: number | null;
  totalCount?: number | null;
  comparison?: { base?: string; ahead?: number; behind?: number } | null;
}

const REF_KINDS: readonly HistoryRef["kind"][] = ["branch", "remote", "tag"];

export function historyOf(reply: WireHistory | null | undefined): HistoryPage {
  const rows = Array.isArray(reply?.commits) ? (reply.commits as Record<string, unknown>[]) : [];
  const commits = rows
    .filter((c) => c && typeof c.sha === "string")
    .map((c) => ({
      sha: c.sha as string,
      parentShas: Array.isArray(c.parentShas) ? (c.parentShas as unknown[]).filter((p): p is string => typeof p === "string") : [],
      subject: typeof c.subject === "string" ? c.subject : "",
      authorName: typeof c.authorName === "string" ? c.authorName : "",
      authoredAt: typeof c.authoredAt === "string" ? c.authoredAt : "",
      refs: (Array.isArray(c.refs) ? (c.refs as Record<string, unknown>[]) : [])
        .filter((r) => r && REF_KINDS.includes(r.kind as HistoryRef["kind"]) && typeof r.label === "string")
        .map((r) => ({ kind: r.kind as HistoryRef["kind"], label: r.label as string })),
    }));
  const cmp = reply?.comparison;
  return {
    commits,
    headSha: typeof reply?.headSha === "string" ? reply.headSha : null,
    nextCursor: typeof reply?.nextCursor === "number" ? reply.nextCursor : null,
    totalCount: typeof reply?.totalCount === "number" ? reply.totalCount : null,
    ...(cmp && typeof cmp.base === "string" ? { comparison: { base: cmp.base, ahead: Number(cmp.ahead) || 0, behind: Number(cmp.behind) || 0 } } : {}),
  };
}

// ───────────────────────────── errors ─────────────────────────────

/**
 * The engine's own refusals (crates/engine/src/commit_checkout.rs, diff_sync.rs), as the
 * sentence after "Couldn’t {action}.". Matched on lowercase text; first match wins.
 */
const REFUSALS: readonly [RegExp, string][] = [
  [/could not write a commit message/, "The agent didn’t return one. Write it yourself, or try again."],
  [/commit messages aren.t available here/, "Halterio on that computer can’t draft one. Write it yourself."],
  [/an agent is active in this working tree/, "An agent is working in this checkout. Wait for its turn to end, or stop it."],
  [/working tree changed since/, "The changes moved since you opened this. Look them over again."],
  [/there is nothing to commit/, "There’s nothing to commit."],
  [/a commit is already running/, "A commit is already running in this checkout."],
  [/commit message is empty/, "Write a commit message first."],
  [/head is detached/, "HEAD is detached, so there’s no branch to push."],
  [/never pushes the default branch/, "Halterio never pushes the default branch. Commit only, or move the work to a branch of its own."],
  [/no remote to push to/, "The repository has no remote to push to."],
  [/several remotes and none is set/, "The repository has several remotes and none is set for pushing."],
  [/before the first commit/, "The repository has no commits yet, so there’s nothing to restore."],
  [/partial diff snapshot|truncated working-tree status/, "The changes are too large to check, so they can’t be discarded from here."],
  [/chat checkout changed since/, "The session moved to another checkout. Open Changes again."],
  [/submodule or directory changes|untracked nested repository/, "The working tree has a submodule or a nested repository, so it can’t be discarded from here."],
  [/chat has no checkout/, "The session has no checkout on that computer."],
  [/chat is not hosted by this device/, "The session runs on another computer now. Open Changes again."],
  [/please tell me who you are|user\.email|user\.name/, "Git doesn’t know who you are on that computer. Set user.name and user.email there."],
  [/gpg|signing failed|failed to sign/, "Git couldn’t sign the commit on that computer."],
  [/hook/, "A Git hook on that computer refused the commit."],
  [/\bgit is not installed or not on path/, "Git isn’t installed on that computer."],
];

/** A failed call as the sentence to show: a known refusal, else the usual classification. */
export function refusal(action: string, cause: unknown): BackendError {
  const error = userError(action, cause);
  if (error.code !== "unknown" && error.code !== "rejected") return error;
  const raw = (error.raw ?? error.detail ?? "").toLowerCase();
  for (const [pattern, detail] of REFUSALS) {
    if (pattern.test(raw)) return new BackendError("rejected", action, { detail, raw: error.raw });
  }
  return error;
}

/** Why a push (or `gh`) failed, from git's last lines. */
const PUSH_REASONS: readonly [RegExp, string][] = [
  [/never pushes the default branch/, "Halterio never pushes the default branch"],
  [/no remote to push to/, "this repository has no remote to push to"],
  [/several remotes and none is set/, "this repository has several remotes and none is set for pushing"],
  [/head is detached/, "HEAD is detached, so there’s no branch to push"],
  [/\[rejected\]|fetch first|non-fast-forward|updates were rejected/, "the remote has commits this branch doesn’t have. Pull them first"],
  [/could not read username|authentication failed|permission denied|terminal prompts disabled|\b403\b|\b401\b/, "Git couldn’t sign in to the remote on that computer"],
  [/could not resolve host|unable to access|connection refused|network is unreachable/, "the remote couldn’t be reached"],
  [/timed out/, "it took too long"],
  [/gh is not installed/, "GitHub CLI (gh) isn’t installed on that computer"],
  [/gh auth login|not logged in|authentication required/, "GitHub CLI (gh) isn’t signed in on that computer"],
  [/protected branch|protected ref/, "the branch is protected on the remote"],
];

/**
 * `CommitCheckoutOutcome.error` ("the push failed: <git's tail>", "the pull request
 * failed: …") as one sentence. Git's text itself is not shown.
 */
export function followUpFailure(raw: string): string {
  const lower = raw.toLowerCase();
  const pr = lower.startsWith("the pull request failed") || (!lower.startsWith("the push failed") && lower.includes("gh "));
  const head = pr ? "Couldn’t open the pull request" : "Couldn’t push the branch";
  for (const [pattern, reason] of PUSH_REASONS) {
    if (pattern.test(lower)) return `${head} because ${reason}.`;
  }
  return pr ? `${head}. GitHub refused it; open the branch on GitHub to see why.` : `${head}. The remote refused it.`;
}
