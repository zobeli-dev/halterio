// The new-session canvas's pure rules: which projects and computers the pickers list and
// in what order, which computer a project runs on by default, what the checkout chip
// offers, and the target a first send creates. Tested in logic.test.ts.

import type { NewSessionTarget } from "../../lib/backend/backend";
import type { CloudComputer, CloudProviders, GithubRepo, RepoRef } from "../../lib/model/types";
import { checkoutLabel, checkoutPlan, groupOf, type CheckoutKind, type DeviceView, type ProjectView, type SessionView } from "../../lib/model/view";

import { computersOffered, connectionTo, connectionsFor, providerName } from "../computers/provider-rules";

// ───────────────────────────── the canvas's live line ─────────────────────────────

export interface CanvasSummary {
  running: number;
  needYou: number;
  /** The session that has waited longest in Needs you: "N need you" opens it. */
  oldestNeedingYou?: string;
}

/**
 * "3 running · 2 need you" under the composer (docs/design/halterio-identity.md §8), by
 * the sidebar's own attention groups, over the rows it lists (top-level, not settled, not
 * snoozed away) for its project filter (`projectKey`, as `buildSidebar` takes it; undefined
 * for all projects), like the desktop's canvas_summary.rs. Needs you is the desktop's
 * (attention_nav.rs): asking for input, failed, or finished and not seen yet, and a parent
 * whose side chat waits on an answer.
 */
export function canvasSummary(
  sessions: readonly Pick<SessionView, "id" | "topLevel" | "settled" | "snoozed" | "active" | "groupIndicator" | "sortAt" | "projectKey">[],
  projectKey?: string,
): CanvasSummary {
  let running = 0;
  let needYou = 0;
  let oldest: { id: string; at: number } | undefined;
  for (const s of sessions) {
    if (!s.topLevel || s.settled || s.snoozed || !s.active) continue;
    if (projectKey !== undefined && s.projectKey !== projectKey) continue;
    const group = groupOf(s.groupIndicator);
    if (group === 1) running++;
    else if (group === 0) {
      needYou++;
      if (!oldest || s.sortAt < oldest.at) oldest = { id: s.id, at: s.sortAt };
    }
  }
  return { running, needYou, oldestNeedingYou: oldest?.id };
}

// ───────────────────────────── projects ─────────────────────────────

/** A query can pick a result, never an action like "New project" unless the user highlights it. */
export function pickerCursor(
  choices: readonly { id: string; pinned?: boolean; checked?: boolean }[],
  query: string,
  highlighted: string | undefined,
): number {
  const explicit = choices.findIndex((row) => row.id === highlighted);
  if (explicit >= 0) return explicit;
  if (query.trim()) return choices.findIndex((row) => !row.pinned);
  const checked = choices.findIndex((row) => row.checked);
  return checked >= 0 || !choices.length ? checked : 0;
}

/** Projects with the most recently used first; ones with no session yet keep their own order after them. */
export function orderProjects(projects: readonly ProjectView[], sessions: readonly Pick<SessionView, "projectKey" | "sortAt" | "active">[]): ProjectView[] {
  const lastUsed = new Map<string, number>();
  for (const s of sessions) {
    if (!s.active) continue;
    const at = lastUsed.get(s.projectKey);
    if (at === undefined || s.sortAt > at) lastUsed.set(s.projectKey, s.sortAt);
  }
  return projects
    .map((project, index) => ({ project, index, at: lastUsed.get(project.key) }))
    .sort((a, b) => (b.at ?? -Infinity) - (a.at ?? -Infinity) || a.index - b.index)
    .map((row) => row.project);
}

/** Case-insensitive match on the name, the GitHub repository and the folder. */
export function matchesProject(project: Pick<ProjectView, "name" | "githubRepo" | "space">, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (q === "") return true;
  return [project.name, project.githubRepo ?? "", project.space.path].some((text) => text.toLowerCase().includes(q));
}

/** The picker's second line for a project: where it lives. */
export function projectHint(project: Pick<ProjectView, "spaces">, deviceName: (deviceId: string) => string | undefined): string {
  const names = [...new Set(project.spaces.map((s) => deviceName(s.deviceId)).filter((n): n is string => n !== undefined))];
  if (names.length === 0) return "";
  return names.length <= 2 ? names.join(", ") : `${names.length} computers`;
}

/** The stored choice: a key, `""` for "No project", `null` for none made yet. */
export function resolveProject(projects: readonly ProjectView[], choice: string | null): ProjectView | undefined {
  if (choice === "") return undefined;
  return projects.find((p) => p.key === choice) ?? (choice === null ? projects[0] : undefined);
}

// ───────────────────────────── GitHub repositories ─────────────────────────────

/** The stored project choice for a GitHub repository that is not a project yet. */
export const GITHUB_CHOICE = "github:";
export const githubChoice = (fullName: string): string => `${GITHUB_CHOICE}${fullName}`;
export const githubChoiceRepo = (choice: string | null): string | undefined => (choice?.startsWith(GITHUB_CHOICE) ? choice.slice(GITHUB_CHOICE.length) : undefined);

/** The GitHub repositories of the projects there are, lowercased. */
function coveredRepos(projects: readonly Pick<ProjectView, "githubRepo" | "spaces">[]): Set<string> {
  const covered = new Set<string>();
  for (const p of projects) {
    if (p.githubRepo !== undefined) covered.add(p.githubRepo.toLowerCase());
    for (const s of p.spaces) if (s.githubRepo !== undefined) covered.add(s.githubRepo.toLowerCase());
  }
  return covered;
}

/** The project that already covers a GitHub repository (case-insensitive), if any. */
export function projectForRepo<P extends Pick<ProjectView, "githubRepo" | "spaces">>(projects: readonly P[], fullName: string): P | undefined {
  const want = fullName.toLowerCase();
  return projects.find((p) => coveredRepos([p]).has(want));
}

/** The picker's GitHub section: repositories no project covers yet, newest push first, matching the query. */
export function githubRows(repos: readonly GithubRepo[], projects: readonly Pick<ProjectView, "githubRepo" | "spaces">[], query = ""): GithubRepo[] {
  const covered = coveredRepos(projects);
  const q = query.trim().toLowerCase();
  return repos
    .filter((r) => !covered.has(r.fullName.toLowerCase()) && (q === "" || r.fullName.toLowerCase().includes(q)))
    .sort((a, b) => b.pushedAt - a.pushedAt || a.fullName.localeCompare(b.fullName));
}

// ───────────────────────────── computers ─────────────────────────────

export interface ComputerRow {
  /** The device id, or the Cloud computer's id while it is not paired. */
  id: string;
  device?: DeviceView;
  name: string;
  isCloud: boolean;
  /** The Cloud computer's own id (`cc-…`), when the account's list has it. */
  cloudComputerId?: string;
  /** A Cloud computer that is not online: sending starts it (`start`: provisioning, starting, stopped, not paired) or wakes it (`wake`: asleep). */
  boot?: "start" | "wake";
  /** What sending there needs first: it can be chosen, and the message stays in the composer until then. */
  gate?: CloudGate;
  /** "Online", "Asleep", "Starting…", "Offline", or why it cannot be chosen. */
  hint?: string;
  /** Why it cannot be chosen, as a sentence for the tooltip and screen readers. */
  disabled?: string;
}

/** Cloud needs the person: no cloud provider is connected, or the one a computer is at must be connected again. */
export type CloudGate = { kind: "connect" } | { kind: "reconnect"; provider: string };

/** Why the message wasn't sent, and the button that leads on. */
export function gateText(gate: CloudGate): { text: string; action: string } {
  if (gate.kind === "connect") return { text: "Cloud runs in your own account at a cloud provider. Connect one to send this.", action: "Connect a cloud provider" };
  return { text: `This Cloud computer can’t start until you reconnect ${gate.provider}.`, action: `Reconnect ${gate.provider}` };
}

export interface ComputerInput {
  devices: readonly DeviceView[];
  project: Pick<ProjectView, "name" | "spaces"> | undefined;
  /** The project is a GitHub repository (`owner/name`) that is on no computer yet: only Cloud can run it. */
  githubOnly?: string;
  /** Cloud computers from the account, to show the ones that are not paired yet and their state. */
  cloudComputers?: readonly CloudComputer[];
  /** The connected cloud providers. Undefined = unknown: nothing stands in the way. */
  providers?: CloudProviders;
}

const STARTING = "Starting…";
const ASLEEP = "Asleep — wakes when you send";

/** A Cloud computer's hint and whether sending must start or wake it first, from the account's list and its presence. */
function cloudHint(computer: CloudComputer | undefined, presence: DeviceView["presence"] | undefined): { hint: string; boot?: "start" | "wake"; unavailable?: boolean } {
  switch (computer?.state) {
    case "provisioning":
    case "starting":
      return { hint: STARTING, boot: "start" };
    // A stopped machine boots again ("Starting Cloud computer"); only one that is asleep is woken.
    case "stopped":
      return { hint: ASLEEP, boot: "start" };
    case "stopping":
      return { hint: "Stopping…", boot: "start" };
    case "updating":
      return { hint: "Updating…", boot: "start" };
    case "deleting":
      return { hint: "Removing…", unavailable: true };
    case "error":
      return { hint: "Unavailable", unavailable: true };
  }
  if (presence === "online") return { hint: "Online" };
  if (presence === undefined) return { hint: "Connects when you send", boot: "start" };
  return { hint: ASLEEP, boot: "wake" };
}

/**
 * The "Run on" rows (pickers/run_on.rs): Cloud computers first, then the computers that
 * are online, then the ones that are not. A computer that cannot run this session is
 * listed but disabled, with the reason.
 *
 * A device is a Cloud computer when the workspace says so (`DeviceView.isCloud`) or when
 * the account's Cloud list names it: a Cloud computer registers as a plain Linux device.
 * A Cloud computer that is not up yet (starting, asleep, not paired) can be chosen: the
 * home engine starts it when the session is sent. Only one in `error` or being removed
 * cannot. With no cloud provider connected and no Cloud computer, one row stands for Cloud.
 */
export function computerRows({ devices, project, githubOnly, cloudComputers = [], providers }: ComputerInput): ComputerRow[] {
  const cloud: ComputerRow[] = [];
  const local: ComputerRow[] = [];
  const byDevice = new Map(cloudComputers.filter((c) => c.deviceId !== undefined).map((c) => [c.deviceId as string, c]));
  const cloudRow = (row: ComputerRow, computer: CloudComputer | undefined): ComputerRow => {
    const { hint, boot, unavailable } = cloudHint(computer, row.device?.presence);
    if (unavailable) return { ...row, hint, disabled: `${row.name} isn’t available right now.` };
    // One that is up needs nothing of its provider; one that must start does.
    if (boot && computer?.provider !== undefined && connectionTo(providers, computer.provider)?.status === "needsReconnect") {
      const provider = providerName(providers, computer.provider);
      return { ...row, hint: `Reconnect ${provider}`, boot, gate: { kind: "reconnect", provider } };
    }
    return { ...row, hint, ...(boot ? { boot } : {}) };
  };

  for (const device of devices) {
    if (!device.canHost) continue;
    const computer = byDevice.get(device.id);
    if (device.isCloud || computer) {
      cloud.push(cloudRow({ id: device.id, device, name: device.name, isCloud: true, ...(computer ? { cloudComputerId: computer.id } : {}) }, computer));
      continue;
    }
    const row: ComputerRow = { id: device.id, device, name: device.name, isCloud: false };
    const hasProject = !project || project.spaces.some((s) => s.deviceId === device.id);
    if (device.presence === "offline") Object.assign(row, { hint: "Offline", disabled: `${device.name} is offline.` });
    else if (githubOnly !== undefined) Object.assign(row, { hint: "Only on GitHub", disabled: `${githubOnly} is only on GitHub. Run it on a Cloud computer.` });
    else if (!hasProject) Object.assign(row, { hint: "Project not here", disabled: `${project?.name ?? "This project"} isn’t on ${device.name}. Add its folder there first.` });
    else if (device.presence === "online") row.hint = "Online";
    local.push(row);
  }
  // Cloud computers the home engine is not paired with yet: the home engine pairs them when the session is sent.
  const known = new Set(devices.map((d) => d.id));
  for (const computer of cloudComputers) {
    if (computer.deviceId !== undefined && known.has(computer.deviceId)) continue;
    cloud.push(cloudRow({ id: computer.id, name: computer.name, isCloud: true, cloudComputerId: computer.id }, computer));
  }
  const connectable = providers?.available === true && computersOffered(providers);
  if (cloud.length === 0 && connectable && connectionsFor(providers, "computers").length === 0) {
    cloud.push({ id: "cloud", name: "Cloud", isCloud: true, hint: "Connect a cloud provider", gate: { kind: "connect" } });
  }
  const rank = (r: ComputerRow) => (r.disabled ? 1 : 0);
  local.sort((a, b) => rank(a) - rank(b));
  return [...cloud, ...local];
}

/**
 * What to remember for a chosen row. A Cloud computer is remembered by its device id and
 * its own id (`dev|cc-…`): the device id matches before the Cloud list has loaded, its own
 * id once it pairs under a new device id.
 */
export const choiceOf = (r: ComputerRow): string => {
  if (!r.isCloud || r.cloudComputerId === undefined) return r.id;
  return r.device ? `${r.device.id}|${r.cloudComputerId}` : r.cloudComputerId;
};

/** A row matches a stored choice by its id, its device id or its Cloud computer's id. */
export function isChoice(r: ComputerRow, remembered: string | null): boolean {
  if (remembered === null) return false;
  return remembered.split("|").some((id) => id !== "" && (r.id === id || r.device?.id === id || r.cloudComputerId === id));
}

/** A stored choice that names a Cloud computer (`choiceOf`). */
export const isCloudChoice = (remembered: string | null): boolean => remembered !== null && remembered.split("|").some((id) => id.startsWith("cc-"));

/**
 * The computer a new session runs on: the remembered one when it can be used, else the
 * first usable computer (a local one before Cloud), else the remembered or first row so
 * the chip can say why not.
 */
export function pickComputer(rows: readonly ComputerRow[], remembered: string | null, opts: { cloudLoading?: boolean } = {}): ComputerRow | undefined {
  const usable = rows.filter((r) => !r.disabled);
  // A remembered Cloud computer can't be told from a plain device until the Cloud list is
  // in: wait for it rather than send to another computer.
  if (opts.cloudLoading && isCloudChoice(remembered) && !usable.some((r) => r.isCloud && isChoice(r, remembered))) return undefined;
  return (
    usable.find((r) => isChoice(r, remembered)) ??
    usable.find((r) => !r.isCloud && r.device?.presence === "online") ??
    usable.find((r) => !r.isCloud) ??
    usable[0] ??
    rows.find((r) => isChoice(r, remembered)) ??
    rows.find((r) => !r.isCloud) ??
    rows[0]
  );
}

// ───────────────────────────── checkout and branch ─────────────────────────────

export interface CheckoutOption {
  kind: CheckoutKind;
  label: string;
  description: string;
  disabled?: string;
}

/** The checkout menu: where the session works. "Cloud" moves it to a Cloud computer. `cloudOffered`: one can be added. */
export function checkoutOptions(picked: RepoRef | undefined, rows: readonly ComputerRow[], cloudOffered = true): CheckoutOption[] {
  const local = rows.some((r) => !r.isCloud && !r.disabled);
  const cloud = rows.some((r) => r.isCloud && !r.disabled);
  const noLocal = local ? undefined : "None of your computers with this project is online.";
  const none = cloudOffered ? "You have no Cloud computer yet. Add one on the Computers page." : "Cloud isn’t available for this account yet.";
  const noCloud = cloud ? undefined : rows.some((r) => r.isCloud) ? (rows.find((r) => r.isCloud)?.disabled ?? "No Cloud computer is available.") : none;
  return [
    { kind: "local", label: checkoutLabel("local", picked), description: picked?.worktreePath !== undefined ? "Work in the worktree this branch already has" : "Work in the project folder as it is", disabled: noLocal },
    { kind: "newWorktree", label: checkoutLabel("newWorktree", picked), description: picked ? `A fresh worktree on a new branch off ${picked.name}` : "A fresh worktree on a new branch", disabled: noLocal },
    { kind: "cloud", label: checkoutLabel("cloud", picked), description: "Clone the project on a Cloud computer", disabled: noCloud },
  ];
}

/** The ref a new session starts from: the picked one while it still exists, else the current branch. */
export function pickedRef(refs: readonly RepoRef[] | undefined, name: string | undefined): RepoRef | undefined {
  if (!refs) return undefined;
  return refs.find((r) => r.name === name) ?? refs.find((r) => r.current);
}

/** Refs for a query, current first, then local branches, then remote ones. */
export function filterRefs(refs: readonly RepoRef[], query: string): RepoRef[] {
  const q = query.trim().toLowerCase();
  const rank = (r: RepoRef) => (r.current ? 0 : r.name.startsWith("origin/") ? 2 : 1);
  return refs
    .map((ref, index) => ({ ref, index }))
    .filter(({ ref }) => q === "" || ref.name.toLowerCase().includes(q))
    .sort((a, b) => rank(a.ref) - rank(b.ref) || a.index - b.index)
    .map(({ ref }) => ref);
}

// ───────────────────────────── the target ─────────────────────────────

export interface TargetInput {
  project: Pick<ProjectView, "space" | "spaces" | "gitDetected"> | undefined;
  /** A GitHub repository (`owner/name`) that is no project yet: cloned on the Cloud computer. */
  githubRepo?: string;
  computer: ComputerRow | undefined;
  /** "local" or "newWorktree"; ignored on Cloud. */
  kind: Exclude<CheckoutKind, "cloud">;
  picked: RepoRef | undefined;
}

/** What `createSession` is asked for, or undefined when no computer is chosen. */
export function sessionTarget({ project, githubRepo, computer, kind, picked }: TargetInput): NewSessionTarget | undefined {
  if (!computer) return undefined;
  if (computer.isCloud) {
    // Paired: its device id. Not paired yet: its own id, and the home engine pairs it.
    const on = computer.device ? { computerDeviceId: computer.device.id } : computer.cloudComputerId !== undefined ? { cloudComputerId: computer.cloudComputerId } : undefined;
    if (!on) return undefined;
    if (!project && githubRepo !== undefined) return { kind: "cloud", githubRepo, branch: picked?.name, ...on };
    // The computer's own checkout when it has one, else one that knows its GitHub repository to clone.
    const own = computer.device ? project?.spaces.find((s) => s.deviceId === computer.device?.id) : undefined;
    const space = project ? (own ?? project.spaces.find((s) => s.githubRepo !== undefined) ?? project.space) : undefined;
    return { kind: "cloud", spaceId: space?.id, branch: project?.gitDetected ? picked?.name : undefined, ...on };
  }
  if (!computer.device || githubRepo !== undefined) return undefined;
  const deviceId = computer.device.id;
  const space = project?.spaces.find((s) => s.deviceId === deviceId);
  if (!space) return project ? undefined : { kind: "none", deviceId };
  return { kind: "project", spaceId: space.id, checkout: project?.gitDetected ? checkoutPlan(kind, picked) : { kind: "current" } };
}

/** Why the first send cannot happen yet, as a sentence; undefined when it can. */
export function blockedReason(opts: { loaded: boolean; computer: ComputerRow | undefined; rows: readonly ComputerRow[]; target: NewSessionTarget | undefined; cloudLoading?: boolean }): string | undefined {
  if (!opts.loaded || (opts.cloudLoading && !opts.computer)) return "Loading your computers…";
  if (opts.rows.length === 0) return "No computers yet. Sign in to Halterio on a computer to run agents there.";
  if (!opts.computer) return "Choose a computer to run on.";
  if (opts.computer.disabled) return opts.computer.disabled;
  // Sending says what it needs, and keeps the message.
  if (opts.computer.gate) return undefined;
  if (!opts.target) return "Choose a computer that has this project.";
  return undefined;
}

// ───────────────────────────── folder browser ─────────────────────────────

/** The separator a host path uses. */
const separator = (path: string): string => (path.includes("\\") && !path.includes("/") ? "\\" : "/");

export function joinPath(base: string, name: string): string {
  const sep = separator(base);
  return base.endsWith(sep) ? `${base}${name}` : `${base}${sep}${name}`;
}

/** The folder above, or undefined at a root (`/`, `C:\`). */
export function parentPath(path: string): string | undefined {
  const sep = separator(path);
  const trimmed = path.length > 1 && path.endsWith(sep) ? path.slice(0, -1) : path;
  const at = trimmed.lastIndexOf(sep);
  if (at < 0) return undefined;
  if (at === 0) return trimmed.length > 1 ? sep : undefined;
  const parent = trimmed.slice(0, at);
  // `C:` → `C:\`
  return /^[A-Za-z]:$/.test(parent) ? (trimmed.length > parent.length + 1 ? `${parent}${sep}` : undefined) : parent;
}

/** Breadcrumbs for a path: each segment with the path it leads to. */
export function pathCrumbs(path: string): { label: string; path: string }[] {
  const sep = separator(path);
  const crumbs: { label: string; path: string }[] = [];
  let acc = "";
  const parts = path.split(sep);
  parts.forEach((part, i) => {
    if (i === 0) {
      acc = part === "" ? sep : part;
      crumbs.push({ label: part === "" ? sep : part, path: /^[A-Za-z]:$/.test(part) ? `${part}${sep}` : acc });
      return;
    }
    if (part === "") return;
    acc = acc.endsWith(sep) ? `${acc}${part}` : `${acc}${sep}${part}`;
    crumbs.push({ label: part, path: acc });
  });
  return crumbs;
}
