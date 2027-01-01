// A windowed list over rows of known height. Only the rows near the viewport are in the
// DOM, each absolutely placed at its `top`, so 300 or 3,000 sessions cost the same to
// scroll. When the rows re-sort, the scroll position follows the rows that were on screen
// and each row glides from where it was (FLIP, 260ms).

import { forwardRef, useCallback, useImperativeHandle, useLayoutEffect, useReducer, useRef, type HTMLAttributes, type ReactNode } from "react";
import { ScrollArea } from "../primitives";
import { stableScrollDelta, visibleRange, type Row, type RowLayout } from "./model";

/** Extra px drawn above and below the viewport, so a fast scroll does not show blanks. */
const OVERSCAN = 240;
const GLIDE_MS = 260;
const GLIDE_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";
/** A row that would glide further than this just appears in place. */
const GLIDE_MAX = 900;

export interface VirtualListHandle {
  /** Scroll the least amount that brings a row fully into view. */
  ensureVisible(key: string): void;
  focus(): void;
  element(): HTMLDivElement | null;
}

export interface VirtualListProps extends Omit<HTMLAttributes<HTMLDivElement>, "children"> {
  layout: RowLayout;
  /**
   * Names what the list shows (search text, view options). Rows glide and the scroll
   * position is anchored only while this stays the same: a change of data, not of view.
   */
  layoutKey: string;
  /** Must return an element with `data-key={row.key}` and `style={{ top, height }}`. */
  renderRow: (row: Row) => ReactNode;
  /** Bottom fade band in px. */
  fade?: number;
}

const reducedMotion = (): boolean => typeof window !== "undefined" && "matchMedia" in window && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

export const VirtualList = forwardRef<VirtualListHandle, VirtualListProps>(function VirtualList({ layout, layoutKey, renderRow, fade, ...rest }, ref) {
  const scroller = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  // The window is derived from these during render; `bump` re-renders when it would change.
  const scrollTop = useRef(0);
  const viewport = useRef(0);
  const drawn = useRef<[number, number]>([0, 0]);
  const [, bump] = useReducer((n: number) => n + 1, 0);
  const layoutRef = useRef(layout);
  layoutRef.current = layout;

  const sync = useCallback(() => {
    const el = scroller.current;
    if (!el) return;
    scrollTop.current = el.scrollTop;
    viewport.current = el.clientHeight;
    const [start, end] = visibleRange(layoutRef.current.rows, scrollTop.current, viewport.current, OVERSCAN);
    if (start !== drawn.current[0] || end !== drawn.current[1]) bump();
  }, []);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    sync();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(sync);
    observer.observe(el);
    return () => observer.disconnect();
  }, [sync]);

  // After the rows changed: keep what was on screen where it was, then glide the rest.
  const previous = useRef<{ layout: RowLayout; layoutKey: string } | undefined>(undefined);
  useLayoutEffect(() => {
    const el = scroller.current;
    const box = inner.current;
    const prev = previous.current;
    if (!el || !box || prev?.layout === layout) return;
    previous.current = { layout, layoutKey };
    const before = scrollTop.current;
    const sameView = prev !== undefined && prev.layoutKey === layoutKey;
    const topOf = (key: string): number | undefined => {
      const i = layout.indexByKey.get(key);
      return i === undefined ? undefined : (layout.rows[i] as Row).top;
    };
    if (prev && !sameView && layout.matches) {
      // Start a new query at its first hit, even if the old list was scrolled far down.
      el.scrollTop = 0;
    } else if (prev && sameView && before > 0) {
      const [start, end] = visibleRange(prev.layout.rows, before, viewport.current);
      const delta = stableScrollDelta(prev.layout.rows.slice(start, end), topOf);
      if (delta !== 0) el.scrollTop = before + delta;
    }
    const after = el.scrollTop;
    if (prev && sameView && !reducedMotion()) {
      for (const node of box.querySelectorAll<HTMLElement>("[data-key]")) {
        const key = node.dataset.key as string;
        const was = prev.layout.indexByKey.get(key);
        const now = topOf(key);
        if (was === undefined || now === undefined) continue;
        const shift = (prev.layout.rows[was] as Row).top - before - (now - after);
        if (Math.abs(shift) < 1 || Math.abs(shift) > GLIDE_MAX || typeof node.animate !== "function") continue;
        for (const running of node.getAnimations()) running.cancel();
        node.animate([{ transform: `translateY(${shift}px)` }, { transform: "translateY(0)" }], { duration: GLIDE_MS, easing: GLIDE_EASING });
      }
    }
    sync();
  }, [layout, layoutKey, sync]);

  useImperativeHandle(
    ref,
    () => ({
      ensureVisible(key) {
        const el = scroller.current;
        const i = layoutRef.current.indexByKey.get(key);
        if (!el || i === undefined) return;
        const row = layoutRef.current.rows[i] as Row;
        // The first row of a group comes into view with its header.
        const above = layoutRef.current.rows[i - 1];
        const top = i === 0 ? 0 : above !== undefined && above.kind === "header" ? above.top : row.top;
        if (row.top < el.scrollTop) el.scrollTop = top;
        else if (row.top + row.height > el.scrollTop + el.clientHeight) el.scrollTop = row.top + row.height - el.clientHeight;
        else return;
        sync();
      },
      focus: () => scroller.current?.focus({ preventScroll: true }),
      element: () => scroller.current,
    }),
    [sync],
  );

  const [start, end] = visibleRange(layout.rows, scrollTop.current, viewport.current, OVERSCAN);
  drawn.current = [start, end];
  const rows: ReactNode[] = [];
  for (let i = start; i < end; i++) rows.push(renderRow(layout.rows[i] as Row));

  return (
    <ScrollArea ref={scroller} fadeBottom={fade} onScroll={sync} {...rest}>
      <div ref={inner} className="sb-vlist-inner" style={{ height: layout.height }} role="presentation">
        {rows}
      </div>
    </ScrollArea>
  );
});
