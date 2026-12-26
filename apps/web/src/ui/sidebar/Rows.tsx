// The rows of the session list: section headers and session rows (regular and one-line).
// Anatomy: specs/theme-assets.md §3.2; shell.rs `render_chat_row`.

import { memo, useRef, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { href } from "../../app/router";
import { relativeTimeLabel, sideChatRollupLabel, sideChatRollupParts, type SessionView } from "../../lib/model/view";
import { AgentMark, Badge, Icon, Tooltip, Wings } from "../primitives";
import { safeUrl } from "../../lib/url";
import type { SidebarApi } from "./api";
import { projectInitial, wakeLabel, type HeaderRow, type SessionRow } from "./model";

const STATUS_CLASS: Record<SessionView["indicator"], string> = {
  working: "running",
  awaitingInput: "needs-you",
  errored: "failed",
  completed: "done",
  idle: "idle",
};
const statusOf = (s: SessionView): string => (s.sendState === "queued" ? "queued" : s.sendState === "failed" ? "failed" : STATUS_CLASS[s.indicator]);

const PRESENCE_LABEL = { online: "Online", offline: "Offline", asleep: "Asleep", unknown: "" } as const;

export const rowDomId = (prefix: string, key: string): string => `${prefix}-${key}`;

// ───────────────────────────── header ─────────────────────────────

export interface HeaderRowViewProps {
  row: HeaderRow;
  idPrefix: string;
  cursor: boolean;
  onToggle: (row: HeaderRow) => void;
}

export const HeaderRowView = memo(function HeaderRowView({ row, idPrefix, cursor, onToggle }: HeaderRowViewProps) {
  return (
    <div
      id={rowDomId(idPrefix, row.key)}
      role="treeitem"
      aria-level={1}
      aria-expanded={!row.collapsed}
      aria-selected={false}
      aria-label={`${row.label}, ${row.count} ${row.count === 1 ? "session" : "sessions"}`}
      className="sb-vrow"
      data-key={row.key}
      style={{ top: row.top, height: row.height }}
    >
      <div className="sb-header" data-cursor={cursor || undefined} onClick={() => onToggle(row)}>
        {row.presence !== undefined ? <span className={`sb-presence sb-presence-${row.presence}`} title={PRESENCE_LABEL[row.presence] || undefined} /> : null}
        <span className="truncate">{row.label}</span>
        {row.collapsed ? <Badge variant="mono">{row.count}</Badge> : null}
        <span className="sb-spacer" />
        <Icon name="alt-arrow-down" size={12} className="sb-chevron" />
      </div>
    </div>
  );
});

// ───────────────────────────── session ─────────────────────────────

export interface SessionRowViewProps {
  row: SessionRow;
  idPrefix: string;
  /** The open session. */
  selected: boolean;
  /** Part of a multi-selection. */
  multi: boolean;
  cursor: boolean;
  renaming: boolean;
  now: number;
  /** Lines the row shows besides the title. */
  showBranch: boolean;
  api: SidebarApi;
  onRowClick: (row: SessionRow, e: MouseEvent) => void;
}

/** A click on a control inside the row's link: act, and keep the link from following. */
const inner = (run: () => void) => (e: MouseEvent) => {
  e.preventDefault();
  e.stopPropagation();
  run();
};

function StatusMark({ s }: { s: SessionView }) {
  if (s.sendState) return <span className="sb-dot" />;
  if (s.indicator === "working") return <Wings />;
  if (s.indicator === "completed") return <Icon name="check" size={11} />;
  return <span className="sb-dot" />;
}

function PullRequestBadge({ s }: { s: SessionView }) {
  const pr = s.pullRequest;
  if (!pr) return null;
  const url = safeUrl(s.pullRequestUrl ?? pr.url);
  return (
    <span
      role={url ? "link" : undefined}
      className={`sb-pr sb-pr-${pr.state}`}
      title={url ? `Open pull request #${pr.number}: ${pr.title}` : `Pull request #${pr.number}: ${pr.title}`}
      onClick={url ? inner(() => window.open(url, "_blank", "noopener,noreferrer")) : undefined}
    >
      <Icon name="pull-request" size={11} />
      {pr.number}
    </span>
  );
}

function RenameField({ s, api }: { s: SessionView; api: SidebarApi }) {
  const done = useRef(false);
  const finish = (el: HTMLInputElement, title: string | undefined) => {
    if (done.current) return;
    done.current = true;
    // Hand focus back to the list before the field unmounts.
    el.closest<HTMLElement>('[role="tree"]')?.focus({ preventScroll: true });
    api.finishRename(s.id, title);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(e.currentTarget, e.currentTarget.value);
    else if (e.key === "Escape") finish(e.currentTarget, undefined);
  };
  return (
    <input
      className="sb-rename"
      aria-label="Session name"
      defaultValue={s.untitled ? "" : s.title}
      placeholder="New session"
      maxLength={200}
      autoFocus
      spellCheck={false}
      autoComplete="off"
      onFocus={(e) => e.currentTarget.select()}
      onKeyDown={onKeyDown}
      onBlur={(e) => finish(e.currentTarget, e.currentTarget.value)}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
      }}
      onDoubleClick={(e) => e.stopPropagation()}
    />
  );
}

export const SessionRowView = memo(function SessionRowView({ row, idPrefix, selected, multi, cursor, renaming, now, showBranch, api, onRowClick }: SessionRowViewProps) {
  const s = row.session;
  const status = statusOf(s);
  const rollup = sideChatRollupLabel(s.sideChats);
  const rollupParts = sideChatRollupParts(s.sideChats, row.compact);
  const shelfSnoozed = row.sectionKey === "snoozed" && s.snoozeUntil !== undefined;
  const time = shelfSnoozed ? wakeLabel(s.snoozeUntil as number, new Date(now)) : relativeTimeLabel(s.sortAt, now);
  const sideChat = row.level === 3;

  const openMenuAt = (el: Element) => {
    const r = el.getBoundingClientRect();
    api.openMenu({ ids: api.targets(s.id), x: r.left, y: r.bottom + 4 });
  };

  // The pill on hover: Settle, Reopen on a settled row, Wake on a snoozed one.
  const quick = shelfSnoozed
    ? { label: "Wake", tip: "Wake this session now", icon: "bell" as const, run: () => api.snooze([s.id], null) }
    : s.settled
      ? { label: "Reopen", tip: "Reopen this session", icon: "archive-up-minimalistic" as const, run: () => api.settle([s.id], false) }
      : { label: "Settle", tip: multi ? "Settle the selected sessions" : "Settle this session", icon: "check" as const, run: () => api.settle(api.targets(s.id), true) };

  const actions: ReactNode = (
    <span className="sb-row-actions">
      {sideChat ? null : (
        <Tooltip label={quick.tip} side="top">
          <span role="button" className="sb-pill" onClick={inner(quick.run)}>
            <Icon name={quick.icon} size={11} />
            {quick.label}
          </span>
        </Tooltip>
      )}
      <span role="button" aria-label="More actions" aria-haspopup="menu" className="sb-more" onClick={(e) => inner(() => openMenuAt(e.currentTarget))(e)}>
        <Icon name="more-horizontal" size={13} />
      </span>
    </span>
  );

  const rollupToggle =
    rollup && row.expanded !== undefined ? (
      <span
        role="button"
        aria-label={`${rollup}. ${row.expanded ? "Hide side chats" : "Show side chats"}`}
        title={rollup}
        className="sb-rollup"
        data-attention={s.sideChats.needsYou > 0 || undefined}
        data-open={row.expanded || undefined}
        onClick={inner(() => api.toggleSideChats(s.id))}
      >
        <Icon name="alt-arrow-right" size={9} className="sb-rollup-chevron" />
        {/* The desktop's "3 side · 1 needs you", the waiting part in its color. A compact row
            shows only what needs the person; with nothing waiting, just the chevron. */}
        {rollupParts?.side !== undefined ? <span>{rollupParts.side}</span> : null}
        {rollupParts?.needsYou !== undefined ? <span className="sb-rollup-needs">{rollupParts.side !== undefined ? ` · ${rollupParts.needsYou}` : rollupParts.needsYou}</span> : null}
      </span>
    ) : null;

  const subagents =
    s.runningSubagents > 0 ? (
      <span className="sb-subagents" title={`${s.runningSubagents} ${s.runningSubagents === 1 ? "subagent" : "subagents"} running`}>
        <span className="sb-dot" />
        {s.runningSubagents}
      </span>
    ) : null;

  const title = renaming ? <RenameField s={s} api={api} /> : <span className="sb-title-text">{s.title}</span>;
  const label = [s.title, sideChat ? "side chat" : s.projectName, s.statusLabel ?? (s.settled ? "Settled" : undefined), s.branch].filter(Boolean).join(", ");

  const common = {
    href: href({ name: "session", chatId: s.id }),
    tabIndex: -1,
    draggable: false,
    "data-selected": selected || undefined,
    "data-multi": multi || undefined,
    "data-cursor": cursor || undefined,
    "data-settled": s.settled || undefined,
    "data-renaming": renaming || undefined,
    onClick: (e: MouseEvent) => onRowClick(row, e),
    onDoubleClick: (e: MouseEvent) => {
      if (e.metaKey || e.ctrlKey || e.shiftKey) return;
      e.preventDefault();
      api.startRename(s.id);
    },
    onContextMenu: (e: MouseEvent) => {
      e.preventDefault();
      api.openMenu({ ids: api.targets(s.id), x: e.clientX, y: e.clientY });
    },
  };

  return (
    <div
      id={rowDomId(idPrefix, row.key)}
      role="treeitem"
      aria-level={row.level}
      aria-posinset={row.index + 1}
      aria-setsize={row.setSize}
      aria-expanded={row.expanded}
      aria-selected={multi || selected}
      aria-current={selected ? "page" : undefined}
      aria-label={label}
      className="sb-vrow"
      data-key={row.key}
      style={{ top: row.top, height: row.height }}
    >
      {row.compact ? (
        <a {...common} className={`sb-row sb-row-compact${sideChat ? " sb-row-side" : ""}`}>
          <span className={`sb-compact-lead sb-status-${status}`}>{s.statusLabel ? <StatusMark s={s} /> : null}</span>
          <AgentMark agent={s.harness} size={13} className="sb-mark" />
          {title}
          {rollupToggle}
          <span className="sb-row-swap">
            {subagents}
            <PullRequestBadge s={s} />
            <span className="sb-row-time">{time}</span>
          </span>
          {actions}
        </a>
      ) : (
        <a {...common} className="sb-row">
          <span className="sb-row-line sb-row-meta">
            <ProjectTile s={s} />
            <span className="truncate" title={`${s.projectName} on ${s.deviceName}`}>
              {s.projectName}
            </span>
            {s.onCloud ? <Icon name="cloud" size={13} className="sb-device-glyph" label="On a Cloud computer" /> : null}
            <span className="sb-spacer" />
            {rollupToggle}
            <span className="sb-row-swap">
              {subagents}
              {s.statusLabel ? (
                <span className={`sb-status sb-status-${status}`}>
                  <StatusMark s={s} />
                  {s.statusLabel}
                </span>
              ) : (
                <span className="sb-row-time">{time}</span>
              )}
            </span>
            {actions}
          </span>
          <span className="sb-row-line sb-row-title">
            <AgentMark agent={s.harness} size={13} className="sb-mark" />
            {title}
          </span>
          {s.pullRequest || (s.branch !== undefined && showBranch) ? (
            <span className={`sb-row-line sb-row-meta${s.pullRequest ? " sb-row-meta-pr" : ""}`}>
              {s.branch !== undefined && showBranch ? (
                <>
                  <Icon name="git-branch" size={11} />
                  <span className="truncate">{s.branch}</span>
                </>
              ) : null}
              <span className="sb-spacer" />
              <PullRequestBadge s={s} />
            </span>
          ) : null}
        </a>
      )}
    </div>
  );
});

function ProjectTile({ s }: { s: SessionView }) {
  const initial = s.chat.spaceId !== undefined ? projectInitial(s.projectName) : undefined;
  if (initial === undefined) return <Icon name="home" size={13} />;
  return (
    <span className="sb-tile" aria-hidden="true">
      {initial}
    </span>
  );
}
