// The Changes surface: the session's diff in one of three scopes, a file list, and a
// unified diff drawn in a window over fixed-height rows, so a 3 MiB patch scrolls like a
// small one. specs/theme-assets.md §3.6 and §1.7; wording from crates/ui/src/changes.rs.
//
// The working tree scope commits (CommitDialog.tsx) and discards, with the desktop's
// rules (WA15). With `commit` it shows one commit's own changes (History's Commit view).
// Not here: split view and wrapping.

import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { useBackend, useLoadable, useLocalStorageState, useSessionView } from "../../../app/hooks";
import { BackendError, userError, WORKING_TREE, type DiffScope, type SessionHandle } from "../../../lib/backend/backend";
import type { CheckoutDiff } from "../../../lib/model/types";
import { useStore } from "../../../lib/store";
import { Button, Dialog, EmptyState, Icon, IconButton, SegmentedControl, Spinner, focusHorizontalOverflow, toast, toastError } from "../../primitives";
import { canCommit, canDiscard, DISCARD_COPY, snapshotOf, type TreeSnapshot } from "./commit";
import { CommitDialog } from "./CommitDialog";
import {
  addedShare,
  BINARY_NOTE,
  fileNote,
  fullFileHunk,
  hunkHeaderParts,
  layoutFile,
  pairLines,
  parsePatch,
  ROW,
  splitPath,
  statusTag,
  stepTarget,
  wordDiff,
  type DiffFile,
  type DiffHunk,
  type DiffLine,
  type FileLayout,
  type Ranges,
} from "./diff";
import { highlighting, preloadLanguage, type Highlighting } from "../../../lib/highlight";
import { highlightLine, languageFor, withMarks, type Hljs, type Token } from "./highlight";
import { openFile } from "../open";
import type { SurfaceProps } from "../types";
import "./changes.css";

type ScopeId = "working" | "branch" | "turn";
const SCOPES: { value: ScopeId; label: string }[] = [
  { value: "working", label: "Working tree" },
  { value: "branch", label: "Branch changes" },
  { value: "turn", label: "Latest turn" },
];
const isScope = (v: unknown): v is ScopeId => v === "working" || v === "branch" || v === "turn";

/** Space under each file's rows: room for a classic horizontal scrollbar, and a gap between files. */
const BODY_PAD = 10;
/** Rows drawn beyond the viewport on each side, in px. */
const OVERSCAN = 420;
/** A refetch caused by the checkout moving waits until this long after the last one. */
const REFETCH_GAP_MS = 1500;

// ───────────────────────────── loading the diff ─────────────────────────────

interface DiffLoad {
  key: string;
  status: "loading" | "ready" | "error";
  data?: CheckoutDiff;
  error?: BackendError;
}

/**
 * Fetch the diff for a scope. Data of another scope is never shown; a refetch of the same
 * scope keeps the old diff on screen, and keeps its identity when the checksum is equal so
 * nothing is parsed again. `signal` changing (the checkout's totals) refetches, at most
 * once per `REFETCH_GAP_MS`.
 */
function useDiff(handle: SessionHandle, key: string, scope: DiffScope | null, signal: string): DiffLoad & { reload: () => void } {
  const [state, setState] = useState<DiffLoad>({ key, status: "loading" });
  const [nonce, setNonce] = useState(0);
  const last = useRef({ key: "", nonce: -1, at: 0 });
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const ready = scope !== null;

  useEffect(() => {
    if (!ready) {
      setState({ key, status: "loading" });
      return;
    }
    let live = true;
    const explicit = last.current.key !== key || last.current.nonce !== nonce;
    const wait = explicit ? 0 : Math.max(0, last.current.at + REFETCH_GAP_MS - Date.now());
    setState((prev) => (prev.key === key ? { ...prev, status: "loading" } : { key, status: "loading" }));
    const timer = setTimeout(() => {
      last.current = { key, nonce, at: Date.now() };
      const s = scopeRef.current;
      if (!s) return;
      handle.getDiff(s).then(
        (data) => {
          if (!live) return;
          setState((prev) => ({ key, status: "ready", data: prev.key === key && prev.data?.checksum === data.checksum && prev.data.patch.length === data.patch.length ? prev.data : data }));
        },
        (cause: unknown) => {
          if (!live) return;
          const error = cause instanceof BackendError ? cause : userError("load the changes", cause);
          setState((prev) => ({ key, status: "error", data: prev.key === key ? prev.data : undefined, error }));
        },
      );
    }, wait);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [handle, key, ready, nonce, signal]);

  const reload = useCallback(() => setNonce((n) => n + 1), []);
  // The first render after a scope switch still holds the old scope's state.
  return state.key === key ? { ...state, reload } : { key, status: "loading", reload };
}

// ───────────────────────────── the tab ─────────────────────────────

interface FullFile {
  status: "loading" | "ready" | "error";
  file?: DiffFile;
  note?: string;
  error?: string;
}

interface Section {
  /** The file as drawn: the patch's, or the full-file version. */
  file: DiffFile;
  /** The patch's own entry, for the header's counts and status. */
  source: DiffFile;
  layout: FileLayout;
  open: boolean;
  full?: FullFile;
  top: number;
  height: number;
}

/** The surface host's entry (./index.ts loads it lazily). */
export default function ChangesSurface({ context }: SurfaceProps) {
  return context.kind === "session" ? <Changes chatId={context.chatId} /> : null;
}

/** A commit picked in History: its own changes, with a way back. */
export interface CommitView {
  sha: string;
  subject: string;
  onBack: () => void;
}

export function Changes({ chatId, commit }: { chatId: string; commit?: CommitView }) {
  const backend = useBackend();
  const handle = backend.session(chatId);
  const view = useSessionView(chatId);
  const stat = useStore(handle.diffStat);
  const [savedScope, setScope] = useLocalStorageState<ScopeId>("halterio.changes.scope", "working", isScope);
  const scope: ScopeId | "commit" = commit ? "commit" : savedScope;
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [listOpen, setListOpen] = useLocalStorageState<boolean>("halterio.changes.files", true, (v): v is boolean => typeof v === "boolean");
  const [full, setFull] = useState<ReadonlyMap<string, FullFile>>(new Map());

  // Branch changes compare against the pull request's base, else the checkout's.
  const prBase = view?.pullRequest?.baseRef;
  const needCheckout = scope === "branch" && prBase === undefined;
  const checkout = useLoadable("read the checkout", needCheckout ? () => handle.getCheckout() : null, [handle, needCheckout]);
  const baseRef = prBase ?? checkout.data?.base?.ref ?? (needCheckout && (checkout.status === "loading" || checkout.status === "idle") ? undefined : "main");

  const commitSha = commit?.sha;
  const diffScope = useMemo<DiffScope | null>(
    () =>
      commitSha !== undefined
        ? { mode: "commit", commitSha }
        : scope === "working"
          ? WORKING_TREE
          : scope === "turn"
            ? { mode: "turn" }
            : baseRef !== undefined
              ? { mode: "branch", baseRef }
              : null,
    [scope, baseRef, commitSha],
  );
  const presence = view?.devicePresence;
  // A commit's changes don't move: only its computer coming back reloads them.
  const signal = commitSha !== undefined ? `${presence === "online"}` : `${stat?.additions ?? 0}:${stat?.deletions ?? 0}:${stat?.files ?? 0}:${presence === "online"}`;
  const diff = useDiff(handle, `${scope}:${commitSha ?? baseRef ?? ""}`, diffScope, signal);
  const data = diff.data;

  const files = useMemo(() => (data ? parsePatch(data.patch, data.files, data.truncated) : []), [data]);
  // Syntax colours arrive when a file's language has loaded; its lines are plain until then.
  const hl = useStore(highlighting);
  useEffect(() => {
    for (const file of files) preloadLanguage(languageFor(file.path));
  }, [files]);
  // A new diff invalidates full-file views and forgets files that are gone.
  useEffect(() => {
    setFull(new Map());
  }, [data]);

  const sections = useMemo<Section[]>(() => {
    let top = 0;
    return files.map((source) => {
      const f = full.get(source.path);
      const file = f?.status === "ready" && f.file ? f.file : source;
      const notes: { text: string; action?: "loadFull" }[] = [];
      const note = fileNote(file);
      if (note && file.status !== "added" && file.status !== "deleted") notes.push({ text: note });
      if (file.binary) notes.push({ text: BINARY_NOTE });
      else if (f?.status === "ready" && f.note) notes.push({ text: f.note });
      else if (f?.status === "error") notes.push({ text: f.error ?? "Couldn’t load the full file diff.", action: "loadFull" });
      else if (source.missing && source.truncated) notes.push({ text: "Diff truncated — this file isn’t included", action: "loadFull" });
      else if (source.truncated && f?.status !== "ready") notes.push({ text: "Diff truncated — showing the first part of this file", action: "loadFull" });
      if (notes.length === 0 && file.hunks.length === 0) notes.push({ text: "No content changes" });
      const layout = layoutFile(file, notes);
      const open = !collapsed.has(source.path);
      const height = ROW.fileHeader + (open ? layout.height + BODY_PAD : 0);
      const section: Section = { file, source, layout, open, full: f, top, height };
      top += height;
      return section;
    });
  }, [files, full, collapsed]);
  const totalHeight = sections.length > 0 ? (sections[sections.length - 1] as Section).top + (sections[sections.length - 1] as Section).height : 0;

  // ── the scroll window ──
  const scroller = useRef<HTMLDivElement>(null);
  const [win, setWin] = useState({ top: 0, height: 800 });
  const frame = useRef(0);
  const measure = useCallback(() => {
    const el = scroller.current;
    if (!el) return;
    setWin((prev) => (prev.top === el.scrollTop && prev.height === el.clientHeight ? prev : { top: el.scrollTop, height: el.clientHeight }));
  }, []);
  const onScroll = useCallback(() => {
    if (frame.current) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      measure();
    });
  }, [measure]);
  useLayoutEffect(() => {
    measure();
    const el = scroller.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => {
      ro.disconnect();
      cancelAnimationFrame(frame.current);
      frame.current = 0;
    };
  }, [measure, files.length > 0]);

  const from = win.top - OVERSCAN;
  const to = win.top + win.height + OVERSCAN;
  let first = lowerBound(sections, from);
  let lastIndex = first;
  while (lastIndex + 1 < sections.length && (sections[lastIndex + 1] as Section).top < to) lastIndex++;
  if (sections.length === 0) first = lastIndex = -1;
  const shown = first >= 0 ? sections.slice(first, lastIndex + 1) : [];
  const before = shown[0]?.top ?? 0;
  const lastShown = shown[shown.length - 1];
  const after = lastShown ? totalHeight - lastShown.top - lastShown.height : 0;

  // ── actions ──
  const sectionsRef = useRef(sections);
  sectionsRef.current = sections;
  const toggle = useCallback((path: string) => {
    const el = scroller.current;
    const section = sectionsRef.current.find((s) => s.source.path === path);
    // Collapsing a file whose header is stuck: keep that header where it is.
    if (el && section?.open && section.top < el.scrollTop) el.scrollTop = section.top;
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (!next.delete(path)) next.add(path);
      return next;
    });
  }, []);
  const reveal = useCallback((path: string) => {
    setCollapsed((prev) => {
      if (!prev.has(path)) return prev;
      const next = new Set(prev);
      next.delete(path);
      return next;
    });
    // After the expand has laid out: scroll, then (once the window has drawn that file) move focus to it.
    requestAnimationFrame(() => {
      const section = sectionsRef.current.find((s) => s.source.path === path);
      const el = scroller.current;
      if (!section || !el) return;
      el.scrollTop = section.top;
      measure();
      requestAnimationFrame(() => el.querySelector<HTMLElement>(`[data-file="${cssEscape(path)}"] .rp-file-toggle`)?.focus({ preventScroll: true }));
    });
  }, [measure]);
  // J and K step to the next and the previous file, as on the desktop.
  const onKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (event.metaKey || event.ctrlKey || event.altKey || (event.key !== "j" && event.key !== "k")) return;
      const el = scroller.current;
      if (!el || event.target !== el) return;
      const list = sectionsRef.current;
      const at = stepTarget(list.map((s) => s.top), el.scrollTop, event.key === "j" ? 1 : -1);
      if (at === undefined) return;
      event.preventDefault();
      el.scrollTop = (list[at] as Section).top;
      measure();
    },
    [measure],
  );
  const copyPath = useCallback((path: string) => {
    navigator.clipboard.writeText(path).then(
      () => toast("Path copied"),
      () => toast("Couldn’t copy the path. Your browser blocked the clipboard.", { tone: "danger" }),
    );
  }, []);
  const dataRef = useRef(data);
  dataRef.current = data;
  const reloadDiff = diff.reload;
  const loadFull = useCallback(
    (source: DiffFile) => {
      const d = dataRef.current;
      if (!d) return;
      const set = (value: FullFile | undefined) =>
        setFull((prev) => {
          const next = new Map(prev);
          if (value) next.set(source.path, value);
          else next.delete(source.path);
          return next;
        });
      set({ status: "loading" });
      handle.getFileDiffText({ path: source.path, diff: d, scope: diffScope ?? undefined }).then(
        (text) => {
          if (dataRef.current !== d) return;
          if (text.stale) {
            set(undefined);
            toast("The changes moved. Loading them again.");
            reloadDiff();
            return;
          }
          if (text.binary) {
            set({ status: "ready", file: { ...source, binary: true, hunks: [], truncated: false } });
            return;
          }
          const r = fullFileHunk(text.oldText, text.newText);
          set({
            status: "ready",
            file: { ...source, hunks: r.hunk.lines.length > 0 ? [r.hunk] : [], maxColumns: r.maxColumns, truncated: false, missing: false },
            note: text.truncated ? "File too large — showing the first part only" : undefined,
          });
        },
        (cause: unknown) => {
          if (dataRef.current !== d) return;
          set({ status: "error", error: cause instanceof Error ? cause.message : "Couldn’t load the full file diff." });
        },
      );
    },
    [handle, diffScope, reloadDiff],
  );
  const showChangesOnly = useCallback((path: string) => {
    setFull((prev) => {
      const next = new Map(prev);
      next.delete(path);
      return next;
    });
  }, []);

  const allCollapsed = files.length > 0 && files.every((f) => collapsed.has(f.path));
  const toggleAll = () => {
    if (scroller.current) scroller.current.scrollTop = 0;
    setCollapsed(allCollapsed ? new Set() : new Set(files.map((f) => f.path)));
  };

  const loading = diff.status === "loading";
  const offline = diff.error?.code === "deviceOffline" || diff.error?.code === "noComputer";

  // ── commit and discard (the working tree only) ──
  const tree = useMemo<TreeSnapshot | null>(() => (scope === "working" && data ? snapshotOf(chatId, data, view?.branch) : null), [scope, data, chatId, view?.branch]);
  const [committing, setCommitting] = useState<TreeSnapshot | null>(null);
  const [discarding, setDiscarding] = useState<{ tree: TreeSnapshot; error?: string } | null>(null);
  const [discardBusy, setDiscardBusy] = useState(false);
  const confirmDiscard = () => {
    if (!discarding || discardBusy) return;
    const target = discarding.tree;
    // The confirmation closes at once; a second click can't send a second discard.
    setDiscarding(null);
    setDiscardBusy(true);
    backend.commit
      .discard({ chatId: target.chatId, checkoutId: target.checkoutId, expectedChecksum: target.checksum })
      .then(
        () => toast(target.fileCount === 1 ? "Discarded 1 file" : `Discarded ${target.fileCount} files`),
        (cause: unknown) => setDiscarding({ tree: target, error: userError("discard the changes", cause).message }),
      )
      .finally(() => {
        setDiscardBusy(false);
        diff.reload();
      });
  };

  let body: ReactNode;
  if (!data && loading) {
    body = (
      <div className="rp-center" role="status">
        <Spinner label="Preparing diff…" />
        <span className="rp-center-label">Preparing diff…</span>
      </div>
    );
  } else if (!data && diff.error) {
    body = <DiffError chatId={chatId} error={diff.error} offline={offline} scope={scope} onRetry={diff.reload} />;
  } else if (files.length === 0) {
    body = (
      <div className="rp-center">
        <EmptyState
          compact
          title={scope === "commit" ? "Empty commit" : scope === "working" ? "No uncommitted changes" : scope === "turn" ? "No changes this turn" : baseRef ? `No changes vs ${baseRef}` : "No branch changes"}
          description={scope === "working" ? "Edits the agent makes in this checkout show up here." : scope === "turn" ? "The latest turn didn’t touch a file." : scope === "branch" ? "Commits on this branch show up here." : undefined}
        />
      </div>
    );
  } else {
    body = (
      <>
        <FileList
          files={files}
          open={listOpen}
          onToggle={() => setListOpen((v) => !v)}
          additions={data?.additions ?? 0}
          deletions={data?.deletions ?? 0}
          tail={scope === "commit" ? "in this commit" : scope === "working" ? "uncommitted" : scope === "turn" ? "this turn" : baseRef ? `vs ${baseRef}` : "on this branch"}
          onPick={reveal}
        />
        {diff.status === "error" && diff.error ? (
          <div className="rp-strip" role="alert">
            <span className="rp-strip-text">{offline && view ? `${view.deviceName} is offline — showing the last loaded changes` : diff.error.message}</span>
            <button type="button" className="rp-strip-action" onClick={diff.reload}>
              Try again
            </button>
          </div>
        ) : null}
        <div ref={scroller} className="rp-diff scroll-area" onScroll={onScroll} onKeyDown={onKeyDown} tabIndex={0} role="region" aria-label={`Changes, ${files.length} ${files.length === 1 ? "file" : "files"}`}>
          <div style={{ height: before }} aria-hidden="true" />
          {shown.map((s) => (
            <FileSection
              key={s.source.path}
              section={s}
              hl={hl}
              from={from - s.top - ROW.fileHeader}
              to={to - s.top - ROW.fileHeader}
              onToggle={toggle}
              onCopy={copyPath}
              onLoadFull={loadFull}
              onChangesOnly={showChangesOnly}
            />
          ))}
          <div style={{ height: after }} aria-hidden="true" />
          {data?.truncated ? <div className="rp-note">Diff truncated — showing the first part only. Load a file’s full diff from its header.</div> : null}
        </div>
      </>
    );
  }

  return (
    <div className="rp-panel cx-changes">
      <div className="rp-toolbar">
        {commit ? (
          <>
            <IconButton icon="alt-arrow-left" size={24} label="Back to history" onClick={commit.onBack} />
            <span className="cx-commit-title" title={commit.subject}>
              {commit.subject || "Commit"}
            </span>
            <span className="cx-sha">{commit.sha.slice(0, 7)}</span>
          </>
        ) : (
          <SegmentedControl label="Diff scope" options={SCOPES} value={savedScope} onChange={setScope} />
        )}
        <span className="rp-spacer" />
        {scope === "working" ? (
          <>
            <Button variant="subtle" size="sm" icon="check" className="rp-commit" aria-label="Commit" title="Commit these changes…" disabled={!canCommit(tree)} onClick={() => tree && setCommitting(tree)}>
              <span className="rp-commit-label">Commit</span>
            </Button>
            <IconButton icon={discardBusy ? undefined : "trash-bin-minimalistic"} size={24} label="Discard changes" disabled={!canDiscard(tree) || discardBusy} aria-busy={discardBusy} onClick={() => tree && setDiscarding({ tree })}>
              {discardBusy ? <Spinner size={12} label="Discarding" /> : undefined}
            </IconButton>
          </>
        ) : null}
        <IconButton icon={allCollapsed ? "expand-arrows" : "collapse-arrows"} size={24} label={allCollapsed ? "Expand all files" : "Collapse all files"} disabled={files.length === 0} onClick={toggleAll} />
        <IconButton icon={loading ? undefined : "refresh"} size={24} label="Refresh" onClick={diff.reload} aria-busy={loading}>
          {loading ? <Spinner size={12} label="Refreshing" /> : undefined}
        </IconButton>
      </div>
      {body}
      {committing ? <CommitDialog tree={committing} onClose={() => setCommitting(null)} onCommitted={diff.reload} /> : null}
      <Dialog
        open={discarding !== null}
        onClose={() => setDiscarding(null)}
        title={discarding?.error ? DISCARD_COPY.failed : DISCARD_COPY.title}
        actions={
          discarding?.error ? (
            <Button variant="primary" onClick={() => setDiscarding(null)}>
              Close
            </Button>
          ) : (
            <>
              <Button variant="ghost" onClick={() => setDiscarding(null)}>
                Cancel
              </Button>
              <Button variant="danger" onClick={confirmDiscard}>
                {DISCARD_COPY.confirm}
              </Button>
            </>
          )
        }
      >
        <p>{discarding?.error ?? DISCARD_COPY.body}</p>
      </Dialog>
    </div>
  );
}

/** First section whose bottom is below `y`. */
function lowerBound(sections: readonly Section[], y: number): number {
  let lo = 0;
  let hi = sections.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    const s = sections[mid] as Section;
    if (s.top + s.height <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

const cssEscape = (s: string): string => (typeof CSS !== "undefined" && CSS.escape ? CSS.escape(s) : s.replace(/["\\]/g, "\\$&"));

// ───────────────────────────── states ─────────────────────────────

function DiffError({ chatId, error, offline, scope, onRetry }: { chatId: string; error: BackendError; offline: boolean; scope: ScopeId | "commit"; onRetry: () => void }) {
  const backend = useBackend();
  const view = useSessionView(chatId);
  const [waking, setWaking] = useState(false);
  if (offline && view?.devicePresence === "asleep") {
    const wake = () => {
      setWaking(true);
      backend
        .session(chatId)
        .wakeHost()
        .then(onRetry, toastError)
        .finally(() => setWaking(false));
    };
    return (
      <div className="rp-center">
        <EmptyState
          compact
          title="This session’s Cloud computer is asleep"
          description="Changes load once it’s awake."
          action={
            <Button variant="subtle" disabled={waking} onClick={wake}>
              {waking ? "Waking the Cloud computer…" : "Wake it"}
            </Button>
          }
        />
      </div>
    );
  }
  if (offline) {
    return (
      <div className="rp-center">
        <EmptyState
          compact
          title={error.code === "noComputer" ? "None of your computers is online" : `${view?.deviceName ?? "That computer"} is offline`}
          description="Changes are read from the session’s computer. They load when it’s back online."
          action={
            <Button variant="subtle" onClick={onRetry}>
              Try again
            </Button>
          }
        />
      </div>
    );
  }
  if (scope === "turn" && /no turn/i.test(`${error.detail ?? ""} ${error.raw ?? ""}`)) {
    return (
      <div className="rp-center">
        <EmptyState compact title="No turn recorded yet — send a message first" />
      </div>
    );
  }
  return (
    <div className="rp-center" role="alert">
      <EmptyState
        compact
        title={error.message}
        action={
          <Button variant="subtle" onClick={onRetry}>
            Try again
          </Button>
        }
      />
    </div>
  );
}

// ───────────────────────────── file list ─────────────────────────────

const FileList = memo(function FileList({
  files,
  open,
  onToggle,
  additions,
  deletions,
  tail,
  onPick,
}: {
  files: readonly DiffFile[];
  open: boolean;
  onToggle: () => void;
  additions: number;
  deletions: number;
  /** What the diff is against, after the count: "uncommitted", "vs main". */
  tail: string;
  onPick: (path: string) => void;
}) {
  const share = addedShare(additions, deletions);
  return (
    <div className="rp-files">
      <button type="button" className="rp-files-head" aria-expanded={open} aria-controls="rp-files-list" onClick={onToggle}>
        <Icon name="alt-arrow-down" size={12} className="rp-chevron" />
        <span className="rp-files-count">
          {files.length} {files.length === 1 ? "file" : "files"} changed
        </span>
        <span className="rp-files-tail">{tail}</span>
        <span className="rp-spacer" />
        {share !== undefined ? (
          <span className="rp-stat" aria-hidden="true">
            <span style={{ flexGrow: share }} data-kind="add" />
            <span style={{ flexGrow: 1 - share }} data-kind="del" />
          </span>
        ) : null}
        <Totals additions={additions} deletions={deletions} />
      </button>
      {open ? (
        <ul id="rp-files-list" className="rp-files-list scroll-area">
          {files.map((f) => {
            const [dir, name] = splitPath(f.path);
            return (
              <li key={f.path}>
                <button type="button" className="rp-files-row" onClick={() => onPick(f.path)} title={f.oldPath ? `${f.oldPath} → ${f.path}` : f.path}>
                  <PathLabel dir={dir} name={name} />
                  <StatusTag status={f.status} />
                  <span className="rp-spacer" />
                  {f.binary ? <span className="rp-files-tag">Binary</span> : <Totals additions={f.additions} deletions={f.deletions} />}
                </button>
              </li>
            );
          })}
        </ul>
      ) : null}
    </div>
  );
});

/** Added and removed counts. A side with nothing is left out: `+9`, never `+9 −0`. */
function Totals({ additions, deletions }: { additions: number; deletions: number }) {
  if (additions === 0 && deletions === 0) return null;
  return (
    <span className="rp-totals" aria-label={`${additions} added, ${deletions} removed`}>
      {additions > 0 ? <span className="rp-add">+{additions.toLocaleString("en-US")}</span> : null}
      {additions > 0 && deletions > 0 ? " " : null}
      {deletions > 0 ? <span className="rp-del">−{deletions.toLocaleString("en-US")}</span> : null}
    </span>
  );
}

/** A path with its folder faint and its name clear. A long one loses its start, never the name. */
function PathLabel({ dir, name }: { dir: string; name: string }) {
  return (
    <span className="rp-path">
      {dir ? (
        <span className="rp-path-dir">
          <bdi>{dir}</bdi>
        </span>
      ) : null}
      <span className="rp-path-name">{name}</span>
    </span>
  );
}

/** New, Deleted, Renamed or Copied after the name; nothing for a plain edit. */
function StatusTag({ status }: { status: DiffFile["status"] }) {
  const word = statusTag(status);
  return word ? (
    <span className="rp-file-tag" data-status={status}>
      {word}
    </span>
  ) : null;
}

// ───────────────────────────── one file ─────────────────────────────

interface FileSectionProps {
  section: Section;
  /** highlight.js once loaded. */
  hl: Highlighting | null;
  /** The window, in px from the top of this file's body. */
  from: number;
  to: number;
  onToggle: (path: string) => void;
  onCopy: (path: string) => void;
  onLoadFull: (file: DiffFile) => void;
  onChangesOnly: (path: string) => void;
}

const FileSection = memo(
  function FileSection({ section, hl, from, to, onToggle, onCopy, onLoadFull, onChangesOnly }: FileSectionProps) {
    const { file, source, layout, open, full } = section;
    const [dir, name] = splitPath(source.path);
    const isFull = full?.status === "ready";
    const canLoadFull = !source.binary;
    const bodyId = `rp-body-${hashId(source.path)}`;
    const want = languageFor(source.path);
    // Only a language that is ready: a line highlighted now is remembered (tokenCache).
    const lang = want !== undefined && hl?.languages.has(want) ? want : undefined;
    // The number columns widen for long files: 36px holds four digits.
    const lastHunk = file.hunks[file.hunks.length - 1];
    const digits = lastHunk ? String(Math.max(lastHunk.oldStart + lastHunk.oldCount, lastHunk.newStart + lastHunk.newCount)).length : 1;
    const numWidth = Math.max(36, digits * 7 + 12);

    let rows: ReactNode = null;
    let offset = 0;
    if (open && layout.rowCount > 0) {
      const a = layout.indexAt(Math.max(0, from));
      const b = to <= 0 ? -1 : layout.indexAt(Math.min(layout.height, to));
      if (b >= a) {
        offset = layout.offsetOf(a);
        const out: ReactNode[] = [];
        for (let i = a; i <= b; i++) {
          const row = layout.rowAt(i);
          if (row.type === "note") {
            out.push(
              <div key={i} className="rp-file-note">
                <span className="rp-sticky">
                  {row.text}
                  {row.action === "loadFull" ? (
                    <button type="button" className="rp-link" disabled={full?.status === "loading"} onClick={() => onLoadFull(source)}>
                      {full?.status === "loading" ? "Loading…" : full?.status === "error" ? "Try again" : "Load full file diff"}
                    </button>
                  ) : null}
                </span>
              </div>,
            );
          } else if (row.type === "hunk") {
            const [range, context] = hunkHeaderParts(row.hunk.header);
            out.push(
              <div key={i} className="rp-hunk-head">
                <span className="rp-sticky">
                  {range}
                  {context ? <span className="rp-hunk-context">{context}</span> : null}
                </span>
              </div>,
            );
          } else {
            out.push(<Line key={i} hunk={row.hunk} index={row.index} hl={hl?.hljs ?? null} lang={lang} />);
          }
        }
        rows = out;
      }
    }

    return (
      <section className="rp-file" data-file={source.path} aria-label={source.path}>
        <div className="rp-file-head">
          <button type="button" className="rp-file-toggle" aria-expanded={open} aria-controls={bodyId} onClick={() => onToggle(source.path)} title={source.oldPath ? `${source.oldPath} → ${source.path}` : source.path}>
            <Icon name="alt-arrow-down" size={12} className="rp-chevron" />
            <PathLabel dir={dir} name={name} />
            <StatusTag status={source.status} />
          </button>
          <span className="rp-file-actions">
            {canLoadFull ? (
              <IconButton
                icon={full?.status === "loading" ? undefined : isFull ? "fold-vertical" : "document"}
                size={24}
                label={isFull ? "Show changes only" : "Load full file diff"}
                disabled={full?.status === "loading"}
                onClick={() => (isFull ? onChangesOnly(source.path) : onLoadFull(source))}
              >
                {full?.status === "loading" ? <Spinner size={12} label="Loading the full file" /> : undefined}
              </IconButton>
            ) : null}
            {source.status !== "deleted" ? <IconButton icon="folder-tree" size={24} label="Open in Files" onClick={() => openFile(source.path)} /> : null}
            <IconButton icon="copy" size={24} label="Copy path" onClick={() => onCopy(source.path)} />
          </span>
          {source.binary ? <span className="rp-files-tag">Binary</span> : <Totals additions={source.additions} deletions={source.deletions} />}
        </div>
        {open ? (
          <div ref={focusHorizontalOverflow} id={bodyId} className="rp-file-body" role="group" aria-label={`Changes in ${source.path}`} style={{ height: layout.height + BODY_PAD }}>
            <div className="rp-file-inner" style={{ height: layout.height, ["--cols" as string]: file.maxColumns, ["--num-w" as string]: `${numWidth}px` }}>
              <div className="rp-rows" style={{ transform: `translateY(${offset}px)` }}>
                {rows}
              </div>
            </div>
          </div>
        ) : null}
      </section>
    );
  },
  (a, b) => {
    if (a.hl !== b.hl) return false;
    if (a.section.file !== b.section.file || a.section.layout !== b.section.layout || a.section.open !== b.section.open || a.section.full !== b.section.full) return false;
    if (a.onToggle !== b.onToggle || a.onCopy !== b.onCopy || a.onLoadFull !== b.onLoadFull || a.onChangesOnly !== b.onChangesOnly) return false;
    if (!a.section.open) return true;
    // Same rows in view: nothing to redraw.
    const l = a.section.layout;
    const clamp = (y: number) => Math.max(0, Math.min(l.height, y));
    return l.indexAt(clamp(a.from)) === l.indexAt(clamp(b.from)) && l.indexAt(clamp(a.to)) === l.indexAt(clamp(b.to)) && (a.to <= 0) === (b.to <= 0);
  },
);

function hashId(s: string): string {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return (h >>> 0).toString(36);
}

// ───────────────────────────── one line ─────────────────────────────

const pairCache = new WeakMap<DiffHunk, Map<number, number>>();
const wordCache = new WeakMap<DiffLine, Ranges | null>();

/** The ranges to mark in a line, from its paired line in the hunk. Cached per line. */
function marks(hunk: DiffHunk, index: number): Ranges | null {
  const line = hunk.lines[index] as DiffLine;
  if (line.kind === "ctx") return null;
  const cached = wordCache.get(line);
  if (cached !== undefined) return cached;
  let pairs = pairCache.get(hunk);
  if (!pairs) {
    pairs = pairLines(hunk.lines);
    pairCache.set(hunk, pairs);
  }
  const partner = pairs.get(index);
  let result: Ranges | null = null;
  if (partner !== undefined) {
    const other = hunk.lines[partner] as DiffLine;
    const del = line.kind === "del" ? line : other;
    const add = line.kind === "del" ? other : line;
    const r = wordDiff(del.text, add.text);
    wordCache.set(del, r ? r.old : null);
    wordCache.set(add, r ? r.new : null);
    result = r ? (line.kind === "del" ? r.old : r.new) : null;
  } else {
    wordCache.set(line, null);
  }
  return result;
}

/** Unchanged lines carry no mark, so the plus and the minus stand out. */
const MARKER: Record<DiffLine["kind"], string> = { add: "+", del: "−", ctx: "" };

const tokenCache = new WeakMap<DiffLine, Token[] | null>();

/** A line's syntax tokens, highlighted the first time the line is drawn. */
function tokensOf(line: DiffLine, hl: Hljs | null, lang: string | undefined): Token[] | null {
  if (!hl || lang === undefined) return null;
  let tokens = tokenCache.get(line);
  if (tokens === undefined) {
    tokens = highlightLine(hl, line.text, lang);
    tokenCache.set(line, tokens);
  }
  return tokens;
}

const Line = memo(function Line({ hunk, index, hl, lang }: { hunk: DiffHunk; index: number; hl: Hljs | null; lang: string | undefined }) {
  const line = hunk.lines[index] as DiffLine;
  const ranges = marks(hunk, index);
  const tokens = tokensOf(line, hl, lang);
  let code: ReactNode = line.text;
  if (tokens || (ranges && ranges.length > 0)) {
    code = withMarks(line.text, tokens, ranges).map((p, k) =>
      p.mark ? (
        <mark key={k} className={p.scope ? `rp-word ${p.scope}` : "rp-word"}>
          {p.text}
        </mark>
      ) : p.scope ? (
        <span key={k} className={p.scope}>
          {p.text}
        </span>
      ) : (
        p.text
      ),
    );
  }
  return (
    <div className="rp-line" data-kind={line.kind}>
      <span className="rp-gutter">
        <span className="rp-num">{line.oldNo ?? ""}</span>
        <span className="rp-num">{line.newNo ?? ""}</span>
        <span className="rp-marker">{MARKER[line.kind]}</span>
      </span>
      <span className="rp-code">
        {code}
        {line.noNewline ? <span className="rp-nonl">No newline at end of file</span> : null}
      </span>
    </div>
  );
});
