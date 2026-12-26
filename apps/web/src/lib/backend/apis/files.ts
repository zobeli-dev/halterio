// The Files surface's calls: browse, read and write a session's checkout on its computer
// (WA11). The engine's workspace file RPCs (crates/rpc/src/lib.rs `methods`, handlers in
// crates/engine/src/workspace_files.rs), the same ones the desktop's Files surface uses
// (crates/ui/src/files/client.rs).
//
// Every call names the session (`chatId`): the engine resolves it to the session's own
// folder and refuses paths outside it, except that a read may name an absolute path
// (read-only, `outsideWorkspace`). Paths are workspace-relative and `/`-separated, as the
// engine sends them. All calls go to the session's computer ("host" in backend.ts).
//
// Limits are the engine's: a directory page holds 500 entries (50 000 in all), a search
// at most 200 matches and 256 characters of query, a text read up to 8 MiB (larger reads
// `tooLarge` without text), an editable file up to 1 MiB, an image up to 8 MiB.

import type { ReadableStore } from "../../store";

/** The session whose checkout the call is about, and the computer that hosts it. */
export interface FilesTarget {
  chatId: string;
  deviceId: string;
}

export type FileEntryKind = "file" | "directory" | "symlink";

/** `WorkspaceEntry`. */
export interface FileEntry {
  /** Workspace-relative, `/`-separated. */
  path: string;
  name: string;
  kind: FileEntryKind;
  /** Files only. */
  size?: number;
  /** Epoch ms. */
  modifiedAt?: number;
  /** Ignored by Git (only listed when `includeIgnored`). */
  ignored: boolean;
  readOnly: boolean;
}

/** `WorkspaceDirectoryPage`. */
export interface DirectoryPage {
  /** Identity of the checkout the page was read from. */
  checkoutId?: string;
  directory: string;
  entries: FileEntry[];
  /** More entries: pass it as `cursor`. */
  nextCursor?: string;
  /** The directory holds more than the engine lists (50 000). */
  truncated: boolean;
}

/** `WorkspaceFileSearchMatch`. */
export interface FileMatch {
  path: string;
  name: string;
  kind: FileEntryKind;
}

/** Why a file cannot be edited (`WorkspaceReadOnlyReason`). */
export type ReadOnlyReason =
  | "binary"
  | "unsupportedEncoding"
  | "mixedLineEndings"
  | "symlink"
  | "tooLarge"
  | "permissionDenied"
  | "notRegularFile"
  | "outsideWorkspace";

export type TextEncoding = "utf8" | "utf8Bom" | "binary" | "unsupported";
export type LineEnding = "lf" | "crlf" | "mixed" | "none";

/** `WorkspaceFileText`: a snapshot of one file. */
export interface FileText {
  /** The checkout the snapshot came from; a write must name it. Empty for a file outside the session's folder. */
  checkoutId: string;
  path: string;
  /** Absent for binary, undecodable, too large and non-regular files: see `readOnlyReason`. Line endings are `\n`. */
  text?: string;
  /** What a write must name as `expectedContentHash`. */
  contentHash?: string;
  /** Bytes on disk. */
  size: number;
  modifiedAt?: number;
  encoding: TextEncoding;
  lineEnding?: LineEnding;
  /** Set when the file is read-only; editable files have none. */
  readOnlyReason?: ReadOnlyReason;
  /** Larger than the engine's 8 MiB preview limit. */
  truncated: boolean;
}

/** `WriteWorkspaceFileRequest` without the target. */
export interface WriteFileRequest {
  path: string;
  /** With `\n` line endings; the engine writes `lineEnding`. */
  text: string;
  expectedCheckoutId: string;
  /** The `contentHash` of the snapshot the edit started from. The engine refuses the write if the file on disk differs. */
  expectedContentHash: string;
  encoding: "utf8" | "utf8Bom";
  lineEnding: "lf" | "crlf";
}

export type ConflictReason = "changed" | "deleted" | "replaced" | "notRegularFile";

/** `WriteWorkspaceFileOutcome`. A conflict wrote nothing. */
export type WriteOutcome =
  | { status: "written"; path: string; contentHash: string; size: number; modifiedAt?: number }
  | { status: "conflict"; reason: ConflictReason; currentContentHash?: string };

export type GitFileState = "unchanged" | "added" | "modified" | "deleted" | "renamed" | "copied" | "unmerged" | "untracked" | "typeChanged";

/** `GitFileStatus`: one path's index and working-tree states. */
export interface GitFileStatus {
  path: string;
  oldPath?: string;
  index: GitFileState;
  worktree: GitFileState;
}

/**
 * The checkout's Git status, metadata only (`WatchWorkspaceGitStatus`).
 *   loading      not heard yet
 *   ready        `complete: false` means partial, not clean
 *   unavailable  not a Git checkout, or the engine stopped reporting it
 *   unsupported  the engine predates the stream: browse without decorations
 */
export type GitStatusState =
  | { status: "loading" }
  | { status: "ready"; checkoutId: string; revision: string; complete: boolean; files: GitFileStatus[] }
  | { status: "unavailable" }
  | { status: "unsupported" };

export type FileChangeKind = "created" | "modified" | "removed" | "renamed";

export interface FileChange {
  kind: FileChangeKind;
  path: string;
  oldPath?: string;
}

/**
 * What changed in the checkout on the computer (`WatchWorkspaceFiles`). `version` grows
 * with every frame; `changes` is that frame's. `resync` = the engine lost track: reload
 * everything shown.
 */
export interface FileChangesState {
  version: number;
  resync: boolean;
  changes: readonly FileChange[];
}

export interface FilesApi {
  /** One page of a directory ("" = the root). RPC: `ListWorkspaceDirectory {chatId, directory, includeIgnored, cursor?}` (host). */
  list(target: FilesTarget, directory: string, options?: { includeIgnored?: boolean; cursor?: string }): Promise<DirectoryPage>;
  /** Files and folders by name, best first. RPC: `SearchWorkspaceFiles {chatId, query, includeIgnored, limit?}` (host). */
  search(target: FilesTarget, query: string, options?: { includeIgnored?: boolean; limit?: number }): Promise<FileMatch[]>;
  /** RPC: `ReadWorkspaceFile {chatId, path}` (host). */
  read(target: FilesTarget, path: string): Promise<FileText>;
  /**
   * An image's bytes, in 384 KiB pieces, checked against the snapshot's identity. SVG is
   * not an image here (it is text). RPC: `ReadWorkspaceImage {chatId, path, expectedCheckoutId, offset, expectedContentHash}` (host).
   */
  readImage(target: FilesTarget, path: string, checkoutId: string): Promise<Blob>;
  /** Save. A `conflict` outcome wrote nothing. RPC: `WriteWorkspaceFile {chatId, …}` (host). */
  write(target: FilesTarget, request: WriteFileRequest): Promise<WriteOutcome>;
  /** RPC stream: `WatchWorkspaceGitStatus {chatId}` (host). The same store for the same target. */
  gitStatus(target: FilesTarget): ReadableStore<GitStatusState>;
  /** RPC stream: `WatchWorkspaceFiles {chatId}` (host). The same store for the same target. */
  changes(target: FilesTarget): ReadableStore<FileChangesState>;
}

/** Action phrases for this API's errors ("Couldn’t open the file because …"). */
export const FILES_ACTION = {
  list: "list the folder",
  search: "search files",
  read: "open the file",
  readImage: "load the image",
  write: "save the file",
} as const;
