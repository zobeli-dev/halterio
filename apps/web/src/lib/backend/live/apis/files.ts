// The Files surface's calls over the engine's workspace file RPCs (apis/files.ts). Every
// reply is checked here, field by field: what reaches the UI is plain data, and text is
// only ever shown as text.

import { toMs } from "../../../model/parse";
import { createStore, type ReadableStore } from "../../../store";
import { BackendError, userError } from "../../backend";
import {
  FILES_ACTION,
  type ConflictReason,
  type DirectoryPage,
  type FileChange,
  type FileChangesState,
  type FileEntry,
  type FileEntryKind,
  type FileMatch,
  type FilesApi,
  type FilesTarget,
  type FileText,
  type GitFileState,
  type GitFileStatus,
  type GitStatusState,
  type LineEnding,
  type ReadOnlyReason,
  type TextEncoding,
  type WriteOutcome,
} from "../../apis/files";
import { fromBase64 } from "../files";
import type { LiveApiDeps } from "./deps";

/** `MAX_WORKSPACE_IMAGE_BYTES` and `WORKSPACE_IMAGE_CHUNK_BYTES` (crates/proto entities.rs). */
export const MAX_IMAGE_BYTES = 8 * 1024 * 1024;
export const IMAGE_CHUNK_BYTES = 384 * 1024;

/** The raster types an image preview keeps. SVG and anything else is refused, so no page can ever render in this origin. */
const RASTER = /^image\/(png|jpeg|gif|webp|bmp|x-icon|vnd\.microsoft\.icon|avif)$/i;

const KINDS: readonly FileEntryKind[] = ["file", "directory", "symlink"];
const REASONS: readonly ReadOnlyReason[] = ["binary", "unsupportedEncoding", "mixedLineEndings", "symlink", "tooLarge", "permissionDenied", "notRegularFile", "outsideWorkspace"];
const ENCODINGS: readonly TextEncoding[] = ["utf8", "utf8Bom", "binary", "unsupported"];
const ENDINGS: readonly LineEnding[] = ["lf", "crlf", "mixed", "none"];
const CONFLICTS: readonly ConflictReason[] = ["changed", "deleted", "replaced", "notRegularFile"];
const GIT_STATES: readonly GitFileState[] = ["unchanged", "added", "modified", "deleted", "renamed", "copied", "unmerged", "untracked", "typeChanged"];

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? v : undefined);
const oneOf = <T extends string>(list: readonly T[], v: unknown): T | undefined => (typeof v === "string" && (list as readonly string[]).includes(v) ? (v as T) : undefined);

function bad(action: string, what: string): BackendError {
  return new BackendError("unknown", action, { raw: `${what}: unexpected reply` });
}

export function parseEntry(raw: unknown): FileEntry | undefined {
  if (!isObj(raw)) return undefined;
  const path = str(raw.path);
  const name = str(raw.name);
  const kind = oneOf(KINDS, raw.kind);
  if (!path || !name || !kind) return undefined;
  const entry: FileEntry = { path, name, kind, ignored: raw.ignored === true, readOnly: raw.readOnly === true };
  const size = num(raw.size);
  if (size !== undefined) entry.size = size;
  const modifiedAt = toMs(raw.modifiedAt);
  if (modifiedAt !== undefined) entry.modifiedAt = modifiedAt;
  return entry;
}

export function parsePage(raw: unknown, action: string = FILES_ACTION.list): DirectoryPage {
  if (!isObj(raw) || !Array.isArray(raw.entries)) throw bad(action, "ListWorkspaceDirectory");
  const page: DirectoryPage = {
    directory: str(raw.directory) ?? "",
    entries: raw.entries.flatMap((e) => parseEntry(e) ?? []),
    truncated: raw.truncated === true,
  };
  const checkoutId = str(raw.checkoutId);
  if (checkoutId) page.checkoutId = checkoutId;
  const cursor = str(raw.nextCursor);
  if (cursor) page.nextCursor = cursor;
  return page;
}

export function parseMatches(raw: unknown): FileMatch[] {
  if (!Array.isArray(raw)) throw bad(FILES_ACTION.search, "SearchWorkspaceFiles");
  return raw.flatMap((m): FileMatch[] => {
    if (!isObj(m)) return [];
    const path = str(m.path);
    const kind = oneOf(KINDS, m.kind);
    if (!path || !kind) return [];
    return [{ path, name: str(m.name) || path.slice(path.lastIndexOf("/") + 1), kind }];
  });
}

export function parseFileText(raw: unknown): FileText {
  const action = FILES_ACTION.read;
  if (!isObj(raw)) throw bad(action, "ReadWorkspaceFile");
  const path = str(raw.path);
  const size = num(raw.size);
  const encoding = oneOf(ENCODINGS, raw.encoding);
  if (path === undefined || size === undefined || !encoding) throw bad(action, "ReadWorkspaceFile");
  const file: FileText = { checkoutId: str(raw.checkoutId) ?? "", path, size, encoding, truncated: raw.truncated === true };
  const text = str(raw.text);
  if (text !== undefined) file.text = text;
  const hash = str(raw.contentHash);
  if (hash) file.contentHash = hash;
  const modifiedAt = toMs(raw.modifiedAt);
  if (modifiedAt !== undefined) file.modifiedAt = modifiedAt;
  const lineEnding = oneOf(ENDINGS, raw.lineEnding);
  if (lineEnding) file.lineEnding = lineEnding;
  const reason = oneOf(REASONS, raw.readOnlyReason);
  if (reason) file.readOnlyReason = reason;
  // An unknown reason from a newer engine still means "not editable".
  else if (raw.readOnlyReason !== undefined && raw.readOnlyReason !== null) file.readOnlyReason = "notRegularFile";
  return file;
}

export function parseWriteOutcome(raw: unknown): WriteOutcome {
  const action = FILES_ACTION.write;
  if (!isObj(raw)) throw bad(action, "WriteWorkspaceFile");
  if (raw.status === "written" && isObj(raw.file)) {
    const f = raw.file;
    const path = str(f.path);
    const contentHash = str(f.contentHash);
    const size = num(f.size);
    if (!path || !contentHash || size === undefined) throw bad(action, "WriteWorkspaceFile");
    const out: WriteOutcome = { status: "written", path, contentHash, size };
    const modifiedAt = toMs(f.modifiedAt);
    if (modifiedAt !== undefined) out.modifiedAt = modifiedAt;
    return out;
  }
  if (raw.status === "conflict") {
    const out: WriteOutcome = { status: "conflict", reason: oneOf(CONFLICTS, raw.reason) ?? "changed" };
    const current = str(raw.currentContentHash);
    if (current) out.currentContentHash = current;
    return out;
  }
  throw bad(action, "WriteWorkspaceFile");
}

/** A `WorkspaceGitStatusFrame`: `{status: CheckoutGitStatus | null}`. */
export function parseGitFrame(raw: unknown): GitStatusState {
  if (!isObj(raw) || !isObj(raw.status)) return { status: "unavailable" };
  const s = raw.status;
  const files = Array.isArray(s.files)
    ? s.files.flatMap((f): GitFileStatus[] => {
        if (!isObj(f)) return [];
        const path = str(f.path);
        const index = oneOf(GIT_STATES, f.index);
        const worktree = oneOf(GIT_STATES, f.worktree);
        if (!path || !index || !worktree) return [];
        const out: GitFileStatus = { path, index, worktree };
        const oldPath = str(f.oldPath);
        if (oldPath) out.oldPath = oldPath;
        return [out];
      })
    : [];
  return { status: "ready", checkoutId: str(s.checkoutId) ?? "", revision: str(s.revision) ?? "", complete: s.complete === true, files };
}

/** A `WorkspaceFileChanges` frame, or undefined when it is not one. */
export function parseChanges(raw: unknown): { resync: boolean; changes: FileChange[] } | undefined {
  if (!isObj(raw)) return undefined;
  const list = Array.isArray(raw.changes) ? raw.changes : [];
  const changes = list.flatMap((c): FileChange[] => {
    if (!isObj(c)) return [];
    const path = str(c.path);
    const kind = c.kind === "created" || c.kind === "modified" || c.kind === "removed" || c.kind === "renamed" ? c.kind : undefined;
    if (!path || !kind) return [];
    const out: FileChange = { kind, path };
    const oldPath = str(c.oldPath);
    if (oldPath) out.oldPath = oldPath;
    return [out];
  });
  return { resync: raw.resyncRequired === true, changes };
}

interface ImageChunk {
  checkoutId: string;
  contentHash: string;
  mimeType: string;
  data: string;
  nextOffset: number;
  size: number;
  done: boolean;
}

function parseImageChunk(raw: unknown): ImageChunk | undefined {
  if (!isObj(raw)) return undefined;
  const contentHash = str(raw.contentHash);
  const mimeType = str(raw.mimeType);
  const data = str(raw.data);
  const nextOffset = num(raw.nextOffset);
  const size = num(raw.size);
  if (!contentHash || !mimeType || data === undefined || nextOffset === undefined || size === undefined || typeof raw.done !== "boolean") return undefined;
  return { checkoutId: str(raw.checkoutId) ?? "", contentHash, mimeType, data, nextOffset, size, done: raw.done };
}

/**
 * Read an image in pieces, with the desktop's checks (files/client.rs `read_image`): the
 * checkout, the content hash, the type and the size must not change between pieces, and
 * each piece must start where the last one ended.
 */
export async function readImageChunks(call: (params: Record<string, unknown>) => Promise<unknown>, path: string, checkoutId: string): Promise<Blob> {
  const action = FILES_ACTION.readImage;
  const parts: Uint8Array[] = [];
  let offset = 0;
  let hash: string | undefined;
  let mime: string | undefined;
  let size: number | undefined;
  const changed = () => new BackendError("rejected", action, { detail: "The image changed while it was loading. Try again." });
  for (let i = 0; i <= MAX_IMAGE_BYTES / IMAGE_CHUNK_BYTES; i++) {
    const chunk = parseImageChunk(await call({ path, expectedCheckoutId: checkoutId, offset, expectedContentHash: hash ?? null }));
    if (!chunk) throw bad(action, "ReadWorkspaceImage");
    if (chunk.size > MAX_IMAGE_BYTES || (hash !== undefined && chunk.contentHash !== hash) || (mime !== undefined && chunk.mimeType !== mime) || (size !== undefined && chunk.size !== size)) {
      throw changed();
    }
    if (checkoutId !== "" && chunk.checkoutId !== checkoutId) throw changed();
    if (!RASTER.test(chunk.mimeType)) throw new BackendError("rejected", action, { detail: "Only PNG, JPEG, GIF, WebP, BMP and icon files show here." });
    let part: Uint8Array;
    try {
      part = fromBase64(chunk.data);
    } catch (error) {
      throw userError(action, error);
    }
    if (part.length === 0 || offset + part.length !== chunk.nextOffset || chunk.nextOffset > chunk.size || chunk.done !== (chunk.nextOffset === chunk.size)) throw bad(action, "ReadWorkspaceImage");
    parts.push(part);
    if (chunk.done) return new Blob(parts as BlobPart[], { type: chunk.mimeType.toLowerCase() });
    offset = chunk.nextOffset;
    hash = chunk.contentHash;
    mime = chunk.mimeType;
    size = chunk.size;
  }
  throw new BackendError("rejected", action, { detail: "This image is too large to show here." });
}

const targetKey = (t: FilesTarget) => `${t.deviceId}\n${t.chatId}`;

export function files({ core }: LiveApiDeps): FilesApi {
  const call = <T>(target: FilesTarget, action: string, method: string, params: Record<string, unknown>) =>
    core.hostCall<T>(target.deviceId, action, method, { chatId: target.chatId, ...params });

  const gitStores = new Map<string, ReadableStore<GitStatusState>>();
  const changeStores = new Map<string, ReadableStore<FileChangesState>>();

  return {
    async list(target, directory, options = {}) {
      const raw = await call<unknown>(target, FILES_ACTION.list, "ListWorkspaceDirectory", {
        directory,
        includeIgnored: options.includeIgnored === true,
        ...(options.cursor !== undefined ? { cursor: options.cursor } : {}),
      });
      return parsePage(raw);
    },

    async search(target, query, options = {}) {
      const raw = await call<unknown>(target, FILES_ACTION.search, "SearchWorkspaceFiles", {
        query,
        includeIgnored: options.includeIgnored === true,
        ...(options.limit !== undefined ? { limit: options.limit } : {}),
      });
      return parseMatches(raw);
    },

    async read(target, path) {
      return parseFileText(await call<unknown>(target, FILES_ACTION.read, "ReadWorkspaceFile", { path }));
    },

    readImage(target, path, checkoutId) {
      return readImageChunks((params) => call<unknown>(target, FILES_ACTION.readImage, "ReadWorkspaceImage", params), path, checkoutId);
    },

    async write(target, request) {
      const raw = await call<unknown>(target, FILES_ACTION.write, "WriteWorkspaceFile", {
        path: request.path,
        text: request.text,
        expectedCheckoutId: request.expectedCheckoutId,
        expectedContentHash: request.expectedContentHash,
        encoding: request.encoding,
        lineEnding: request.lineEnding,
      });
      return parseWriteOutcome(raw);
    },

    gitStatus(target) {
      const key = targetKey(target);
      let store = gitStores.get(key);
      if (!store) {
        store = createStore<GitStatusState>(
          { status: "loading" },
          {
            lingerMs: 2_000,
            onActive: (s) => {
              const stream = core.stream<unknown>({
                method: "WatchWorkspaceGitStatus",
                params: () => ({ chatId: target.chatId }),
                route: () => core.routeTo(target.deviceId, "host"),
                onItem: (item) => s.set(parseGitFrame(item)),
                onDown: (error, willRetry) => {
                  // Older engines browse without decorations, as on the desktop.
                  if (!willRetry && /unknown method/i.test(error.message)) s.set({ status: "unsupported" });
                  else if (!willRetry) s.set({ status: "unavailable" });
                },
                onNoRoute: () => s.set({ status: "unavailable" }),
              });
              return () => {
                stream.stop();
                s.set({ status: "loading" });
              };
            },
          },
        );
        gitStores.set(key, store);
      }
      return store;
    },

    changes(target) {
      const key = targetKey(target);
      let store = changeStores.get(key);
      if (!store) {
        store = createStore<FileChangesState>(
          { version: 0, resync: false, changes: [] },
          {
            lingerMs: 2_000,
            onActive: (s) => {
              let opened = false;
              const stream = core.stream<unknown>({
                method: "WatchWorkspaceFiles",
                params: () => ({ chatId: target.chatId }),
                route: () => core.routeTo(target.deviceId, "host"),
                onOpen: () => {
                  // A stream that starts again may have missed changes: everything shown is stale.
                  if (opened) s.update((v) => ({ version: v.version + 1, resync: true, changes: [] }));
                  opened = true;
                },
                onItem: (item) => {
                  const frame = parseChanges(item);
                  if (!frame) return;
                  // The first frame is the baseline (sequence only).
                  if (!frame.resync && frame.changes.length === 0) return;
                  s.update((v) => ({ version: v.version + 1, resync: frame.resync, changes: frame.changes }));
                },
              });
              return () => stream.stop();
            },
          },
        );
        changeStores.set(key, store);
      }
      return store;
    },
  };
}
