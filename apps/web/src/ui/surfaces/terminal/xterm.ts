// xterm.js, set up the way Halterio needs it: under the app's CSP, on the theme's tokens,
// with links that open only on a deliberate click. Only Terminal.tsx imports this file, so
// xterm stays in the surface's lazy chunk.

import { Terminal, type ILink, type ILinkProvider, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import type { HostLinks } from "../cloud-screen/links";
import { IS_MAC, findUrls, isDeliberate, lineText, openLink, safeUrl } from "./links";

export { FitAddon, Terminal };
export { LINK_MODIFIER } from "./links";

/** The desktop's scrollback (crates/ui/src/terminal/emulator.rs `SCROLLBACK_LINES`). */
export const SCROLLBACK_LINES = 10_000;

// ───────────────────────────── CSP ─────────────────────────────
//
// The app's CSP is `style-src 'self'`: no <style> elements with inline text. xterm's DOM
// renderer makes three (its theme's colour classes, its row metrics, the scrollbar) and
// sets their text. A <style> with a non-CSS `type` is not enough: Chrome runs the CSP
// check (and reports a violation) before it looks at the type. So while xterm opens,
// `openUnderCsp` hands it a hidden <halterio-xterm-style> element whenever it asks for a
// <style>: it is not a style element, so the browser never parses or checks its text,
// and its text is mirrored into constructed stylesheets (CSSOM, which `style-src` does not
// govern) adopted by the document. Nothing is loosened; script-src is untouched.

export const STYLE_STAND_IN = "halterio-xterm-style";

/** Open `term` in `parent` with its style elements turned into adopted stylesheets. Returns the undo. */
export function openUnderCsp(term: Terminal, parent: HTMLElement): () => void {
  const doc = parent.ownerDocument;
  const made: HTMLElement[] = [];
  const own = Object.prototype.hasOwnProperty.call(doc, "createElement");
  const original = doc.createElement;
  doc.createElement = function (this: Document, tagName: string, options?: ElementCreationOptions) {
    if (String(tagName).toLowerCase() === "style") {
      const stand = original.call(this, STYLE_STAND_IN);
      stand.hidden = true;
      stand.setAttribute("aria-hidden", "true");
      made.push(stand);
      return stand;
    }
    return original.call(this, tagName, options);
  } as typeof doc.createElement;
  try {
    term.open(parent);
  } finally {
    if (own) doc.createElement = original;
    else delete (doc as { createElement?: unknown }).createElement;
  }
  const sheets = made.map(() => new CSSStyleSheet());
  const sync = () => {
    made.forEach((el, i) => {
      try {
        sheets[i]?.replaceSync(el.textContent ?? "");
      } catch {
        // A rule the sheet refuses: the terminal still works, a little plainer.
      }
    });
  };
  sync();
  doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, ...sheets];
  const observer = new MutationObserver(sync);
  for (const el of made) observer.observe(el, { childList: true, characterData: true, subtree: true });
  return () => {
    observer.disconnect();
    doc.adoptedStyleSheets = doc.adoptedStyleSheets.filter((s) => !sheets.includes(s));
  };
}

// ───────────────────────────── theme ─────────────────────────────

const ANSI = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "bright-black",
  "bright-red",
  "bright-green",
  "bright-yellow",
  "bright-blue",
  "bright-magenta",
  "bright-cyan",
  "bright-white",
] as const;

const ANSI_KEYS = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const;

/**
 * The terminal's colours from the tokens (src/styles/tokens.css, the desktop's resolved
 * theme): `--bg-terminal`, `--term-fg`, `--terminal-cursor`, `--term-selection`, `--ansi-*`.
 * Each is resolved by the browser (a probe element's computed colour), so xterm gets
 * `rgb()`/`rgba()` whatever syntax the token uses.
 */
export function readTheme(within: HTMLElement): ITheme {
  const probe = within.ownerDocument.createElement("span");
  probe.hidden = true;
  within.appendChild(probe);
  const color = (token: string): string | undefined => {
    probe.style.color = "";
    probe.style.color = `var(${token})`;
    const value = getComputedStyle(probe).color;
    return value === "" ? undefined : value;
  };
  try {
    const theme: Record<string, string | undefined> = {
      background: color("--bg-terminal"),
      foreground: color("--term-fg"),
      cursor: color("--terminal-cursor"),
      cursorAccent: color("--bg-terminal"),
      selectionBackground: color("--term-selection"),
    };
    ANSI.forEach((name, i) => {
      theme[ANSI_KEYS[i] as string] = color(`--ansi-${name}`);
    });
    return Object.fromEntries(Object.entries(theme).filter(([, v]) => v !== undefined)) as ITheme;
  } finally {
    probe.remove();
  }
}

export function readFontFamily(within: HTMLElement): string {
  const value = getComputedStyle(within).getPropertyValue("--font-mono").trim();
  return value || "ui-monospace, Menlo, monospace";
}

export function readFontSize(within: HTMLElement): number {
  const value = Number.parseFloat(getComputedStyle(within).getPropertyValue("--terminal-size"));
  return Number.isFinite(value) && value >= 8 && value <= 32 ? value : 13;
}

/** Wait for the mono font, so xterm measures the real glyphs (at most a second). */
export async function fontReady(family: string, size: number): Promise<void> {
  const fonts = (document as Document & { fonts?: FontFaceSet }).fonts;
  if (!fonts) return;
  const first = family.split(",")[0]?.trim() ?? family;
  await Promise.race([fonts.load(`${size}px ${first}`).catch(() => undefined), new Promise((r) => setTimeout(r, 1_000))]);
}

// ───────────────────────────── links ─────────────────────────────

export interface LinkHover {
  url: string;
}

/** Links for plain URLs in the output. OSC 8 links go through `linkHandler` with the same rules. */
export function urlLinkProvider(term: Terminal, onHover: (hover: LinkHover | null) => void, host?: () => HostLinks | null): ILinkProvider {
  return {
    provideLinks(y, callback) {
      const line = term.buffer.active.getLine(y - 1);
      if (!line) return callback(undefined);
      const { text, columns } = lineText(line);
      const links: ILink[] = findUrls(text).map(({ start, end, url }) => ({
        range: { start: { x: columns[start] ?? start + 1, y }, end: { x: columns[end - 1] ?? end, y } },
        text: url,
        decorations: { underline: true, pointerCursor: true },
        activate: (event) => {
          if (isDeliberate(event)) openLink(url, host?.());
        },
        hover: () => onHover({ url }),
        leave: () => onHover(null),
      }));
      callback(links.length > 0 ? links : undefined);
    },
  };
}

/** Options every Halterio terminal gets. Escape-driven side effects stay off. */
export function terminalOptions(within: HTMLElement, onHover: (hover: LinkHover | null) => void, host?: () => HostLinks | null): ConstructorParameters<typeof Terminal>[0] {
  return {
    allowProposedApi: false,
    convertEol: false,
    cursorBlink: false,
    cursorStyle: "block",
    cursorInactiveStyle: "outline",
    fontFamily: readFontFamily(within),
    fontSize: readFontSize(within),
    // Keep ANSI output readable against the actual terminal background in both themes.
    minimumContrastRatio: 4.5,
    // The desktop's 13/18 rhythm.
    lineHeight: 18 / 13,
    scrollback: SCROLLBACK_LINES,
    theme: readTheme(within),
    macOptionIsMeta: false,
    rightClickSelectsWord: IS_MAC,
    // No window reports or manipulation from the output (CSI t): all off.
    windowOptions: {},
    // OSC 8 links: only http(s), only on a deliberate click, never with a confirm dialog.
    linkHandler: {
      allowNonHttpProtocols: false,
      activate: (event, text) => {
        if (isDeliberate(event)) openLink(text, host?.());
      },
      hover: (_event, text) => onHover(safeUrl(text) ? { url: text } : null),
      leave: () => onHover(null),
    },
  };
}

/**
 * Swallow escape sequences whose effects reach outside the terminal, whatever a later
 * xterm does by default: OSC 52 (clipboard) and OSC 1337 (iTerm2's file and clipboard
 * commands). The desktop's emulator ignores them too.
 */
export function blockSideEffects(term: Terminal): void {
  for (const ident of [52, 1337]) term.parser.registerOscHandler(ident, () => true);
}
