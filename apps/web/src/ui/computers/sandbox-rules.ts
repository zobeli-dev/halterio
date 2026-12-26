// What the Computers page shows of the agents in the cloud and the sandboxes they control
// (docs/design/cloud-sandboxes.md §10.5, §10.7): under each computer, its agents that are
// working, waiting on the person, or have a sandbox, newest activity first, each with its
// sandboxes (the session's first, then the ones its agent added by name); then the
// sandboxes the edge lists whose session this app can't see, so nothing that costs money
// is hidden. Pure.

import type { AccountSandbox, AccountSandboxes } from "../../lib/backend/apis/sandbox";
import { edgeSandboxBusy } from "../../lib/backend/apis/sandbox";
import type { AgentUse } from "../../lib/model/cloud-use";
import { allSandboxes, awakeText, durationText, sandboxBusy, sandboxStateLabel, sizeText, type SessionSandbox } from "../../lib/model/cloud-sandbox";
import { agentName, type SessionView } from "../../lib/model/view";

/** A sandbox row's actions: the account-wide calls, which work while the host sleeps. */
export type SandboxAction = "stop" | "start" | "delete";

export interface SandboxRowView {
  /** The edge's id, when the edge lists it: the actions need it. */
  id?: string;
  /** The session it belongs to, when this app can open it. */
  sessionId?: string;
  /** Its name, for one the session added beside its first. */
  name?: string;
  /** "Running", "Ready", "Stopped", "Creating sandbox…". */
  state: string;
  /** A spinner while something happens. */
  busy: boolean;
  tone: "running" | "error" | "muted";
  /** The command of the run going now. */
  running?: string;
  /** "8 cores, 16 GB". */
  size?: string;
  /** "Awake 1 h 30 min in total". */
  awake?: string;
  /** The record's or the edge's one line about what failed. */
  error?: string;
  /** The cloud provider it runs at, when the edge says. */
  provider?: string;
  actions: SandboxAction[];
}

export interface AgentRow {
  session: SessionView;
  /** "Claude Code · Opus 4.5". */
  agent: string;
  /** "Working 4 min", "Waiting on you", "Done". */
  status: string;
  tone: "running" | "needs" | "error" | "muted";
  working: boolean;
  /** Its sandboxes: the first, then the named ones in the order the session added them. */
  sandboxes: SandboxRowView[];
}

/** An orphan: a sandbox the edge lists whose session this app doesn't have. */
export interface OtherSandbox extends SandboxRowView {
  title: string;
  hostName?: string;
}

// ───────────────────────────── words ─────────────────────────────

/** "claude-opus-4-5" → "Opus 4.5", "gpt-5.1-codex" → "GPT-5.1 Codex", "composer-1" → "Composer 1". */
export function modelShortName(id: string | null | undefined): string | undefined {
  if (!id) return undefined;
  const parts = id.replace(/^claude-/, "").split("-");
  const out: string[] = [];
  for (const part of parts) {
    const last = out[out.length - 1];
    if (/^\d+$/.test(part) && last !== undefined && /\d$/.test(last)) out[out.length - 1] = `${last}.${part}`;
    else if (/^gpt$/i.test(part)) out.push("GPT");
    else if (/^\d/.test(part) && last === "GPT") out[out.length - 1] = `GPT-${part}`;
    else out.push(part.charAt(0).toUpperCase() + part.slice(1));
  }
  return out.join(" ");
}

export function agentLine(session: SessionView): string {
  const config = session.chat.config;
  const agent = agentName(config?.harness ?? session.harness ?? "agent");
  const model = modelShortName(config?.model);
  return model ? `${agent} · ${model}` : agent;
}

export function agentStatus(session: SessionView, now: number): Pick<AgentRow, "status" | "tone" | "working"> {
  switch (session.nativeIndicator) {
    case "working": {
      const since = session.session?.startedAt;
      return { status: since !== undefined ? `Working ${durationText(now - since)}` : "Working", tone: "running", working: true };
    }
    case "awaitingInput":
      return { status: "Waiting on you", tone: "needs", working: false };
    case "errored":
      return { status: "Stopped with an error", tone: "error", working: false };
    default:
      return { status: "Done", tone: "muted", working: false };
  }
}

const EDGE_LABEL: Record<string, string> = {
  provisioning: "Creating sandbox…",
  starting: "Starting sandbox…",
  ready: "Ready",
  stopping: "Stopping sandbox…",
  stopped: "Stopped",
  deleting: "Deleting sandbox…",
  error: "Couldn’t start",
};

/** How an edge state reads on a row without a record. */
export const edgeStateLabel = (state: string): string => EDGE_LABEL[state] ?? "Sandbox";

/** What the account-wide calls can do to a sandbox in this edge state. */
export function edgeActions(edge: Pick<AccountSandbox, "state"> | undefined): SandboxAction[] {
  if (!edge || edgeSandboxBusy(edge.state)) return [];
  if (edge.state === "ready") return ["stop", "delete"];
  return ["start", "delete"];
}

/** One sandbox row from what is known: the session's record and the edge's view. */
export function sandboxRow(record: SessionSandbox | undefined, edge: AccountSandbox | undefined): SandboxRowView {
  const edgeBusy = edge !== undefined && edgeSandboxBusy(edge.state);
  // While the edge moves it (starting, stopping, deleting) its word wins: the page polls it.
  const liveRun = edgeBusy ? undefined : record?.run && record.run.endedAt === undefined ? record.run : edge?.run && edge.run.endedAt === undefined && edge.state === "ready" ? edge.run : undefined;
  // Stopped or started from here (or a phone), the session's host hears of it at its next
  // run. The row's buttons follow the edge, so its state does.
  const behind = edge !== undefined && ((record?.state === "idle" && edge.state === "stopped") || (record?.state === "stopped" && edge.state === "ready"));
  let state: string;
  let busy: boolean;
  let tone: SandboxRowView["tone"];
  if (record && !edgeBusy && !behind) {
    state = record.state === "running" || liveRun ? "Running" : sandboxStateLabel(record.state);
    busy = sandboxBusy(record.state) || liveRun !== undefined;
    tone = record.state === "error" ? "error" : liveRun ? "running" : "muted";
  } else if (edge) {
    state = liveRun ? "Running" : edgeStateLabel(edge.state);
    busy = edgeBusy || liveRun !== undefined;
    tone = edge.state === "error" ? "error" : liveRun ? "running" : "muted";
  } else {
    state = "Sandbox";
    busy = false;
    tone = "muted";
  }
  const size = edge && edge.size.vcpu > 0 ? sizeText({ cores: edge.size.vcpu, memoryGb: edge.size.memoryGb }) : record ? sizeText(record) : undefined;
  const seconds = Math.max(record?.seconds ?? 0, edge?.seconds ?? 0);
  const error = (record?.state === "error" ? record.message : undefined) ?? (edge?.state === "error" ? edge.error : undefined);
  const name = record?.name ?? edge?.name;
  const awake = awakeText(seconds);
  return {
    ...(edge ? { id: edge.id } : {}),
    ...(record ? { sessionId: record.sessionId } : edge ? { sessionId: edge.sessionId } : {}),
    ...(name !== undefined ? { name } : {}),
    state,
    busy,
    tone,
    ...(liveRun ? { running: liveRun.command } : {}),
    ...(size ? { size } : {}),
    ...(awake ? { awake } : {}),
    ...(error ? { error } : {}),
    ...(edge?.provider !== undefined ? { provider: edge.provider } : {}),
    actions: edgeActions(edge),
  };
}

// ───────────────────────────── grouping ─────────────────────────────

export interface CloudPicture {
  /** deviceId → its agents, newest activity first. */
  agents: Map<string, AgentRow[]>;
  /** The edge's sandboxes whose session isn't in this app's list. */
  others: OtherSandbox[];
  /** "3 sandboxes running"; undefined when sandboxes aren't offered. */
  summary?: string;
  /** How many may run, for a Cloud computer's sandbox switch. */
  room?: string;
}

/**
 * How many sandboxes may run, in a sentence: the person's own maximum, or none. An edge from
 * before that setting (no `use`) has caps: "Up to 16 run at once, 8 for one session." One from
 * before several per session says no `sessionLimit` (one each), and the second half is left out.
 */
export function sandboxRoomText({ limit, sessionLimit }: Pick<AccountSandboxes, "limit" | "sessionLimit">, use?: Pick<AgentUse, "maxRunning">): string {
  if (use) return use.maxRunning === null ? "Agents start as many as they need." : `You let agents run at most ${use.maxRunning} at once.`;
  return sessionLimit > 1 ? `Up to ${limit} run at once, ${sessionLimit} for one session.` : `Up to ${limit} run at once.`;
}

/** The edge's states of a sandbox that runs, and is billed for. */
const RUNS: ReadonlySet<string> = new Set(["provisioning", "starting", "ready"]);

/**
 * "3 sandboxes running"; with an older edge's cap, "3 of 16 sandboxes running". Without a
 * cap the edge's `running` counts the machines of Cloud sessions too, so the rows are counted.
 */
export function runningText(account: Pick<AccountSandboxes, "running" | "limit"> & { sandboxes: readonly { state: string }[] }, use?: Pick<AgentUse, "maxRunning">): string {
  if (!use) return `${account.running} of ${account.limit} sandboxes running`;
  const running = account.sandboxes.filter((s) => RUNS.has(s.state)).length;
  return running === 0 ? "No sandboxes running" : `${running} ${running === 1 ? "sandbox" : "sandboxes"} running`;
}

/** "Fix CI", or "Fix CI · shard-3" for a sandbox the session added by name. */
export const sandboxTitle = (sessionTitle: string, name: string | undefined): string => (name === undefined ? sessionTitle : `${sessionTitle} · ${name}`);

/**
 * A session's sandboxes as rows: each of its record's (deleted ones left out) with the
 * edge's view of it, then views of the session's the record doesn't know (yet, or any more:
 * one being deleted shows while the edge lists it). The first one ahead of the named ones.
 * `listed`: the edge did answer with its list, or that nothing is left.
 */
function sessionSandboxes(session: SessionView, list: readonly AccountSandbox[], used: Set<string>, listed: boolean): SandboxRowView[] {
  const rows: { row: SandboxRowView; first: boolean }[] = [];
  const records = session.sandbox ? allSandboxes(session.sandbox) : [];
  for (const record of records) {
    const edge = list.find((v) => !used.has(v.id) && (record.sandboxId === v.id || (record.sandboxId === undefined && v.sessionId === session.id && v.name === record.name)));
    if (edge) used.add(edge.id);
    // A deleted sandbox's record (kept a day so the session can say so) is no sandbox here:
    // it costs nothing and has nothing to stop. While the edge still lists it (deleting),
    // the edge's row shows.
    if (record.state === "deleted") {
      if (edge) rows.push({ row: sandboxRow(undefined, edge), first: edge.name === undefined });
      continue;
    }
    // At rest and no longer at the edge: deleted from here or a phone, or kept long enough.
    // Its session's host hears of it later. A new one is busy first, and polled then, so the
    // edge's list has it by the time it is idle.
    if (listed && !edge && record.sandboxId !== undefined && (record.state === "idle" || record.state === "stopped" || record.state === "error")) continue;
    rows.push({ row: sandboxRow(record, edge), first: record.name === undefined });
  }
  for (const view of list) {
    if (used.has(view.id) || view.sessionId !== session.id) continue;
    used.add(view.id);
    rows.push({ row: sandboxRow(undefined, view), first: view.name === undefined });
  }
  // Stable: the first ahead, the named ones in the order they came.
  return [...rows.filter((r) => r.first), ...rows.filter((r) => !r.first)].map((r) => r.row);
}

/**
 * Group the account's sessions and sandboxes by computer. On a Cloud computer (`cloud`) an
 * agent shows when it works, waits on the person, or has a sandbox; on the person's own
 * computers only when it has a sandbox. Settled sessions show only for a sandbox.
 */
export function cloudPicture(input: { sessions: readonly SessionView[]; cloud: ReadonlySet<string>; sandboxes?: AccountSandboxes; use?: AgentUse; now: number }): CloudPicture {
  const list = input.sandboxes?.available ? input.sandboxes.sandboxes : [];
  const known = new Set<string>();
  const agents = new Map<string, AgentRow[]>();
  for (const session of input.sessions) {
    const sandboxes = sessionSandboxes(session, list, known, input.sandboxes?.available === true || input.sandboxes?.nothingLeft === true);
    const status = agentStatus(session, input.now);
    const active = !session.settled && (session.nativeIndicator === "working" || session.nativeIndicator === "awaitingInput");
    const show = sandboxes.length > 0 || (input.cloud.has(session.deviceId) && active);
    if (!show) continue;
    const row: AgentRow = { session, agent: agentLine(session), ...status, sandboxes };
    const rows = agents.get(session.deviceId);
    if (rows) rows.push(row);
    else agents.set(session.deviceId, [row]);
  }
  for (const rows of agents.values()) rows.sort((a, b) => b.session.sortAt - a.session.sortAt || (a.session.id < b.session.id ? -1 : 1));
  const others: OtherSandbox[] = list
    .filter((s) => !known.has(s.id))
    .sort((a, b) => (b.run?.startedAt ?? b.createdAt) - (a.run?.startedAt ?? a.createdAt))
    .map((s) => ({ ...sandboxRow(undefined, s), title: sandboxTitle(s.sessionTitle ?? "A session this browser can’t see", s.name), ...(s.hostName ? { hostName: s.hostName } : {}) }));
  const offered = input.sandboxes?.available === true && input.sandboxes.limit > 0;
  return { agents, others, ...(offered && input.sandboxes ? { summary: runningText(input.sandboxes, input.use), room: sandboxRoomText(input.sandboxes, input.use) } : {}) };
}
