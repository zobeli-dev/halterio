import { forwardRef, type HTMLAttributes } from "react";

/** Give long lines a keyboard stop while they can scroll. Observe the content
 * as well as the viewport for streamed code, font loads and wrapping changes. */
export function focusHorizontalOverflow(viewport: HTMLElement | null) {
  if (!viewport) return;
  const observer = new ResizeObserver(() => {
    if (viewport.scrollWidth > viewport.clientWidth) viewport.tabIndex = 0;
    else viewport.removeAttribute("tabindex");
  });
  // WebKit can focus the nested scroller without moving it on Left or Right.
  const pan = (event: KeyboardEvent) => {
    if (event.target !== viewport || event.defaultPrevented || event.isComposing ||
        event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    if (viewport.scrollWidth <= viewport.clientWidth) return;
    event.preventDefault();
    viewport.scrollLeft += event.key === "ArrowRight" ? 40 : -40;
  };
  viewport.addEventListener("keydown", pan);
  observer.observe(viewport);
  if (viewport.firstElementChild) observer.observe(viewport.firstElementChild);
  return () => {
    viewport.removeEventListener("keydown", pan);
    observer.disconnect();
  };
}

export interface ScrollAreaProps extends HTMLAttributes<HTMLDivElement> {
  /** Fade content out over a band at the bottom edge (the transcript's 24px band above the composer). */
  fadeBottom?: boolean | number;
  /** Same at the top edge. */
  fadeTop?: boolean | number;
}

/** A vertical scroller with the app's thin scrollbar and optional edge fades. */
export const ScrollArea = forwardRef<HTMLDivElement, ScrollAreaProps>(function ScrollArea(
  { fadeBottom, fadeTop, className, style, children, ...rest },
  ref,
) {
  const band = (v: boolean | number | undefined) => (v === true ? 24 : typeof v === "number" ? v : 0);
  return (
    <div
      ref={ref}
      className={`scroll-area${className ? ` ${className}` : ""}`}
      style={{ ...style, ["--fade-bottom" as string]: `${band(fadeBottom)}px`, ["--fade-top" as string]: `${band(fadeTop)}px` }}
      data-fade={fadeBottom || fadeTop ? "" : undefined}
      {...rest}
    >
      {children}
    </div>
  );
});
