// The explorer's tree as plain data: folders loaded a page at a time, the expanded set, and
// the rows to draw. Rules from the desktop (crates/ui/src/files/model.rs): folders first,
// then files, then symlinks, each by name without case; Git decorations from
// files/git_status.rs, where a folder takes the strongest mark under it.

import type { FileEntry, GitFileStatus, GitStatusState } from "../../../lib/backend/apis/files";
import type { MenuItem } from "../../primitives/Popover";
import { absolutePath, parentPath } from "./paths";

export interface DirState {
  status: "loading" | "ready" | "error";
  entries: readonly FileEntry[];
  nextCursor?: string;
  truncated: boolean;
  /** The sentence to show. */
  error?: string;
  /** Loading the next page. */
  more?: boolean;
}

export type Row =
  | { type: "entry"; key: string; entry: FileEntry; depth: number; expanded: boolean; loading: boolean }
  | { type: "more"; key: string; directory: string; depth: number; loading: boolean }
  | { type: "error"; key: string; directory: string; depth: number; message: string }
  | { type: "loading"; key: string; directory: string; depth: number }
  | { type: "empty"; key: string; directory: string; depth: number };

const RANK: Record<FileEntry["kind"], number> = { directory: 0, file: 1, symlink: 2 };

export function compareEntries(a: FileEntry, b: FileEntry): number {
  const rank = RANK[a.kind] - RANK[b.kind];
  if (rank !== 0) return rank;
  const an = a.name.toLowerCase();
  const bn = b.name.toLowerCase();
  if (an !== bn) return an < bn ? -1 : 1;
  return a.path < b.path ? -1 : a.path > b.path ? 1 : 0;
}

/** Merge a page into a folder's entries: by path, sorted. */
export function mergePage(prev: readonly FileEntry[], page: readonly FileEntry[]): FileEntry[] {
  const byPath = new Map(prev.map((e) => [e.path, e]));
  for (const e of page) byPath.set(e.path, e);
  return [...byPath.values()].sort(compareEntries);
}

/** The rows to draw: the root's entries, and each expanded folder's under it. */
export function flatten(dirs: ReadonlyMap<string, DirState>, expanded: ReadonlySet<string>): Row[] {
  const rows: Row[] = [];
  const walk = (directory: string, depth: number) => {
    const dir = dirs.get(directory);
    if (!dir || (dir.status === "loading" && dir.entries.length === 0)) {
      rows.push({ type: "loading", key: `loading:${directory}`, directory, depth });
      return;
    }
    if (dir.status === "error" && dir.entries.length === 0) {
      rows.push({ type: "error", key: `error:${directory}`, directory, depth, message: dir.error ?? "Couldn’t list the folder." });
      return;
    }
    if (dir.entries.length === 0 && dir.status === "ready") {
      // An empty root shows its own state; an empty folder says so in place.
      if (directory !== "") rows.push({ type: "empty", key: `empty:${directory}`, directory, depth });
      return;
    }
    for (const entry of dir.entries) {
      const isDir = entry.kind === "directory";
      const open = isDir && expanded.has(entry.path);
      const child = dirs.get(entry.path);
      rows.push({ type: "entry", key: entry.path, entry, depth, expanded: open, loading: open && child?.status === "loading" && child.entries.length === 0 });
      if (open) walk(entry.path, depth + 1);
    }
    if (dir.nextCursor !== undefined) rows.push({ type: "more", key: `more:${directory}`, directory, depth, loading: dir.more === true });
  };
  walk("", 0);
  return rows;
}

// ───────────────────────────── Git ─────────────────────────────

/** In the desktop's order: a folder shows the strongest of its children's. */
export type GitMark = "untracked" | "added" | "modified" | "renamed" | "deleted" | "conflict";
const ORDER: readonly GitMark[] = ["untracked", "added", "modified", "renamed", "deleted", "conflict"];

export const GIT_LETTER: Record<GitMark, string> = { untracked: "U", added: "A", modified: "M", renamed: "R", deleted: "D", conflict: "!" };
export const GIT_WORD: Record<GitMark, string> = { untracked: "Untracked", added: "Added", modified: "Modified", renamed: "Renamed", deleted: "Deleted", conflict: "Conflict" };

/** One path's mark (git_status.rs `decoration`). */
export function gitMark(file: Pick<GitFileStatus, "index" | "worktree">): GitMark {
  const states = [file.index, file.worktree];
  const has = (s: GitFileStatus["index"]) => states.includes(s);
  if (has("unmerged") || (file.index === "added" && file.worktree === "added") || (file.index === "deleted" && file.worktree === "deleted")) return "conflict";
  if (has("deleted") && has("untracked")) return "modified";
  if (has("deleted")) return "deleted";
  if (has("renamed") || has("copied")) return "renamed";
  if (has("modified") || has("typeChanged")) return "modified";
  if (has("untracked")) return "untracked";
  return "added";
}

const strongest = (a: GitMark | undefined, b: GitMark): GitMark => (a === undefined || ORDER.indexOf(b) > ORDER.indexOf(a) ? b : a);

const validPath = (p: string) => p !== "" && !p.startsWith("/") && p.split("/").every((s) => s !== "" && s !== "." && s !== "..");

export interface GitMarks {
  files: ReadonlyMap<string, GitMark>;
  directories: ReadonlyMap<string, GitMark>;
}

export const NO_MARKS: GitMarks = { files: new Map(), directories: new Map() };

/** Marks for the tree. A partial status marks nothing (git_status.rs `from_snapshot`). */
export function gitMarks(state: GitStatusState): GitMarks {
  if (state.status !== "ready" || !state.complete) return NO_MARKS;
  const files = new Map<string, GitMark>();
  const directories = new Map<string, GitMark>();
  for (const file of state.files) {
    if (!validPath(file.path)) continue;
    const mark = gitMark(file);
    files.set(file.path, mark);
    for (const path of [file.path, file.oldPath]) {
      if (path === undefined || !validPath(path)) continue;
      for (let dir = parentPath(path); dir !== ""; dir = parentPath(dir)) directories.set(dir, strongest(directories.get(dir), mark));
    }
  }
  return { files, directories };
}

/**
 * A tree row's menu (right-click, the context-menu key, Shift+F10): the desktop's tree menu
 * (files/context_menu.rs) without the actions that change files, which the web app does not
 * have yet (Rename, Delete, Add to chat). Files also get Open.
 */
export function rowMenuItems(
  row: { path: string; kind: FileEntry["kind"] },
  cwd: string | undefined,
  actions: { open(path: string): void; copy(text: string, done: string): void },
): MenuItem[] {
  const items: MenuItem[] = [];
  if (row.kind !== "directory") items.push({ label: "Open", icon: "document", onSelect: () => actions.open(row.path) }, { type: "separator" });
  items.push(
    { label: "Copy path", icon: "copy", onSelect: () => actions.copy(absolutePath(row.path, cwd), "Copied the path") },
    { label: "Copy relative path", icon: "copy", onSelect: () => actions.copy(row.path, "Copied the relative path") },
  );
  return items;
}
