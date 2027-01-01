// One keyboard-navigable, windowed tree of section headers, sessions and side chats. The
// main list and each shelf are one of these. Focus stays on the tree; the cursor row is
// named with aria-activedescendant, so rows can come and go while scrolling.

import { useCallback, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import type { SidebarApi } from "./api";
import { isMoveKey, moveCursor, rangeBetween, sideIntent, typeAhead, type HeaderRow, type Row, type RowLayout, type SessionRow } from "./model";
import { HeaderRowView, SessionRowView, rowDomId } from "./Rows";
import { VirtualList, type VirtualListHandle } from "./VirtualList";

/** How long after a session opens the list keeps it in view while it moves. */
const FOLLOW_OPENED_MS = 5000;

/** Typed characters join one type-ahead word until this long passes. */
const TYPE_AHEAD_MS = 600;

export interface SessionTreeProps {
  layout: RowLayout;
  layoutKey: string;
  /** Accessible name: "Sessions", "Snoozed sessions", "Settled sessions". */
  label: string;
  /** Unique per tree: prefixes row ids. */
  idPrefix: string;
  className?: string;
  openChatId: string | undefined;
  selection: ReadonlySet<string>;
  renamingId: string | undefined;
  now: number;
  showBranch: boolean;
  api: SidebarApi;
  fade?: number;
  /** Shown instead of rows when there are none. */
  empty?: ReactNode;
  id?: string;
}

export function SessionTree({ layout, layoutKey, label, idPrefix, className, openChatId, selection, renamingId, now, showBranch, api, fade, empty, id }: SessionTreeProps) {
  const list = useRef<VirtualListHandle>(null);
  const [cursorState, setCursor] = useState<string | undefined>(undefined);
  // Where a shift range starts: the last row acted on without shift.
  const anchor = useRef<string | undefined>(undefined);
  const typed = useRef({ text: "", at: 0 });
  const layoutRef = useRef(layout);
  layoutRef.current = layout;

  const cursor = cursorState !== undefined && layout.indexByKey.has(cursorState) ? cursorState : openChatId !== undefined && layout.indexByKey.has(openChatId) ? openChatId : undefined;

  // Follow the open session outside search. During a search the query controls the list.
  const openListed = openChatId !== undefined && layout.indexByKey.has(openChatId);
  const following = openListed && !layout.matches;
  const openedAt = useRef(0);
  useEffect(() => {
    openedAt.current = Date.now();
    if (openChatId === undefined || !following) return;
    setCursor(openChatId);
    anchor.current = openChatId;
    list.current?.ensureVisible(openChatId);
  }, [openChatId, following]);
  // A session that was just opened often moves right after (a new one first lands where its
  // missing timestamps sort it, then jumps to the top): follow it for a moment. Later moves
  // leave the list where the person put it.
  const openIndex = openChatId !== undefined ? layout.indexByKey.get(openChatId) : undefined;
  useEffect(() => {
    if (openChatId === undefined || openIndex === undefined || !following) return;
    if (Date.now() - openedAt.current > FOLLOW_OPENED_MS) return;
    list.current?.ensureVisible(openChatId);
  }, [openChatId, openIndex, following]);

  const moveTo = useCallback((key: string | undefined) => {
    if (key === undefined) return;
    setCursor(key);
    list.current?.ensureVisible(key);
  }, []);

  const rowAt = (key: string | undefined): Row | undefined => {
    const i = key !== undefined ? layout.indexByKey.get(key) : undefined;
    return i === undefined ? undefined : layout.rows[i];
  };

  const onRowClick = useCallback(
    (row: SessionRow, e: MouseEvent) => {
      if (e.button !== 0) return;
      e.preventDefault();
      list.current?.focus();
      setCursor(row.key);
      const id = row.session.id;
      if (e.shiftKey) {
        const from = anchor.current !== undefined && layoutRef.current.indexByKey.has(anchor.current) ? anchor.current : row.key;
        api.select(new Set(rangeBetween(layoutRef.current, from, row.key)));
        return;
      }
      anchor.current = row.key;
      if (e.metaKey || e.ctrlKey) {
        api.select(toggled(selectionRef.current, id, openRef.current));
        return;
      }
      api.select(new Set());
      api.open(id);
    },
    [api],
  );
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const openRef = useRef(openChatId);
  openRef.current = openListed && (!layout.matches || layout.matches.includes(openChatId)) ? openChatId : undefined;

  const onToggle = useCallback(
    (row: HeaderRow) => {
      list.current?.focus();
      setCursor(row.key);
      api.toggleSection(row.sectionKey);
    },
    [api],
  );

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    const row = rowAt(cursor);
    const session = row?.kind === "session" ? row.session : undefined;
    const done = () => {
      e.preventDefault();
      e.stopPropagation();
    };

    if (isMoveKey(e.key)) {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const next = moveCursor(layout, cursor, e.key);
      done();
      if (next === undefined) return;
      if (e.shiftKey) {
        const from = anchor.current !== undefined && layout.indexByKey.has(anchor.current) ? anchor.current : (cursor ?? next);
        anchor.current = from;
        api.select(new Set(rangeBetween(layout, from, next)));
      } else {
        anchor.current = next;
      }
      moveTo(next);
      return;
    }
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const intent = sideIntent(layout, cursor, e.key);
      done();
      if (intent?.type === "toggleSection") api.toggleSection(intent.sectionKey);
      else if (intent?.type === "toggleSideChats") api.toggleSideChats(intent.chatId);
      else if (intent?.type === "move") moveTo(intent.key);
      return;
    }
    if (e.key === "Escape") {
      if (selection.size === 0) return;
      done();
      api.select(new Set());
      return;
    }
    if ((e.key === "a" || e.key === "A") && (e.metaKey || e.ctrlKey)) {
      done();
      const matches = layout.matches && new Set(layout.matches);
      api.select(new Set(layout.rows.flatMap((r) => (r.kind === "session" && r.level === 2 && (!matches || matches.has(r.key)) ? [r.session.id] : []))));
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === "/") {
      done();
      api.focusSearch();
      return;
    }
    if (!row) return;
    if (e.key === "Enter") {
      done();
      if (row.kind === "header") {
        if (!layout.matches) api.toggleSection(row.sectionKey);
      } else {
        api.select(new Set());
        api.open(row.session.id);
      }
      return;
    }
    if (e.key === " " && typed.current.text === "") {
      done();
      if (row.kind === "header") {
        if (!layout.matches) api.toggleSection(row.sectionKey);
      } else {
        anchor.current = row.key;
        api.select(toggled(selection, row.session.id, openRef.current));
      }
      return;
    }
    if (session && e.key === "F2") {
      done();
      api.startRename(session.id);
      return;
    }
    if (session && (e.key === "Delete" || e.key === "Backspace")) {
      done();
      api.askDelete(api.targets(session.id));
      return;
    }
    if (session && (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey))) {
      done();
      const el = document.getElementById(rowDomId(idPrefix, row.key));
      const r = el?.getBoundingClientRect();
      if (r) api.openMenu({ ids: api.targets(session.id), x: r.left + 24, y: r.top + Math.min(r.height, 28) });
      return;
    }
    if (e.key.length === 1) {
      const t = e.timeStamp;
      const text = t - typed.current.at > TYPE_AHEAD_MS ? e.key : typed.current.text + e.key;
      typed.current = { text, at: t };
      const next = typeAhead(layout, cursor, text);
      done();
      if (next !== undefined) {
        anchor.current = next;
        moveTo(next);
      }
    }
  };

  // Tabbing in with nothing under the cursor starts at the first session.
  const onFocus = (e: FocusEvent<HTMLDivElement>) => {
    typed.current = { text: "", at: 0 };
    if (e.target !== e.currentTarget) return;
    const firstHit = layout.matches?.[0];
    // Keep the cursor when returning from a row's menu or inline rename.
    const fromSearch = e.relatedTarget instanceof HTMLInputElement && e.relatedTarget.getAttribute("role") === "searchbox";
    if (firstHit !== undefined && (cursor === undefined || fromSearch)) {
      anchor.current = firstHit;
      moveTo(firstHit);
      return;
    }
    if (cursor !== undefined) return;
    const first = layout.rows.find((r) => r.kind === "session") ?? layout.rows[0];
    if (first) setCursor(first.key);
  };

  // A press on a row keeps the keyboard on the tree, not on the row's link (which may
  // scroll out of the window and take the focus with it).
  const onMouseDown = (e: MouseEvent<HTMLDivElement>) => {
    if (e.target instanceof HTMLInputElement || !(e.target instanceof Element) || !e.target.closest(".sb-vrow")) return;
    e.preventDefault();
    list.current?.focus();
  };

  const renderRow = (row: Row) =>
    row.kind === "header" ? (
      <HeaderRowView key={row.key} row={row} idPrefix={idPrefix} cursor={row.key === cursor} onToggle={layout.matches ? undefined : onToggle} />
    ) : (
      <SessionRowView
        key={row.key}
        row={row}
        idPrefix={idPrefix}
        selected={row.session.id === openChatId}
        multi={selection.has(row.session.id)}
        cursor={row.key === cursor}
        renaming={row.session.id === renamingId}
        now={now}
        showBranch={showBranch}
        searching={layout.matches !== undefined}
        api={api}
        onRowClick={onRowClick}
      />
    );

  if (layout.rows.length === 0 && empty !== undefined) return <div className={className}>{empty}</div>;
  return (
    <VirtualList
      ref={list}
      id={id}
      layout={layout}
      layoutKey={layoutKey}
      renderRow={renderRow}
      fade={fade}
      className={`sb-tree${className ? ` ${className}` : ""}`}
      role="tree"
      tabIndex={0}
      aria-label={label}
      aria-multiselectable="true"
      aria-keyshortcuts="Shift+F10 F2"
      aria-activedescendant={cursor !== undefined ? rowDomId(idPrefix, cursor) : undefined}
      onKeyDown={onKeyDown}
      onFocus={onFocus}
      onMouseDown={onMouseDown}
    />
  );
}

/**
 * Cmd/Ctrl-click: add or remove one session. The first such click also takes the open
 * session along, so "open one, cmd-click another" selects both.
 */
function toggled(selection: ReadonlySet<string>, id: string, openChatId: string | undefined): Set<string> {
  const next = new Set(selection);
  if (next.size === 0 && openChatId !== undefined && openChatId !== id) next.add(openChatId);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}
