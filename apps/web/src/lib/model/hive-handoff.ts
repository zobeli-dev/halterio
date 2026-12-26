// Handing something to a bug from any session (H16, docs/design/hive.md §7): an `@Scout` chip
// in the composer sends the message to the bug Scout, with a header that says where it came
// from. Word for word with crates/proto/src/hive_handoff.rs (`mention_link`, `mentions`,
// `handoff_message`, `only_chips`, `is_handoff`, `display`, `preview`); its tests are the
// vectors in hive-handoff.test.ts.

import { singleLine } from "./view";

export const HIVE_MENTION_SCHEME = "halterio-hive:";
export const HANDOFF_MARK = "[Handed to you by the person";
/** A source title is cut to this many characters. */
export const TITLE_CHARS = 80;

const FROM = " from Halterio chat “";
const CANVAS = " in Halterio.";
const HEADER_END = "]\n\n";

export interface HiveMention {
  start: number;
  end: number;
  chatId: string;
  name: string;
}

const validId = (id: string): boolean => id.length > 0 && id.length <= 128 && /^[A-Za-z0-9_-]+$/.test(id);
const cleanName = (name: string): string => singleLine(name) || "New bug";
const escapeLabel = (label: string): string => label.replace(/\\/g, "\\\\").replace(/\[/g, "\\[").replace(/\]/g, "\\]").replace(/`/g, "\\`");

/** A bug chip: `[@Scout](halterio-hive:<chat id>)`; undefined for an id a chip can't carry. */
export function mentionLink(name: string, bugChatId: string): string | undefined {
  return validId(bugChatId) ? `[@${escapeLabel(cleanName(name))}](${HIVE_MENTION_SCHEME}${bugChatId})` : undefined;
}

/** A chip's label from its source text, unescaped; undefined when it isn't one a chip writes. */
function unescapeLabel(raw: string): string | undefined {
  let out = "";
  const chars = Array.from(raw);
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i] as string;
    if (c === "\\") {
      const next = chars[++i];
      if (next === undefined || !"\\[]`".includes(next)) return undefined;
      out += next;
    } else if ("[]`".includes(c) || /\p{Cc}/u.test(c)) return undefined;
    else out += c;
  }
  return out;
}

/** Spans of inline code (backtick runs), where Markdown makes no link. */
function codeSpans(text: string): [number, number][] {
  const spans: [number, number][] = [];
  const re = /(`+)[\s\S]*?\1/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) spans.push([m.index, m.index + m[0].length]);
  return spans;
}

/** The bug chips in `text`, in order: links to `halterio-hive:` that rebuild exactly from their own label (`mentions`). */
export function mentions(text: string): HiveMention[] {
  if (!text.includes(HIVE_MENTION_SCHEME)) return [];
  const code = codeSpans(text);
  const found: HiveMention[] = [];
  const re = /\[@((?:\\.|[^\\\]\n])*)\]\(halterio-hive:([^)\s]*)\)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    const start = m.index;
    const end = start + m[0].length;
    // An escaped opening bracket is no link; nor is one in code or an image's text.
    let slashes = 0;
    for (let i = start - 1; i >= 0 && text[i] === "\\"; i--) slashes++;
    if (slashes % 2 === 1 || text[start - 1] === "!" || code.some(([a, b]) => start >= a && start < b)) continue;
    const id = m[2] ?? "";
    const name = unescapeLabel(m[1] ?? "");
    if (!validId(id) || name === undefined || mentionLink(name, id) !== m[0]) continue;
    found.push({ start, end, chatId: id, name: cleanName(name) });
  }
  return found;
}

/** The first bug chip: where the message goes (`mentioned_bug`). */
export const mentionedBug = (text: string): HiveMention | undefined => mentions(text)[0];

/** Whether nothing but bug chips is left (`only_chips`): then there is nothing to hand over. */
export function onlyChips(text: string): boolean {
  let rest = "";
  let at = 0;
  for (const m of mentions(text)) {
    rest += text.slice(at, m.start);
    at = m.end;
  }
  return (rest + text.slice(at)).trim() === "";
}

function cleanTitle(title: string): string {
  const t = singleLine(title.replace(/[\]”]/g, ""));
  if (t === "") return "Untitled session";
  const chars = Array.from(t);
  return chars.length <= TITLE_CHARS ? t : `${chars.slice(0, TITLE_CHARS - 1).join("").trimEnd()}…`;
}

/** File chips as their plain path (a folder with its `/`), as `plain_chips` does. */
function plainChips(text: string): string {
  return text.replace(/\[(?:\\.|[^\\\]\n])*\]\(halterio-file:([^)\s]*)\)/g, (_all, url: string) => {
    try {
      return decodeURIComponent(url);
    } catch {
      return url;
    }
  });
}

/**
 * What the bug gets (`handoff_message`): a header saying where it came from (`source`, the
 * session's title and id; none from the new-session canvas), then the body with each bug chip
 * as the bare name and each file chip as its path, trimmed.
 */
export function handoffMessage(text: string, source?: { title: string; chatId: string }): string {
  const plain = plainChips(text);
  let body = "";
  let at = 0;
  for (const m of mentions(plain)) {
    body += plain.slice(at, m.start) + m.name;
    at = m.end;
  }
  body += plain.slice(at);
  const header = source
    ? `${HANDOFF_MARK}${FROM}${cleanTitle(source.title)}” (${Array.from(source.chatId).slice(0, 8).join("")}). Read that session with the Halterio \`read_chat\` tool, chat ${source.chatId}, if you need more.`
    : `${HANDOFF_MARK}${CANVAS}`;
  return `${header}${HEADER_END}${body.trim()}`;
}

function titleOf(header: string): string | undefined {
  if (!header.startsWith(FROM)) return undefined;
  const rest = header.slice(FROM.length);
  const at = rest.indexOf("” (");
  return at < 0 ? undefined : rest.slice(0, at);
}

function parse(text: string): { title?: string; body: string } | undefined {
  if (!text.startsWith(HANDOFF_MARK)) return undefined;
  const rest = text.slice(HANDOFF_MARK.length);
  const at = rest.indexOf(HEADER_END);
  if (at < 0) return undefined;
  const header = rest.slice(0, at);
  const body = rest.slice(at + HEADER_END.length);
  if (header === CANVAS) return { body };
  const title = titleOf(header);
  return title === undefined ? undefined : { title, body };
}

export const isHandoff = (text: string): boolean => parse(text) !== undefined;

/** A hand-off as its message shows: "From <title>" over the body; the canvas form, the body only. */
export function display(text: string): string | undefined {
  const p = parse(text);
  if (!p) return undefined;
  return p.title !== undefined ? `From ${p.title}\n\n${p.body}` : p.body;
}

/** A hand-off in one line for a row or a queue (`preview`), an older host's cut header too. */
export function preview(text: string): string | undefined {
  const p = parse(text);
  let line: string;
  if (p) line = p.title !== undefined ? `From ${p.title}: ${p.body}` : p.body;
  else {
    if (!text.startsWith(HANDOFF_MARK)) return undefined;
    const header = text.slice(HANDOFF_MARK.length);
    const title = titleOf(header);
    if (title !== undefined) line = `From ${title}`;
    else {
      if (!header.startsWith(FROM)) return undefined;
      const rest = header.slice(FROM.length).trimEnd();
      if (rest === "") return undefined;
      line = `From ${rest}…`;
    }
  }
  return singleLine(line);
}
