import type { ReactNode } from "react";
import { Icon } from "./Icon";

/** A quiet ring spinner for one-shot loading. For a working agent use `Wings`. */
export function Spinner({ size = 14, label = "Loading" }: { size?: number; label?: string }) {
  return <span className="spinner" role="status" aria-label={label} style={{ width: size, height: size }} />;
}

export interface BadgeProps {
  children: ReactNode;
  /** count: the nav pill (min 20 × 18, 11/600). mono: the section count (16px, mono 10/500). */
  variant?: "count" | "mono";
}

export function Badge({ children, variant = "count" }: BadgeProps) {
  return <span className={`badge badge-${variant}`}>{children}</span>;
}

export interface PillProps {
  children: ReactNode;
  tone?: "neutral" | "accent" | "success" | "warning" | "danger";
  /** A 6px status dot before the label. */
  dot?: boolean;
  className?: string;
  title?: string;
}

/** A small status pill: 18–20px high, radius 6, 11/500. */
export function Pill({ children, tone = "neutral", dot, className, title }: PillProps) {
  return (
    <span className={`pill pill-${tone}${className ? ` ${className}` : ""}`} title={title}>
      {dot ? <span className="pill-dot" /> : null}
      {children}
    </span>
  );
}

/** A key cap: 22px high, 5px side padding, radius 5, in the system UI font. */
export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="kbd">{children}</kbd>;
}

export interface EmptyStateProps {
  /** Show the Halterio mark (55.3 × 48, text at 9%) above the title. */
  logo?: boolean;
  title: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  /** compact: one muted line, for lists and panes. */
  compact?: boolean;
}

export function EmptyState({ logo, title, description, action, compact }: EmptyStateProps) {
  return (
    <div className={`empty-state${compact ? " empty-state-compact" : ""}`}>
      {logo ? <Icon name="halterio-logo" className="empty-state-logo" style={{ width: 55.3, height: 48 }} /> : null}
      <div className="empty-state-title">{title}</div>
      {description ? <div className="empty-state-desc">{description}</div> : null}
      {action ? <div className="empty-state-action">{action}</div> : null}
    </div>
  );
}

/**
 * The panel toggles the desktop draws in code (`sidebar_glyph` in icons.rs): Carbon's
 * `open-panel--left` / `--right`, a frame split by a divider, whose panel side fills in from
 * the frame's edge as it opens (ending as `open-panel--filled--*`).
 */
export function PanelGlyph({ side, open, size = 16 }: { side: "left" | "right"; open: boolean; size?: number }) {
  const w = open ? 6 : 0;
  const x = side === "left" ? 4 : 28 - w;
  return (
    <svg className="panel-glyph" width={size} height={size} viewBox="0 0 32 32" fill="none" aria-hidden="true">
      <rect x="3" y="5" width="26" height="22" rx="1" stroke="currentColor" strokeWidth="2" />
      <rect x={side === "left" ? 10 : 20} y="6" width="2" height="20" fill="currentColor" />
      <rect className="panel-glyph-inner" x={x} y="6" width={w} height="20" fill="currentColor" />
    </svg>
  );
}
