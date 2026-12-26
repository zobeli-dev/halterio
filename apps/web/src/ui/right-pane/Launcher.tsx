// The launcher: the pane's empty state and the "+" target (the desktop's
// `render_surface_picker`, T3 Code's "Open a surface"). Every surface that is not hidden
// here, in list order, with its key. While the launcher has focus, the key opens it;
// arrows move between rows; Escape goes back to the last tab.

import { forwardRef, useMemo, type KeyboardEvent } from "react";
import { launcherEntries } from "../surfaces/registry";
import type { SurfaceContext } from "../surfaces/types";
import { Icon, Kbd } from "../primitives";

export interface LauncherProps {
  context: SurfaceContext;
  /** Open a surface (a new tab, or its tab). */
  onOpen: (surfaceId: string) => void;
  /** Escape: back to the last tab. Undefined when there is none. */
  onBack?: () => void;
}

export const Launcher = forwardRef<HTMLDivElement, LauncherProps>(function Launcher({ context, onOpen, onBack }, ref) {
  const entries = useMemo(() => launcherEntries(context), [context]);

  const open = onOpen;

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === "Escape" && !e.shiftKey && onBack) {
      e.preventDefault();
      onBack();
      return;
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const rows = [...e.currentTarget.querySelectorAll<HTMLButtonElement>(".rp-launcher-row:not(:disabled)")];
      if (rows.length === 0) return;
      e.preventDefault();
      const at = rows.indexOf(document.activeElement as HTMLButtonElement);
      const next = at < 0 ? (e.key === "ArrowDown" ? 0 : rows.length - 1) : (at + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
      rows[next]?.focus();
      return;
    }
    if (e.key.length !== 1) return;
    const key = e.key.toUpperCase();
    const entry = entries.find((x) => x.surface.shortcut === key);
    if (!entry || entry.availability.state !== "available") return;
    e.preventDefault();
    open(entry.surface.id);
  };

  return (
    <div ref={ref} className="rp-launcher" tabIndex={-1} onKeyDown={onKeyDown} role="group" aria-labelledby="rp-launcher-title">
      <div className="rp-launcher-inner">
        <h2 id="rp-launcher-title" className="rp-launcher-title">
          {context.kind === "computer" && (context.device ?? context.cloudComputer) ? `Open a surface on ${context.device?.name ?? context.cloudComputer?.name}` : "Open a surface"}
        </h2>
        {entries.length === 0 ? (
          <p className="rp-launcher-empty">{context.kind === "computer" ? "Nothing opens for this computer yet." : "Nothing opens for this session yet."}</p>
        ) : (
          <ul className="rp-launcher-list">
            {entries.map(({ surface, availability }) => {
              const reason = availability.state === "unavailable" ? availability.reason : undefined;
              const reasonId = reason ? `rp-launcher-why-${surface.id}` : undefined;
              return (
                <li key={surface.id}>
                  <button
                    type="button"
                    className="rp-launcher-row"
                    disabled={reason !== undefined}
                    aria-keyshortcuts={surface.shortcut}
                    aria-describedby={reasonId}
                    onClick={() => open(surface.id)}
                  >
                    <Icon name={surface.icon} size={15} className="rp-launcher-icon" />
                    <span className="rp-launcher-text">
                      <span className="rp-launcher-label">{surface.label}</span>
                      {reason ? (
                        <span id={reasonId} className="rp-launcher-why">
                          {reason}
                        </span>
                      ) : null}
                    </span>
                    <Kbd>{surface.shortcut}</Kbd>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
});
