// History: the commits of the session's checkout, newest first (the desktop's History
// surface, crates/ui/src/history.rs, without its graph, search and fetch). A commit opens
// its own changes in the same tab (the desktop's Commit scope), and Back returns to the list.

import { useCallback, useEffect, useRef, useState } from "react";
import { useBackend, useNow, useSessionView } from "../../../app/hooks";
import { BackendError, userError } from "../../../lib/backend/backend";
import type { HistoryCommit, HistoryPage } from "../../../lib/backend/apis/commit";
import { formatTimeAgo } from "../../../lib/model/view";
import { Button, EmptyState, IconButton, ScrollArea, Spinner } from "../../primitives";
import type { SurfaceProps } from "../types";
import { Changes } from "./Changes";
import { historyAgo, historyComparison } from "./history-text";
import "./changes.css";

const PAGE = 50;

interface Load {
  status: "loading" | "ready" | "error";
  commits: HistoryCommit[];
  page?: HistoryPage;
  error?: BackendError;
  more: boolean;
}

export default function HistorySurface({ context, params, setParams }: SurfaceProps) {
  if (context.kind !== "session") return null;
  const sha = typeof params.sha === "string" ? params.sha : undefined;
  const subject = typeof params.subject === "string" ? params.subject : "";
  if (sha) return <Changes chatId={context.chatId} commit={{ sha, subject, onBack: () => setParams({ sha: null, subject: null }) }} />;
  return <HistoryList chatId={context.chatId} onOpen={(c) => setParams({ sha: c.sha, subject: c.subject })} />;
}

function HistoryList({ chatId, onOpen }: { chatId: string; onOpen: (commit: HistoryCommit) => void }) {
  const backend = useBackend();
  const view = useSessionView(chatId);
  const now = useNow();
  const [load, setLoad] = useState<Load>({ status: "loading", commits: [], more: false });
  const [nonce, setNonce] = useState(0);
  const seq = useRef(0);
  const online = view?.devicePresence === "online";

  useEffect(() => {
    const mine = ++seq.current;
    setLoad((prev) => ({ ...prev, status: "loading", more: false }));
    backend.commit.history(chatId, { cursor: 0, limit: PAGE }).then(
      (page) => mine === seq.current && setLoad({ status: "ready", commits: page.commits, page, more: false }),
      (cause: unknown) => mine === seq.current && setLoad((prev) => ({ ...prev, status: "error", error: cause instanceof BackendError ? cause : userError("load the history", cause), more: false })),
    );
  }, [backend, chatId, nonce, online]);

  const loadMore = useCallback(() => {
    const cursor = load.page?.nextCursor;
    if (cursor === null || cursor === undefined) return;
    const mine = ++seq.current;
    setLoad((prev) => ({ ...prev, more: true }));
    backend.commit.history(chatId, { cursor, limit: PAGE }).then(
      (page) => mine === seq.current && setLoad((prev) => ({ status: "ready", commits: [...prev.commits, ...page.commits], page, more: false })),
      (cause: unknown) => mine === seq.current && setLoad((prev) => ({ ...prev, status: "error", error: cause instanceof BackendError ? cause : userError("load more history", cause), more: false })),
    );
  }, [backend, chatId, load.page?.nextCursor]);

  const loading = load.status === "loading";
  const reload = () => setNonce((n) => n + 1);
  const comparison = historyComparison(load.page?.comparison);
  const offline = load.error?.code === "deviceOffline" || load.error?.code === "noComputer";

  let body;
  if (load.commits.length === 0 && loading) {
    body = (
      <div className="rp-center" role="status">
        <Spinner label="Loading history…" />
        <span className="rp-center-label">Loading history…</span>
      </div>
    );
  } else if (load.commits.length === 0 && load.error) {
    body = (
      <div className="rp-center" role="alert">
        <EmptyState
          compact
          title={offline ? (load.error.code === "noComputer" ? "None of your computers is online" : `${view?.deviceName ?? "That computer"} is offline`) : load.error.message}
          description={offline ? "History is read from the session’s computer. It loads when that computer is back online." : undefined}
          action={
            <Button variant="subtle" onClick={reload}>
              Try again
            </Button>
          }
        />
      </div>
    );
  } else if (load.commits.length === 0) {
    body = (
      <div className="rp-center">
        <EmptyState compact title="No commits found" />
      </div>
    );
  } else {
    body = (
      <ScrollArea className="rp-body cx-history" tabIndex={-1} role="region" aria-label="History">
        {load.status === "error" && load.error ? (
          <div className="rp-strip" role="alert">
            <span className="rp-strip-text">{load.error.message}</span>
            <button type="button" className="rp-strip-action" onClick={load.page?.nextCursor ? loadMore : reload}>
              Try again
            </button>
          </div>
        ) : null}
        <ul className="cx-history-list">
          {load.commits.map((c) => (
            <li key={c.sha}>
              <button type="button" className="cx-history-row" onClick={() => onOpen(c)} title={c.subject}>
                <span className="cx-history-subject">
                  {c.sha === load.page?.headSha ? <span className="cx-ref" data-kind="head">HEAD</span> : null}
                  {c.refs.map((r) => (
                    <span key={`${r.kind}:${r.label}`} className="cx-ref" data-kind={r.kind}>
                      {r.label}
                    </span>
                  ))}
                  <span className="cx-history-text">{c.subject || "(no subject)"}</span>
                </span>
                <span className="cx-history-meta">
                  <span className="cx-sha">{c.sha.slice(0, 7)}</span>
                  <span className="cx-history-author">{c.authorName}</span>
                  <span className="cx-history-time" title={c.authoredAt ? new Date(c.authoredAt).toLocaleString() : undefined}>
                    {historyAgo(c.authoredAt, now, formatTimeAgo)}
                  </span>
                </span>
              </button>
            </li>
          ))}
        </ul>
        {load.page?.nextCursor !== null && load.page?.nextCursor !== undefined ? (
          <div className="cx-history-more">
            <Button variant="subtle" size="sm" disabled={load.more} onClick={loadMore}>
              {load.more ? "Loading…" : "Load more"}
            </Button>
          </div>
        ) : null}
      </ScrollArea>
    );
  }

  return (
    <div className="rp-panel">
      <div className="rp-toolbar">
        <span className="cx-history-branch" title={view?.branch}>
          {view?.branch ?? "History"}
        </span>
        {comparison ? <span className="cx-history-cmp">{comparison}</span> : null}
        <span className="rp-spacer" />
        <IconButton icon={loading ? undefined : "refresh"} size={24} label="Refresh" onClick={reload} aria-busy={loading}>
          {loading ? <Spinner size={12} label="Refreshing" /> : undefined}
        </IconButton>
      </div>
      {body}
    </div>
  );
}
