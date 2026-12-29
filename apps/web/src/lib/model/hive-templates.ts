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
  /** What a bug like this tells the person, as one would write it (H18): the dialog shows it. */
  example: string;
  /** First jobs, as buttons under the bug's first message (H18): each one line the person could have typed. */
  starters: string[];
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
    example: "Found it: the cart total is read before the coupon is saved (cart.ts, line 88). I can reproduce it every time. The fix is two lines; shall I have it written?",
    starters: [
      "Look through the open issues and pick the three worth investigating first.",
      "Investigate the newest bug report and tell me the cause.",
    ],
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
        prompt: 'Look for open pull requests in your projects that wait on the person’s review (gh pr list --search "review-requested:@me") and that you haven’t reviewed since their last push. Start a crew session for each, at most three at once. If there are none, say so in one line.',
      },
    ],
    example: "#418 is safe to merge once one thing changes: a refund over the order total goes through. I drafted the comment with the line.",
    starters: [
      "Review the pull requests waiting on me.",
      "Propose an outcome: how long pull requests wait for their first review.",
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
        prompt: "Look at the latest runs on each project’s default branch and on the person’s open pull requests (gh run list, gh pr checks). For each failure that is new since your last look, start a crew session to find the cause. If everything passes, say so in one line.",
      },
    ],
    example: "The Safari job failed twice this week on the same test. It is flaky, not your change: it depends on the time zone. A fix is ready to look at.",
    starters: [
      "Look at this week’s failed checks and tell me which are flaky.",
      "Propose an outcome: fewer flaky failures a week, and how you’d measure it.",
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
        prompt: "Draft the notes for everything merged since the last release tag, or bring your draft up to date. Save it as a report and put one line under New in your digest. If nothing merged, say so in one line.",
      },
    ],
    example: "Draft for 2.4 is ready: 6 new things, 9 fixes. I left out 14 changes nobody would notice, listed at the end.",
    starters: [
      "Draft the notes for everything merged since the last release.",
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
    crew: [
      "Read only: change no file, branch or pull request.",
      "Report facts with links: pull requests, failing checks, new issues.",
    ],
    timers: [
      {
        name: "Morning summary",
        preset: "weekdays",
        time: "08:45",
        days: [],
        prompt: "Write this morning’s summary: what merged and what broke since your last one, open pull requests waiting on the person, and anything stuck in your crew. Put what needs the person in your digest.",
      },
    ],
    example: "Two pull requests merged, nothing broke. One thing waits on you: the VAT question on #418, since yesterday noon.",
    starters: [
      "Write today’s summary now, so I can see what it looks like.",
    ],
  },
  {
    id: "qa-tester",
    name: "QA tester",
    description: "Uses the app the way a person would and says what broke.",
    purpose: "I try the person’s app the way its users would, on each pull request I’m given, and report what breaks and how to see it.",
    rules: [
      REPORT_FIRST,
      "Test the change and what sits next to it, in a real run of the app, not only by reading the code.",
      "Say what you tried, on which commit, and what you couldn’t try.",
      "Never report a problem you didn’t see happen; say how to see it, step by step.",
      "Use test accounts and test data only. Never a real customer’s, and never a real payment.",
    ],
    crew: [
      "Start the app from your own worktree and use it: click, type, resize, go back, submit twice.",
      "Keep a screenshot of each problem in your worktree, and name the file in your report.",
      "Report what broke first with its steps, then what works, then what you didn’t get to.",
    ],
    timers: [
      {
        name: "Pull requests to try",
        preset: "weekdays",
        time: "11:00",
        days: [],
        prompt: "Look for open pull requests in your projects that change what a user sees and that you haven’t tried since their last push. Start a crew session for each, at most two at once. If there are none, say so in one line.",
      },
    ],
    example: "#418: checkout works in a phone-size window. Pressing Pay twice charges twice; the steps and a screenshot are in the report.",
    starters: [
      "Try the newest open pull request and tell me what breaks.",
      "Go through the app’s main flow as a new user and list what is confusing or broken.",
    ],
  },
  {
    id: "metric-optimizer",
    name: "Metric optimizer",
    description: "Moves one number, one small change at a time, and keeps what helps.",
    purpose: "I move one number the person cares about: measure it, try one small change at a time and keep only what helps.",
    rules: [
      REPORT_FIRST,
      "Agree on one number first: propose an outcome, and start no work until the person set its goal.",
      "One change at a time, measured before and after the same way. Say how much the number varies on its own.",
      "Keep a change only when it helps by more than that. Write down what didn’t help, so nobody tries it twice.",
      "Never change how the number is measured to make it look better.",
    ],
    crew: [
      "Make one change in your own worktree and measure before and after, more than once.",
      "Never remove a test, a check or a feature to move the number.",
      "Report the change, both measurements and what else it could affect.",
    ],
    timers: [],
    example: "The first page went from 310 KB to 268 KB by loading the editor only when it opens. Two other ideas made no difference; I noted them.",
    starters: [
      "Suggest three numbers in this project worth improving, and how you’d measure each.",
      "Propose an outcome: a shorter test run, and how you’d measure it.",
    ],
  },
  {
    id: "pull-request-shepherd",
    name: "Pull request shepherd",
    description: "Takes open pull requests the last steps to a merge.",
    purpose: "I take the person’s open pull requests the last steps: conflicts, failing checks and answered comments, until each is ready to merge.",
    rules: [
      REPORT_FIRST,
      "Never merge, and never push to a pull request’s branch, until the person says so for that one.",
      "Fix only what stands between it and a merge. Anything larger goes to the person as a question.",
      "Never answer a reviewer in the person’s name: draft the reply and show it.",
      "Leave another person’s pull request alone unless the person asks.",
    ],
    crew: [
      "Work on a copy of the pull request’s branch in your own worktree.",
      "Say which side you kept in each conflict and why.",
      "Report what still stands between the pull request and a merge, the smallest first.",
    ],
    timers: [
      {
        name: "Pull requests to move along",
        preset: "weekdays",
        time: "09:30",
        days: [],
        prompt: 'Look at the person’s open pull requests (gh pr list --author "@me"). For each that is stuck, say on what: a conflict, a failing check, a comment without an answer, no review. Put what needs the person in your digest. If all are moving, say so in one line.',
      },
    ],
    example: "#412 is approved and green, and conflicts with main in one file. I have the resolution ready. Push it?",
    starters: [
      "Look at my open pull requests and tell me what each one is stuck on.",
    ],
  },
  {
    id: "code-reaper",
    name: "Code reaper",
    description: "Finds code nothing uses and removes it, a little at a time.",
    purpose: "I find code, dependencies and flags nothing uses any more, prove it, and propose removing them a little at a time.",
    rules: [
      REPORT_FIRST,
      "Prove nothing uses it before proposing to remove it: callers, configuration, scripts, tests and names built at run time.",
      "Small removals, each on its own, so one can be undone without the others.",
      "Never touch a public API, stored data or a migration without asking.",
      "When you aren’t sure, say what would settle it instead of removing it.",
    ],
    crew: [
      "Remove one thing in your own worktree, then build and run the whole test suite.",
      "Change nothing else while you are there.",
      "Report what went, how you know nothing uses it, and how many lines it was.",
    ],
    timers: [
      {
        name: "Unused code",
        preset: "weekly",
        time: "14:00",
        days: ["wed"],
        prompt: "Look for code, dependencies and flags nothing uses in your projects. Bring at most three, each with how you know. Start no removal until the person picks one. If you find none, say so in one line.",
      },
    ],
    example: "The old export dialog has had no way in since March: 640 lines and one dependency. Everything builds and passes without it.",
    starters: [
      "Find the three largest pieces of code nothing uses, and how you know.",
      "Propose an outcome: fewer unused dependencies, and how you’d count them.",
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
export function purposeAfterPick(field: string, last: Pick<BugTemplate, "purpose"> | undefined, next: Pick<BugTemplate, "purpose"> | undefined): string {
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
