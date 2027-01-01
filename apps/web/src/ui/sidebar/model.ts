// The sidebar's pure parts: search, the flat row layout the list is windowed over, the
// keyboard model, range selection, snooze presets and scroll anchoring. Nothing here
// reads a clock, a store or the DOM.

import { DEFAULT_SIDEBAR_VIEW, parseSidebarView, type SidebarViewOptions } from "../../app/appearance";
import type { ConnectionState } from "../../lib/backend/backend";
import type { DevicePresence, SessionView, SidebarModel, WorkspaceSnapshot } from "../../lib/model/view";
import { sideChatsOf } from "../../lib/model/view";

// ───────────────────────────── view options ─────────────────────────────

// The options live in the shell's shared store (src/app/appearance.ts), which Settings →
// Appearance writes too.
export type ViewOptions = SidebarViewOptions;
export const DEFAULT_VIEW = DEFAULT_SIDEBAR_VIEW;
export const parseViewOptions = parseSidebarView;

// ───────────────────────────── search ─────────────────────────────

/** Lower-cased words of a query; empty when the query is blank. */
export function searchTokens(query: string): string[] {
  return query.toLowerCase().split(/\s+/).filter(Boolean);
}

/** Every word is in the title, the project, the branch or the pull-request number. */
export function matchesSession(s: SessionView, tokens: readonly string[], title = s.title): boolean {
  if (tokens.length === 0) return true;
  const hay = `${title}\n${s.projectName}\n${s.branch ?? ""}\n${s.pullRequest ? `#${s.pullRequest.number}` : ""}`.toLowerCase();
  return tokens.every((t) => hay.includes(t));
}

// ───────────────────────────── sections ─────────────────────────────

export interface ListSection {
  /** Collapse key, stable across renders: `pinned`, `section:<id>`, `group:<key>`, `snoozed`, `settled`. */
  key: string;
  label: string;
  sessions: SessionView[];
  /** By device: the computer's presence, for the header's dot. */
  presence?: DevicePresence;
  /** Collapsed unless the person opened it (a custom section's synced state). */
  collapsedByDefault?: boolean;
  /** Rows of this section are one line whatever the density (the shelves). */
  compact?: boolean;
}

/** The main list's sections in order: Pinned, custom sections, then the groups. */
export function mainSections(model: SidebarModel, ws: Pick<WorkspaceSnapshot, "deviceById">): ListSection[] {
  const out: ListSection[] = [];
  if (model.pinned.length > 0) out.push({ key: "pinned", label: "Pinned", sessions: model.pinned });
  for (const s of model.sections) {
    if (s.sessions.length > 0) out.push({ key: `section:${s.id}`, label: s.name, sessions: s.sessions, collapsedByDefault: s.collapsed });
  }
  for (const g of model.groups) {
    out.push({
      key: `group:${g.key}`,
      label: g.label,
      sessions: g.sessions,
      presence: g.kind === "device" ? (ws.deviceById.get(g.key)?.presence ?? "unknown") : undefined,
    });
  }
  return out;
}

export const snoozedSection = (model: SidebarModel): ListSection => ({ key: "snoozed", label: "Snoozed", sessions: model.snoozed, compact: true });
export const settledSection = (model: SidebarModel): ListSection => ({ key: "settled", label: "Settled", sessions: model.settled, compact: true });

/**
 * Search results: every section keeps its matches (a session also matches through a side
 * chat), the shelves join the list, and empty sections drop out.
 */
export function searchSections(model: SidebarModel, ws: WorkspaceSnapshot, tokens: readonly string[]): ListSection[] {
  const hit = (s: SessionView) => matchesSession(s, tokens) || sideChatsOf(ws, s.id).some((c) => !c.settled && matchesSession(c, tokens));
  return [...mainSections(model, ws), snoozedSection(model), settledSection(model)]
    .map((section) => ({ ...section, sessions: section.sessions.filter(hit) }))
    .filter((section) => section.sessions.length > 0);
}

// ───────────────────────────── rows ─────────────────────────────

export const HEADER_H = 28;
export const SECTION_GAP = 12;
export const ROW_GAP = 2;
export const ROW_H = { compact: 29, plain: 45, branch: 61, pullRequest: 63 } as const;

export interface RowOptions {
  compact: boolean;
  showBranch: boolean;
}

/** shell.rs `chat_row_height`: 45, 61 with a branch line, 63 with a pull-request badge; 29 compact. */
export function sessionRowHeight(s: Pick<SessionView, "branch" | "pullRequest">, o: RowOptions): number {
  if (o.compact) return ROW_H.compact;
  if (s.pullRequest) return ROW_H.pullRequest;
  if (s.branch !== undefined && o.showBranch) return ROW_H.branch;
  return ROW_H.plain;
}

interface RowBase {
  /** Unique in its list; also the DOM id suffix. */
  key: string;
  top: number;
  height: number;
  /** 1 header, 2 session, 3 side chat. */
  level: 1 | 2 | 3;
}

export interface HeaderRow extends RowBase {
  kind: "header";
  sectionKey: string;
  label: string;
  count: number;
  collapsed: boolean;
  presence?: DevicePresence;
}

export interface SessionRow extends RowBase {
  kind: "session";
  session: SessionView;
  sectionKey: string;
  compact: boolean;
  /** A touch row with a separate line of actions below the title. */
  actionLine?: boolean;
  /** Its side chats are listed under it. Undefined = it has none to show. */
  expanded?: boolean;
  /** For a side chat: the row it hangs from. */
  parentKey?: string;
  /** Position among its siblings, for assistive tech. */
  index: number;
  setSize: number;
}

export type Row = HeaderRow | SessionRow;

export interface RowLayout {
  rows: Row[];
  /** While filtering, parents can be present just to give a matching child context. */
  matches?: string[];
  /** Content height in px. */
  height: number;
  indexByKey: ReadonlyMap<string, number>;
}

export interface LayoutOptions extends RowOptions {
  touch?: boolean;
  /** Section key → collapsed, as the person left it. */
  collapsed: Readonly<Record<string, boolean>>;
  /** Sessions whose side chats are listed. */
  expanded: ReadonlySet<string>;
  /** Direct side chats of a session, in display order. */
  sideChats: (chatId: string) => readonly SessionView[];
  /** Search: nothing is collapsed, and only matching side chats are listed. */
  searching?: readonly string[];
  /** Draw section headers. Default true. */
  headers?: boolean;
}

export const headerKey = (sectionKey: string): string => `h:${sectionKey}`;

export function isCollapsed(section: Pick<ListSection, "key" | "collapsedByDefault">, collapsed: Readonly<Record<string, boolean>>): boolean {
  return collapsed[section.key] ?? section.collapsedByDefault ?? false;
}

/** Lay sections out as one flat list of positioned rows. */
export function layoutRows(sections: readonly ListSection[], o: LayoutOptions): RowLayout {
  const rows: Row[] = [];
  let y = 0;
  const tokens = o.searching ?? [];
  const searching = tokens.length > 0;
  const push = (row: Row) => {
    if (o.touch) row.height = Math.max(row.height, 44);
    rows.push(row);
    y = row.top + row.height;
  };
  sections.forEach((section, at) => {
    const collapsed = !searching && isCollapsed(section, o.collapsed);
    if (o.headers !== false) {
      push({
        kind: "header",
        key: headerKey(section.key),
        sectionKey: section.key,
        label: section.label,
        count: section.sessions.length,
        collapsed,
        presence: section.presence,
        level: 1,
        top: y + (at === 0 ? 0 : SECTION_GAP),
        height: HEADER_H,
      });
    }
    if (collapsed) return;
    const compact = o.compact || section.compact === true;
    section.sessions.forEach((s, index) => {
      const all = s.sideChats.childIds.length > 0 ? o.sideChats(s.id) : [];
      const children = searching ? all.filter((c) => matchesSession(c, tokens)) : all;
      const open = children.length > 0 && (searching || o.expanded.has(s.id));
      const actionLine = o.touch && !compact && (!!s.pullRequest || (!searching && children.length > 0));
      push({
        kind: "session",
        key: s.id,
        session: s,
        sectionKey: section.key,
        compact,
        actionLine,
        expanded: children.length > 0 ? open : undefined,
        level: 2,
        index,
        setSize: section.sessions.length,
        top: y + (rows.length === 0 ? 0 : ROW_GAP),
        // Swap the plain row's 6px bottom padding for the 2px gap and a 44px action line.
        height: actionLine ? ROW_H.plain - 6 + 2 + 44 : sessionRowHeight(s, { compact, showBranch: o.showBranch }),
      });
      if (!open) return;
      children.forEach((child, childIndex) => {
        push({
          kind: "session",
          key: child.id,
          session: child,
          sectionKey: section.key,
          compact: true,
          parentKey: s.id,
          level: 3,
          index: childIndex,
          setSize: children.length,
          top: y + ROW_GAP,
          height: ROW_H.compact,
        });
      });
    });
  });
  const indexByKey = new Map<string, number>();
  const matches: string[] | undefined = searching ? [] : undefined;
  rows.forEach((row, i) => {
    indexByKey.set(row.key, i);
    if (matches && row.kind === "session" && (row.parentKey !== undefined || matchesSession(row.session, tokens))) matches.push(row.key);
  });
  return { rows, height: y, indexByKey, matches };
}

// ───────────────────────────── windowing ─────────────────────────────

/**
 * The rows to draw for a scroll position: `[start, end)`, widened by `overscan` px on
 * both sides. Rows are sorted by `top`, so both ends are binary searches.
 */
export function visibleRange(rows: readonly Pick<Row, "top" | "height">[], scrollTop: number, viewport: number, overscan = 0): [start: number, end: number] {
  if (rows.length === 0) return [0, 0];
  const from = scrollTop - overscan;
  const to = scrollTop + viewport + overscan;
  // First row whose bottom edge is below `from`.
  let lo = 0;
  let hi = rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    const row = rows[mid] as Pick<Row, "top" | "height">;
    if (row.top + row.height <= from) lo = mid + 1;
    else hi = mid;
  }
  const start = lo;
  // First row whose top edge is at or below `to`.
  hi = rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if ((rows[mid] as Pick<Row, "top">).top < to) lo = mid + 1;
    else hi = mid;
  }
  return [start, Math.max(start, lo)];
}

/**
 * How far to move the scroll position so the rows on screen stay put after a re-sort:
 * the shift most of the previously visible rows share. A row that jumped on its own
 * (it finished, it was pinned) does not drag the view with it.
 */
export function stableScrollDelta(visible: readonly { key: string; top: number }[], nextTop: (key: string) => number | undefined): number {
  const votes = new Map<number, number>();
  for (const row of visible) {
    const next = nextTop(row.key);
    if (next === undefined) continue;
    const delta = next - row.top;
    votes.set(delta, (votes.get(delta) ?? 0) + 1);
  }
  let best = 0;
  let bestVotes = 0;
  for (const [delta, n] of votes) {
    if (n > bestVotes || (n === bestVotes && Math.abs(delta) < Math.abs(best))) {
      best = delta;
      bestVotes = n;
    }
  }
  return best;
}

// ───────────────────────────── keyboard ─────────────────────────────

export type MoveKey = "ArrowUp" | "ArrowDown" | "Home" | "End" | "PageUp" | "PageDown";

export const isMoveKey = (key: string): key is MoveKey =>
  key === "ArrowUp" || key === "ArrowDown" || key === "Home" || key === "End" || key === "PageUp" || key === "PageDown";

/** The row the cursor lands on. With no cursor, Down and Home take the first row, Up and End the last. */
export function moveCursor(layout: RowLayout, current: string | undefined, key: MoveKey, page = 8): string | undefined {
  const n = layout.rows.length;
  if (n === 0) return undefined;
  const at = current !== undefined ? layout.indexByKey.get(current) : undefined;
  let next: number;
  switch (key) {
    case "Home":
      next = 0;
      break;
    case "End":
      next = n - 1;
      break;
    case "ArrowDown":
      next = at === undefined ? 0 : at + 1;
      break;
    case "ArrowUp":
      next = at === undefined ? n - 1 : at - 1;
      break;
    case "PageDown":
      next = at === undefined ? 0 : at + page;
      break;
    case "PageUp":
      next = at === undefined ? n - 1 : at - page;
      break;
  }
  return (layout.rows[Math.min(n - 1, Math.max(0, next))] as Row).key;
}

export type SideIntent =
  | { type: "toggleSection"; sectionKey: string }
  | { type: "toggleSideChats"; chatId: string }
  | { type: "move"; key: string }
  | undefined;

/** Right opens what the cursor is on, or steps into it; Left closes it, or steps out to its parent. */
export function sideIntent(layout: RowLayout, current: string | undefined, key: "ArrowLeft" | "ArrowRight"): SideIntent {
  const at = current !== undefined ? layout.indexByKey.get(current) : undefined;
  if (at === undefined) return undefined;
  const row = layout.rows[at] as Row;
  const next = layout.rows[at + 1];
  if (row.kind === "header") {
    if (key === "ArrowRight") {
      if (row.collapsed) return { type: "toggleSection", sectionKey: row.sectionKey };
      return next && next.kind === "session" ? { type: "move", key: next.key } : undefined;
    }
    return row.collapsed || layout.matches ? undefined : { type: "toggleSection", sectionKey: row.sectionKey };
  }
  if (key === "ArrowRight") {
    if (row.expanded === false) return { type: "toggleSideChats", chatId: row.session.id };
    if (row.expanded && next) return { type: "move", key: next.key };
    return undefined;
  }
  if (row.expanded && !layout.matches) return { type: "toggleSideChats", chatId: row.session.id };
  if (row.parentKey !== undefined) return { type: "move", key: row.parentKey };
  const header = headerKey(row.sectionKey);
  return layout.indexByKey.has(header) ? { type: "move", key: header } : undefined;
}

/**
 * Type-ahead: the next session whose title starts with what was typed. A single
 * character steps past the cursor, so repeating a letter cycles; more characters keep
 * the cursor's row while it still matches.
 */
export function typeAhead(layout: RowLayout, current: string | undefined, typed: string): string | undefined {
  const needle = typed.toLowerCase();
  const n = layout.rows.length;
  if (needle === "" || n === 0) return undefined;
  const at = current !== undefined ? (layout.indexByKey.get(current) ?? -1) : -1;
  const first = needle.length === 1 ? at + 1 : Math.max(0, at);
  for (let i = 0; i < n; i++) {
    const row = layout.rows[(first + i) % n] as Row;
    if (row.kind === "session" && row.session.title.toLowerCase().startsWith(needle)) return row.key;
  }
  return undefined;
}

/** Session ids between two rows, both ends included, in list order. Empty when either end is gone. */
export function rangeBetween(layout: RowLayout, anchor: string, target: string): string[] {
  const a = layout.indexByKey.get(anchor);
  const b = layout.indexByKey.get(target);
  if (a === undefined || b === undefined) return [];
  const out: string[] = [];
  for (let i = Math.min(a, b); i <= Math.max(a, b); i++) {
    const row = layout.rows[i] as Row;
    if (row.kind === "session") out.push(row.session.id);
  }
  return out;
}

// ───────────────────────────── snooze ─────────────────────────────

export interface SnoozePreset {
  label: string;
  /** Epoch ms. */
  until: number;
}

const atLocal = (day: Date, addDays: number, hour: number): number =>
  new Date(day.getFullYear(), day.getMonth(), day.getDate() + addDays, hour, 0, 0, 0).getTime();

/**
 * sidebar_snooze.rs `snooze_presets`: in an hour, this evening (before 17:00 only),
 * tomorrow morning and next Monday morning, in the person's time zone.
 */
export function snoozePresets(now: Date): SnoozePreset[] {
  const presets: SnoozePreset[] = [{ label: "In 1 hour", until: now.getTime() + 3_600_000 }];
  if (now.getHours() < 17) presets.push({ label: "This evening", until: atLocal(now, 0, 18) });
  presets.push({ label: "Tomorrow", until: atLocal(now, 1, 9) });
  // On a Sunday next week starts tomorrow, which "Tomorrow" already offers.
  const toMonday = 7 - ((now.getDay() + 6) % 7);
  if (toMonday > 1) presets.push({ label: "Next week", until: atLocal(now, toMonday, 9) });
  return presets;
}

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"] as const;
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] as const;

/** sidebar_snooze.rs `wake_label`: `18:00`, `Tomorrow 9:00`, `Mon 9:00` within a week, else `Nov 3`. */
export function wakeLabel(until: number, now: Date): string {
  const at = new Date(until);
  const time = `${at.getHours()}:${String(at.getMinutes()).padStart(2, "0")}`;
  const dayStart = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((dayStart(at) - dayStart(now)) / 86_400_000);
  if (days === 0) return time;
  if (days === 1) return `Tomorrow ${time}`;
  if (days > 1 && days < 7) return `${WEEKDAYS[at.getDay()]} ${time}`;
  return `${MONTHS[at.getMonth()]} ${at.getDate()}`;
}

// ───────────────────────────── connection ─────────────────────────────

export interface ConnectionNote {
  icon: "wifi-off" | "laptop" | "danger-triangle";
  title: string;
  body: string;
  action?: "retry" | "computers";
}

/** The one thing worth saying about the connection, or undefined when all is well. Pure. */
export function connectionNote(c: ConnectionState, ws: Pick<WorkspaceSnapshot, "loaded" | "deviceById">): ConnectionNote | undefined {
  if (!c.browserOnline || c.registry === "offline") {
    return { icon: "wifi-off", title: "Your device is offline", body: "Sessions show as they were. Halterio reconnects when you’re back online.", action: "retry" };
  }
  if (c.registry === "reconnecting") {
    return { icon: "wifi-off", title: "Reconnecting…", body: "Halterio is trying to reconnect. Sessions show as they were.", action: "retry" };
  }
  if (!ws.loaded) return undefined;
  if (c.home.status === "none") {
    return {
      icon: "laptop",
      title: "No computer is online",
      body: "You can still read the list and settle or reopen sessions. To send messages, open Halterio on one of your computers.",
      action: "computers",
    };
  }
  if (c.home.status === "unreachable") {
    const name = c.home.deviceId !== null ? ws.deviceById.get(c.home.deviceId)?.name : undefined;
    return { icon: "danger-triangle", title: name ? `Couldn’t reach ${name}` : "Couldn’t reach your computer", body: "Halterio keeps trying. Until then, only the list and settling work.", action: "retry" };
  }
  return undefined;
}

// ───────────────────────────── small helpers ─────────────────────────────

/** "3 sessions", "1 session". */
export const countSessions = (n: number): string => `${n} ${n === 1 ? "session" : "sessions"}`;

/** The first letter of a project name for its tile; undefined when it has none. */
export function projectInitial(name: string): string | undefined {
  const m = /[\p{L}\p{N}]/u.exec(name);
  return m ? m[0].toUpperCase() : undefined;
}
