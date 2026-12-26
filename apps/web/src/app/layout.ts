// Shell layout state: which panels are open and how wide. Kept per browser.

import { useMemo } from "react";
import { createStore, useStore } from "../lib/store";

export const SIDEBAR = { default: 256, min: 242, max: 400 } as const;
export const RIGHT_PANE = { default: 520, min: 360, max: 960, floor: 280 } as const;
/**
 * The conversation keeps at least this much beside a docked right pane. With less room the
 * pane slides over the conversation instead (`shellLayout`), so a tablet in landscape never
 * squeezes the conversation into a strip.
 */
export const CHAT_MIN = 440;
/** An overlaid pane leaves this much of the conversation in view, under a scrim that closes it. */
export const OVERLAY_GAP = 64;
/** The titlebar's left cluster with no sidebar under it (sidebar, back, forward, new: shell.css), as wide as on touch. */
export const TITLEBAR_CLUSTER = 184;

/**
 * The right pane as it renders, and its resizer's range, in the room the window leaves it
 * (`room` = viewport − sidebar − `CHAT_MIN` beside the conversation, or viewport − sidebar
 * − `OVERLAY_GAP` over it). The pane yields first: it renders narrower than the saved width
 * when the window is short of room, down to `RIGHT_PANE.floor`, so its chrome (Expand
 * panel, "+") stays on screen. The saved width is kept for when the window widens again.
 */
export function fitPane(saved: number, room: number): { width: number; min: number; max: number } {
  const max = Math.max(RIGHT_PANE.floor, Math.min(RIGHT_PANE.max, room));
  const min = Math.min(RIGHT_PANE.min, max);
  return { width: Math.min(max, Math.max(min, saved)), min, max };
}

/**
 * The right pane's width once a surface that wants `wants` px first shows: the saved
 * width, raised to `wants` if it is smaller, within the pane's limits and never so wide
 * that the conversation gets less than `CHAT_MIN` (`room` as for `fitPane`).
 */
export function widenedPaneWidth(saved: number, wants: number, room: number): number {
  const target = Math.min(wants, RIGHT_PANE.max, Math.max(RIGHT_PANE.min, room));
  return target > saved ? target : saved;
}

/**
 * What showing `surface`, which wants `wants` px, changes in the layout: the first time
 * ever (in this browser) it widens the pane and remembers the surface in `widened`; after
 * that, nothing. So the resizer's choice sticks across tabs, sessions and reloads.
 */
export function widenForSurface(state: LayoutState, surface: string, wants: number, room: number): Partial<LayoutState> | null {
  if (state.widened.includes(surface)) return null;
  const widened = [...state.widened, surface].slice(-MAX_WIDENED);
  const rightPaneWidth = widenedPaneWidth(state.rightPaneWidth, wants, room);
  return rightPaneWidth !== state.rightPaneWidth ? { widened, rightPaneWidth } : { widened };
}

export interface LayoutState {
  sidebarOpen: boolean;
  sidebarWidth: number;
  rightPaneOpen: boolean;
  rightPaneWidth: number;
  /** Surface ids whose `wantsWidth` has been applied once (`widenForSurface`). */
  widened: readonly string[];
}

const KEY = "halterio.layout";
const MAX_WIDENED = 32;
const SURFACE_ID = /^[a-z][A-Za-z0-9]{0,31}$/;
const DEFAULTS: LayoutState = {
  sidebarOpen: true,
  sidebarWidth: SIDEBAR.default,
  rightPaneOpen: false,
  rightPaneWidth: RIGHT_PANE.default,
  widened: [],
};

/** Stored layout, guarded: anything missing or malformed reads as its default. */
export function parseLayout(raw: unknown): LayoutState {
  if (typeof raw !== "object" || raw === null) return DEFAULTS;
  const v = raw as Partial<Record<keyof LayoutState, unknown>>;
  const num = (x: unknown, d: number, lo: number, hi: number) => (typeof x === "number" && Number.isFinite(x) ? Math.min(hi, Math.max(lo, x)) : d);
  return {
    sidebarOpen: typeof v.sidebarOpen === "boolean" ? v.sidebarOpen : DEFAULTS.sidebarOpen,
    sidebarWidth: num(v.sidebarWidth, SIDEBAR.default, SIDEBAR.min, SIDEBAR.max),
    rightPaneOpen: typeof v.rightPaneOpen === "boolean" ? v.rightPaneOpen : DEFAULTS.rightPaneOpen,
    rightPaneWidth: num(v.rightPaneWidth, RIGHT_PANE.default, RIGHT_PANE.min, RIGHT_PANE.max),
    widened: Array.isArray(v.widened) ? [...new Set(v.widened.filter((x): x is string => typeof x === "string" && SURFACE_ID.test(x)))].slice(-MAX_WIDENED) : [],
  };
}

function read(): LayoutState {
  try {
    const raw = window.localStorage.getItem(KEY);
    if (raw) return parseLayout(JSON.parse(raw));
  } catch {
    // Unreadable or blocked: defaults.
  }
  return DEFAULTS;
}

const layout = createStore<LayoutState>(typeof window !== "undefined" ? read() : DEFAULTS);

export function setLayout(patch: Partial<LayoutState>): void {
  layout.update((prev) => ({ ...prev, ...patch }));
  try {
    window.localStorage.setItem(KEY, JSON.stringify(layout.get()));
  } catch {
    // Not persisted; fine.
  }
}

export function useLayout(): LayoutState {
  return useStore(layout);
}

// ── phones, tablets, desktops ──
//
// Three tiers by window width, from real devices (CSS px):
//
// - phone, below 768 (`COMPACT_MAX`): every phone in portrait, and the iPad mini (744) and
//   iPad Split View halves. The conversation takes the whole window, the sidebar slides
//   over it as a drawer, and the right pane covers it while open.
// - tablet, 768–1023 (`DOCK_MIN`): tablets in portrait (iPad 768–834, Android 800), phones
//   in landscape, two-thirds Split View. The sidebar is a drawer, so the conversation keeps
//   the width; the right pane slides over the conversation from the right.
// - desktop, 1024 and up: tablets in landscape (1024–1366, Android 1280) and computers.
//   The sidebar docks; the right pane docks beside the conversation when both fit
//   (`CHAT_MIN` + `RIGHT_PANE.min`), else it slides over it as on a tablet. Closing the
//   sidebar gives a docked pane the room.
//
// The drawer's state is not saved: a phone or tablet opens on the conversation, and the
// saved `sidebarOpen` is left alone for when the window is wide again.

export const COMPACT_MAX = 767;
/** The narrowest window whose sidebar docks beside the conversation. */
export const DOCK_MIN = 1024;

export type Tier = "phone" | "tablet" | "desktop";

export function tierFor(viewport: number): Tier {
  return viewport <= COMPACT_MAX ? "phone" : viewport < DOCK_MIN ? "tablet" : "desktop";
}

export interface ShellLayout {
  tier: Tier;
  /** What the sidebar toggle does: show the sidebar as a column, or as a drawer over the window. */
  sidebar: "column" | "drawer";
  /** The sidebar column's width as laid out (0 while closed, or a drawer). */
  sidebarWidth: number;
  /** Where an open right pane goes: beside the conversation, over part of it, or over all of it. */
  pane: "docked" | "overlay" | "cover";
  /** The pane's rendered width and resizer range (`fitPane`; unused while it covers). */
  paneFit: { width: number; min: number; max: number };
  /** The room a surface's `wantsWidth` may widen the pane to (`widenForSurface`). */
  paneRoom: number;
}

/** The shell's layout for a window `viewport` px wide. Pure: the shell and its tests share it. */
export function shellLayout(viewport: number, state: Pick<LayoutState, "sidebarOpen" | "sidebarWidth" | "rightPaneWidth">): ShellLayout {
  const tier = tierFor(viewport);
  if (tier === "phone") {
    return { tier, sidebar: "drawer", sidebarWidth: 0, pane: "cover", paneFit: fitPane(state.rightPaneWidth, viewport), paneRoom: viewport };
  }
  const sidebarWidth = tier === "desktop" && state.sidebarOpen ? state.sidebarWidth : 0;
  const beside = viewport - sidebarWidth - CHAT_MIN;
  if (tier === "desktop" && beside >= RIGHT_PANE.min) {
    return { tier, sidebar: "column", sidebarWidth, pane: "docked", paneFit: fitPane(state.rightPaneWidth, beside), paneRoom: beside };
  }
  // Over the conversation, the pane stays clear of the titlebar's buttons.
  const over = viewport - Math.max(sidebarWidth + OVERLAY_GAP, TITLEBAR_CLUSTER);
  return { tier, sidebar: tier === "desktop" ? "column" : "drawer", sidebarWidth, pane: "overlay", paneFit: fitPane(state.rightPaneWidth, over), paneRoom: over };
}

/**
 * What stays on screen when the window crosses into or out of the phone tier. A phone's pane
 * is kept per session (`compactPane`), a wider window's in the saved `rightPaneOpen`: the
 * pane that was showing keeps showing, and one that was hidden stays hidden. Null: no change.
 */
export function paneAcrossTiers(
  wasPhone: boolean,
  isPhone: boolean,
  paneKey: string | undefined,
  state: { rightPaneOpen: boolean; compactPane: string | null },
): { compactPane: string | null } | { rightPaneOpen: boolean } | null {
  if (wasPhone === isPhone || paneKey === undefined) return null;
  return isPhone ? { compactPane: state.rightPaneOpen ? paneKey : null } : { rightPaneOpen: state.compactPane === paneKey };
}
// The window's width, for the tier. `innerWidth` is what CSS media queries measure.
const viewport = createStore(typeof window !== "undefined" ? window.innerWidth : 1440);
if (typeof window !== "undefined") {
  const onResize = () => viewport.set(window.innerWidth);
  window.addEventListener("resize", onResize);
  // iPadOS reports the new width after the rotation's resize event in some versions.
  window.addEventListener("orientationchange", () => requestAnimationFrame(onResize));
}

export function useViewportWidth(): number {
  return useStore(viewport);
}

/** The shell's layout for this window (`shellLayout`). */
export function useShellLayout(): ShellLayout {
  const width = useStore(viewport);
  const state = useStore(layout);
  return useMemo(() => shellLayout(width, state), [width, state]);
}

/** True while the window is phone-narrow (`COMPACT_MAX`). */
export function useCompact(): boolean {
  return useStore(viewport, (w) => w <= COMPACT_MAX);
}

/** True while an open right pane would sit beside the conversation rather than over it. */
export function usePaneDocks(): boolean {
  return useShellLayout().pane === "docked";
}

const drawer = createStore(false);

/** Opens or closes the sidebar drawer (phones and tablets; a docked sidebar ignores it). */
export function setDrawerOpen(open: boolean): void {
  drawer.set(open);
}

export function useDrawerOpen(): boolean {
  return useStore(drawer);
}

/**
 * On a phone the pane covers the conversation, so it stays open only for the session (or
 * computer) it was opened on: the context key, or null. Opening another session shows
 * that session, not a pane over it. Not saved.
 */
const compactPane = createStore<string | null>(null);

export function setCompactPane(contextKey: string | null): void {
  compactPane.set(contextKey);
}

export function getCompactPane(): string | null {
  return compactPane.get();
}

export function useCompactPane(): string | null {
  return useStore(compactPane);
}

// The right pane's tabs live in src/ui/surfaces/store.ts; open one with `openSurface`
// (src/ui/surfaces/open.ts).
