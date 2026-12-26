// A file's icon, by kind and name: the explorer's rows, search matches and the file chips
// in replies. No React here, so the transcript can use it without loading the surface.

import type { FileEntry } from "../../../lib/backend/apis/files";
import type { IconName } from "../../primitives/icon-names";
import { isImagePath } from "./paths";

export function entryIcon(entry: Pick<FileEntry, "kind" | "path">, open = false): IconName {
  if (entry.kind === "directory") return open ? "folder-with-files" : "folder";
  if (isImagePath(entry.path)) return "gallery";
  if (/\.(md|markdown|mdx)$/i.test(entry.path)) return "file-markdown";
  if (/\.(txt|log|csv|lock)$/i.test(entry.path) || entry.kind === "symlink" || !baseOf(entry.path).includes(".")) return "document";
  return "file-code";
}

const baseOf = (path: string) => path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
