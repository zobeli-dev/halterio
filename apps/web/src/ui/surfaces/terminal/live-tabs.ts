// What the terminal's descriptor (index.ts) and its component (Terminal.tsx) share while
// the page is open, in memory only: each terminal's title, and the tabs whose
// OpenTerminal is still in flight (so closing such a tab still ends the shell it opens).
//
// Titles come from the shell (OSC 0/2): text from the computer. They are shown as text,
// never as HTML, and never stored.

import { createStore, useStore } from "../../../lib/store";

const titles = createStore<ReadonlyMap<string, string>>(new Map());

/** A title a shell set, as a tab can show it: no control characters, at most 80 characters. */
export function cleanTitle(raw: string): string {
  // eslint-disable-next-line no-control-regex
  const text = raw.replace(/[\u0000-\u001f\u007f-\u009f]/g, " ").replace(/\s+/g, " ").trim();
  return text.length > 80 ? `${text.slice(0, 79)}…` : text;
}

export function setTitle(terminalId: string, raw: string | undefined): void {
  const prev = titles.get();
  const title = raw === undefined ? "" : cleanTitle(raw);
  if ((prev.get(terminalId) ?? "") === title) return;
  const next = new Map(prev);
  if (title === "") next.delete(terminalId);
  else next.set(terminalId, title);
  titles.set(next);
}

export function useTitle(terminalId: string | undefined): string | undefined {
  return useStore(titles, (m) => (terminalId === undefined ? undefined : m.get(terminalId)));
}

/** A tab's OpenTerminal in flight. `closed` is set when the person closes the tab meanwhile. */
export interface OpenTicket {
  closed: boolean;
}

const opening = new Map<string, OpenTicket>();

const keyOf = (contextKey: string, tabKey: string) => `${contextKey}/${tabKey}`;

export function beginOpen(contextKey: string, tabKey: string): OpenTicket {
  const ticket: OpenTicket = { closed: false };
  opening.set(keyOf(contextKey, tabKey), ticket);
  return ticket;
}

export function endOpen(contextKey: string, tabKey: string, ticket: OpenTicket): void {
  const key = keyOf(contextKey, tabKey);
  if (opening.get(key) === ticket) opening.delete(key);
}

/** The tab closed: an open still in flight releases its shell when it lands. */
export function tabClosed(contextKey: string, tabKey: string): void {
  const key = keyOf(contextKey, tabKey);
  const ticket = opening.get(key);
  if (ticket) {
    ticket.closed = true;
    opening.delete(key);
  }
}
