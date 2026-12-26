// What a file's tab says and saves, as pure functions (FileView.tsx draws them).

import type { FileText, ReadOnlyReason } from "../../../lib/backend/apis/files";

/** Why a file has no text to show (preview.rs `read_only_message`). */
export function unreadableMessage(reason: ReadOnlyReason | undefined): string {
  switch (reason) {
    case "binary":
      return "Binary files can’t be previewed.";
    case "unsupportedEncoding":
      return "This file’s encoding isn’t supported.";
    case "symlink":
      return "Symlink targets are read-only.";
    case "permissionDenied":
      return "Permission denied.";
    case "tooLarge":
      return "This file is too large to preview.";
    default:
      return "This file can’t be previewed.";
  }
}

/** Why a file that shows is not editable, for the strip above it. */
export function readOnlyNote(file: FileText): string | undefined {
  switch (file.readOnlyReason) {
    case undefined:
      return undefined;
    case "tooLarge":
      return "Large file: read-only, shown without colours.";
    case "mixedLineEndings":
      return "Files with mixed line endings are read-only.";
    case "outsideWorkspace":
      return "Read-only: outside this session’s folder.";
    default:
      return "This file is read-only.";
  }
}

/** What a download holds: the text as the file has it on disk (its line endings and byte order mark). */
export function downloadBytes(file: Pick<FileText, "encoding" | "lineEnding">, text: string): Blob {
  const body = file.lineEnding === "crlf" ? text.replace(/\r?\n/g, "\r\n") : text;
  const parts: BlobPart[] = file.encoding === "utf8Bom" ? ["﻿", body] : [body];
  // A download, never a page: the type keeps the browser from rendering it.
  return new Blob(parts, { type: "application/octet-stream" });
}
