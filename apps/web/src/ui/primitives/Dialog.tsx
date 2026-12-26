import { useEffect, useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";

export interface DialogProps {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  /** Body text: 13/19 muted. */
  children?: ReactNode;
  /** Buttons, right-aligned: ghost Cancel first, then the primary or danger action. Focus starts on the first that is not destructive. */
  actions?: ReactNode;
  width?: number;
}

/** A modal card: 360 wide, padding 20, radius 16, on the scrim; Escape and scrim press close. */
export function Dialog({ open, onClose, title, children, actions, width = 360 }: DialogProps) {
  const card = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const el = card.current;
    // A field first; else the safe button (Cancel), never the destructive one.
    (
      el?.querySelector<HTMLElement>("[data-autofocus], input, textarea") ??
      el?.querySelector<HTMLElement>(".dialog-actions button:not(.btn-danger):not(:disabled)") ??
      el?.querySelector<HTMLElement>("button:not(:disabled)") ??
      el
    )?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        closeRef.current();
      } else if (e.key === "Tab" && el) {
        const focusable = Array.from(el.querySelectorAll<HTMLElement>('button:not(:disabled), input, textarea, [tabindex]:not([tabindex="-1"])'));
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (!first || !last) return;
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
      }
    };
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      previous?.focus?.();
    };
  }, [open]);

  if (!open) return null;
  return createPortal(
    <div className="dialog-scrim" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div ref={card} role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1} className="dialog frost-dialog" style={{ width }}>
        <h2 id={titleId} className="dialog-title">
          {title}
        </h2>
        {children ? <div className="dialog-body">{children}</div> : null}
        {actions ? <div className="dialog-actions">{actions}</div> : null}
      </div>
    </div>,
    document.body,
  );
}
