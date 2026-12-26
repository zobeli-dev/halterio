// The demo's "How agents use Cloud" (docs/design/cloud-providers.md §5): the setting, how
// many of the demo's machines run, and the edge's warning about them, all in memory.
//
// `?demoUse=` picks how the account starts (without it: the edge's defaults):
//   `warning`  warns from 3 machines, so the default sandboxes are past it.
//   `max`      at most 3 at once, and that many run: starting another sandbox is refused.
//   `never`    nothing idle stops and nothing stopped goes: what a provider does all the same.
//   `old`      an edge from before the setting: the fixed limits, and no section.

import { createStore, type Store } from "../../store";
import { DEFAULT_USE, onTheWeb, type AgentUse, type AgentUseNow } from "../../model/cloud-use";
import { BackendError } from "../backend";
import { demoProviderName } from "./providers";

export type DemoUseState = "warning" | "max" | "never" | "old";
export const DEMO_USE_STATES: readonly DemoUseState[] = ["warning", "max", "never", "old"];

/** The edge's sentence (§5). `at` is the provider of each running machine. */
function warningFor(use: AgentUse, at: readonly string[]): string | undefined {
  if (use.warnAt === null || at.length < use.warnAt) return undefined;
  const names = [...new Set(at)].map(demoProviderName);
  const machines = `${at.length} ${at.length === 1 ? "machine is" : "machines are"} running`;
  if (names.length === 1) return `${machines} in your ${names[0]} account. ${names[0]} bills you for each one.`;
  return `${machines} in your ${names.slice(0, -1).join(", ")} and ${names.at(-1)} accounts. Each provider bills you for its own.`;
}

/** The edge's sentence at the person's maximum (`agentMaximumMessage`, edge/src/cloud/cloud-use.ts). */
function maximumMessage(most: number): string {
  const busy = most === 1 ? "Agents may run 1 machine at once, and it is busy." : `Agents may run ${most} machines at once, and all of them are busy.`;
  return `${busy} That is your own setting: How agents use Cloud, on the Cloud page of Settings.`;
}

/** What the setting can't promise in the demo's Boat account, in the edge's words. */
function noteFor(use: AgentUse): string | undefined {
  const idle = use.computerIdleMinutes === null || use.sandboxIdleMinutes === null;
  const said = [
    ...(idle ? ["Your Boat account stops every machine after a while. Halterio keeps putting that off, but can’t rule it out."] : []),
    ...((use.deleteStoppedDays ?? Infinity) > 14 ? ["Boat deletes a stopped machine after 14 days."] : []),
  ];
  return said.length > 0 ? said.join(" ") : undefined;
}

export interface DemoUse {
  store: Store<AgentUseNow | undefined>;
  set(patch: Partial<AgentUse>): void;
  /** The providers of the machines that run now, one entry each. */
  running(kind: "computers" | "sandboxes", at: readonly string[]): void;
  /** Throw what the edge would when agents run as many sandboxes as the person lets them. */
  startCheck(action: string): void;
}

export function demoUse(state: DemoUseState | undefined): DemoUse {
  let setting: AgentUse | undefined = state === "old" ? undefined : { ...DEFAULT_USE, providerSignIns: true, ...(state === "warning" ? { warnAt: 3 } : state === "max" ? { maxRunning: 3 } : state === "never" ? { computerIdleMinutes: null, sandboxIdleMinutes: null, deleteStoppedDays: null } : {}) };
  const at: Record<"computers" | "sandboxes", readonly string[]> = { computers: [], sandboxes: [] };
  const now = (): AgentUseNow | undefined => {
    if (!setting) return undefined;
    const all = [...at.computers, ...at.sandboxes];
    const warning = warningFor(setting, all);
    const note = noteFor(setting);
    return { ...setting, running: all.length, ...(warning !== undefined ? { warning } : {}), ...(note !== undefined ? { note } : {}) };
  };
  const store = createStore<AgentUseNow | undefined>(now());
  const publish = () => {
    const next = now();
    if (JSON.stringify(next) !== JSON.stringify(store.get())) store.set(next);
  };
  return {
    store,
    set(patch) {
      if (setting) setting = { ...setting, ...patch };
      publish();
    },
    running(kind, providers) {
      at[kind] = providers;
      publish();
    },
    startCheck(action) {
      const most = setting?.maxRunning ?? null;
      if (most === null || at.sandboxes.length < most) return;
      throw new BackendError("rejected", action, {
        detail: onTheWeb(maximumMessage(most)),
        refusal: { code: "sandbox_limit" },
      });
    },
  };
}
