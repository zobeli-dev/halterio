// The words and choices of "How agents use Cloud" (docs/design/cloud-providers.md §5): the
// most machines agents may run, the warning, and when idle machines stop. The desktop's
// (crates/ui/src/settings/cloud/agent_use.rs), so every app reads the same. Pure.

import { USE_BOUNDS, type UseNumber } from "../../lib/model/cloud-use";
import type { CloudProviders } from "../../lib/model/types";

/** The fields picked from a list; `maxRunning` is typed. */
export type UseChoice = Exclude<UseNumber, "maxRunning">;

const plural = (n: number, one: string): string => `${n} ${n === 1 ? one : `${one}s`}`;

/** "45 minutes", "2 hours", "1 hour 30 minutes". */
export function minutesText(minutes: number): string {
  const [hours, rest] = [Math.floor(minutes / 60), minutes % 60];
  return [hours > 0 ? plural(hours, "hour") : "", rest > 0 ? plural(rest, "minute") : ""].filter(Boolean).join(" ");
}

interface Choice {
  label: string;
  /** What it does, with a number and with "never". */
  note: string;
  never: string;
  offered: readonly number[];
  text: (value: number) => string;
}

const IDLE = [5, 15, 30, 60, 120, 240, 1440];

export const USE_CHOICES: Record<UseChoice, Choice> = {
  warnAt: {
    label: "Warn me when many run",
    note: "Counts every machine that runs in your cloud provider accounts. A warning stops nothing.",
    never: "However many machines run, nothing says so.",
    offered: [2, 3, 5, 8, 12, 16, 50],
    text: (n) => `From ${plural(n, "machine")}`,
  },
  computerIdleMinutes: {
    label: "Stop idle Cloud computers",
    note: "One starts again when you need it.",
    never: "They run, and your provider bills you, until you stop them.",
    offered: IDLE,
    text: (n) => `After ${minutesText(n)}`,
  },
  sandboxIdleMinutes: {
    label: "Stop idle sandboxes",
    note: "Also the machines of Cloud sessions. One starts again when an agent needs it.",
    never: "They and the machines of Cloud sessions run, and your provider bills you, until you stop them.",
    offered: IDLE,
    text: (n) => `After ${minutesText(n)}`,
  },
  deleteStoppedDays: {
    label: "Delete stopped sandboxes",
    note: "Their build caches go with them. The sessions’ files aren’t affected.",
    never: "Halterio keeps them until you or their session deletes them. Your provider may delete them sooner.",
    offered: [1, 3, 7, 14, 30, 90, 365],
    text: (n) => `After ${plural(n, "day")}`,
  },
};

export const choiceText = (key: UseChoice, value: number | null): string => (value === null ? "Never" : USE_CHOICES[key].text(value));

/** The values to pick from, "never" last. One set elsewhere to another number is among them. */
export function choicesFor(key: UseChoice, current: number | null): (number | null)[] {
  const { offered } = USE_CHOICES[key];
  const all = current === null || offered.includes(current) ? offered : [...offered, current].sort((a, b) => a - b);
  return [...all, null];
}

/** What the sign-ins row says, by the providers connected that have some. */
export function signInWords(list: CloudProviders | undefined): { title: string; on: string; off: string } {
  const from = (list?.connections ?? []).flatMap((c) => list?.providers.find((p) => p.id === c.provider && p.agentsUrl !== undefined) ?? []);
  const one = from.length === 1 ? from[0] : undefined;
  const whose = one?.name ?? "cloud provider";
  const on = `New ones get your Claude Code and Codex sign-ins, GitHub and secrets from ${one?.name ?? "your cloud provider"}.`;
  return {
    title: `Start Cloud computers with my ${whose} sign-ins`,
    on: one?.agentsHint !== undefined ? `${on} ${one.agentsHint}` : on,
    off: `New ones get nothing from your ${whose} account. Sign in to agents on each one.`,
  };
}

/** What "At most" starts at when it is picked first. */
export const FIRST_MAXIMUM = 4;

/** The typed maximum; undefined for one the edge wouldn't take. */
export function parseMaximum(typed: string): number | undefined {
  const [least, most] = USE_BOUNDS.maxRunning;
  const n = /^\d{1,4}$/.test(typed.trim()) ? Number(typed.trim()) : NaN;
  return n >= least && n <= most ? n : undefined;
}
