// Syntax colours for a whole file. highlight.js (already a dependency, loaded a language
// at a time through lib/highlight.ts)
// colours the file in one pass, so a block comment or a multi-line string is coloured
// right; its markup is read back into plain tokens per line and never handed to the DOM
// as HTML. Large files are drawn plain: colouring them would hold the page up.

import { resolveLanguage, type Hljs } from "../../../lib/highlight";

export type { Hljs };

/** A run of a line's text in one scope (a highlight.js class such as `hljs-keyword`). */
export interface Token {
  text: string;
  scope?: string;
}

/** Larger files are drawn without colours. */
export const HIGHLIGHT_MAX_BYTES = 512 * 1024;

/** Extensions highlight.js does not know as aliases. */
const EXTRA: Record<string, string> = {
  tsx: "typescript",
  mts: "typescript",
  cts: "typescript",
  mjs: "javascript",
  cjs: "javascript",
  jsonc: "json",
  json5: "json",
  toml: "ini",
  cfg: "ini",
  svg: "xml",
  vue: "xml",
  svelte: "xml",
  plist: "xml",
  h: "c",
  hh: "cpp",
  hpp: "cpp",
  proto: "cpp",
  gradle: "kotlin",
  zsh: "bash",
  mk: "makefile",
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
  ".profile": "bash",
  ".gitconfig": "ini",
  ".editorconfig": "ini",
  ".gitignore": "bash",
};

/** The highlight.js language for a path; undefined = plain. Known before highlight.js loads. */
export function languageFor(path: string): string | undefined {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  // Names come from the computer's folder: `constructor` must not reach a prototype property.
  if (Object.hasOwn(BY_NAME, name)) return BY_NAME[name];
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return undefined;
  if (name.endsWith(".lock")) return undefined;
  const ext = name.slice(dot + 1);
  if (Object.hasOwn(EXTRA, ext)) return EXTRA[ext];
  // highlight.js's own names and aliases: rs, ts, py, yml, sh, md…
  return /^[a-z0-9+#-]{1,12}$/.test(ext) ? resolveLanguage(ext) : undefined;
}

const ENTITY: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#x27;": "'", "&#39;": "'" };

/**
 * highlight.js markup as lines of flat tokens. The markup is only `<span class="…">`,
 * `</span>` and escaped characters; a nested span's text takes the innermost scope, and a
 * scope open across a line break carries on to the next line.
 */
export function markupToLines(html: string): Token[][] {
  const lines: Token[][] = [[]];
  const scopes: string[] = [];
  const push = (text: string) => {
    let rest = text;
    for (;;) {
      const nl = rest.indexOf("\n");
      const piece = nl < 0 ? rest : rest.slice(0, nl);
      if (piece !== "") {
        const line = lines[lines.length - 1] as Token[];
        const scope = scopes[scopes.length - 1];
        const last = line[line.length - 1];
        if (last && last.scope === scope) last.text += piece;
        else line.push(scope === undefined ? { text: piece } : { text: piece, scope });
      }
      if (nl < 0) return;
      lines.push([]);
      rest = rest.slice(nl + 1);
    }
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
  return lines;
}

/** The file's lines as tokens, or null to draw it plain (too large, unknown language, or highlight.js failed). */
export function highlightFile(hljs: Hljs, text: string, path: string): Token[][] | null {
  if (text.length === 0 || text.length > HIGHLIGHT_MAX_BYTES) return null;
  const language = languageFor(path);
  if (!language) return null;
  try {
    const lines = markupToLines(hljs.highlight(text, { language, ignoreIllegals: true }).value);
    // What is drawn must be the file's own text, whatever the markup held.
    const source = text.split("\n");
    if (lines.length !== source.length) return null;
    for (let i = 0; i < lines.length; i++) {
      let joined = "";
      for (const t of lines[i] as Token[]) joined += t.text;
      if (joined !== source[i]) return null;
    }
    return lines;
  } catch {
    return null;
  }
}
