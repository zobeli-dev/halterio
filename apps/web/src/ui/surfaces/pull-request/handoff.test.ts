import { describe, expect, test } from "bun:test";
import { demoPullRequestDetail } from "../../../lib/backend/demo/data";
import { createDemoBackend } from "../../../lib/backend/demo";
import type { ChangeRequestDetail, Space } from "../../../lib/model/types";
import { assess, checkoutCommand, defaultTarget, handoffPrompt, handoffSpaces, matchingCheckout, mergePrompt, mergeState, plain, refName, repository } from "./handoff";

const URL_ = "https://github.com/acme/kestrel/pull/212";
const base = (): ChangeRequestDetail => ({ ...demoPullRequestDetail(Date.parse("2026-11-11T12:00:00Z")), url: URL_, number: 212 });

describe("pull request hand-offs (pull_request_handoff.rs)", () => {
  test("untrusted text is one bounded line without backticks or invisible characters", () => {
    expect(plain("Fix `rm -rf`\n\tnow‮​ please")).toBe("Fix rm -rf now please");
    expect(plain("x".repeat(500))).toHaveLength(200);
    expect(refName("feat/x; rm -rf $HOME`")).toBe("feat/xrm-rfHOME");
    expect(repository(URL_)).toBe("acme/kestrel");
    expect(checkoutCommand({ number: 212 }, URL_)).toBe("gh pr checkout 212 --repo acme/kestrel");
  });

  test("the actions follow the assessment, most useful first", () => {
    const d = base();
    expect(assess(d).actions).toEqual(["review"]);
    const failing = { ...d, ci: { state: "failed" as const, totalCount: 1 }, statusCheckRollup: [{ name: "test (linux)", context: "", status: "COMPLETED", conclusion: "FAILURE", state: "", detailsUrl: "https://github.com/acme/kestrel/actions/runs/1", targetUrl: "" }], reviewDecision: "CHANGES_REQUESTED", mergeable: "CONFLICTING" };
    const a = assess(failing);
    expect(a.actions).toEqual(["fixChecks", "addressFeedback", "resolveConflicts", "review"]);
    expect(a.blockers).toEqual(["CI failing", "Changes requested", "Merge conflicts"]);
    expect(assess({ ...d, isDraft: true }).actions).toEqual([]);
    expect(assess({ ...d, state: "MERGED" }).actions).toEqual([]);
    const fix = handoffPrompt("fixChecks", failing, URL_);
    expect(fix).toContain("- test (linux): https://github.com/acme/kestrel/actions/runs/1 (FAILURE)");
    expect(fix).toContain("Blocker: CI failing.");
  });

  test("an unknown relationship to the pull request is missing information, as on the desktop", () => {
    const d = base();
    expect(assess(d).missing).not.toContain("Your relationship to this PR is unavailable");
    const unknown = { ...d, viewerDidAuthor: null, viewerReviewRequested: false };
    expect(assess(unknown).missing).toContain("Your relationship to this PR is unavailable");
    expect(handoffPrompt("review", unknown, URL_)).toContain("Missing information: Your relationship to this PR is unavailable.\n");
    // An older host leaves the fields out.
    const { viewerReviewRequested: _, ...older } = d;
    expect(assess(older as ChangeRequestDetail).missing).toContain("Your relationship to this PR is unavailable");
  });

  test("prompts carry the identity, the head commit and the exact gh commands", () => {
    const d = base();
    const review = handoffPrompt("review", d, URL_);
    expect(review.startsWith(`Pull request #212 in acme/kestrel: ${d.title}\n${URL_}\n`)).toBe(true);
    expect(review).toContain(`Observed source commit: ${d.headRefOid}`);
    expect(review).toContain("gh pr diff 212 --repo acme/kestrel");
    expect(review).toContain("Expected verification evidence:");
    const feedback = handoffPrompt("addressFeedback", d, URL_);
    expect(feedback).toContain("Inline feedback snapshot");
    expect(feedback).toContain("Unresolved at ");
    expect(mergePrompt(d, URL_, "squash")).toContain("gh pr merge 212 --repo acme/kestrel --squash");
    expect(mergePrompt(d, URL_, "rebase")).toContain("Don't use `--admin`");
  });

  test("Merge is offered for an open pull request without blockers on an online computer", () => {
    const d = base();
    expect(mergeState(d, true, "Mac").enabled).toBe(true);
    expect(mergeState(d, false, "Mac")).toEqual({ enabled: false, note: "Mac is offline. Merging runs there, through its agent." });
    expect(mergeState({ ...d, isDraft: true }, true, "Mac").enabled).toBe(false);
    expect(mergeState({ ...d, state: "MERGED" }, true, "Mac").note).toBe("This pull request has been merged.");
    expect(mergeState({ ...d, mergeable: "CONFLICTING" }, true, "Mac")).toEqual({ enabled: false, note: "Blocked: Merge conflicts." });
  });

  test("a hand-off goes to this session only for its own branch's pull request", () => {
    expect(defaultTarget(true)).toBe("session");
    expect(defaultTarget(false)).toBe("new");
  });

  const space = (id: string, deviceId: string, path: string, gitDetected = true): Space => ({ id, deviceId, path, gitDetected, createdAt: 0 });

  test("a new session looks on the session's computer, its own project first (matching_checkout)", async () => {
    const spaces = [space("a", "mac", "/src/a"), space("b", "box", "/src/b"), space("own", "mac", "/src/own"), space("plain", "mac", "/notes", false)];
    expect(handoffSpaces(spaces, "mac", "own").map((s) => s.id)).toEqual(["own", "a"]);
    const remotes: Record<string, string | null> = { "/src/own": "acme/other", "/src/a": "Acme/Kestrel" };
    const found = await matchingCheckout(handoffSpaces(spaces, "mac", "own"), "acme/kestrel", "Mac", async (cwd) => remotes[cwd] ?? null);
    expect(found.id).toBe("a");
    await expect(matchingCheckout([space("own", "mac", "/src/own")], "acme/kestrel", "Mac", async () => "acme/other")).rejects.toThrow(
      "Couldn’t find a checkout of acme/kestrel on Mac. Add it there as a project, then try again.",
    );
    // A read that fails is reported only when nothing matched.
    const flaky = async (cwd: string) => {
      if (cwd === "/src/own") throw new Error("connection closed");
      return null;
    };
    await expect(matchingCheckout(handoffSpaces(spaces, "mac", "own"), "acme/kestrel", "Mac", flaky)).rejects.toThrow("Couldn’t check the projects on Mac. Check its connection and try again.");
    await expect(matchingCheckout([space("own", "mac", "/src/own")], "acme/kestrel", "Mac", () => new Promise(() => undefined), 20)).rejects.toThrow("took too long");
  });

  test("the demo knows its checkouts' repositories", async () => {
    const b = createDemoBackend({ speed: 0 });
    const kestrel = b.workspace.get().projects.flatMap((p) => p.spaces).find((s) => s.githubRepo === "fennel-labs-halterio-demo/kestrel" && s.path.startsWith("/Users/"));
    expect(kestrel).toBeDefined();
    expect(await b.pullRequestHandoff.checkoutRepository(kestrel!.deviceId, kestrel!.path, "Fennel-Labs-Halterio-Demo/kestrel")).toBe("fennel-labs-halterio-demo/kestrel");
    expect(await b.pullRequestHandoff.checkoutRepository(kestrel!.deviceId, kestrel!.path, "acme/other")).toBeNull();
    b.dispose();
    const failing = createDemoBackend({ speed: 0, fail: ["handoffRepo"] });
    await expect(failing.pullRequestHandoff.checkoutRepository(kestrel!.deviceId, kestrel!.path, "x/y")).rejects.toThrow("Couldn’t check the project’s repository");
    failing.dispose();
  });
});
