// Transcript: the conversation of one session. User bubbles, assistant markdown, tool
// groups that fold to one summary line, chips and cards. specs/theme-assets.md §3.5.
//
// How it stays fast and still:
//   - One row per entry (rows.ts). A row keeps its identity while its entry does, so a
//     streaming delta re-renders one row, and markdown re-parses only that row's tail.
//   - The window: a session opens on its last rows, and earlier ones mount in steps as the
//     reader nears the top. The window hangs on a row id, so rows arriving at either end
//     never unmount what is on screen.
//   - Scrolling: the view follows the end until the reader scrolls up. Whenever content
//     changes above the reader (earlier rows mount, history arrives, a group folds), the
//     first visible row is put back where it was.
//
// It also runs in the right pane: a side chat, and (with `subagentRef`) a subagent's
// transcript, read-only. A surface that hosts one marks its root `data-tr-scope`: Cmd/Ctrl+F
// then finds in the transcript whose scope has focus.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type ReactNode, type RefObject } from "react";
import { useBackend, useNow, useSessionView, useWorkspace } from "../../app/hooks";
import type { SessionHandle, TranscriptState } from "../../lib/backend/backend";
import { findSubagent } from "../../lib/model/subagents";
import { formatDuration } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { Button, EmptyState, ErrorBoundary, Icon, IconButton, ScrollArea, Spinner, Wings, toastError } from "../primitives";
import { CodeBlock } from "./CodeBlock";
import { hasBlocks, toMarkdown } from "./copy";
import { RowView } from "./Entry";
import { fileLinkTarget } from "./file-links";
import { HostLinkContext } from "../surfaces/cloud-screen/links";
import { useHostLinks } from "../surfaces/cloud-screen/useHostLinks";
import { CodeBlockContext, FileLinkContext, type FileLinks } from "./markdown/Markdown";
import { buildRows, findInRows, growWindow, locateMatch, totalMatches, trimWindow, windowStart, type FindHit, type Row } from "./rows";
import { TrContext, type TranscriptContext } from "./shared";
import { stressCount, stressEntries } from "./stress";
import { openFile } from "../surfaces/open";
import { linkPath } from "../surfaces/files/paths";
import { entryIcon } from "../surfaces/files/icons";
import { cleanHue, isKickoff, parseSpecies } from "../../lib/model/hive";
import { HiveGreeting } from "../hive/Greeting";
import { Starters } from "../hive/FirstJobs";
import { bugName } from "../hive/logic";
import { threadBug } from "../../lib/model/hive-threads";
import "./transcript.css";

/** Mount earlier rows when the reader is within this many pixels of the first mounted one. */
const GROW_WITHIN = 1400;
/** The jump pill shows beyond this distance from the end (shell.rs:12356). */
const AWAY_BEYOND = 320;

export interface TranscriptProps {
  chatId: string;
  /**
   * Show this subagent of the session instead (a tool part's `subagentRef`): its own doc,
   * live and read-only. Its spawn chips do not open further tabs.
   */
  subagentRef?: string;
  /** The scroller's accessible name. Default "Session transcript". */
  label?: string;
}

export function Transcript({ chatId, subagentRef, label = "Session transcript" }: TranscriptProps) {
  const backend = useBackend();
  const handle = backend.session(chatId);
  const source = useMemo(() => (subagentRef !== undefined ? backend.subagentTranscript(chatId, subagentRef) : handle.transcript), [backend, handle, chatId, subagentRef]);
  const state = useStore(source);
  const view = useSessionView(chatId);
  const nested = subagentRef !== undefined;
  /** What this transcript is, in its loading and unavailable states. */
  const noun = nested ? "subagent" : "session";

  const entries = useMemo(() => {
    const pad = stressCount();
    return pad > 0 ? [...stressEntries(pad, state.entries[0]?.createdAt ?? Date.now()), ...state.entries] : state.entries;
  }, [state.entries]);
  const rows = useMemo(() => buildRows(entries, state.pendingSends), [entries, state.pendingSends]);
  const [anchorId, setAnchorId] = useState<string | null>(null);
  const start = windowStart(rows, anchorId);
  const shown = useMemo(() => rows.slice(start), [rows, start]);

  const root = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const scroll = useFollow({ scroller, column, list, rows, start, setAnchorId, ready: state.phase === "ready" });

  const [finding, setFinding] = useState(false);
  const find = useFind({ rows, start, list, scroller, setAnchorId, scroll, open: finding });

  // Cmd/Ctrl+F finds in the session: the browser's own find cannot see rows that are not mounted.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "f") return;
      // Covered by an expanded right pane (the shell makes it inert): the browser's find is
      // the one that can see what is on screen.
      if (scroller.current?.closest("[inert]")) return;
      // A second press, from our field, hands over to the browser's find.
      if (document.activeElement instanceof HTMLElement && document.activeElement.dataset.trFind !== undefined) return;
      if (!ownsFind(root.current, document.activeElement)) return;
      e.preventDefault();
      setFinding(true);
      requestAnimationFrame(() => {
        const input = root.current?.querySelector<HTMLInputElement>("[data-tr-find]");
        input?.focus();
        input?.select();
      });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const context = useMemo<TranscriptContext>(
    () => ({ backend, chatId, hostDeviceId: view?.deviceId ?? "", hostName: state.hostName }),
    [backend, chatId, view?.deviceId, state.hostName],
  );

  // Files a reply links to open in the session's Files surface (docs/design/file-chips.md).
  const cwd = view?.chat.cwd;
  const fileLinks = useMemo<FileLinks>(
    () => ({
      // Only a link that can open is a button; the rest stay words (`~/x`, `..` past the top).
      isFile: (href) => {
        const target = fileLinkTarget(href);
        return target !== undefined && linkPath(target.path, cwd) !== undefined;
      },
      open: (href) => {
        const target = fileLinkTarget(href);
        return target !== undefined && openFile(target.path, { chatId, cwd, ...(target.line !== undefined ? { line: target.line } : {}) });
      },
      chip: (href) => {
        const target = fileLinkTarget(href);
        if (target === undefined) return {};
        return { icon: <Icon name={entryIcon({ kind: "file", path: target.path })} size={14} />, ...(target.line !== undefined ? { line: target.line } : {}) };
      },
    }),
    [chatId, cwd],
  );

  // Its localhost links, when it runs on a Cloud computer.
  const hostLinks = useHostLinks(chatId, view?.deviceId);

  const onCopy = (e: ClipboardEvent<HTMLDivElement>) => {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) return;
    const range = selection.getRangeAt(0);
    const root = column.current;
    const common = range.commonAncestorContainer;
    if (!root || !root.contains(common)) return;
    const element = common.nodeType === Node.ELEMENT_NODE ? (common as Element) : common.parentElement;
    // Inside one code block or one line, the browser's copy is already right.
    if (!element || element.closest("pre, input, textarea")) return;
    let fragment: Node = range.cloneContents();
    // A fragment loses the element it was cut from: give list items and table rows theirs back.
    const holder = element.closest("ol, ul, table");
    if (holder && holder.tagName !== "UL") {
      const wrap = document.createElement(holder.tagName === "OL" ? "ol" : "table");
      wrap.appendChild(fragment);
      const outer = document.createDocumentFragment();
      outer.appendChild(wrap);
      fragment = outer;
    }
    if (!hasBlocks(fragment)) return;
    const markdown = toMarkdown(fragment);
    if (markdown === "") return;
    e.clipboardData.setData("text/plain", markdown);
    e.preventDefault();
  };

  const working = view?.indicator === "working";
  // A bug with nothing to read yet shows its face and name (src/ui/hive/Greeting.tsx).
  const bug = useWorkspace((ws) => (nested ? undefined : ws.hive.find((b) => b.sessionId === chatId)));
  // H13: one of a bug's other conversations greets with the bug's face (threads.rs `render_thread_greeting`).
  const threadOf = useWorkspace((ws) => {
    if (nested) return undefined;
    const id = threadBug(ws, chatId);
    const b = id !== undefined ? ws.hive.find((x) => x.sessionId === id) : undefined;
    const s = id !== undefined ? ws.byId.get(id) : undefined;
    return b && s ? `${b.species} ${b.hue ?? ""}\n${bugName(s)}` : undefined;
  });
  const greeting =
    bug && view && state.phase === "ready"
      ? {
          species: bug.species,
          hue: bug.hue,
          name: bugName(view),
          settingUp: entries.some((e) => e.role === "user" && e.parts.some((p) => p.kind === "text" && isKickoff(p.text))),
        }
      : threadOf !== undefined && state.phase === "ready"
        ? { species: parseSpecies(threadOf.split(/[ \n]/)[0]), hue: cleanHue(Number(threadOf.split("\n")[0]?.split(" ")[1] || NaN)), name: threadOf.split("\n").slice(1).join("\n"), settingUp: false, conversation: true }
        : undefined;
  return (
    <TrContext.Provider value={context}>
      <CodeBlockContext.Provider value={CodeBlock}>
      <FileLinkContext.Provider value={fileLinks}>
      <HostLinkContext.Provider value={hostLinks}>
        <div className="tr" ref={root} onCopy={onCopy}>
          <Notices state={state} handle={handle} noun={noun} />
          <ScrollArea ref={scroller} className="tr-scroll" fadeBottom onScroll={scroll.onScroll} tabIndex={0} role="region" aria-label={label}>
            <div className="tr-column" ref={column}>
              {state.phase === "loading" ? (
                <div className="tr-center" role="status">
                  <Spinner label={`Loading the ${noun}`} />
                  <span>Loading the {noun}…</span>
                </div>
              ) : state.phase === "unavailable" ? (
                <Unavailable state={state} handle={handle} noun={noun} />
              ) : (
                <>
                  {start > 0 ? (
                    <button type="button" className="tr-note tr-earlier" onClick={() => setAnchorId(growWindow(rows, start))} data-nocopy="">
                      Show earlier messages
                    </button>
                  ) : state.historyPending ? (
                    <div className="tr-note" role="status" data-nocopy="">
                      <Spinner size={11} label="Loading" />
                      Loading earlier messages…
                    </div>
                  ) : null}
                  <div className="tr-rows" ref={list}>
                    {shown.map((row) => (
                      <ErrorBoundary key={row.id} what="this message" compact>
                        <RowView row={row} nested={nested} />
                      </ErrorBoundary>
                    ))}
                  </div>
                  {rows.length === 0 && !state.historyPending ? (
                    greeting ? (
                      <HiveGreeting species={greeting.species} hue={greeting.hue} name={greeting.name} settingUp={greeting.settingUp} conversation={"conversation" in greeting} />
                    ) : (
                      <div className="tr-note">{nested ? "Nothing yet." : "Send a message to start."}</div>
                    )
                  ) : null}
                  {/* H18: its template's first jobs, under its first reply. */}
                  {bug && view && state.phase === "ready" ? <Starters handle={handle} view={view} template={bug.template} state={state} /> : null}
                </>
              )}
              {greeting && rows.length === 0 ? null : subagentRef !== undefined ? (
                <SubagentStrip handle={handle} subagentRef={subagentRef} />
              ) : (
                <StatusStrip handle={handle} working={working} failed={view?.indicator === "errored"} startedAt={view?.session?.startedAt} />
              )}
            </div>
          </ScrollArea>
          {scroll.away ? (
            <button type="button" className="tr-to-bottom frost-popover" onClick={scroll.toEnd}>
              <span aria-hidden="true">↓</span> Scroll to bottom
            </button>
          ) : null}
          {finding ? (
            <FindBar
              find={find}
              onClose={() => {
                setFinding(false);
                scroller.current?.focus({ preventScroll: true });
              }}
            />
          ) : null}
        </div>
      </HostLinkContext.Provider>
      </FileLinkContext.Provider>
      </CodeBlockContext.Provider>
    </TrContext.Provider>
  );
}

// ───────────────────────────── following the end ─────────────────────────────

interface Follow {
  onScroll: () => void;
  toEnd: () => void;
  /** Stop following and hold this row `offset` pixels below the top edge. */
  hold: (rowId: string, offset: number) => void;
  away: boolean;
}

function useFollow({
  scroller,
  column,
  list,
  rows,
  start,
  setAnchorId,
  ready,
}: {
  scroller: RefObject<HTMLDivElement | null>;
  column: RefObject<HTMLDivElement | null>;
  list: RefObject<HTMLDivElement | null>;
  rows: readonly Row[];
  start: number;
  setAnchorId: (id: string | null) => void;
  ready: boolean;
}): Follow {
  /** Following the end. */
  const pinned = useRef(true);
  /** The scroll position we last saw or set: a smaller one since means the reader scrolled up. */
  const lastTop = useRef(0);
  /** The first visible row and where it sits, while not following. */
  const kept = useRef<{ id: string; offset: number } | null>(null);
  const [away, setAway] = useState(false);
  const latest = useRef({ rows, start });
  latest.current = { rows, start };

  const rowElement = useCallback(
    (id: string) => list.current?.querySelector<HTMLElement>(`:scope > [data-row="${CSS.escape(id)}"]`) ?? null,
    [list],
  );

  /** Remember the first row that reaches below the top edge. */
  const capture = useCallback(() => {
    const el = scroller.current;
    const items = list.current?.children;
    if (!el || !items || items.length === 0) return;
    const top = el.scrollTop;
    let lo = 0;
    let hi = items.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      const item = items[mid] as HTMLElement;
      if (item.offsetTop + item.offsetHeight > top) hi = mid;
      else lo = mid + 1;
    }
    const item = items[lo] as HTMLElement;
    const id = item.dataset.row;
    if (id !== undefined) kept.current = { id, offset: item.offsetTop - top };
  }, [scroller, list]);

  /** Put the view back: at the end while following, else with the kept row where it was. */
  const restore = useCallback(() => {
    const el = scroller.current;
    if (!el) return;
    const top = el.scrollTop;
    if (Math.abs(top - lastTop.current) > 0.5) {
      // The reader scrolled and the scroll event has not come yet: go with them, not against.
      if (!pinned.current) {
        if (kept.current) kept.current.offset += lastTop.current - top;
      } else if (top < lastTop.current - 1 && el.scrollHeight - top - el.clientHeight > 1) {
        pinned.current = false;
        capture();
      }
    }
    if (pinned.current) {
      const end = el.scrollHeight - el.clientHeight;
      if (Math.abs(el.scrollTop - end) > 0.5) el.scrollTop = end;
    } else if (kept.current) {
      const row = rowElement(kept.current.id);
      if (row) {
        const want = row.offsetTop - kept.current.offset;
        if (Math.abs(el.scrollTop - want) > 0.5) el.scrollTop = want;
      }
    }
    lastTop.current = el.scrollTop;
  }, [scroller, rowElement, capture]);

  const grow = useCallback(() => {
    const { rows: all, start: from } = latest.current;
    if (from > 0) setAnchorId(growWindow(all, from));
  }, [setAnchorId]);

  /** Back at the end: let go of the rows far above, so a long session stays light. */
  const trim = useCallback(() => {
    const { rows: all, start: from } = latest.current;
    const anchor = trimWindow(all, from);
    if (anchor !== undefined) setAnchorId(anchor);
  }, [setAnchorId]);

  const onScroll = useCallback(() => {
    const el = scroller.current;
    if (!el) return;
    const top = el.scrollTop;
    const distance = el.scrollHeight - top - el.clientHeight;
    if (top < lastTop.current - 1) {
      if (distance > 1) pinned.current = false;
    } else if (distance <= 48) {
      if (!pinned.current) trim();
      pinned.current = true;
    }
    lastTop.current = top;
    if (!pinned.current) capture();
    setAway(distance > AWAY_BEYOND);
    if (top < GROW_WITHIN) grow();
  }, [scroller, capture, grow, trim]);

  // Pin the window to a row as soon as there is one, so rows added below never slide it.
  const firstId = rows[start]?.id ?? null;
  useLayoutEffect(() => {
    if (firstId !== null) setAnchorId(firstId);
  }, [firstId, setAnchorId]);

  // The reader's own message always brings the view to the end.
  const lastRow = rows[rows.length - 1];
  const lastOwn = lastRow?.kind === "user" && lastRow.pending ? lastRow.id : undefined;
  const seenOwn = useRef<string | undefined>(undefined);
  if (lastOwn !== seenOwn.current) {
    seenOwn.current = lastOwn;
    if (lastOwn !== undefined) pinned.current = true;
  }

  // After every render that changed the rows: put the view back, then mount more if the
  // reader is near the top of what is mounted (or it does not fill the view yet).
  useLayoutEffect(() => {
    restore();
    const el = scroller.current;
    if (el && ready && el.scrollTop < GROW_WITHIN && !pinned.current) grow();
    else if (el && ready && el.scrollHeight <= el.clientHeight + 200) grow();
    else if (pinned.current) trim();
  }, [rows, start, ready, restore, grow, trim, scroller]);

  // Sizes also change with no render here: a group opens, a code block wraps, the pane resizes.
  useEffect(() => {
    const el = scroller.current;
    const content = column.current;
    if (!el || !content || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      restore();
      const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
      setAway(distance > AWAY_BEYOND);
    });
    observer.observe(el);
    observer.observe(content);
    return () => observer.disconnect();
  }, [scroller, column, restore]);

  const toEnd = useCallback(() => {
    pinned.current = true;
    restore();
    setAway(false);
    trim();
  }, [restore, trim]);

  const hold = useCallback(
    (rowId: string, offset: number) => {
      pinned.current = false;
      kept.current = { id: rowId, offset };
      restore();
    },
    [restore],
  );

  return { onScroll, toEnd, hold, away };
}

// ───────────────────────────── states ─────────────────────────────

/** What stands between the reader and a live session: offline, asleep, reconnecting. */
/** The backend's sentence about loading, about the subagent when that is what loads. */
function errorText(state: TranscriptState, noun: "session" | "subagent"): string | undefined {
  const message = state.error?.message;
  return noun === "subagent" ? message?.replace(/^Couldn’t load the session\b/, "Couldn’t load the subagent") : message;
}

function Notices({ state, handle, noun }: { state: TranscriptState; handle: SessionHandle; noun: "session" | "subagent" }) {
  if (state.phase !== "ready") return null;
  let body: ReactNode = null;
  if (state.hostWaking) {
    body = (
      <>
        <Spinner size={12} label="Waking" />
        <span>Waking the Cloud computer…</span>
      </>
    );
  } else if (state.hostPresence === "asleep") {
    body = (
      <>
        <Icon name="cloud" size={14} />
        <span>This session’s Cloud computer is asleep — it wakes when you send</span>
        <Button size="sm" variant="subtle" onClick={() => handle.wakeHost().catch(toastError)}>
          Wake
        </Button>
      </>
    );
  } else if (state.hostOffline && state.hostPresence === "offline") {
    body = (
      <>
        <Icon name="wifi-off" size={14} />
        <span>{state.hostName} is offline — showing what was loaded</span>
      </>
    );
  } else if (state.error) {
    body = (
      <>
        <Wings mono label="Reconnecting" />
        <span>{errorText(state, noun)}</span>
      </>
    );
  }
  if (body === null) return null;
  return (
    <div className="tr-notices">
      <div className="tr-banner" role="status" data-tone={state.hostWaking || state.hostPresence === "asleep" ? "neutral" : "warning"}>
        {body}
      </div>
    </div>
  );
}

function Unavailable({ state, handle, noun }: { state: TranscriptState; handle: SessionHandle; noun: "session" | "subagent" }) {
  if (state.hostWaking) {
    return (
      <div className="tr-center" role="status">
        <Spinner label="Waking the Cloud computer" />
        <span>Waking the Cloud computer…</span>
      </div>
    );
  }
  if (state.hostPresence === "asleep") {
    return (
      <EmptyState
        title="This session’s Cloud computer is asleep"
        description={`It wakes when you send a message. Wake it now to read the ${noun}.`}
        action={
          <Button variant="primary" onClick={() => handle.wakeHost().catch(toastError)}>
            Wake the Cloud computer
          </Button>
        }
      />
    );
  }
  if (state.hostOffline && state.hostPresence !== "unknown") {
    return <EmptyState title={`${state.hostName} is offline`} description={`This ${noun} will load when that computer is back online.`} />;
  }
  if (state.hostPresence === "unknown" && !state.error) {
    return (
      <div className="tr-center" role="status">
        <Spinner label={`Loading the ${noun}`} />
      </div>
    );
  }
  return <EmptyState title={`Couldn’t load the ${noun}`} description={errorText(state, noun)} />;
}

/** The working line's words, one every seven seconds (transcript.rs:2465-2490). */
const WORKING_WORDS = ["Thinking", "Pondering", "Scheming", "Brewing", "Weaving", "Tinkering", "Musing", "Composing", "Sifting", "Untangling", "Distilling", "Sketching", "Plotting", "Riffing", "Combobulating", "Percolating", "Marinating", "Noodling", "Puzzling", "Conjuring", "Halterioing"];

/** 24px under the last row, always there so nothing moves when it fills. */
function StatusStrip({ handle, working, failed, startedAt }: { handle: SessionHandle; working: boolean; failed: boolean; startedAt?: number }) {
  const activity = useStore(handle.activity);
  return (
    <div className="tr-strip" role="status" data-nocopy="">
      {activity.stopping ? (
        "Stopping…"
      ) : working ? (
        <WorkingLine startedAt={activity.turnStartedAt ?? startedAt} />
      ) : activity.sending ? (
        <span className="tr-working">
          <Wings size="square" />
          <span>Sending…</span>
        </span>
      ) : failed ? (
        <span className="tr-strip-failed">Run failed</span>
      ) : null}
    </div>
  );
}

/** A subagent's line: working while its spawn chip in the session says it runs. */
function SubagentStrip({ handle, subagentRef }: { handle: SessionHandle; subagentRef: string }) {
  const spawn = useStore(handle.transcript, (t) => findSubagent(t.entries, subagentRef), (a, b) => a?.status === b?.status && a?.spawnedAt === b?.spawnedAt);
  return (
    <div className="tr-strip" role="status" data-nocopy="">
      {spawn?.status === "running" ? <WorkingLine startedAt={spawn.spawnedAt} /> : spawn?.status === "failed" ? <span className="tr-strip-failed">Subagent failed</span> : null}
    </div>
  );
}

/**
 * Whether Cmd/Ctrl+F belongs to this transcript. One inside a surface's `data-tr-scope`
 * takes it while focus is in that scope; the session's own transcript takes it unless
 * focus is in such a scope.
 */
function ownsFind(own: HTMLElement | null, focused: Element | null): boolean {
  if (!own) return false;
  const scope = own.closest("[data-tr-scope]");
  if (scope) return focused !== null && scope.contains(focused);
  return !focused?.closest("[data-tr-scope]");
}

function WorkingLine({ startedAt }: { startedAt?: number }) {
  const now = useNow(1000);
  const elapsed = startedAt !== undefined ? Math.max(0, now - startedAt) : 0;
  const word = WORKING_WORDS[Math.floor(elapsed / 7000) % WORKING_WORDS.length];
  return (
    <span className="tr-working">
      <Wings size="square" />
      <span>
        <span className="tr-shimmer">{word}</span>
        {startedAt !== undefined ? <span> · {formatDuration(elapsed)}</span> : null}
      </span>
    </span>
  );
}

// ───────────────────────────── find in session ─────────────────────────────

interface Find {
  query: string;
  setQuery: (q: string) => void;
  total: number;
  /** 0-based position over all matches; -1 with none. */
  current: number;
  step: (by: 1 | -1) => void;
}

const HIGHLIGHT_ALL = "tr-find";
const HIGHLIGHT_CURRENT = "tr-find-current";
const MAX_RANGES = 2000;

function rangesIn(root: HTMLElement, needle: string, out: Range[]): Range[] {
  const own: Range[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (node) => (node.parentElement?.closest("[data-nocopy], button") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  for (let node = walker.nextNode(); node !== null && out.length + own.length < MAX_RANGES; node = walker.nextNode()) {
    const text = (node.nodeValue ?? "").toLowerCase();
    for (let at = text.indexOf(needle); at >= 0; at = text.indexOf(needle, at + needle.length)) {
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + needle.length);
      own.push(range);
    }
  }
  return own;
}

function useFind({
  rows,
  start,
  list,
  scroller,
  setAnchorId,
  scroll,
  open,
}: {
  rows: readonly Row[];
  start: number;
  list: RefObject<HTMLDivElement | null>;
  scroller: RefObject<HTMLDivElement | null>;
  setAnchorId: (id: string | null) => void;
  scroll: Follow;
  open: boolean;
}): Find {
  const [query, setQueryState] = useState("");
  const [current, setCurrent] = useState(0);
  /** Bumped by a step or a new query: only then does the view move to the match. */
  const [jump, setJump] = useState(0);
  const needle = open ? query.trim().toLowerCase() : "";
  const hits = useMemo<FindHit[]>(() => (needle === "" ? [] : findInRows(rows, needle)), [rows, needle]);
  const total = totalMatches(hits);
  const position = total === 0 ? -1 : Math.min(current, total - 1);
  const jumped = useRef(-1);
  const { hold } = scroll;

  const setQuery = useCallback((q: string) => {
    setQueryState(q);
    // A new query starts from its newest match: the end is where the reader is.
    setCurrent(Number.MAX_SAFE_INTEGER);
    setJump((n) => n + 1);
  }, []);

  const step = useCallback(
    (by: 1 | -1) => {
      if (total === 0) return;
      setCurrent(((position < 0 ? 0 : position) + by + total) % total);
      setJump((n) => n + 1);
    },
    [total, position],
  );

  useLayoutEffect(() => {
    const registry = typeof CSS !== "undefined" && "highlights" in CSS ? CSS.highlights : undefined;
    const container = list.current;
    if (!registry || !container || needle === "" || position < 0) return;
    const located = locateMatch(hits, position);
    if (!located) return;
    // Bring the match's row into the window first; this effect runs again once it is mounted.
    if (located.hit.index < start) {
      setAnchorId(rows[Math.max(0, located.hit.index - 2)]?.id ?? null);
      return;
    }
    const all: Range[] = [];
    let target: Range | undefined;
    let targetRow: HTMLElement | null = null;
    for (const hit of hits) {
      if (hit.index < start) continue;
      const row = container.querySelector<HTMLElement>(`:scope > [data-row="${CSS.escape(hit.rowId)}"]`);
      if (!row) continue;
      const own = rangesIn(row, needle, all);
      if (hit === located.hit) {
        targetRow = row;
        target = own[Math.min(located.within, own.length - 1)];
      }
      all.push(...own);
    }
    registry.set(HIGHLIGHT_ALL, new Highlight(...all));
    if (target) registry.set(HIGHLIGHT_CURRENT, new Highlight(target));
    else registry.delete(HIGHLIGHT_CURRENT);

    if (jumped.current !== jump && targetRow) {
      jumped.current = jump;
      const el = scroller.current;
      if (el) {
        const view = el.getBoundingClientRect();
        const rect = (target ?? targetRow).getBoundingClientRect();
        // Hold the row so that the match sits a third of the way down.
        const rowTop = targetRow.getBoundingClientRect().top;
        hold(located.hit.rowId, view.height / 3 - (rect.top - rowTop));
      }
    }
    return () => {
      registry.delete(HIGHLIGHT_ALL);
      registry.delete(HIGHLIGHT_CURRENT);
    };
  }, [hits, position, needle, start, rows, jump, list, scroller, setAnchorId, hold]);

  return { query, setQuery, total, current: position, step };
}

function FindBar({ find, onClose }: { find: Find; onClose: () => void }) {
  const none = find.query.trim() !== "" && find.total === 0;
  return (
    <div
      className="tr-find frost-popover"
      role="search"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <Icon name="magnifer" size={14} />
      <input
        data-tr-find=""
        type="text"
        role="searchbox"
        aria-label="Find in session"
        placeholder="Find in session"
        autoComplete="off"
        spellCheck={false}
        value={find.query}
        onChange={(e) => find.setQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            find.step(e.shiftKey ? -1 : 1);
          }
        }}
      />
      <span className="tr-find-count" aria-live="polite" data-none={none || undefined}>
        {find.query.trim() === "" ? "" : none ? "No results" : `${find.current + 1} of ${find.total}`}
      </span>
      <IconButton icon="alt-arrow-up" label="Previous match" size={24} disabled={find.total === 0} onClick={() => find.step(-1)} />
      <IconButton icon="alt-arrow-down" label="Next match" size={24} disabled={find.total === 0} onClick={() => find.step(1)} />
      <IconButton icon="close" label="Close" size={24} onClick={onClose} />
    </div>
  );
}
