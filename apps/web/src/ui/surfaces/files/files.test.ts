import { afterEach, describe, expect, test } from "bun:test";
import hljs from "highlight.js/lib/common";
import type { FileEntry, FileText, GitStatusState } from "../../../lib/backend/apis/files";
import { createDemoBackend } from "../../../lib/backend/demo";
import { S } from "../../../lib/backend/demo/data";
import type { SessionView, WorkspaceSnapshot } from "../../../lib/model/view";
import { contextKey } from "../context";
import { acceptParams, instanceKeyOf, surfaceById } from "../registry";
import { getPane, openInPane, paneActions, resetSurfaceStore } from "../store";
import type { SurfaceContext } from "../types";
import { indentUnit, lineStarts, recallSpot, rememberSpot } from "./CodeView";
import { quickOpen, searchKey, type SearchResult } from "./search";
import { revealFile } from "../open";
import { answerClose, confirmCloseFile, draftKey, getDraft, hasDirtyDrafts, isDirty, reloadDecision, resetDrafts, setDraft } from "./drafts";
import { MAX_TABS } from "../tabs";
import { downloadBytes, readOnlyNote, unreadableMessage } from "./view";
import { highlightFile, languageFor, markupToLines } from "./highlight";
import { ancestors, absolutePath, formatSize, isImagePath, linkPath, parseFileParams, workspacePath } from "./paths";
import { compareEntries, flatten, gitMark, gitMarks, mergePage, rowMenuItems, type DirState } from "./tree";

const entry = (path: string, kind: FileEntry["kind"] = "file"): FileEntry => ({ path, name: path.slice(path.lastIndexOf("/") + 1), kind, ignored: false, readOnly: false });
const ready = (entries: FileEntry[], extra: Partial<DirState> = {}): DirState => ({ status: "ready", entries: mergePage([], entries), truncated: false, ...extra });
const text = (t: string, extra: Partial<FileText> = {}): FileText => ({ checkoutId: "co", path: "a.ts", text: t, contentHash: "h1", size: t.length, encoding: "utf8", lineEnding: "lf", truncated: false, ...extra });

afterEach(() => {
  resetDrafts();
  resetSurfaceStore();
});

describe("paths", () => {
  test("a path inside the session's folder becomes relative; one outside stays absolute", () => {
    expect(workspacePath("/repo/src/a.ts", "/repo")).toBe("src/a.ts");
    expect(workspacePath("/repo/src/a.ts", "/repo/")).toBe("src/a.ts");
    expect(workspacePath("/elsewhere/a.ts", "/repo")).toBe("/elsewhere/a.ts");
    expect(workspacePath("/repository/a.ts", "/repo")).toBe("/repository/a.ts");
    expect(workspacePath("./src//a.ts", "/repo")).toBe("src/a.ts");
    expect(workspacePath("src/a.ts/", undefined)).toBe("src/a.ts");
  });

  test("a linked path resolves `.` and `..` against the session's folder; `~` and climbing past the top don't open", () => {
    expect(linkPath("src/a.ts", "/repo")).toBe("src/a.ts");
    expect(linkPath("./src/../a.ts", "/repo")).toBe("a.ts");
    expect(linkPath("src/../a.ts", undefined)).toBe("a.ts");
    expect(linkPath("../README.md", "/repo/app")).toBe("/repo/README.md");
    expect(linkPath("/repo/src/../a.ts", "/repo")).toBe("a.ts");
    for (const bad of ["../README.md", "~/notes.md", "~", "../../x"]) expect(linkPath(bad, undefined)).toBeUndefined();
    expect(linkPath("~/notes.md", "/repo")).toBeUndefined();
    expect(linkPath("../../../x", "/repo")).toBeUndefined();
  });

  test("a Windows session's paths become the engine's; a backslash or drive path elsewhere doesn't open", () => {
    const cwd = "C:\\repo";
    expect(linkPath("C:\\repo\\src\\a.ts", cwd)).toBe("src/a.ts");
    expect(linkPath("c:\\Repo\\src\\a.ts", cwd)).toBe("src/a.ts");
    expect(linkPath("C:/repo/src/a.ts", "C:\\repo\\")).toBe("src/a.ts");
    expect(linkPath("src\\a.ts", cwd)).toBe("src/a.ts");
    expect(linkPath("src\\..\\a.ts", cwd)).toBe("a.ts");
    expect(workspacePath("src\\a.ts", cwd)).toBe("src/a.ts");
    // Another drive, another folder, or rooted on the drive: the engine can't read it.
    for (const bad of ["D:\\repo\\a.ts", "C:\\repository\\a.ts", "C:\\other\\a.ts", "\\a.ts", "C:\\repo"]) expect(linkPath(bad, cwd)).toBeUndefined();
    // Not a Windows session: a backslash is no separator, and the engine refuses it.
    for (const bad of ["C:\\repo\\src\\a.ts", "src\\a.ts", "C:/repo/a.ts"]) {
      expect(linkPath(bad, "/repo")).toBeUndefined();
      expect(linkPath(bad, undefined)).toBeUndefined();
    }
    expect(workspacePath("a:b.ts", "/repo")).toBeUndefined();
    expect(absolutePath("src/a.ts", cwd)).toBe("C:\\repo\\src\\a.ts");
  });

  test("refuses what the engine would refuse", () => {
    for (const bad of ["", "  ", "../a.ts", "src/../a.ts", "src/./a.ts", "/", "a\0b", "x".repeat(5000)]) expect(workspacePath(bad, "/repo")).toBeUndefined();
  });

  test("tab params: a sane path and line, or the explorer's own", () => {
    expect(parseFileParams({})).toEqual({});
    expect(parseFileParams({ path: "src/a.ts", line: 12 })).toEqual({ path: "src/a.ts", line: 12 });
    expect(parseFileParams({ path: "src/a.ts", line: -1 })).toEqual({ path: "src/a.ts" });
    expect(parseFileParams({ path: "../etc/passwd" })).toBeUndefined();
    expect(parseFileParams({ path: 3 })).toBeUndefined();
    expect(parseFileParams({ reveal: "src/a.ts", all: true })).toEqual({ reveal: "src/a.ts", all: true });
    expect(parseFileParams({ reveal: "/abs/a.ts" })).toEqual({});
  });

  test("helpers", () => {
    expect(ancestors("a/b/c.ts")).toEqual(["a", "a/b"]);
    expect(ancestors("c.ts")).toEqual([]);
    expect(absolutePath("src/a.ts", "/repo")).toBe("/repo/src/a.ts");
    expect(absolutePath("/x/a.ts", "/repo")).toBe("/x/a.ts");
    expect(isImagePath("docs/A.PNG")).toBe(true);
    expect(isImagePath("logo.svg")).toBe(false);
    expect(formatSize(812)).toBe("812 B");
    expect(formatSize(4096)).toBe("4.1 KB");
    expect(formatSize(9_437_184)).toBe("9.4 MB");
  });
});

describe("tree", () => {
  test("folders first, then files, then symlinks, by name without case", () => {
    const sorted = [entry("b.ts"), entry("A.ts"), entry("link", "symlink"), entry("z", "directory"), entry("C", "directory")].sort(compareEntries);
    expect(sorted.map((e) => e.path)).toEqual(["C", "z", "A.ts", "b.ts", "link"]);
  });

  test("flattens open folders under their parents, with loading, empty and more rows", () => {
    const dirs = new Map<string, DirState>([
      ["", ready([entry("src", "directory"), entry("docs", "directory"), entry("README.md")], { nextCursor: "500" })],
      ["src", ready([entry("src/a.ts"), entry("src/lib", "directory")])],
      ["src/lib", ready([])],
    ]);
    const rows = flatten(dirs, new Set(["src", "src/lib", "docs"]));
    expect(rows.map((r) => `${r.type}:${r.type === "entry" ? r.entry.path : r.directory}:${r.depth}`)).toEqual([
      "entry:docs:0",
      "loading:docs:1",
      "entry:src:0",
      "entry:src/lib:1",
      "empty:src/lib:2",
      "entry:src/a.ts:1",
      "entry:README.md:0",
      "more::0",
    ]);
  });

  test("a folder that failed shows its sentence", () => {
    const rows = flatten(new Map([["", { status: "error", entries: [], truncated: false, error: "Couldn’t list the folder. Try again." } as DirState]]), new Set());
    expect(rows).toEqual([{ type: "error", key: "error:", directory: "", depth: 0, message: "Couldn’t list the folder. Try again." }]);
  });

  test("Git marks follow the desktop's rules, and folders take the strongest", () => {
    expect(gitMark({ index: "unchanged", worktree: "modified" })).toBe("modified");
    expect(gitMark({ index: "unchanged", worktree: "untracked" })).toBe("untracked");
    expect(gitMark({ index: "added", worktree: "unchanged" })).toBe("added");
    expect(gitMark({ index: "unmerged", worktree: "modified" })).toBe("conflict");
    expect(gitMark({ index: "added", worktree: "added" })).toBe("conflict");
    expect(gitMark({ index: "deleted", worktree: "untracked" })).toBe("modified");
    expect(gitMark({ index: "renamed", worktree: "unchanged" })).toBe("renamed");
    const state: GitStatusState = {
      status: "ready",
      checkoutId: "co",
      revision: "1",
      complete: true,
      files: [
        { path: "src/a.ts", index: "unchanged", worktree: "untracked" },
        { path: "src/lib/b.ts", index: "unchanged", worktree: "modified" },
        { path: "../escape", index: "unchanged", worktree: "modified" },
      ],
    };
    const marks = gitMarks(state);
    expect(marks.files.get("src/a.ts")).toBe("untracked");
    expect(marks.directories.get("src")).toBe("modified");
    expect(marks.directories.get("src/lib")).toBe("modified");
    expect(marks.files.has("../escape")).toBe(false);
    expect(gitMarks({ ...state, complete: false }).files.size).toBe(0);
  });
});

describe("highlight", () => {
  test("markup becomes tokens per line; a span open across a line break carries on", () => {
    const lines = markupToLines('<span class="hljs-comment">/* a\nb */</span> x &lt; y\nz');
    expect(lines).toEqual([[{ text: "/* a", scope: "hljs-comment" }], [{ text: "b */", scope: "hljs-comment" }, { text: " x < y" }], [{ text: "z" }]]);
  });

  test("a whole file is coloured in one pass, and draws its own text", () => {
    const source = "/* one\n two */\nconst x = '<b>';\n";
    const lines = highlightFile(hljs, source, "src/a.ts");
    expect(lines).not.toBeNull();
    expect(lines?.[1]?.[0]?.scope).toBe("hljs-comment");
    expect(lines?.map((l) => l.map((t) => t.text).join(""))).toEqual(source.split("\n"));
  });

  test("languages by alias, by name, and none for unknown or hostile names", () => {
    expect(languageFor("a.rs")).toBe("rust");
    expect(languageFor("a.tsx")).toBe("typescript");
    expect(languageFor("a.yml")).toBe("yaml");
    expect(languageFor("Makefile")).toBe("makefile");
    expect(languageFor("Cargo.lock")).toBeUndefined();
    expect(languageFor("x.constructor")).toBeUndefined();
    expect(languageFor("x.__proto__")).toBeUndefined();
    expect(languageFor("constructor")).toBeUndefined();
    expect(highlightFile(hljs, "plain", "notes.unknownext")).toBeNull();
  });
});

describe("the view's rules", () => {
  test("line starts and the editor's indent", () => {
    expect(lineStarts("a\nbc\n")).toEqual([0, 2, 5]);
    expect(indentUnit("fn x() {\n\tlet a;\n}")).toBe("\t");
    expect(indentUnit("a:\n  b: 1\n    c: 2")).toBe("  ");
    expect(indentUnit("x")).toBe("    ");
  });

  test("messages for files that cannot show or cannot be edited", () => {
    expect(unreadableMessage("binary")).toBe("Binary files can’t be previewed.");
    expect(unreadableMessage("tooLarge")).toBe("This file is too large to preview.");
    expect(readOnlyNote(text("x"))).toBeUndefined();
    expect(readOnlyNote(text("x", { readOnlyReason: "tooLarge" }))).toBe("Large file: read-only, shown without colours.");
    expect(readOnlyNote(text("x", { readOnlyReason: "outsideWorkspace" }))).toBe("Read-only: outside this session’s folder.");
  });

  test("a download keeps the file's line endings and byte order mark", async () => {
    const crlf = await downloadBytes({ encoding: "utf8Bom", lineEnding: "crlf" }, "a\nb\n").arrayBuffer();
    expect(Array.from(new Uint8Array(crlf))).toEqual([0xef, 0xbb, 0xbf, 0x61, 0x0d, 0x0a, 0x62, 0x0d, 0x0a]);
    const blob = downloadBytes({ encoding: "utf8", lineEnding: "lf" }, "<script>");
    expect(blob.type).toBe("application/octet-stream");
  });
});

describe("unsaved edits", () => {
  test("a tab without edits closes; with edits it asks, and the answer decides", async () => {
    const key = draftKey("s:chat", "a.ts");
    expect(confirmCloseFile(key, () => {})).toBe(true);
    setDraft(key, { base: text("one"), text: "one" });
    expect(isDirty(getDraft(key))).toBe(false);
    expect(confirmCloseFile(key, () => {})).toBe(true);
    expect(getDraft(key)).toBeUndefined();

    setDraft(key, { base: text("one"), text: "two" });
    expect(hasDirtyDrafts()).toBe(true);
    let shown = false;
    const keep = confirmCloseFile(key, () => {
      shown = true;
    });
    expect(shown).toBe(true);
    answerClose(false);
    expect(await keep).toBe(false);
    expect(getDraft(key)?.text).toBe("two");

    const close = confirmCloseFile(key, () => {});
    answerClose(true);
    expect(await close).toBe(true);
    expect(getDraft(key)).toBeUndefined();
    expect(hasDirtyDrafts()).toBe(false);
  });

  test("Reload after an outside change asks first when there are unsaved edits, as on the desktop", () => {
    expect(reloadDecision(undefined)).toBe("reloadNow");
    expect(reloadDecision({ base: text("one"), text: "one" })).toBe("reloadNow");
    expect(reloadDecision({ base: text("one"), text: "one, edited" })).toBe("awaitDiscardConfirmation");
    expect(reloadDecision({ base: text("one"), text: "one, edited", conflict: "changed" })).toBe("awaitDiscardConfirmation");
  });
});

function sessionContext(ws: WorkspaceSnapshot, chatId: string): SurfaceContext {
  const session = ws.byId.get(chatId) as SessionView;
  return { kind: "session", key: contextKey({ chatId }), chatId, session, project: undefined, deviceId: session.deviceId, device: ws.deviceById.get(session.deviceId) };
}

describe("a tree row's menu", () => {
  test("Copy path (absolute) and Copy relative path for files and folders; files also Open", () => {
    const labels = (items: ReturnType<typeof rowMenuItems>) => items.flatMap((i) => (i.type === undefined || i.type === "item" ? [String(i.label)] : []));
    const copied: string[] = [];
    let opened = "";
    const actions = { open: (p: string) => void (opened = p), copy: (t: string) => void copied.push(t) };
    const folder = rowMenuItems({ path: "src", kind: "directory" }, "/repo", actions);
    expect(labels(folder)).toEqual(["Copy path", "Copy relative path"]);
    for (const i of folder) if (i.type === undefined || i.type === "item") i.onSelect?.();
    expect(copied).toEqual(["/repo/src", "src"]);
    const file = rowMenuItems({ path: "src/a.ts", kind: "file" }, "/repo", actions);
    expect(labels(file)).toEqual(["Open", "Copy path", "Copy relative path"]);
    const first = file[0];
    if (first && (first.type === undefined || first.type === "item")) first.onSelect?.();
    expect(opened).toBe("src/a.ts");
  });
});

describe("quick open", () => {
  const ready = (query: string, paths: string[], showAll = false): SearchResult => ({
    key: searchKey(query, showAll),
    status: "ready",
    matches: paths.map((path) => ({ path, name: path.slice(path.lastIndexOf("/") + 1), kind: "file" as const })),
  });

  test("Enter opens the best match for the text in the field now", () => {
    expect(quickOpen(ready("readme", ["README.md", "docs/readme.txt"]), searchKey("readme ", false))).toEqual({ action: "open", match: { path: "README.md", name: "README.md", kind: "file" } });
  });

  test("never a match left from what was typed before: it waits for the new text's matches", () => {
    // The reviewer's case: "cargo" came back, then "readme" was typed and Enter pressed at once.
    expect(quickOpen(ready("cargo", ["Cargo.toml"]), searchKey("readme", false))).toEqual({ action: "wait" });
    // Nothing came back yet.
    expect(quickOpen(undefined, searchKey("Cargo.toml", false))).toEqual({ action: "wait" });
    // The eye changed what counts.
    expect(quickOpen(ready("cargo", ["Cargo.toml"]), searchKey("cargo", true))).toEqual({ action: "wait" });
  });

  test("no match, a failed search or an empty field: nothing opens", () => {
    expect(quickOpen(ready("zzz", []), searchKey("zzz", false))).toEqual({ action: "none" });
    expect(quickOpen({ key: searchKey("x", false), status: "error", matches: [], error: "Couldn’t search files." }, searchKey("x", false))).toEqual({ action: "none" });
    expect(quickOpen(ready("", ["a"]), searchKey("  ", false))).toEqual({ action: "none" });
  });
});

describe("where a file's view was", () => {
  test("comes back on mount for the same ask, not for a new line", () => {
    rememberSpot("s:1\na.ts\nedit", { top: 400, line: undefined, selection: [12, 12] });
    expect(recallSpot("s:1\na.ts\nedit", undefined)).toEqual({ top: 400, line: undefined, selection: [12, 12] });
    expect(recallSpot("s:1\na.ts\nedit", 30)).toBeUndefined();
    expect(recallSpot("s:1\nb.ts\nedit", undefined)).toBeUndefined();
    expect(recallSpot(undefined, undefined)).toBeUndefined();
  });
});

describe("the surface", () => {
  const backend = createDemoBackend({ speed: 0 });
  const ws = backend.workspace.get();
  backend.dispose();
  const files = surfaceById("files");

  test("is listed, for sessions whose computer is online", () => {
    expect(files?.label).toBe("Files");
    expect(files?.shortcut).toBe("F");
    expect(files?.availability(sessionContext(ws, S.relay))).toEqual({ state: "available" });
    expect(files?.availability({ kind: "computer", key: "c:x", deviceId: "x", device: undefined })).toEqual({ state: "hidden" });
    const offline = ws.sessions.find((s) => ws.deviceById.get(s.deviceId)?.presence === "offline");
    expect(offline && files?.availability(sessionContext(ws, offline.id)).state).toBe("unavailable");
  });

  test("tabs stay mounted while another shows (scroll, caret and undo survive a tab switch)", () => {
    expect(files?.keepMounted).toBe(true);
  });

  test("Reveal in Files keeps the explorer's eye", () => {
    const key = contextKey({ chatId: S.relay });
    expect(openInPane(key, "files", { params: { all: true } })).toBe(true);
    expect(openInPane(key, "files", { params: { path: "src/a.ts" } })).toBe(true);
    expect(revealFile("src/b.ts", { chatId: S.relay })).toBe(true);
    const pane = getPane(key);
    expect(pane.tabs.find((t) => t.key === pane.active)?.params).toEqual({ reveal: "src/b.ts", all: true });
    expect(pane.tabs.filter((t) => t.params.path === undefined)).toHaveLength(1);
  });

  test("the explorer and each file are tabs of their own; opening a file again shows its tab", () => {
    const key = contextKey({ chatId: S.relay });
    expect(openInPane(key, "files")).toBe(true);
    expect(openInPane(key, "files", { params: { path: "src/a.ts" } })).toBe(true);
    expect(openInPane(key, "files", { params: { path: "src/b.ts" } })).toBe(true);
    expect(openInPane(key, "files", { params: { path: "src/a.ts", line: 3 } })).toBe(true);
    const pane = getPane(key);
    expect(pane.tabs.map((t) => t.params.path ?? "")).toEqual(["", "src/a.ts", "src/b.ts"]);
    expect(pane.tabs.find((t) => t.key === pane.active)?.params).toEqual({ path: "src/a.ts", line: 3 });
    expect(instanceKeyOf("files", { reveal: "src" })).toBe("");
    expect(openInPane(key, "files", { params: { path: "../x" } })).toBe(false);
    expect(acceptParams("files", { path: "/abs/x.ts" })).toEqual({ path: "/abs/x.ts" });
    paneActions.close(key, pane.tabs[1]?.key ?? "");
    expect(getPane(key).tabs).toHaveLength(2);
  });

  test("a full pane never drops a file with unsaved edits to make room; when nothing can go, nothing opens", () => {
    const key = contextKey({ chatId: S.relay });
    expect(openInPane(key, "files", { params: { path: "dirty.rs" } })).toBe(true);
    setDraft(draftKey(key, "dirty.rs"), { base: text("one"), text: "two" });
    for (let i = 1; i < MAX_TABS + 4; i++) expect(openInPane(key, "files", { params: { path: `f${i}.ts` } })).toBe(true);
    let pane = getPane(key);
    expect(pane.tabs).toHaveLength(MAX_TABS);
    expect(pane.tabs.some((t) => t.params.path === "dirty.rs")).toBe(true);

    // Every tab but the showing one has edits: the 17th is refused, the pane stays as it was.
    for (const t of pane.tabs) if (t.key !== pane.active && typeof t.params.path === "string") setDraft(draftKey(key, t.params.path), { base: text("one"), text: "two" });
    const before = getPane(key);
    expect(openInPane(key, "files", { params: { path: "one-more.ts" } })).toBe(false);
    expect(getPane(key)).toBe(before);
    // Opening one that is already a tab still works.
    expect(openInPane(key, "files", { params: { path: "dirty.rs" } })).toBe(true);
    pane = getPane(key);
    expect(pane.tabs.find((t) => t.key === pane.active)?.params.path).toBe("dirty.rs");
  });

  test("closing a file tab with unsaved edits waits for the answer", async () => {
    const context = sessionContext(ws, S.relay);
    const guard = files?.confirmClose;
    expect(guard).toBeDefined();
    setDraft(draftKey(context.key, "a.ts"), { base: text("one"), text: "two" });
    const result = guard?.({ context, key: "files-2", params: { path: "a.ts" }, show: () => {} });
    expect(result).toBeInstanceOf(Promise);
    answerClose(false);
    expect(await result).toBe(false);
    expect(guard?.({ context, key: "files", params: {}, show: () => {} })).toBe(true);
  });
});
