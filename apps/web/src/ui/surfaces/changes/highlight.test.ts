import { describe, expect, test } from "bun:test";
import hljs from "highlight.js/lib/common";
import { HIGHLIGHT_MAX_LINE, highlightLine, languageFor, parseHighlighted, withMarks } from "./highlight";

describe("languageFor", () => {
  test("goes by extension, whatever the folder or case", () => {
    expect(languageFor("src/routes/audit.rs")).toBe("rust");
    expect(languageFor("apps/web/src/App.TSX")).toBe("typescript");
    expect(languageFor("docs/audit-log.md")).toBe("markdown");
    expect(languageFor("Cargo.toml")).toBe("ini");
    expect(languageFor("a/b/c.yml")).toBe("yaml");
  });

  test("knows a few files by name", () => {
    expect(languageFor("Makefile")).toBe("makefile");
    expect(languageFor("docker/Dockerfile")).toBe("bash");
  });

  test("leaves the rest plain", () => {
    expect(languageFor("LICENSE")).toBeUndefined();
    expect(languageFor("Cargo.lock")).toBeUndefined();
    expect(languageFor("bun.lock")).toBeUndefined();
    expect(languageFor("photo.png")).toBeUndefined();
    expect(languageFor(".env")).toBeUndefined();
  });

  test("every mapped language exists in the bundle that is loaded", () => {
    for (const path of ["a.rs", "a.ts", "a.js", "a.json", "a.py", "a.go", "a.java", "a.kt", "a.swift", "a.c", "a.cpp", "a.m", "a.cs", "a.rb", "a.php", "a.sh", "a.yaml", "a.toml", "a.md", "a.html", "a.css", "a.scss", "a.less", "a.sql", "a.lua", "a.r", "a.pl", "a.graphql", "a.diff", "Makefile"]) {
      const lang = languageFor(path);
      expect(lang).toBeDefined();
      expect(hljs.getLanguage(lang as string)).toBeDefined();
    }
  });
});

describe("parseHighlighted", () => {
  test("reads spans and entities into flat tokens", () => {
    expect(parseHighlighted('<span class="hljs-keyword">const</span> x = <span class="hljs-string">&quot;a &lt; b &amp;&amp; c&quot;</span>;')).toEqual([
      { text: "const", scope: "hljs-keyword" },
      { text: " x = " },
      { text: '"a < b && c"', scope: "hljs-string" },
      { text: ";" },
    ]);
  });

  test("a nested span's text takes the innermost scope, and the outer one resumes", () => {
    expect(parseHighlighted('<span class="hljs-function">fn <span class="hljs-title function_">main</span>()</span> {')).toEqual([
      { text: "fn ", scope: "hljs-function" },
      { text: "main", scope: "hljs-title function_" },
      { text: "()", scope: "hljs-function" },
      { text: " {" },
    ]);
  });

  test("markup it does not know stays text", () => {
    expect(parseHighlighted("a <b>b</b> &nbsp; <script>")).toEqual([{ text: "a <b>b</b> &nbsp; <script>" }]);
    expect(parseHighlighted("</span>x")).toEqual([{ text: "x" }]);
    expect(parseHighlighted("")).toEqual([]);
  });
});

describe("highlightLine", () => {
  test("real highlight.js output keeps the line's text exactly", () => {
    const lines = [
      'pub fn encode(c: &Cursor) -> String { URL_SAFE_NO_PAD.encode(format!("{}:{}", c.created_at, c.id)) }',
      "    let rows: Vec<Row> = sqlx::query_as!(Row, \"SELECT * FROM audit WHERE id < $1\", id) // <tag> & 'q'",
      "/* an unfinished block comment",
      "\tif (a < b && c > d) { return `x${y}`; }",
    ];
    for (const line of lines) {
      const tokens = highlightLine(hljs, line, "rust");
      expect(tokens).not.toBeNull();
      expect((tokens ?? []).map((t) => t.text).join("")).toBe(line);
    }
    expect(highlightLine(hljs, "const x = 1;", "typescript")?.some((t) => t.scope === "hljs-keyword")).toBe(true);
  });

  test("plain for an empty line, an unknown language and a very long line", () => {
    expect(highlightLine(hljs, "", "rust")).toBeNull();
    expect(highlightLine(hljs, "x", "klingon")).toBeNull();
    expect(highlightLine(hljs, "x".repeat(HIGHLIGHT_MAX_LINE + 1), "rust")).toBeNull();
  });
});

describe("withMarks", () => {
  const text = "const limit = 100;";
  const tokens = [{ text: "const", scope: "k" }, { text: " limit = " }, { text: "100", scope: "n" }, { text: ";" }];
  const joined = (pieces: { text: string }[]) => pieces.map((p) => p.text).join("");

  test("no marks: the tokens as they are", () => {
    expect(withMarks(text, tokens, null)).toEqual(tokens.map((t) => ({ ...t, mark: false })));
    expect(withMarks(text, null, [])).toEqual([{ text, mark: false }]);
    expect(withMarks("", null, null)).toEqual([]);
  });

  test("a mark inside one token cuts it in three", () => {
    const pieces = withMarks(text, tokens, [[15, 16]]);
    expect(pieces).toEqual([
      { text: "const", scope: "k", mark: false },
      { text: " limit = ", mark: false },
      { text: "1", scope: "n", mark: false },
      { text: "0", scope: "n", mark: true },
      { text: "0", scope: "n", mark: false },
      { text: ";", mark: false },
    ]);
    expect(joined(pieces)).toBe(text);
  });

  test("a mark across tokens marks each part, keeping its scope", () => {
    const pieces = withMarks(text, tokens, [[3, 8], [14, 18]]);
    expect(pieces).toEqual([
      { text: "con", scope: "k", mark: false },
      { text: "st", scope: "k", mark: true },
      { text: " li", mark: true },
      { text: "mit = ", mark: false },
      { text: "100", scope: "n", mark: true },
      { text: ";", mark: true },
    ]);
    expect(joined(pieces)).toBe(text);
  });

  test("marks on a plain line", () => {
    expect(withMarks("abcdef", null, [[0, 2], [4, 6]])).toEqual([
      { text: "ab", mark: true },
      { text: "cd", mark: false },
      { text: "ef", mark: true },
    ]);
  });

  test("a mark past the end of the text is ignored", () => {
    expect(joined(withMarks("abc", null, [[2, 9], [12, 14]]))).toBe("abc");
  });
});

describe("names that are also Object.prototype properties", () => {
  // A changed file can be called anything; these once returned an inherited function and
  // took the whole page down.
  test("are just unknown languages", () => {
    for (const path of ["src/constructor", "lib/x.__proto__", "a.constructor", "__proto__", "toString", "x.hasOwnProperty"]) {
      const lang = languageFor(path);
      expect(lang).toBeUndefined();
      expect(highlightLine(hljs, "let a = 1;", lang as unknown as string)).toBeNull();
    }
  });
});
