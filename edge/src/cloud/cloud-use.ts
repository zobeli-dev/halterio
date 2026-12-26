/**
 * How a person lets their agents use Cloud (docs/design/cloud-providers.md
 * §5). Halterio sets no limit on machines: it is the person's account and
 * their bill. Instead there is this setting, one per person and organization,
 * and a warning. Its bounds, the rules that follow from it and the sentences
 * people read are here, pure; the CloudAccount keeps it and counts.
 */

/** The setting. `null`: no maximum, or never. */
export interface CloudUse {
  /** Most machines AGENTS may run at once: sandboxes and session machines,
   * never the Cloud computers a person adds. */
  readonly maxRunning: number | null;
  /** Warn from this many machines running. */
  readonly warnAt: number | null;
  /** Stop a Cloud computer after this long idle. */
  readonly computerIdleMinutes: number | null;
  /** The same for sandboxes and session machines. */
  readonly sandboxIdleMinutes: number | null;
  /** Delete a stopped sandbox after this long. */
  readonly deleteStoppedDays: number | null;
  /** New Cloud computers start with what the person's account at the provider
   * holds: the agents they signed in to there, their GitHub, their secrets.
   * Sandboxes and session machines never do. */
  readonly providerSignIns: boolean;
}

/** What the person set. The rest has its default, which may change. */
export type StoredUse = Partial<CloudUse>;

/** `use` of the Cloud answers: the setting, and what runs now. */
export interface CloudUseView extends Omit<CloudUse, "providerSignIns"> {
  /** Only with a provider connected that has sign-ins to give. */
  readonly providerSignIns?: boolean;
  /** Every machine that may be billed to the person as running. */
  readonly running: number;
  /** From `warnAt` machines on. */
  readonly warning?: string;
  /** What the setting can't promise at a provider they connected: it stops
   * machines by itself, or doesn't keep a stopped one as long. */
  readonly note?: string;
}

export const CLOUD_USE_DEFAULTS: CloudUse = {
  maxRunning: null,
  warnAt: 8,
  computerIdleMinutes: 30,
  sandboxIdleMinutes: 15,
  deleteStoppedDays: 7,
  providerSignIns: true
};

type Field = Exclude<keyof CloudUse, "providerSignIns">;

/** Each field's bounds, and what its `null` means. */
const FIELDS: Record<Field, { readonly min: number; readonly max: number; readonly none: string }> = {
  maxRunning: { min: 1, max: 1000, none: "no maximum" },
  warnAt: { min: 1, max: 1000, none: "never" },
  computerIdleMinutes: { min: 5, max: 1440, none: "never" },
  sandboxIdleMinutes: { min: 5, max: 1440, none: "never" },
  deleteStoppedDays: { min: 1, max: 365, none: "never" }
};
const NAMES = Object.keys(FIELDS) as Field[];

/** What the limits of an answer say where there is none (released apps read
 * them as numbers, and hide Add at 0). */
export const NO_LIMIT = 1000;

const allowed = (field: Field, value: unknown): value is number | null =>
  value === null || (typeof value === "number" && Number.isInteger(value) && value >= FIELDS[field].min && value <= FIELDS[field].max);

/** The setting as it holds: what is stored, defaults for the rest. */
export const cloudUse = (stored: StoredUse | undefined): CloudUse => {
  const use: { -readonly [F in keyof CloudUse]: CloudUse[F] } = { ...CLOUD_USE_DEFAULTS };
  for (const field of NAMES) {
    const value = stored?.[field];
    if (allowed(field, value)) use[field] = value;
  }
  if (typeof stored?.providerSignIns === "boolean") use.providerSignIns = stored.providerSignIns;
  return use;
};

/** The body of `PUT /cloud/{org}/use`: any of the setting's fields. What
 * else an app sends back with them (`running`, `warning`) is left alone. */
export const parseUseChange = (body: Readonly<Record<string, unknown>>): { readonly ok: true; readonly change: StoredUse } | { readonly ok: false; readonly message: string } => {
  const change: { -readonly [F in keyof CloudUse]?: CloudUse[F] } = {};
  for (const field of NAMES) {
    const value = body[field];
    if (value === undefined) continue;
    if (!allowed(field, value)) {
      const { min, max, none } = FIELDS[field];
      return { ok: false, message: `${field} must be a whole number from ${min} to ${max}, or null for ${none}.` };
    }
    change[field] = value;
  }
  const { providerSignIns } = body;
  if (providerSignIns !== undefined) {
    if (typeof providerSignIns !== "boolean") return { ok: false, message: "providerSignIns must be true or false." };
    change.providerSignIns = providerSignIns;
  }
  return Object.keys(change).length > 0 ? { ok: true, change } : { ok: false, message: `Expected any of ${[...NAMES, "providerSignIns"].join(", ")}.` };
};

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
export const DAY_MS = 24 * HOUR;

/** An idle window or a keep time, ms; null = never. */
export const minutesMs = (minutes: number | null): number | null => (minutes === null ? null : minutes * MINUTE);
export const daysMs = (days: number | null): number | null => (days === null ? null : days * DAY_MS);

/** Where a check needs a window although idle machines are never stopped
 * (one whose last action failed): the default one. */
export const DEFAULT_COMPUTER_IDLE_MS = CLOUD_USE_DEFAULTS.computerIdleMinutes! * MINUTE;

/** The longest a machine whose engine or host says nothing runs on, whatever
 * the setting: nothing can use it then. */
export const SILENT_MAX_MS = DAY_MS;

/** How long a sandbox runs without a word from its host, busy or not: six
 * hours, longer where the person lets idle ones run longer than that. */
export const silenceCapMs = (idleMs: number | null): number => (idleMs === null ? SILENT_MAX_MS : Math.min(SILENT_MAX_MS, Math.max(6 * HOUR, idleMs)));

/** A machine an agent runs, for making room. */
export interface AgentMachine<T> {
  readonly item: T;
  /** Nothing to do since then; undefined: in use, or it couldn't be stopped. */
  readonly idleSince?: number;
}

/**
 * Room for one more machine among those agents run: the idle ones that must
 * give way first, the longest idle first; undefined when there are too few.
 * Changes nothing: the caller stops them and moves its own machine's state
 * with nothing awaited in between, so that no concurrent start sees room
 * there isn't.
 */
export const makeRoom = <T>(running: readonly AgentMachine<T>[], maximum: number | null): T[] | undefined => {
  const over = maximum === null ? 0 : running.length - maximum + 1;
  if (over <= 0) return [];
  const idle = running.filter((m) => m.idleSince !== undefined).sort((a, b) => a.idleSince! - b.idleSince!);
  return idle.length >= over ? idle.slice(0, over).map((m) => m.item) : undefined;
};

/** Why an agent's machine doesn't start at the person's own maximum. */
export const agentMaximumMessage = (maximum: number): string => {
  const most = maximum === 1 ? "Agents may run 1 machine at once, and it is busy." : `Agents may run ${maximum} machines at once, and all of them are busy.`;
  return `${most} That is your own setting: How agents use Cloud, on the Cloud page of Settings.`;
};

/** “Boat”, “Boat and Freestyle”, “Boat, Freestyle and Railway”. */
export const listNames = (names: readonly string[]): string => (names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`);

/** The warning, in the one place it is made. `providers`: the name of each
 * running machine's provider. */
export const runningWarning = (providers: readonly string[], warnAt: number | null): string | undefined => {
  const running = providers.length;
  if (warnAt === null || running < warnAt) return undefined;
  const names = [...new Set(providers)].sort();
  const many = running > 1;
  const said = `${running} ${many ? "machines are" : "machine is"} running in your ${listNames(names)} ${names.length > 1 ? "accounts" : "account"}.`;
  return `${said} ${names.length > 1 ? "Each provider bills you for its own." : `${names[0]} bills you for ${many ? "each one" : "it"}.`}`;
};

/** Said where the person keeps stopped sandboxes longer than a provider they
 * connected does. */
export const stoppedDiskNote = (providers: readonly { readonly name: string; readonly days: number | null }[], keepDays: number | null): string | undefined => {
  const said = providers.flatMap(({ name, days }) =>
    days === null || (keepDays !== null && keepDays <= days) ? [] : [`${name} deletes a stopped machine after ${days} ${days === 1 ? "day" : "days"}.`]
  );
  return said.length > 0 ? [...new Set(said)].sort().join(" ") : undefined;
};

/** Said beside *never* where a provider stops every machine after a while. */
export const autoStopNote = (providers: readonly string[]): string | undefined => {
  if (providers.length === 0) return undefined;
  const names = listNames([...new Set(providers)].sort());
  return `Your ${names} ${providers.length > 1 ? "accounts stop" : "account stops"} every machine after a while. Halterio keeps putting that off, but can’t rule it out.`;
};
