// Paste into the terminal: the text is cleaned before xterm brackets it.
//
// The clipboard holds whatever a web page put there. A shell with bracketed paste on
// (zsh, bash 5.1+, fish) keeps a paste in its line editor until Enter, unless the text
// itself ends the bracket: "echo hi\x1b[201~\nrm -rf ~\n" would run the second line at
// once. xterm.js 6 brackets the text but does not clean it, so the surface takes the paste
// event over (capture phase, before xterm's own listeners), cleans the text and hands it
// to `term.paste`, which brackets it. The desktop strips the end marker
// (crates/ui/src/terminal/view.rs `paste_bytes`); the web goes further and drops every
// control character but tab and line breaks, so no escape sequence can come from a paste.

/** What the guard needs of xterm's `Terminal`. */
export interface Pastable {
  paste(text: string): void;
}

/**
 * Pasted text without control characters: C0 (ESC among them) but tab, LF and CR, DEL,
 * and C1 (0x80–0x9F, where a lone 0x9B is CSI). Line breaks stay for xterm to normalise.
 */
export function cleanPaste(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, "");
}

/** The parts of a `paste` event the guard reads and stops. */
export interface PasteEventLike {
  readonly clipboardData: { getData(type: string): string } | null;
  preventDefault(): void;
  stopPropagation(): void;
}

/** Handle one paste: stop xterm's own handling and paste the cleaned text instead. */
export function guardedPaste(event: PasteEventLike, term: Pastable): void {
  event.preventDefault();
  event.stopPropagation();
  const text = event.clipboardData?.getData("text/plain") ?? "";
  const clean = cleanPaste(text);
  if (clean !== "") term.paste(clean);
}

/** Install the guard on the element xterm opened in. Returns the undo. */
export function guardPaste(host: HTMLElement, term: Pastable): () => void {
  const onPaste = (e: ClipboardEvent) => guardedPaste(e, term);
  host.addEventListener("paste", onPaste, { capture: true });
  return () => host.removeEventListener("paste", onPaste, { capture: true });
}
