// The right pane's tabs, as pure functions over plain data. One `PaneTabs` per context
// (a session, or a computer); the store in ./store.ts keeps them per viewer.
//
// Rules ported from the desktop's surface host (crates/ui/src/shell.rs `SessionPanels`,
// `RightSurface`): opening a single-instance surface again focuses its tab; closing the
// showing tab shows the one visited most recently; no tabs, or "+", shows the launcher.

import type { SurfaceParams, SurfaceParamValue } from "./types";

export interface SurfaceTab {
  /** Unique in its pane and safe in a DOM id: the surface id, then `-2`, `-3`… for more instances. */
  key: string;
  surface: string;
  params: SurfaceParams;
}

export interface PaneTabs {
  tabs: readonly SurfaceTab[];
  /** The showing tab's key; null = the launcher. */
  active: string | null;
  /** Tab keys by last visit, oldest first: where focus goes when the showing tab closes. */
  visits: readonly string[];
  /** The pane covers the conversation column. */
  maximized: boolean;
  /** Last change, epoch ms: the least recently used panes are dropped first. */
  touched: number;
}

export const EMPTY_PANE: PaneTabs = { tabs: [], active: null, visits: [], maximized: false, touched: 0 };

/**
 * More tabs than this in one pane: opening another drops the least recently visited, never
 * one its surface keeps (`keepOpen`: unsaved edits) or one that holds something (`Holds`: a
 * terminal's shell). When every other tab is kept, nothing opens.
 */
export const MAX_TABS = 16;
/** Panes kept in storage; older ones are forgotten, those whose tabs hold something last. */
export const MAX_PANES = 40;

/**
 * Whether a tab holds something on a computer that only closing the tab lets go of (a
 * terminal's shell; the descriptor's `holds`). Such a tab is never dropped to make room,
 * because dropping it would lose the only handle on what it holds.
 */
export type Holds = (tab: SurfaceTab) => boolean;

export interface OpenRequest {
  surface: string;
  params: SurfaceParams;
  /** The descriptor's `multiple`. */
  multiple: boolean;
  /** The descriptor's `instanceKey(params)`. */
  instance?: string;
  /** Open another tab even when one exists (a second terminal). Needs `multiple`. */
  newInstance?: boolean;
}

/**
 * Which tab `open` would focus, if any. A single-instance surface: its tab. A `multiple`
 * one: the tab with the same instance key; with no instance key (a plain "open the
 * terminal"), the one visited most recently; with `newInstance`, none.
 */
export function findTab(
  pane: PaneTabs,
  req: Pick<OpenRequest, "surface" | "multiple" | "instance" | "newInstance">,
  instanceOf: (tab: SurfaceTab) => string | undefined = () => undefined,
): SurfaceTab | undefined {
  const same = pane.tabs.filter((t) => t.surface === req.surface);
  if (same.length === 0) return undefined;
  if (!req.multiple) return same[0];
  if (req.newInstance) return undefined;
  if (req.instance !== undefined) return same.find((t) => instanceOf(t) === req.instance);
  const recent = [...pane.visits].reverse().find((k) => same.some((t) => t.key === k));
  return same.find((t) => t.key === recent) ?? same.at(-1);
}

/**
 * A tab's title when its surface gives none: the label, numbered for the second and later
 * instances of a `multiple` surface ("Terminal 2"), from its key so the number stays put.
 */
export function defaultTabTitle(label: string, tab: Pick<SurfaceTab, "key" | "surface">): string {
  const n = tab.key.startsWith(`${tab.surface}-`) ? tab.key.slice(tab.surface.length + 1) : "";
  const num = /^\d{1,3}$/.test(n) ? Number(n) : 0;
  return num >= 2 ? `${label} ${num}` : label;
}

function visit(visits: readonly string[], key: string): string[] {
  return [...visits.filter((k) => k !== key), key];
}

function nextKey(pane: PaneTabs, surface: string): string {
  const keys = new Set(pane.tabs.map((t) => t.key));
  if (!keys.has(surface)) return surface;
  for (let n = 2; ; n++) if (!keys.has(`${surface}-${n}`)) return `${surface}-${n}`;
}

/**
 * Open or focus (`findTab` says which tab). A focused tab's params are replaced when new
 * ones are given; otherwise a tab is added after the showing one. When the pane is full and
 * `keep` holds every tab that could make room (unsaved edits, a shell), the pane comes back
 * unchanged (the same object): nothing opened.
 */
export function openTab(
  pane: PaneTabs,
  req: OpenRequest,
  now: number,
  instanceOf?: (tab: SurfaceTab) => string | undefined,
  keep: (tab: SurfaceTab) => boolean = () => false,
): PaneTabs {
  const found = findTab(pane, req, instanceOf);
  if (found) {
    const params = Object.keys(req.params).length > 0 && !sameParams(found.params, req.params) ? req.params : found.params;
    const tabs = params === found.params ? pane.tabs : pane.tabs.map((t) => (t.key === found.key ? { ...t, params } : t));
    return { ...pane, tabs, active: found.key, visits: visit(pane.visits, found.key), touched: now };
  }
  let tabs = [...pane.tabs];
  let visits = [...pane.visits];
  const droppable = (key: string) => {
    const tab = tabs.find((t) => t.key === key);
    return tab !== undefined && key !== pane.active && !keep(tab);
  };
  while (tabs.length >= MAX_TABS) {
    // Drop the least recently visited tab that is not showing and not kept.
    const victim = visits.find(droppable) ?? tabs.find((t) => droppable(t.key))?.key;
    if (victim === undefined) return pane;
    tabs = tabs.filter((t) => t.key !== victim);
    visits = visits.filter((k) => k !== victim);
  }
  // A key no tab had before this change: a dropped tab's key, given to the new tab in the
  // same update, would let the pane mistake the new tab for the old one (and keep its
  // mounted surface).
  const key = nextKey(pane, req.surface);
  const tab: SurfaceTab = { key, surface: req.surface, params: req.params };
  const at = pane.active === null ? -1 : tabs.findIndex((t) => t.key === pane.active);
  tabs.splice(at < 0 ? tabs.length : at + 1, 0, tab);
  return { ...pane, tabs, active: key, visits: visit(visits, key), touched: now };
}

export function selectTab(pane: PaneTabs, key: string, now: number): PaneTabs {
  if (pane.active === key || !pane.tabs.some((t) => t.key === key)) return pane;
  return { ...pane, active: key, visits: visit(pane.visits, key), touched: now };
}

/** Show the launcher (the "+" button). The tabs stay. */
export function showLauncher(pane: PaneTabs, now: number): PaneTabs {
  return pane.active === null ? pane : { ...pane, active: null, touched: now };
}

/** Close a tab. If it was showing, the most recently visited other tab shows; none left = the launcher. */
export function closeTab(pane: PaneTabs, key: string, now: number): PaneTabs {
  if (!pane.tabs.some((t) => t.key === key)) return pane;
  const tabs = pane.tabs.filter((t) => t.key !== key);
  const visits = pane.visits.filter((k) => k !== key);
  let active = pane.active;
  if (active === key) {
    const recent = [...visits].reverse().find((k) => tabs.some((t) => t.key === k));
    active = recent ?? null;
  }
  return { ...pane, tabs, visits, active, touched: now };
}

export function setTabParams(pane: PaneTabs, key: string, patch: Readonly<Record<string, SurfaceParamValue | undefined>>, now: number): PaneTabs {
  const tab = pane.tabs.find((t) => t.key === key);
  if (!tab) return pane;
  const params: Record<string, SurfaceParamValue> = { ...tab.params };
  for (const [k, v] of Object.entries(patch)) {
    if (v === undefined) delete params[k];
    else params[k] = v;
  }
  if (sameParams(tab.params, params)) return pane;
  return { ...pane, tabs: pane.tabs.map((t) => (t.key === key ? { ...t, params } : t)), touched: now };
}

/** Move a tab to `index` (keyboard reorder). */
export function moveTab(pane: PaneTabs, key: string, index: number, now: number): PaneTabs {
  const from = pane.tabs.findIndex((t) => t.key === key);
  if (from < 0) return pane;
  const to = Math.max(0, Math.min(pane.tabs.length - 1, index));
  if (to === from) return pane;
  const tabs = [...pane.tabs];
  const [tab] = tabs.splice(from, 1);
  tabs.splice(to, 0, tab as SurfaceTab);
  return { ...pane, tabs, touched: now };
}

export function setMaximized(pane: PaneTabs, maximized: boolean, now: number): PaneTabs {
  return pane.maximized === maximized ? pane : { ...pane, maximized, touched: now };
}

/** The tab that shows, or undefined for the launcher. A stale `active` reads as the launcher. */
export function activeTab(pane: PaneTabs): SurfaceTab | undefined {
  return pane.active === null ? undefined : pane.tabs.find((t) => t.key === pane.active);
}

export function sameParams(a: SurfaceParams, b: SurfaceParams): boolean {
  const ak = Object.keys(a);
  if (ak.length !== Object.keys(b).length) return false;
  return ak.every((k) => Object.is(a[k], b[k]));
}

// ───────────────────────────── storage ─────────────────────────────

const KEY_RE = /^[A-Za-z][A-Za-z0-9-]{0,63}$/;

function parseParamsRecord(raw: unknown): SurfaceParams | undefined {
  if (raw === undefined) return {};
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return undefined;
  const out: Record<string, SurfaceParamValue> = {};
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (v === null || typeof v === "string" || typeof v === "boolean" || (typeof v === "number" && Number.isFinite(v))) out[k] = v;
    else return undefined;
  }
  return out;
}

/**
 * Read one stored pane. Anything malformed is dropped rather than trusted: a tab whose
 * surface `accept` refuses (unknown, or params it cannot use) is left out.
 */
export function parsePane(raw: unknown, accept: (surface: string, params: SurfaceParams) => SurfaceParams | undefined): PaneTabs | undefined {
  if (typeof raw !== "object" || raw === null) return undefined;
  const r = raw as Record<string, unknown>;
  if (!Array.isArray(r.tabs)) return undefined;
  const tabs: SurfaceTab[] = [];
  const keys = new Set<string>();
  for (const t of r.tabs.slice(0, MAX_TABS)) {
    if (typeof t !== "object" || t === null) continue;
    const { key, surface, params } = t as Record<string, unknown>;
    if (typeof key !== "string" || !KEY_RE.test(key) || keys.has(key) || typeof surface !== "string") continue;
    const parsed = parseParamsRecord(params);
    if (!parsed) continue;
    const accepted = accept(surface, parsed);
    if (!accepted) continue;
    keys.add(key);
    tabs.push({ key, surface, params: accepted });
  }
  const visits = Array.isArray(r.visits) ? (r.visits as unknown[]).filter((k): k is string => typeof k === "string" && keys.has(k)) : [];
  const active = typeof r.active === "string" && keys.has(r.active) ? r.active : tabs.length > 0 && r.active !== null ? (visits.at(-1) ?? tabs[0]?.key ?? null) : null;
  return {
    tabs,
    active,
    visits: [...new Set(visits)],
    maximized: r.maximized === true,
    touched: typeof r.touched === "number" && Number.isFinite(r.touched) ? r.touched : 0,
  };
}

/** Read every stored pane (`{ [contextKey]: pane }`), keeping `MAX_PANES` of them (`prunePanes`). */
export function parsePanes(raw: unknown, accept: (surface: string, params: SurfaceParams) => SurfaceParams | undefined, holds?: Holds): Record<string, PaneTabs> {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return {};
  const out: [string, PaneTabs][] = [];
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!/^[sc]:/.test(key) || key.length > 200) continue;
    const pane = parsePane(value, accept);
    if (pane) out.push([key, pane]);
  }
  return Object.fromEntries(prune(out, holds));
}

/**
 * Keep `MAX_PANES` panes, and none that is empty and not maximized: first the panes with a
 * tab that holds something (a forgotten terminal tab would leave its shell running with
 * nothing to close it), then the most recently touched.
 */
export function prunePanes(panes: Readonly<Record<string, PaneTabs>>, holds?: Holds): Record<string, PaneTabs> {
  return Object.fromEntries(prune(Object.entries(panes), holds));
}

function prune(entries: [string, PaneTabs][], holds: Holds = () => false): [string, PaneTabs][] {
  const holding = new Map(entries.map(([k, p]) => [k, p.tabs.some(holds)]));
  return entries
    .filter(([, p]) => p.tabs.length > 0 || p.maximized)
    .sort((a, b) => Number(holding.get(b[0])) - Number(holding.get(a[0])) || b[1].touched - a[1].touched)
    .slice(0, MAX_PANES);
}
