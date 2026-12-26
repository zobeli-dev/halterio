import { describe, expect, it } from "vitest";
import { hmacSha256Hex } from "./linear";
import { githubCommentText, githubContext, mentionNames, mentionsBot, parseGithubComment, verifyGithubSignature } from "./github";

const names = mentionNames("halterio-app");

const payload = (over: Record<string, unknown> = {}, comment: Record<string, unknown> = {}) => ({
  action: "created",
  installation: { id: 42 },
  repository: { full_name: "acme/app", html_url: "https://github.com/acme/app" },
  issue: { number: 7, title: "Flaky login", body: "It flakes", html_url: "https://github.com/acme/app/issues/7" },
  sender: { id: 1001, login: "ada", type: "User" },
  comment: {
    id: 555,
    body: "@halterio please fix",
    author_association: "MEMBER",
    user: { id: 1001, login: "ada", type: "User" },
    html_url: "https://github.com/acme/app/issues/7#issuecomment-555",
    ...comment
  },
  ...over
});

describe("X-Hub-Signature-256", () => {
  it("sha256=<hex HMAC of the raw body>", async () => {
    const body = new TextEncoder().encode("{}");
    const sig = `sha256=${await hmacSha256Hex("s3", body)}`;
    expect(await verifyGithubSignature("s3", body, sig)).toBe(true);
    expect(await verifyGithubSignature("s4", body, sig)).toBe(false);
    expect(await verifyGithubSignature("s3", body, sig.replace("sha256=", "sha1="))).toBe(false);
    expect(await verifyGithubSignature(undefined, body, sig)).toBe(false);
  });
});

describe("mentions", () => {
  it("whole handles outside code and quotes", () => {
    expect(mentionsBot("@halterio fix this", names)).toBe(true);
    expect(mentionsBot("hey @Halterio, look", names)).toBe(true);
    expect(mentionsBot("cc @halterio-app", names)).toBe(true);
    expect(mentionsBot("@halterio[bot] go", names)).toBe(true);
    expect(mentionsBot("(@halterio)", names)).toBe(true);
    expect(mentionsBot("@halterio-dev please", names)).toBe(false);
    expect(mentionsBot("@halteriox", names)).toBe(false);
    expect(mentionsBot("mail me@halterio.com", names)).toBe(false);
    expect(mentionsBot("`@halterio`", names)).toBe(false);
    expect(mentionsBot("```\n@halterio\n```", names)).toBe(false);
    expect(mentionsBot("> @halterio said\nthanks", names)).toBe(false);
    expect(mentionsBot("no mention", names)).toBe(false);
  });
});

describe("parseGithubComment", () => {
  it("a member's mention on an issue is a task", () => {
    const r = parseGithubComment("issue_comment", payload(), names);
    expect(r).toMatchObject({
      kind: "task",
      installationId: 42,
      repository: { fullName: "acme/app" },
      number: 7,
      isPullRequest: false,
      commentId: 555,
      sender: { id: 1001, login: "ada" }
    });
  });

  it("ignores bots, the app, outsiders, edits and no mention", () => {
    expect(parseGithubComment("issue_comment", payload({ sender: { id: 9, login: "halterio[bot]", type: "Bot" } }), names).kind).toBe("ignore");
    expect(parseGithubComment("issue_comment", payload({}, { performed_via_github_app: { slug: "halterio-app" } }), names).kind).toBe("ignore");
    for (const association of ["CONTRIBUTOR", "NONE", "FIRST_TIME_CONTRIBUTOR"]) {
      expect(parseGithubComment("issue_comment", payload({}, { author_association: association }), names).kind).toBe("ignore");
    }
    expect(parseGithubComment("issue_comment", payload({ action: "edited" }), names).kind).toBe("ignore");
    expect(parseGithubComment("issue_comment", payload({}, { body: "thanks" }), names).kind).toBe("ignore");
    expect(parseGithubComment("issues", payload(), names).kind).toBe("ignore");
    for (const association of ["OWNER", "COLLABORATOR"]) {
      expect(parseGithubComment("issue_comment", payload({}, { author_association: association }), names).kind).toBe("task");
    }
  });

  it("a review comment is on a pull request, with its hunk in the context", () => {
    const r = parseGithubComment(
      "pull_request_review_comment",
      payload({ issue: undefined, pull_request: { number: 9, title: "Add x", body: "b", html_url: "u" } }, { path: "src/a.ts", diff_hunk: "@@ -1 +1 @@" }),
      names
    );
    expect(r).toMatchObject({ kind: "task", number: 9, isPullRequest: true, reviewPath: "src/a.ts" });
    if (r.kind !== "task") throw new Error();
    const context = githubContext(r, [
      { id: 1, body: "one", author: "bob" },
      { id: 555, body: "@halterio please fix" }
    ]);
    expect(context).toEqual([
      { label: "Pull request #9", text: "# Add x\n\nb" },
      { label: "Review comment on src/a.ts", text: "@@ -1 +1 @@" },
      { label: "Comment", author: "bob", text: "one" }
    ]);
  });

  it("the context keeps the last 20 comments", () => {
    const r = parseGithubComment("issue_comment", payload(), names);
    if (r.kind !== "task") throw new Error();
    const context = githubContext(r, Array.from({ length: 30 }, (_, i) => ({ id: i + 1, body: `c${i}` })));
    expect(context).toHaveLength(21);
    expect(context[1]!.text).toBe("c10");
  });
});

describe("the bot's comment", () => {
  it("reads per event; progress leaves it", () => {
    expect(githubCommentText({ seq: 1, type: "started", sessionUrl: "https://s" }, "ada", "your Cloud computer")).toBe(
      "@ada I'm on it, on your Cloud computer. [Open the session in Halterio](https://s)."
    );
    expect(githubCommentText({ seq: 2, type: "progress", text: "x" }, "ada", "c")).toBeUndefined();
    expect(githubCommentText({ seq: 3, type: "finished", text: "Fixed", pullRequestUrl: "https://github.com/a/b/pull/2" }, "ada", "c")).toContain(
      "Pull request: https://github.com/a/b/pull/2"
    );
    expect(githubCommentText({ seq: 4, type: "question", text: "Which?" }, "ada", "c")).toContain("> Which?");
  });
});
