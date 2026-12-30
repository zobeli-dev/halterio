/**
 * The cloud provider seam (docs/design/cloud-providers.md §7): everything the
 * Cloud control plane (the CloudAccount DO, the lifecycle Workflows) needs
 * from whoever hosts a machine, in provider-neutral terms. Provider
 * specifics (URLs, field names, state vocabularies, headers, error codes,
 * account rules) live ONLY in `providers/<name>.ts`.
 *
 * Machines run in the person's own provider account, so an adapter is built
 * per call from a leased credential (leased-provider.ts); it holds no global
 * key and never logs, returns or throws the one it was given.
 *
 * ── Adding a cloud provider ─────────────────────────────────────────────────
 * One file: `providers/<name>.ts` with a `SandboxProvider` and a
 * `ProviderDefinition` (providers/definition.ts), and its entry in
 * `providers/index.ts`. A provider MUST guarantee:
 *   1. Idempotent create: the same `idempotencyKey` returns the same machine
 *      instead of a second billed one. Without idempotency keys, `name` is
 *      unique and derived from the key: "name taken" means "get that one".
 *   2. The disk persists across stop/resume (the engine's data dir, the
 *      person's clones).
 *   3. With `supervisor: "systemd"`, enabled units start again on resume.
 *      With "none" every resume starts the engine again through `exec`.
 *   4. `exec` runs `sh`-style commands as root or as a user with
 *      passwordless sudo, on Linux x86_64 or aarch64, with
 *      /usr/local/bin on PATH, and reports the real exit code. What the
 *      command leaves in the background outlives it.
 *   5. Every machine carries `labels` (or, without labels, the `halterio-`
 *      name), and an adapter touches only the machine ids it is given: the
 *      account is the person's and holds other things.
 *   6. Nothing of the provider account leaks into the machine (Boat: every
 *      machine is created `noEnv`).
 *   7. `get` answers `deleted` only when the provider says so of a
 *      credential that works: a rejected one throws `auth`.
 * Map every failure to a `SandboxError` kind. The message of a `refused` one
 * is shown to the person: the provider's own words, and `billingUrl` when
 * paying is the way out.
 */

export type SandboxMachine = "small" | "default" | "large" | "xlarge";

/** Normalized lifecycle state. `deleted` = the provider no longer knows it. */
export type SandboxState = "provisioning" | "ready" | "stopping" | "stopped" | "error" | "deleted";

/** A machine size as the provider sells it. Whole cores and GB: released
 * phones read integers. */
export interface ProviderSize {
  readonly id: SandboxMachine;
  readonly vcpu: number;
  readonly memoryGb: number;
  /** The provider's list price, as words ("$0.036 an hour"). */
  readonly price?: string;
}

/** What a provider (for this account) can do. Read these, never the name. */
export interface SandboxCapabilities {
  /** What keeps the engine running: systemd, or the installer's own loop. */
  readonly supervisor: "systemd" | "none";
  /** What the provider's public address reaches: the machine's loopback, or
   * only a server on every interface (Direct Link then binds 0.0.0.0; its
   * Noise handshake is the gate either way). */
  readonly linkBind: "loopback" | "all";
  /** `fixed`: public ports are declared at create and no other opens later. */
  readonly ports: "dynamic" | "fixed";
  /** Create takes env, and `exec` commands see it. */
  readonly createEnv: boolean;
  /** Auto-stop cannot be disabled (create/resume must pass a TTL). */
  readonly ttlRequired: boolean;
  /** Largest TTL the provider accepts; null = unbounded. */
  readonly maxTtlSeconds: number | null;
  /** Days a stopped machine's disk is kept; null = until it is deleted. */
  readonly retentionDays: number | null;
  /** `screen` works. */
  readonly screen: boolean;
  /** It can make GPU machines (Cloud sandboxes' `needs.gpu`). None can yet:
   * a GPU provider sets this and Cloud sandboxes offer it. */
  readonly gpu: boolean;
  /** `resume` can bring a stopped machine back as another size, disk kept
   * (`ResumeOptions.machine`). Without it a Cloud sandbox's resize replaces
   * the machine. */
  readonly resizeOnResume: boolean;
  /** Seconds between two looks at a machine that is starting or stopping, for
   * a provider that counts requests. Absent = as often as is useful. */
  readonly pollSeconds?: number;
  /** A machine can start with what the person's account there holds: the
   * agents they signed in to at the provider, and what else its own settings
   * pass (`CreateSandbox.signIns`). */
  readonly signIns?: boolean;
  /** The sizes this account can make, smallest first; never empty. */
  readonly sizes: readonly ProviderSize[];
}

export interface ResumeOptions {
  readonly ttlSeconds: number | null;
  /** Come back as this size (only when `capabilities.resizeOnResume`). */
  readonly machine?: SandboxMachine;
}

export interface CreateSandbox {
  /** Same key + same request = same machine. */
  readonly idempotencyKey: string;
  /** A unique name made from the key (`providerMachineName`), for providers
   * that name machines, or have no idempotency key. */
  readonly name: string;
  /** What `exec` commands see. Empty without `capabilities.createEnv`. */
  readonly env: Record<string, string>;
  readonly machine: SandboxMachine;
  /** Auto-stop after this long; null = never (subject to capabilities). */
  readonly ttlSeconds: number | null;
  /** The public ports to declare now (`ports: "fixed"`; else ignore them). */
  readonly ports: readonly number[];
  /** Marks the machine as Halterio's, and as which one. */
  readonly labels: Readonly<Record<string, string>>;
  /** Halterio's prepared image may be used, if the provider has one: the
   * installer makes a plain machine the same, only slower. */
  readonly base: boolean;
  /** Start with what the person's own account there passes to a machine
   * (`capabilities.signIns`). Absent: with nothing of theirs. */
  readonly signIns?: boolean;
}

/** Which machine a create was for. */
export type CreateKey = Pick<CreateSandbox, "idempotencyKey" | "name" | "labels">;

export interface CreatedSandbox {
  readonly sandboxId: string;
  readonly createdAt?: number;
  /** This machine's, when the provider says it per machine
   * (`SandboxCapabilities.retentionDays` otherwise). */
  readonly retentionDays?: number | null;
}

export interface SandboxInfo {
  readonly state: SandboxState;
  readonly error?: string;
  /** As in `CreatedSandbox`. */
  readonly retentionDays?: number | null;
}

export interface ExecResult {
  readonly exitCode: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly timedOut?: boolean;
}

/** Normalized provider actions (what a credential may not do). */
export type SandboxAction =
  | "create"
  | "read"
  | "update"
  | "stop"
  | "resume"
  | "delete"
  | "exec"
  | "host"
  | "screen";

/** What a person watches on a running machine: its whole desktop, or only
 * its browser. */
export type ScreenView = "desktop" | "browser";
export type ScreenTheme = "light" | "dark";

/** A page that plays a machine's screen. `url` carries a short-lived secret:
 * it goes to the person who asked and is never logged or stored. */
export interface SandboxScreen {
  readonly url: string;
  /** Unix ms after which the page can no longer be opened (a stream that is
   * already playing keeps going). */
  readonly expiresAt: number;
}

export interface SandboxProvider {
  /** The provider's id, persisted with every machine. Never rename a shipped one. */
  readonly name: string;
  readonly capabilities: SandboxCapabilities;
  create(request: CreateSandbox): Promise<CreatedSandbox>;
  /** The machine a create with this key made, when its answer was lost; asks,
   * and never makes one. Undefined: there is none. */
  lookup(key: CreateKey): Promise<string | undefined>;
  /** A machine made elsewhere is Halterio's from now on (adopted by its
   * connection): close what the provider opened to others in the account.
   * Optional, and safe to call again. */
  claim?(sandboxId: string): Promise<void>;
  get(sandboxId: string): Promise<SandboxInfo>;
  /** Snapshot + stop. Never discards data: a provider that cannot save the
   * disk must refuse (a retryable/conflict error), not force. */
  stop(sandboxId: string): Promise<void>;
  resume(sandboxId: string, options: ResumeOptions): Promise<void>;
  /** Irreversible. */
  delete(sandboxId: string): Promise<{ readonly operationId?: string }>;
  extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void>;
  exec(sandboxId: string, options: { readonly command: string; readonly timeoutSeconds: number }): Promise<ExecResult>;
  /** A stable public HTTPS URL (no query) relayed to `port` on the machine's
   * loopback; idempotent, and it survives stop/resume. The service behind it
   * authenticates its clients itself (Direct Link: Noise), so the URL itself
   * grants nothing. `localhost: false` relays to the machine's own address
   * instead, for a service that listens on every interface (the provider's
   * loopback relay can't share its port). With `ports: "fixed"`, a port that
   * wasn't declared at create is `refused`. */
  hostPort(sandboxId: string, port: number, options?: { readonly localhost?: boolean }): Promise<string>;
  /**
   * A page that plays the running machine's screen for a person to watch and
   * use: `desktop` is the whole Linux desktop, `browser` only its browser.
   * A machine that is still preparing the stream fails `retryable`. Optional:
   * a provider without screens leaves it out and the feature reads as
   * unavailable.
   */
  screen?(sandboxId: string, options: { readonly view: ScreenView; readonly theme: ScreenTheme }): Promise<SandboxScreen>;
  /**
   * Open `url` in the browser that `screen`'s `browser` view plays, as if
   * typed there: the machine's own `localhost` included. `retryable` while
   * that view isn't up. Optional, like `screen`.
   */
  openLink?(sandboxId: string, url: string): Promise<void>;
}

/**
 * - `retryable`: worth asking again (network, 5xx, "still starting").
 * - `auth`: the credential itself no longer works (401): reconnect.
 * - `refused`: the provider says no to this account: billing, its plan, its
 *   limits, or a permission the credential lacks. Asking again won't help.
 * - `notFound`: no such machine for a credential that works.
 * - `conflict`: the machine is in another state than the call needs.
 * - `fatal`: anything else.
 */
export type SandboxErrorKind = "retryable" | "auth" | "refused" | "notFound" | "conflict" | "fatal";

export interface SandboxErrorDetails {
  /** The action a credential may not do. */
  readonly action?: SandboxAction;
  /** `refused`: where the person sorts it out with the provider. */
  readonly billingUrl?: string;
}

export class SandboxError extends Error {
  readonly action?: SandboxAction;
  readonly billingUrl?: string;
  constructor(
    readonly kind: SandboxErrorKind,
    /** A sentence for the person. Never the credential, never a raw body. */
    message: string,
    readonly providerCode: string,
    readonly provider: string,
    details: SandboxErrorDetails = {}
  ) {
    super(message);
    this.name = "SandboxError";
    this.action = details.action;
    this.billingUrl = details.billingUrl;
  }
}

/** 13 characters that stand for `text` (FNV-1a, 64 bits). */
const shortHash = (text: string): string => {
  let hash = 0xcbf29ce484222325n;
  for (const byte of new TextEncoder().encode(text)) hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 0x100000001b3n);
  return hash.toString(36).padStart(13, "0");
};

/** The longest name every provider takes: a DNS label. */
const NAME_MAX = 63;

/** A machine's name at the provider: `halterio-…`, unique per key. A lost
 * create is found again by it, and what it finds may be deleted. What tells
 * two creates apart is their keys' end (the generation), so a long name is
 * cut and gets a hash of the whole key. */
export const providerMachineName = (idempotencyKey: string): string => {
  const name = `halterio-${idempotencyKey.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`.replace(/-+$/, "");
  if (name.length <= NAME_MAX) return name;
  const hash = shortHash(idempotencyKey);
  return `${name.slice(0, NAME_MAX - hash.length - 1).replace(/-+$/, "")}-${hash}`;
};

/** The words the engine and the apps know a provider's refusal by
 * (crates/proto/src/cloud_providers.rs): keep them in step. */
export const NOT_CONNECTED = "Connect a cloud provider to use Cloud.";
export const needsReconnectMessage = (detail: string): string => `Reconnect your cloud provider: ${detail}`;
export const refusedMessage = (detail: string): string => `Your cloud provider said no: ${detail}`;

/**
 * The message a person sees in `CloudStatus.error` and on a machine: what to
 * do about a provider that says no, how to recover from a vanished machine,
 * else the provider's detail.
 */
export const sandboxUserMessage = (error: unknown, doing: string): string => {
  if (!(error instanceof SandboxError)) {
    return `Couldn't ${doing}: ${error instanceof Error ? error.message : String(error)}`;
  }
  switch (error.kind) {
    case "auth":
      return needsReconnectMessage(error.message);
    case "refused":
      return refusedMessage(error.message);
    case "notFound":
      return "This Cloud machine no longer exists. Delete it and make a new one.";
    default:
      return `Couldn't ${doing}: ${error.message}`;
  }
};

/**
 * How a Workflow step treats a failure: retry under the step's backoff, or
 * end the lifecycle now. Non-provider errors (a dropped DO call, a runtime
 * hiccup) are presumed transient.
 */
export const classifyFailure = (
  error: unknown,
  doing: string
): { readonly retryable: boolean; readonly message: string } => ({
  retryable: !(error instanceof SandboxError) || error.kind === "retryable",
  message: sandboxUserMessage(error, doing)
});

/** Stopping is idempotent and a provider refuses a stop while it cannot
 * save the disk, so anything but a hard "no" (credential / gone) is retried. */
export const stopRetryable = (error: unknown): boolean =>
  !(error instanceof SandboxError && (error.kind === "auth" || error.kind === "refused" || error.kind === "notFound"));

/** The TTL to request: the configured one, clamped to what the provider
 * accepts, or the provider's maximum when it insists on auto-stop. */
export const effectiveTtl = (capabilities: Pick<SandboxCapabilities, "ttlRequired" | "maxTtlSeconds">, configured: number | null): number | null => {
  if (configured === null) return capabilities.ttlRequired ? capabilities.maxTtlSeconds : null;
  return capabilities.maxTtlSeconds === null ? configured : Math.min(configured, capabilities.maxTtlSeconds);
};
