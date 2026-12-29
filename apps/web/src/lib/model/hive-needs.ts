// What a bug says needs the person (docs/design/hive.md §5): the "Needs you" lines of its
// digest, which its host publishes in the bug's row (`needs`, `needsAt`), and the answers
// a line may offer in brackets (H10). Pure, and word for word with
// crates/proto/src/hive.rs (`clean_needs`, `says_nothing`) and crates/proto/src/hive/answers.rs
// (`need_line`, `answer_message`, `fit_need`), and crates/proto/src/hive/needs.rs for what the
// person puts off and the pull request a line names (H19); hive-needs.test.ts runs their test
// vectors.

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
  /** Which of them the bug suggests (H19). Absent: none. */
  suggested?: number;
}

/** How a choice says it is the one the bug would pick; the first is how a row spells it. */
const SUGGESTED_MARKS = ["(suggested)", "(recommended)"] as const;

/** `choice` without the mark that says the bug suggests it. */
function takeSuggested(choice: string): [text: string, suggested: boolean] {
  const lower = asciiLower(choice);
  const mark = SUGGESTED_MARKS.find((m) => lower.endsWith(m));
  return mark === undefined ? [choice, false] : [trim(choice.slice(0, choice.length - mark.length)), true];
}

/**
 * `item` and the answers it offers, if it ends with two or three of them in brackets split
 * by `|`: the last `[` before the closing `]` opens them, none may be empty or longer than
 * `CHOICE_CHARS`, and words must come before them. Anything else is plain text. One answer
 * may end with "(suggested)": two that do suggest none.
 */
export function needLine(item: string): NeedLine {
  const whole = trim(item);
  const plain: NeedLine = { text: whole, choices: [] };
  if (!whole.endsWith("]")) return plain;
  const body = whole.slice(0, -1);
  const open = body.lastIndexOf("[");
  if (open < 0) return plain;
  const inner = body.slice(open + 1);
  if (inner.includes("]")) return plain;
  const marked = inner.split("|").map((c) => takeSuggested(oneLine(c)));
  const choices = marked.map(([c]) => c);
  const text = trim(body.slice(0, open));
  if (choices.length < 2 || choices.length > MAX_CHOICES || choices.some((c) => c === "" || charCount(c) > CHOICE_CHARS) || text === "") return plain;
  const suggested = marked.flatMap(([, s], ix) => (s ? [ix] : []));
  return { text, choices, ...(suggested.length === 1 ? { suggested: suggested[0] } : {}) };
}

/** What a tap on `choice` sends the bug: the line quoted, then the answer, each on one line. */
export const answerMessage = (text: string, choice: string): string => `> ${oneLine(text)}\n\n${oneLine(choice)}`;

/** `line` cut to `max` characters; a line with answers keeps them whole, in one spelling, and its words are cut instead. */
export function fitNeed(line: string, max: number): string {
  const need = needLine(line);
  if (need.choices.length > 0) {
    const suffix = ` [${need.choices.map((c, ix) => (ix === need.suggested ? `${c} ${SUGGESTED_MARKS[0]}` : c)).join(" | ")}]`;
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

/** What tells one line from another: its words without its answers, one spelling (needs.rs `need_key`). */
export const needKey = (item: string): string => oneLine(needLine(item).text).toLowerCase();

// ───────────────────────────── put off, let go (H19) ─────────────────────────────

/** A line the person put off or let go, beside the bug's lines (needs.rs `NeedSnooze`). */
export interface NeedSnooze {
  /** The line's words as `needKey` gives them. */
  item: string;
  /** When it comes back, epoch ms. Absent: let go, until its words change. */
  untilMs?: number;
}

/** A row's `needsSnoozed`; an entry it can't read costs that entry. */
export function parseSnoozed(value: unknown): NeedSnooze[] {
  const out: NeedSnooze[] = [];
  for (const raw of Array.isArray(value) ? (value as unknown[]) : []) {
    if (typeof raw !== "object" || raw === null) continue;
    const { item, untilMs } = raw as { item?: unknown; untilMs?: unknown };
    if (typeof item !== "string") continue;
    if (untilMs === undefined || untilMs === null) out.push({ item });
    else if (typeof untilMs === "number" && Number.isFinite(untilMs)) out.push({ item, untilMs });
  }
  return out;
}

const holds = (snooze: NeedSnooze, now: number): boolean => snooze.untilMs === undefined || snooze.untilMs > now;

/** What hides `item` at `now`, or undefined when it still asks. */
export function hiddenBy(item: string, snoozed: readonly NeedSnooze[] | undefined, now: number): NeedSnooze | undefined {
  if (snoozed === undefined || snoozed.length === 0) return undefined;
  const key = needKey(item);
  return snoozed.find((s) => s.item === key && holds(s, now));
}

/** The lines that still ask for the person at `now` (needs.rs `open_items`): what a view counts, lists and rings for. */
export const openNeeds = (items: readonly string[] | undefined, snoozed: readonly NeedSnooze[] | undefined, now: number): string[] =>
  (items ?? []).filter((item) => hiddenBy(item, snoozed, now) === undefined);

/** When the next line that was put off comes back. */
export function nextReturn(snoozed: readonly NeedSnooze[] | undefined, now: number): number | undefined {
  const times = (snoozed ?? []).flatMap((s) => (s.untilMs !== undefined && s.untilMs > now ? [s.untilMs] : []));
  return times.length > 0 ? Math.min(...times) : undefined;
}

/** `snoozed` as a row keeps it: only lines the bug still lists, one each, none whose time is up. */
export function cleanSnoozed(snoozed: readonly NeedSnooze[], items: readonly string[], now: number): NeedSnooze[] {
  const listed = new Set(items.map(needKey));
  const clean: NeedSnooze[] = [];
  for (const s of snoozed) if (listed.has(s.item) && holds(s, now) && !clean.some((kept) => kept.item === s.item)) clean.push(s);
  return clean;
}

/** What the person does with a line besides answering it. */
export type PutOff = { until: number } | "letGo" | "restore";

/** `snoozed` once `item` is put off, let go or brought back (registry `snooze_hive_need`). */
export function withPutOff(snoozed: readonly NeedSnooze[], items: readonly string[], item: string, how: PutOff, now: number): NeedSnooze[] {
  const key = needKey(item);
  const rest = snoozed.filter((s) => s.item !== key);
  if (how !== "restore") rest.push(how === "letGo" ? { item: key } : { item: key, untilMs: how.until });
  return cleanSnoozed(rest, items, now);
}

// ───────────────────────────── the pull request a line names (H19) ─────────────────────────────

const pullNumber = (digits: string): number | undefined => (/^[0-9]{1,9}$/.test(digits) && Number(digits) > 0 ? Number(digits) : undefined);
const REPO_NAME = /^[A-Za-z0-9._-]+$/;

/** The pull request `text` names: its first GitHub address, else its first `#418` (needs.rs `need_pull`). */
export function needPull(text: string): string | number | undefined {
  const words = text.split(/[\p{White_Space}()[\]<>]/u).map((w) => w.replace(/^[.,;:!?"'“”’]+|[.,;:!?"'“”’]+$/gu, ""));
  for (const word of words) {
    if (!word.startsWith("https://github.com/")) continue;
    const [owner = "", repo = "", kind, rest = ""] = word.slice("https://github.com/".length).split("/");
    const n = pullNumber(rest.split(/[#?]/)[0] ?? "");
    if (kind === "pull" && REPO_NAME.test(owner) && REPO_NAME.test(repo) && n !== undefined) return `https://github.com/${owner}/${repo}/pull/${n}`;
  }
  for (const word of words) {
    const n = word.startsWith("#") ? pullNumber(word.slice(1)) : undefined;
    if (n !== undefined) return n;
  }
  return undefined;
}

/**
 * The address of the pull request `text` names. A bare number is looked up among `linked`,
 * the pull requests of the bug's sessions and its crew's: none, or two repositories with that
 * number, is no address, so a view never opens the wrong one (needs.rs `need_pull_url`).
 */
export function needPullUrl(text: string, linked: Iterable<string>): string | undefined {
  const named = needPull(text);
  if (typeof named !== "number") return named;
  let found: string | undefined;
  for (const raw of linked) {
    const url = raw.replace(/\/+$/, "");
    if (!url.endsWith(`/pull/${named}`)) continue;
    if (found !== undefined && asciiLower(found) !== asciiLower(url)) return undefined;
    found = url;
  }
  return found;
}
