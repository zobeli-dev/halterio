// The rules behind the Computers page: what a Cloud computer's state reads as, which
// actions it offers, and what adding one allows. Ported from crates/ui/src/settings/cloud.rs
// and crates/proto/src/cloud.rs. Pure.

import type { CloudComputer, CloudComputers, CloudConnection, MachineSize } from "../../lib/model/types";
import { cloudComputerCanUpdate } from "../../lib/model/view";
import { own } from "../../lib/own";
import { orList } from "./provider-rules";

// ───────────────────────────── a Cloud computer ─────────────────────────────

const STATE_LABEL: Record<string, string> = {
  provisioning: "Setting up…",
  starting: "Starting…",
  updating: "Updating Halterio…",
  stopping: "Stopping…",
  deleting: "Deleting…",
  stopped: "Stopped",
  ready: "Running",
  error: "Needs attention",
};

/** How a Cloud computer's row reads its state (cloud.rs `computer_state_label_for`). */
export const computerStateLabel = (state: string): string => own(STATE_LABEL, state) ?? "Unknown";

/** A lifecycle step is in flight: nothing can be asked of it until it ends. */
export const computerBusy = (state: string): boolean => state === "provisioning" || state === "starting" || state === "updating" || state === "stopping" || state === "deleting";

export type StateTone = "success" | "neutral" | "warning" | "danger";

export const computerStateTone = (state: string): StateTone => (state === "ready" ? "success" : state === "error" ? "danger" : computerBusy(state) ? "warning" : "neutral");

export type ComputerAction = "connect" | "update" | "stop" | "start" | "delete";

export const ACTION_LABEL: Record<ComputerAction, string> = { connect: "Connect", update: "Update", stop: "Stop", start: "Start", delete: "Delete" };

/** The state a row shows while this page's own call for `action` is pending and the list has not caught up. */
export const PENDING_LABEL: Record<ComputerAction, string> = {
  connect: "Connecting…",
  update: STATE_LABEL.updating as string,
  stop: STATE_LABEL.stopping as string,
  start: STATE_LABEL.starting as string,
  delete: STATE_LABEL.deleting as string,
};

export interface ComputerActions {
  /** Shown in order. Empty while a step is in flight. */
  actions: ComputerAction[];
  /** The one filled button of the row; the rest are quiet. */
  main?: ComputerAction;
}

/**
 * What a Cloud computer offers (cloud.rs `render_computers`):
 *   - running and not paired with the home computer: Connect (main);
 *   - running behind the latest release: Update (main unless Connect is);
 *   - running: Stop;
 *   - stopped, or failed: Start (main), unless deleting is what failed: then Delete is;
 *   - anything not mid-step: Delete.
 */
export function computerActions(computer: Pick<CloudComputer, "state" | "version" | "failedAction">, ctx: { paired: boolean; latestVersion?: string }): ComputerActions {
  if (computerBusy(computer.state)) return { actions: [] };
  const actions: ComputerAction[] = [];
  let main: ComputerAction | undefined;
  const ready = computer.state === "ready";
  const stopped = computer.state === "stopped" || computer.state === "error";
  if (ready && !ctx.paired) {
    actions.push("connect");
    main = "connect";
  }
  if (cloudComputerCanUpdate(computer, ctx.latestVersion)) {
    actions.push("update");
    main ??= "update";
  }
  if (ready) actions.push("stop");
  if (stopped) {
    actions.push("start");
    main = computer.state === "error" && computer.failedAction === "delete" ? "delete" : "start";
  }
  actions.push("delete");
  return { actions, main };
}

const FAILED: Record<string, string> = {
  start: "Couldn’t start this Cloud computer.",
  wake: "Couldn’t start this Cloud computer.",
  stop: "Couldn’t stop this Cloud computer.",
  update: "Couldn’t update this Cloud computer.",
  delete: "Couldn’t delete this Cloud computer.",
  provision: "Couldn’t set up this Cloud computer.",
  create: "Couldn’t set up this Cloud computer.",
  add: "Couldn’t set up this Cloud computer.",
  enable: "Couldn’t set up this Cloud computer.",
};

/** Typewriter apostrophes inside words become curly ones; a missing full stop is added. */
function tidy(text: string): string {
  const t = text.trim().replace(/(\w)'(\w)/g, "$1’$2");
  return /[.!?…]$/.test(t) ? t : `${t}.`;
}

/** The sentence for a Cloud computer in `error`: the step that failed, then the edge's reason. */
export function computerError(computer: Pick<CloudComputer, "state" | "error" | "failedAction">): string | undefined {
  if (computer.state !== "error") return undefined;
  const failed = computer.failedAction ? own(FAILED, computer.failedAction) : undefined;
  const reason = computer.error?.trim() ? tidy(computer.error) : undefined;
  if (failed && reason) return `${failed} ${reason}`;
  return failed ?? reason ?? "Something went wrong with this Cloud computer.";
}

const DAY_MS = 86_400_000;

/**
 * A stopped Cloud computer whose provider deletes a disk stopped for `stoppedDiskDays`
 * (HC5; absent: it is kept): said for the last week, as a warning for the last three days.
 * Nothing starts it to keep it (the provider bills for that). Wording from
 * crates/ui/src/cloud_computers.rs `StoppedDiskNotice`.
 */
export function stoppedDiskNotice(computer: Pick<CloudComputer, "state" | "stoppedAt" | "stoppedDiskDays">, now: number): { text: string; warning: boolean } | undefined {
  if (computer.state !== "stopped" || computer.stoppedAt === undefined || computer.stoppedDiskDays === undefined) return undefined;
  const days = Math.floor(Math.max(0, now - computer.stoppedAt) / DAY_MS);
  const kept = computer.stoppedDiskDays;
  if (days < 1 || days < kept - 7) return undefined;
  return { text: `Stopped ${days} ${days === 1 ? "day" : "days"} ago. Its disk is deleted after ${kept} days. Start it to keep it.`, warning: days >= kept - 3 };
}

/** "8 cores, 16 GB" (cloud.rs `MachineSize::label`). */
export const sizeLabel = (size: Pick<MachineSize, "vcpu" | "memoryGb">): string => `${size.vcpu} cores, ${size.memoryGb} GB`;

/** The facts under a Cloud computer's name, in the desktop's order. `homeName` is the computer this page works through. */
export function computerFacts(
  computer: CloudComputer,
  ctx: { paired: boolean; homeName?: string; latestVersion?: string; machines: readonly MachineSize[]; provider?: string },
): string[] {
  const facts: string[] = [];
  if (computer.state === "ready") {
    facts.push(ctx.paired ? (ctx.homeName ? `Connected through ${ctx.homeName}` : "Connected") : ctx.homeName ? `Not connected to ${ctx.homeName}` : "Not connected");
  }
  if (!computerBusy(computer.state) && computer.state !== "error") {
    if (computer.version) facts.push(`Halterio ${computer.version.replace(/^v/, "")}`);
    if (ctx.latestVersion && cloudComputerCanUpdate(computer, ctx.latestVersion)) facts.push(`${ctx.latestVersion.replace(/^v/, "")} available`);
  }
  // A size the provider no longer offers is not among them.
  const size = ctx.machines.find((m) => m.id === computer.machine);
  facts.push(size ? sizeLabel(size) : `${computer.machine} computer`);
  if (ctx.provider !== undefined) facts.push(ctx.provider);
  return facts;
}

// ───────────────────────────── adding one ─────────────────────────────

export interface AddState {
  title: string;
  note: string;
  canAdd: boolean;
  /** The sizes to offer, smallest first. Empty when the edge names none: Add makes its default. */
  sizes: MachineSize[];
}

/**
 * The sizes to offer for a new Cloud computer: at the chosen provider, else the list's. Not
 * `small` unless it is all there is: a provider's own list has it for sandboxes, and the edge
 * refuses it for a computer (edge/src/cloud/computers.ts `computerSizes`).
 */
function addableSizes(machines: readonly MachineSize[]): MachineSize[] {
  const roomy = machines.filter((m) => m.id !== "small");
  return (roomy.length > 0 ? roomy : machines.slice()).sort((a, b) => a.vcpu - b.vcpu || a.memoryGb - b.memoryGb);
}

/**
 * The "Add a Cloud computer" row. `at` is the connection it would go to; `able` names the
 * providers that can have one, for when none of them is connected; `signInsFrom` the provider
 * whose agent sign-ins it would start with. `capped`: the edge is from
 * before the limits went (it sends no `use`), so the list's `limit` still counts.
 */
export function addState(list: Pick<CloudComputers, "computers" | "limit" | "machines">, at?: { connection?: CloudConnection; able: readonly string[]; signInsFrom?: string }, capped = true): AddState {
  const count = list.computers.length;
  // 1000 is what a newer edge sends the apps that need a limit.
  capped &&= list.limit < 1000;
  const title = "Add a Cloud computer";
  if (capped && count >= list.limit) {
    const many = `${list.limit} Cloud computer${list.limit === 1 ? "" : "s"}`;
    return { title: `${count} of ${many}`, note: `You can have ${many}. Delete ${list.limit === 1 ? "it" : "one"} to add another.`, canAdd: false, sizes: [] };
  }
  if (at && !at.connection) return { title, note: at.able.length > 0 ? `Connect ${orList(at.able)} above to add one.` : "New Cloud computers aren’t available for this account yet.", canAdd: false, sizes: [] };
  if (at?.connection?.status === "needsReconnect") return { title, note: "Reconnect your cloud provider above to add one.", canAdd: false, sizes: [] };
  return {
    title,
    note: `A computer of your own that’s always set up. ${at?.signInsFrom !== undefined ? `It starts with your Claude Code and Codex sign-ins from ${at.signInsFrom}.` : "Sign in to your agents on it once."}${capped ? ` ${count} of ${list.limit} in use.` : count > 0 ? ` You have ${count}.` : ""}`,
    canAdd: true,
    sizes: addableSizes(at?.connection && at.connection.machines.length > 0 ? at.connection.machines : list.machines),
  };
}

// ───────────────────────────── your computers ─────────────────────────────

const PLATFORM: Record<string, string> = { macos: "macOS", darwin: "macOS", linux: "Linux", windows: "Windows", wsl: "WSL", cloud: "Cloud", ios: "iPhone", ipados: "iPad", android: "Android", web: "Browser" };

/** "macOS" for `macos`; an unknown platform is shown as it is. */
export const platformLabel = (platform: string): string => own(PLATFORM, platform.toLowerCase()) ?? platform;

/** The glyph for a device (crates/ui/src/cloud.rs `device_glyph`). */
export function platformIcon(platform: string, isCloud: boolean): "cloud" | "laptop" | "global" | "smartphone" | "monitor" {
  if (isCloud) return "cloud";
  switch (platform.toLowerCase()) {
    case "macos":
    case "darwin":
      return "laptop";
    case "web":
      return "global";
    case "ios":
    case "android":
    case "ipados":
      return "smartphone";
    default:
      return "monitor";
  }
}
