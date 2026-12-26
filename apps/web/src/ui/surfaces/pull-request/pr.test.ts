import { describe, expect, test } from "bun:test";
import type { ChangeRequestDetail, StatusCheck } from "../../../lib/model/types";
import { activity, blockers, checkDetailsMissing, ciState, linkify, mergeability, prState, reviewDecision, safeUrl, sortChecks, sortThreads, threadLocation } from "./pr";

const check = (name: string, conclusion: string, status = "COMPLETED"): StatusCheck => ({ name, context: "", status, conclusion, state: "", detailsUrl: `https://ci.example/${name}`, targetUrl: "" });

const detail = (over: Partial<ChangeRequestDetail> = {}): ChangeRequestDetail => ({
  title: "t",
  body: "",
  url: "https://github.com/acme/x/pull/1",
  number: 1,
  author: { login: "dana" },
  baseRefName: "main",
  baseRefOid: "",
  headRefName: "feat",
  headRefOid: "",
  ci: { state: "passed", totalCount: 0 },
  viewerDidAuthor: true,
  viewerReviewRequested: false,
  state: "OPEN",
  isDraft: false,
  reviewDecision: "",
  mergeable: "MERGEABLE",
  additions: 0,
  deletions: 0,
  changedFiles: 0,
  comments: [],
  reviews: [],
  reviewThreads: [],
  files: [],
  statusCheckRollup: [],
  viewerLogin: "dana",
  ...over,
});

describe("checks", () => {
  test("failing first, then running, passed, skipped", () => {
    const rows = sortChecks([check("lint", "SUCCESS"), check("skip", "SKIPPED"), check("ui-tests", "FAILURE"), check("build", "", "IN_PROGRESS"), check("a-timeout", "TIMED_OUT"), { ...check("status", ""), state: "PENDING", status: "", name: "", context: "ci/status" }]);
    expect(rows.map((r) => [r.name, r.group, r.label])).toEqual([
      ["a-timeout", "failed", "Timed out"],
      ["ui-tests", "failed", "Failure"],
      ["build", "pending", "In progress"],
      ["ci/status", "pending", "Pending"],
      ["lint", "passed", "Passed"],
      ["skip", "skipped", "Skipped"],
    ]);
  });

  test("the rollup is derived when the engine reports unknown", () => {
    expect(ciState(detail({ ci: { state: "unknown", totalCount: 0 }, statusCheckRollup: [check("a", "SUCCESS"), check("b", "FAILURE")] }))).toBe("failed");
    expect(ciState(detail({ ci: { state: "unknown", totalCount: 0 }, statusCheckRollup: [check("a", "SUCCESS"), check("b", "", "QUEUED")] }))).toBe("pending");
    expect(ciState(detail({ ci: { state: "unknown", totalCount: 0 }, statusCheckRollup: [check("a", "SKIPPED")] }))).toBe("skipped");
    expect(ciState(detail({ ci: { state: "unknown", totalCount: 0 } }))).toBe("unknown");
    expect(ciState(detail({ ci: { state: "pending", totalCount: 2 }, statusCheckRollup: [check("a", "SUCCESS")] }))).toBe("pending");
  });

  test("missing check details", () => {
    expect(checkDetailsMissing(detail({ ci: { state: "failed", totalCount: 1 }, statusCheckRollup: [check("a", "SUCCESS")] }))).toBe(true);
    expect(checkDetailsMissing(detail({ ci: { state: "passed", totalCount: 3 }, statusCheckRollup: [check("a", "SUCCESS")] }))).toBe(true);
    expect(checkDetailsMissing(detail({ ci: { state: "passed", totalCount: 1 }, statusCheckRollup: [check("a", "SUCCESS")] }))).toBe(false);
  });
});

describe("facts", () => {
  test("state, with draft only while open", () => {
    expect(prState({ state: "OPEN", isDraft: true }).label).toBe("Draft");
    expect(prState({ state: "open", isDraft: false }).label).toBe("Open");
    expect(prState({ state: "MERGED", isDraft: true }).label).toBe("Merged");
    expect(prState({ state: "CLOSED", isDraft: false })).toEqual({ label: "Closed", tone: "danger", open: false });
  });

  test("review decision and mergeability in the desktop's words", () => {
    expect(reviewDecision("REVIEW_REQUIRED").label).toBe("Awaiting review");
    expect(reviewDecision("CHANGES_REQUESTED").label).toBe("Changes requested");
    expect(reviewDecision("").label).toBe("No review decision");
    expect(mergeability("CONFLICTING").label).toBe("Merge conflicts");
    expect(mergeability("UNKNOWN").label).toBe("Mergeability unknown");
  });

  test("blockers only for an open pull request", () => {
    const d = detail({ ci: { state: "failed", totalCount: 1 }, reviewDecision: "CHANGES_REQUESTED", mergeable: "CONFLICTING" });
    expect(blockers(d)).toEqual(["CI failing", "Changes requested", "Merge conflicts"]);
    expect(blockers({ ...d, state: "MERGED" })).toEqual([]);
    expect(blockers(detail())).toEqual([]);
  });
});

describe("conversation", () => {
  const comment = (id: string, createdAt: string, body = "hi", state = "") => ({ id, url: `https://github.com/acme/x/pull/1#${id}`, replyTo: null, viewerDidAuthor: false, author: { login: "sam" }, body, state, createdAt, submittedAt: null });

  test("comments and reviews merge by time; empty comment-only reviews are dropped", () => {
    const items = activity({
      comments: [comment("c2", "2026-11-10T12:00:00Z"), comment("c1", "2026-11-10T09:00:00Z")],
      reviews: [comment("r1", "2026-11-10T10:00:00Z", "", "COMMENTED"), comment("r2", "2026-11-10T11:00:00Z", "", "APPROVED"), comment("r3", "2026-11-10T13:00:00Z", "please fix", "CHANGES_REQUESTED")],
    });
    expect(items.map((i) => [i.id, i.verdict])).toEqual([
      ["c:c1", undefined],
      ["r:r2", "Approved"],
      ["c:c2", undefined],
      ["r:r3", "Changes requested"],
    ]);
  });

  test("threads: unresolved first, then outdated, then resolved", () => {
    const thread = (id: string, path: string, line: number | null, isResolved: boolean, isOutdated = false) => ({ id, isResolved, isOutdated, path, line, startLine: null, originalLine: 7, originalStartLine: null, diffSide: "RIGHT", startDiffSide: null, comments: [comment(id, "2026-11-10T09:00:00Z")] });
    const sorted = sortThreads([thread("a", "z.rs", 3, true), thread("b", "b.rs", 9, false), thread("c", "a.rs", null, false, true), thread("d", "b.rs", 2, false), { ...thread("e", "q.rs", 1, false), comments: [] }]);
    expect(sorted.map((t) => t.id)).toEqual(["d", "b", "c", "a"]);
    expect(threadLocation(sorted[0]!)).toBe("b.rs:2");
    expect(threadLocation(sorted[2]!)).toBe("a.rs:7");
    expect(threadLocation({ path: "x", line: 9, startLine: 4, originalLine: null, originalStartLine: null })).toBe("x:4–9");
  });
});

describe("links", () => {
  test("only http and https are links", () => {
    expect(safeUrl("https://github.com/a/b")).toBe("https://github.com/a/b");
    expect(safeUrl("javascript:alert(1)")).toBeUndefined();
    expect(safeUrl("")).toBeUndefined();
    expect(safeUrl("https://a b")).toBeUndefined();
  });

  test("linkify keeps text as text", () => {
    expect(linkify("See https://example.com/a?b=1, then <script>x</script> and (https://e.org/x).")).toEqual([
      { text: "See " },
      { href: "https://example.com/a?b=1" },
      { text: ", then <script>x</script> and (" },
      { href: "https://e.org/x" },
      { text: ")." },
    ]);
    expect(linkify("plain")).toEqual([{ text: "plain" }]);
    expect(linkify("javascript:alert(1)")).toEqual([{ text: "javascript:alert(1)" }]);
  });
});
