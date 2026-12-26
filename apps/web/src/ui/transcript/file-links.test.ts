import { describe, expect, test } from "bun:test";
import { fileLinkTarget } from "./file-links";

describe("file links in replies", () => {
  test("relative, absolute and file: links name files, with a line when they have one", () => {
    expect(fileLinkTarget("src/a.ts")).toEqual({ path: "src/a.ts" });
    expect(fileLinkTarget("src/a.ts#L12")).toEqual({ path: "src/a.ts", line: 12 });
    expect(fileLinkTarget("src/a.ts#L12-L20")).toEqual({ path: "src/a.ts", line: 12 });
    expect(fileLinkTarget("/repo/src/a.ts:7")).toEqual({ path: "/repo/src/a.ts", line: 7 });
    expect(fileLinkTarget("file:///repo/My%20File.md")).toEqual({ path: "/repo/My File.md" });
  });

  test("web links, anchors and other schemes are not files", () => {
    for (const href of ["https://example.com/a.ts", "javascript:alert(1)", "#section", "//evil.example/a", "mailto:a@b.c", "", "C:x.txt", null]) {
      expect(fileLinkTarget(href)).toBeUndefined();
    }
  });

  test("a Windows drive path is a file (whether it opens is up to the session's folder)", () => {
    expect(fileLinkTarget("C:\\repo\\src\\a.ts:12")).toEqual({ path: "C:\\repo\\src\\a.ts", line: 12 });
    expect(fileLinkTarget("d:/repo/a.ts")).toEqual({ path: "d:/repo/a.ts" });
  });
});
