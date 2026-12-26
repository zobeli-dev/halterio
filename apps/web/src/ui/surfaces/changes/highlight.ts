// Syntax colours for diff lines. highlight.js (already a dependency, loaded a language at
// a time through lib/highlight.ts like the transcript's) colours one line at a time: only rows in view are ever
// highlighted, so the size of the patch does not matter. The cost of going line by line
// is that a construct spanning lines (a block comment, a multi-line string) is coloured
// as if each of its lines stood alone.

import type { Hljs } from "../../../lib/highlight";
import type { Ranges } from "./diff";

export type { Hljs };

/** A run of a line's text in one scope (a highlight.js class such as `hljs-keyword`). */
export interface Token {
  text: string;
  scope?: string;
}

/** A run as drawn: a token, cut where an intra-line change mark starts or ends. */
export interface Piece extends Token {
  mark: boolean;
}

/** Longer lines are left plain: they are minified or generated, and colouring them is slow. */
export const HIGHLIGHT_MAX_LINE = 2000;

const BY_EXTENSION: Record<string, string> = {
  rs: "rust",
  ts: "typescript",
  tsx: "typescript",
  mts: "typescript",
  cts: "typescript",
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  json: "json",
  jsonc: "json",
  json5: "json",
  py: "python",
  pyi: "python",
  go: "go",
  java: "java",
  kt: "kotlin",
  kts: "kotlin",
  swift: "swift",
  c: "c",
  h: "c",
  cc: "cpp",
  cpp: "cpp",
  cxx: "cpp",
  hpp: "cpp",
  hh: "cpp",
  m: "objectivec",
  mm: "objectivec",
  cs: "csharp",
  rb: "ruby",
  php: "php",
  sh: "bash",
  bash: "bash",
  zsh: "bash",
  yaml: "yaml",
  yml: "yaml",
  toml: "ini",
  ini: "ini",
  cfg: "ini",
  md: "markdown",
  markdown: "markdown",
  html: "xml",
  htm: "xml",
  xml: "xml",
  svg: "xml",
  vue: "xml",
  svelte: "xml",
  plist: "xml",
  css: "css",
  scss: "scss",
  less: "less",
  sql: "sql",
  lua: "lua",
  r: "r",
  pl: "perl",
  pm: "perl",
  graphql: "graphql",
  gql: "graphql",
  diff: "diff",
  patch: "diff",
  mk: "makefile",
  proto: "cpp",
  tf: "ini",
};

const BY_NAME: Record<string, string> = {
  makefile: "makefile",
  gnumakefile: "makefile",
  dockerfile: "bash",
  containerfile: "bash",
  gemfile: "ruby",
  rakefile: "ruby",
  ".bashrc": "bash",
  ".zshrc": "bash",
  ".gitconfig": "ini",
  ".editorconfig": "ini",
};

/** The highlight.js language for a file, from its name; undefined = leave it plain. */
export function languageFor(path: string): string | undefined {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  // File names come from the repository: `constructor` or `x.__proto__` must not reach an
  // inherited property of these tables.
  const known = Object.hasOwn(BY_NAME, name) ? BY_NAME[name] : undefined;
  if (known) return known;
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return undefined;
  // `Cargo.lock` and friends are TOML or JSON in all but name, and too long to be worth it.
  if (name.endsWith(".lock")) return undefined;
  const ext = name.slice(dot + 1);
  return Object.hasOwn(BY_EXTENSION, ext) ? BY_EXTENSION[ext] : undefined;
}

const ENTITY: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#x27;": "'", "&#39;": "'" };

/**
 * highlight.js markup as flat tokens. The markup is only `<span class="…">`, `</span>` and
 * five escaped characters; nothing is ever handed to the DOM as HTML. A nested span's
 * text takes the innermost scope. Anything unexpected is kept as text.
 */
export function parseHighlighted(html: string): Token[] {
  const out: Token[] = [];
  const scopes: string[] = [];
  const push = (text: string) => {
    if (text === "") return;
    const scope = scopes[scopes.length - 1];
    const last = out[out.length - 1];
    if (last && last.scope === scope) last.text += text;
    else out.push(scope === undefined ? { text } : { text, scope });
  };
  const re = /<span class="([^"]*)">|<\/span>|&(?:amp|lt|gt|quot|#x27|#39);/g;
  let at = 0;
  for (let m = re.exec(html); m !== null; m = re.exec(html)) {
    push(html.slice(at, m.index));
    at = m.index + m[0].length;
    if (m[1] !== undefined) scopes.push(m[1]);
    else if (m[0] === "</span>") scopes.pop();
    else push(ENTITY[m[0]] ?? m[0]);
  }
  push(html.slice(at));
  return out;
}

/** One line's tokens, or null when it is left plain (unknown language, too long, or highlight.js threw). */
export function highlightLine(hljs: Hljs, text: string, language: string): Token[] | null {
  if (text.length === 0 || text.length > HIGHLIGHT_MAX_LINE) return null;
  try {
    if (!hljs.getLanguage(language)) return null;
    const tokens = parseHighlighted(hljs.highlight(text, { language, ignoreIllegals: true }).value);
    // The text drawn must be the line's own, whatever the markup held.
    let length = 0;
    for (const t of tokens) length += t.text.length;
    return length === text.length ? tokens : null;
  } catch {
    return null;
  }
}

/**
 * Lay the change marks over a line's tokens: each piece is one scope and either wholly
 * marked or not. `tokens: null` is the plain line.
 */
export function withMarks(text: string, tokens: readonly Token[] | null, ranges: Ranges | null): Piece[] {
  const source: readonly Token[] = tokens ?? (text === "" ? [] : [{ text }]);
  if (!ranges || ranges.length === 0) return source.map((t) => ({ ...t, mark: false }));
  const out: Piece[] = [];
  let at = 0;
  let r = 0;
  for (const token of source) {
    const end = at + token.text.length;
    let from = at;
    while (from < end) {
      while (r < ranges.length && (ranges[r] as readonly [number, number])[1] <= from) r++;
      const range = ranges[r];
      const inside = range !== undefined && range[0] <= from;
      const to = Math.min(end, range === undefined ? end : inside ? range[1] : range[0]);
      const piece: Piece = { text: token.text.slice(from - at, to - at), mark: inside };
      if (token.scope !== undefined) piece.scope = token.scope;
      out.push(piece);
      from = to;
    }
    at = end;
  }
  return out;
}
