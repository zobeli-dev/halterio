// ANSI escape codes in command output (a sandbox run's, docs/design/cloud-sandboxes.md):
// SGR colours read into styled pieces, every other escape dropped. Pure. The terminal
// surface draws its own through xterm.js; this is for output shown as text.

/** A run of text with one style. `fg` is an ANSI colour 0–15. */
export interface Piece {
  text: string;
  fg?: number;
  bold?: boolean;
  dim?: boolean;
}

/** Every escape sequence (CSI, OSC, and two-byte ones), for stripping. */
const ESCAPES = /\u001b(?:\[[0-?]*[ -/]*[@-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\)|[@-Z\\-_])/g;
const SGR = /\u001b\[([0-9;]*)m/g;

/** The text without any escape sequence or carriage return. */
export const stripAnsi = (text: string): string => text.replace(ESCAPES, "").replace(/\r/g, "");

/**
 * One line's styled pieces: SGR colours (30–37, 90–97, 39), bold (1), dim (2) and reset
 * (0, 22); 256-colour and true colour fall back to the default; every other escape is
 * dropped. A carriage return keeps what came after the last one (a progress bar).
 */
export function ansiPieces(line: string): Piece[] {
  const cr = line.lastIndexOf("\r");
  const text = cr >= 0 && cr < line.length - 1 ? line.slice(cr + 1) : line.replace(/\r/g, "");
  const out: Piece[] = [];
  let style: Omit<Piece, "text"> = {};
  let at = 0;
  const push = (chunk: string) => {
    const clean = chunk.replace(ESCAPES, "");
    if (clean === "") return;
    const prev = out[out.length - 1];
    if (prev && prev.fg === style.fg && prev.bold === style.bold && prev.dim === style.dim) prev.text += clean;
    else out.push({ text: clean, ...style });
  };
  SGR.lastIndex = 0;
  for (let m = SGR.exec(text); m !== null; m = SGR.exec(text)) {
    push(text.slice(at, m.index));
    at = m.index + m[0].length;
    const codes = (m[1] ?? "") === "" ? [0] : (m[1] ?? "").split(";").map((c) => Number(c));
    for (let i = 0; i < codes.length; i++) {
      const c = codes[i] as number;
      if (c === 0) style = {};
      else if (c === 1) style = { ...style, bold: true };
      else if (c === 2) style = { ...style, dim: true };
      else if (c === 22) style = { ...style, bold: undefined, dim: undefined };
      else if (c >= 30 && c <= 37) style = { ...style, fg: c - 30 };
      else if (c >= 90 && c <= 97) style = { ...style, fg: c - 90 + 8 };
      else if (c === 39) style = { ...style, fg: undefined };
      else if (c === 38 || c === 48) {
        // 38;5;n or 38;2;r;g;b: skip its arguments, keep the default colour.
        i += codes[i + 1] === 5 ? 2 : codes[i + 1] === 2 ? 4 : 0;
      }
    }
    for (const k of ["fg", "bold", "dim"] as const) if (style[k] === undefined) delete style[k];
  }
  push(text.slice(at));
  return out;
}
