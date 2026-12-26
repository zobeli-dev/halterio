// Syntax highlighting, loaded on first use so the first paint does not carry it.
// highlight.js loads a language at a time (lib/highlight.ts).

import { highlighterFor, loadLanguage, resolveLanguage, type Hljs } from "../../../lib/highlight";
import { highlightTree, type CodeNode } from "./parse";

/** Fence names that aren't highlight.js aliases, mapped to the nearest language it has. */
const ALIASES: Record<string, string> = { json5: "json", vue: "xml", svelte: "xml", tf: "ini", dockerfile: "bash", proto: "cpp", luau: "lua" };

/** highlight.js's name for a fence's language; undefined = plain. */
function languageOf(lang: string): string | undefined {
  // The language comes from agent-written text: `constructor` or `__proto__` must not reach
  // an inherited property of the alias table.
  if (typeof lang !== "string") return undefined;
  return resolveLanguage(lang) ?? (Object.hasOwn(ALIASES, lang) ? resolveLanguage(ALIASES[lang] as string) : undefined);
}

/** Longer blocks are left plain: highlighting them would hold the main thread. */
export const HIGHLIGHT_MAX_CHARS = 60_000;

const cache = new Map<string, CodeNode[] | null>();
const CACHE_MAX = 200;

function run(hljs: Hljs, code: string, language: string): CodeNode[] | null {
  try {
    return highlightTree(hljs.highlight(code, { language, ignoreIllegals: true }).value);
  } catch {
    return null;
  }
}

/** The highlighted tree if it is already known, without loading anything. */
export function highlightedNow(code: string, lang: string): CodeNode[] | null | undefined {
  if (lang === "" || code.length > HIGHLIGHT_MAX_CHARS) return null;
  const language = languageOf(lang);
  if (language === undefined) return null;
  const key = `${lang}\n${code}`;
  const hit = cache.get(key);
  if (hit !== undefined) return hit;
  const hljs = highlighterFor(language);
  if (!hljs) return undefined;
  return remember(key, run(hljs, code, language));
}

/** Highlight `code`; null when the language is unknown or the block is too long. */
export async function highlight(code: string, lang: string): Promise<CodeNode[] | null> {
  const now = highlightedNow(code, lang);
  if (now !== undefined) return now;
  const language = languageOf(lang) as string;
  const hljs = await loadLanguage(language);
  return hljs ? remember(`${lang}\n${code}`, run(hljs, code, language)) : null;
}

function remember(key: string, value: CodeNode[] | null): CodeNode[] | null {
  if (cache.size >= CACHE_MAX) cache.delete(cache.keys().next().value as string);
  cache.set(key, value);
  return value;
}
