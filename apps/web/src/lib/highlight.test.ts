import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import core from "highlight.js/lib/core";
import { highlighterFor, highlighting, LANGUAGE_ALIASES, loadLanguage, resolveLanguage } from "./highlight";

// What the app loaded before: highlight.js/lib/common, rebuilt in an instance of its own
// (importing lib/common would register every language in the loader's instance too).
const COMMON = [...readFileSync(require.resolve("highlight.js/lib/common"), "utf8").matchAll(/registerLanguage\('([^']+)'/g)].map((m) => m[1] as string);
const common = core.newInstance();
for (const name of COMMON) common.registerLanguage(name, (await import(`highlight.js/lib/languages/${name}`)).default);

describe("the on-demand highlight.js loader", () => {
  test("knows every language and alias highlight.js/lib/common has, and nothing else", () => {
    const aliases: Record<string, string> = {};
    for (const name of common.listLanguages()) {
      expect(resolveLanguage(name)).toBe(name);
      for (const alias of common.getLanguage(name)?.aliases ?? []) aliases[alias.toLowerCase()] = name;
    }
    expect(LANGUAGE_ALIASES).toEqual(aliases);
  });

  test("resolves any case, and never an inherited property", () => {
    expect(resolveLanguage("TS")).toBe("typescript");
    expect(resolveLanguage("Rust")).toBe("rust");
    expect(resolveLanguage("c++")).toBe("cpp");
    for (const hostile of ["__proto__", "constructor", "toString", "hasOwnProperty", "", "brainfuck"]) expect(resolveLanguage(hostile)).toBeUndefined();
  });

  test("loads a language on demand, and colours it as lib/common does", async () => {
    expect(highlighterFor("vbnet")).toBeUndefined();
    const hljs = await loadLanguage("rs");
    expect(hljs).toBeDefined();
    expect(highlighterFor("rust")).toBe(hljs as NonNullable<typeof hljs>);
    expect(highlighting.get()?.languages.has("rust")).toBe(true);
    expect(highlighterFor("vbnet")).toBeUndefined();
    const code = 'fn main() { let s = "a<b"; } // done';
    expect(hljs!.highlight(code, { language: "rust" }).value).toBe(common.highlight(code, { language: "rust" }).value);
    expect(await loadLanguage("not-a-language")).toBeUndefined();
  });

  test("an embedding language brings the languages it embeds", async () => {
    const hljs = await loadLanguage("html");
    const code = '<style>a { color: red }</style>\n<script>const x = `y`;</script>\n<p class="x">hi</p>';
    expect(hljs?.highlight(code, { language: "xml" }).value).toBe(common.highlight(code, { language: "xml" }).value);
    const md = "# Title\n\n<b>bold</b> and `code`\n";
    const withMd = await loadLanguage("md");
    expect(withMd?.highlight(md, { language: "markdown" }).value).toBe(common.highlight(md, { language: "markdown" }).value);
  });
});
