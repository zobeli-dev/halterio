// `backend.pullRequestComments` over the computer that reads the pull request.

import { BackendError, userError } from "../../errors";
import type { ChangeRequestComment } from "../../../model/types";
import { MAX_COMMENT_BYTES, type PullRequestCommentsApi } from "../../apis/pullRequestComments";
import type { LiveApiDeps } from "./deps";

export const POST_ACTION = "confirm your comment was posted";
const KEPT = "Your draft is kept; check GitHub before sending again.";

/** `gh`'s failures as the desktop words them (pull_request_detail.rs `failure_reason`). */
const REASONS: Record<string, string> = {
  "pull_requests.cli_unavailable": "Install GitHub CLI (gh) on that computer and sign in.",
  "pull_requests.authentication": "Run gh auth login on that computer, then refresh.",
  "pull_requests.rate_limited": "GitHub’s rate limit was reached. Try again in 15 minutes.",
  "pull_requests.timeout": "GitHub didn’t respond in time.",
  "pull_requests.decode": "GitHub’s reply couldn’t be read.",
  "pull_requests.command_failed": "GitHub refused it.",
};

/** A failed post as one sentence that says the draft is kept. */
export function postFailure(cause: unknown, deviceName?: string): BackendError {
  const raw = cause instanceof BackendError ? (cause.raw ?? cause.message) : cause instanceof Error ? cause.message : String(cause);
  const code = /pull_requests\.[a-z_]+/.exec(raw)?.[0];
  const reason = code ? REASONS[code] : undefined;
  if (reason) return new BackendError("rejected", POST_ACTION, { detail: `${reason} ${KEPT}`, raw });
  // Anything else: the usual sentence, without its "Try again", then the same advice.
  const sentence = userError(POST_ACTION, cause, { deviceName }).message.replace(/\s*Try again( in a moment)?\.$/, "").replace(/\.?$/, ".");
  return new BackendError("rejected", POST_ACTION, { detail: `${sentence} ${KEPT}`, raw });
}

export function pullRequestComments(deps: LiveApiDeps): PullRequestCommentsApi {
  return {
    async post(deviceId, url, body) {
      const bytes = new TextEncoder().encode(body).length;
      if (!body.trim()) throw new BackendError("rejected", "post your comment", { detail: "Write a comment first." });
      if (bytes > MAX_COMMENT_BYTES) throw new BackendError("rejected", "post your comment", { detail: "The comment is too long (at most 60,000 bytes)." });
      try {
        return await deps.core.hostCall<ChangeRequestComment>(deviceId, POST_ACTION, "PostChangeRequestComment", { url, body }, { timeoutMs: 60_000 });
      } catch (cause) {
        throw postFailure(cause, deps.core.deviceName(deviceId));
      }
    },
  };
}
