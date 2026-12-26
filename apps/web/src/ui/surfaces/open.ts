// Open a right-pane surface from anywhere in the app: a transcript row, the composer, the
// sidebar, the Computers page. The one module of src/ui/surfaces a feature folder imports.
//
//   openSurface("changes")                                   the open session's Changes
//   openSurface("pullRequest", { chatId })                   another session's (navigates there)
//   openSurface("terminal")                                  the terminal tab visited last, or a new one
//   openSurface("terminal", { newInstance: true })           another terminal
//   openSurface("files", { params: { path: "src/a.ts" } })   a file, or its tab if open
//   openSurface("cloudDesktop", { computer: deviceId })      a computer's pane, on the Computers page
//
// Opening focuses the surface's tab when one is open (a single-instance surface's; the
// same `instanceKey`; or, for a `multiple` surface without one, the tab visited last), and
// otherwise adds a tab after the showing one. `newInstance` always adds one. It also opens
// the pane. A surface that is unavailable there still opens: its tab says why.

import { getRoute, navigate } from "../../app/router";
import { contextKey } from "./context";
import { linkPath } from "./files/paths";
import { getPane, openInPane, setPaneComputer, type OpenOptions } from "./store";

export interface OpenSurfaceOptions extends OpenOptions {
  /** The session whose pane to use. Default: the open session. A different one is navigated to. */
  chatId?: string;
  /** Use this computer's pane instead of a session's; shown on the Computers page (navigated to). */
  computer?: string;
}

/** Open or focus a surface. False when there is no pane to open it in, or the surface is unknown. */
export function openSurface(surface: string, options: OpenSurfaceOptions = {}): boolean {
  const { chatId, computer, ...rest } = options;
  const route = getRoute();
  if (computer !== undefined) {
    if (!openInPane(contextKey({ computer }), surface, rest)) return false;
    setPaneComputer(computer);
    if (route.name !== "computers") navigate({ name: "computers" });
    return true;
  }
  const target = chatId ?? (route.name === "session" ? route.chatId : undefined);
  if (target === undefined) return false;
  if (!openInPane(contextKey({ chatId: target }), surface, rest)) return false;
  if (route.name !== "session" || route.chatId !== target) navigate({ name: "session", chatId: target });
  return true;
}

/**
 * Open a file in the session's Files surface, from a path as a transcript or a diff names
 * it: absolute inside the session's folder (`cwd`) becomes workspace-relative, so it is the
 * tree's tab and editable; absolute elsewhere opens read-only; `..` resolves against `cwd`
 * (`linkPath`). False when it is not a path that can open.
 */
export function openFile(path: string, options: { chatId?: string; cwd?: string; line?: number } = {}): boolean {
  const target = linkPath(path, options.cwd);
  if (target === undefined) return false;
  const params: Record<string, string | number> = { path: target };
  if (options.line !== undefined && Number.isInteger(options.line) && options.line >= 1) params.line = options.line;
  return openSurface("files", { params, ...(options.chatId !== undefined ? { chatId: options.chatId } : {}) });
}

/**
 * Show a workspace-relative path in the session's Files explorer (Reveal in Files). The
 * explorer keeps its eye (hidden and ignored files shown or not); it turns the eye on
 * itself when the path is hidden or ignored.
 */
export function revealFile(path: string, options: { chatId?: string } = {}): boolean {
  const route = getRoute();
  const chatId = options.chatId ?? (route.name === "session" ? route.chatId : undefined);
  if (chatId === undefined) return false;
  const explorer = getPane(contextKey({ chatId })).tabs.find((t) => t.surface === "files" && (t.params.path === undefined || t.params.path === null));
  return openSurface("files", { chatId, params: { reveal: path, ...(explorer?.params.all === true ? { all: true } : {}) } });
}

/** Close the computer pane on the Computers page. */
export function closeComputerPane(): void {
  setPaneComputer(null);
}

export { contextKey } from "./context";
export type { SurfaceContextRef } from "./types";
