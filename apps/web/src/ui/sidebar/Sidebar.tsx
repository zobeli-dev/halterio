// Sidebar: project filter and nav rows, search and view options, the session list
// (pinned, sections, then by attention, device, project or as one list), the Snoozed and
// Settled shelves, the connection note and the account footer.
// specs/theme-assets.md §3.2; docs/design/sidebar-redesign.md; docs/design/inbox.md.
//
// Custom sections are made, renamed and deleted from a session's menu ("Move to section")
// and collapse per browser. Not here: drag and drop, and marking a session unread (the
// desktop has no such action either).

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type KeyboardEvent } from "react";
import { setSidebarView, useBackend, useLocalStorageState, useSidebarView, useWorkspace } from "../../app/hooks";
import { setDrawerOpen } from "../../app/layout";
import { Link, getRoute, navigate, useOpenChatId, useRoute } from "../../app/router";
import type { Backend } from "../../lib/backend/backend";
import {
  NO_ATTENTION_HOLD,
  buildSidebar,
  groupOf,
  sideChatsOf,
  singleLine,
  updateAttentionHold,
  type AttentionHold,
  type SessionView,
  type WorkspaceSnapshot,
} from "../../lib/model/view";
import { blockedSideChat, sideChatRoot } from "../../lib/model/side-chats";
import { useStore } from "../../lib/store";
import { openSurface } from "../surfaces/open";
import { Badge, Button, Dialog, Icon, TextField, toast, toastError, type IconName } from "../primitives";
import { EMPTY_SELECTION, type MenuTarget, type SidebarApi } from "./api";
import { ConnectionCard, SidebarFooter } from "./Footer";
import { ProjectFilter, SessionMenu, ViewMenu } from "./menus";
import {
  connectionNote,
  countSessions,
  layoutRows,
  mainSections,
  searchSections,
  searchTokens,
  settledSection,
  snoozedSection,
  wakeLabel,
  type LayoutOptions,
  type RowLayout,
} from "./model";
import { SessionTree } from "./SessionTree";
import { HiveSection, hiveRowId } from "../hive/HiveSection";
import { sidebarHive } from "./hive-search";
import { stressCount, stressWorkspace } from "./stress";
import "./sidebar.css";

const MAIN_TREE_ID = "sb-main-tree";
const isRecord = (v: unknown): v is Record<string, boolean> => typeof v === "object" && v !== null && !Array.isArray(v);
const isKey = (v: unknown): v is string | null => v === null || typeof v === "string";

/** Run one call per session; report the first failure, and say how many went through. */
async function each(ids: readonly string[], call: (id: string) => Promise<void>): Promise<string[]> {
  const results = await Promise.allSettled(ids.map(call));
  const failed = results.find((r) => r.status === "rejected");
  if (failed) toastError(failed.reason);
  return ids.filter((_, i) => results[i]?.status === "fulfilled");
}

// Match sidebar.css. A 44px menu target on a 29px row used to reach into its neighbour.
const coarsePointer = typeof window !== "undefined" ? window.matchMedia?.("(pointer: coarse)") : undefined;
const isCoarse = () => coarsePointer?.matches ?? false;
function observePointer(change: () => void) {
  coarsePointer?.addEventListener("change", change);
  return () => coarsePointer?.removeEventListener("change", change);
}

export function Sidebar() {
  const backend = useBackend();
  const touch = useSyncExternalStore(observePointer, isCoarse, isCoarse);
  const liveWs = useWorkspace();
  const stress = useMemo(stressCount, []);
  const ws = useMemo(() => stressWorkspace(liveWs, stress), [liveWs, stress]);
  const route = useRoute();
  const openChatId = useOpenChatId();
  const connection = useStore(backend.connection);

  // ── what the list shows: kept per browser ──
  const view = useSidebarView();
  const [collapsed, setCollapsed] = useLocalStorageState<Record<string, boolean>>("halterio.sidebar.collapsed", { snoozed: true, settled: true }, isRecord);
  const [storedProject, setStoredProject] = useLocalStorageState<string | null>("halterio.sidebar.project", null, isKey);
  const projectKey = storedProject !== null && ws.projects.some((p) => p.key === storedProject) ? storedProject : undefined;
  const [query, setQuery] = useState("");
  const tokens = useMemo(() => searchTokens(query), [query]);
  const searching = tokens.length > 0;

  // ── transient state ──
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(EMPTY_SELECTION);
  const [selection, setSelection] = useState<ReadonlySet<string>>(EMPTY_SELECTION);
  const [renamingId, setRenamingId] = useState<string | undefined>(undefined);
  const [menu, setMenu] = useState<MenuTarget | undefined>(undefined);
  const [deleting, setDeleting] = useState<readonly string[] | undefined>(undefined);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [naming, setNaming] = useState<SectionNaming | undefined>(undefined);
  const search = useRef<HTMLInputElement>(null);
  const focusBeforeMenu = useRef<HTMLElement | null>(null);

  // By attention: the open session stays in the group it was drawn in while it is open.
  const hold = useRef<AttentionHold>(NO_ATTENTION_HOLD);
  const model = useMemo(() => {
    const open = view.organize === "attention" && openChatId !== undefined ? ws.byId.get(openChatId) : undefined;
    hold.current = updateAttentionHold(hold.current, open ? { chatId: open.id, current: groupOf(open.groupIndicator) } : undefined);
    const m = buildSidebar(ws, { organize: view.organize, sort: view.sort, hold: hold.current, projectKey });
    hold.current = { ...hold.current, lastDrawn: m.drawn };
    return m;
  }, [ws, view.organize, view.sort, openChatId, projectKey]);

  // An open side chat shows under its session.
  const openParent = openChatId !== undefined ? ws.byId.get(openChatId)?.chat.parentChatId : undefined;
  useEffect(() => {
    if (openParent !== undefined) setExpanded((prev) => (prev.has(openParent) ? prev : new Set(prev).add(openParent)));
  }, [openParent]);

  // ── layouts ──
  const layoutOptions = useMemo<LayoutOptions>(
    () => ({
      compact: view.compact,
      touch,
      showBranch: view.showBranch,
      collapsed,
      expanded,
      sideChats: (id) => sideChatsOf(ws, id).filter((c) => !c.settled),
      searching: tokens,
    }),
    [view.compact, view.showBranch, touch, collapsed, expanded, ws, tokens],
  );
  const mainLayout = useMemo(
    () => layoutRows(searching ? searchSections(model, ws, tokens) : mainSections(model, ws), layoutOptions),
    [model, ws, tokens, searching, layoutOptions],
  );
  const hive = useMemo(() => sidebarHive(ws, projectKey, tokens), [ws, projectKey, tokens]);
  const hitCount = hive.matches.length + (mainLayout.matches?.length ?? 0);
  const shelfOptions = useMemo<LayoutOptions>(() => ({ ...layoutOptions, headers: false, collapsed: {}, searching: undefined }), [layoutOptions]);
  const snoozedOpen = collapsed.snoozed === false;
  const settledOpen = collapsed.settled === false;
  const snoozedLayout = useMemo(() => layoutRows(snoozedOpen ? [snoozedSection(model)] : [], shelfOptions), [model, snoozedOpen, shelfOptions]);
  const settledLayout = useMemo(() => layoutRows(settledOpen ? [settledSection(model)] : [], shelfOptions), [model, settledOpen, shelfOptions]);
  const layoutKey = `${view.organize}|${view.sort}|${view.compact}|${view.showBranch}|${projectKey ?? ""}|${tokens.join(" ")}`;

  // ── actions: one stable object, reading the latest state through a ref ──
  const state = useRef({ ws, selection, backend, collapsed });
  state.current = { ws, selection, backend, collapsed };
  const api = useMemo<SidebarApi>(() => makeApi(state, { setSelection, setRenamingId, setMenu, setDeleting, setCollapsed, setExpanded, setNaming, search, focusBeforeMenu }), [setCollapsed]);

  const closeMenu = useCallback(() => {
    setMenu(undefined);
    const el = focusBeforeMenu.current;
    focusBeforeMenu.current = null;
    // After the menu's own focus handling: back to where the keyboard was.
    requestAnimationFrame(() => {
      if (el?.isConnected && (document.activeElement === document.body || document.activeElement === null)) el.focus({ preventScroll: true });
    });
  }, []);

  const confirmDelete = () => {
    if (!deleting) return;
    setDeleteBusy(true);
    void each(deleting, (id) => backend.deleteSession(id)).then((gone) => {
      setDeleteBusy(false);
      setDeleting(undefined);
      setSelection(EMPTY_SELECTION);
      const current = getRoute();
      if (current.name === "session" && gone.includes(current.chatId)) navigate({ name: "new" }, { replace: true });
    });
  };

  // An action on the filtered list must never include a selection hidden by a new query.
  const filter = (value: string) => {
    setSelection(EMPTY_SELECTION);
    setQuery(value);
  };
  const chooseProject = (key?: string) => {
    setSelection(EMPTY_SELECTION);
    setStoredProject(key ?? null);
  };
  const onSearchKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Escape" && query !== "") {
      e.preventDefault();
      e.stopPropagation();
      filter("");
    } else if (e.key === "ArrowDown" || e.key === "Enter") {
      e.preventDefault();
      const topHiveHit = hive.matches[0];
      if (topHiveHit !== undefined) {
        // Use the row's own action. A lead, a conversation and a crew member open differently.
        const row = document.getElementById(hiveRowId(topHiveHit));
        if (e.key === "ArrowDown") row?.focus();
        else row?.click();
      } else if (e.key === "ArrowDown") {
        document.getElementById(MAIN_TREE_ID)?.focus();
      } else {
        const first = searching ? mainLayout.matches?.[0] : mainLayout.rows.find((r) => r.kind === "session")?.key;
        if (first !== undefined) api.open(first);
      }
    }
  };

  const canMutate = connection.home.status !== "none";
  const note = connectionNote(connection, ws);
  const online = ws.devices.filter((d) => d.canHost && d.presence === "online").length;
  const empty = searching
    ? "No sessions match"
    : projectKey !== undefined
      ? model.snoozed.length + model.settled.length > 0
        ? "No active sessions in this project"
        : "No sessions in this project yet"
      : model.snoozed.length + model.settled.length > 0
        ? "No active sessions"
        : "No sessions yet";
  const tree = { openChatId, selection, renamingId, now: ws.now, showBranch: view.showBranch, api, layoutKey };
  const results = ws.loaded && [hive.rows.length ? "sb-hive" : "", mainLayout.rows.length ? MAIN_TREE_ID : ""].filter(Boolean).join(" ");
  const emptyState = (
    <div className="sb-empty">
      <strong>{empty}</strong>
      {searching && <span>Try a title, project, branch or PR number.</span>}
      {projectKey !== undefined ? (
        <Button size="sm" onClick={() => { chooseProject(); search.current?.focus(); }}>
          {searching ? "Search all projects" : "Show all projects"}
        </Button>
      ) : searching ? (
        <Button size="sm" onClick={() => { filter(""); search.current?.focus(); }}>Show all sessions</Button>
      ) : null}
    </div>
  );

  return (
    <div className="sb" data-hive-only={(hive.matches.length > 0 && !mainLayout.rows.length) || undefined}>
      <nav className="sb-nav" aria-label="Main">
        {ws.projects.length > 0 ? <ProjectFilter projects={ws.projects} value={projectKey} onChange={chooseProject} /> : null}
        <NavRow to={{ name: "new" }} icon="pen-new-square" label="New session" active={route.name === "new"} />
        <NavRow to={{ name: "computers" }} icon="laptop" label="Computers" active={route.name === "computers"} count={online} countLabel={`${online} online`} />
      </nav>

      <div className="sb-search-row">
        <div className="sb-search">
          <label>
            <Icon name="magnifer" size={13} />
            <input
              ref={search}
              type="text"
              role="searchbox"
              aria-label="Search sessions"
              aria-controls={results || undefined}
              placeholder="Search sessions…"
              value={query}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => filter(e.target.value)}
              onKeyDown={onSearchKey}
            />
          </label>
          {query !== "" ? (
            <button
              type="button"
              aria-label="Clear search"
              className="sb-search-clear"
              onClick={() => {
                filter("");
                search.current?.focus();
              }}
            >
              <Icon name="close" size={11} />
            </button>
          ) : null}
        </div>
        <ViewMenu view={view} onChange={setSidebarView} />
      </div>

      {ws.loaded ? <HiveSection all={hive.all} rows={hive.rows} searching={searching} collapsed={collapsed.hive === true} onToggle={() => api.toggleSection("hive")} onOpenCrew={api.open} /> : null}

      <div className="sb-list-wrap">
        {!ws.loaded ? (
          <ListSkeleton />
        ) : (
          <SessionTree id={MAIN_TREE_ID} idPrefix="sb-m" label="Sessions" className="sb-list" layout={mainLayout} fade={12} empty={hitCount ? null : emptyState} {...tree} />
        )}
        {selection.size > 1 ? <BulkBar count={selection.size} ws={ws} selection={selection} api={api} /> : null}
        <div className="visually-hidden" role="status" aria-live="polite">
          {searching && ws.loaded ? `${hitCount} ${hitCount === 1 ? "result" : "results"} found` : ""}
        </div>
      </div>

      {ws.loaded && !searching ? (
        <>
          <Shelf id="sb-snoozed" label="Snoozed" count={model.snoozed.length} open={snoozedOpen} onToggle={() => api.toggleSection("snoozed")} layout={snoozedLayout}>
            <SessionTree id="sb-snoozed" idPrefix="sb-z" label="Snoozed sessions" className="sb-shelf-list" layout={snoozedLayout} {...tree} />
          </Shelf>
          <Shelf id="sb-settled" label="Settled" count={model.settled.length} open={settledOpen} onToggle={() => api.toggleSection("settled")} layout={settledLayout}>
            <SessionTree id="sb-settled" idPrefix="sb-s" label="Settled sessions" className="sb-shelf-list" layout={settledLayout} {...tree} />
          </Shelf>
        </>
      ) : null}

      {note ? <ConnectionCard note={note} onRetry={() => backend.reconnect()} /> : null}
      <SidebarFooter ws={ws} connection={connection} />

      <SessionMenu target={menu} ws={ws} now={ws.now} canMutate={canMutate} api={api} onClose={closeMenu} />
      <DeleteDialog ids={deleting} ws={ws} busy={deleteBusy} onCancel={() => setDeleting(undefined)} onConfirm={confirmDelete} />
      <SectionDialog naming={naming} onClose={() => setNaming(undefined)} backend={backend} />
    </div>
  );
}

// ───────────────────────────── actions ─────────────────────────────

interface Setters {
  setSelection: (s: ReadonlySet<string>) => void;
  setRenamingId: (id: string | undefined) => void;
  setMenu: (m: MenuTarget | undefined) => void;
  setDeleting: (ids: readonly string[] | undefined) => void;
  setNaming: (naming: SectionNaming | undefined) => void;
  setCollapsed: (next: (prev: Record<string, boolean>) => Record<string, boolean>) => void;
  setExpanded: (next: (prev: ReadonlySet<string>) => ReadonlySet<string>) => void;
  search: React.RefObject<HTMLInputElement | null>;
  focusBeforeMenu: React.RefObject<HTMLElement | null>;
}

function makeApi(state: React.RefObject<{ ws: WorkspaceSnapshot; selection: ReadonlySet<string>; backend: Backend; collapsed: Record<string, boolean> }>, set: Setters): SidebarApi {
  const now = () => state.current.ws.now || Date.now();
  const api: SidebarApi = {
    open(chatId) {
      // On a phone the drawer has done its job, whatever opens (the same session, a side chat).
      setDrawerOpen(false);
      // A side chat opens beside the session the list shows; a session that is in Needs you
      // only for a side chat's question opens with that side chat beside it
      // (side_chat_attention.rs `open_chat_for_attention`).
      const ws = state.current.ws;
      const root = sideChatRoot(ws, chatId);
      if (root !== undefined && openSurface("sideChat", { chatId: root, params: { chatId } })) return;
      navigate({ name: "session", chatId });
      const blocked = blockedSideChat(ws, chatId);
      if (blocked !== undefined) openSurface("sideChat", { chatId, params: { chatId: blocked } });
    },
    openAsSession(chatId) {
      setDrawerOpen(false);
      navigate({ name: "session", chatId });
    },
    settle(ids, settled) {
      const { backend } = state.current;
      set.setSelection(EMPTY_SELECTION);
      void each(ids, (id) => backend.setSettled(id, settled)).then((done) => {
        if (done.length === 0 || !settled) return;
        toast(done.length === 1 ? "Session settled" : `${countSessions(done.length)} settled`, { action: { label: "Undo", run: () => void each(done, (id) => backend.setSettled(id, false)) } });
      });
    },
    snooze(ids, until) {
      const { backend } = state.current;
      set.setSelection(EMPTY_SELECTION);
      void each(ids, (id) => backend.setSnooze(id, until)).then((done) => {
        if (done.length === 0 || until === null) return;
        const what = done.length === 1 ? "Snoozed" : `${countSessions(done.length)} snoozed`;
        toast(`${what} until ${wakeLabel(until, new Date(now()))}`, { action: { label: "Undo", run: () => void each(done, (id) => backend.setSnooze(id, null)) } });
      });
    },
    pin(chatId, pinned) {
      state.current.backend.setPinned(chatId, pinned).catch(toastError);
    },
    startRename(chatId) {
      set.setSelection(EMPTY_SELECTION);
      set.setRenamingId(chatId);
    },
    finishRename(chatId, title) {
      set.setRenamingId(undefined);
      if (title === undefined) return;
      const next = singleLine(title);
      const current = state.current.ws.byId.get(chatId);
      if (next === "" || !current || (!current.untitled && current.title === next)) return;
      state.current.backend.renameSession(chatId, next).catch(toastError);
    },
    askDelete(ids) {
      if (ids.length > 0) set.setDeleting([...ids]);
    },
    regenerateTitle(ids) {
      const { backend } = state.current;
      set.setSelection(EMPTY_SELECTION);
      toast(ids.length === 1 ? "Writing a new title…" : `Writing ${ids.length} new titles…`);
      void each(ids, (id) => backend.regenerateTitle(id));
    },
    assignSection(ids, sectionId) {
      const { backend } = state.current;
      set.setSelection(EMPTY_SELECTION);
      void each(ids, (id) => backend.changeSection({ action: "assign", sessionId: id, sectionId }));
    },
    newSection(ids) {
      set.setNaming({ mode: "create", ids: [...ids] });
    },
    renameSection(sectionId) {
      const current = state.current.ws.sections.find((x) => x.id === sectionId);
      if (current) set.setNaming({ mode: "rename", id: sectionId, name: current.name });
    },
    deleteSection(sectionId) {
      state.current.backend.changeSection({ action: "delete", id: sectionId }).catch(toastError);
    },
    moveToHive(chatId, bugChatId) {
      state.current.backend.hive.adopt(chatId, bugChatId).catch(toastError);
    },
    releaseFromCrew(chatId) {
      state.current.backend.hive.release(chatId).catch(toastError);
    },
    copy(text, what) {
      const failed = () => toast(`Couldn’t copy the ${what}. Your browser blocked the clipboard.`, { tone: "danger" });
      if (!navigator.clipboard) return failed();
      navigator.clipboard.writeText(text).then(() => toast(`Copied the ${what}`), failed);
    },
    openMenu(target) {
      set.focusBeforeMenu.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      set.setMenu(target);
    },
    toggleSection(sectionKey) {
      // A custom section starts as the other devices left it.
      const synced = sectionKey.startsWith("section:") ? state.current.ws.sections.find((s) => `section:${s.id}` === sectionKey)?.collapsed : undefined;
      set.setCollapsed((prev) => ({ ...prev, [sectionKey]: !(prev[sectionKey] ?? synced ?? false) }));
    },
    toggleSideChats(chatId) {
      set.setExpanded((prev) => {
        const next = new Set(prev);
        if (!next.delete(chatId)) next.add(chatId);
        return next;
      });
    },
    select(ids) {
      set.setSelection(ids.size === 0 ? EMPTY_SELECTION : ids);
    },
    focusSearch() {
      set.search.current?.focus();
      set.search.current?.select();
    },
    targets(chatId) {
      const { selection, ws } = state.current;
      if (selection.size > 1 && selection.has(chatId)) return [...selection].filter((id) => ws.byId.has(id));
      return [chatId];
    },
  };
  return api;
}

// ───────────────────────────── pieces ─────────────────────────────

function NavRow({ to, icon, label, active, count, countLabel }: { to: Parameters<typeof Link>[0]["to"]; icon: IconName; label: string; active: boolean; count?: number; countLabel?: string }) {
  return (
    <Link to={to} className="sb-nav-row" aria-current={active ? "page" : undefined}>
      <Icon name={icon} size={16} />
      <span className="truncate">{label}</span>
      {count ? (
        <>
          <span className="sb-spacer" />
          <span title={countLabel}>
            <Badge>{count}</Badge>
          </span>
        </>
      ) : null}
    </Link>
  );
}

function ListSkeleton() {
  return (
    <div className="sb-list sb-skeleton" aria-busy="true">
      <span className="visually-hidden" role="status">
        Loading sessions…
      </span>
      {[62, 80, 48, 71, 56, 66].map((w, i) => (
        <div key={i} className="sb-skeleton-row" aria-hidden="true">
          <span style={{ width: "34%" }} />
          <span style={{ width: `${w}%` }} />
        </div>
      ))}
    </div>
  );
}

interface ShelfProps {
  id: string;
  label: string;
  count: number;
  open: boolean;
  onToggle: () => void;
  layout: RowLayout;
  children: React.ReactNode;
}

/** A shelf docked under the list: Snoozed, Settled. Closed by default; its rows scroll on their own. */
function Shelf({ id, label, count, open, onToggle, layout, children }: ShelfProps) {
  if (count === 0) return null;
  return (
    <section className="sb-shelf" data-open={open || undefined} style={{ "--sb-shelf-h": `${layout.height}px` } as CSSProperties}>
      <button type="button" className="sb-shelf-header" aria-expanded={open} aria-controls={open ? id : undefined} onClick={onToggle}>
        <span>{label}</span>
        <span className="sb-shelf-count">{count}</span>
        <span className="sb-shelf-rule" />
        <Icon name="alt-arrow-down" size={12} className="sb-chevron" />
      </button>
      {open ? children : null}
    </section>
  );
}

function BulkBar({ count, ws, selection, api }: { count: number; ws: WorkspaceSnapshot; selection: ReadonlySet<string>; api: SidebarApi }) {
  const ids = [...selection].filter((id) => ws.byId.has(id));
  const allSettled = ids.every((id) => ws.byId.get(id)?.settled);
  return (
    <div className="sb-bulk frost-popover" role="toolbar" aria-label="Selected sessions">
      <span className="sb-bulk-count">{count} selected</span>
      <span className="sb-spacer" />
      <button type="button" className="sb-bulk-btn" onClick={() => api.settle(ids, !allSettled)}>
        <Icon name={allSettled ? "archive-up-minimalistic" : "check"} size={12} />
        {allSettled ? "Reopen" : "Settle"}
      </button>
      <button
        type="button"
        className="sb-bulk-icon"
        aria-label="More actions"
        aria-haspopup="menu"
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          api.openMenu({ ids, x: r.left, y: r.top - 4 });
        }}
      >
        <Icon name="more-horizontal" size={14} />
      </button>
      <button type="button" className="sb-bulk-icon" aria-label="Clear selection" onClick={() => api.select(EMPTY_SELECTION)}>
        <Icon name="close" size={12} />
      </button>
    </div>
  );
}

type SectionNaming = { mode: "create"; ids: string[] } | { mode: "rename"; id: string; name: string };

/** Name a new section (and move the sessions into it), or rename one. shell/sidebar_sections.rs. */
function SectionDialog({ naming, onClose, backend }: { naming: SectionNaming | undefined; onClose: () => void; backend: Backend }) {
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    setName(naming?.mode === "rename" ? naming.name : "");
    setBusy(false);
  }, [naming]);
  const trimmed = singleLine(name);
  const save = () => {
    if (!naming || trimmed === "" || busy) return;
    setBusy(true);
    const done =
      naming.mode === "rename"
        ? backend.changeSection({ action: "rename", id: naming.id, name: trimmed })
        : (async () => {
            const id = crypto.randomUUID();
            await backend.changeSection({ action: "create", id, name: trimmed });
            await each(naming.ids, (sessionId) => backend.changeSection({ action: "assign", sessionId, sectionId: id }));
          })();
    done.then(onClose, (e: unknown) => {
      setBusy(false);
      toastError(e);
    });
  };
  return (
    <Dialog
      open={naming !== undefined}
      onClose={onClose}
      title={naming?.mode === "rename" ? "Edit section" : "New section"}
      actions={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={trimmed === "" || busy} onClick={save}>
            {naming?.mode === "rename" ? "Save" : "Create"}
          </Button>
        </>
      }
    >
      <TextField
        label="Section name"
        value={name}
        maxLength={60}
        autoComplete="off"
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            save();
          }
        }}
      />
    </Dialog>
  );
}

function DeleteDialog({ ids, ws, busy, onCancel, onConfirm }: { ids: readonly string[] | undefined; ws: WorkspaceSnapshot; busy: boolean; onCancel: () => void; onConfirm: () => void }) {
  const sessions = (ids ?? []).flatMap((id) => ws.byId.get(id) ?? []);
  const one: SessionView | undefined = sessions.length === 1 ? sessions[0] : undefined;
  const cloud = sessions.filter((s) => s.onCloud).length;
  // shell.rs:11679-11700. A Cloud session's machine goes with it.
  const body = one
    ? one.onCloud
      ? `“${singleLine(one.title)}” and its Cloud machine will be permanently deleted, with anything not pushed from it. This can’t be undone.`
      : `“${singleLine(one.title)}” will be permanently deleted. This can’t be undone.`
    : cloud > 0
      ? `${countSessions(sessions.length)} will be permanently deleted, along with the Cloud machines of ${cloud === sessions.length ? "all of them" : cloud} and anything not pushed from those. This can’t be undone.`
      : `${countSessions(sessions.length)} will be permanently deleted. This can’t be undone.`;
  return (
    <Dialog
      open={ids !== undefined && sessions.length > 0}
      onClose={onCancel}
      title={one ? "Delete session?" : `Delete ${countSessions(sessions.length)}?`}
      actions={
        <>
          <Button onClick={onCancel}>Cancel</Button>
          <Button variant="danger" disabled={busy} onClick={onConfirm}>
            Delete
          </Button>
        </>
      }
    >
      {body}
    </Dialog>
  );
}
