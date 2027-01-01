import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { appViewport } from "../../app/viewport";
import { popoverPosition, tabEdge, tabStops, type Placement } from "./overlay";
import { Icon, type IconName } from "./Icon";

export type { Placement } from "./overlay";

export interface PopoverProps {
  open: boolean;
  onClose: () => void;
  /** The element the card hangs from. */
  anchor: RefObject<HTMLElement | null>;
  placement?: Placement;
  /** Fixed width in px (project 280, Run on 240, branch 320, checkout 224, picker 256). */
  width?: number;
  /** Gap to the anchor. Default 6. */
  offset?: number;
  className?: string;
  role?: string;
  ariaLabel?: string;
  /** Focus the card (or its first `[data-autofocus]`) on open. Default true. */
  autoFocus?: boolean;
  children: ReactNode;
}

/**
 * An anchored floating card: radius 12, 1px border, 4px inset, backdrop blur. Kept 8px
 * inside the viewport, flips when it would not fit. Closes on Escape and on a press
 * outside; focus returns to the anchor.
 */
export function Popover({ open, onClose, anchor, placement = "bottom-start", width, offset = 6, className, role = "dialog", ariaLabel, autoFocus = true, children }: PopoverProps) {
  const card = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLElement | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number; maxHeight: number } | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  const place = useCallback(() => {
    const a = anchor.current?.getBoundingClientRect();
    const el = card.current;
    if (!a || !el) return;
    const viewport = appViewport(window.innerHeight, window.visualViewport);
    setPos(popoverPosition(a, { width: el.offsetWidth, height: el.offsetHeight }, { ...viewport, width: window.innerWidth }, placement, offset));
  }, [anchor, placement, offset]);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    place();
    const el = card.current;
    const ro = el && typeof ResizeObserver !== "undefined" ? new ResizeObserver(place) : undefined;
    if (el && ro) ro.observe(el);
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    window.visualViewport?.addEventListener("resize", place);
    window.visualViewport?.addEventListener("scroll", place);
    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
      window.visualViewport?.removeEventListener("resize", place);
      window.visualViewport?.removeEventListener("scroll", place);
    };
  }, [open, place]);

  useLayoutEffect(() => {
    if (!open) return;
    const el = card.current;
    // A context menu can hang from a positioning span. Return to the real control.
    const previous = document.activeElement;
    trigger.current = anchor.current?.matches("button, a[href], [tabindex]") ? anchor.current : previous instanceof HTMLElement ? previous : null;
    return () => {
      if (el?.contains(document.activeElement) || document.activeElement === document.body) trigger.current?.focus({ preventScroll: true });
    };
  }, [open, anchor]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      const target = e.target as Node;
      if (card.current?.contains(target) || anchor.current?.contains(target)) return;
      // A nested popover (submenu) is a separate portal: do not treat it as outside.
      if (target instanceof Element && target.closest("[data-popover]")) return;
      closeRef.current();
    };
    document.addEventListener("pointerdown", onDown, true);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
    };
  }, [open, anchor]);

  useEffect(() => {
    if (!open || !autoFocus || !pos) return;
    const el = card.current;
    if (!el || el.contains(document.activeElement)) return;
    (el.querySelector<HTMLElement>("[data-autofocus]") ?? el).focus({ preventScroll: true });
  }, [open, autoFocus, pos]);

  if (!open) return null;
  const style: CSSProperties = {
    left: pos?.left ?? 0,
    top: pos?.top ?? 0,
    width,
    maxHeight: pos?.maxHeight,
    visibility: pos ? "visible" : "hidden",
  };
  return createPortal(
    <div
      ref={card}
      data-popover=""
      data-placement={placement}
      role={role}
      aria-label={ariaLabel}
      tabIndex={-1}
      onKeyDownCapture={(e) => {
        if (e.defaultPrevented || e.nativeEvent.isComposing || (e.target as Element).closest("[data-popover]") !== e.currentTarget) return;
        if (e.key === "Escape") e.preventDefault();
        else if (e.key !== "Tab" || (role !== "menu" && !tabEdge(tabStops(e.currentTarget), e.target as HTMLElement, e.shiftKey))) return;
        // Close only this layer. Let Tab continue from the trigger in the page's order.
        e.stopPropagation();
        trigger.current?.focus({ preventScroll: true });
        onClose();
      }}
      className={`popover frost-popover${className ? ` ${className}` : ""}`}
      style={style}
    >
      {children}
    </div>,
    // A native modal makes everything outside it inert, including body-level portals.
    anchor.current?.closest("dialog") ?? document.body,
  );
}

export type MenuItem =
  | {
      type?: "item";
      id?: string;
      label: ReactNode;
      icon?: IconName;
      /** Leading node instead of an icon (an agent mark, a status dot). */
      leading?: ReactNode;
      /** Trailing hint: a shortcut or a secondary fact. */
      hint?: ReactNode;
      description?: ReactNode;
      checked?: boolean;
      danger?: boolean;
      disabled?: boolean;
      onSelect?: () => void;
      /** Keep the menu open after selecting. */
      keepOpen?: boolean;
    }
  | { type: "separator" }
  | { type: "heading"; label: ReactNode };

export interface MenuProps extends Omit<PopoverProps, "children" | "role"> {
  items: MenuItem[];
  /** Shown when `items` is empty ("No projects yet."). */
  empty?: ReactNode;
  /** Extra content above the rows, e.g. a search field. */
  header?: ReactNode;
}

/**
 * A menu in a popover. Rows: padding 8 × 6, 10px gap, radius 7, 13px; hover and the
 * keyboard cursor paint `--selected`. Arrow keys, Home/End, Enter/Space; Escape closes.
 */
export function Menu({ items, empty, header, onClose, ...popover }: MenuProps) {
  const list = useRef<HTMLDivElement>(null);
  const first = items.findIndex((x) => (x.type === undefined || x.type === "item") && !x.disabled);
  const rows = () => Array.from(list.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]:not([aria-disabled="true"])') ?? []);
  const move = (delta: number | "first" | "last") => {
    const all = rows();
    if (all.length === 0) return;
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = delta === "first" ? 0 : delta === "last" ? all.length - 1 : (at + delta + all.length) % all.length;
    all[at < 0 && delta === -1 ? all.length - 1 : next]?.focus();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "ArrowDown") move(1);
    else if (e.key === "ArrowUp") move(-1);
    else if (e.key === "Home") move("first");
    else if (e.key === "End") move("last");
    else return;
    e.preventDefault();
  };
  return (
    <Popover {...popover} onClose={onClose} role="region" ariaLabel={popover.ariaLabel ?? "Actions"}>
      {header}
      <div ref={list} className="menu" role={items.length ? "menu" : "status"} aria-label={popover.ariaLabel} onKeyDown={onKeyDown}>
        {items.length === 0 && empty ? <div className="menu-empty">{empty}</div> : null}
        {items.map((item, i) => {
          if (item.type === "separator") return <div key={i} className="menu-separator" role="separator" />;
          if (item.type === "heading") {
            return (
              <div key={i} className="menu-heading">
                {item.label}
              </div>
            );
          }
          const select = () => {
            if (item.disabled) return;
            item.onSelect?.();
            if (!item.keepOpen) onClose();
          };
          return (
            <div
              key={item.id ?? i}
              role={item.checked === undefined ? "menuitem" : "menuitemradio"}
              aria-checked={item.checked}
              aria-disabled={item.disabled || undefined}
              tabIndex={-1}
              data-autofocus={i === first ? "" : undefined}
              className={`menu-item${item.danger ? " menu-item-danger" : ""}`}
              onClick={select}
              onPointerMove={(e) => e.currentTarget.focus({ preventScroll: true })}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  select();
                }
              }}
            >
              {item.leading ?? (item.icon ? <Icon name={item.icon} size={14} className="menu-item-icon" /> : null)}
              <span className="menu-item-text">
                <span className="menu-item-label truncate">{item.label}</span>
                {item.description ? <span className="menu-item-desc">{item.description}</span> : null}
              </span>
              {item.hint ? <span className="menu-item-hint">{item.hint}</span> : null}
              {item.checked ? <Icon name="check" size={12} className="menu-item-check" /> : null}
            </div>
          );
        })}
      </div>
    </Popover>
  );
}

export interface MenuButtonProps extends Omit<MenuProps, "open" | "onClose" | "anchor"> {
  /** Render the trigger. Spread `props` on a button; `open` is for the pressed style. */
  trigger: (props: { ref: RefObject<HTMLButtonElement | null>; onClick: () => void; "aria-haspopup": "menu"; "aria-expanded": boolean }, open: boolean) => ReactNode;
  onOpenChange?: (open: boolean) => void;
}

/** A trigger and its menu, with the open state kept here. */
export function MenuButton({ trigger, onOpenChange, ...menu }: MenuButtonProps) {
  const ref = useRef<HTMLButtonElement>(null);
  const [open, setOpenState] = useState(false);
  const setOpen = (next: boolean) => {
    setOpenState(next);
    onOpenChange?.(next);
  };
  return (
    <>
      {trigger({ ref, onClick: () => setOpen(!open), "aria-haspopup": "menu", "aria-expanded": open }, open)}
      <Menu {...menu} open={open} onClose={() => setOpen(false)} anchor={ref} />
    </>
  );
}
