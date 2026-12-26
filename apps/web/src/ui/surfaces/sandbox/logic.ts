// The Sandbox surface's rules: where it is offered, the order of runs, and the words of its
// header and rows. Pure.

import type { SandboxRun } from "../../../lib/backend/apis/sandbox";
import {
  coresText,
  durationText,
  awakeText,
  runChangesText,
  runDuration,
  sandboxStateLabel,
  sizeText,
  type SandboxRunSummary,
  type SessionSandbox,
} from "../../../lib/model/cloud-sandbox";
import { AVAILABLE, HIDDEN, type Availability, type SurfaceContext } from "../types";

/** Offered only for a session that has a sandbox; available while the session's row loads. */
export function sandboxAvailability(context: SurfaceContext): Availability {
  if (context.kind !== "session") return HIDDEN;
  if (!context.session) return AVAILABLE;
  return context.session.sandbox ? AVAILABLE : HIDDEN;
}

/** Live runs first (the newest of them on top), then the rest, newest first. */
export function orderRuns<T extends Pick<SandboxRunSummary, "startedAt" | "endedAt">>(runs: readonly T[]): T[] {
  return [...runs].sort((a, b) => Number(a.endedAt !== undefined) - Number(b.endedAt !== undefined) || b.startedAt - a.startedAt);
}

/** The header's words: the state, the size, how long it has been awake. */
export interface SandboxHeader {
  /** "Running", "Ready", "Stopped"… */
  state: string;
  /** "8 cores, 16 GB". */
  size?: string;
  /** "Awake 1 h 30 min in total". */
  awake?: string;
}

export function sandboxHeader(record: SessionSandbox, hoursUsed?: number | null): SandboxHeader {
  const seconds = hoursUsed !== undefined && hoursUsed !== null ? hoursUsed * 3600 : record.seconds;
  // A deleted sandbox has no size now.
  const size = record.state === "deleted" ? undefined : sizeText(record);
  const awake = awakeText(seconds);
  return { state: sandboxStateLabel(record.state), ...(size ? { size } : {}), ...(awake ? { awake } : {}) };
}

/** A run row's facts after its status: duration, changes, and its size when it differs from now. */
export function runFacts(run: Pick<SandboxRunSummary, "startedAt" | "endedAt" | "durationMs" | "cores" | "background"> & { changedFiles: number | readonly unknown[]; patch?: SandboxRunSummary["patch"] }, nowCores: number | undefined, now: number): string[] {
  const facts: string[] = [];
  if (run.background) facts.push("In the background");
  facts.push(durationText(runDuration(run, now)));
  const changed = typeof run.changedFiles === "number" ? run.changedFiles : run.changedFiles.length;
  const changes = runChangesText({ changedFiles: changed, ...(run.patch ? { patch: run.patch } : {}) });
  if (changes) facts.push(changes);
  if (run.cores !== undefined && nowCores !== undefined && run.cores !== nowCores) {
    const cores = coresText(run.cores);
    if (cores) facts.push(`ran on ${cores}`);
  }
  return facts;
}

/** A host's runs as rows, or the record's own summaries when the host can't be asked. */
export type RunRow = { full: SandboxRun; summary?: undefined } | { full?: undefined; summary: SandboxRunSummary };

export function runRows(full: readonly SandboxRun[] | undefined, record: SessionSandbox | undefined): RunRow[] {
  if (full) return orderRuns(full).map((r) => ({ full: r }));
  return orderRuns(record?.runs ?? []).map((r) => ({ summary: r }));
}

/** What a changed file's kind reads as. */
export function changeLabel(change: string): string {
  switch (change) {
    case "added":
      return "Added";
    case "deleted":
      return "Deleted";
    case "mode":
      return "Mode changed";
    default:
      return "Modified";
  }
}
