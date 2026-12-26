// Paths as the Files surface handles them. The engine's grammar (workspace_files.rs
// `WorkspaceRelativePath`): workspace-relative, `/`-separated, no `.` or `..`; a session may
// also read a file by absolute path, read-only. Nothing here touches the file system: it
// only decides what to send.

import type { SurfaceParams } from "../types";

/** The engine refuses longer relative paths (MAX_ABSOLUTE_PATH_BYTES is 16 KiB; keep it simple). */
const MAX_PATH = 4096;

export type FileParams = SurfaceParams & {
  /** Absent: the explorer. Workspace-relative, or absolute for a file outside the session's folder. */
  path?: string;
  /** 1-based line to show. */
  line?: number;
  /** Explorer: a path to show in the tree once (Reveal in Files). */
  reveal?: string;
  /** Explorer: show Git-ignored and hidden files too. */
  all?: boolean;
};

export const baseName = (path: string): string => {
  const trimmed = path.replace(/\/+$/, "");
  return trimmed.slice(trimmed.lastIndexOf("/") + 1) || trimmed;
};

/** The folder a path is in: "" for the root. */
export const parentPath = (path: string): string => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");

/** Every folder above a path, outermost first: `a/b/c.ts` → `a`, `a/b`. */
export function ancestors(path: string): string[] {
  const parts = path.split("/").slice(0, -1);
  return parts.map((_, i) => parts.slice(0, i + 1).join("/"));
}

/**
 * The path to ask the engine for, from a path as the transcript or a diff names it. A path
 * inside the session's folder becomes workspace-relative (so it is editable and the same
 * tab as the tree's); one outside stays absolute (read-only); `./` and duplicate slashes
 * go. Undefined when it is not a path the engine would take.
 */
export function workspacePath(raw: string, cwd: string | undefined): string | undefined {
  const posix = fromWindows(raw.trim(), cwd);
  if (posix === undefined) return undefined;
  let path = posix;
  if (path === "" || path.length > MAX_PATH || path.includes("\0")) return undefined;
  path = path.replace(/\/{2,}/g, "/");
  if (path.startsWith("/")) {
    const root = cwd?.replace(/\/+$/, "");
    if (root && path.startsWith(`${root}/`)) path = path.slice(root.length + 1);
    else return path.length > 1 ? path.replace(/\/+$/, "") : undefined;
  }
  while (path.startsWith("./")) path = path.slice(2);
  path = path.replace(/\/+$/, "");
  const parts = path.split("/");
  if (parts.some((p) => p === "" || p === "." || p === "..")) return undefined;
  // The engine refuses `:` in a workspace-relative path (a drive, a stream).
  if (path.includes(":")) return undefined;
  return path;
}

const DRIVE = /^[A-Za-z]:[\\/]/;

/** The session's folder is on a Windows computer (`C:\repo`). */
const isWindowsPath = (path: string | undefined): boolean => path !== undefined && DRIVE.test(path);

/**
 * A path as a Windows agent writes it, in the engine's grammar (`/`-separated, no drive):
 * `C:\repo\src\a.ts` in the session's folder `C:\repo` is `src/a.ts`, `src\a.ts` is
 * `src/a.ts`. The engine reads no other drive path, and a backslash is no separator
 * anywhere else: undefined. Other paths come back as they are.
 */
function fromWindows(path: string, cwd: string | undefined): string | undefined {
  if (!DRIVE.test(path) && !path.includes("\\")) return path;
  if (cwd === undefined || !isWindowsPath(cwd)) return undefined;
  let rest = path;
  if (DRIVE.test(path)) {
    const root = cwd.replace(/[\\/]+$/, "");
    const sep = path.charAt(root.length);
    const fold = (p: string) => p.replace(/\\/g, "/").toLowerCase();
    if (fold(path.slice(0, root.length)) !== fold(root) || (sep !== "\\" && sep !== "/")) return undefined;
    rest = path.slice(root.length + 1);
  }
  if (rest.startsWith("\\") || rest.startsWith("/")) return undefined;
  return rest.replace(/\\/g, "/");
}

/**
 * A path as a reply or a tool names it, resolved the way the agent meant it, then as
 * `workspacePath`: `.` and `..` resolve against the session's folder (so `../README.md`
 * from the checkout is that file, read-only; `src/../a.ts` is `a.ts`). Undefined when it
 * cannot be opened: `~` (the computer's home, which the browser cannot know), or `..`
 * that climbs past the top.
 */
export function linkPath(raw: string, cwd: string | undefined): string | undefined {
  const path = fromWindows(raw.trim(), cwd);
  if (path === undefined || path.startsWith("~")) return undefined;
  const segments = path.split("/");
  if (!segments.some((s) => s === "." || s === "..")) return workspacePath(path, cwd);
  const root = cwd?.replace(/\/+$/, "");
  const absolute = path.startsWith("/");
  const anchored = absolute || (root !== undefined && root.startsWith("/"));
  const out = absolute || !anchored ? [] : (root as string).split("/").filter((s) => s !== "");
  for (const segment of segments) {
    if (segment === "" || segment === ".") continue;
    if (segment === "..") {
      if (out.length === 0) return undefined;
      out.pop();
    } else out.push(segment);
  }
  if (out.length === 0) return undefined;
  return workspacePath(anchored ? `/${out.join("/")}` : out.join("/"), cwd);
}

export const isOutside = (path: string): boolean => path.startsWith("/");

/** The full path on the computer, for Copy path. */
export function absolutePath(path: string, cwd: string | undefined): string {
  if (isOutside(path) || !cwd) return path;
  if (isWindowsPath(cwd)) return `${cwd.replace(/[\\/]+$/, "")}\\${path.replace(/\//g, "\\")}`;
  return `${cwd.replace(/\/+$/, "")}/${path}`;
}

/** Raster images the preview shows (the engine's `read_image` types, without SVG and TIFF: SVG is text, TIFF does not draw). */
const IMAGE = /\.(png|jpe?g|gif|webp|bmp|ico)$/i;
export const isImagePath = (path: string): boolean => IMAGE.test(path);

/** Tab params from storage or `openSurface`: a sane path and line, or nothing (the explorer). */
export function parseFileParams(raw: SurfaceParams): FileParams | undefined {
  const out: FileParams = {};
  if (raw.path !== undefined && raw.path !== null) {
    if (typeof raw.path !== "string") return undefined;
    const path = workspacePath(raw.path, undefined);
    if (path === undefined) return undefined;
    out.path = path;
    if (typeof raw.line === "number" && Number.isInteger(raw.line) && raw.line >= 1 && raw.line <= 10_000_000) out.line = raw.line;
  }
  if (out.path === undefined) {
    const reveal = typeof raw.reveal === "string" ? workspacePath(raw.reveal, undefined) : undefined;
    if (reveal !== undefined && !reveal.startsWith("/")) out.reveal = reveal;
    if (raw.all === true) out.all = true;
  }
  return out;
}

/** A human size: "812 B", "4.1 KB", "9.4 MB". */
export function formatSize(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1000;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}
