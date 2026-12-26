// The explorer tab: the session's checkout as a tree, loaded a folder at a time, with Git
// marks, and a name search (the engine's `SearchWorkspaceFiles`, the desktop's "Search
// files"). Opening a file opens its own tab. The desktop's files/mod.rs and tree.rs.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useBackend } from "../../../app/hooks";
import { userError } from "../../../lib/backend/backend";
import { FILES_ACTION, type FileEntry, type FilesTarget } from "../../../lib/backend/apis/files";
import { useStore } from "../../../lib/store";
import { Button, Icon, IconButton, Menu, Spinner } from "../../primitives";
import { openSurface } from "../open";
import { useViewport } from "./CodeView";
import { copyText } from "./clipboard";
import { entryIcon } from "./icons";
import { ancestors, baseName, parentPath } from "./paths";
import { quickOpen, SEARCH_LIMIT, searchKey, useFileSearch, type SearchState } from "./search";
import { flatten, GIT_LETTER, GIT_WORD, gitMarks, mergePage, rowMenuItems, type DirState, type GitMark, type Row } from "./tree";

const ROW = 24;
const OVERSCAN = 12;

/** What the explorer keeps while its tab is away (page memory only). */
interface Memory {
  expanded: Set<string>;
  selected?: string;
  scrollTop: number;
}
const memory = new Map<string, Memory>();

function remember(key: string): Memory {
  let m = memory.get(key);
  if (!m) {
    m = { expanded: new Set(), scrollTop: 0 };
    memory.set(key, m);
  }
  return m;
}

export interface ExplorerProps {
  target: FilesTarget;
  paneKey: string;
  tabKey: string;
  /** Show Git-ignored files too (the eye). */
  showAll: boolean;
  setShowAll(on: boolean): void;
  /** A path to show in the tree once (Reveal in Files); cleared after. */
  reveal?: string;
  onRevealed(): void;
  active: boolean;
  /** The session's folder on its computer, for Copy path. */
  cwd?: string;
}

/** A row's menu (right-click, the context-menu key, Shift+F10): where it opens and for what. */
interface RowMenu {
  path: string;
  kind: FileEntry["kind"];
  x: number;
  y: number;
}

export function Explorer({ target, paneKey, tabKey, showAll, setShowAll, reveal, onRevealed, active, cwd }: ExplorerProps) {
  const api = useBackend().files;
  const mem = remember(`${paneKey}\n${tabKey}`);
  const [dirs, setDirs] = useState<ReadonlyMap<string, DirState>>(new Map());
  const [expanded, setExpandedState] = useState<ReadonlySet<string>>(() => new Set(mem.expanded));
  const [selected, setSelected] = useState<string | undefined>(mem.selected);
  const [query, setQuery] = useState("");
  const [menu, setMenu] = useState<RowMenu | undefined>(undefined);
  const menuAnchor = useRef<HTMLSpanElement>(null);
  const generation = useRef(0);
  const dirsRef = useRef(dirs);
  dirsRef.current = dirs;

  const setExpanded = useCallback(
    (fn: (prev: ReadonlySet<string>) => ReadonlySet<string>) =>
      setExpandedState((prev) => {
        const next = fn(prev);
        mem.expanded = new Set(next);
        return next;
      }),
    [mem],
  );
  const select = useCallback(
    (path: string | undefined) => {
      mem.selected = path;
      setSelected(path);
    },
    [mem],
  );

  // ── loading ──

  /** Load a folder (or its next page). Resolves to its entries once loaded; undefined when it failed or was superseded. */
  const loadDir = useCallback(
    async (directory: string, cursor?: string): Promise<{ entries: readonly FileEntry[]; truncated: boolean } | undefined> => {
      const gen = generation.current;
      setDirs((prev) => {
        const old = prev.get(directory);
        const next = new Map(prev);
        next.set(directory, cursor !== undefined && old ? { ...old, more: true } : { status: "loading", entries: old?.entries ?? [], truncated: false });
        return next;
      });
      try {
        const page = await api.list(target, directory, { includeIgnored: showAll, cursor });
        if (gen !== generation.current) return undefined;
        setDirs((prev) => {
          const old = prev.get(directory);
          const next = new Map(prev);
          const entries = cursor !== undefined && old ? mergePage(old.entries, page.entries) : mergePage([], page.entries);
          next.set(directory, { status: "ready", entries, truncated: page.truncated, ...(page.nextCursor !== undefined ? { nextCursor: page.nextCursor } : {}) });
          return next;
        });
        return { entries: page.entries, truncated: page.truncated || page.nextCursor !== undefined || cursor !== undefined };
      } catch (error) {
        if (gen !== generation.current) return undefined;
        const e = userError(FILES_ACTION.list, error);
        setDirs((prev) => {
          const next = new Map(prev);
          const old = prev.get(directory);
          next.set(directory, { status: "error", entries: cursor !== undefined ? (old?.entries ?? []) : [], truncated: false, error: e.message });
          return next;
        });
        // A folder that went away is no longer open.
        if (e.code === "notFound" && directory !== "") setExpanded((prev) => new Set([...prev].filter((p) => p !== directory && !p.startsWith(`${directory}/`))));
        return undefined;
      }
    },
    [api, target, showAll, setExpanded],
  );

  /** Load the root and every open folder again (first mount, the eye, Refresh, a resync). */
  const reloadAll = useCallback(() => {
    generation.current++;
    const open = [...mem.expanded];
    setDirs(new Map());
    void loadDir("");
    for (const dir of open) void loadDir(dir);
  }, [loadDir, mem]);

  useEffect(() => {
    reloadAll();
  }, [reloadAll]);

  // What changed on the computer: reload the folders it touched that are showing.
  const changes = useMemo(() => api.changes(target), [api, target]);
  useEffect(() => {
    let seen = changes.get().version;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pending = new Set<string>();
    let resync = false;
    const flush = () => {
      timer = undefined;
      if (resync) {
        resync = false;
        pending = new Set();
        reloadAll();
        return;
      }
      for (const dir of pending) if (dirsRef.current.has(dir)) void loadDir(dir);
      pending = new Set();
    };
    const un = changes.subscribe(() => {
      const v = changes.get();
      if (v.version === seen) return;
      seen = v.version;
      if (v.resync) resync = true;
      for (const c of v.changes) {
        pending.add(parentPath(c.path));
        if (c.oldPath !== undefined) pending.add(parentPath(c.oldPath));
      }
      if (timer === undefined) timer = setTimeout(flush, 250);
    });
    return () => {
      un();
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [changes, loadDir, reloadAll]);

  const git = useStore(useMemo(() => api.gitStatus(target), [api, target]));
  const marks = useMemo(() => gitMarks(git), [git]);

  const toggle = useCallback(
    (path: string, open?: boolean) => {
      setExpanded((prev) => {
        const isOpen = prev.has(path);
        const want = open ?? !isOpen;
        if (want === isOpen) return prev;
        const next = new Set(prev);
        if (want) next.add(path);
        else next.delete(path);
        return next;
      });
      const dir = dirsRef.current.get(path);
      if ((open ?? !expanded.has(path)) && (!dir || dir.status === "error")) void loadDir(path);
    },
    [expanded, loadDir, setExpanded],
  );

  const openFile = useCallback((path: string) => {
    openSurface("files", { params: { path } });
  }, []);

  // ── search and quick open ──

  const search = useFileSearch(api, target, query, showAll);
  const currentKey = searchKey(query, showAll);
  /** Enter was pressed before the matches for that text came back: the key it was pressed for. */
  const enterFor = useRef<string | null>(null);
  const changeQuery = (next: string) => {
    enterFor.current = null;
    setQuery(next);
  };
  const revealFromSearch = (path: string) => {
    changeQuery("");
    setExpanded((prev) => new Set([...prev, ...ancestors(path), path]));
    for (const dir of [...ancestors(path), path]) if (!dirsRef.current.get(dir)) void loadDir(dir);
    moveTo(path);
  };
  const openMatch = (match: { path: string; kind: FileEntry["kind"] }) => (match.kind === "directory" ? revealFromSearch(match.path) : openFile(match.path));
  const openMatchRef = useRef(openMatch);
  openMatchRef.current = openMatch;
  // A waiting Enter opens the best match once the matches for its text arrive.
  useEffect(() => {
    const want = enterFor.current;
    if (want === null || search.result?.key !== want) return;
    enterFor.current = null;
    const pick = quickOpen(search.result, want);
    if (pick.action === "open") openMatchRef.current(pick.match);
  }, [search.result]);

  // ── rows and the window over them ──

  const rows = useMemo(() => flatten(dirs, expanded), [dirs, expanded]);
  const scroller = useRef<HTMLDivElement>(null);
  const view = useViewport(scroller);
  const pendingFocus = useRef<string | null>(null);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && mem.scrollTop > 0) el.scrollTop = mem.scrollTop;
    // Once, when the tab shows again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    mem.scrollTop = view.top;
  }, [mem, view.top]);

  const scrollToRow = useCallback((index: number) => {
    const el = scroller.current;
    if (!el || index < 0) return;
    const top = index * ROW;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW > el.scrollTop + el.clientHeight) el.scrollTop = top + ROW - el.clientHeight;
  }, []);

  useLayoutEffect(() => {
    const want = pendingFocus.current;
    if (want === null) return;
    const el = scroller.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(want)}"]`);
    if (el) {
      pendingFocus.current = null;
      el.focus({ preventScroll: true });
    }
  });

  const moveTo = (path: string) => {
    select(path);
    pendingFocus.current = path;
    scrollToRow(rows.findIndex((r) => r.type === "entry" && r.entry.path === path));
  };

  // Reveal in Files: open every folder above the path, then select it. A hidden or ignored
  // file (or folder on the way) is not in the tree with the eye off: the eye turns on.
  useEffect(() => {
    if (reveal === undefined || !active) return;
    let live = true;
    void (async () => {
      const chain = ancestors(reveal);
      setExpanded((prev) => new Set([...prev, ...chain]));
      const steps = ["", ...chain];
      for (let i = 0; i < steps.length; i++) {
        if (!live) return;
        const dir = steps[i] as string;
        const state = dirsRef.current.get(dir);
        const loaded = !state || state.status === "error" ? await loadDir(dir) : state.status === "ready" ? { entries: state.entries, truncated: state.truncated || state.nextCursor !== undefined } : undefined;
        if (!live) return;
        const next = steps[i + 1] ?? reveal;
        if (!showAll && loaded && !loaded.truncated && !loaded.entries.some((e) => e.path === next)) {
          // Showing all reloads the tree and runs this again.
          setShowAll(true);
          return;
        }
      }
      if (!live) return;
      setQuery("");
      select(reveal);
      pendingFocus.current = reveal;
      onRevealed();
    })();
    return () => {
      live = false;
    };
  }, [reveal, active, loadDir, onRevealed, select, setExpanded, showAll, setShowAll]);

  // Keep the revealed or selected row in view once it is drawn.
  const selectedIndex = rows.findIndex((r) => r.type === "entry" && r.entry.path === selected);
  const lastScrolled = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    if (selectedIndex < 0 || pendingFocus.current !== selected || lastScrolled.current === selected) return;
    lastScrolled.current = selected;
    scrollToRow(selectedIndex);
  }, [selectedIndex, selected, scrollToRow]);

  const onTreeKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const entries = rows.filter((r): r is Extract<Row, { type: "entry" }> => r.type === "entry");
    if (entries.length === 0) return;
    const at = entries.findIndex((r) => r.entry.path === selected);
    const current = entries[at];
    const go = (i: number) => {
      const row = entries[Math.max(0, Math.min(entries.length - 1, i))];
      if (row) moveTo(row.entry.path);
    };
    switch (e.key) {
      case "ArrowDown":
        go(at + 1);
        break;
      case "ArrowUp":
        go(at < 0 ? 0 : at - 1);
        break;
      case "Home":
        go(0);
        break;
      case "End":
        go(entries.length - 1);
        break;
      case "ArrowRight":
        if (current?.entry.kind === "directory") {
          if (!current.expanded) toggle(current.entry.path, true);
          else go(at + 1);
        }
        break;
      case "ArrowLeft":
        if (current?.entry.kind === "directory" && current.expanded) toggle(current.entry.path, false);
        else if (current) {
          const parent = parentPath(current.entry.path);
          if (parent !== "") moveTo(parent);
        }
        break;
      case "Enter":
      case " ":
        if (!current) return;
        if (current.entry.kind === "directory") toggle(current.entry.path);
        else openFile(current.entry.path);
        break;
      case "ContextMenu":
      case "F10": {
        if (!current || (e.key === "F10" && !e.shiftKey)) return;
        const r = scroller.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(current.entry.path)}"]`)?.getBoundingClientRect();
        if (r) setMenu({ path: current.entry.path, kind: current.entry.kind, x: r.left + 24, y: r.bottom });
        break;
      }
      default:
        return;
    }
    e.preventDefault();
  };

  const root = dirs.get("");
  const first = Math.max(0, Math.floor(view.top / ROW) - OVERSCAN);
  const last = Math.min(rows.length, Math.ceil((view.top + view.height) / ROW) + OVERSCAN);
  const tabStop = selected !== undefined && selectedIndex >= 0 ? selected : rows.find((r) => r.type === "entry")?.key;

  let body;
  if (query.trim() !== "") {
    body = <SearchResults search={search} onOpen={openMatch} />;
  } else if (root?.status === "error" && root.entries.length === 0) {
    body = (
      <div className="rp-center">
        <span className="rp-center-label">{root.error}</span>
        <Button size="sm" variant="subtle" onClick={reloadAll}>
          Try again
        </Button>
      </div>
    );
  } else if (root?.status === "ready" && root.entries.length === 0) {
    body = (
      <div className="rp-center">
        <span className="rp-center-label">{showAll ? "This folder is empty." : "No files here. Hidden and ignored files are not shown."}</span>
      </div>
    );
  } else {
    const drawn = [];
    for (let i = first; i < last; i++) {
      const row = rows[i];
      if (row) drawn.push(<TreeRow key={row.key} row={row} top={i * ROW} selected={row.type === "entry" && row.entry.path === selected} tabStop={row.key === tabStop} marks={marks} onToggle={toggle} onOpen={openFile} onSelect={select} onMore={(dir) => void loadDir(dir, dirs.get(dir)?.nextCursor)} onRetry={(dir) => void loadDir(dir)} onMenu={(entry, x, y) => {
        select(entry.path);
        pendingFocus.current = entry.path;
        setMenu({ path: entry.path, kind: entry.kind, x, y });
      }} />);
    }
    body = (
      <div ref={scroller} className="fx-tree-scroll" role="tree" aria-label="Files" onKeyDown={onTreeKey}>
        <div className="fx-tree-canvas" style={{ height: rows.length * ROW + 8 }}>
          {drawn}
        </div>
      </div>
    );
  }

  const busy = root?.status === "loading";
  return (
    <>
      <div className="rp-toolbar fx-bar">
        <label className="fx-search">
          <Icon name="magnifer" size={12} />
          <input
            type="search"
            value={query}
            placeholder="Search files"
            aria-label="Search files"
            spellCheck={false}
            autoComplete="off"
            maxLength={256}
            onChange={(e) => changeQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query !== "") {
                e.preventDefault();
                e.stopPropagation();
                changeQuery("");
              } else if (e.key === "Enter") {
                // Quick open: the best match for what is typed now, once it is known.
                e.preventDefault();
                const pick = quickOpen(search.result, currentKey);
                enterFor.current = pick.action === "wait" ? currentKey : null;
                if (pick.action === "open") openMatch(pick.match);
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                const first = (e.currentTarget.closest(".rp-panel") as HTMLElement | null)?.querySelector<HTMLElement>(".fx-result, .fx-row");
                first?.focus();
              }
            }}
          />
        </label>
        {busy ? <Spinner size={12} label="Loading files" /> : null}
        <IconButton
          icon={showAll ? "eye" : "eye-closed"}
          size={24}
          iconSize={14}
          pressed={showAll}
          label={showAll ? "Hide hidden and ignored files" : "Show all files (even hidden)"}
          onClick={() => setShowAll(!showAll)}
        />
        <IconButton icon="refresh" size={24} iconSize={14} label="Refresh" onClick={reloadAll} />
      </div>
      {body}
      {git.status === "ready" && !git.complete ? <div className="fx-foot">Git status unavailable or incomplete</div> : null}
      <span ref={menuAnchor} className="fx-menu-anchor" style={menu ? { left: menu.x, top: menu.y } : undefined} aria-hidden="true" />
      <Menu
        open={menu !== undefined}
        onClose={() => {
          const path = menu?.path;
          setMenu(undefined);
          // The anchor is a point, not a control: the keyboard goes back to the row.
          requestAnimationFrame(() => {
            const active = document.activeElement;
            if (path !== undefined && (active === null || active === document.body)) scroller.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`)?.focus({ preventScroll: true });
          });
        }}
        anchor={menuAnchor}
        placement="bottom-start"
        offset={0}
        width={200}
        ariaLabel={menu ? `Actions for ${baseName(menu.path)}` : "File actions"}
        items={menu ? rowMenuItems(menu, cwd, { open: openFile, copy: (text, done) => void copyText(text, done) }) : []}
      />
    </>
  );
}

function TreeRow({
  row,
  top,
  selected,
  tabStop,
  marks,
  onToggle,
  onOpen,
  onSelect,
  onMore,
  onRetry,
  onMenu,
}: {
  row: Row;
  top: number;
  selected: boolean;
  tabStop: boolean;
  marks: ReturnType<typeof gitMarks>;
  onToggle(path: string): void;
  onOpen(path: string): void;
  onSelect(path: string): void;
  onMore(dir: string): void;
  onRetry(dir: string): void;
  onMenu(entry: FileEntry, x: number, y: number): void;
}) {
  const indent = { paddingLeft: 8 + row.depth * 12 };
  if (row.type === "loading") {
    return (
      <div className="fx-row fx-row-note" style={{ top, ...indent }} role="none">
        <Spinner size={11} label="Loading" /> <span>Loading…</span>
      </div>
    );
  }
  if (row.type === "empty") {
    return (
      <div className="fx-row fx-row-note" style={{ top, ...indent, paddingLeft: 28 + row.depth * 12 }} role="none">
        Empty folder
      </div>
    );
  }
  if (row.type === "error") {
    return (
      <div className="fx-row fx-row-note fx-row-error" style={{ top, ...indent }} role="none">
        <span className="truncate" title={row.message}>
          {row.message}
        </span>
        <button type="button" className="rp-link" onClick={() => onRetry(row.directory)}>
          Try again
        </button>
      </div>
    );
  }
  if (row.type === "more") {
    return (
      <div className="fx-row fx-row-note" style={{ top, ...indent, paddingLeft: 28 + row.depth * 12 }} role="none">
        {row.loading ? <Spinner size={11} label="Loading" /> : <button type="button" className="fx-more" onClick={() => onMore(row.directory)}>Load more…</button>}
      </div>
    );
  }
  const { entry } = row;
  const isDir = entry.kind === "directory";
  const mark: GitMark | undefined = isDir ? marks.directories.get(entry.path) : marks.files.get(entry.path);
  return (
    <button
      type="button"
      className="fx-row"
      style={{ top, ...indent }}
      role="treeitem"
      aria-level={row.depth + 1}
      aria-expanded={isDir ? row.expanded : undefined}
      aria-selected={selected}
      aria-description={mark ? GIT_WORD[mark] : undefined}
      tabIndex={tabStop ? 0 : -1}
      data-path={entry.path}
      data-selected={selected || undefined}
      data-ignored={entry.ignored || undefined}
      data-git={mark}
      title={entry.kind === "symlink" ? `${entry.path} (symlink)` : entry.path}
      onClick={() => {
        onSelect(entry.path);
        if (isDir) onToggle(entry.path);
        else onOpen(entry.path);
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        onMenu(entry, e.clientX, e.clientY);
      }}
    >
      <span className="fx-chevron" aria-hidden="true">
        {isDir ? row.loading ? <Spinner size={10} label="Loading" /> : <Icon name={row.expanded ? "alt-arrow-down" : "alt-arrow-right"} size={10} /> : null}
      </span>
      <Icon name={entryIcon(entry, row.expanded)} size={14} className="fx-icon" />
      <span className="fx-name truncate">{entry.name}</span>
      {mark ? (
        <span className="fx-git" aria-hidden="true">
          {isDir ? "•" : GIT_LETTER[mark]}
        </span>
      ) : null}
    </button>
  );
}

function SearchResults({ search, onOpen }: { search: SearchState; onOpen(match: { path: string; kind: FileEntry["kind"] }): void }) {
  const result = search.result;
  const state = { status: search.loading ? "loading" : (result?.status ?? "loading"), matches: result?.matches ?? [], error: result?.error };
  const list = useRef<HTMLDivElement>(null);
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const all = Array.from(list.current?.querySelectorAll<HTMLElement>(".fx-result") ?? []);
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = e.key === "ArrowDown" ? at + 1 : at - 1;
    if (next < 0) (list.current?.closest(".rp-panel")?.querySelector<HTMLElement>(".fx-search input"))?.focus();
    else all[Math.min(next, all.length - 1)]?.focus();
    e.preventDefault();
  };

  if (state.status === "error") return <div className="rp-center"><span className="rp-center-label">{state.error}</span></div>;
  if (state.status === "ready" && state.matches.length === 0) return <div className="rp-center"><span className="rp-center-label">No files found.</span></div>;
  return (
    <div ref={list} className="fx-results" role="listbox" aria-label="Matching files" aria-busy={state.status === "loading"} onKeyDown={onKeyDown}>
      {state.matches.map((m, i) => (
        <button
          key={m.path}
          type="button"
          role="option"
          aria-selected={false}
          className="fx-result"
          data-first={i === 0 || undefined}
          title={m.path}
          onClick={() => onOpen(m)}
        >
          <Icon name={entryIcon(m)} size={14} className="fx-icon" />
          <span className="fx-name truncate">{baseName(m.path)}</span>
          <span className="fx-dir truncate">{parentPath(m.path)}</span>
        </button>
      ))}
      {state.matches.length >= SEARCH_LIMIT ? <div className="fx-foot">Showing the first 200 matches</div> : null}
      {state.status === "loading" && state.matches.length === 0 ? (
        <div className="rp-center">
          <Spinner size={14} label="Searching" />
        </div>
      ) : null}
    </div>
  );
}
