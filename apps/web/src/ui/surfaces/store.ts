// The right pane's tabs for every context, kept per viewer in localStorage beside the
// shell's layout (`halterio.layout`), with the same guard: storage that is blocked, full
// or holds something unreadable never breaks the pane, it only forgets.
//
// Feature folders use ./open.ts, not this file.

import { setCompactPane, setLayout } from "../../app/layout";
import { createStore, useStore } from "../../lib/store";
import { toast } from "../primitives/toast-store";
import { acceptParams, instanceKeyOf, surfaceById, tabHolds } from "./registry";
import {
  activeTab,
  closeTab,
  EMPTY_PANE,
  MAX_TABS,
  openTab,
  parsePanes,
  prunePanes,
  selectTab,
  setMaximized,
  setTabParams,
  showLauncher,
  type PaneTabs,
  type SurfaceTab,
} from "./tabs";
import type { SurfaceParams, SurfaceParamValue } from "./types";

const KEY = "halterio.surfaces";

interface SurfaceState {
  panes: Readonly<Record<string, PaneTabs>>;
  /** The computer whose pane the Computers page shows; null = none. */
  computer: string | null;
}

function read(): SurfaceState {
  try {
    const raw = window.localStorage.getItem(KEY);
    if (raw) {
      const v = JSON.parse(raw) as { panes?: unknown; computer?: unknown };
      return { panes: parsePanes(v.panes, acceptParams, holds), computer: typeof v.computer === "string" && v.computer.length <= 200 ? v.computer : null };
    }
  } catch {
    // Unreadable or blocked: start empty.
  }
  return { panes: {}, computer: null };
}

const backing = createStore<SurfaceState>({ panes: {}, computer: null });
let loaded = typeof window === "undefined";

/**
 * The store, read from storage on first use rather than when this module loads: reading
 * checks stored tabs against the surface list (./registry), which is not complete while
 * ./list.ts is still importing surface folders (a folder may import ../open).
 */
function store(): typeof backing {
  if (!loaded) {
    loaded = true;
    backing.set(read());
  }
  return backing;
}

function write(next: SurfaceState): void {
  store().set(next);
  try {
    window.localStorage.setItem(KEY, JSON.stringify({ panes: prunePanes(next.panes, holds), computer: next.computer }));
  } catch {
    // Not persisted; fine.
  }
}

const instanceOf = (tab: { surface: string; params: SurfaceParams }) => instanceKeyOf(tab.surface, tab.params);
const holds = (tab: { surface: string; params: SurfaceParams }) => tabHolds(tab.surface, tab.params);

/** Why a full pane opened nothing: what keeps its tabs (shells, unsaved edits). */
function paneFullMessage(pane: PaneTabs, keepsEdits: (tab: SurfaceTab) => boolean): string {
  const shells = pane.tabs.some(holds);
  const edits = pane.tabs.some(keepsEdits);
  const why =
    shells && edits
      ? "the others are terminals or have unsaved changes"
      : edits
        ? "the others have unsaved changes"
        : "terminal tabs stay until you close them";
  return `Couldn’t open another tab. ${MAX_TABS} tabs are open and ${why}. ${edits ? "Save or close one first." : "Close one first."}`;
}

export function getPane(key: string): PaneTabs {
  return store().get().panes[key] ?? EMPTY_PANE;
}

export function usePane(key: string): PaneTabs {
  return useStore(store(), (s) => s.panes[key] ?? EMPTY_PANE);
}

export function updatePane(key: string, fn: (pane: PaneTabs, now: number) => PaneTabs): void {
  const prev = store().get();
  const pane = prev.panes[key] ?? EMPTY_PANE;
  const next = fn(pane, Date.now());
  if (next === pane) return;
  write({ ...prev, panes: { ...prev.panes, [key]: next } });
}

/** The computer whose pane the Computers page shows. */
export function usePaneComputer(): string | null {
  return useStore(store(), (s) => s.computer);
}

export function setPaneComputer(computer: string | null): void {
  const prev = store().get();
  if (prev.computer !== computer) write({ ...prev, computer });
}

let focusRequested = false;

/** The shell's pane toggle: the pane that mounts next moves focus into its launcher. */
export function requestPaneFocus(): void {
  focusRequested = true;
}

/** For the pane, once on mount: whether the toggle asked for focus. Clears the request. */
export function takePaneFocusRequest(): boolean {
  const was = focusRequested;
  focusRequested = false;
  return was;
}

/** The showing tab's surface id, for the shell. */
export function useActiveSurface(key: string | undefined): string | undefined {
  return useStore(store(), (s) => {
    const pane = key !== undefined ? s.panes[key] : undefined;
    return pane ? activeTab(pane)?.surface : undefined;
  });
}

/** The showing tab's `wantsWidth`, for the shell. */
export function useWantsWidth(key: string | undefined): number | undefined {
  return useStore(store(), (s) => {
    const pane = key !== undefined ? s.panes[key] : undefined;
    const tab = pane ? activeTab(pane) : undefined;
    return tab ? surfaceById(tab.surface)?.wantsWidth : undefined;
  });
}

export interface OpenOptions {
  params?: Readonly<Record<string, SurfaceParamValue>>;
  newInstance?: boolean;
}

/**
 * Open or focus a surface in the pane of `key`. False when the surface is unknown or refuses
 * the params, or when the pane is full of tabs that must stay (a terminal's shell, unsaved
 * edits): then a toast says so.
 */
export function openInPane(key: string, surfaceId: string, options: OpenOptions = {}): boolean {
  const surface = surfaceById(surfaceId);
  if (!surface) return false;
  const params = acceptParams(surfaceId, options.params ?? {});
  if (!params) return false;
  const multiple = surface.multiple === true;
  const keepsEdits = (tab: SurfaceTab) => surfaceById(tab.surface)?.keepOpen?.({ contextKey: key, params: tab.params }) === true;
  const keep = (tab: SurfaceTab) => holds(tab) || keepsEdits(tab);
  let refused: PaneTabs | null = null;
  updatePane(key, (pane, now) => {
    const next = openTab(pane, { surface: surfaceId, params, multiple, instance: multiple ? instanceKeyOf(surfaceId, params) : undefined, newInstance: multiple && options.newInstance === true }, now, instanceOf, keep);
    refused = next === pane ? pane : null;
    return next;
  });
  if (refused !== null) {
    toast(paneFullMessage(refused, keepsEdits), { tone: "danger" });
    return false;
  }
  setLayout({ rightPaneOpen: true });
  setCompactPane(key);
  return true;
}

export const paneActions = {
  select: (key: string, tab: string) => updatePane(key, (p, now) => selectTab(p, tab, now)),
  close: (key: string, tab: string) => updatePane(key, (p, now) => closeTab(p, tab, now)),
  launcher: (key: string) => updatePane(key, (p, now) => showLauncher(p, now)),
  setParams: (key: string, tab: string, patch: Readonly<Record<string, SurfaceParamValue | undefined>>) => updatePane(key, (p, now) => setTabParams(p, tab, patch, now)),
  maximize: (key: string, on: boolean) => updatePane(key, (p, now) => setMaximized(p, on, now)),
};

/** Tests only: forget everything. */
export function resetSurfaceStore(): void {
  loaded = true;
  backing.set({ panes: {}, computer: null });
}
