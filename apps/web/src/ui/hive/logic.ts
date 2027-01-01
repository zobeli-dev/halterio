// The Hive in the web app: what the section lists and what the dialog decides. Pure; the
// desktop's crates/ui/src/shell/hive.rs (`hive_rows`) and shell/hive/dialog.rs
// (`plan_new_bug`, `home_line`), adapted to a browser, which isn't a computer: where the
// desktop prefers "this computer", the web app prefers one that is online.

import type { NewSessionTarget } from "../../lib/backend/backend";
import { bugLine, bugStatus, crewRank, CREW_SHOWN, sortBugs, type BugLine, type HiveBug, type HomeFile, type Species } from "../../lib/model/hive";
import { reportFor, reportLine, reportPullRequest } from "../../lib/model/hive-done";
import type { ChatIndicator, GithubRepo, Space } from "../../lib/model/types";
import { chatTitle, formatTimeAgo, keepsOutcomes, type DeviceView, type ProjectView, type SessionView, type WorkspaceSnapshot } from "../../lib/model/view";
import { bugThreads, isThread, threadBug, threadTitle } from "../../lib/model/hive-threads";
import { preview as handoffPreview } from "../../lib/model/hive-handoff";
import { digestOnly } from "./needs";
import { openLines } from "./bugNeeds";
import { outcomeNeed } from "../../lib/model/hive-outcome";
import { safeUrl } from "../../lib/url";

/** A bug's stored preview, a hand-off read as "From <title>: …" (H16; a newer host already stores it so). */
const rowPreview = (text: string | undefined): string | undefined => (text === undefined ? undefined : (handoffPreview(text) ?? text));
import { rowLine } from "./where";

// ───────────────────────────── the section ─────────────────────────────

export interface CrewRow {
  chatId: string;
  title: string;
  status: ChatIndicator;
  /** "Running", "Needs you", "Failed", "Done"; undefined for an idle one, which shows `age`. */
  age: string;
  /** Where it runs (the Overview's host line). */
  deviceId: string;
}

export interface BugRow {
  chatId: string;
  species: Species;
  /** Its face's colour, when the person picked one (H18). */
  hue?: number;
  name: string;
  /** What the face's dot says: the crew's need comes first. */
  status: ChatIndicator;
  line: BugLine;
  /** What a send does while its computer is away (away.rs `reach_tooltip`). */
  tooltip?: string;
  age: string;
  /** Its other conversations (H13), the oldest first; at most `THREADS_SHOWN`. */
  threads: ThreadRow[];
  /** Its crew, the ones that need the person first; at most `CREW_SHOWN`. */
  crew: CrewRow[];
  /** How many more it has. */
  more: number;
}

/** A bug's name: its session's title. */
export const bugName = (s: Pick<SessionView, "chat">): string => (s.chat.title !== undefined && s.chat.title.trim() !== "" ? chatTitle(s.chat) : "New bug");

/** A crew session's title: a side chat titles itself on its first turn; until then its preview, or a placeholder. */
export const crewTitle = (s: SessionView): string => {
  const title = s.chat.title?.trim();
  if (title) return title;
  const preview = s.chat.lastMessagePreview?.trim();
  return preview ? preview.split(/\s+/).join(" ") : "New side chat";
};

/** A bug's live crew: waiting on an answer, then failed, lead; the rest most recent first. */
export function crewOf(ws: Pick<WorkspaceSnapshot, "byId">, chatId: string): SessionView[] {
  const bug = ws.byId.get(chatId);
  if (!bug) return [];
  const crew: SessionView[] = [];
  for (const id of bug.sideChats.childIds) {
    const s = ws.byId.get(id);
    if (s && !s.settled) crew.push(s);
  }
  return crew.sort((a, b) => crewRank(a.indicator) - crewRank(b.indicator) || b.sortAt - a.sortAt);
}

/** A bug lists this many of its conversations under it (threads.rs `THREADS_SHOWN`). */
export const THREADS_SHOWN = 3;

/** One of a bug's other conversations, as its row and its Overview list it. */
export interface ThreadRow {
  chatId: string;
  title: string;
  status: ChatIndicator;
  age: string;
}

/** The crew of `bugId` and of its conversations, as one crew: waiting first, then the most recent (threads.rs `crew_union`). */
export function crewUnion(ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, bugId: string): SessionView[] {
  const threads = bugThreads(ws, bugId);
  if (threads.length === 0) return crewOf(ws, bugId);
  const all = [...crewOf(ws, bugId), ...threads.flatMap((t) => crewOf(ws, t.id))];
  return all.sort((a, b) => crewRank(a.indicator) - crewRank(b.indicator) || b.sortAt - a.sortAt);
}

/** The conversation a crew session belongs to, when one of the bug's other conversations started it: its title (`crew_conversation`). */
export function crewConversation(ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, crewId: string): string | undefined {
  const parent = ws.byId.get(crewId)?.chat.parentChatId;
  if (parent === undefined || threadBug(ws, parent) === undefined) return undefined;
  const s = ws.byId.get(parent);
  return s ? threadTitle(s) : undefined;
}

export function crewRow(s: SessionView, now: number): CrewRow {
  return { chatId: s.id, title: crewTitle(s), status: s.indicator, age: formatTimeAgo(s.sortAt, now), deviceId: s.deviceId };
}

/**
 * The bugs whose session this view knows, are listed (not settled, not snoozed, not
 * orphaned) and match the project filter, the oldest first (shell/hive.rs `hive_rows`).
 */
export function hiveRows(
  ws: Pick<WorkspaceSnapshot, "hive" | "hiveThreads" | "hiveOutcomes" | "byId" | "deviceById" | "now">,
  projectKey?: string,
  scope: "summary" | "all" = "summary",
): BugRow[] {
  const rows: BugRow[] = [];
  for (const bug of sortBugs(ws.hive)) {
    const s = ws.byId.get(bug.sessionId);
    if (!s || !s.topLevel || s.settled || s.snoozed || !s.active) continue;
    if (projectKey !== undefined && s.projectKey !== projectKey) continue;
    // H13: its conversations and their crew count with it (threads.rs `rollup`).
    const threads = bugThreads(ws, s.id);
    const crew = { live: s.sideChats.total, needsYou: s.sideChats.needsYou, running: s.sideChats.running };
    for (const t of threads) {
      crew.live += t.sideChats.total + 1;
      crew.needsYou += t.sideChats.needsYou;
      crew.running += t.sideChats.running;
      // The web's `running` leaves out the ones that wait (CrewCount), so a waiting
      // conversation only needs you; the desktop's rollup counts it in both and
      // bug_line_with takes it out again.
      if (t.indicator === "awaitingInput") crew.needsYou += 1;
      else if (t.indicator === "working") crew.running += 1;
    }
    const all = crewUnion(ws, s.id);
    // Its digest's lines that still ask (H19), less the ones that stand for a crew session
    // already waiting (needs.rs `digest_only`), and what its outcome asks (H20).
    const digest =
      digestOnly(
        openLines(bug, ws.now).items,
        all.map((c) => crewRow(c, ws.now)),
      ) + (outcomeNeed(ws.hiveOutcomes.find((o) => o.sessionId === s.id), ws.now) ? 1 : 0);
    const { line, tooltip } = rowLine(ws, s, bugLine(s.indicator, crew, rowPreview(s.chat.lastMessagePreview), digest), bug.paused === true ? { held: bug.held ?? 0 } : undefined);
    rows.push({
      chatId: s.id,
      species: bug.species,
      ...(bug.hue !== undefined ? { hue: bug.hue } : {}),
      name: bugName(s),
      status: bugStatus(s.indicator, crew, digest),
      line,
      ...(tooltip !== undefined ? { tooltip } : {}),
      age: formatTimeAgo(s.sortAt, ws.now),
      threads: (scope === "all" ? threads : threads.slice(0, THREADS_SHOWN)).map((t) => ({ chatId: t.id, title: threadTitle(t), status: t.indicator, age: formatTimeAgo(t.sortAt, ws.now) })),
      crew: (scope === "all" ? all : all.slice(0, CREW_SHOWN)).map((c) => crewRow(c, ws.now)),
      // The crew beyond those shown and the conversations beyond those shown (hive.rs `hive_rows`).
      more: scope === "all" ? 0 : Math.max(0, all.length - CREW_SHOWN) + Math.max(0, threads.length - THREADS_SHOWN),
    });
  }
  return rows;
}

/** The bugs whose session this view knows, the oldest first, but `chatId`: where "Move to the Hive" can move `chatId` (crew.rs `crew_choices`). Empty for a session that can't join a crew: a side chat, a bug, a settled session. */
export function crewChoices(ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, chatId: string): { chatId: string; name: string; species: Species; hue?: number }[] {
  const s = ws.byId.get(chatId);
  // A bug's conversation (H13) can't join a crew.
  if (!s || !s.topLevel || s.settled || ws.hive.some((b) => b.sessionId === chatId) || isThread(ws, chatId)) return [];
  return sortBugs(ws.hive)
    .filter((b) => b.sessionId !== chatId)
    .flatMap((b) => {
      const bug = ws.byId.get(b.sessionId);
      return bug && bug.topLevel ? [{ chatId: bug.id, name: bugName(bug), species: b.species, ...(b.hue !== undefined ? { hue: b.hue } : {}) }] : [];
    });
}

/** The bug whose crew `chatId` is in, if it is in one (crew.rs `crew_lead_of`). */
export function crewLeadOf(ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, chatId: string): string | undefined {
  const parent = ws.byId.get(chatId)?.chat.parentChatId;
  if (parent === undefined) return undefined;
  // H13: a crew session one of its conversations started is the bug's crew too.
  return ws.hive.some((b) => b.sessionId === parent) ? parent : threadBug(ws, parent);
}

/** What a crew row's menu offers, in menu order (crew_menu.rs `crew_actions`). Stop only while it runs or waits on an answer. */
export type CrewAction = "openBeside" | "openAlone" | "message" | "stop" | "release" | "settle";

export function crewActions(status: ChatIndicator): CrewAction[] {
  return ["openBeside", "openAlone", "message", ...(status === "working" || status === "awaitingInput" ? (["stop"] as const) : []), "release", "settle"];
}

export const CREW_ACTION_LABEL: Record<CrewAction, string> = {
  openBeside: "Open beside",
  openAlone: "Open as its own session",
  message: "Message",
  stop: "Stop",
  release: "Release from crew",
  settle: "Settle",
};

// ───────────────────────────── Done (H9) ─────────────────────────────

/** One settled crew session as the Overview's Done block draws it (done.rs `DoneRow`). */
export interface DoneRow {
  chatId: string;
  title: string;
  /** The first line of its report; undefined when no report was kept. */
  line?: string;
  /** Its pull request: the URL and the chip's text ("#412 · merged"). */
  pullRequest?: { url: string; label: string };
  age: string;
}

/** The chip's text for pull request `number` in `state`: an open one is just its number. */
const chip = (number: number, state?: "open" | "closed" | "merged"): string => (state === "merged" ? `#${number} · merged` : state === "closed" ? `#${number} · closed` : `#${number}`);

/** `bugId`'s settled crew, the newest first, with what its home's listing says of each (done.rs `done_rows`). */
export function doneOf(ws: Pick<WorkspaceSnapshot, "byId" | "now" | "hiveThreads">, bugId: string, files: readonly HomeFile[] | undefined): DoneRow[] {
  const bug = ws.byId.get(bugId);
  if (!bug) return [];
  // H13: the crew a conversation of the bug started is the bug's crew too, a settled
  // conversation's included, as nothing else lists it (done.rs `done_rows`).
  const parents = [bugId, ...ws.hiveThreads.filter((t) => t.bugId === bugId).map((t) => t.sessionId)];
  const settled = [...new Set(parents)].flatMap((parent) =>
    (ws.byId.get(parent)?.sideChats.childIds ?? []).flatMap((id) => {
      const s = ws.byId.get(id);
      return s && s.settled && s.chat.parentChatId === parent ? [s] : [];
    }),
  );
  settled.sort((a, b) => b.sortAt - a.sortAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  return settled.map((s) => {
    const report = files ? reportFor(files, s.id)?.preview : undefined;
    const own = s.pullRequest;
    const fromReport = own === undefined && report !== undefined ? reportPullRequest(report) : undefined;
    const picked = own
      ? { url: own.url, label: chip(own.number, own.state) }
      : fromReport
        ? { url: fromReport.url, label: fromReport.number !== undefined ? chip(fromReport.number) : "Pull request" }
        : undefined;
    // W-03: any account device writes this url; only http(s) becomes a link.
    const safe = picked ? safeUrl(picked.url) : undefined;
    const pullRequest = picked && safe ? { url: safe, label: picked.label } : undefined;
    const line = report !== undefined ? reportLine(report) : undefined;
    return { chatId: s.id, title: crewTitle(s), ...(line !== undefined ? { line } : {}), ...(pullRequest ? { pullRequest } : {}), age: formatTimeAgo(s.sortAt, ws.now) };
  });
}

/** A session that could join the Hive: top-level, not settled, not a bug yet (shell/hive.rs `hive_candidate`). */
export function hiveCandidate(ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, chatId: string | undefined): string | undefined {
  const s = chatId !== undefined ? ws.byId.get(chatId) : undefined;
  if (!s || !s.topLevel || s.settled || ws.hive.some((b) => b.sessionId === s.id) || isThread(ws, s.id)) return undefined;
  return s.id;
}

// ───────────────────────────── the dialog ─────────────────────────────

/** What the projects menu lists and a bug works in: a project (every checkout of a repository) or a GitHub repository no project covers. */
export type BugPick = { kind: "project"; key: string } | { kind: "repo"; name: string };

export const samePick = (a: BugPick, b: BugPick): boolean =>
  a.kind === "project" ? b.kind === "project" && a.key === b.key : b.kind === "repo" && a.name.toLowerCase() === b.name.toLowerCase();

export interface PickRow {
  pick: BugPick;
  name: string;
  /** Where the project is. */
  note?: string;
}

export interface PlanInput {
  projects: readonly ProjectView[];
  deviceById: ReadonlyMap<string, DeviceView>;
  /** Halterio Cloud is on: the account has a Cloud computer. */
  cloud: boolean;
  /** The GitHub repositories Cloud can clone, when known. */
  cloudRepos?: readonly GithubRepo[];
}

/** Where a new bug's session starts. */
export type Home = { kind: "cloud"; spaceId?: string; githubRepo?: string } | { kind: "device"; deviceId: string; spaceId: string };

export interface BugPlan {
  home: Home;
  /** The pick the session starts in. */
  homePick: BugPick;
  /** The other projects and repositories, as the row keeps them. */
  spaceIds: string[];
  githubRepos: string[];
}

const isCloudDevice = (input: PlanInput, deviceId: string): boolean => input.deviceById.get(deviceId)?.isCloud === true;

/** A computer a session can start on with a plain create: not one of Cloud's own. */
function plainDevice(input: PlanInput, deviceId: string): boolean {
  const d = input.deviceById.get(deviceId);
  return d !== undefined && d.canHost && !d.isCloud;
}

/** The checkouts of project `key`: online computers' first. */
function members(input: PlanInput, key: string): Space[] {
  const project = input.projects.find((p) => p.key === key);
  if (!project) return [];
  const online = (s: Space) => input.deviceById.get(s.deviceId)?.presence === "online";
  return [...project.spaces].sort((a, b) => Number(online(b)) - Number(online(a)));
}

/** The projects, one row each, by name; GitHub repositories follow with `repoRows`. */
export function projectRows(input: Pick<PlanInput, "projects" | "deviceById">): PickRow[] {
  return input.projects
    .map((p) => {
      const names = [...new Set(p.spaces.map((s) => input.deviceById.get(s.deviceId)?.name).filter((n): n is string => n !== undefined))];
      const note = names.length === 0 ? undefined : names.length <= 2 ? names.join(", ") : `${names.length} computers`;
      return { pick: { kind: "project", key: p.key } as BugPick, name: p.name, ...(note !== undefined ? { note } : {}) };
    })
    .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
}

/** The GitHub repositories Cloud reaches that no project covers, newest push first: only while Cloud is on. */
export function repoRows(input: PlanInput): PickRow[] {
  if (!input.cloud || !input.cloudRepos) return [];
  const covered = new Set<string>();
  for (const p of input.projects) {
    if (p.githubRepo) covered.add(p.githubRepo.toLowerCase());
    for (const s of p.spaces) if (s.githubRepo) covered.add(s.githubRepo.toLowerCase());
  }
  return input.cloudRepos
    .filter((r) => !covered.has(r.fullName.toLowerCase()))
    .sort((a, b) => b.pushedAt - a.pushedAt || a.fullName.localeCompare(b.fullName))
    .map((r) => ({ pick: { kind: "repo", name: r.fullName }, name: r.fullName }));
}

/** Rows whose name matches every word of `query`. */
export function matching(rows: readonly PickRow[], query: string): PickRow[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...rows];
  return rows.filter((r) => words.every((w) => r.name.toLowerCase().includes(w)));
}

/** What a pick is called, or for one this view no longer lists, what is left of it. */
export function pickName(input: Pick<PlanInput, "projects">, pick: BugPick): string {
  if (pick.kind === "repo") return pick.name;
  return input.projects.find((p) => p.key === pick.key)?.name ?? "A project that’s gone";
}

/** The checkout of project `key` a bug on `deviceId` lists: that computer's, else any. */
function listedSpace(input: PlanInput, key: string, deviceId: string | undefined): string | undefined {
  const all = members(input, key);
  return (all.find((s) => s.deviceId === deviceId) ?? all[0])?.id;
}

/** Whether Cloud reaches a checkout: its GitHub repository is one Cloud can clone. */
const cloudReaches = (input: PlanInput, s: Space): boolean =>
  s.githubRepo !== undefined && (input.cloudRepos ?? []).some((r) => r.fullName.toLowerCase() === s.githubRepo?.toLowerCase());

/**
 * Where a new bug with these picks lives, and what it lists (dialog.rs `plan_new_bug`).
 * With Cloud on it is the Cloud computer, in the first pick Cloud can reach. Otherwise
 * (Cloud off, or it reaches none of them) it is a computer that is online, in the first
 * pick one has a checkout of, else the computer that holds the first project. Undefined:
 * nothing to start in.
 */
export function planNewBug(input: PlanInput, picks: readonly BugPick[]): BugPlan | undefined {
  const onCloud = (pick: BugPick): Home | undefined => {
    if (pick.kind === "repo") return { kind: "cloud", githubRepo: pick.name };
    const reached = members(input, pick.key).filter((s) => cloudReaches(input, s));
    // A checkout already on a Cloud computer runs there.
    const space = reached.find((s) => isCloudDevice(input, s.deviceId)) ?? reached[0];
    return space ? { kind: "cloud", spaceId: space.id } : undefined;
  };
  const onDevice = (pick: BugPick, online: boolean): Home | undefined => {
    if (pick.kind !== "project") return undefined;
    const space = members(input, pick.key).find((s) => plainDevice(input, s.deviceId) && (!online || input.deviceById.get(s.deviceId)?.presence === "online"));
    return space ? { kind: "device", deviceId: space.deviceId, spaceId: space.id } : undefined;
  };
  const first = (home: (pick: BugPick) => Home | undefined): [number, Home] | undefined => {
    for (let i = 0; i < picks.length; i++) {
      const found = home(picks[i] as BugPick);
      if (found) return [i, found];
    }
    return undefined;
  };
  const found = (input.cloud ? first(onCloud) : undefined) ?? first((p) => onDevice(p, true)) ?? first((p) => onDevice(p, false));
  if (!found) return undefined;
  const [homeIx, home] = found;
  const device = home.kind === "device" ? home.deviceId : undefined;
  const spaceIds: string[] = [];
  const githubRepos: string[] = [];
  picks.forEach((pick, i) => {
    if (i === homeIx) return;
    if (pick.kind === "project") {
      const id = listedSpace(input, pick.key, device);
      if (id !== undefined) spaceIds.push(id);
    } else githubRepos.push(pick.name);
  });
  return { home, homePick: picks[homeIx] as BugPick, spaceIds, githubRepos };
}

/** The other projects of an existing bug, from its picks: the checkout on its own computer when there is one. */
export function listedFor(input: PlanInput, picks: readonly BugPick[], deviceId: string): { spaceIds: string[]; githubRepos: string[] } {
  const spaceIds: string[] = [];
  const githubRepos: string[] = [];
  for (const pick of picks) {
    if (pick.kind === "project") {
      const id = listedSpace(input, pick.key, deviceId);
      if (id !== undefined) spaceIds.push(id);
    } else githubRepos.push(pick.name);
  }
  return { spaceIds, githubRepos };
}

/** An existing bug's row as picks, and the project ids this view doesn't know (kept as they are when it is saved). */
export function picksOf(input: Pick<PlanInput, "projects">, bug: Pick<HiveBug, "spaceIds" | "githubRepos">): { picks: BugPick[]; kept: string[] } {
  const picks: BugPick[] = [];
  const kept: string[] = [];
  for (const id of bug.spaceIds) {
    const project = input.projects.find((p) => p.spaces.some((s) => s.id === id));
    if (!project) kept.push(id);
    else if (!picks.some((p) => p.kind === "project" && p.key === project.key)) picks.push({ kind: "project", key: project.key });
  }
  for (const name of bug.githubRepos) if (!picks.some((p) => samePick(p, { kind: "repo", name }))) picks.push({ kind: "repo", name });
  return { picks, kept };
}

/** One line under the picker: where the bug will live (dialog.rs `home_line`). */
export function homeLine(input: PlanInput, plan: BugPlan): string {
  if (plan.home.kind === "cloud") return "It lives on your Cloud computer, so you reach it from any of your devices.";
  const place = input.deviceById.get(plan.home.deviceId)?.name ?? "that computer";
  const reach = " Your other computers reach it while that one is on.";
  return input.cloud ? `Cloud can’t reach ${pickName(input, plan.homePick)}, so it lives on ${place}.${reach}` : `It lives on ${place}.${reach}`;
}

/** The session the plan starts: `createSession`'s target. */
export function planTarget(plan: BugPlan): NewSessionTarget {
  if (plan.home.kind === "cloud") {
    return plan.home.spaceId !== undefined ? { kind: "cloud", spaceId: plan.home.spaceId } : { kind: "cloud", ...(plan.home.githubRepo !== undefined ? { githubRepo: plan.home.githubRepo } : {}) };
  }
  return { kind: "project", spaceId: plan.home.spaceId, checkout: { kind: "current" } };
}

/** The trigger's text: what is picked. */
export function pickSummary(names: readonly string[], isNew: boolean): { text: string; placeholder: boolean } {
  if (names.length === 0) return { text: isNew ? "Choose a project" : "None", placeholder: true };
  if (names.length === 1) return { text: names[0] as string, placeholder: false };
  return { text: `${names[0]} + ${names.length - 1} more`, placeholder: false };
}

/** The bug `chatId` is, or is a conversation of (H13): its session's row and its name. A crew session is itself. */
export function talksTo(ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, chatId: string): { bug: HiveBug; name: string } | undefined {
  const id = ws.byId.get(chatId)?.bug ? chatId : threadBug(ws, chatId);
  const view = id !== undefined ? ws.byId.get(id) : undefined;
  return view?.bug ? { bug: view.bug, name: bugName(view) } : undefined;
}

/** The row whose face stands for `chatId` in its header (H19); the same object while nothing about it changed. */
export const bugFace = (ws: Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads">, chatId: string): HiveBug | undefined => talksTo(ws, chatId)?.bug;

/** Whether "Save as template…" is offered: `home`, the engine that would keep it, keeps templates (save_template.rs `offered`). */
export const keepsTemplates = (ws: Pick<WorkspaceSnapshot, "deviceById">, home: string | null): boolean => home !== null && keepsOutcomes(ws.deviceById.get(home));
