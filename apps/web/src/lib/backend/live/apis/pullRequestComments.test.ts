import { describe, expect, test } from "bun:test";
import { postFailure } from "./pullRequestComments";

describe("posting a comment", () => {
  test("gh's failures in the desktop's words, and the draft is kept", () => {
    expect(postFailure(new Error("capability error: pull_requests.authentication")).message).toBe(
      "Couldn’t confirm your comment was posted. Run gh auth login on that computer, then refresh. Your draft is kept; check GitHub before sending again.",
    );
    expect(postFailure(new Error("connection closed")).message).toBe("Couldn’t confirm your comment was posted because the connection dropped. Your draft is kept; check GitHub before sending again.");
    expect(postFailure(new Error("host_offline"), "Mac mini").message).toBe("Couldn’t confirm your comment was posted because Mac mini is offline. Your draft is kept; check GitHub before sending again.");
  });
});
