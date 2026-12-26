// What a bug says needs the person (docs/design/hive.md §5): the "Needs you" lines of its
// digest, which its host publishes in the bug's row (`needs`, `needsAt`), and the answers
// a line may offer in brackets (H10). Pure, and word for word with
// crates/proto/src/hive.rs (`clean_needs`, `says_nothing`) and crates/proto/src/hive/answers.rs
// (`need_line`, `answer_message`, `fit_need`); hive-needs.test.ts runs their test vectors.

/** How many "Needs you" items a row keeps, and how long each may be. */
export const MAX_NEEDS = 8;
export const NEED_CHARS = 200;
/** How many answers a line may offer, and how long each may be (H10). */
export const MAX_CHOICES = 3;
export const CHOICE_CHARS = 40;
/** How much of a line its words keep when its answers take the rest. */
const TEXT_MIN_CHARS = 20;

const WS = /\p{White_Space}+/u;
const chars = (text: string): string[] => Array.from(text);
const charCount = (text: string): number => chars(text).length;
/** Rust's `split_whitespace().join(" ")`. */
export const oneLine = (text: string): string => text.split(WS).filter(Boolean).join(" ");
/** Rust's `trim`: Unicode White_Space at both ends. */
const trim = (text: string): string => text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
const trimStart = (text: string): string => text.replace(/^\p{White_Space}+/u, "");
/** Rust's `eq_ignore_ascii_case`. */
const asciiLower = (text: string): string => text.replace(/[A-Z]/g, (c) => c.toLowerCase());

/** `text` cut to `max` characters with "…". */
function cut(text: string, max: number): string {
  const all = chars(text);
  if (all.length <= max) return text;
  return `${all.slice(0, Math.max(0, max - 1)).join("")}…`;
}

/** A "Needs you" line and the answers it offers. */
export interface NeedLine {
  /** The line without its answers: what a view shows as its words. */
  text: string;
  /** Two or three answers, or none. */
  choices: string[];
}

/**
 * `item` and the answers it offers, if it ends with two or three of them in brackets split
 * by `|`: the last `[` before the closing `]` opens them, none may be empty or longer than
 * `CHOICE_CHARS`, and words must come before them. Anything else is plain text.
 */
export function needLine(item: string): NeedLine {
  const whole = trim(item);
  const plain = { text: whole, choices: [] };
  if (!whole.endsWith("]")) return plain;
  const body = whole.slice(0, -1);
  const open = body.lastIndexOf("[");
  if (open < 0) return plain;
  const inner = body.slice(open + 1);
  if (inner.includes("]")) return plain;
  const choices = inner.split("|").map(oneLine);
  const text = trim(body.slice(0, open));
  if (choices.length < 2 || choices.length > MAX_CHOICES || choices.some((c) => c === "" || charCount(c) > CHOICE_CHARS) || text === "") return plain;
  return { text, choices };
}

/** What a tap on `choice` sends the bug: the line quoted, then the answer, each on one line. */
export const answerMessage = (text: string, choice: string): string => `> ${oneLine(text)}\n\n${oneLine(choice)}`;

/** `line` cut to `max` characters; a line with answers keeps them whole, in one spelling, and its words are cut instead. */
export function fitNeed(line: string, max: number): string {
  const need = needLine(line);
  if (need.choices.length > 0) {
    const suffix = ` [${need.choices.join(" | ")}]`;
    const room = Math.max(0, max - charCount(suffix));
    if (room >= TEXT_MIN_CHARS) return `${cut(need.text, room)}${suffix}`;
  }
  return cut(line, max);
}

const NOTHING = new Set([
  "",
  "none",
  "nothing",
  "nothing yet",
  "nothing now",
  "nothing right now",
  "nothing needs you",
  "nothing needs you right now",
  "nothing needs you now",
  "nothing for you",
  "nothing for now",
  "na",
  "none yet",
  "none right now",
]);

/** Whether a line under "Needs you" only says there's nothing there. */
export function saysNothing(line: string): boolean {
  const kept = chars(line)
    .filter((c) => /[\p{Alphabetic}\p{N}\p{White_Space}]/u.test(c))
    .join("")
    .toLowerCase();
  return NOTHING.has(oneLine(kept));
}

/** One run of the list marks `clean_needs` strips: `-`, `*`, `+`, `•`, spaces, `[ ]`, `[x]`, `1.` or `2)`. */
function stripMarks(line: string): string {
  let out = line;
  for (;;) {
    let t = out.replace(/^[-*+• ]+/u, "");
    while (t.startsWith("[ ]")) t = t.slice(3);
    while (t.startsWith("[x]")) t = t.slice(3);
    t = trimStart(t);
    const digits = /^[0-9]+/.exec(t)?.[0].length ?? 0;
    if (digits > 0 && (t[digits] === "." || t[digits] === ")")) t = trimStart(t.slice(digits + 1));
    if (t.length === out.length) return out;
    out = t;
  }
}

/**
 * `items` as a row keeps them: a line each, no list marks, no blanks or repeats, nothing
 * that only says "none", at most `MAX_NEEDS` of at most `NEED_CHARS` characters (answers
 * in brackets kept whole).
 */
export function cleanNeeds(items: readonly string[]): string[] {
  const clean: string[] = [];
  for (const item of items) {
    const line = stripMarks(oneLine(item));
    if (saysNothing(line)) continue;
    const fitted = fitNeed(line, NEED_CHARS);
    if (clean.some((seen) => asciiLower(seen) === asciiLower(fitted))) continue;
    clean.push(fitted);
    if (clean.length === MAX_NEEDS) break;
  }
  return clean;
}

/**
 * `items` with who listed each (H13, `needsFrom`), as a row keeps them: cleaned line by line
 * as `cleanNeeds` does, so `from` stays beside its line. A `from` of another length than
 * `items` counts as all `own`'s (thread.rs `clean_needs_from`).
 */
export function cleanNeedsFrom(items: readonly string[], from: readonly string[], own: string): { items: string[]; from: string[] } {
  const aligned = from.length === items.length;
  const clean: string[] = [];
  const by: string[] = [];
  for (const [ix, item] of items.entries()) {
    const line = cleanNeeds([item])[0];
    if (line === undefined || clean.some((seen) => asciiLower(seen) === asciiLower(line))) continue;
    clean.push(line);
    by.push(aligned ? (from[ix] ?? own) : own);
    if (clean.length === MAX_NEEDS) break;
  }
  return { items: clean, from: by };
}

/** The "Needs you" items of a digest: the lines under its "Needs you" heading, up to the next heading, cleaned. */
export function digestNeeds(digest: string): string[] {
  let inside = false;
  const lines: string[] = [];
  for (const raw of digest.split("\n")) {
    const line = trim(raw.replace(/\r$/, ""));
    if (line.startsWith("#")) {
      inside = trim(line.replace(/^#+/, "")).toLowerCase().startsWith("needs you");
      continue;
    }
    if (inside) lines.push(line);
  }
  return cleanNeeds(lines);
}

/** A line's words as a key: case and spacing aside (answer.rs `key`, hive_notify.rs `key`). */
export const needKey = (item: string): string => oneLine(needLine(item).text).toLowerCase();
