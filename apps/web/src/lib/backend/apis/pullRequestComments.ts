// Comment on a pull request's conversation from the Pull request surface (WA15), as the
// desktop's pull request page does (crates/ui/src/pull_request_interactions.rs). The
// comment is posted by `gh` on the computer that reads the pull request, as its signed-in
// GitHub account.

import type { ChangeRequestComment } from "../../model/types";

/** The longest comment the host accepts, in UTF-8 bytes. */
export const MAX_COMMENT_BYTES = 60_000;

export interface PullRequestCommentsApi {
  /**
   * Post `body` (1–60 000 bytes) to the pull request's conversation and return the comment
   * GitHub made. A failure after sending may still have posted it: the error says to check
   * GitHub before sending again. RPC: `PostChangeRequestComment {url, body}` on `deviceId`.
   */
  post(deviceId: string, url: string, body: string): Promise<ChangeRequestComment>;
}
