/**
 * Cloud computers (docs/design/cloud-computer.md): persistent machines a
 * person adds in Settings → Cloud, as many as they like, in their own
 * account at a cloud provider (docs/design/cloud-providers.md), each an
 * ordinary Halterio device they sign in to once. Only the edge creates them
 * (a chat or an agent never does).
 *
 * This module holds the record, its wire view and the pure rules. The
 * CloudAccount DO owns the records; `ComputerWorkflow` (workflows.ts) does
 * the slow provider work and reports back tagged with a generation, the same
 * discipline as sessions.
 *
 * Unlike the inherited per-chat sessions, a Cloud computer has no runner
 * enrollment and no edge relay: it is reached over Direct Link, so the
 * machine's own engine identity and its pairing are its auth. Next: the
 * edge passes a one-time pairing offer in at create (cloud-computer.md
 * section 4, "Pairing without a script").
 *
 * Its one edge identity is for API keys ([`ComputerVault`]): a vault device
 * under the account's logical Cloud device, so the keys saved for Cloud
 * reach it as they reach agent machines. Its token may only ask the vault
 * for its own grants; its device id, pairing and idle sleep don't change.
 */
import { SILENT_MAX_MS, type CloudUseView } from "./cloud-use";
import { machineSizes, type MachineSize } from "./connections";
import type { ConnectionRef } from "./leased-provider";
import type { Stray } from "./strays";
import type { ProviderSize, SandboxCapabilities, SandboxMachine, ScreenTheme, ScreenView } from "./sandbox-provider";

/** `updating`: a running machine moving to the latest release (HC13); its
 * engine restarts once, if the release changed. */
export type ComputerState = "provisioning" | "ready" | "stopping" | "stopped" | "starting" | "updating" | "deleting" | "error";

export type ComputerAction = "create" | "start" | "stop" | "update" | "delete";

/** How long an enrollment code waits to be used. The machine enrolls as it
 * boots; a code left in its environment or a log is worth nothing after this
 * (C-07). A computer that missed it gets a new one at its next start. */
export const ENROLL_CODE_TTL_MS = 60 * 60_000;

/** Whether a code good `until` has ended (none kept: from before codes did). */
export const codeEnded = (until: number | undefined, now = Date.now()): boolean => until !== undefined && now > until;

/** `owner/name`, as GitHub spells them. */
export const REPO_RE = /^[A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100}$/;

/** Repositories a Cloud computer may ask for on its own in any 24 hours,
 * while `OPEN_COMPUTER_REPOS_UNTIL` lasts (C-02). After that it gets only
 * what the person's app allowed ([`allowRepo`]). */
export const MAX_NEW_REPOS_PER_DAY = 20;
/** Repositories remembered per computer, the newest first. */
const MAX_KNOWN_REPOS = 500;

/** Let a computer have `repo` (lowercase `owner/name`): the person's app asked
 * for it. The same object: it was there already. Pure. */
export const allowRepo = (known: Readonly<Record<string, number>>, repo: string, now: number): Readonly<Record<string, number>> =>
  Object.hasOwn(known, repo)
    ? known
    : Object.fromEntries([...Object.entries(known).sort((a, b) => b[1] - a[1]).slice(0, MAX_KNOWN_REPOS - 1), [repo, now]]);

/** Whether `now` is before the day a transition ends (an ISO date, UTC). Unset
 * or unreadable: it ended. Pure. */
export const beforeDay = (until: string | undefined, now: number): boolean => {
  const end = until === undefined ? NaN : Date.parse(until);
  return Number.isFinite(end) && now < end;
};

/** Add `repo` to the repositories a computer has had tokens for (lowercase
 * `owner/name` → when it first did). Undefined: over the day's limit. The
 * same object: it was there already. Pure. */
export const admitRepo = (known: Readonly<Record<string, number>>, repo: string, now: number): Readonly<Record<string, number>> | undefined => {
  if (Object.hasOwn(known, repo)) return known;
  const all = Object.entries(known);
  if (all.filter(([, at]) => now - at < 24 * 3600_000).length >= MAX_NEW_REPOS_PER_DAY) return undefined;
  return allowRepo(known, repo, now);
};

export interface ComputerRecord extends Stray {
  /** `cc-{uuid}`; also the provider idempotency key's stem. */
  id: string;
  /** "Cloud computer", "Cloud computer 2", … */
  name: string;
  createdAt: number;
  state: ComputerState;
  /** Bumped on every lifecycle start; reports for an older one are ignored. */
  generation: number;
  machine: SandboxMachine;
  provider: string;
  /** The connection it was made on (connections.ts). Absent: on Halterio's
   * own account, before people connected theirs. */
  connectionId?: string;
  sandboxId?: string;
  workflow?: { action: ComputerAction; id: string };
  error?: string;
  failedAction?: ComputerAction;
  /** When the machine last started running. */
  awakeSince?: number;
  /** When the provider's auto-stop was last pushed out (one that insists on
   * having one). */
  ttlExtendedAt?: number;
  lastActiveAt?: number;
  /** When it last stopped (HC5): the provider may delete a stopped machine's
   * disk some time after (`retentionDays`). Cleared when it runs again. A record
   * from before this field reads `lastActiveAt` instead. */
  stoppedAt?: number;
  /** Direct Link address (`wss://…`), once the engine is installed. */
  address?: string;
  /** The machine engine's device id (from its first pairing offer): how the
   * person's engine knows a paired host is this Cloud computer. Pinned: a
   * later offer naming another id is refused (D-06). */
  deviceId?: string;
  /** The repositories it may have GitHub tokens for: the ones the person's
   * app allowed ([`allowRepo`]), and the ones it had while it could still
   * choose ([`admitRepo`]). */
  githubRepos?: Readonly<Record<string, number>>;
  /** The machine engine's Direct Link key (base64url), pinned from the first
   * offer that carried one, like `deviceId`, and published to the account
   * device directory (account-route.ts). */
  hostKey?: string;
  /** The next idle check while it runs. Absent: the person set never. */
  idleCheckAt?: number;
  /** Idle checks in a row that ran on the machine and got no answer from its
   * engine. */
  idleMisses?: number;
  /** Since when nobody could say whether it is in use: its provider didn't
   * run the question, or the engine gave no answer to the stop. */
  silentSince?: number;
  /** Its last stop was an idle one, not the person's. */
  idleStop?: boolean;
  /** Failed deletes so far, and when the next one runs on its own. */
  deleteAttempts?: number;
  deleteRetryAt?: number;
  /** Days its disk is kept once stopped, where the provider says it per
   * machine; null = until it is deleted. */
  retentionDays?: number | null;
  /** Stopped for idleness with an automation scheduled on it: started again
   * at this time, ahead of the run (`automationIdlePlan`). */
  wakeAt?: number;
  /** The Halterio release on it, as its last install reported (create,
   * start, update). Unknown for a machine not started since HC13. */
  version?: string;
  /** Where it downloads releases from (`CLOUD_RELEASES_URL`, at create or
   * its last start or update). */
  releasesUrl?: string;
  /** Where its engine reaches this edge (`CLOUD_EDGE_URL`, else the route's
   * origin), for its vault enrollment. */
  edgeUrl?: string;
  /** Made with what the person's account at the provider holds
   * (`CloudUse.providerSignIns`, as it was then). */
  signIns?: boolean;
  /** Its vault identity, for API key grants only. */
  vault?: ComputerVault;
}

/**
 * A Cloud computer's vault identity (docs/design/cloud-device.md, "Cloud
 * computer API keys"): a `cloud-…` device enrolled under the account's
 * logical Cloud device, so a key authorized for Cloud covers it. Minted at
 * create, start and update while it has none (or only one under an earlier
 * Cloud, whose turn-off revoked it); revoked when the computer is deleted.
 */
export interface ComputerVault {
  /** The vault device. Not the engine's device id, which pairing uses. */
  deviceId: string;
  /** The logical Cloud device it enrolls under. */
  parentId: string;
  /** Hash of the one-time code the machine enrolls with. */
  enrollHash?: string;
  /** When that code ends, unused (Unix ms; [`ENROLL_CODE_TTL_MS`]). */
  enrollUntil?: number;
  /** The enrolled Ed25519 public key. */
  key?: string;
  enrolledAt?: number;
  /** Replay fence for its token requests. */
  lastTokenTs?: number;
}

/** Wire shape of a Cloud computer (`GET /cloud/{org}/computers`). */
export interface ComputerView {
  readonly id: string;
  readonly name: string;
  readonly state: ComputerState;
  readonly machine: SandboxMachine;
  readonly createdAt: number;
  readonly error?: string;
  readonly failedAction?: ComputerAction;
  readonly sandbox?: { readonly provider: string; readonly id: string };
  /** The cloud provider it runs at. */
  readonly provider: string;
  /** Made with the person's sign-ins at the provider. */
  readonly signIns?: boolean;
  /** Its screen can be watched. */
  readonly screen: boolean;
  /** Days its disk is kept once it is stopped; absent: until it is deleted. */
  readonly stoppedDiskDays?: number;
  /** Where the app dials it (Direct Link over the provider's relay). */
  readonly address?: string;
  /** Its engine's device id, once paired. */
  readonly deviceId?: string;
  /** The Halterio release it runs, when known. */
  readonly version?: string;
  /** While it's stopped: since when (Unix ms). Its disk may be deleted
   * `stoppedDiskDays` after that, so the apps warn ahead of it. */
  readonly stoppedAt?: number;
  /** In the answer that adds or starts one: many machines run now. */
  readonly warning?: string;
}

/** `POST /cloud/{org}/computers/{id}/pair`: a one-time offer for the
 * caller's app to connect with (`RemoteConnect` with `address`). */
export interface ComputerPairing {
  readonly link: string;
  readonly address: string;
  readonly name: string;
}

/** `POST /cloud/{org}/computers/{id}/screen`: a page that plays the
 * computer's screen (cloud-computer.md, "Watching the screen"), or
 * `pending` while the provider is still preparing the stream: ask again. */
export type ComputerScreen =
  | {
      readonly view: ScreenView;
      /** Carries a short-lived secret: for the caller's app only, never logged. */
      readonly url: string;
      /** Unix ms after which the page can no longer be opened; a reload
       * needs a new one. */
      readonly expiresAt: number;
    }
  | { readonly view: ScreenView; readonly pending: true };

/** Longest address `POST …/open` takes. */
export const MAX_LINK_LENGTH = 4096;

/** `raw` as an address the Cloud browser may be told to open: http or https,
 * with no sign-in written into it. Undefined: not one. */
export const openableLink = (raw: unknown): string | undefined => {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > MAX_LINK_LENGTH) return undefined;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return undefined;
  }
  if ((url.protocol !== "http:" && url.protocol !== "https:") || url.username !== "" || url.password !== "") return undefined;
  return url.href;
};

export const SCREEN_VIEWS: readonly ScreenView[] = ["desktop", "browser"];
export const SCREEN_THEMES: readonly ScreenTheme[] = ["light", "dark"];
/** How long one request waits for the provider's stream page. A machine
 * that just started prepares its stream on the first ask, and Boat has taken
 * over a minute for the browser's (measured 2026-11-11), far past what a
 * caller waits for one request: past this the edge answers `pending` and
 * the caller asks again, while the provider goes on preparing. */
export const SCREEN_BUDGET_MS = 12_000;
/** Between asks inside one request, when the provider says "not yet" fast. */
export const SCREEN_RETRY_MS = 2_000;

/** `work`, or `"late"` once `ms` passed. The work isn't cancelled: it runs
 * on (a provider preparing a stream should), and its late failure is
 * swallowed so it never surfaces as an unhandled rejection. */
export const withinBudget = async <T>(work: Promise<T>, ms: number): Promise<T | "late"> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<"late">((resolve) => {
    timer = setTimeout(() => resolve("late"), Math.max(0, ms));
  });
  work.catch(() => undefined);
  try {
    return await Promise.race([work, late]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
};

export interface ComputersView {
  readonly computers: readonly ComputerView[];
  /** There is none: `NO_LIMIT`, for released apps. */
  readonly limit: number;
  readonly use: CloudUseView;
  /** The sizes a new one may be, smallest first: the default connection's
   * (none while no provider is connected). */
  readonly machines: readonly MachineSize[];
  /** The release a start or an update installs (`releases/latest.txt`),
   * when the edge could read it. */
  readonly latestVersion?: string;
}

export interface ComputerParams {
  readonly orgId: string;
  readonly userId: string;
  readonly computerId: string;
  readonly generation: number;
  readonly action: ComputerAction;
  readonly provider: string;
  /** The connection it runs on. Absent: Halterio's own account. */
  readonly connection?: ConnectionRef;
  readonly machine: SandboxMachine;
  /** Set for everything but a create that hasn't made its sandbox yet. */
  readonly sandboxId?: string;
  /** create: with what the person's account at the provider holds
   * (`CloudUse.providerSignIns`). */
  readonly signIns?: boolean;
  /** create, start, update: where the machine downloads the engine release
   * from. A start without one only starts the engine. */
  readonly releasesUrl?: string;
  /** create, start, update: the device name the engine announces. */
  readonly name?: string;
  /** start: the machine has no address yet (its create failed before that). */
  readonly publish?: boolean;
  /** stop: an idle stop, which the engine may decline while busy. */
  readonly idle?: boolean;
  /** An idle stop because the engine never said anything: not one to make
   * without having asked it. */
  readonly unanswered?: boolean;
  /** create, start, update: the one-time vault enrollment
   * (`{orgId}.{userId}.{vaultDeviceId}.{code}`) and the edge to enroll with.
   * The DO keeps only the code's hash. */
  readonly vaultEnroll?: string;
  readonly edgeUrl?: string;
}

/** A stopped Cloud computer starts this long before an automation run: a
 * resume, the installer and the engine's boot fit well inside, and the
 * engine then fires the run on time. */
export const AUTOMATION_WAKE_LEAD_MS = 5 * 60_000;
/** An idle computer with a run due within this long stays up instead:
 * cheaper than a stop and a start, and one provider start fewer. */
export const AUTOMATION_KEEP_AWAKE_MS = 15 * 60_000;
/** After a run it stayed up for, the next idle check. */
export const AUTOMATION_RECHECK_MS = 5 * 60_000;

/**
 * An idle computer due an idle stop, given its engine's next automation run
 * (`halterio idle --json`'s `nextRunMs`): stay up for a run that is close,
 * else stop, and start again ahead of a later one (cloud-computer.md,
 * "Automations").
 */
export const automationIdlePlan = (
  now: number,
  nextRunAt: number | undefined
): { readonly stop: false; readonly checkAt: number } | { readonly stop: true; readonly wakeAt?: number } => {
  if (nextRunAt === undefined) return { stop: true };
  if (nextRunAt - now <= AUTOMATION_KEEP_AWAKE_MS) {
    return { stop: false, checkAt: Math.max(nextRunAt, now) + AUTOMATION_RECHECK_MS };
  }
  return { stop: true, wakeAt: nextRunAt - AUTOMATION_WAKE_LEAD_MS };
};

/** A running computer whose engine doesn't answer the idle check this many
 * windows in a row is stopped: it is gone, or too old to say, and the machine
 * would run (and be billed) for good. A busy engine still declines the stop.
 * A check the provider didn't run says nothing about the engine and doesn't
 * count. */
export const IDLE_MISSES_MAX = 3;
/** One nobody could ask for this long is stopped all the same. Long: an agent
 * may be at work on it over Direct Link, which the edge doesn't see. */
export const IDLE_SILENT_MAX_MS = SILENT_MAX_MS;

/** Its last action failed and left its engine at work: a failed update keeps
 * the one it had, and after a failed idle stop the engine takes work again.
 * It isn't stopped without being asked. */
export const mayBeInUse = (c: Pick<ComputerRecord, "state" | "failedAction" | "idleStop">): boolean =>
  c.state === "error" && (c.failedAction === "update" || (c.failedAction === "stop" && c.idleStop === true));

export const COMPUTER_PREFIX = "computer:";
export const COMPUTER_ID_RE = /^cc-[0-9a-f-]{36}$/;
export const COMPUTER_NAME = "Cloud computer";

/** States in which the machine runs. */
export const COMPUTER_AWAKE: ReadonlySet<ComputerState> = new Set(["provisioning", "starting", "updating", "ready"]);

/** States with a lifecycle in flight: another action waits for it. */
export const COMPUTER_BUSY: ReadonlySet<ComputerState> = new Set(["provisioning", "starting", "updating", "stopping", "deleting"]);

export const newComputerId = (): string => `cc-${crypto.randomUUID()}`;

/** Whether a computer needs a (new) vault enrollment under the account's
 * logical Cloud device `parentId`: none yet, or one under an earlier Cloud. */
export const needsVaultEnrollment = (c: Pick<ComputerRecord, "vault">, parentId: string | undefined): boolean =>
  parentId !== undefined && (c.vault?.key === undefined || c.vault.parentId !== parentId);

/** The sizes a Cloud computer may be, of what its provider makes: not the
 * two-core one, unless that is all there is. */
export const computerSizes = (sizes: readonly ProviderSize[]): readonly MachineSize[] => {
  const roomy = sizes.filter((size) => size.id !== "small");
  return machineSizes(roomy.length ? roomy : sizes);
};

/** The first free name: "Cloud computer", then "Cloud computer 2", … */
export const nextComputerName = (taken: Iterable<string>): string => {
  const names = new Set(taken);
  if (!names.has(COMPUTER_NAME)) return COMPUTER_NAME;
  for (let n = 2; ; n++) if (!names.has(`${COMPUTER_NAME} ${n}`)) return `${COMPUTER_NAME} ${n}`;
};

export const computerWorkflowId = (action: ComputerAction, computerId: string, generation: number): string =>
  `${action}-${computerId}-${generation}`;

const stoppedDisk = (days: number | null | undefined): Pick<ComputerView, "stoppedDiskDays"> => (typeof days === "number" ? { stoppedDiskDays: days } : {});

export const computerView = (
  c: ComputerRecord,
  capabilities: Pick<SandboxCapabilities, "screen" | "retentionDays"> | undefined
): ComputerView => ({
  id: c.id,
  name: c.name,
  state: c.state,
  machine: c.machine,
  createdAt: c.createdAt,
  ...(c.error ? { error: c.error } : {}),
  ...(c.state === "error" && c.failedAction ? { failedAction: c.failedAction } : {}),
  ...(c.sandboxId ? { sandbox: { provider: c.provider, id: c.sandboxId } } : {}),
  provider: c.provider,
  ...(c.signIns ? { signIns: true } : {}),
  screen: capabilities?.screen ?? false,
  ...stoppedDisk(c.retentionDays === undefined ? capabilities?.retentionDays : c.retentionDays),
  ...(c.address ? { address: c.address } : {}),
  ...(c.deviceId ? { deviceId: c.deviceId } : {}),
  ...(c.version ? { version: c.version } : {}),
  ...(c.state === "stopped" && (c.stoppedAt ?? c.lastActiveAt) !== undefined ? { stoppedAt: c.stoppedAt ?? c.lastActiveAt } : {})
});
