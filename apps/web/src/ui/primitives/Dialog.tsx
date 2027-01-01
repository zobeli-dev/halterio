import { useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { tabEdge, tabStops } from "./overlay";

export interface DialogProps {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  /** Body text: 13/19 muted. */
  children?: ReactNode;
  /** Buttons, right-aligned: ghost Cancel first, then the primary or danger action. Focus starts on the first that is not destructive. */
  actions?: ReactNode;
  width?: number;
  /** A self-contained picker supplies its own header and padding. */
  panel?: boolean;
}

/** A modal card: 360 wide, padding 20, radius 16, on the scrim; Escape and scrim press close. */
export function Dialog({ open, onClose, title, children, actions, width = 360, panel = false }: DialogProps) {
  const modal = useRef<HTMLDialogElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const titleId = useId();

  useLayoutEffect(() => {
    const dialog = modal.current;
    const el = card.current;
    if (!open || !dialog || !el) return;
    const previous = document.activeElement;
    // Let the browser make the background inert and order stacked dialogs.
    dialog.showModal();
    const stops = tabStops(el);
    // An explicit choice wins even if there is another field earlier in the dialog.
    (
      stops.find((item) => item.hasAttribute("data-autofocus")) ??
      stops.find((item) => item.matches("input, textarea, select")) ??
      stops.find((item) => item.matches(".dialog-actions button:not(.btn-danger)")) ??
      stops.find((item) => item.matches("button:not(.btn-danger)")) ??
      el
    ).focus();
    return () => {
      dialog.close();
      // React may have removed the portal before close() can restore focus.
      if (document.activeElement === document.body && previous instanceof HTMLElement) previous.focus({ preventScroll: true });
    };
  }, [open]);

  if (!open) return null;
  return createPortal(
    <dialog
      ref={modal}
      className="dialog-scrim"
      aria-labelledby={titleId}
      onPointerDown={(e) => {
        if (e.target !== e.currentTarget) return;
        e.preventDefault(); // Keep the press from moving focus away from the restored trigger.
        onClose();
      }}
      onCancel={(e) => {
        e.preventDefault(); // The owner decides when it is safe to close.
        e.stopPropagation();
        onClose();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") e.stopPropagation(); // Leave any drawer underneath open.
        if (e.key !== "Tab" || e.defaultPrevented || !card.current?.contains(e.target as Node)) return;
        const next = tabEdge(tabStops(card.current), e.target as HTMLElement, e.shiftKey);
        if (next) {
          e.preventDefault();
          next.focus();
        }
      }}
    >
      <div ref={card} tabIndex={-1} className={panel ? "dialog dialog-panel frost-popover" : "dialog frost-dialog"} style={{ width }}>
        <h2 id={titleId} className={panel ? "visually-hidden" : "dialog-title"}>
          {title}
        </h2>
        {panel ? children : children ? <div className="dialog-body">{children}</div> : null}
        {actions ? <div className="dialog-actions">{actions}</div> : null}
      </div>
    </dialog>,
    document.body,
  );
}
