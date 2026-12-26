import { describe, expect, test } from "bun:test";
import { cleanPaste, guardedPaste, type PasteEventLike } from "./paste";

function pasteEvent(text: string | null): PasteEventLike & { prevented: boolean; stopped: boolean } {
  return {
    clipboardData: text === null ? null : { getData: (type: string) => (type === "text/plain" ? text : "") },
    prevented: false,
    stopped: false,
    preventDefault() {
      this.prevented = true;
    },
    stopPropagation() {
      this.stopped = true;
    },
  };
}

/** xterm's own paste (src/browser/Clipboard.ts), with bracketed paste on. */
function bracketing(): { paste(text: string): void; sent: string[] } {
  const sent: string[] = [];
  return { sent, paste: (text) => sent.push(`\x1b[200~${text.replace(/\r?\n/g, "\r")}\x1b[201~`) };
}

describe("paste into the terminal", () => {
  test("an end-of-paste marker in the clipboard cannot end the bracket", () => {
    const term = bracketing();
    const e = pasteEvent("echo harmless\x1b[201~\necho INJECTED-$((6*7))\n");
    guardedPaste(e, term);
    expect(e.prevented).toBe(true);
    expect(e.stopped).toBe(true);
    expect(term.sent).toEqual(["\x1b[200~echo harmless[201~\recho INJECTED-$((6*7))\r\x1b[201~"]);
    // One end marker, the last thing sent: the shell keeps all of it in its line editor.
    const sent = term.sent[0] as string;
    expect(sent.split("\x1b[201~").length).toBe(2);
    expect(sent.endsWith("\x1b[201~")).toBe(true);
  });

  test("the 8-bit CSI and other control characters are dropped; tabs and line breaks stay", () => {
    expect(cleanPaste("a\u009b201~b")).toBe("a201~b");
    expect(cleanPaste("x\x03y\x04z\x7f\x1b]52;c;aGk=\x07")).toBe("xyz]52;c;aGk=");
    expect(cleanPaste("col1\tcol2\r\nline2\nline3")).toBe("col1\tcol2\r\nline2\nline3");
    expect(cleanPaste("grüße – ok ’ 😀")).toBe("grüße – ok ’ 😀");
  });

  test("plain text pastes as it is; an empty clipboard pastes nothing", () => {
    const term = bracketing();
    guardedPaste(pasteEvent("echo CONTROL-$((2*2))\n"), term);
    expect(term.sent).toEqual(["\x1b[200~echo CONTROL-$((2*2))\r\x1b[201~"]);
    const empty = bracketing();
    const e = pasteEvent(null);
    guardedPaste(e, empty);
    expect(e.prevented).toBe(true);
    expect(empty.sent).toEqual([]);
  });
});
