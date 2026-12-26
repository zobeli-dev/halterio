// What Settings → Integrations says (IntegrationsSettings.tsx): the same sentences as the
// desktop page (crates/ui/src/settings/integrations.rs), kept pure so tests read them.

import { CLOUD_TARGET, type BotLinearLink, type BotSettings, type BotTask, type BotTaskState } from "../../lib/backend/apis/bot";

/** "Linked as Dana in Zobeli.", a workspace without the app, or how to start. */
export function linearLine(links: readonly BotLinearLink[], available: boolean): string {
  const first = links[0];
  if (!first) return available ? "Connect your Linear workspace, then delegate an issue to Halterio." : "Linear can’t be connected on Halterio’s servers yet.";
  let line =
    first.userName && first.organizationName
      ? `Linked as ${first.userName} in ${first.organizationName}`
      : first.userName
        ? `Linked as ${first.userName}`
        : first.organizationName
          ? `Linked in ${first.organizationName}`
          : "Linked";
  if (links.length > 1) line += ` and ${links.length - 1} more`;
  const missing = links.find((l) => !l.installed);
  if (missing) line += `. Halterio isn’t installed in ${missing.organizationName ?? "that workspace"} yet: a workspace admin connects it here`;
  return `${line}.`;
}

export function githubLine(settings: BotSettings, signInFirst: boolean): string {
  const linked = settings.github.linked;
  if (linked) return `Linked as @${linked.login}. Mention @halterio in an issue or pull request.`;
  if (signInFirst) return "Sign in to GitHub in Halterio first, then link it here.";
  return "Link your GitHub sign-in so your mentions reach your computers.";
}

export type Tone = "neutral" | "success" | "warning" | "danger";

export function stateLabel(state: BotTaskState): { label: string; tone: Tone } {
  switch (state) {
    case "waiting":
      return { label: "Waiting", tone: "neutral" };
    case "delivered":
      return { label: "Starting", tone: "neutral" };
    case "running":
      return { label: "Running", tone: "neutral" };
    case "asking":
      return { label: "Needs you", tone: "warning" };
    case "finished":
      return { label: "Done", tone: "success" };
    case "failed":
      return { label: "Failed", tone: "danger" };
    case "other":
      return { label: "Unknown", tone: "neutral" };
  }
}

/** The computer a task went to, as the page names it. */
export function computerLabel(computer: string, name: (id: string) => string | undefined): string {
  if (computer === CLOUD_TARGET) return "Cloud computer";
  return name(computer) ?? "A computer no longer listed";
}

export interface TargetChoice {
  id: string;
  label: string;
  detail?: string;
}

/** The Cloud computer first, then the account's computers; a saved target no longer listed stays. */
export function targetChoices(current: string, computers: readonly { id: string; name: string }[]): TargetChoice[] {
  const out: TargetChoice[] = [{ id: CLOUD_TARGET, label: "Your Cloud computer", detail: "Default" }];
  for (const c of computers) out.push({ id: c.id, label: c.name.trim() || "Unnamed computer" });
  if (!out.some((c) => c.id === current)) out.push({ id: current, label: "A computer no longer listed" });
  return out;
}

export function targetLine(target: string): string {
  return target === CLOUD_TARGET ? "Your Cloud computer starts when a task arrives, and stops again when it’s idle." : "If that computer is offline for an hour, the task goes to your Cloud computer.";
}

/** "3m ago" from Unix ms (the desktop's `format_last_seen`). */
export function ago(at: number, now: number): string {
  const secs = Math.floor((now - at) / 1000);
  if (secs < 60) return "just now";
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86_400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86_400)}d ago`;
}

export const taskTitle = (task: BotTask): string => task.title.trim() || "Untitled task";

export const NOT_AVAILABLE = "Not available yet. Linear and GitHub tasks come to Halterio soon; this page fills in when they do.";
export const SUBTITLE = "Delegate a Linear issue to Halterio, or mention @halterio on GitHub, and a session picks it up on one of your computers. It answers in the thread and links the pull request.";
