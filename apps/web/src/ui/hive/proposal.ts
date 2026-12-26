// A bug's proposal of another bug (docs/design/hive.md §7; crates/ui/src/transcript/
// hive_proposal.rs): the card's words and what "Review and create…" fills the New bug dialog
// with. Pure. Everything on the card came from an agent: it is shown as text, never run, and
// nothing is made until the person presses Create in the dialog.

import { SPECIES, freshSpecies, sortBugs, type Species } from "../../lib/model/hive";
import type { HiveProposalPart } from "../../lib/model/types";
import type { WorkspaceSnapshot } from "../../lib/model/view";
import type { BugPick } from "./logic";
import type { BugPrefill } from "./store";

type Ws = Pick<WorkspaceSnapshot, "byId" | "hive" | "hiveThreads" | "projects">;

/** The card's first line: who proposes (`title_line`). */
export function titleLine(proposer: string | undefined): string {
  const name = proposer?.trim();
  return name ? `${name} proposes a new bug` : "A new bug for the Hive";
}

/** The proposing bug's name: the session's, or its bug's when it is one of a bug's other conversations (`proposer`). */
export function proposer(ws: Ws, chatId: string): string | undefined {
  const bugId = ws.hiveThreads.find((t) => t.sessionId === chatId)?.bugId ?? chatId;
  return ws.byId.get(bugId)?.chat.title;
}

/** "Works in api, web and acme/site", or "No projects picked yet" (`works_in`). */
export function worksIn(names: readonly string[]): string {
  if (names.length === 0) return "No projects picked yet";
  if (names.length === 1) return `Works in ${names[0]}`;
  return `Works in ${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** What the card calls the proposal's projects: their names here, then the unknown ones counted, then the repositories (`place_names`). */
export function placeNames(ws: Pick<Ws, "projects">, p: Pick<HiveProposalPart, "spaceIds" | "githubRepos">): string[] {
  const names: string[] = [];
  let unknown = 0;
  for (const id of p.spaceIds) {
    const project = ws.projects.find((pr) => pr.spaces.some((s) => s.id === id));
    if (!project) unknown++;
    else if (!names.includes(project.name)) names.push(project.name);
  }
  if (unknown === 1) names.push("a project on another computer");
  else if (unknown > 1) names.push(`${unknown} projects on other computers`);
  return [...names, ...p.githubRepos];
}

/** The bug made from a proposal: one in the Hive named `name` (any case) that joined at or after `sinceMs` (`made_bug`). */
export function madeBug(ws: Pick<Ws, "byId" | "hive">, name: string, sinceMs: number): string | undefined {
  const want = name.trim().toLowerCase();
  return sortBugs(ws.hive).find((b) => b.createdAt >= sinceMs && ws.byId.get(b.sessionId)?.chat.title?.trim().toLowerCase() === want)?.sessionId;
}

/**
 * What the New bug dialog starts with (`open_proposed_bug`, `proposal_picks`): the name; the
 * species, or the first face no bug wears when it names none or one this build doesn't know;
 * the purpose; the projects this view knows, then the repositories only while Cloud is on
 * (only a Cloud computer starts in a repository). Unknown ids are left out.
 */
export function proposalPrefill(ws: Ws, p: HiveProposalPart, cloud: boolean): BugPrefill {
  const species = (SPECIES as readonly string[]).includes(p.species ?? "") ? (p.species as Species) : freshSpecies(ws.hive);
  const picks: BugPick[] = [];
  for (const id of p.spaceIds) {
    const project = ws.projects.find((pr) => pr.spaces.some((s) => s.id === id));
    if (project && !picks.some((x) => x.kind === "project" && x.key === project.key)) picks.push({ kind: "project", key: project.key });
  }
  if (cloud) for (const name of p.githubRepos) if (!picks.some((x) => x.kind === "repo" && x.name.toLowerCase() === name.toLowerCase())) picks.push({ kind: "repo", name });
  return { name: p.name, species, purpose: p.purpose ?? "", picks };
}
