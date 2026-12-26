import { describe, expect, test } from "bun:test";
import { findUrls, isDeliberate, lineText, safeUrl } from "./links";

describe("terminal links", () => {
  test("finds http(s) URLs without the sentence's punctuation", () => {
    expect(findUrls("see https://github.com/kestrel-dev/kestrel/pull/42.").map((u) => u.url)).toEqual(["https://github.com/kestrel-dev/kestrel/pull/42"]);
    expect(findUrls("(docs: http://localhost:5173/a?b=1&c=2), and more").map((u) => u.url)).toEqual(["http://localhost:5173/a?b=1&c=2"]);
    expect(findUrls("https://en.wikipedia.org/wiki/Rust_(programming_language)").map((u) => u.url)).toEqual(["https://en.wikipedia.org/wiki/Rust_(programming_language)"]);
    const [u] = findUrls("ab https://x.dev/ cd");
    expect(u).toEqual({ start: 3, end: 17, url: "https://x.dev/" });
  });

  test("only http and https: nothing that runs script or opens an app", () => {
    expect(findUrls("javascript:alert(1) file:///etc/passwd vscode://x ssh://h")).toEqual([]);
    expect(safeUrl("javascript:alert(1)")).toBeUndefined();
    expect(safeUrl("data:text/html,<script>")).toBeUndefined();
    expect(safeUrl("file:///etc/passwd")).toBeUndefined();
    expect(safeUrl("https://example.com/a b")).toBe("https://example.com/a%20b");
    expect(safeUrl("not a url")).toBeUndefined();
  });

  test("a link opens only with ⌘ on a Mac, Ctrl elsewhere, and the main button", () => {
    expect(isDeliberate({ metaKey: false, ctrlKey: false, button: 0 }, true)).toBe(false);
    expect(isDeliberate({ metaKey: true, ctrlKey: false, button: 0 }, true)).toBe(true);
    expect(isDeliberate({ metaKey: false, ctrlKey: true, button: 0 }, true)).toBe(false);
    expect(isDeliberate({ metaKey: false, ctrlKey: true, button: 0 }, false)).toBe(true);
    expect(isDeliberate({ metaKey: true, ctrlKey: false, button: 0 }, false)).toBe(false);
    expect(isDeliberate({ metaKey: true, ctrlKey: true, button: 1 }, true)).toBe(false);
  });

  test("maps text offsets to cell columns past wide glyphs", () => {
    // "界" takes two cells: a wide cell, then an empty one of width 0.
    const cells = [
      { chars: "界", width: 2 },
      { chars: "", width: 0 },
      { chars: " ", width: 1 },
      { chars: "h", width: 1 },
    ];
    const line = {
      length: cells.length,
      getCell: (x: number) => {
        const c = cells[x];
        return c ? ({ getChars: () => c.chars, getWidth: () => c.width } as never) : undefined;
      },
    };
    const { text, columns } = lineText(line);
    expect(text).toBe("界 h");
    expect(columns).toEqual([1, 3, 4]);
  });
});
