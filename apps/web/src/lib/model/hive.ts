// The Hive (docs/design/hive.md): long-lived lead sessions, each with a bug for a face. A
// bug is an ordinary top-level session plus one synced `preferences` row, `hive:<chatId>`;
// the sessions it starts are its crew (they name it in `parentChatId`).
//
// Pure, and the same words as the desktop: crates/proto/src/hive.rs (the row, the kickoff),
// crates/doc/src/registry/hive.rs (reading rows), crates/ui/src/shell/hive.rs (`bug_line`,
// `bug_status`), shell/hive/face.rs (faces), shell/hive/dialog.rs (`plan_new_bug`) and
// shell/hive/overview.rs (file cards).

import { cleanNeedsFrom, parseSnoozed, type NeedSnooze } from "./hive-needs";
import { cleanPurpose } from "./hive-purpose";
import { parseTidy, type HomeTidy } from "./hive-tidy";
import type { ChatIndicator } from "./types";

/** Prefix of the per-session `preferences` rows. */
export const HIVE_PREFIX = "hive:";
/** How many other projects (and repositories) a bug may list besides its session's own. */
export const MAX_EXTRA_SPACES = 32;
/** A name is a session title: the sidebar's own limit. */
export const MAX_BUG_NAME = 120;

// ───────────────────────────── species ─────────────────────────────

export const SPECIES = ["ant", "bee", "ladybug", "beetle", "firefly", "dragonfly", "moth", "spider", "mantis"] as const;
export type Species = (typeof SPECIES)[number];

/** A stored name. An unknown one (a species a newer app added) reads as the ant, so the bug still shows. */
export function parseSpecies(name: unknown): Species {
  return SPECIES.includes(name as Species) ? (name as Species) : "ant";
}

/** The name people read. */
export const speciesLabel = (species: Species): string => species.charAt(0).toUpperCase() + species.slice(1);

// ───────────────────────────── the row ─────────────────────────────

/** One bug, as the registry's row says it. Its name is its session's title. */
export interface HiveBug {
  sessionId: string;
  species: Species;
  /** The other projects it works in, besides its session's own. */
  spaceIds: string[];
  /** GitHub repositories it works in that no project covers yet, `owner/name`. */
  githubRepos: string[];
  /** When it joined, epoch ms: the Hive lists the oldest first, so a new bug never moves the others. */
  createdAt: number;
  /**
   * What its digest says needs the person, as its host published it (H3b), cleaned like
   * `clean_needs`. Absent: nothing. A line may end with answers in brackets (H10,
   * `needLine`).
   */
  needs?: string[];
  /**
   * Which conversation listed each of `needs` (H13), beside it: a conversation's session id,
   * or the bug's own. Absent: all the bug's own.
   */
  needsFrom?: string[];
  /** When its host last changed `needs`, epoch ms. */
  needsAt?: number;
  /** Whether news about its crew's pull requests wakes it (H4). Absent: on. */
  pullRequestNews?: boolean;
  /** What it is for, one line (H6, `cleanPurpose`). */
  purpose?: string;
  /** Paused by the person (H11): its crew's reports and pull request news wait. Absent: running. */
  paused?: boolean;
  /** How many of those wait for it, as its host last counted them (H11). */
  held?: number;
  /** Its host tidies its NOTES.md at night (H14). Absent: off. */
  tidyNotes?: boolean;
  /** The colour of its face when the person picked one (H18), whole degrees. Absent: the species' own. */
  hue?: number;
  /** The template it was made from (H7, H18). */
  template?: string;
  /** Which of `needs` the person put off or let go (H19): `openNeeds` is what still asks. */
  snoozed?: NeedSnooze[];
}

/** Whether pull request news wakes `bug` (absent means on). */
export const pullRequestNewsOn = (bug: Pick<HiveBug, "pullRequestNews"> | undefined): boolean => bug?.pullRequestNews !== false;

const strings = (value: unknown): string[] => (Array.isArray(value) ? value.filter((v): v is string => typeof v === "string") : []);

/**
 * A `hive:<chatId>` row's fields as a bug: only `member: true`, with a species and a
 * readable `createdAt` (registry/hive.rs `parse`, `hive_needs`). A list this build can't
 * read costs the list, not the bug; a field it doesn't know is ignored, and a missing one
 * reads as before it existed.
 */
export function parseHiveRow(chatId: string, fields: Readonly<Record<string, unknown>>): HiveBug | undefined {
  if (chatId === "" || fields.member !== true || typeof fields.species !== "string" || typeof fields.createdAt !== "string") return undefined;
  const createdAt = Date.parse(fields.createdAt);
  if (!Number.isFinite(createdAt)) return undefined;
  const bug: HiveBug = { sessionId: chatId, species: parseSpecies(fields.species), spaceIds: strings(fields.spaceIds), githubRepos: strings(fields.githubRepos), createdAt };
  // H13: which conversation listed each line, beside it (registry/hive.rs `hive_needs`).
  const rawFrom = Array.isArray(fields.needsFrom) ? fields.needsFrom.map((id: unknown) => (typeof id === "string" ? id : chatId)) : [];
  const { items: needs, from } = cleanNeedsFrom(strings(fields.needs), rawFrom, chatId);
  if (needs.length > 0) {
    bug.needs = needs;
    if (from.some((id) => id !== chatId)) bug.needsFrom = from;
    const at = typeof fields.needsAt === "string" ? Date.parse(fields.needsAt) : NaN;
    bug.needsAt = Number.isFinite(at) ? at : 0;
    const snoozed = parseSnoozed(fields.needsSnoozed);
    if (snoozed.length > 0) bug.snoozed = snoozed;
  }
  if (fields.pullRequestNews === false) bug.pullRequestNews = false;
  const purpose = typeof fields.purpose === "string" ? cleanPurpose(fields.purpose) : undefined;
  if (purpose !== undefined) bug.purpose = purpose;
  const hue = cleanHue(fields.hue);
  if (hue !== undefined) bug.hue = hue;
  if (typeof fields.template === "string" && fields.template.trim() !== "") bug.template = fields.template.trim();
  if (fields.paused === true) bug.paused = true;
  if (fields.tidyNotes === true) bug.tidyNotes = true;
  if (typeof fields.held === "number" && Number.isFinite(fields.held) && fields.held > 0) bug.held = Math.floor(fields.held);
  return bug;
}

// ───────────────────────────── conversations (H13) ─────────────────────────────

/** Prefix of a bug's other conversations' rows (thread.rs `HIVE_THREAD_PREFIX`). */
export const HIVE_THREAD_PREFIX = "hive-thread:";
/** What a conversation without a title is called (thread.rs `NEW_CONVERSATION`). */
export const NEW_CONVERSATION = "New conversation";

/** One of a bug's other conversations: a top-level session the bug also leads. */
export interface HiveThread {
  sessionId: string;
  bugId: string;
  createdAt: number;
}

/** thread.rs `valid_thread_id`: 1 to 128 of letters, digits, `-` and `_`. */
export const validThreadId = (id: string): boolean => id.length > 0 && id.length <= 128 && /^[A-Za-z0-9_-]+$/.test(id);

/** A `hive-thread:<chatId>` row's fields, when it is a conversation (registry `hive_threads`). */
export function parseHiveThreadRow(chatId: string, fields: Readonly<Record<string, unknown>>): HiveThread | undefined {
  if (!validThreadId(chatId) || typeof fields.bugId !== "string" || fields.bugId === "" || typeof fields.createdAt !== "string") return undefined;
  const createdAt = Date.parse(fields.createdAt);
  return Number.isFinite(createdAt) ? { sessionId: chatId, bugId: fields.bugId, createdAt } : undefined;
}

/** The quiet suffix after a line or a crew row from one of the bug's other conversations (thread.rs `in_conversation`). */
export const inConversation = (title: string): string => `· in “${title.trim()}”`;

/** The oldest first; the session id breaks a tie. */
export function sortBugs<T extends Pick<HiveBug, "createdAt" | "sessionId">>(bugs: readonly T[]): T[] {
  return [...bugs].sort((a, b) => a.createdAt - b.createdAt || (a.sessionId < b.sessionId ? -1 : a.sessionId > b.sessionId ? 1 : 0));
}

/** `spaceIds` as a row keeps them: no blanks, no repeats, not the session's own, at most 32. */
export function cleanSpaceIds(ids: readonly string[], own?: string): string[] {
  const out: string[] = [];
  for (const raw of ids) {
    const id = raw.trim();
    if (id === "" || id === own || out.includes(id)) continue;
    out.push(id);
    if (out.length === MAX_EXTRA_SPACES) break;
  }
  return out;
}

const REPO_PART = /^[A-Za-z0-9._-]{1,100}$/;
/** Whether `name` reads as a GitHub repository, `owner/name`. */
export function isGithubRepo(name: string): boolean {
  const parts = name.split("/");
  return parts.length === 2 && parts.every((p) => REPO_PART.test(p));
}

/** `repos` as a row keeps them: `owner/name` only, no repeats (GitHub ignores case), at most 32. */
export function cleanGithubRepos(repos: readonly string[]): string[] {
  const out: string[] = [];
  for (const raw of repos) {
    const repo = raw.trim();
    if (!isGithubRepo(repo) || out.some((seen) => seen.toLowerCase() === repo.toLowerCase())) continue;
    out.push(repo);
    if (out.length === MAX_EXTRA_SPACES) break;
  }
  return out;
}

/** The first face no bug wears yet, so a new one is told apart at a glance (dialog.rs `fresh_species`). */
export function freshSpecies(bugs: readonly Pick<HiveBug, "species">[]): Species {
  return SPECIES.find((s) => !bugs.some((b) => b.species === s)) ?? "ant";
}

// ───────────────────────────── the kickoff ─────────────────────────────

/** How a bug's first message starts: Halterio sends it when the bug is made, so the bug speaks first. */
export const KICKOFF_MARK = "[Halterio: the person just made you";

/** The first message a new bug gets (proto/hive.rs `kickoff_prompt`), word for word. */
export function kickoffPrompt(name: string): string {
  return (
    `${KICKOFF_MARK}, ${name}, a lead in the Hive. Nobody typed this.]\n\n` +
    "Say hello in two or three sentences: who you are, that you plan the work, keep the notes and " +
    "run a crew of sessions that do the building, reviewing and research, and that the person " +
    "steers. Then ask two things: what you are for (which project or area of work), and what to " +
    "start on first. Start nothing yet, and don't mention this message."
  );
}

/**
 * The first message a new bug gets (purpose.rs `kickoff_prompt_for`), word for word. Without
 * a purpose it is `kickoffPrompt`; with one, it says what the person gave and asks only what
 * to start on.
 */
export function kickoffPromptFor(name: string, purpose: string | undefined): string {
  const clean = cleanPurpose(purpose);
  if (clean === undefined) return kickoffPrompt(name);
  return (
    `${KICKOFF_MARK}, ${name}, a lead in the Hive. Nobody typed this.]\n\n` +
    `The person said what you are for: “${clean}”. Say hello in two or three sentences: who you ` +
    "are, that you plan the work, keep the notes and run a crew of sessions that do the building, " +
    "reviewing and research, and that the person steers. Say in one sentence what you take your " +
    "purpose to mean, then ask what to start on first. Start nothing yet, and don't mention this " +
    "message."
  );
}

/** Whether `text` is a bug's kickoff: nobody typed it, so no view shows it. */
export const isKickoff = (text: string | undefined): boolean => text !== undefined && text.trimStart().startsWith(KICKOFF_MARK);

// ───────────────────────────── the sidebar row ─────────────────────────────

/** What a bug's second line says: `attention` in the attention colour, then `quiet`, muted. */
export interface BugLine {
  attention?: string;
  quiet?: string;
}

/** A bug's crew, counted: `live` direct side chats; what needs you and runs, at any depth. */
export interface CrewCount {
  live: number;
  needsYou: number;
  /** Working, not counting the ones that wait on an answer. */
  running: number;
}

const collapse = (text: string): string => text.split(/\s+/).filter(Boolean).join(" ");

const need = (count: number, more: string): string => (count === 1 ? `1 ${more}needs you` : `${count} ${more}need you`);

/**
 * A bug's second line (shell/hive.rs `bug_line_with`). Alone it says what the bug is doing,
 * or shows its last message; with a crew it counts everyone, the bug included. `digest` more
 * things need the person, from its digest (`digestOnly`, src/ui/hive/needs.ts). A bug that
 * waits on the person's answer itself says so first, as "Answer its question".
 */
export function bugLine(own: ChatIndicator, crew: CrewCount, preview: string | undefined, digest = 0): BugLine {
  const others = crew.needsYou + digest;
  const running = crew.running + (own === "working" ? 1 : 0);
  if (own === "awaitingInput") {
    const quiet = others > 0 ? need(others, "more ") : running > 0 ? `${running} running` : undefined;
    return { attention: "Answer its question", ...(quiet !== undefined ? { quiet } : {}) };
  }
  if (digest > 0) return { attention: need(others, ""), ...(running > 0 ? { quiet: `${running} running` } : {}) };
  if (crew.live === 0) {
    switch (own) {
      case "working":
        return { quiet: "Running" };
      case "errored":
        return { quiet: "Failed" };
      case "completed":
        return { quiet: "Done" };
      default: {
        const line = preview !== undefined && !isKickoff(preview) ? collapse(preview) : "";
        return { quiet: line !== "" ? line : "No messages yet" };
      }
    }
  }
  const attention = crew.needsYou === 0 ? undefined : need(crew.needsYou, "");
  const quiet = running > 0 ? `${running} running` : attention === undefined ? `${crew.live} in the crew` : undefined;
  return { ...(attention !== undefined ? { attention } : {}), ...(quiet !== undefined ? { quiet } : {}) };
}

/** The status the bug's face wears: its crew's need, and its digest's, come first (shell/hive.rs `bug_status_with`). */
export function bugStatus(own: ChatIndicator, crew: CrewCount, digest = 0): ChatIndicator {
  if (own === "awaitingInput" || crew.needsYou > 0 || digest > 0) return "awaitingInput";
  if (own === "working" || crew.running > 0) return "working";
  return own;
}

/** What a paused bug's row says (proto `paused_line`): "Paused", or "Paused · 3 waiting". */
export const pausedLine = (held: number): string => (held === 0 ? "Paused" : `Paused · ${held} waiting`);

/** The needs a row's quiet part leads with when the bug asks a question itself, "2 more need you", also in front of "· Paused" (paused.rs `needs_part`). */
export function needsPart(quiet: string | undefined): string | undefined {
  const first = quiet?.split(" · ")[0];
  return first !== undefined && (first.endsWith("need you") || first.endsWith("needs you")) ? first : undefined;
}

/** A bug's line while it is paused (paused.rs `with_paused`): what needs the person stays, "Paused · 3 waiting" takes the rest's place. */
export function withPaused(line: BugLine, held: number | undefined): BugLine {
  if (held === undefined) return line;
  const needs = needsPart(line.quiet);
  // "Answer its question · 2 more need you · Paused".
  return { ...(line.attention !== undefined ? { attention: line.attention } : {}), quiet: needs !== undefined ? `${needs} · ${pausedLine(held)}` : pausedLine(held) };
}

/** A crew row's word, or none for an idle one (which shows its age). */
export function crewWord(status: ChatIndicator): string | undefined {
  switch (status) {
    case "working":
      return "Running";
    case "awaitingInput":
      return "Needs you";
    case "errored":
      return "Failed";
    case "completed":
      return "Done";
    default:
      return undefined;
  }
}

/** Waiting on an answer, then failed, lead; the rest most recent first (session_lanes.rs `child_chat_rows`). */
export function crewRank(status: ChatIndicator): number {
  return status === "awaitingInput" ? 0 : status === "errored" ? 1 : 2;
}

/** A bug lists this many of its crew under it; the rest are one "N more" row. */
export const CREW_SHOWN = 4;

// ───────────────────────────── faces ─────────────────────────────

/** What one cell of a face is: off, body, deep (stripes and seams), limb (legs, wings, antennae), glow (the firefly's light). */
export type Dot = "." | "X" | "x" | "o" | "G";

/** Columns and rows of the matrix; the middle column is the centre line. */
export const FACE_CELLS = 9;
/** A dot's diameter, as a fraction of the grid's pitch (the wings' own). */
const FACE_DOT_FILL = 0.75;

/** The left half of each row, columns 0 to 4 (4 is the centre line): face.rs `half_rows`, character for character. */
const HALF_ROWS: Readonly<Record<Species, readonly string[]>> = {
  ant: [".o...", "..o..", "...XX", "o...X", ".o.XX", "..o.X", ".o.XX", "o.XXX", "...XX"],
  bee: ["..o..", "...XX", "oo.XX", "ooXXX", "o.xxx", "..XXX", "..xxx", "...XX", "....x"],
  ladybug: ["..o..", "...XX", "..XXx", "oXxXx", ".XXXx", "oXXxx", ".XxXx", "o.XXx", "...Xx"],
  beetle: ["..XX.", "..X..", "...XX", "o.XXX", ".oXXx", "..XXx", ".oXXx", "o.XXx", "...Xx"],
  firefly: [".o...", "..o..", "...XX", "..XXX", ".oXXx", "..XXx", ".o.XX", "...GG", "...GG"],
  dragonfly: ["...XX", "....X", "ooooX", "....X", ".oooX", "....X", "....X", "....X", "....X"],
  moth: ["..o..", "oo..X", "ooo.X", "ooooX", ".oooX", "..ooX", ".oo.X", ".o..X", "....."],
  spider: ["o....", ".o.o.", "..oXX", "ooXXX", "..XXX", "ooXXX", "..oXX", ".o.o.", "o...."],
  mantis: ["..X..", "...XX", "o...X", "o.o.X", ".o.XX", "...XX", "..oXX", ".o.XX", "....X"],
};

/** The half rows of a species, for tests. */
export const halfRows = (species: Species): readonly string[] => HALF_ROWS[species];

/** `species` as a full matrix: each half row mirrored about the centre line. */
export function faceDots(species: Species): Dot[][] {
  const centre = Math.floor(FACE_CELLS / 2);
  return HALF_ROWS[species].map((half) => {
    const row: Dot[] = Array.from({ length: FACE_CELLS }, () => ".");
    for (let col = 0; col <= centre; col++) {
      const mark = (half[col] ?? ".") as Dot;
      row[col] = mark;
      row[FACE_CELLS - 1 - col] = mark;
    }
    return row;
  });
}

/** The species' hue, in degrees (face.rs `hue`). The tones on dark and on light are in hive.css. */
export const SPECIES_HUE: Readonly<Record<Species, number>> = {
  ant: 18,
  bee: 44,
  ladybug: 356,
  beetle: 168,
  firefly: 96,
  dragonfly: 192,
  moth: 262,
  spider: 228,
  mantis: 132,
};

/** The hues the dialog offers for a face of any species: the species' own, round the wheel (hive.rs `FACE_HUES`). */
export const FACE_HUES = [18, 44, 96, 132, 168, 192, 228, 262, 356] as const;

/** What each is called, for a screen reader and a tooltip. */
export const HUE_LABEL: Readonly<Record<(typeof FACE_HUES)[number], string>> = {
  18: "Orange",
  44: "Yellow",
  96: "Lime",
  132: "Green",
  168: "Teal",
  192: "Cyan",
  228: "Blue",
  262: "Purple",
  356: "Red",
};

/** On the wire, the species' own colour (`setHiveBug {hue: -1}`). */
export const OWN_HUE = -1;

/** `hue` as a row keeps it: a whole degree, 0 to 359; undefined for anything else, which is the species' own (`clean_hue`). */
export const cleanHue = (hue: unknown): number | undefined => (typeof hue === "number" && Number.isInteger(hue) && hue >= 0 && hue < 360 ? hue : undefined);

/** The hue a face is drawn in: the picked one, else the species' own (`face_palette_in`; the tones are in hive.css). */
export const faceHue = (species: Species, hue?: number): number => cleanHue(hue) ?? SPECIES_HUE[species];

/**
 * The matrix in device pixels at `cellPx` CSS px a cell and `scale` device pixels each:
 * `[pitch, dot]`, whole pixels, with at least one pixel of gap (face.rs `face_dot_metrics`).
 */
export function faceDotMetrics(cellPx: number, scale: number): [pitch: number, dot: number] {
  const pitch = Math.max(2, Math.round(cellPx * scale));
  const dot = Math.min(pitch - 1, Math.max(1, Math.round(cellPx * FACE_DOT_FILL * scale)));
  return [pitch, dot];
}

// ───────────────────────────── the Overview ─────────────────────────────

/** One file in a bug's home, as its host lists it (`HiveFiles`). */
export interface HomeFile {
  /** `RULES.md`, `CREW.md`, `NOTES.md`, or `reports/<name>.md`. */
  name: string;
  bytes: number;
  /** When it was last written, epoch ms. */
  modifiedMs: number;
  /** How it starts, for a card. */
  preview: string;
  /** NOTES.md only: its host's last tidy-up (H14). Absent: never tidied, or an older host. */
  tidied?: HomeTidy;
}

/** A bug's home: where it is on its host, and what is in it. */
export interface HomeFiles {
  home: string;
  files: HomeFile[];
}

export function parseHomeFiles(value: unknown): HomeFiles {
  const raw = (value ?? {}) as { home?: unknown; files?: unknown };
  const files: HomeFile[] = [];
  for (const f of Array.isArray(raw.files) ? (raw.files as Record<string, unknown>[]) : []) {
    if (!f || typeof f !== "object" || typeof f.name !== "string") continue;
    const tidied = parseTidy(f.tidied);
    files.push({
      name: f.name,
      bytes: typeof f.bytes === "number" ? f.bytes : 0,
      modifiedMs: typeof f.modifiedMs === "number" ? f.modifiedMs : 0,
      preview: typeof f.preview === "string" ? f.preview : "",
      ...(tidied ? { tidied } : {}),
    });
  }
  return { home: typeof raw.home === "string" ? raw.home : "", files };
}

/** What a card says under a file's name: its first three lines that aren't a heading or blank (overview.rs `card_lines`). */
export function cardLines(preview: string): string[] {
  return preview
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "" && !l.startsWith("#"))
    .slice(0, 3)
    .map((l) => l.replace(/^[-* ]+/, ""));
}

/** What a file in a bug's home is (overview.rs `HomeFileKind`). */
export type HomeFileKind = "own" | "report" | "playbook";

/** playbook.rs `valid_playbook_name`: 1 to 64 of `a-z`, `0-9` and `-`, not starting with `-`, not a Windows device name. */
export function validPlaybookName(name: string): boolean {
  const device = ["con", "prn", "aux", "nul"].includes(name) || (name.length === 4 && (name.startsWith("com") || name.startsWith("lpt")) && /[0-9]/.test(name.charAt(3)));
  return name !== "" && name.length <= 64 && /^[a-z0-9-]+$/.test(name) && !name.startsWith("-") && !device;
}

/**
 * A file's name as a person reads it (overview.rs `file_label`): `reports/fix-it-0f3a91c2.md`
 * is "fix-it-0f3a91c2", a report; `playbooks/release/SKILL.md` is "release", a playbook (H17).
 */
export function fileLabel(name: string): { label: string; report: boolean; kind: HomeFileKind } {
  if (name.startsWith("reports/")) return { label: name.slice("reports/".length).replace(/(\.md)+$/, ""), report: true, kind: "report" };
  const playbook = /^playbooks\/(.+)\/SKILL\.md$/.exec(name)?.[1];
  if (playbook !== undefined && validPlaybookName(playbook)) return { label: playbook, report: false, kind: "playbook" };
  return { label: name, report: false, kind: "own" };
}

/** What a card says beside a file's name (overview.rs `card_note`): "report · 30m ago", "playbook", "4h ago". */
export function cardNote(kind: HomeFileKind, age: string | undefined): string {
  const word = kind === "report" ? "report" : kind === "playbook" ? "playbook" : undefined;
  return word !== undefined && age !== undefined ? `${word} · ${age}` : (word ?? age ?? "");
}

/** A playbook's parts (playbook.rs `playbook_parts`): a leading closed `---` block is front matter only with a `name` or a `description`. */
export interface PlaybookParts {
  frontMatter: boolean;
  name?: string;
  description?: string;
  /** What follows the front matter, without the blank lines it starts with. */
  body: string;
}

/** One front matter value (playbook.rs `scalar`): trimmed, one pair of quotes off, a double quoted one's escapes read back. */
function scalar(value: string): string {
  const v = value.trim();
  if (v.length >= 2 && v.startsWith('"') && v.endsWith('"')) {
    let out = "";
    const inner = Array.from(v.slice(1, -1));
    for (let i = 0; i < inner.length; i++) {
      const c = inner[i] as string;
      if (c === "\\" && i + 1 < inner.length) out += inner[++i] as string;
      else out += c;
    }
    return out.trim();
  }
  if (v.length >= 2 && v.startsWith("'") && v.endsWith("'")) return v.slice(1, -1).replaceAll("''", "'").trim();
  return v;
}

export function playbookParts(text: string): PlaybookParts {
  const plain: PlaybookParts = { frontMatter: false, body: text };
  let rest = text;
  const next = (): string | undefined => {
    if (rest === "") return undefined;
    const at = rest.indexOf("\n");
    const line = at < 0 ? rest : rest.slice(0, at);
    rest = at < 0 ? "" : rest.slice(at + 1);
    return line.endsWith("\r") ? line.slice(0, -1) : line;
  };
  const first = next();
  if (first === undefined || first.trim() !== "---") return plain;
  let name: string | undefined;
  let description: string | undefined;
  for (;;) {
    const line = next();
    if (line === undefined) return plain;
    if (line.trim() === "---") break;
    if (line.startsWith("name:")) name = scalar(line.slice("name:".length));
    else if (line.startsWith("description:")) description = scalar(line.slice("description:".length));
  }
  if (name === "") name = undefined;
  if (description === "") description = undefined;
  if (name === undefined && description === undefined) return plain;
  return { frontMatter: true, ...(name !== undefined ? { name } : {}), ...(description !== undefined ? { description } : {}), body: rest.replace(/^[\n\r]+/, "") };
}

/** What the file view shows (file_view.rs `shown_text`): a playbook without its front matter. */
export const shownText = (name: string, text: string): string => (fileLabel(name).kind === "playbook" ? playbookParts(text).body : text);

/** One line of a file in the Overview: a heading is set apart; the rest of Markdown isn't drawn. */
export function fileLines(text: string): { text: string; heading: boolean }[] {
  return text.split("\n").map((line) => {
    const heading = line.trimStart().startsWith("#");
    return { text: heading ? line.trimStart().replace(/^#+/, "").trim() : line, heading };
  });
}
