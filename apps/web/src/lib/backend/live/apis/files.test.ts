import { describe, expect, test } from "bun:test";
import { BackendError } from "../../backend";
import { toBase64 } from "../files";
import { parseChanges, parseFileText, parseGitFrame, parsePage, parseWriteOutcome, readImageChunks } from "./files";

describe("files API replies", () => {
  test("a directory page keeps only well-formed entries", () => {
    const page = parsePage({
      checkoutId: "co",
      directory: "src",
      entries: [
        { path: "src/a.ts", name: "a.ts", kind: "file", size: 10, modifiedAt: "2026-11-11T10:00:00Z", ignored: false, readOnly: false },
        { path: "src/x", name: "x", kind: "socket" },
        "nonsense",
      ],
      nextCursor: "500",
      truncated: false,
    });
    expect(page.entries).toEqual([{ path: "src/a.ts", name: "a.ts", kind: "file", size: 10, modifiedAt: Date.parse("2026-11-11T10:00:00Z"), ignored: false, readOnly: false }]);
    expect(page.nextCursor).toBe("500");
    expect(() => parsePage({ entries: "x" })).toThrow(BackendError);
  });

  test("a file's snapshot; an unknown read-only reason still means read-only", () => {
    const file = parseFileText({ checkoutId: "co", path: "a.ts", text: "x", contentHash: "h", size: 1, encoding: "utf8", lineEnding: "lf", truncated: false });
    expect(file).toMatchObject({ text: "x", contentHash: "h", encoding: "utf8", lineEnding: "lf" });
    expect(file.readOnlyReason).toBeUndefined();
    expect(parseFileText({ checkoutId: "co", path: "a", size: 1, encoding: "binary", readOnlyReason: "somethingNew", truncated: false }).readOnlyReason).toBe("notRegularFile");
  });

  test("write outcomes and Git frames", () => {
    expect(parseWriteOutcome({ status: "written", file: { path: "a", contentHash: "h2", size: 3 } })).toEqual({ status: "written", path: "a", contentHash: "h2", size: 3 });
    expect(parseWriteOutcome({ status: "conflict", reason: "deleted" })).toEqual({ status: "conflict", reason: "deleted" });
    expect(() => parseWriteOutcome({ status: "maybe" })).toThrow(BackendError);
    expect(parseGitFrame({ status: null })).toEqual({ status: "unavailable" });
    expect(parseGitFrame({ status: { checkoutId: "co", revision: "r", complete: true, files: [{ path: "a", index: "unchanged", worktree: "modified", oldPath: null }, { path: "b", index: "??", worktree: "x" }] } })).toEqual({
      status: "ready",
      checkoutId: "co",
      revision: "r",
      complete: true,
      files: [{ path: "a", index: "unchanged", worktree: "modified" }],
    });
    expect(parseChanges({ sequence: 3, resyncRequired: false, changes: [{ kind: "renamed", path: "b", oldPath: "a" }, { kind: "?", path: "c" }] })).toEqual({ resync: false, changes: [{ kind: "renamed", path: "b", oldPath: "a" }] });
  });

  test("an image arrives in checked pieces", async () => {
    const bytes = Uint8Array.from({ length: 10 }, (_, i) => i);
    const piece = (offset: number, end: number, extra: Record<string, unknown> = {}) => ({
      checkoutId: "co",
      contentHash: "h",
      mimeType: "image/png",
      data: toBase64(bytes.subarray(offset, end)),
      nextOffset: end,
      size: 10,
      done: end === 10,
      ...extra,
    });
    const asked: unknown[] = [];
    const blob = await readImageChunks(async (p) => {
      asked.push(p);
      return (p as { offset: number }).offset === 0 ? piece(0, 6) : piece(6, 10);
    }, "a.png", "co");
    expect(Array.from(new Uint8Array(await blob.arrayBuffer()))).toEqual(Array.from(bytes));
    expect(asked).toEqual([
      { path: "a.png", expectedCheckoutId: "co", offset: 0, expectedContentHash: null },
      { path: "a.png", expectedCheckoutId: "co", offset: 6, expectedContentHash: "h" },
    ]);
    // The file changed between pieces.
    const changed = await readImageChunks(async (p) => ((p as { offset: number }).offset === 0 ? piece(0, 6) : piece(6, 10, { contentHash: "other" })), "a.png", "co").catch((e: unknown) => e);
    expect((changed as BackendError).message).toBe("Couldn’t load the image. The image changed while it was loading. Try again.");
    // SVG is never an image here.
    const svg = await readImageChunks(async () => piece(0, 10, { mimeType: "image/svg+xml" }), "a.svg", "co").catch((e: unknown) => e);
    expect((svg as BackendError).message).toBe("Couldn’t load the image. Only PNG, JPEG, GIF, WebP, BMP and icon files show here.");
  });
});
