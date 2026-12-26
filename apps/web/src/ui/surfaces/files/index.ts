// Files: the session's checkout on its computer (Files.tsx). As on the desktop, the
// explorer is one tab and each open file is a tab of its own: `openSurface("files")`
// shows the explorer, `openSurface("files", { params: { path } })` the file's tab.

import { lazy } from "react";
import { registerSurface } from "../registered";
import { hostOnline } from "../rules";
import { HIDDEN } from "../types";
import { confirmCloseFile, draftKey, getDraft, isDirty, useDraft } from "./drafts";
import { baseName, parseFileParams, type FileParams } from "./paths";

registerSurface<FileParams>({
  id: "files",
  label: "Files",
  icon: "folder-tree",
  shortcut: "F",
  multiple: true,
  // The explorer is "", a file its path: opening a file again shows its tab.
  instanceKey: (params) => params.path ?? "",
  availability: (context) => (context.kind === "session" ? hostOnline(context) : HIDDEN),
  parseParams: parseFileParams,
  component: lazy(() => import("./Files")),
  wantsWidth: 560,
  // Each tab keeps its own view while another shows, as on the desktop: the explorer its
  // open folders, a file its scroll, and the editor its caret and undo.
  keepMounted: true,
  useTab(context, params) {
    const key = params.path !== undefined && context.kind === "session" ? draftKey(context.key, params.path) : "";
    const dirty = isDirty(useDraft(key));
    // One explorer, whatever its tab key ("files-2" when a file opened first).
    if (params.path === undefined) return { title: "Files" };
    const name = baseName(params.path);
    return { title: name, hint: dirty ? "●" : undefined, description: dirty ? `${params.path}, unsaved changes` : params.path };
  },
  // A file with unsaved edits is never dropped to make room for a new tab.
  keepOpen: ({ contextKey, params }) => params.path !== undefined && isDirty(getDraft(draftKey(contextKey, params.path))),
  confirmClose({ context, params, show }) {
    if (params.path === undefined || context.kind !== "session") return true;
    return confirmCloseFile(draftKey(context.key, params.path), show);
  },
});
