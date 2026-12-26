// Pull request facts in the desktop's words (crates/proto/src/change_request_assessment.rs,
// crates/ui/src/pull_request_detail.rs). Pure.

import type { ChangeRequestComment, ChangeRequestDetail, ChangeRequestThread, CiState, StatusCheck } from "../../../lib/model/types";
import { own } from "../../../lib/own";
import { safeUrl } from "../../../lib/url";

export type Tone = "neutral" | "accent" | "success" | "warning" | "danger";

/** "CHANGES_REQUESTED" → "Changes requested". */
export function humanize(raw: string): string {
  const text = raw.replace(/_/g, " ").trim().toLowerCase();
  return text === "" ? "Not reported" : text.slice(0, 1).toUpperCase() + text.slice(1);
}

/** The first of conclusion, state and status that is set, upper-cased. */
export function checkStatus(check: Pick<StatusCheck, "conclusion" | "state" | "status">): string {
  return (check.conclusion || check.state || check.status || "").toUpperCase();
}

export const checkFailed = (status: string): boolean => ["FAILURE", "ERROR", "TIMED_OUT", "ACTION_REQUIRED", "CANCELLED", "STARTUP_FAILURE"].includes(status);
export const checkPassed = (status: string): boolean => status === "SUCCESS";
export const checkQuiet = (status: string): boolean => status === "NEUTRAL" || status === "SKIPPED";

export type CheckGroup = "failed" | "pending" | "passed" | "skipped";

export function checkGroup(status: string): CheckGroup {
  if (checkFailed(status)) return "failed";
  if (checkPassed(status)) return "passed";
  if (checkQuiet(status)) return "skipped";
  return "pending";
}

const GROUP_ORDER: Record<CheckGroup, number> = { failed: 0, pending: 1, passed: 2, skipped: 3 };

export interface CheckRow {
  name: string;
  status: string;
  group: CheckGroup;
  label: string;
  url?: string;
}

/** The checks with the failing ones first, then running, passed and skipped; by name within a group. */
export function sortChecks(checks: readonly StatusCheck[]): CheckRow[] {
  return checks
    .map((c): CheckRow => {
      const status = checkStatus(c);
      const url = safeUrl(c.detailsUrl || c.targetUrl);
      return { name: c.name || c.context || "Check", status, group: checkGroup(status), label: status === "SUCCESS" ? "Passed" : humanize(status), url };
    })
    .sort((a, b) => GROUP_ORDER[a.group] - GROUP_ORDER[b.group] || a.name.localeCompare(b.name));
}

/** The rollup state: the engine's, or derived from the checks when it reports `unknown`. */
export function ciState(detail: Pick<ChangeRequestDetail, "ci" | "statusCheckRollup">): CiState {
  if (detail.ci.state !== "unknown" || detail.statusCheckRollup.length === 0) return detail.ci.state;
  const statuses = detail.statusCheckRollup.map(checkStatus);
  if (statuses.some(checkFailed)) return "failed";
  if (statuses.some((s) => !checkPassed(s) && !checkQuiet(s))) return "pending";
  if (statuses.every(checkQuiet)) return "skipped";
  return "passed";
}

export const CI_LABEL: Record<CiState, string> = {
  unknown: "CI unavailable",
  noChecks: "No checks reported",
  pending: "CI pending",
  passed: "CI passed",
  skipped: "CI skipped",
  failed: "CI failing",
};

export const CI_TONE: Record<CiState, Tone> = { unknown: "neutral", noChecks: "neutral", pending: "warning", passed: "success", skipped: "neutral", failed: "danger" };

export function checkCount(detail: Pick<ChangeRequestDetail, "ci" | "statusCheckRollup">): number {
  return Math.max(detail.ci.totalCount, detail.statusCheckRollup.length);
}

/** Some checks are known to exist but their rows are not in the reply. */
export function checkDetailsMissing(detail: Pick<ChangeRequestDetail, "ci" | "statusCheckRollup">): boolean {
  return detail.ci.totalCount > detail.statusCheckRollup.length || (detail.ci.state === "failed" && !detail.statusCheckRollup.some((c) => checkFailed(checkStatus(c))));
}

export function prState(detail: Pick<ChangeRequestDetail, "state" | "isDraft">): { label: string; tone: Tone; open: boolean } {
  const state = detail.state.toUpperCase();
  if (state === "MERGED") return { label: "Merged", tone: "accent", open: false };
  if (state === "CLOSED") return { label: "Closed", tone: "danger", open: false };
  if (detail.isDraft) return { label: "Draft", tone: "neutral", open: true };
  return { label: "Open", tone: "success", open: true };
}

export function reviewDecision(raw: string): { label: string; tone: Tone } {
  switch (raw.toUpperCase()) {
    case "APPROVED":
      return { label: "Approved", tone: "success" };
    case "CHANGES_REQUESTED":
      return { label: "Changes requested", tone: "warning" };
    case "REVIEW_REQUIRED":
      return { label: "Awaiting review", tone: "warning" };
    case "":
      return { label: "No review decision", tone: "neutral" };
    default:
      return { label: humanize(raw), tone: "neutral" };
  }
}

export function mergeability(raw: string): { label: string; tone: Tone } {
  switch (raw.toUpperCase()) {
    case "MERGEABLE":
      return { label: "No merge conflicts", tone: "success" };
    case "CONFLICTING":
      return { label: "Merge conflicts", tone: "danger" };
    default:
      return { label: "Mergeability unknown", tone: "neutral" };
  }
}

/** What stands in the way, as the desktop lists it. Empty for a pull request that is not open. */
export function blockers(detail: ChangeRequestDetail): string[] {
  if (!prState(detail).open) return [];
  const out: string[] = [];
  if (ciState(detail) === "failed") out.push("CI failing");
  if (detail.reviewDecision.toUpperCase() === "CHANGES_REQUESTED") out.push("Changes requested");
  if (detail.mergeable.toUpperCase() === "CONFLICTING") out.push("Merge conflicts");
  return out;
}

export interface ActivityItem {
  id: string;
  kind: "comment" | "review";
  author: string;
  /** Epoch ms; NaN when the time is missing. */
  at: number;
  body: string;
  /** For a review: "Approved", "Changes requested", "Commented", "Dismissed". */
  verdict?: string;
  url?: string;
  mine: boolean;
}

const REVIEW_VERDICT: Record<string, string> = { APPROVED: "Approved", CHANGES_REQUESTED: "Changes requested", COMMENTED: "Commented", DISMISSED: "Dismissed", PENDING: "Pending" };

const at = (c: Pick<ChangeRequestComment, "createdAt" | "submittedAt">): number => Date.parse(c.submittedAt || c.createdAt);

/** Comments and reviews in time order. A review that only carries inline comments (no body, "Commented") is left to the threads. */
export function activity(detail: Pick<ChangeRequestDetail, "comments" | "reviews">): ActivityItem[] {
  const items: ActivityItem[] = [];
  for (const c of detail.comments) {
    items.push({ id: `c:${c.id}`, kind: "comment", author: c.author.login || "Deleted account", at: at(c), body: c.body, url: safeUrl(c.url), mine: c.viewerDidAuthor });
  }
  for (const r of detail.reviews) {
    const state = r.state.toUpperCase();
    if (r.body.trim() === "" && (state === "COMMENTED" || state === "PENDING" || state === "")) continue;
    items.push({ id: `r:${r.id}`, kind: "review", author: r.author.login || "Deleted account", at: at(r), body: r.body, verdict: own(REVIEW_VERDICT, state) ?? humanize(state), url: safeUrl(r.url), mine: r.viewerDidAuthor });
  }
  return items.sort((a, b) => (Number.isNaN(a.at) ? 1 : Number.isNaN(b.at) ? -1 : a.at - b.at));
}

/** Unresolved threads first, outdated ones after current ones; file order within. */
export function sortThreads(threads: readonly ChangeRequestThread[]): ChangeRequestThread[] {
  const rank = (t: ChangeRequestThread) => (t.isResolved ? 2 : t.isOutdated ? 1 : 0);
  return threads.filter((t) => t.comments.length > 0).sort((a, b) => rank(a) - rank(b) || a.path.localeCompare(b.path) || (a.line ?? a.originalLine ?? 0) - (b.line ?? b.originalLine ?? 0));
}

export function threadLocation(t: Pick<ChangeRequestThread, "path" | "line" | "startLine" | "originalLine" | "originalStartLine">): string {
  const line = t.line ?? t.originalLine;
  const start = t.startLine ?? t.originalStartLine;
  if (line === null || line === undefined) return t.path;
  return start !== null && start !== undefined && start !== line ? `${t.path}:${start}–${line}` : `${t.path}:${line}`;
}

export { safeUrl };

/** Split plain text into text and http(s) links, for safe rendering without markup. */
export function linkify(text: string): ({ text: string } | { href: string })[] {
  const out: ({ text: string } | { href: string })[] = [];
  const re = /https?:\/\/[^\s<>"'`)\]]+/g;
  let last = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    // Sentence punctuation after a link is not part of it.
    const href = m[0].replace(/[.,;:!?]+$/, "");
    if (m.index > last) out.push({ text: text.slice(last, m.index) });
    out.push({ href });
    last = m.index + href.length;
  }
  if (last < text.length) out.push({ text: text.slice(last) });
  return out;
}

/** "3h ago", "just now"; empty when the time is unknown. */
export function agoLabel(atMs: number, nowMs: number, short: (at: number, now: number) => string): string {
  if (Number.isNaN(atMs)) return "";
  const s = short(atMs, nowMs);
  return s === "now" ? "just now" : `${s} ago`;
}
