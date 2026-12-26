// highlight.js for the whole app, loaded a language at a time. The core is one small lazy
// chunk and each language its own: a Rust block in the transcript loads the core and Rust,
// not the 36 languages of `highlight.js/lib/common`. The transcript's code blocks, Changes
// and the file viewer all load through here, so a language loads once per page.
//
// The languages are the ones `lib/common` registers, so what can be coloured hasn't changed.
// Nothing here auto-detects a language (no `highlightAuto`): a block or a file names its
// language, or it is drawn plain. Auto-detection would need every language loaded; it
// should import `lib/common` itself, behind its own lazy import.

import type { HLJSApi, LanguageFn } from "highlight.js";
import { createStore, type ReadableStore } from "./store";

export type Hljs = HLJSApi;

type Loader = () => Promise<{ default: LanguageFn }>;

/** `highlight.js/lib/common`'s languages, by their highlight.js names. */
const LANGUAGES: Record<string, Loader> = {
  xml: () => import("highlight.js/lib/languages/xml"),
  bash: () => import("highlight.js/lib/languages/bash"),
  c: () => import("highlight.js/lib/languages/c"),
  cpp: () => import("highlight.js/lib/languages/cpp"),
  csharp: () => import("highlight.js/lib/languages/csharp"),
  css: () => import("highlight.js/lib/languages/css"),
  markdown: () => import("highlight.js/lib/languages/markdown"),
  diff: () => import("highlight.js/lib/languages/diff"),
  ruby: () => import("highlight.js/lib/languages/ruby"),
  go: () => import("highlight.js/lib/languages/go"),
  graphql: () => import("highlight.js/lib/languages/graphql"),
  ini: () => import("highlight.js/lib/languages/ini"),
  java: () => import("highlight.js/lib/languages/java"),
  javascript: () => import("highlight.js/lib/languages/javascript"),
  json: () => import("highlight.js/lib/languages/json"),
  kotlin: () => import("highlight.js/lib/languages/kotlin"),
  less: () => import("highlight.js/lib/languages/less"),
  lua: () => import("highlight.js/lib/languages/lua"),
  makefile: () => import("highlight.js/lib/languages/makefile"),
  perl: () => import("highlight.js/lib/languages/perl"),
  objectivec: () => import("highlight.js/lib/languages/objectivec"),
  php: () => import("highlight.js/lib/languages/php"),
  "php-template": () => import("highlight.js/lib/languages/php-template"),
  plaintext: () => import("highlight.js/lib/languages/plaintext"),
  python: () => import("highlight.js/lib/languages/python"),
  "python-repl": () => import("highlight.js/lib/languages/python-repl"),
  r: () => import("highlight.js/lib/languages/r"),
  rust: () => import("highlight.js/lib/languages/rust"),
  scss: () => import("highlight.js/lib/languages/scss"),
  shell: () => import("highlight.js/lib/languages/shell"),
  sql: () => import("highlight.js/lib/languages/sql"),
  swift: () => import("highlight.js/lib/languages/swift"),
  yaml: () => import("highlight.js/lib/languages/yaml"),
  typescript: () => import("highlight.js/lib/languages/typescript"),
  vbnet: () => import("highlight.js/lib/languages/vbnet"),
  wasm: () => import("highlight.js/lib/languages/wasm"),
};

/**
 * The aliases those languages declare (`aliases` in each definition), so a name resolves
 * before its language has loaded. highlight.test.ts checks this against highlight.js.
 */
export const LANGUAGE_ALIASES: Record<string, string> = {
  html: "xml", xhtml: "xml", rss: "xml", atom: "xml", xjb: "xml", xsd: "xml", xsl: "xml", plist: "xml", wsf: "xml", svg: "xml",
  sh: "bash", zsh: "bash",
  h: "c",
  cc: "cpp", "c++": "cpp", "h++": "cpp", hpp: "cpp", hh: "cpp", hxx: "cpp", cxx: "cpp",
  cs: "csharp", "c#": "csharp",
  md: "markdown", mkdown: "markdown", mkd: "markdown",
  patch: "diff",
  rb: "ruby", gemspec: "ruby", podspec: "ruby", thor: "ruby", irb: "ruby",
  golang: "go",
  gql: "graphql",
  toml: "ini",
  jsp: "java",
  js: "javascript", jsx: "javascript", mjs: "javascript", cjs: "javascript",
  jsonc: "json",
  kt: "kotlin", kts: "kotlin",
  pluto: "lua",
  mk: "makefile", mak: "makefile", make: "makefile",
  pl: "perl", pm: "perl",
  mm: "objectivec", objc: "objectivec", "obj-c": "objectivec", "obj-c++": "objectivec", "objective-c++": "objectivec",
  text: "plaintext", txt: "plaintext",
  py: "python", gyp: "python", ipython: "python",
  pycon: "python-repl",
  rs: "rust",
  console: "shell", shellsession: "shell",
  yml: "yaml",
  ts: "typescript", tsx: "typescript", mts: "typescript", cts: "typescript",
  vb: "vbnet",
};

/**
 * Languages another one embeds (`subLanguage`): loaded with it, so an HTML block colours
 * its `<script>` and a Markdown block its HTML, as they did with every language loaded.
 */
const EMBEDS: Record<string, readonly string[]> = {
  xml: ["css", "javascript"],
  markdown: ["xml"],
  javascript: ["css", "graphql", "xml"],
  typescript: ["css", "graphql", "xml"],
  "python-repl": ["python"],
  shell: ["bash"],
  "php-template": ["php", "xml"],
  yaml: ["ruby"],
};

/** highlight.js's name for a language or alias (any case); undefined when it isn't one of the languages above. */
export function resolveLanguage(name: string): string | undefined {
  // Names come from agent-written fences and file names: `constructor` or `__proto__` must
  // not reach an inherited property of these tables.
  if (typeof name !== "string") return undefined;
  const key = name.toLowerCase();
  if (Object.hasOwn(LANGUAGES, key)) return key;
  return Object.hasOwn(LANGUAGE_ALIASES, key) ? LANGUAGE_ALIASES[key] : undefined;
}

/** highlight.js with the languages that are ready; a new value each time one is added. */
export interface Highlighting {
  hljs: Hljs;
  /** Languages (highlight.js names) registered together with every language they embed. */
  languages: ReadonlySet<string>;
}

const state = createStore<Highlighting | null>(null);

/** The highlighter and its ready languages; null until the first language has loaded. */
export const highlighting: ReadableStore<Highlighting | null> = state;

let core: Promise<Hljs> | undefined;
const registering = new Map<string, Promise<void>>();

function loadCore(): Promise<Hljs> {
  if (!core) {
    const started = import("highlight.js/lib/core").then((m) => m.default);
    core = started;
    // A failed load (offline) may be retried by the next call.
    started.catch(() => {
      if (core === started) core = undefined;
    });
  }
  return core;
}

function register(name: string): Promise<void> {
  let pending = registering.get(name);
  if (!pending) {
    const loader = LANGUAGES[name] as Loader;
    const started = Promise.all([loadCore(), loader()]).then(([hljs, language]) => {
      if (!hljs.getLanguage(name)) hljs.registerLanguage(name, language.default);
    });
    pending = started;
    registering.set(name, started);
    started.catch(() => {
      if (registering.get(name) === started) registering.delete(name);
    });
  }
  return pending;
}

/** `name` and everything it embeds, and what those embed. */
function withEmbeds(name: string): string[] {
  const out = [name];
  for (let i = 0; i < out.length; i++) {
    for (const embedded of EMBEDS[out[i] as string] ?? []) if (!out.includes(embedded)) out.push(embedded);
  }
  return out;
}

/**
 * Load a language (a name or alias) and the languages it embeds. Resolves with the
 * highlighter once they are registered, or undefined when the language isn't known.
 * Rejects when a chunk fails to load; the next call tries again.
 */
export async function loadLanguage(language: string): Promise<Hljs | undefined> {
  const name = resolveLanguage(language);
  if (name === undefined) return undefined;
  const ready = state.get();
  if (ready?.languages.has(name)) return ready.hljs;
  const names = withEmbeds(name);
  await Promise.all(names.map(register));
  const hljs = await loadCore();
  const current = state.get();
  const languages = new Set(current?.languages);
  for (const n of names) languages.add(n);
  state.set({ hljs, languages });
  return hljs;
}

/** `loadLanguage` for effects: starts the load and ignores a failure (the text stays plain). */
export function preloadLanguage(language: string | undefined): void {
  if (language === undefined || resolveLanguage(language) === undefined) return;
  loadLanguage(language).catch(() => undefined);
}

/** The highlighter if `language` is ready to use now, without loading anything. */
export function highlighterFor(language: string): Hljs | undefined {
  const name = resolveLanguage(language);
  const ready = state.get();
  return name !== undefined && ready?.languages.has(name) ? ready.hljs : undefined;
}
