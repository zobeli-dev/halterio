// Comments on the demo's pull requests (apis/pullRequestComments.ts).
//
// `?demoFail=` kinds:
//   prComment   the post fails the way an unsigned-in gh does (the draft is kept)

import { BackendError } from "../../errors";
import type { ChangeRequestComment } from "../../../model/types";
import { MAX_COMMENT_BYTES, type PullRequestCommentsApi } from "../../apis/pullRequestComments";
import type { DemoApiDeps } from "./deps";

const ACTION = "confirm your comment was posted";

export function pullRequestComments(deps: DemoApiDeps): PullRequestCommentsApi {
  let n = 0;
  return {
    async post(_deviceId, url, body) {
      if (!body.trim()) throw new BackendError("rejected", "post your comment", { detail: "Write a comment first." });
      if (new TextEncoder().encode(body).length > MAX_COMMENT_BYTES) throw new BackendError("rejected", "post your comment", { detail: "The comment is too long (at most 60,000 bytes)." });
      deps.check(ACTION, "prComment", "Run gh auth login on that computer, then refresh. Your draft is kept; check GitHub before sending again.");
      await deps.sleep(700);
      const at = new Date(deps.now()).toISOString();
      const id = `IC_demo_${++n}`;
      const comment: ChangeRequestComment = { id, url: `${url}#issuecomment-${9000 + n}`, replyTo: null, viewerDidAuthor: true, author: { login: "mara-halterio-demo" }, body, state: "", createdAt: at, submittedAt: null };
      return comment;
    },
  };
}
