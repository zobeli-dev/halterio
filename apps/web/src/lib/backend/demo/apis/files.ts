// The Files surface's demo API (apis/files.ts) over the checkout in ../fixtures/files.ts.
// Each session's folder (its `cwd`) gets its own copy, so an edit in one session's checkout
// shows in its side chats (same folder) and nowhere else. Saves change the copy and its
// Git status; nothing leaves the page.
//
// `?demoFail=` kinds:
//   files         every call fails
//   fileWrite     saving fails with the engine's reason
//   fileConflict  the first save of each file finds it changed on the computer: the demo
//                 adds a line to the file, and the save reports a conflict

import { createStore, type ReadableStore, type Store } from "../../../store";
import { BackendError, userError } from "../../backend";
import {
  FILES_ACTION,
  type DirectoryPage,
  type FileChangesState,
  type FileEntry,
  type FileMatch,
  type FilesApi,
  type FilesTarget,
  type FileText,
  type GitFileStatus,
  type GitStatusState,
  type WriteOutcome,
} from "../../apis/files";
import { fromBase64 } from "../../live/files";
import { DEMO_GIT, DEMO_TREE, type DemoFile } from "../fixtures/files";
import type { DemoApiDeps } from "./deps";

const MIN = 60_000;
/** The engine's limits (crates/engine/src/workspace_files.rs). */
const MAX_EDITABLE = 1024 * 1024;
const MAX_PREVIEW = 8 * 1024 * 1024;
const PAGE = 500;

interface Checkout {
  id: string;
  files: Map<string, DemoFile & { text?: string; modifiedAt: number }>;
  git: GitFileStatus[];
  gitStore: Store<GitStatusState>;
  changes: Store<FileChangesState>;
  /** Files whose next save finds them changed (`fileConflict`). */
  conflicted: Set<string>;
}

/** FNV-1a over UTF-16 code units, as hex: stands in for the engine's SHA-256. */
export function demoHash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return `fnv-${(h >>> 0).toString(16).padStart(8, "0")}-${text.length}`;
}

const utf8 = (text: string) => new TextEncoder().encode(text).length;
const parentOf = (path: string) => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");
const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);

export function files(deps: DemoApiDeps): FilesApi {
  const checkouts = new Map<string, Checkout>();

  const checkout = (target: FilesTarget, action: string): Checkout => {
    deps.check(action, "files");
    deps.checkHost(target.chatId, action);
    const chat = deps.chat(target.chatId);
    if (!chat) throw new BackendError("notFound", action);
    const root = chat.cwd ?? `~/${chat.id}`;
    let co = checkouts.get(root);
    if (!co) {
      const map = new Map<string, DemoFile & { text?: string; modifiedAt: number }>();
      for (const [path, file] of Object.entries(DEMO_TREE)) {
        const text = typeof file.text === "function" ? undefined : file.text;
        map.set(path, { ...file, text, modifiedAt: deps.t0 - file.ageMin * MIN });
      }
      const git = DEMO_GIT.map((g) => ({ ...g }));
      co = {
        id: chat.checkoutId ?? `co-${root}`,
        files: map,
        git,
        gitStore: createStore<GitStatusState>({ status: "ready", checkoutId: chat.checkoutId ?? `co-${root}`, revision: "r1", complete: true, files: git }),
        changes: createStore<FileChangesState>({ version: 0, resync: false, changes: [] }),
        conflicted: new Set(),
      };
      checkouts.set(root, co);
    }
    return co;
  };

  /** The text of a file, generating the large one on first read. */
  const textOf = (co: Checkout, path: string): string | undefined => {
    const file = co.files.get(path);
    if (!file) return undefined;
    if (file.text === undefined) {
      const source = DEMO_TREE[path]?.text;
      if (typeof source === "function") file.text = source();
    }
    return file.text;
  };

  const sizeOf = (co: Checkout, path: string): number => {
    const file = co.files.get(path);
    if (!file) return 0;
    if (file.size !== undefined) return file.size;
    if (file.base64 !== undefined) return fromBase64(file.base64).length;
    const text = textOf(co, path) ?? "";
    return utf8(file.crlf ? text.replace(/\n/g, "\r\n") : text);
  };

  const entry = (co: Checkout, path: string, file: DemoFile & { modifiedAt: number }): FileEntry => ({
    path,
    name: nameOf(path),
    kind: file.kind,
    ...(file.kind === "file" ? { size: sizeOf(co, path) } : {}),
    modifiedAt: file.modifiedAt,
    ignored: file.ignored === true,
    readOnly: file.kind !== "file",
  });

  // As the live backend words it: the engine's `notFound` code.
  const notFound = (action: string) => new BackendError("notFound", action);

  const setGit = (co: Checkout, path: string) => {
    if (!co.git.some((g) => g.path === path)) co.git = [...co.git, { path, index: "unchanged", worktree: "modified" }];
    const prev = co.gitStore.get();
    const revision = prev.status === "ready" ? `r${Number(prev.revision.slice(1)) + 1}` : "r1";
    co.gitStore.set({ status: "ready", checkoutId: co.id, revision, complete: true, files: co.git });
  };

  return {
    async list(target, directory, options = {}) {
      const co = checkout(target, FILES_ACTION.list);
      await deps.sleep(120);
      if (directory !== "" && co.files.get(directory)?.kind !== "directory") throw notFound(FILES_ACTION.list);
      const children = [...co.files.entries()]
        .filter(([path, file]) => parentOf(path) === directory && (options.includeIgnored === true || file.ignored !== true))
        .map(([path, file]) => entry(co, path, file));
      const start = options.cursor !== undefined ? Number(options.cursor) || 0 : 0;
      const page: DirectoryPage = { checkoutId: co.id, directory, entries: children.slice(start, start + PAGE), truncated: false };
      if (start + PAGE < children.length) page.nextCursor = String(start + PAGE);
      return page;
    },

    async search(target, query, options = {}) {
      const co = checkout(target, FILES_ACTION.search);
      await deps.sleep(90);
      const q = query.trim().toLowerCase();
      if (q === "") return [];
      const scored: { match: FileMatch; score: number }[] = [];
      for (const [path, file] of co.files) {
        if (file.ignored && options.includeIgnored !== true) continue;
        const score = fuzzyScore(path.toLowerCase(), q);
        if (score !== null) scored.push({ match: { path, name: nameOf(path), kind: file.kind }, score });
      }
      scored.sort((a, b) => b.score - a.score || a.match.path.localeCompare(b.match.path));
      return scored.slice(0, Math.min(200, options.limit ?? 200)).map((s) => s.match);
    },

    async read(target, path) {
      const co = checkout(target, FILES_ACTION.read);
      await deps.sleep(140);
      const file = co.files.get(path);
      if (!file || file.kind === "directory") throw notFound(FILES_ACTION.read);
      const base: FileText = { checkoutId: co.id, path, size: sizeOf(co, path), modifiedAt: file.modifiedAt, encoding: "unsupported", truncated: false };
      if (file.kind === "symlink") return { ...base, readOnlyReason: "symlink" };
      if (base.size > MAX_PREVIEW) return { ...base, readOnlyReason: "tooLarge", truncated: true };
      if (file.binary || file.base64 !== undefined) return { ...base, encoding: "binary", contentHash: `bin-${path}`, readOnlyReason: "binary" };
      const text = textOf(co, path) ?? "";
      const out: FileText = { ...base, text, contentHash: demoHash(text), encoding: "utf8", lineEnding: file.crlf ? "crlf" : text.includes("\n") ? "lf" : "none" };
      if (base.size > MAX_EDITABLE) out.readOnlyReason = "tooLarge";
      return out;
    },

    async readImage(target, path, checkoutId) {
      const co = checkout(target, FILES_ACTION.readImage);
      await deps.sleep(160);
      const file = co.files.get(path);
      if (!file?.base64) throw new BackendError("rejected", FILES_ACTION.readImage, { detail: "Only PNG, JPEG, GIF, WebP, BMP and icon files show here." });
      if (checkoutId !== co.id) throw new BackendError("rejected", FILES_ACTION.readImage, { detail: "The image changed while it was loading. Try again." });
      return new Blob([fromBase64(file.base64) as BlobPart], { type: "image/png" });
    },

    async write(target, request): Promise<WriteOutcome> {
      const action = FILES_ACTION.write;
      const co = checkout(target, action);
      deps.check(action);
      try {
        deps.check(action, "fileWrite");
      } catch {
        // The engine's own text, read as the live backend reads it.
        throw userError(action, "Permission denied (os error 13)");
      }
      await deps.sleep(200);
      if (request.expectedCheckoutId !== co.id) throw new BackendError("rejected", action, { detail: "Workspace changed since this file was opened. Switch back to save your edits." });
      const file = co.files.get(request.path);
      if (!file) return { status: "conflict", reason: "deleted" };
      if (file.kind !== "file" || file.binary || file.base64 !== undefined) return { status: "conflict", reason: "notRegularFile" };
      if (request.text.includes("\r")) throw new BackendError("rejected", action, { detail: "Write text must use normalized LF line endings." });
      if (utf8(request.text) > MAX_EDITABLE) throw new BackendError("rejected", action, { detail: "This file is larger than 1 MB, the most that can be edited." });
      const current = textOf(co, request.path) ?? "";
      // `fileConflict`: someone (the agent) edits the file on the computer first.
      if (!co.conflicted.has(request.path)) {
        try {
          deps.check(action, "fileConflict");
        } catch {
          co.conflicted.add(request.path);
          const changed = `${current}// Edited on the computer while you were editing.\n`;
          file.text = changed;
          file.modifiedAt = deps.now();
          setGit(co, request.path);
          co.changes.update((v) => ({ version: v.version + 1, resync: false, changes: [{ kind: "modified", path: request.path }] }));
          return { status: "conflict", reason: "changed", currentContentHash: demoHash(changed) };
        }
      }
      if (demoHash(current) !== request.expectedContentHash) return { status: "conflict", reason: "changed", currentContentHash: demoHash(current) };
      file.text = request.text;
      file.crlf = request.lineEnding === "crlf";
      file.modifiedAt = deps.now();
      setGit(co, request.path);
      co.changes.update((v) => ({ version: v.version + 1, resync: false, changes: [{ kind: "modified", path: request.path }] }));
      return { status: "written", path: request.path, contentHash: demoHash(request.text), size: sizeOf(co, request.path), modifiedAt: file.modifiedAt };
    },

    gitStatus(target): ReadableStore<GitStatusState> {
      try {
        return checkout(target, FILES_ACTION.list).gitStore;
      } catch {
        return createStore<GitStatusState>({ status: "unavailable" });
      }
    },

    changes(target): ReadableStore<FileChangesState> {
      try {
        return checkout(target, FILES_ACTION.list).changes;
      } catch {
        return createStore<FileChangesState>({ version: 0, resync: false, changes: [] });
      }
    },
  };
}

/** Subsequence match with a bonus for matches in the file name and for consecutive runs; null = no match. */
export function fuzzyScore(path: string, query: string): number | null {
  let score = 0;
  let at = 0;
  let run = 0;
  const nameStart = path.lastIndexOf("/") + 1;
  for (const ch of query) {
    const found = path.indexOf(ch, at);
    if (found < 0) return null;
    run = found === at ? run + 1 : 0;
    score += 1 + run * 2 + (found >= nameStart ? 3 : 0);
    at = found + 1;
  }
  if (path.slice(nameStart).startsWith(query)) score += 20;
  return score - path.length * 0.01;
}
