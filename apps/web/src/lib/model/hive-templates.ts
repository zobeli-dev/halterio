// Templates a new bug can start from (H7, docs/design/hive.md §4): what it is for, lines for
// its RULES.md and CREW.md, and at most one timer, which its host proposes paused. A mirror
// of crates/proto/src/hive/templates.rs (`TEMPLATES`, `kickoff_prompt`, `timer_phrase`) and
// crates/ui/src/shell/hive/dialog/templates.rs (`template_line`, `BLANK_DESCRIPTION`), word
// for word; hive-templates.test.ts checks the table against templates.golden.json, which the
// Rust test writes.

import { KICKOFF_MARK } from "./hive";
import { cleanPurpose } from "./hive-purpose";

/** Every template's first rule. */
export const REPORT_FIRST = "Report first: change nothing outside a crew session’s worktree until the person says so.";

/** The "Blank" row's line. */
export const BLANK_DESCRIPTION = "You tell it what it’s for.";

export type Weekday = "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun";

/** A timer a template proposes: a schedule and what it tells the bug. */
export interface TemplateTimer {
  /** What it is called after the bug's name: "Checkout: Morning summary". */
  name: string;
  preset: "weekdays" | "weekly";
  /** `HH:MM`, in the time zone of the computer (or browser) that made the bug. */
  time: string;
  /** For a weekly one. */
  days: Weekday[];
  /** The message the bug gets each time. */
  prompt: string;
}

export interface BugTemplate {
  /** Kept in the bug's row (`template`). */
  id: string;
  name: string;
  /** One line: the menu row and the dialog's line under it. */
  description: string;
  /** What it is for (H6's purpose). */
  purpose: string;
  /** RULES.md lines; the first is `REPORT_FIRST`. */
  rules: string[];
  /** CREW.md lines. */
  crew: string[];
  /** At most one. */
  timers: TemplateTimer[];
}

export const BUG_TEMPLATES: readonly BugTemplate[] = [
  {
    id: "bug-investigation",
    name: "Bug investigation",
    description: "Finds out why something breaks and proposes a fix.",
    purpose: "I investigate bugs the person hands me: reproduce each one, find the cause and propose the smallest fix.",
    rules: [
      REPORT_FIRST,
      "Reproduce a bug before explaining it, and say how; if it can’t be reproduced, say so.",
      "Name the cause with its file and line, and how sure you are.",
      "Propose the smallest fix first, and ask before anything larger.",
    ],
    crew: [
      "Work in your own worktree; never push and never merge.",
      "Write a failing test that shows the bug before you fix it.",
      "Report the steps to reproduce, the cause and the fix you propose, in that order.",
    ],
    timers: [],
  },
  {
    id: "pull-request-review",
    name: "Pull request review",
    description: "Reviews the pull requests waiting on you and drafts the comments.",
    purpose: "I review pull requests in the person’s projects: read each change, run its tests and draft the comments for them.",
    rules: [
      REPORT_FIRST,
      "Never post a review, a comment or an approval, and never merge, unless the person says so for that pull request.",
      "One crew session for each pull request; skip drafts unless asked.",
      "Lead with what would block the merge, then what is worth a comment; leave style to the linters.",
    ],
    crew: [
      "Read the diff with gh pr diff and run the tests in your own worktree.",
      "Never push to the pull request’s branch.",
      "Report the blockers, then suggested comments with file and line, then a verdict: approve, change or discuss.",
    ],
    timers: [
      {
        name: "Pull requests to review",
        preset: "weekdays",
        time: "10:00",
        days: [],
        prompt:
          'Look for open pull requests in your projects that wait on the person’s review (gh pr list --search "review-requested:@me") and that you haven’t reviewed since their last push. Start a crew session for each, at most three at once. If there are none, say so in one line.',
      },
    ],
  },
  {
    id: "ci-failures",
    name: "CI failures",
    description: "Watches for failing checks, finds the cause and proposes a fix.",
    purpose: "I keep CI green: when checks fail on the default branch or the person’s pull requests, I find out why and propose a fix.",
    rules: [
      REPORT_FIRST,
      "Tell a real failure from a flaky one before anyone fixes it, and say which and why.",
      "Never re-run, skip or turn off a check to make it pass.",
      "A fix goes on a new branch as a draft pull request, and only once the person says so.",
    ],
    crew: [
      "Reproduce the failure in your own worktree first, and quote the failing lines.",
      "Never push to the default branch.",
      "Report the failing check, the cause, flaky or real, and the fix you propose.",
    ],
    timers: [
      {
        name: "Failing checks",
        preset: "weekdays",
        time: "08:30",
        days: [],
        prompt:
          "Look at the latest runs on each project’s default branch and on the person’s open pull requests (gh run list, gh pr checks). For each failure that is new since your last look, start a crew session to find the cause. If everything passes, say so in one line.",
      },
    ],
  },
  {
    id: "release-notes",
    name: "Release notes",
    description: "Drafts release notes from what merged since the last release.",
    purpose: "I draft release notes: what changed since the last release, written for the people who use it.",
    rules: [
      REPORT_FIRST,
      "Never create a tag, publish a release or post the notes anywhere; the person does.",
      "Write for the people who use it: what they can do now, not how the code changed.",
      "Group the notes into new, improved and fixed, a line each, with each line’s pull request.",
    ],
    crew: [
      "Read what merged since the last tag (git log, gh pr list --state merged).",
      "Leave out what users never see (tests, refactors, CI) unless it changes behaviour.",
      "Report the draft, then what you left out and why.",
    ],
    timers: [
      {
        name: "Release notes draft",
        preset: "weekly",
        time: "15:00",
        days: ["fri"],
        prompt:
          "Draft the notes for everything merged since the last release tag, or bring your draft up to date. Save it as a report and put one line under New in your digest. If nothing merged, say so in one line.",
      },
    ],
  },
  {
    id: "morning-summary",
    name: "Morning summary",
    description: "Each weekday morning, what changed and what needs you.",
    purpose: "Each morning I tell the person what changed in their projects since the day before and what needs them today.",
    rules: [
      REPORT_FIRST,
      "Keep the summary under fifteen lines: what merged, what broke, what waits on the person.",
      "Put what needs the person first, and each such item under Needs you in the digest.",
      "Don’t start crew work from the summary: suggest it and wait.",
    ],
    crew: ["Read only: change no file, branch or pull request.", "Report facts with links: pull requests, failing checks, new issues."],
    timers: [
      {
        name: "Morning summary",
        preset: "weekdays",
        time: "08:45",
        days: [],
        prompt:
          "Write this morning’s summary: what merged and what broke since your last one, open pull requests waiting on the person, and anything stuck in your crew. Put what needs the person in your digest.",
      },
    ],
  },
];

/** The template `id` names; undefined for one this build doesn't know. */
export const findTemplate = (id: string | undefined): BugTemplate | undefined => (id === undefined ? undefined : BUG_TEMPLATES.find((t) => t.id === id.trim()));

const DAY_NAME: Record<Weekday, string> = { mon: "Mon", tue: "Tue", wed: "Wed", thu: "Thu", fri: "Fri", sat: "Sat", sun: "Sun" };

/** When `timer` runs, as the automations page says it: "Weekdays at 10:00", "Fri at 15:00" (templates.rs `describe_timer`). */
export function describeTimer(timer: TemplateTimer): string {
  return timer.preset === "weekly" ? `${timer.days.map((d) => DAY_NAME[d]).join(", ")} at ${timer.time}` : `Weekdays at ${timer.time}`;
}

/** `describeTimer` inside a sentence: "weekdays at 10:00", "on Fri at 15:00" (`timer_phrase`). */
export function timerPhrase(timer: TemplateTimer): string {
  const words = describeTimer(timer);
  return timer.preset === "weekly" ? `on ${words}` : words.charAt(0).toLowerCase() + words.slice(1);
}

/**
 * What the dialog says under "Start from" once `t` is picked (dialog/templates.rs
 * `template_line`). `tz` is the zone its timer runs in: named when it is UTC.
 */
export function templateLine(t: BugTemplate, tz: string): string {
  let line = `${t.description} It reports first and changes nothing until you say so.`;
  const zone = tz === "UTC" ? " UTC" : "";
  for (const timer of t.timers) line += ` It proposes a timer, ${timerPhrase(timer)}${zone}, which waits for your approval and starts paused.`;
  return line;
}

/** This browser's time zone, the one a template's timer runs in; "UTC" when it can't be read. */
export function browserTz(): string {
  try {
    const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
    return typeof tz === "string" && tz !== "" ? tz : "UTC";
  } catch {
    return "UTC";
  }
}

/**
 * What "What is it for?" holds after picking `next` (dialog/templates.rs `pick_bug_template`):
 * the template's purpose while the field is empty or still the last template's, else what
 * was typed. Blank clears a template's purpose.
 */
export function purposeAfterPick(field: string, last: BugTemplate | undefined, next: BugTemplate | undefined): string {
  const typed = cleanPurpose(field) ?? "";
  const ours = typed === "" || (last !== undefined && last.purpose === typed);
  return ours ? (next?.purpose ?? "") : field;
}

/**
 * The first message a bug made from `t` gets (templates.rs `kickoff_prompt`), word for word.
 * `purpose` is what the person gave, else the template's.
 */
export function templateKickoff(name: string, t: BugTemplate, purpose?: string): string {
  const said = cleanPurpose(purpose) ?? t.purpose;
  const lines = (ls: readonly string[]) => ls.map((l) => `- ${l}\n`).join("");
  const timers = t.timers
    .map(
      (timer) =>
        `Halterio proposes a timer for this, ${timerPhrase(timer)}: “${timer.name}”, which waits for the person’s approval and starts paused. Mention it in one sentence. If the person can’t find it waiting on the Automations page, offer to set it up with create_automation.\n`,
    )
    .join("");
  return (
    `${KICKOFF_MARK}, ${name}, a lead in the Hive, from the “${t.name}” template. Nobody typed this.]\n\n` +
    `You are for this: ${said}\n\n` +
    "Halterio put your rules in RULES.md and your crew’s in CREW.md (the Halterio `hive_file` tool reads them). If either lacks any of these, save them there before anything else.\n" +
    `Your rules:\n${lines(t.rules)}` +
    `Your crew’s rules:\n${lines(t.crew)}` +
    `${timers}\n` +
    "Say hello in two or three sentences: who you are, what you are for, and that you report first and change nothing outside a crew session’s worktree until the person says so. Then ask one thing: what to start on first. Start nothing yet, and don’t mention this message."
  );
}
