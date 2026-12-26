// What a right-pane surface is. One folder per surface under src/ui/surfaces/<name>/; its
// index.ts exports a `SurfaceDescriptor` made with `defineSurface`, and one line in
// ./list.ts puts it in the launcher. README "Adding a surface".
//
// Kept free of runtime imports so the tab model, the registry and their tests load
// anywhere.

import type { ComponentType, LazyExoticComponent } from "react";
import type { Backend } from "../../lib/backend/backend";
import type { CloudComputer } from "../../lib/model/types";
import type { DeviceView, ProjectView, SessionView } from "../../lib/model/view";
import type { IconName } from "../primitives/icon-names";

/** A tab's parameters: flat JSON, because tabs are restored on reload. */
export type SurfaceParamValue = string | number | boolean | null;
export type SurfaceParams = Readonly<Record<string, SurfaceParamValue>>;

/**
 * What the pane is about. A session in the right pane of `/s/:chatId`; a computer
 * without a session in the right pane of the Computers page.
 *
 * `key` names the tab set: each session and each computer has its own tabs.
 */
export type SurfaceContext =
  | {
      kind: "session";
      key: string;
      chatId: string;
      /** Undefined until the workspace has the session's row. */
      session: SessionView | undefined;
      /** The session's project, when it has one. */
      project: ProjectView | undefined;
      /** The session's computer. */
      deviceId: string | undefined;
      device: DeviceView | undefined;
      /** The Cloud computer that computer is; null when it is none; undefined until known. */
      cloudComputer?: CloudComputer | null;
    }
  | {
      kind: "computer";
      key: string;
      deviceId: string;
      device: DeviceView | undefined;
      /** The Cloud computer that computer is; null when it is none; undefined until known. */
      cloudComputer?: CloudComputer | null;
    };

export type SurfaceContextRef = { chatId: string } | { computer: string };

/**
 * Whether a surface can open here.
 *   available    in the launcher, opens.
 *   unavailable  in the launcher, disabled, with `reason` under it; an open tab shows
 *                `reason` in place of the surface. One sentence, in the desktop's words.
 *   hidden       not offered here at all (a session-only surface on a computer).
 */
export type Availability = { state: "available" } | { state: "unavailable"; reason: string } | { state: "hidden" };

export const AVAILABLE: Availability = { state: "available" };
export const HIDDEN: Availability = { state: "hidden" };
export const unavailable = (reason: string): Availability => ({ state: "unavailable", reason });

/** What the host passes a surface's component. */
export interface SurfaceProps<P extends SurfaceParams = SurfaceParams> {
  context: SurfaceContext;
  params: P;
  /** This tab: its key (unique in the pane, safe in a DOM id) and whether it is showing. */
  tab: { key: string; active: boolean };
  /** Merge into this tab's params (persisted with the tab). */
  setParams(patch: Partial<P>): void;
  /** Close this tab. */
  close(): void;
}

/** What a tab chip shows besides the icon. Returned by the descriptor's `useTab` hook. */
export interface TabInfo {
  /** Default: the descriptor's `label`. */
  title?: string;
  /** A short trailing hint in mono: a count, "#42". */
  hint?: string;
  /** Spoken with the title, and shown as the chip's tooltip: "Pull request #42, Fix the relay". */
  description?: string;
  /** Something is loading or running: the icon becomes a spinner. */
  busy?: boolean;
  /** It waits on the person ("Needs you"). The simpler interface marks the chip with a dot. */
  attention?: boolean;
}

export interface SurfaceDescriptor<P extends SurfaceParams = SurfaceParams> {
  /** Stable: persisted in tabs. camelCase letters and digits. */
  id: string;
  /** Launcher row and default tab title. Sentence case, the desktop's word. */
  label: string;
  icon: IconName;
  /**
   * One key, A–Z or 0–9, unique: opens the surface while the launcher has focus. Required
   * unless `launcher` is false.
   */
  shortcut?: string;
  /**
   * Listed in the launcher. Default true. False for a surface that only opens through
   * `openSurface` with its params (a subagent's transcript, from its row in a transcript).
   */
  launcher?: boolean;
  /**
   * Several tabs of this surface may be open at once (two terminals). Default: one, and
   * opening it again focuses it. The launcher ("+") always adds a tab of a `multiple`
   * surface; `openSurface` focuses its most recently visited tab unless `newInstance`
   * (or a new `instanceKey`) asks for another. Later tabs are titled "Terminal 2", "3"…
   * unless `useTab` gives a title.
   */
  multiple?: boolean;
  /**
   * For `multiple` surfaces: tabs with the same key are the same thing, so opening it
   * again focuses that tab and a new key opens a new one (a file by its path). Undefined
   * (or no key for these params): `openSurface` focuses the most recently visited tab.
   */
  instanceKey?(params: P): string | undefined;
  /** Pure: from the context alone, so the launcher, the tabs and tests agree. */
  availability(context: SurfaceContext): Availability;
  /**
   * Check params that come from storage or from `openSurface`. Return undefined to refuse
   * (a restored tab is dropped). Default: accept the record as it is.
   */
  parseParams?(raw: SurfaceParams): P | undefined;
  /** The surface itself, loaded when its first tab shows. Make it with React `lazy`. */
  component: LazyExoticComponent<ComponentType<SurfaceProps<P>>>;
  /** A React hook for the tab chip's title, hint and spinner. Called once per open tab. */
  useTab?(context: SurfaceContext, params: P): TabInfo;
  /**
   * The first time this surface shows in this browser, the pane widens to this many px if
   * it is narrower (terminals, screens), as far as the conversation's minimum allows. Only
   * once (the layout store remembers it): the person can narrow it again with the resizer,
   * and that sticks across tabs, sessions and reloads.
   */
  wantsWidth?: number;
  /**
   * Stay mounted (hidden) when another tab of the same pane is selected, so its state
   * survives (a terminal). Only while the pane itself is mounted: switching sessions,
   * hiding the pane or reloading unmounts every surface, so a surface that holds a live
   * thing (a terminal's process) keeps its id in `params` and reattaches on mount.
   */
  keepMounted?: boolean;
  /**
   * The person closed one of this surface's tabs (its ✕, a middle-click, Delete, or the
   * surface's own `close()`): let go of what the tab holds on a computer (a terminal's
   * shell). Not called when the pane hides, the session changes or the page reloads: those
   * only detach. Called before the tab leaves the pane; must not throw.
   */
  onClose?(tab: { context: SurfaceContext; params: P; tabKey: string; backend: Backend }): void;
  /**
   * The tab holds something on a computer that only `onClose` lets go of (a terminal's
   * shell). Such a tab is never dropped to make room for another (a pane full of them opens
   * nothing more and says so), and its pane is the last to be forgotten from storage.
   */
  holds?(params: P): boolean;
  /**
   * Before a tab closes (its close button, Delete, middle-click, the surface's `close()`):
   * resolve false to keep it open (unsaved edits). `show()` selects the tab, so the
   * surface can ask in place. Default: it closes.
   */
  confirmClose?(tab: { context: SurfaceContext; key: string; params: P; show(): void }): boolean | Promise<boolean>;
  /**
   * True while this tab must not be dropped to make room for a new one (a pane holds at
   * most `MAX_TABS`): unsaved edits. `contextKey` is the pane's (`SurfaceContext.key`).
   * When every tab that could go is kept, opening another is refused and says why.
   */
  keepOpen?(tab: { contextKey: string; params: P }): boolean;
}

/** Make a descriptor. Typed per surface; stored untyped in the list. */
export function defineSurface<P extends SurfaceParams>(descriptor: SurfaceDescriptor<P>): SurfaceDescriptor {
  return descriptor as unknown as SurfaceDescriptor;
}
