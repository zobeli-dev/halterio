// Where a bug lives, and a bug whose computer is away (docs/design/hive.md §4, §6;
// crates/ui/src/shell/hive/host_line.rs and away.rs). Pure.
//
// The browser isn't a computer, so nothing here is "this computer": the bug's place is the
// Cloud computer (the account's only one) or a computer's name. Whether a computer is up is
// what the workspace's presence says; the web app has no Cloud boot state, so a stopped Cloud
// computer is asleep and never "waking".

import { needsPart, withPaused, type BugLine } from "../../lib/model/hive";
import { bugThreads } from "../../lib/model/hive-threads";
import { CAP } from "../../lib/model/types";
import type { DeviceView, SessionView, WorkspaceSnapshot } from "../../lib/model/view";

type Ws = Pick<WorkspaceSnapshot, "byId" | "deviceById">;
/** What `waitingFor` reads: a bug's conversations too (H13). */
type WaitWs = Ws & Pick<WorkspaceSnapshot, "hive" | "hiveThreads">;

/** The account's Cloud computers: Cloud devices that aren't one session's own machine. */
const cloudComputers = (ws: Pick<WorkspaceSnapshot, "deviceById">): DeviceView[] =>
  [...ws.deviceById.values()].filter((d) => d.isCloud && !d.device.capabilities.includes(CAP.cloudSession));

const isCloudComputer = (d: DeviceView | undefined): boolean => d !== undefined && d.isCloud && !d.device.capabilities.includes(CAP.cloudSession);

/** What a computer is called in a line: "the Cloud computer" (the account's only one) or its name (`place`). */
export function place(ws: Pick<WorkspaceSnapshot, "deviceById">, deviceId: string): string {
  const d = ws.deviceById.get(deviceId);
  if (!d) return "another computer";
  if (isCloudComputer(d)) return cloudComputers(ws).length === 1 ? "the Cloud computer" : d.name;
  return d.name;
}

/** "a", "a and b", "a, b and c", "a, b and 2 more". */
function join(places: readonly string[]): string {
  if (places.length <= 1) return places[0] ?? "";
  if (places.length <= 3) return `${places.slice(0, -1).join(", ")} and ${places[places.length - 1]}`;
  return `${places.slice(0, 2).join(", ")} and ${places.length - 2} more`;
}

/** Rust's `str` order, for `others.sort()`. */
const byCodeUnit = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/**
 * Where the bug lives and where its live crew run (`host_line`), with the computer's state
 * beside where it lives when it is away (`host_text`): "Lives on Studio · offline · crew on
 * the Cloud computer".
 */
export function hostLine(ws: Ws, bug: Pick<SessionView, "deviceId" | "id">, crew: readonly Pick<SessionView, "deviceId">[]): string {
  const home = place(ws, bug.deviceId);
  const word = hostWord(ws, bug.deviceId);
  let line = `Lives on ${home}${word !== undefined ? ` · ${word}` : ""}`;
  if (crew.length === 0) return line;
  const others: string[] = [];
  let homeToo = false;
  for (const row of crew) {
    const at = place(ws, row.deviceId);
    if (at === home) homeToo = true;
    else if (!others.includes(at)) others.push(at);
  }
  if (others.length === 0) return `${line} · crew there too`;
  others.sort(byCodeUnit);
  line += ` · crew on ${join([...(homeToo ? [home] : []), ...others])}`;
  return line;
}

/** Why the bug's computer can't be reached now. */
export type Away = { kind: "asleep" | "offline"; computer: string };

/** What a send does meanwhile: a Cloud computer wakes on it; one on the same account runs it when back; one paired over Direct Link only can't be reached. */
export type Reach = "wakesOnSend" | "runsWhenBack" | "unreachable";

/** Whether `deviceId`'s computer is away, and what a send does then (`away`). Undefined while it is up, or with no device list yet. */
export function awayOf(ws: Pick<WorkspaceSnapshot, "deviceById">, deviceId: string): { away: Away; reach: Reach } | undefined {
  if (ws.deviceById.size === 0) return undefined;
  const d = ws.deviceById.get(deviceId);
  if (!d) return { away: { kind: "offline", computer: "another computer" }, reach: "unreachable" };
  if (d.presence === "online" || d.presence === "unknown") return undefined;
  if (d.isCloud) return { away: { kind: d.presence === "asleep" ? "asleep" : "offline", computer: place(ws, deviceId) }, reach: "wakesOnSend" };
  return { away: { kind: "offline", computer: d.name }, reach: d.device.capabilities.includes(CAP.directLinkHost) ? "unreachable" : "runsWhenBack" };
}

/** The word the Overview's host line adds after where the bug lives. */
export function hostWord(ws: Pick<WorkspaceSnapshot, "deviceById">, deviceId: string): string | undefined {
  return awayOf(ws, deviceId)?.away.kind;
}

/** What waits for the bug while its computer is away. */
export interface Waiting {
  /** The person's message is queued for it. */
  message: boolean;
  /** Crew sessions on reachable computers that finished after the bug's last message. */
  reports: number;
}

/**
 * What waits for `bug` (`waiting`): its queued send, and the crew elsewhere that finished since the
 * last message of the lead that started it: the bug's own crew against the bug's, each live
 * conversation's crew (H13) against that conversation's.
 */
export function waitingFor(ws: WaitWs, bug: SessionView): Waiting {
  let reports = finishedSince(ws, bug, bug.deviceId);
  for (const thread of bugThreads(ws, bug.id)) reports += finishedSince(ws, thread, bug.deviceId);
  return { message: bug.sendState === "queued", reports };
}

/** `lead`'s direct crew off the bug's computer (`host`) that finished after its last message (`finished_since`). */
function finishedSince(ws: Ws, lead: SessionView, host: string): number {
  let reports = 0;
  for (const id of lead.sideChats.childIds) {
    const c = ws.byId.get(id);
    if (!c || c.settled || c.deviceId === host) continue;
    if (ws.deviceById.get(c.deviceId)?.presence !== "online") continue;
    if (c.indicator === "working" || c.sortAt <= lead.sortAt) continue;
    reports++;
  }
  return reports;
}

const capitalised = (text: string): string => (text === "" ? text : `${(Array.from(text)[0] ?? "").toUpperCase()}${Array.from(text).slice(1).join("")}`);

/** The row's line while its computer is away (`away_line`): what needs the person stays; the rest says where it is and what waits. */
export function awayLine(line: BugLine, away: Away, waiting: Waiting): BugLine {
  let quiet = away.kind === "asleep" ? `Asleep on ${away.computer}` : `${capitalised(away.computer)} is offline`;
  const reports = waiting.reports === 0 ? undefined : waiting.reports === 1 ? "1 report" : `${waiting.reports} reports`;
  if (waiting.message && reports !== undefined) quiet += ` · your message and ${reports} wait`;
  else if (waiting.message) quiet += " · your message waits";
  else if (reports !== undefined) quiet += waiting.reports === 1 ? ` · ${reports} waits` : ` · ${reports} wait`;
  // When the bug asks a question, the crew's needs ("2 more need you") sit in the quiet part: they still need the person.
  // A paused bug's line has them before "Paused" (`withPaused`).
  const needs = needsPart(line.quiet);
  if (needs !== undefined) quiet = `${needs} · ${quiet}`;
  return { ...(line.attention !== undefined ? { attention: line.attention } : {}), quiet };
}

/** A paused bug whose computer is away: "Paused" first, then the away line; its held count is left out (`away_and_paused`). */
export function awayAndPaused(line: BugLine): BugLine {
  return { ...(line.attention !== undefined ? { attention: line.attention } : {}), quiet: line.quiet !== undefined ? `Paused · ${line.quiet}` : "Paused" };
}

/** What the row's tooltip says happens next (`reach_tooltip`). */
export function reachTooltip(reach: Reach): string {
  switch (reach) {
    case "wakesOnSend":
      return "It wakes when you send it a message or a timer is due.";
    case "runsWhenBack":
      return "What you send runs when it’s back, within a day.";
    case "unreachable":
      return "Messages can’t reach it until it’s back.";
  }
}

/**
 * A listed bug's second line with what its row says beyond its sessions: "Paused · 3
 * waiting" while paused (`with_paused`), and its computer's state when it is away
 * (`away::mark_rows`), then the tooltip of what a send does.
 */
export function rowLine(ws: WaitWs, bug: SessionView, line: BugLine, paused: { held: number } | undefined): { line: BugLine; tooltip?: string } {
  const away = awayOf(ws, bug.deviceId);
  if (!away) return { line: withPaused(line, paused?.held) };
  const marked = awayLine(withPaused(line, paused?.held), away.away, waitingFor(ws, bug));
  return { line: paused ? awayAndPaused(marked) : marked, tooltip: reachTooltip(away.reach) };
}
