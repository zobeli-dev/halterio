// Appearance choices kept per browser and shared by every surface: how the sidebar lists
// sessions (organize, sort, density, branch line) and the conversation width. The theme
// has its own store in ./theme.ts.
//
// The sidebar's view menu and Settings → Appearance both write here, so a change in one
// shows in the other at once. The width applies through the custom properties the
// transcript, the composer and the shell's pages read.

import type { SidebarOrganize, SidebarSort } from "../lib/model/view";
import { createStore, useStore } from "../lib/store";

// ───────────────────────────── the sidebar's view ─────────────────────────────

export interface SidebarViewOptions {
  organize: SidebarOrganize;
  sort: SidebarSort;
  /** 29px one-line rows. */
  compact: boolean;
  /** Show the branch line under the title. */
  showBranch: boolean;
}

export const DEFAULT_SIDEBAR_VIEW: SidebarViewOptions = { organize: "attention", sort: "updated", compact: false, showBranch: true };
export const SIDEBAR_ORGANIZE: readonly SidebarOrganize[] = ["attention", "device", "project", "list"];

/** Read stored view options, keeping only what is valid. */
export function parseSidebarView(raw: unknown): SidebarViewOptions {
  if (typeof raw !== "object" || raw === null) return DEFAULT_SIDEBAR_VIEW;
  const v = raw as Record<string, unknown>;
  return {
    organize: SIDEBAR_ORGANIZE.includes(v.organize as SidebarOrganize) ? (v.organize as SidebarOrganize) : DEFAULT_SIDEBAR_VIEW.organize,
    sort: v.sort === "created" || v.sort === "updated" ? v.sort : DEFAULT_SIDEBAR_VIEW.sort,
    compact: typeof v.compact === "boolean" ? v.compact : DEFAULT_SIDEBAR_VIEW.compact,
    showBranch: typeof v.showBranch === "boolean" ? v.showBranch : DEFAULT_SIDEBAR_VIEW.showBranch,
  };
}

// ───────────────────────────── conversation width ─────────────────────────────

export const TRANSCRIPT_WIDTH = { min: 560, max: 1200, default: 736, step: 8 } as const;

/** A width inside 560–1200, on the 8px grid. Anything that is not a number is the default. */
export function clampTranscriptWidth(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return TRANSCRIPT_WIDTH.default;
  const stepped = Math.round(value / TRANSCRIPT_WIDTH.step) * TRANSCRIPT_WIDTH.step;
  return Math.min(TRANSCRIPT_WIDTH.max, Math.max(TRANSCRIPT_WIDTH.min, stepped));
}

/** The custom properties a width sets on the root element; none for the default, so tokens.css stays in charge. */
export function widthProperties(width: number): Record<string, string> | undefined {
  if (width === TRANSCRIPT_WIDTH.default) return undefined;
  return { "--transcript-w": `${width}px`, "--composer-max-w": `${width + 32}px` };
}

// ───────────────────────────── stores ─────────────────────────────

const VIEW_KEY = "halterio.sidebar.view";
const APPEARANCE_KEY = "halterio.appearance";
const SIMPLE_KEY = "halterio.simpleInterface";
const hasWindow = typeof window !== "undefined" && typeof document !== "undefined";

function stored(key: string): unknown {
  try {
    return JSON.parse(window.localStorage.getItem(key) ?? "null");
  } catch {
    // Unreadable or blocked: as if nothing were stored.
    return null;
  }
}

function keep(key: string, value: unknown): void {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Not persisted; the choice still applies for this visit.
  }
}

const sameView = (a: SidebarViewOptions, b: SidebarViewOptions) => a.organize === b.organize && a.sort === b.sort && a.compact === b.compact && a.showBranch === b.showBranch;
const view = createStore<SidebarViewOptions>(hasWindow ? parseSidebarView(stored(VIEW_KEY)) : DEFAULT_SIDEBAR_VIEW, { equals: sameView });
// The simpler interface (docs/design/ui-simplification.md): side chats lose their second
// header and the composer's context ring shows only once it matters. Off by default.
const simple = createStore<boolean>(hasWindow ? stored(SIMPLE_KEY) === true : false);
const width = createStore<number>(hasWindow ? clampTranscriptWidth((stored(APPEARANCE_KEY) as { transcriptWidth?: unknown } | null)?.transcriptWidth) : TRANSCRIPT_WIDTH.default);

function applyWidth(): void {
  const root = document.documentElement;
  const props = widthProperties(width.get());
  for (const name of ["--transcript-w", "--composer-max-w"]) {
    const value = props?.[name];
    if (value !== undefined) root.style.setProperty(name, value);
    else root.style.removeProperty(name);
  }
}

function applyDensity(): void {
  const root = document.documentElement;
  if (view.get().compact) root.dataset.density = "compact";
  else delete root.dataset.density;
}

/** Call once before the first render: a saved width and density apply before the first paint. */
export function initAppearance(): void {
  applyWidth();
  applyDensity();
  // Another tab changed a choice: follow it.
  window.addEventListener("storage", (e) => {
    if (e.key === VIEW_KEY) {
      view.set(parseSidebarView(stored(VIEW_KEY)));
      applyDensity();
    } else if (e.key === SIMPLE_KEY) {
      simple.set(stored(SIMPLE_KEY) === true);
    } else if (e.key === APPEARANCE_KEY) {
      width.set(clampTranscriptWidth((stored(APPEARANCE_KEY) as { transcriptWidth?: unknown } | null)?.transcriptWidth));
      applyWidth();
    }
  });
}

export function setSidebarView(patch: Partial<SidebarViewOptions>): void {
  const next = parseSidebarView({ ...view.get(), ...patch });
  view.set(next);
  applyDensity();
  keep(VIEW_KEY, next);
}

export function useSidebarView(): SidebarViewOptions {
  return useStore(view);
}

export function setTranscriptWidth(value: number): void {
  const next = clampTranscriptWidth(value);
  width.set(next);
  applyWidth();
  keep(APPEARANCE_KEY, { transcriptWidth: next });
}

export function useTranscriptWidth(): number {
  return useStore(width);
}

export function setSimpleInterface(on: boolean): void {
  simple.set(on);
  keep(SIMPLE_KEY, on);
}

export function useSimpleInterface(): boolean {
  return useStore(simple);
}

/** The simpler interface shows the context ring from this share of the window on. */
export const SIMPLE_RING_FROM = 70;

/** Whether the composer's footer shows the context ring at `percent`. */
export function showsContextRing(simpleInterface: boolean, percent: number): boolean {
  return !simpleInterface || percent >= SIMPLE_RING_FROM;
}
