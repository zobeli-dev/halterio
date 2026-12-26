// Links in terminal output, without xterm: what counts as a URL, which click opens one,
// and how. Pure, so it is tested without a DOM (links.test.ts).

import type { IBufferLine } from "@xterm/xterm";

export const IS_MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

/** The modifier a link needs: ⌘ on a Mac, Ctrl elsewhere. A plain click selects and places the cursor. */
export const LINK_MODIFIER = IS_MAC ? "⌘" : "Ctrl";

export function isDeliberate(event: Pick<MouseEvent, "metaKey" | "ctrlKey" | "button">, mac = IS_MAC): boolean {
  return event.button === 0 && (mac ? event.metaKey : event.ctrlKey);
}

/** A link's target when it may be opened: http(s) only, parsed. Undefined otherwise. */
export function safeUrl(text: string): string | undefined {
  try {
    const url = new URL(text);
    if (url.protocol !== "http:" && url.protocol !== "https:") return undefined;
    return url.href;
  } catch {
    return undefined;
  }
}

/** Open a link from the terminal in a new tab that cannot reach back into this one. */
export function openLink(text: string): boolean {
  const url = safeUrl(text);
  if (!url) return false;
  window.open(url, "_blank", "noopener,noreferrer");
  return true;
}

const URL_RE = /\bhttps?:\/\/[^\s"'<>`\u0000-\u001f\u007f]+/g;

/** http(s) URLs in a line of text, as [start, end) string offsets, without trailing punctuation. */
export function findUrls(text: string): { start: number; end: number; url: string }[] {
  const out: { start: number; end: number; url: string }[] = [];
  for (const m of text.matchAll(URL_RE)) {
    let url = m[0];
    // Trailing punctuation belongs to the sentence, and a ")" only to a URL that opened one.
    for (;;) {
      const last = url.at(-1) ?? "";
      if (".,;:!?'\"]}>".includes(last)) url = url.slice(0, -1);
      else if (last === ")" && (url.match(/\(/g)?.length ?? 0) < (url.match(/\)/g)?.length ?? 0)) url = url.slice(0, -1);
      else break;
    }
    if (safeUrl(url) === undefined) continue;
    const start = m.index ?? 0;
    out.push({ start, end: start + url.length, url });
  }
  return out;
}

/** A buffer line's text and, for each UTF-16 offset, its 1-based cell column (wide glyphs take two). */
export function lineText(line: Pick<IBufferLine, "length" | "getCell">): { text: string; columns: number[] } {
  let text = "";
  const columns: number[] = [];
  for (let x = 0; x < line.length; x++) {
    const cell = line.getCell(x);
    if (!cell) break;
    if (cell.getWidth() === 0) continue;
    const chars = cell.getChars() || " ";
    for (let i = 0; i < chars.length; i++) columns.push(x + 1);
    text += chars;
  }
  return { text, columns };
}

