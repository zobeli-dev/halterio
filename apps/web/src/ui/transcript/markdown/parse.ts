// Markdown, parsed to block tokens with marked's lexer and rendered to React elements
// (Markdown.tsx). marked's HTML renderer is never used: raw HTML in the source stays text.
//
// While a reply streams, only its tail is parsed again. A block is frozen once two newer
// blocks follow it: text appended at the end can reach back into the last block (a list
// that continues after a blank line, a table that gains a row) and, through an indent that
// arrives in two chunks, into the one before it, but no further.

import { Lexer, type Token, type Tokens } from "marked";
import { own } from "../../../lib/own";

export type MdToken = Token;

export interface MdBlock {
  /** The source of this block, trailing blank lines included. */
  raw: string;
  token: Token;
}

export interface MdDoc {
  text: string;
  blocks: readonly MdBlock[];
  /** `blocks[0..stableCount]` never change while `text` only grows. */
  stableCount: number;
  /** Length of the source those blocks cover. */
  stableLength: number;
  /** Link reference definitions seen so far (`[id]: url`). */
  links: Record<string, { href: string; title?: string }>;
  /** Parsed in one pass from the start, so nothing depends on how the text arrived. */
  whole: boolean;
}

/** Blocks at the tail that appended text may still change. */
const UNSTABLE_TAIL = 2;

function lex(source: string, links: MdDoc["links"]): { blocks: MdBlock[]; links: MdDoc["links"] } {
  const lexer = new Lexer({ gfm: true, breaks: false });
  Object.assign(lexer.tokens.links, links);
  const tokens = lexer.lex(source);
  const blocks: MdBlock[] = [];
  for (const token of tokens) {
    const last = blocks[blocks.length - 1];
    // Blank lines and reference definitions draw nothing: fold them into the block before.
    if ((token.type === "space" || token.type === "def") && last) {
      blocks[blocks.length - 1] = { raw: last.raw + token.raw, token: last.token };
      continue;
    }
    blocks.push({ raw: token.raw, token });
  }
  return { blocks, links: { ...(lexer.tokens.links as MdDoc["links"]) } };
}

function finish(text: string, blocks: MdBlock[], links: MdDoc["links"], whole: boolean): MdDoc {
  const stableCount = Math.max(0, blocks.length - UNSTABLE_TAIL);
  let stableLength = 0;
  for (let i = 0; i < stableCount; i++) stableLength += (blocks[i] as MdBlock).raw.length;
  return { text, blocks, stableCount, stableLength, links, whole };
}

/** marked normalises line endings before it lexes; do the same so offsets line up. */
const normalize = (text: string): string => (text.includes("\r") ? text.replace(/\r\n|\r/g, "\n") : text);

/**
 * Parse `text`. With `prev` from the same part and `text` an extension of `prev.text`,
 * only the unstable tail is parsed again and every other block keeps its identity.
 * `final` (the reply is complete) parses a reply that was assembled from pieces once
 * more from the start.
 */
export function parseMarkdown(text: string, prev?: MdDoc | null, final = false): MdDoc {
  const source = normalize(text);
  if (prev && prev.text === source && (prev.whole || !final)) return prev;
  if (prev && !final && source.length > prev.text.length && source.startsWith(prev.text)) {
    const kept = prev.blocks.slice(0, prev.stableCount);
    const { blocks: tail, links } = lex(source.slice(prev.stableLength), prev.links);
    const blocks = kept.concat(reuse(prev.blocks.slice(prev.stableCount), tail));
    // The lexer must account for every character, or the offsets drift: start over.
    if (covers(blocks, source)) return finish(source, blocks, links, false);
  }
  const { blocks, links } = lex(source, {});
  return finish(source, prev ? reuse(prev.blocks, blocks) : blocks, links, true);
}

/** Keep the old block object where the source is unchanged, so its rendering is skipped. */
function reuse(old: readonly MdBlock[], next: MdBlock[]): MdBlock[] {
  return next.map((block, i) => {
    const before = old[i];
    return before && before.raw === block.raw && before.token.type === block.token.type ? before : block;
  });
}

function covers(blocks: readonly MdBlock[], source: string): boolean {
  let length = 0;
  for (const block of blocks) length += block.raw.length;
  return length === source.length;
}

// ───────────────────────────── links ─────────────────────────────

const SAFE_SCHEMES = new Set(["http:", "https:", "mailto:"]);

/**
 * The href to put on an anchor, or undefined when the link must not be followed:
 * anything but an absolute http(s) or mailto URL (javascript:, data:, vbscript:, file:,
 * relative paths, scheme tricks with control characters or entities).
 */
export function safeHref(href: string | null | undefined): string | undefined {
  if (typeof href !== "string") return undefined;
  // Browsers strip these inside a scheme, so `java\nscript:` would run.
  const cleaned = href.replace(/[\u0000-\u0020\u007f-\u009f\u200b-\u200f\u2028\u2029\ufeff]/g, "");
  const scheme = /^([a-z][a-z0-9+.-]*:)/i.exec(cleaned)?.[1]?.toLowerCase();
  if (scheme === undefined || !SAFE_SCHEMES.has(scheme)) return undefined;
  if (scheme !== "mailto:" && !/^https?:\/\/[^/]/i.test(cleaned)) return undefined;
  try {
    const url = new URL(href.trim());
    return SAFE_SCHEMES.has(url.protocol) ? url.href : undefined;
  } catch {
    return undefined;
  }
}

// ───────────────────────────── text ─────────────────────────────

const NAMED: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", hellip: "…", mdash: "—", ndash: "–", rarr: "→", larr: "←", copy: "©", times: "×" };

/** Character references in markdown text become their characters (as text, never markup). */
export function decodeEntities(text: string): string {
  if (!text.includes("&")) return text;
  return text.replace(/&(#x[0-9a-f]{1,6}|#[0-9]{1,7}|[a-z]{2,6});/gi, (whole, body: string) => {
    if (body[0] === "#") {
      const code = body[1] === "x" || body[1] === "X" ? parseInt(body.slice(2), 16) : parseInt(body.slice(1), 10);
      if (!Number.isFinite(code) || code <= 0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) return whole;
      return String.fromCodePoint(code);
    }
    return own(NAMED, body.toLowerCase()) ?? whole;
  });
}

/** `rust`, `ts {1,3}`, `python title="x"` → the language word; empty when there is none. */
export function fenceLanguage(info: string | undefined): string {
  const word = (info ?? "").trim().split(/[\s{,]/)[0] ?? "";
  return /^[\w#+.-]{1,24}$/.test(word) ? word.toLowerCase() : "";
}

/** The plain text of inline tokens, for labels and copy. */
export function inlineText(tokens: readonly Token[] | undefined): string {
  if (!tokens) return "";
  let out = "";
  for (const token of tokens) {
    const t = token as Tokens.Generic;
    if (t.type === "br") out += "\n";
    else if (t.type === "codespan" || t.type === "html" || t.type === "escape") out += String(t.text ?? "");
    else if (Array.isArray(t.tokens) && t.tokens.length > 0) out += inlineText(t.tokens as Token[]);
    else out += decodeEntities(String(t.text ?? ""));
  }
  return out;
}

// ───────────────────────────── highlighted code ─────────────────────────────

export type CodeNode = string | { scope: string; children: CodeNode[] };

/**
 * highlight.js returns markup made of `<span class="hljs-…">`, `</span>` and escaped
 * text. Read it into a tree so it can be drawn as elements; anything else in the string
 * is kept as text, so a surprise can only ever show up as characters.
 */
export function highlightTree(html: string): CodeNode[] {
  const root: CodeNode[] = [];
  const stack: CodeNode[][] = [root];
  const re = /<span class="([^"<>]*)">|<\/span>|([^<]+)|(<)/g;
  for (let m = re.exec(html); m !== null; m = re.exec(html)) {
    const top = stack[stack.length - 1] as CodeNode[];
    if (m[1] !== undefined) {
      const node = { scope: m[1], children: [] as CodeNode[] };
      top.push(node);
      stack.push(node.children);
    } else if (m[0] === "</span>") {
      if (stack.length > 1) stack.pop();
    } else {
      const text = m[2] !== undefined ? decodeCode(m[2]) : "<";
      const lastNode = top[top.length - 1];
      if (typeof lastNode === "string") top[top.length - 1] = lastNode + text;
      else top.push(text);
    }
  }
  return root;
}

const decodeCode = (s: string): string =>
  s.replace(/&(amp|lt|gt|quot|#x27|#39);/g, (_, e: string) => (e === "amp" ? "&" : e === "lt" ? "<" : e === "gt" ? ">" : e === "quot" ? '"' : "'"));

/** The text of a highlight tree: must equal the code that went in. */
export function codeTreeText(nodes: readonly CodeNode[]): string {
  let out = "";
  for (const n of nodes) out += typeof n === "string" ? n : codeTreeText(n.children);
  return out;
}
