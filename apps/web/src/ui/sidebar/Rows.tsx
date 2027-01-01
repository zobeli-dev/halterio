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
  onToggle?: (row: HeaderRow) => void;
}

export const HeaderRowView = memo(function HeaderRowView({ row, idPrefix, cursor, onToggle }: HeaderRowViewProps) {
  return (
    <div
      id={rowDomId(idPrefix, row.key)}
      role="treeitem"
      aria-level={1}
      aria-expanded={onToggle ? !row.collapsed : undefined}
      aria-selected={false}
      aria-label={`${row.label}, ${row.count} ${row.count === 1 ? "session" : "sessions"}`}
      className="sb-vrow"
      data-key={row.key}
      style={{ top: row.top, height: row.height }}
    >
      <div className="sb-header" data-cursor={cursor || undefined} onClick={onToggle ? () => onToggle(row) : undefined}>
        {row.presence !== undefined ? <span className={`sb-presence sb-presence-${row.presence}`} title={PRESENCE_LABEL[row.presence] || undefined} /> : null}
        <span className="truncate">{row.label}</span>
        {row.collapsed ? <Badge variant="mono">{row.count}</Badge> : null}
        <span className="sb-spacer" />
        {onToggle ? <Icon name="alt-arrow-down" size={12} className="sb-chevron" /> : null}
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
  searching: boolean;
}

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
  const badge = <><Icon name="pull-request" size={11} />{pr.number}</>;
  const className = `sb-pr sb-pr-${pr.state}`;
  if (!url) return <span className={className} title={`Pull request #${pr.number}: ${pr.title}`}>{badge}</span>;
  return (
    <a className={className} href={url} tabIndex={-1} target="_blank" rel="noopener noreferrer"
      title={`Open pull request #${pr.number}: ${pr.title}`} onContextMenu={(e) => e.stopPropagation()}>
      <span className="visually-hidden">Open pull request </span>{badge}
    </a>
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

export const SessionRowView = memo(function SessionRowView({ row, idPrefix, selected, multi, cursor, renaming, now, showBranch, api, onRowClick, searching }: SessionRowViewProps) {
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
          <button type="button" tabIndex={-1} className="sb-pill" onClick={quick.run}>
            <Icon name={quick.icon} size={11} />
            {quick.label}
          </button>
        </Tooltip>
      )}
      <button type="button" tabIndex={-1} aria-label="More actions" aria-haspopup="menu" className="sb-more" onClick={(e) => openMenuAt(e.currentTarget)}>
        <Icon name="more-horizontal" size={13} />
      </button>
    </span>
  );

  const rollupToggle =
    !searching && rollup && row.expanded !== undefined ? (
      <button
        type="button"
        tabIndex={-1}
        aria-expanded={row.expanded}
        aria-label={`${rollup}. ${row.expanded ? "Hide side chats" : "Show side chats"}`}
        title={rollup}
        className="sb-rollup"
        data-attention={s.sideChats.needsYou > 0 || undefined}
        data-open={row.expanded || undefined}
        onClick={() => api.toggleSideChats(s.id)}
      >
        <Icon name="alt-arrow-right" size={9} className="sb-rollup-chevron" />
        {/* The desktop's "3 side · 1 needs you", the waiting part in its color. A compact row
            shows only what needs the person; with nothing waiting, just the chevron. */}
        {rollupParts?.side !== undefined ? <span>{rollupParts.side}</span> : null}
        {rollupParts?.needsYou !== undefined ? <span className="sb-rollup-needs">{rollupParts.side !== undefined ? ` · ${rollupParts.needsYou}` : rollupParts.needsYou}</span> : null}
      </button>
    ) : null;

  const subagents =
    s.runningSubagents > 0 ? (
      <span className="sb-subagents" title={`${s.runningSubagents} ${s.runningSubagents === 1 ? "subagent" : "subagents"} running`}>
        <span className="sb-dot" />
        {s.runningSubagents}
      </span>
    ) : null;

  // The tree is the tab stop. Its arrows and Shift+F10 expose the same actions
  // as the controls alongside the link. No control lives inside another one.
  const title = renaming ? <RenameField s={s} api={api} /> : (
    <a
      className="sb-open"
      href={href({ name: "session", chatId: s.id })}
      tabIndex={-1}
      draggable={false}
      onClick={(e) => onRowClick(row, e)}
      onDoubleClick={(e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey) return;
        e.preventDefault();
        api.startRename(s.id);
      }}
    >
      <span className="sb-title-text">{s.title}</span>
    </a>
  );
  // Let the visible row supply its name in reading order. Describe only details hidden
  // by the compact layout, such as a status that is otherwise just a dot.
  const detail = [
    row.compact && (sideChat ? "Side chat" : s.projectName),
    row.compact && (s.statusLabel ?? (s.settled ? "Settled" : undefined)),
    (row.compact || !showBranch) && s.branch,
  ].filter(Boolean).join(", ");

  const common = {
    "data-selected": selected || undefined,
    "data-multi": multi || undefined,
    "data-cursor": cursor || undefined,
    "data-settled": s.settled || undefined,
    "data-renaming": renaming || undefined,
    "data-action-line": row.actionLine || undefined,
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
      aria-expanded={searching ? undefined : row.expanded}
      aria-selected={multi || selected}
      aria-current={selected ? "page" : undefined}
      aria-description={detail || undefined}
      className="sb-vrow"
      data-key={row.key}
      style={{ top: row.top, height: row.height }}
    >
      {row.compact ? (
        <div {...common} className={`sb-row sb-row-compact${sideChat ? " sb-row-side" : ""}`}>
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
        </div>
      ) : (
        <div {...common} className="sb-row">
          <span className="sb-row-line sb-row-meta">
            <ProjectTile s={s} />
            <span className="truncate" title={`${s.projectName} on ${s.deviceName}`}>
              {s.projectName}
            </span>
            {s.onCloud ? <Icon name="cloud" size={13} className="sb-device-glyph" label="On a Cloud computer" /> : null}
            <span className="sb-spacer" />
            {row.actionLine ? null : rollupToggle}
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
          {row.actionLine || s.pullRequest || (s.branch !== undefined && showBranch) ? (
            <span className={`sb-row-line sb-row-meta${s.pullRequest ? " sb-row-meta-pr" : ""}`}>
              {s.branch !== undefined && showBranch ? (
                <>
                  <Icon name="git-branch" size={11} />
                  <span className="truncate">{s.branch}</span>
                </>
              ) : null}
              <span className="sb-spacer" />
              {row.actionLine ? rollupToggle : null}
              <PullRequestBadge s={s} />
            </span>
          ) : null}
        </div>
      )}
    </div>
  );
});

function ProjectTile({ s }: { s: SessionView }) {
  const initial = s.chat.spaceId !== undefined ? projectInitial(s.projectName) : undefined;
  if (initial === undefined) return <Icon name="home" size={13} />;
  return <span className="sb-tile" data-initial={initial} aria-hidden="true" />;
}
