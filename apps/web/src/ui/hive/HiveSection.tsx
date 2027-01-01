// The Hive section at the top of the sidebar (docs/design/hive.md §4): each bug with its
// face, name, age and one line, up to four of its crew under it, then "N more". Always
// there, so the first bug has a place to be made from. A port of crates/ui/src/shell/hive.rs
// (`render_hive_section`, `render_bug_row`, `render_crew_row`, `render_crew_more`).
//
// "Hive" opens the page with all of them (H21, page/HivePage.tsx); the chevron folds the section.
// The header's `+` makes a bug ("New bug…", or "Add this session" while the open session
// could join). Right-click a bug, or its ⋯, for Overview, Edit…, pull request news, Pause and
// Take out of the Hive; right-click the header, or its ⋯, for "Pause the Hive" (H11). A crew
// row has the Overview's crew menu (crewMenu.ts).

import { useRef, useState, type MouseEvent } from "react";
import { NEW_CONVERSATION, crewWord, pullRequestNewsOn, type HiveBug } from "../../lib/model/hive";
import type { Backend } from "../../lib/backend/backend";
import { useBackend, useWorkspace } from "../../app/hooks";
import { usePaneDocks, setDrawerOpen } from "../../app/layout";
import { href, navigate, useOpenChatId, useRoute } from "../../app/router";
import { Icon, Menu, toast, toastError, type MenuItem } from "../primitives";
import { tidyLabel } from "../../lib/model/hive-tidy";
import { LOOK_AROUND_LABEL, hasLookAround } from "../../lib/model/hive-schedule";
import { openSurface } from "../surfaces/open";
import { FacePlate } from "./Face";
import { crewMenuItems, threadMenuItems } from "./crewMenu";
import { CAP } from "../../lib/model/types";
import { bugName, hiveCandidate, type BugRow, type CrewRow, type ThreadRow, keepsTemplates } from "./logic";
import { firstOpen, openBugDialog, openTemplateDialog } from "./store";
import "./hive.css";

/** The Overview's surface id (src/ui/surfaces/overview). */
export const OVERVIEW_SURFACE = "hiveOverview";

/**
 * Open a bug's session; the first time in this browser its Overview opens beside it
 * (`open_hive_overview_after_switch`). Only where the pane docks beside the conversation:
 * on a phone or tablet it would cover the conversation, and the Overview is in the bug's menu.
 */
export function openBug(chatId: string, paneDocks: boolean): void {
  setDrawerOpen(false);
  navigate({ name: "session", chatId });
  if (paneDocks && firstOpen(chatId)) openSurface(OVERVIEW_SURFACE, { chatId });
}

/** The bug menu's switch for pull request news (H4): what clicking it does (shell/hive.rs `pull_request_news_label`). */
export const pullRequestNewsLabel = (on: boolean): string => (on ? "Turn off pull request news" : "Turn on pull request news");
/** The bug menu's pause switch (paused.rs `pause_label`). */
export const pauseLabel = (paused: boolean): string => (paused ? "Resume" : "Pause");
/** The section menu's one item: "Pause the Hive" while any listed bug runs (paused.rs `pause_hive_label`). */
export const pauseHiveLabel = (anyRunning: boolean): string => (anyRunning ? "Pause the Hive" : "Resume the Hive");

/** The bug's menu, as the desktop's right-click menu: Overview, Edit…, pull request news, Pause, Take out of the Hive. */
/**
 * Whether the bug menu offers "Look around on weekday mornings…" (look_around.rs
 * `look_around_for`): its timers are known (its Overview read them) and none looks around yet,
 * and its session has a project.
 */
function lookAround(chatId: string, backend: Backend): boolean {
  const timers = backend.hive.timers(chatId).get().data;
  const view = backend.workspace.get().byId.get(chatId);
  return timers !== undefined && view?.chat.spaceId !== undefined && !hasLookAround(timers, chatId);
}

/** Whether "New conversation" is offered: the bug's host keeps conversations (threads.rs `can_start`; the browser has no engine of its own to ask). */
function canStartConversation(chatId: string, backend: Backend): boolean {
  const ws = backend.workspace.get();
  const host = ws.byId.get(chatId)?.deviceId;
  return host !== undefined && (ws.deviceById.get(host)?.device.capabilities.includes(CAP.hiveThreads) ?? false);
}

export function bugMenuItems(chatId: string, backend: Backend, bug?: Pick<HiveBug, "pullRequestNews" | "paused" | "tidyNotes">): MenuItem[] {
  const news = pullRequestNewsOn(bug);
  const paused = bug?.paused === true;
  const tidy = bug?.tidyNotes === true;
  return [
    {
      id: "bug-overview",
      label: "Overview",
      icon: "widget",
      onSelect: () => {
        setDrawerOpen(false);
        openSurface(OVERVIEW_SURFACE, { chatId });
      },
    },
    // H13: where its host keeps conversations.
    ...(canStartConversation(chatId, backend)
      ? [
          {
            id: "bug-conversation",
            label: NEW_CONVERSATION,
            icon: "chat-round-line" as const,
            onSelect: () =>
              void backend.hive.newConversation(chatId).then((id) => {
                setDrawerOpen(false);
                navigate({ name: "session", chatId: id });
              }, toastError),
          },
        ]
      : []),
    { id: "bug-edit", label: "Edit…", icon: "pen", onSelect: () => openBugDialog({ kind: "edit", chatId }) },
    { id: "bug-news", label: pullRequestNewsLabel(news), icon: "pull-request", onSelect: () => void backend.hive.setPullRequestNews(chatId, !news).catch(toastError) },
    { id: "bug-pause", label: pauseLabel(paused), icon: paused ? "restart" : "clock-circle", onSelect: () => void backend.hive.setPaused(chatId, !paused).catch(toastError) },
    // H14: both off by default, per bug.
    { id: "bug-tidy", label: tidyLabel(tidy), icon: "checklist", onSelect: () => void backend.hive.setTidyNotes(chatId, !tidy).catch(toastError) },
    ...(lookAround(chatId, backend)
      ? [
          {
            id: "bug-look-around",
            label: LOOK_AROUND_LABEL,
            icon: "magnifer" as const,
            onSelect: () =>
              void backend.hive.addLookAround(chatId).then(() => {
                const view = backend.workspace.get().byId.get(chatId);
                toast(`${view ? bugName(view) : "It"} will look around on weekday mornings`);
              }, toastError),
          },
        ]
      : []),
    ...(keepsTemplates(backend.workspace.get(), backend.connection.get().home.deviceId) ? [{ id: "bug-template", label: "Save as template…", icon: "document" as const, onSelect: () => openTemplateDialog(chatId) }] : []),
    { type: "separator" },
    {
      id: "bug-remove",
      label: "Take out of the Hive",
      icon: "close-circle",
      onSelect: () => void backend.hive.remove(chatId).catch(toastError),
    },
  ];
}

export const hiveRowId = (chatId: string) => `sb-hive-row-${chatId}`;

export interface HiveSectionProps {
  /** All bugs in the current project scope, and those shown by search. */
  all: readonly BugRow[];
  rows: readonly BugRow[];
  searching: boolean;
  collapsed: boolean;
  onToggle: () => void;
  /** Open a crew session: beside its bug, as the sidebar opens side chats. */
  onOpenCrew: (chatId: string) => void;
}

type MenuAt = { x: number; y: number; items: MenuItem[]; label: string };

export function HiveSection({ all, rows, searching, collapsed, onToggle, onOpenCrew }: HiveSectionProps) {
  const backend = useBackend();
  const ws = useWorkspace();
  const openChatId = useOpenChatId();
  const onPage = useRoute().name === "hive";
  const paneDocks = usePaneDocks();
  const [menu, setMenu] = useState<MenuAt | undefined>(undefined);
  const anchor = useRef<HTMLSpanElement>(null);

  if (searching && rows.length === 0) return null;
  const open = !collapsed || searching;

  const candidate = hiveCandidate(ws, openChatId);
  const add = (e: MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    if (candidate === undefined) {
      openBugDialog({ kind: "new" });
      return;
    }
    const r = e.currentTarget.getBoundingClientRect();
    setMenu({
      x: r.left,
      y: r.bottom + 4,
      label: "Add to the Hive",
      items: [
        { label: "New bug…", icon: "plus", onSelect: () => openBugDialog({ kind: "new" }) },
        { label: "Add this session", icon: "add-circle", onSelect: () => openBugDialog({ kind: "adopt", chatId: candidate }) },
      ],
    });
  };
  const bugMenu = (chatId: string, x: number, y: number) =>
    setMenu({ x, y, label: "Bug actions", items: bugMenuItems(chatId, backend, ws.hive.find((b) => b.sessionId === chatId)) });
  const crewMenu = (bugId: string, row: CrewRow, x: number, y: number) => setMenu({ x, y, label: "Crew actions", items: crewMenuItems(bugId, row.chatId, row.status, backend) });
  // H11: every bug the section lists (under the project filter), paused or resumed in turn.
  const anyRunning = all.some((r) => ws.hive.find((b) => b.sessionId === r.chatId)?.paused !== true);
  const sectionMenu = (x: number, y: number) =>
    setMenu({
      x,
      y,
      label: "Hive actions",
      items: [
        {
          id: "hive-pause-all",
          label: pauseHiveLabel(anyRunning),
          icon: anyRunning ? "clock-circle" : "restart",
          onSelect: () =>
            void backend.hive.pauseAll(
              all.map((r) => r.chatId),
              anyRunning,
            ).catch(toastError),
        },
      ],
    });

  return (
    <section id="sb-hive" className="hive" aria-label="Hive">
      <div
        className="hive-header"
        data-has-rows={rows.length > 0 || undefined}
        onContextMenu={(e) => {
          if (all.length === 0) return;
          e.preventDefault();
          sectionMenu(e.clientX, e.clientY);
        }}
      >
        <button
          type="button"
          className="hive-toggle"
          aria-current={onPage ? "page" : undefined}
          title="Open the Hive page"
          onClick={() => {
            setDrawerOpen(false);
            navigate({ name: "hive" });
          }}
        >
          <span>Hive</span>
          {!open && rows.length > 0 ? <span className="sb-shelf-count">{rows.length}</span> : null}
        </button>
        <span className="sb-spacer" />
        {all.length > 0 ? (
          <button
            type="button"
            className="hive-header-more"
            aria-label="Hive actions"
            title="Hive actions"
            aria-haspopup="menu"
            onClick={(e) => {
              e.stopPropagation();
              e.currentTarget.focus({ preventScroll: true });
              const r = e.currentTarget.getBoundingClientRect();
              sectionMenu(r.left, r.bottom + 4);
            }}
          >
            <Icon name="more-horizontal" size={12} />
          </button>
        ) : null}
        <button type="button" className="hive-add" aria-label="New bug in the Hive" title="New bug in the Hive" onClick={add}>
          <Icon name="plus" size={14} />
        </button>
        {!searching && rows.length > 0 ? (
          <button type="button" className="hive-chevron" aria-label={open ? "Fold the Hive" : "Unfold the Hive"} aria-expanded={open} onClick={onToggle}>
            <Icon name="alt-arrow-down" size={12} className="sb-chevron" />
          </button>
        ) : null}
      </div>
      {open && rows.length > 0 ? (
        <ul className="hive-list" role="list">
          {rows.map((row) => (
            <li key={row.chatId} className="hive-item">
              <BugRowView row={row} selected={row.chatId === openChatId} onOpen={() => openBug(row.chatId, paneDocks)} onMenu={bugMenu} />
              {row.threads.map((t) => (
                <ThreadRowView
                  key={t.chatId}
                  row={t}
                  bugName={row.name}
                  selected={t.chatId === openChatId}
                  onOpen={() => {
                    setDrawerOpen(false);
                    navigate({ name: "session", chatId: t.chatId });
                  }}
                  onMenu={(x, y) => setMenu({ x, y, label: "Conversation actions", items: threadMenuItems(t.chatId, t.status, backend) })}
                />
              ))}
              {row.crew.map((c) => (
                <CrewRowView key={c.chatId} row={c} selected={c.chatId === openChatId} onOpen={() => onOpenCrew(c.chatId)} onMenu={(x, y) => crewMenu(row.chatId, c, x, y)} />
              ))}
              {row.more > 0 ? (
                <button type="button" className="hive-crew hive-more" onClick={() => openBug(row.chatId, paneDocks)}>
                  {row.more} more
                </button>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
      <span ref={anchor} className="sb-menu-anchor" style={menu ? { left: menu.x, top: menu.y } : undefined} aria-hidden="true" />
      <Menu open={menu !== undefined} onClose={() => setMenu(undefined)} anchor={anchor} placement="bottom-start" offset={0} width={216} ariaLabel={menu?.label ?? "Hive"} items={menu?.items ?? []} />
    </section>
  );
}

function BugRowView({ row, selected, onOpen, onMenu }: { row: BugRow; selected: boolean; onOpen: () => void; onMenu: (chatId: string, x: number, y: number) => void }) {
  const line = row.line;
  return (
    <div className="hive-bug" data-selected={selected || undefined}>
      <a
        id={hiveRowId(row.chatId)}
        className="hive-bug-link"
        href={href({ name: "session", chatId: row.chatId })}
        aria-current={selected ? "page" : undefined}
        data-testid={`hive-bug-${row.chatId}`}
        onClick={(e) => {
          if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
          e.preventDefault();
          onOpen();
        }}
        onKeyDown={(e) => {
          if (e.key === " ") {
            e.preventDefault();
            onOpen();
          } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
            e.preventDefault();
            const r = e.currentTarget.getBoundingClientRect();
            onMenu(row.chatId, r.left + 24, r.bottom);
          }
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          onMenu(row.chatId, e.clientX, e.clientY);
        }}
      >
        <FacePlate species={row.species} hue={row.hue} side={36} pitch={3} status={row.status} />
        <span className="hive-bug-text">
          <span className="hive-bug-top">
            <span className="hive-bug-name truncate">{row.name}</span>
            <span className="hive-bug-age">{row.age}</span>
          </span>
          <span className="hive-bug-line" title={row.tooltip} data-away={row.tooltip !== undefined || undefined}>
            {line.attention !== undefined ? <span className="hive-attention">{line.attention}</span> : null}
            {line.attention !== undefined && line.quiet !== undefined ? <span aria-hidden="true">·</span> : null}
            {line.quiet !== undefined ? <span className="hive-quiet truncate">{line.quiet}</span> : null}
          </span>
        </span>
      </a>
      <button
        type="button"
        className="sb-more hive-bug-more"
        aria-label={`More actions for ${row.name}`}
        aria-haspopup="menu"
        onClick={(e) => {
          e.currentTarget.focus({ preventScroll: true });
          const r = e.currentTarget.getBoundingClientRect();
          onMenu(row.chatId, r.left, r.bottom + 4);
        }}
      >
        <Icon name="more-horizontal" size={12} />
      </button>
    </div>
  );
}

const STATUS_CLASS: Record<CrewRow["status"], string> = { working: "running", awaitingInput: "needs-you", errored: "failed", completed: "done", idle: "idle" };

/** One of a bug's other conversations under it (H13, threads.rs `render_thread_row`): a chat glyph, its title, its word or age. */
function ThreadRowView({ row, bugName, selected, onOpen, onMenu }: { row: ThreadRow; bugName: string; selected: boolean; onOpen: () => void; onMenu: (x: number, y: number) => void }) {
  const word = crewWord(row.status);
  return (
    <button
      type="button"
      className={`hive-crew hive-thread sb-status-${STATUS_CLASS[row.status]}`}
      id={hiveRowId(row.chatId)}
      data-selected={selected || undefined}
      data-testid={`hive-thread-${row.chatId}`}
      title={`A conversation with ${bugName}`}
      onClick={onOpen}
      onContextMenu={(e) => {
        e.preventDefault();
        onMenu(e.clientX, e.clientY);
      }}
      onKeyDown={(e) => {
        if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
          e.preventDefault();
          const r = e.currentTarget.getBoundingClientRect();
          onMenu(r.left + 24, r.bottom);
        }
      }}
    >
      <Icon name="chat-round-line" size={12} className="hive-thread-glyph" />
      <span className="hive-crew-title truncate">{row.title}</span>
      {word !== undefined ? <span className="hive-crew-word">{word}</span> : <span className="hive-crew-age">{row.age}</span>}
    </button>
  );
}

function CrewRowView({ row, selected, onOpen, onMenu }: { row: CrewRow; selected: boolean; onOpen: () => void; onMenu: (x: number, y: number) => void }) {
  const word = crewWord(row.status);
  return (
    <button
      type="button"
      className={`hive-crew sb-status-${STATUS_CLASS[row.status]}`}
      id={hiveRowId(row.chatId)}
      data-selected={selected || undefined}
      data-testid={`hive-crew-${row.chatId}`}
      onClick={onOpen}
      onContextMenu={(e) => {
        e.preventDefault();
        onMenu(e.clientX, e.clientY);
      }}
      onKeyDown={(e) => {
        if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
          e.preventDefault();
          const r = e.currentTarget.getBoundingClientRect();
          onMenu(r.left + 24, r.bottom);
        }
      }}
    >
      <span className="sb-dot" aria-hidden="true" />
      <span className="hive-crew-title truncate">{row.title}</span>
      {word !== undefined ? <span className="hive-crew-word">{word}</span> : <span className="hive-crew-age">{row.age}</span>}
    </button>
  );
}
