// How a person lets their agents use Cloud, and how many machines run now
// (docs/design/cloud-providers.md §5). Halterio sets no limit of its own: a warning, a
// maximum the person may set for their agents, and when idle machines stop. Kept by the
// edge; read from `use` in its Cloud answers. Pure.

/** The setting. `null` is "no maximum", or "never". */
export interface AgentUse {
  /** Most machines agents may run at once. It never counts the Cloud computers a person adds. */
  maxRunning: number | null;
  /** Warn from this many machines running. */
  warnAt: number | null;
  computerIdleMinutes: number | null;
  /** Sandboxes, and the machines of Cloud sessions. */
  sandboxIdleMinutes: number | null;
  deleteStoppedDays: number | null;
  /** New Cloud computers start with what the person's account at the provider holds: the
   * agents they signed in to there, their GitHub, their secrets. Absent where no connected
   * provider has any to give. */
  providerSignIns?: boolean;
}

/** The fields that are a number, or `null`. */
export type UseNumber = Exclude<keyof AgentUse, "providerSignIns">;

/** The setting with what runs now. */
export interface AgentUseNow extends AgentUse {
  /** Every machine that may be billed as running, in every connected account. */
  running: number;
  /** The edge's sentence, from `warnAt` machines on. */
  warning?: string;
  /** What the setting can't promise at a connected provider, in the edge's words. */
  note?: string;
}

export const DEFAULT_USE: AgentUse = { maxRunning: null, warnAt: 8, computerIdleMinutes: 30, sandboxIdleMinutes: 15, deleteStoppedDays: 7 };

/** What the edge takes for each, `null` aside. */
export const USE_BOUNDS: Record<UseNumber, readonly [number, number]> = {
  maxRunning: [1, 1000],
  warnAt: [1, 1000],
  computerIdleMinutes: [5, 1440],
  sandboxIdleMinutes: [5, 1440],
  deleteStoppedDays: [1, 365],
};

const FIELDS = Object.keys(DEFAULT_USE) as UseNumber[];

/** `use` of an answer; undefined for one without it (an edge or engine from before the setting). */
export function parseUse(raw: unknown): AgentUseNow | undefined {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return undefined;
  const r = raw as Record<string, unknown>;
  const count = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? Math.floor(v) : undefined);
  const use: AgentUseNow = { ...DEFAULT_USE, running: count(r.running) ?? 0 };
  for (const key of FIELDS) {
    if (r[key] === null) use[key] = null;
    else use[key] = count(r[key]) ?? use[key];
  }
  if (typeof r.providerSignIns === "boolean") use.providerSignIns = r.providerSignIns;
  for (const key of ["warning", "note"] as const) {
    const said = r[key];
    if (typeof said === "string" && said.trim() !== "") use[key] = said.trim();
  }
  return use;
}

/** The edge's and hosts' sentences name the desktop's Cloud page of Settings; here the
 * setting is on Computers. */
export const onTheWeb = (text: string): string => text.replaceAll("on the Cloud page of Settings", "on the Computers page");
