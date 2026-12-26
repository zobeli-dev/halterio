// A file's text: a read view drawn in a window over fixed-height rows (an 8 MB log scrolls
// like a short file), and an editor that is a plain textarea beside a line-number gutter.
// Text is only ever text here: tokens become spans with a class, never markup.

import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { useStore } from "../../../lib/store";
import { highlighting, preloadLanguage } from "../../../lib/highlight";
import { highlightFile, languageFor, type Token } from "./highlight";

/** Row height in px: the code font's 12px on 20px lines. */
export const LINE = 20;
/** Rows drawn beyond the viewport on each side. */
const OVERSCAN = 30;

/** Line starts of a text, as offsets: line n (0-based) runs from `starts[n]` to the next start minus one. */
export function lineStarts(text: string): number[] {
  const starts = [0];
  for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) starts.push(i + 1);
  return starts;
}

function lineAt(text: string, starts: readonly number[], n: number): string {
  const start = starts[n] ?? 0;
  const next = starts[n + 1];
  return text.slice(start, next === undefined ? text.length : next - 1);
}

// ───────────────────────────── where the view was ─────────────────────────────

/** Where a file's view was when it last unmounted (switching sessions), in page memory only. */
export interface ViewSpot {
  top: number;
  /** The `line` it had been asked to show: a new ask wins over the remembered spot. */
  line?: number;
  /** The editor's selection. */
  selection?: readonly [number, number];
}

const MAX_SPOTS = 200;
const spots = new Map<string, ViewSpot>();

export function rememberSpot(key: string, spot: ViewSpot): void {
  spots.delete(key);
  spots.set(key, spot);
  if (spots.size > MAX_SPOTS) spots.delete(spots.keys().next().value as string);
}

export function recallSpot(key: string | undefined, line: number | undefined): ViewSpot | undefined {
  const spot = key !== undefined ? spots.get(key) : undefined;
  return spot && spot.line === line ? spot : undefined;
}

/**
 * The scroll position and height of a scroller, updated once per frame while it scrolls.
 * While its tab is hidden (`display: none`, a kept-mounted tab) it keeps the last position
 * it had, and puts the scroller back there when the tab shows again.
 */
export function useViewport(ref: RefObject<HTMLElement | null>): { top: number; height: number } {
  const [view, setView] = useState({ top: 0, height: 600 });
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    let frame = 0;
    let hidden = false;
    let lastTop = el.scrollTop;
    const read = () => {
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
      if (el.clientHeight === 0 && el.getClientRects().length === 0) {
        hidden = true;
        return;
      }
      if (hidden) {
        hidden = false;
        if (el.scrollTop !== lastTop) el.scrollTop = lastTop;
      }
      lastTop = el.scrollTop;
      setView((v) => (v.top === el.scrollTop && v.height === el.clientHeight ? v : { top: el.scrollTop, height: el.clientHeight }));
    };
    const onScroll = () => {
      if (frame === 0) frame = requestAnimationFrame(read);
    };
    read();
    el.addEventListener("scroll", onScroll, { passive: true });
    // Resizes (and showing again) read at once, before the frame paints.
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(read) : undefined;
    ro?.observe(el);
    return () => {
      el.removeEventListener("scroll", onScroll);
      ro?.disconnect();
      if (frame) cancelAnimationFrame(frame);
    };
  }, [ref]);
  return view;
}

const Line = memo(function Line({ text, tokens }: { text: string; tokens: readonly Token[] | null | undefined }) {
  if (!tokens) return <>{text}</>;
  return (
    <>
      {tokens.map((t, i) =>
        t.scope === undefined ? (
          <span key={i}>{t.text}</span>
        ) : (
          // highlight.js's own classes (`hljs-title function_`); files.css styles them only inside `.fx-code`.
          <span key={i} className={t.scope}>
            {t.text}
          </span>
        ),
      )}
    </>
  );
});

export interface CodeViewProps {
  path: string;
  text: string;
  /** Draw with colours (off for large files). */
  colour: boolean;
  /** 1-based line to bring into view and mark. */
  line?: number;
  label: string;
  /** Remember where the view was under this key, for when it mounts again. */
  spotKey?: string;
}

/** The read view. */
export function CodeView({ path, text, colour, line, label, spotKey }: CodeViewProps) {
  const scroller = useRef<HTMLDivElement>(null);
  const starts = useMemo(() => lineStarts(text), [text]);
  const language = languageFor(path);
  // The highlighter once this file's language is ready; the file is drawn plain until then.
  const hljs = useStore(highlighting, (h) => (language !== undefined && h?.languages.has(language) ? h.hljs : null));
  useEffect(() => {
    if (colour) preloadLanguage(language);
  }, [colour, language]);
  const tokens = useMemo(() => (colour && hljs ? highlightFile(hljs, text, path) : null), [colour, hljs, text, path]);
  const widest = useMemo(() => {
    let max = 0;
    for (let i = 0; i < starts.length; i++) max = Math.max(max, (starts[i + 1] ?? text.length + 1) - (starts[i] as number) - 1);
    return max;
  }, [starts, text.length]);
  const digits = String(starts.length).length;
  const view = useViewport(scroller);
  const first = Math.max(0, Math.floor(view.top / LINE) - OVERSCAN);
  const last = Math.min(starts.length, Math.ceil((view.top + view.height) / LINE) + OVERSCAN);

  // Bring the asked-for line into view once per ask; on mount, go back to where the view was.
  const shownLine = useRef<number | undefined>(undefined);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (!mounted.current) {
      mounted.current = true;
      const spot = recallSpot(spotKey, line);
      if (spot) {
        shownLine.current = line;
        el.scrollTop = spot.top;
        return;
      }
    }
    if (line === undefined || shownLine.current === line) return;
    shownLine.current = line;
    el.scrollTop = Math.max(0, (line - 1) * LINE - el.clientHeight / 3);
    // The spot is read once, on mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [line]);
  const topRef = useRef(0);
  topRef.current = view.top;
  useEffect(() => {
    if (spotKey === undefined) return;
    return () => rememberSpot(spotKey, { top: topRef.current, line: shownLine.current });
  }, [spotKey]);

  const rows = [];
  for (let n = first; n < last; n++) {
    rows.push(
      <div key={n} className="fx-line" style={{ top: n * LINE }} data-target={line === n + 1 || undefined}>
        <span className="fx-num" aria-hidden="true">
          {n + 1}
        </span>
        <span className="fx-text">
          <Line text={lineAt(text, starts, n)} tokens={tokens?.[n]} />
        </span>
      </div>,
    );
  }
  return (
    <div ref={scroller} className="fx-scroll fx-code" role="region" aria-label={label} tabIndex={0} style={{ ["--fx-digits" as string]: digits }}>
      <div className="fx-canvas" style={{ height: starts.length * LINE + 12, minWidth: `calc(${widest}ch + ${digits}ch + 48px)` }}>
        {rows}
      </div>
    </div>
  );
}

// ───────────────────────────── editor ─────────────────────────────

/** The indent a Tab inserts: the file's own (a tab, or its smallest run of leading spaces), else four spaces. */
export function indentUnit(text: string): string {
  let smallest = 0;
  for (const m of text.matchAll(/^([ \t]+)\S/gm)) {
    const lead = m[1] as string;
    if (lead.startsWith("\t")) return "\t";
    if (smallest === 0 || lead.length < smallest) smallest = lead.length;
    if (smallest === 2) break;
  }
  return smallest === 2 ? "  " : "    ";
}

function countLines(text: string): number {
  let n = 1;
  for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) n++;
  return n;
}

export interface EditorProps {
  value: string;
  onChange(value: string): void;
  onSave(): void;
  label: string;
  /** 1-based line to put the caret on (when the editor opens, and on each new ask). */
  line?: number;
  autoFocus?: boolean;
  /** Remember the caret and scroll under this key, for when it mounts again. */
  spotKey?: string;
}

/** The editor: a textarea (the browser's own undo, selection, IME and accessibility) with line numbers. */
export function Editor({ value, onChange, onSave, label, line, autoFocus, spotKey }: EditorProps) {
  const area = useRef<HTMLTextAreaElement>(null);
  const gutter = useRef<HTMLDivElement>(null);
  const lines = useMemo(() => countLines(value), [value]);
  const indent = useMemo(() => indentUnit(value), [value]);
  const view = useViewport(area);
  // After Escape, Tab leaves the editor (WAI-ARIA: a text area that takes Tab needs a way out).
  const tabLeaves = useRef(false);

  // On mount: back to the caret and scroll it had (switching sessions), or to the asked-for line.
  const shownLine = useRef<number | undefined>(undefined);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    const first = !mounted.current;
    mounted.current = true;
    const spot = first ? recallSpot(spotKey, line) : undefined;
    if (spot) {
      shownLine.current = line;
      if (spot.selection) el.setSelectionRange(spot.selection[0], spot.selection[1]);
      el.scrollTop = spot.top;
    } else if (line !== undefined && shownLine.current !== line) {
      shownLine.current = line;
      const starts = lineStarts(el.value);
      const at = starts[Math.min(line, starts.length) - 1] ?? 0;
      el.setSelectionRange(at, at);
      el.scrollTop = Math.max(0, (line - 1) * LINE - el.clientHeight / 3);
    }
    if (first && autoFocus) el.focus({ preventScroll: true });
    // The spot and autoFocus are read once, on mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [line]);
  const topRef = useRef(0);
  topRef.current = view.top;
  useLayoutEffect(() => {
    const el = area.current;
    if (!el || spotKey === undefined) return;
    return () => rememberSpot(spotKey, { top: topRef.current, line: shownLine.current, selection: [el.selectionStart, el.selectionEnd] });
  }, [spotKey]);

  const insert = useCallback((text: string) => {
    const el = area.current;
    if (!el) return;
    // execCommand keeps the browser's undo stack; setRangeText is the fallback.
    if (!document.execCommand?.("insertText", false, text)) {
      el.setRangeText(text, el.selectionStart, el.selectionEnd, "end");
      onChange(el.value);
    }
  }, [onChange]);

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "s") {
      e.preventDefault();
      onSave();
      return;
    }
    if (e.key === "Escape") {
      tabLeaves.current = true;
      return;
    }
    if (e.key === "Tab" && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && !tabLeaves.current) {
      e.preventDefault();
      insert(indent);
      return;
    }
    tabLeaves.current = false;
  };

  const first = Math.max(0, Math.floor(view.top / LINE) - OVERSCAN);
  const last = Math.min(lines, Math.ceil((view.top + view.height) / LINE) + OVERSCAN);
  const numbers = [];
  for (let n = first; n < last; n++) {
    numbers.push(
      <div key={n} className="fx-gutter-num" style={{ top: n * LINE }}>
        {n + 1}
      </div>,
    );
  }
  return (
    <div className="fx-editor fx-code" style={{ ["--fx-digits" as string]: String(lines).length }}>
      <div ref={gutter} className="fx-gutter" aria-hidden="true">
        <div className="fx-gutter-inner" style={{ height: lines * LINE + 12, transform: `translateY(${-view.top}px)` }}>
          {numbers}
        </div>
      </div>
      <textarea
        ref={area}
        className="fx-textarea"
        value={value}
        aria-label={label}
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        autoComplete="off"
        wrap="off"
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={onKeyDown}
        onBlur={() => {
          tabLeaves.current = false;
        }}
      />
    </div>
  );
}
