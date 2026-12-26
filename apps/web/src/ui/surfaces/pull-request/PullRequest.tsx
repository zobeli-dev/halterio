// The Pull request surface: the session's pull request with its state, review decision,
// checks (failing first), mergeability, description, conversation, inline review threads
// and files. Wording from crates/ui/src/pull_request_detail.rs and
// crates/proto/src/change_request_assessment.rs.
//
// The description and comments are drawn as plain text with http(s) links only: no
// markup from GitHub is ever interpreted.
//
// It acts too (WA15, Actions.tsx): Merge and the desktop's hand-offs stage a prompt for the
// session's agent or a new session, and a comment box posts to the conversation.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useBackend, useNow, useSessionView } from "../../../app/hooks";
import { BackendError, userError } from "../../../lib/backend/backend";
import type { ChangeRequestComment, ChangeRequestDetail, ChangeRequestSummary, ChangeRequestThread, SessionPullRequestLink } from "../../../lib/model/types";
import { formatTimeAgo } from "../../../lib/model/view";
import { useStore } from "../../../lib/store";
import { Button, EmptyState, Icon, IconButton, Pill, ScrollArea, Spinner, toast, type IconName } from "../../primitives";
import {
  activity,
  agoLabel,
  blockers,
  checkCount,
  checkDetailsMissing,
  CI_LABEL,
  CI_TONE,
  ciState,
  linkify,
  mergeability,
  prState,
  reviewDecision,
  safeUrl,
  sortChecks,
  sortThreads,
  threadLocation,
  type CheckGroup,
  type Tone,
} from "./pr";
import type { SurfaceProps } from "../types";
import { CommentBox, HandoffActions } from "./Actions";
import "./pull-request.css";

interface DetailLoad {
  url?: string;
  status: "idle" | "loading" | "ready" | "error";
  data?: ChangeRequestDetail;
  error?: BackendError;
}

/** How often a pull request with running checks is read again, while the tab is visible. */
const PENDING_REFRESH_MS = 60_000;

/** The surface host's entry (./index.ts loads it lazily). */
export default function PullRequestSurface({ context, params, setParams }: SurfaceProps) {
  if (context.kind !== "session") return null;
  return <PullRequest chatId={context.chatId} picked={typeof params.url === "string" ? params.url : undefined} onPick={(url) => setParams({ url })} />;
}

export function PullRequest({ chatId, picked, onPick }: { chatId: string; picked?: string; onPick?: (url: string) => void }) {
  const backend = useBackend();
  const handle = backend.session(chatId);
  const view = useSessionView(chatId);
  const watched = useStore(handle.pullRequest);
  // The session's linked pull requests (the desktop's session card lists them all), and the
  // one its branch resolves to. One of them was picked in this tab, or the shown one.
  const choices = pullRequestChoices(view?.pullRequestLinks ?? [], watched.data?.changeRequest ?? undefined);
  const chosen = picked !== undefined ? choices.find((c) => c.url === picked) : undefined;
  const summary = chosen ?? watched.data?.changeRequest ?? view?.pullRequest;
  const url = summary?.url ?? view?.pullRequestUrl;
  const deviceId = view?.deviceId;
  const online = view?.devicePresence === "online";

  const [load, setLoad] = useState<DetailLoad>({ status: "idle" });
  /** Comments posted from here, until a read of the pull request includes them. */
  const [posted, setPosted] = useState<{ url: string; comments: ChangeRequestComment[] }>({ url: "", comments: [] });
  const seq = useRef(0);
  const fetchDetail = useCallback(
    (refresh: boolean) => {
      if (!url || !deviceId) return;
      const mine = ++seq.current;
      setLoad((prev) => (prev.url === url ? { ...prev, status: "loading" } : { url, status: "loading" }));
      backend.getPullRequest(deviceId, url, refresh ? { refresh: true } : undefined).then(
        (data) => mine === seq.current && setLoad({ url, status: "ready", data }),
        (cause: unknown) =>
          mine === seq.current &&
          setLoad((prev) => ({ url, status: "error", data: prev.url === url ? prev.data : undefined, error: cause instanceof BackendError ? cause : userError("load the pull request", cause) })),
      );
    },
    [backend, deviceId, url],
  );
  // Read it when the pull request changes, when its state does (merged, closed), and when its computer comes back.
  const summaryState = summary?.state;
  useEffect(() => {
    if (!url || !deviceId) {
      setLoad({ status: "idle" });
      return;
    }
    fetchDetail(false);
    return () => {
      seq.current++;
    };
  }, [fetchDetail, url, deviceId, summaryState, online]);

  const detail = load.url === url ? load.data : undefined;
  const pending = detail ? ciState(detail) === "pending" && prState(detail).open : false;
  useEffect(() => {
    if (!pending) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") fetchDetail(true);
    }, PENDING_REFRESH_MS);
    return () => clearInterval(timer);
  }, [pending, fetchDetail]);

  if (!url) {
    return (
      <div className="rp-panel">
        <div className="rp-center rp-center-top">
          {watched.status === "loading" ? (
            <>
              <Spinner label="Looking for a pull request…" />
              <span className="rp-center-label">Looking for a pull request…</span>
            </>
          ) : watched.status === "error" && watched.error ? (
            <EmptyState compact title={watched.error.message} />
          ) : (
            <EmptyState compact title="No pull request for this session yet" description="When the agent opens one for this branch, it shows up here." />
          )}
        </div>
      </div>
    );
  }

  const loading = load.status === "loading";
  const state = detail ? prState(detail) : summary ? prState({ state: summary.state, isDraft: false }) : undefined;
  const number = detail?.number ?? summary?.number;
  const title = detail?.title ?? summary?.title;
  const head = detail?.headRefName ?? summary?.headRef;
  const base = detail?.baseRefName ?? summary?.baseRef;
  const link = safeUrl(url);
  const copyLink = () => {
    navigator.clipboard.writeText(url).then(
      () => toast("Link copied"),
      () => toast("Couldn’t copy the link. Your browser blocked the clipboard.", { tone: "danger" }),
    );
  };
  const offline = load.error?.code === "deviceOffline" || load.error?.code === "noComputer";

  return (
    <div className="rp-panel">
      <div className="rp-toolbar">
        {state ? (
          <Pill tone={state.tone} className="rp-pr-state">
            <Icon name={state.label === "Draft" ? "pull-request-draft" : state.label === "Closed" ? "close-circle" : "pull-request"} size={12} />
            {state.label}
          </Pill>
        ) : null}
        {number !== undefined ? <span className="rp-pr-number">#{number}</span> : null}
        <span className="rp-spacer" />
        <IconButton icon="copy" size={24} label="Copy link" onClick={copyLink} />
        <IconButton icon={loading ? undefined : "refresh"} size={24} label="Refresh pull request" onClick={() => fetchDetail(true)} aria-busy={loading}>
          {loading ? <Spinner size={12} label="Refreshing" /> : undefined}
        </IconButton>
        {link ? (
          <a className="btn btn-subtle btn-sm rp-pr-open" href={link} target="_blank" rel="noreferrer noopener">
            Open on GitHub
            <Icon name="arrow-up-right" size={12} />
          </a>
        ) : null}
      </div>
      {choices.length > 1 && onPick ? (
        <div className="pr-choices" role="radiogroup" aria-label="Linked pull requests">
          {choices.map((c) => (
            <button key={c.url} type="button" role="radio" aria-checked={c.url === url} className="pr-choice" title={c.title} onClick={() => onPick(c.url)}>
              <Icon name="pull-request" size={11} />#{c.number}
              <span className="pr-choice-state">{c.state === "open" ? "Open" : c.state === "merged" ? "Merged" : "Closed"}</span>
            </button>
          ))}
        </div>
      ) : null}
      <ScrollArea className="rp-body rp-pr" tabIndex={0} role="region" aria-label="Pull request">
        {title ? <h2 className="rp-pr-title">{title}</h2> : null}
        {head && base ? (
          <div className="rp-pr-refs">
            <Icon name="git-branch" size={12} />
            <span className="rp-pr-ref" title={head}>
              {head}
            </span>
            <Icon name="arrow-right" size={11} />
            <span className="rp-pr-ref" title={base}>
              {base}
            </span>
            {detail?.author.login ? <span className="rp-pr-author">by {detail.author.login}</span> : null}
          </div>
        ) : null}

        {load.status === "error" && load.error ? (
          detail ? (
            <div className="rp-strip rp-strip-inset" role="alert">
              <span className="rp-strip-text">{offline && view ? `${view.deviceName} is offline — showing what was loaded last` : load.error.message}</span>
              <button type="button" className="rp-strip-action" onClick={() => fetchDetail(false)}>
                Try again
              </button>
            </div>
          ) : (
            <div className="rp-pr-state-box" role="alert">
              <EmptyState
                compact
                title={offline ? `${view?.deviceName ?? "That computer"} is offline` : load.error.message}
                description={offline ? "The pull request is read on the session’s computer. It loads when that computer is back online." : undefined}
                action={
                  <Button variant="subtle" onClick={() => fetchDetail(false)}>
                    Try again
                  </Button>
                }
              />
            </div>
          )
        ) : null}

        {!detail && loading ? (
          <div className="rp-pr-state-box" role="status">
            <Spinner label="Loading the pull request…" />
            <span className="rp-center-label">Loading the pull request…</span>
          </div>
        ) : null}

        {detail && url ? (
          <Detail
            detail={withPosted(detail, posted.url === url ? posted.comments : [])}
            act={{
              chatId,
              url,
              deviceId: deviceId ?? "",
              online,
              computer: view?.deviceName ?? "the session’s computer",
              ownBranch: watched.data?.changeRequest?.url === url,
              onPosted: (c) => setPosted((prev) => ({ url, comments: [...(prev.url === url ? prev.comments : []), c] })),
            }}
          />
        ) : null}
      </ScrollArea>
    </div>
  );
}

const GROUP_ICON: Record<CheckGroup, IconName> = { failed: "close-circle", pending: "clock-circle", passed: "check", skipped: "minus" };

/** Every pull request the session has, linked or resolved from its branch, without repeats. */
function pullRequestChoices(links: readonly SessionPullRequestLink[], branch: ChangeRequestSummary | undefined): ChangeRequestSummary[] {
  const out: ChangeRequestSummary[] = [];
  for (const s of [...links.map((l) => l.summary), branch]) if (s && !out.some((o) => o.url === s.url)) out.push(s);
  return out;
}

/** The detail with comments posted from here that its read doesn't have yet. */
function withPosted(detail: ChangeRequestDetail, posted: readonly ChangeRequestComment[]): ChangeRequestDetail {
  const extra = posted.filter((c) => !c.id || !detail.comments.some((d) => d.id === c.id));
  return extra.length === 0 ? detail : { ...detail, comments: [...detail.comments, ...extra] };
}

interface ActContext {
  chatId: string;
  url: string;
  deviceId: string;
  online: boolean;
  computer: string;
  /** The pull request is the one the session's branch resolves to. */
  ownBranch: boolean;
  onPosted: (comment: ChangeRequestComment) => void;
}

function Detail({ detail, act }: { detail: ChangeRequestDetail; act: ActContext }) {
  const now = useNow();
  const state = prState(detail);
  const review = reviewDecision(detail.reviewDecision);
  const ci = ciState(detail);
  const merge = mergeability(detail.mergeable);
  const blocking = blockers(detail);
  const checks = sortChecks(detail.statusCheckRollup);
  const count = checkCount(detail);
  const failing = checks.filter((c) => c.group === "failed").length;
  const running = checks.filter((c) => c.group === "pending").length;
  const [checksOpen, setChecksOpen] = useState<boolean | undefined>(undefined);
  // Open by default while something needs a look, or when the list is short.
  const showChecks = checksOpen ?? (failing > 0 || running > 0 || checks.length <= 6);
  const items = activity(detail);
  const threads = detail.reviewThreads === null ? null : sortThreads(detail.reviewThreads);
  const unresolved = threads?.filter((t) => !t.isResolved).length ?? 0;

  return (
    <>
      <dl className="rp-facts">
        <Fact label="Review" tone={review.tone} value={review.label} />
        <Fact label="Checks" tone={CI_TONE[ci]} value={CI_LABEL[ci]} />
        {state.open ? <Fact label="Merge" tone={merge.tone} value={merge.label} /> : null}
        <div className="rp-fact">
          <dt>Changes</dt>
          <dd>
            <span className="rp-totals">
              <span className="rp-add">+{detail.additions.toLocaleString("en-US")}</span> <span className="rp-del">−{detail.deletions.toLocaleString("en-US")}</span>
            </span>
            <span className="rp-muted">
              {detail.changedFiles} {detail.changedFiles === 1 ? "file" : "files"}
            </span>
          </dd>
        </div>
      </dl>
      {state.open ? (
        <p className="rp-blockers" data-clear={blocking.length === 0 || undefined}>
          <Icon name={blocking.length === 0 ? "check" : "danger-triangle"} size={12} />
          {blocking.length === 0 ? "No blockers reported" : blocking.join(" · ")}
        </p>
      ) : null}
      {state.open ? <HandoffActions chatId={act.chatId} detail={detail} url={act.url} online={act.online} computer={act.computer} ownBranch={act.ownBranch} /> : null}

      <Section title="Description">
        {detail.body.trim() ? <PlainText text={detail.body.trim()} className="rp-prose" /> : <p className="rp-muted-line">No description provided.</p>}
      </Section>

      <section className="rp-section">
        <h3 className="rp-section-title">
          <button type="button" className="rp-section-toggle" aria-expanded={showChecks} onClick={() => setChecksOpen(!showChecks)}>
            <Icon name="alt-arrow-down" size={12} className="rp-chevron" />
            Checks · {count}
          </button>
          <span className="rp-spacer" />
          {failing > 0 ? <span className="rp-count" data-tone="bad">{failing} failing</span> : null}
          {running > 0 ? <span className="rp-count" data-tone="wait">{running} running</span> : null}
        </h3>
        {showChecks ? (
          checks.length === 0 ? (
            <p className="rp-muted-line">{ci === "unknown" ? "CI metadata is unavailable. Refresh to try again." : count > 0 ? "Check details are unavailable. Open this pull request on GitHub." : "No checks reported."}</p>
          ) : (
            <>
              <ul className="rp-list">
                {checks.map((c, i) => (
                  <li key={`${c.name}:${i}`} className="rp-check" data-group={c.group}>
                    <Icon name={GROUP_ICON[c.group]} size={13} />
                    {c.url ? (
                      <a className="rp-check-name" href={c.url} target="_blank" rel="noreferrer noopener" title={c.name}>
                        {c.name}
                      </a>
                    ) : (
                      <span className="rp-check-name" title={c.name}>
                        {c.name}
                      </span>
                    )}
                    <span className="rp-check-status">{c.label}</span>
                  </li>
                ))}
              </ul>
              {checkDetailsMissing(detail) ? <p className="rp-muted-line">Some check details are unavailable. Open this pull request on GitHub.</p> : null}
            </>
          )
        ) : null}
      </section>

      <Section title="Activity">
        {items.length === 0 ? (
          <p className="rp-muted-line">No activity yet</p>
        ) : (
          <ul className="rp-comments">
            {items.map((item) => (
              <li key={item.id} className="rp-comment">
                <div className="rp-comment-head">
                  <span className="rp-comment-author">{item.author}</span>
                  {item.verdict ? (
                    <span className="rp-comment-verdict" data-verdict={item.verdict}>
                      {item.verdict}
                    </span>
                  ) : null}
                  <span className="rp-spacer" />
                  <Ago at={item.at} now={now} url={item.url} />
                </div>
                {item.body.trim() ? <PlainText text={item.body.trim()} className="rp-prose" /> : null}
              </li>
            ))}
          </ul>
        )}
        {act.deviceId ? <CommentBox deviceId={act.deviceId} url={act.url} online={act.online} computer={act.computer} onPosted={act.onPosted} /> : null}
      </Section>

      <Section title="Inline review" aside={threads && threads.length > 0 ? `${unresolved} unresolved` : undefined}>
        {threads === null ? (
          <p className="rp-muted-line">Inline review threads are unavailable. Refresh or open this pull request on GitHub to read them.</p>
        ) : threads.length === 0 ? (
          <p className="rp-muted-line">No inline comments</p>
        ) : (
          <ul className="rp-threads">
            {threads.map((t) => (
              <Thread key={t.id} thread={t} now={now} />
            ))}
          </ul>
        )}
      </Section>

      <Section title={`Files · ${detail.changedFiles}`}>
        {detail.files.length === 0 ? (
          <p className="rp-muted-line">{detail.changedFiles > 0 ? "The file list is unavailable. Open this pull request on GitHub." : "No files changed"}</p>
        ) : (
          <>
            <ul className="rp-list">
              {detail.files.map((f) => (
                <li key={f.path} className="rp-pr-file">
                  <Icon name="document" size={13} />
                  <span className="rp-pr-file-path" title={f.path}>
                    {f.path}
                  </span>
                  <span className="rp-totals">
                    <span className="rp-add">+{f.additions}</span> <span className="rp-del">−{f.deletions}</span>
                  </span>
                </li>
              ))}
            </ul>
            {detail.files.length < detail.changedFiles ? (
              <p className="rp-muted-line">
                GitHub’s list includes {detail.files.length} of {detail.changedFiles} changed files. Open this pull request on GitHub to read the rest.
              </p>
            ) : null}
          </>
        )}
      </Section>
    </>
  );
}

function Fact({ label, value, tone }: { label: string; value: string; tone: Tone }) {
  return (
    <div className="rp-fact">
      <dt>{label}</dt>
      <dd data-tone={tone}>
        <span className="rp-fact-dot" aria-hidden="true" />
        {value}
      </dd>
    </div>
  );
}

function Section({ title, aside, children }: { title: string; aside?: string; children: ReactNode }) {
  return (
    <section className="rp-section">
      <h3 className="rp-section-title">
        {title}
        <span className="rp-spacer" />
        {aside ? <span className="rp-count">{aside}</span> : null}
      </h3>
      {children}
    </section>
  );
}

function Ago({ at, now, url }: { at: number; now: number; url?: string }) {
  const label = agoLabel(at, now, formatTimeAgo);
  if (!label) return null;
  const title = new Date(at).toLocaleString();
  return url ? (
    <a className="rp-comment-time" href={url} target="_blank" rel="noreferrer noopener" title={title}>
      {label}
    </a>
  ) : (
    <span className="rp-comment-time" title={title}>
      {label}
    </span>
  );
}

function Thread({ thread, now }: { thread: ChangeRequestThread; now: number }) {
  const [open, setOpen] = useState(!thread.isResolved);
  const first = thread.comments[0];
  const tags = [thread.isResolved ? "Resolved" : "Unresolved", thread.isOutdated ? "Outdated" : undefined].filter(Boolean).join(" · ");
  return (
    <li className="rp-thread" data-resolved={thread.isResolved || undefined}>
      <button type="button" className="rp-thread-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="alt-arrow-down" size={12} className="rp-chevron" />
        <span className="rp-thread-path" title={threadLocation(thread)}>
          {threadLocation(thread)}
        </span>
        <span className="rp-thread-tags">{tags}</span>
      </button>
      {open ? (
        <ul className="rp-comments rp-thread-comments">
          {thread.comments.map((c) => (
            <li key={c.id} className="rp-comment">
              <div className="rp-comment-head">
                <span className="rp-comment-author">{c.author.login || "Deleted account"}</span>
                <span className="rp-spacer" />
                <Ago at={Date.parse(c.submittedAt || c.createdAt)} now={now} url={safeUrl(c.url)} />
              </div>
              <PlainText text={c.body.trim()} className="rp-prose" />
            </li>
          ))}
        </ul>
      ) : first ? (
        <p className="rp-thread-preview">
          {first.author.login}: {first.body.trim().split("\n")[0]}
        </p>
      ) : null}
    </li>
  );
}

/** Text as text, with http(s) links made clickable. */
function PlainText({ text, className }: { text: string; className?: string }) {
  return (
    <p className={className}>
      {linkify(text).map((part, i) =>
        "href" in part ? (
          <a key={i} href={part.href} target="_blank" rel="noreferrer noopener">
            {part.href}
          </a>
        ) : (
          part.text
        ),
      )}
    </p>
  );
}
