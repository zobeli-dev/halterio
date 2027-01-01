/** Recheck on each Tab. For instance, submitting a commit disables the field and the action. */
export function tabStops(container: HTMLElement): HTMLElement[] {
  const controls = container.querySelectorAll<HTMLElement>("a[href], button, input, textarea, select, summary, [tabindex], [contenteditable=true]");
  return Array.from(controls).filter(
    (el) =>
      el.tabIndex >= 0 &&
      !el.matches(":disabled") &&
      !el.closest("[hidden], [inert]") &&
      el.getClientRects().length > 0 &&
      getComputedStyle(el).visibility === "visible",
  );
}

/** Leave Tab alone between controls. At an edge a dialog wraps and a popover closes. */
export function tabEdge<T>(stops: readonly T[], current: T, backwards: boolean): T | undefined {
  const index = stops.indexOf(current);
  if (index >= 0 && (backwards ? index > 0 : index < stops.length - 1)) return undefined;
  // A preview with no controls keeps the card itself focused.
  return (backwards ? stops.at(-1) : stops[0]) ?? current;
}

export type Placement = "bottom-start" | "bottom-end" | "top-start" | "top-end" | "right-start";

/** Fixed coordinates use the layout viewport. A software keyboard can shrink and offset the visible part. */
export function popoverPosition(
  anchor: Pick<DOMRect, "top" | "bottom" | "left" | "right">,
  card: { width: number; height: number },
  viewport: { top: number; width: number; height: number },
  placement: Placement,
  offset: number,
): { left: number; top: number; maxHeight: number } {
  const margin = 8;
  const start = viewport.top + margin;
  const end = viewport.top + viewport.height - margin;
  const right = viewport.width - margin;
  let left: number;
  let top: number;
  if (placement === "right-start") {
    left = anchor.right + offset;
    top = anchor.top - 4;
    if (left + card.width > right) left = anchor.left - card.width - offset;
  } else {
    left = placement.endsWith("end") ? anchor.right - card.width : anchor.left;
    const below = anchor.bottom + offset;
    const above = anchor.top - offset - card.height;
    const fitsBelow = below + card.height <= end;
    const fitsAbove = above >= start;
    const useTop = placement.startsWith("top") ? fitsAbove || !fitsBelow : !fitsBelow && fitsAbove;
    top = useTop ? above : below;
  }
  return {
    left: Math.max(margin, Math.min(left, right - card.width)),
    top: Math.max(start, Math.min(top, end - card.height)),
    maxHeight: Math.max(0, end - start),
  };
}
