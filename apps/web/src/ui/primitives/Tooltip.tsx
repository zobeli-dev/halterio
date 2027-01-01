import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

export interface TooltipProps {
  label: ReactNode;
  side?: "top" | "bottom";
  /** Delay before showing, ms. Default 450. */
  delay?: number;
  children: ReactNode;
}

/**
 * Hover or focus hint: max width 320, padding 9 × 6, radius 6, 11px muted text on the
 * frosted popover surface. Wraps its child in an inline box (`display: contents` would
 * lose the rect).
 */
export function Tooltip({ label, side = "bottom", delay = 450, children }: TooltipProps) {
  const anchor = useRef<HTMLSpanElement>(null);
  const tip = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  const show = () => {
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setOpen(true), delay);
  };
  const hide = () => {
    clearTimeout(timer.current);
    setOpen(false);
    setPos(null);
  };
  useEffect(() => () => clearTimeout(timer.current), []);

  useLayoutEffect(() => {
    if (!open || !anchor.current || !tip.current) return;
    const a = (anchor.current.firstElementChild ?? anchor.current).getBoundingClientRect();
    const t = tip.current.getBoundingClientRect();
    const margin = 8;
    let top = side === "top" ? a.top - t.height - 6 : a.bottom + 6;
    if (top < margin) top = a.bottom + 6;
    if (top + t.height > window.innerHeight - margin) top = a.top - t.height - 6;
    const left = Math.min(Math.max(margin, a.left + a.width / 2 - t.width / 2), window.innerWidth - t.width - margin);
    setPos({ left, top });
  }, [open, side]);

  return (
    <span
      ref={anchor}
      className="tooltip-anchor"
      // Touch has no hover: a tap would leave the hint up. The keyboard still gets it
      // (focus-visible), a tap's focus does not.
      onPointerEnter={(e) => {
        if (e.pointerType === "mouse") show();
      }}
      onPointerLeave={hide}
      onPointerDown={hide}
      onFocus={(e) => {
        if ((e.target as Element).matches?.(":focus-visible") ?? true) show();
      }}
      onBlur={hide}
    >
      {children}
      {open && label
        ? createPortal(
            <div
              ref={tip}
              role="tooltip"
              className="tooltip frost-popover"
              style={{ left: pos?.left ?? 0, top: pos?.top ?? 0, visibility: pos ? "visible" : "hidden" }}
            >
              {label}
            </div>,
            anchor.current?.closest("dialog") ?? document.body,
          )
        : null}
    </span>
  );
}
