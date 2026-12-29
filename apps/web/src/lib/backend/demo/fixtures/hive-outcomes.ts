// The demo's bugs with an outcome (H20, docs/design/hive.md §10), one for each thing an
// outcome can wait on the person for, besides Checkout's, which is being worked on; and the
// person's own template (H18). Ids are here, not in ../data.ts, so a test can name them.

import { templateKickoff, findTemplate } from "../../../model/hive-templates";
import type { HiveBug } from "../../../model/hive";
import { dayOf, weekOf, type HiveOutcome, type OutcomePoint } from "../../../model/hive-outcome";
import type { OwnTemplate } from "../../../model/hive-own-templates";
import type { Chat, Session, SessionMessageEntry } from "../../../model/types";
import { CLAUDE, DAY, HOUR, MAC, MIN, S, SP_KESTREL, SP_TIDEPOOL } from "../data";

export const O = {
  /** Proposed: its command waits for the person. Made from a template and not spoken to yet, so its first jobs show (H18). */
  flaky: "1d7c3b90-hive-flaky",
  /** Measured, with no goal yet. */
  pageLoad: "2e8d4ca1-hive-page-load",
  /** This week's turns are used. */
  bundle: "3f9e5db2-hive-bundle",
  /** The last three measurements failed. */
  queries: "40af6ec3-hive-queries",
  /** The target is reached. */
  triage: "51b07fd4-hive-triage",
} as const;

const BUGS: readonly { id: string; title: string; species: HiveBug["species"]; hue?: number; spaceId: string; cwd: string; purpose: string; ago: number; said: string }[] = [
  { id: O.flaky, title: "Flaky tests", species: "mantis", spaceId: SP_KESTREL, cwd: "/Users/mara/src/kestrel", purpose: findTemplate("metric-optimizer")?.purpose ?? "", ago: 3 * MIN, said: "I propose counting flaky failures a week." },
  { id: O.pageLoad, title: "Page load", species: "dragonfly", spaceId: SP_KESTREL, cwd: "/Users/mara/src/kestrel", purpose: "Make the first page show sooner", ago: 26 * MIN, said: "The first measurement is in: 3.4 s." },
  { id: O.bundle, title: "Bundle size", species: "beetle", hue: 262, spaceId: SP_TIDEPOOL, cwd: "/Users/mara/src/tidepool-app", purpose: "A smaller download for the app", ago: 70 * MIN, said: "Split the maps screen out of the main bundle." },
  { id: O.queries, title: "Slow queries", species: "firefly", spaceId: SP_KESTREL, cwd: "/Users/mara/src/kestrel", purpose: "No query over 200 ms", ago: 2 * HOUR, said: "The report script moved; I can’t measure until it’s found." },
  { id: O.triage, title: "Triage", species: "beetle", hue: 356, spaceId: SP_TIDEPOOL, cwd: "/Users/mara/src/tidepool-app", purpose: "Every new issue gets a label and an owner", ago: 4 * HOUR, said: "Nothing is left without an owner." },
];
const joined = (ix: number) => 26 * HOUR - ix * HOUR;

export const outcomeChats = (t0: number): Chat[] =>
  BUGS.map((b, ix) => ({
    id: b.id,
    deviceId: MAC,
    spaceId: b.spaceId,
    title: b.title,
    config: CLAUDE,
    cwd: b.cwd,
    branch: "main",
    archived: false,
    roomGen: 2,
    createdAt: t0 - joined(ix),
    lastMessageAt: t0 - b.ago,
    lastSeenAt: t0 - b.ago,
    lastMessagePreview: b.said,
  }));

export const outcomeSessions = (t0: number): Session[] =>
  BUGS.map((b) => ({ chatId: b.id, deviceId: MAC, status: "idle", updatedAt: t0, runningSubagents: 0, lastTurnOutcome: { status: "completed", finishedAt: t0 - b.ago } }));

export const outcomeBugs = (t0: number): HiveBug[] =>
  BUGS.map((b, ix) => ({
    sessionId: b.id,
    species: b.species,
    spaceIds: [],
    githubRepos: [],
    createdAt: t0 - joined(ix),
    purpose: b.purpose,
    ...(b.hue !== undefined ? { hue: b.hue } : {}),
    ...(b.id === O.flaky ? { template: "metric-optimizer" } : {}),
  }));

export function outcomeEntries(t0: number): Record<string, SessionMessageEntry[]> {
  const text = (id: string, role: "user" | "assistant", at: number, body: string): SessionMessageEntry => ({ id, deviceId: MAC, role, createdAt: at, status: "complete", parts: [{ kind: "text", id: `${id}-text`, text: body }] });
  const metric = findTemplate("metric-optimizer");
  const out: Record<string, SessionMessageEntry[]> = {};
  for (const [ix, b] of BUGS.entries()) {
    const at = t0 - joined(ix);
    if (b.id === O.flaky && metric) {
      out[b.id] = [
        text(`${b.id}-1`, "user", at, templateKickoff(b.title, metric)),
        text(`${b.id}-2`, "assistant", at + 12_000, "Hi, I’m Flaky tests. I move one number, one small change at a time, and I report before I change anything. What should I start on first?"),
      ];
      continue;
    }
    out[b.id] = [
      text(`${b.id}-1`, "user", at, `${b.purpose}. Tell me how you’d measure it.`),
      text(`${b.id}-2`, "assistant", t0 - b.ago, b.said),
    ];
  }
  return out;
}

export function demoOutcomes(t0: number): HiveOutcome[] {
  const week = weekOf(dayOf(t0));
  /** One a day, the newest 5 hours ago. */
  const days = (values: readonly number[]): OutcomePoint[] => values.map((value, ix) => ({ at: t0 - 5 * HOUR - (values.length - 1 - ix) * DAY, value }));
  const base = { better: "lower", every: "day", timeoutSecs: 120, proposedAt: t0 - 20 * DAY, turnsUsed: 0, extraTurns: 0, points: [], measuring: false, failures: 0 } as const;
  return [
    {
      ...base,
      points: days([48, 48.4, 47.1, 47.6, 45.9, 46.2, 44.8, 45.1, 43.7, 43.9, 42.6, 42.2, 41.8, 41.2]),
      sessionId: S.lead,
      id: "o-checkout",
      title: "Abandoned checkouts",
      unit: "%",
      status: "active",
      why: "Carts that reached the payment step and never paid, over the last seven days.",
      command: "python scripts/abandoned.py --days 7 --percent",
      baseline: 48,
      target: 35,
      weeklyTurns: 60,
      week,
      turnsUsed: 31,
    },
    {
      ...base,
      points: [],
      sessionId: O.flaky,
      id: "o-flaky",
      title: "Flaky failures a week",
      status: "proposed",
      why: "Counts test runs that failed and then passed with no change in between. It’s what makes people press “run again”.",
      command: "gh run list --workflow tests.yml --limit 200 --json conclusion,headSha,attempt \\\n  | python scripts/flaky.py --days 7 --count",
      timeoutSecs: 180,
      proposedAt: t0 - 3 * MIN,
      suggestedTarget: 5,
      suggestedWeeklyTurns: 40,
    },
    {
      ...base,
      points: days([3.4]),
      sessionId: O.pageLoad,
      id: "o-page-load",
      title: "First page, slowest 5%",
      unit: "s",
      status: "tracking",
      why: "The time until the first page shows for the slowest 5% of visits, from the test run.",
      command: "bun run perf:first-page --percentile 95",
      baseline: 3.4,
      suggestedTarget: 2.5,
      suggestedWeeklyTurns: 30,
    },
    {
      ...base,
      points: days([1840, 1840, 1792, 1792, 1731]),
      sessionId: O.bundle,
      id: "o-bundle",
      title: "App download",
      unit: "KB",
      status: "active",
      command: "bun run build:size --total-kb",
      baseline: 1840,
      target: 1500,
      weeklyTurns: 40,
      week,
      turnsUsed: 40,
    },
    {
      ...base,
      points: days([12, 9, 9]).map((p) => ({ ...p, at: p.at - 3 * DAY })),
      sessionId: O.queries,
      id: "o-queries",
      title: "Queries over 200 ms",
      status: "active",
      command: "python scripts/slow_queries.py --over 200",
      baseline: 12,
      target: 0,
      weeklyTurns: 60,
      week,
      turnsUsed: 12,
      failure: "The command’s last line must be a number. It was “No such file: scripts/slow_queries.py”.",
      failures: 3,
    },
    {
      ...base,
      points: days([64, 71, 78, 86, 93, 95]),
      sessionId: O.triage,
      id: "o-triage",
      title: "Issues with an owner",
      unit: "%",
      better: "higher",
      status: "reached",
      command: "gh issue list --json assignees --limit 500 | python scripts/owned.py",
      baseline: 64,
      target: 95,
      weeklyTurns: 30,
      week,
      turnsUsed: 18,
    },
  ];
}

/** The person's own template, saved from Docs keeper. */
export const demoTemplates = (t0: number): OwnTemplate[] => [
  {
    id: "my-docs-release",
    name: "Release docs",
    description: "Keeps the docs in step with each release.",
    purpose: "I keep the docs in step with each release: a changelog page before the tag, and no page that describes last version’s screens.",
    rules: ["Every release gets a changelog page before the tag.", "Never publish the docs site without my yes."],
    crew: ["Check every command on a page by running it."],
    createdAt: t0 - 2 * DAY,
  },
];
