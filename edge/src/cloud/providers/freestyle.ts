/**
 * Freestyle VMs as a `SandboxProvider`. The ONLY module that knows their
 * URLs, field names, state vocabulary and error codes.
 *
 * Wire facts, from https://api.freestyle.sh/openapi.json and the pages named
 * under https://www.freestyle.sh/docs/vms (read 2026-12-23; no live account
 * has been used):
 * - errors are `{code, message}`; a rejected key is 401 `INVALID_API_KEY`;
 * - `slug` is unique in the account and works wherever an id does. A taken
 *   one is 409, and so is "no capacity": asking for the slug tells them
 *   apart. `reassignSlug` would take it from its machine, so it is never sent;
 * - `firewall` is required and closed by default; the size is the snapshot's
 *   (base-snapshots.md): Ubuntu 24.04 under systemd, commands run as
 *   `ubuntu`, who has passwordless sudo. There is no env at create;
 * - `pause` keeps memory and processes; a real stop is `poweroff` inside the
 *   machine, whose command never gets its answer (lifecycle.md). Both keep
 *   the disk. Stopping powers off, so that the units start again, and pauses
 *   a machine that won't;
 * - traffic to a public address starts a machine that isn't running, which
 *   then bills with nobody watching. One whose `maxRunTotalSeconds` is spent
 *   stays off until that is raised: `stop` spends it, `resume` raises it.
 *   The same budget is the auto-stop;
 * - sizes only grow. CPU and memory of a stopped machine apply at its next
 *   boot; a disk only grows while it runs, so `resume` leaves the disk;
 * - a command answers within 300 seconds, or longer when it may go to the
 *   background: 202 with a `requestId`, then its answer at
 *   `/v5/background-requests/{id}` for ten minutes after it ends;
 * - a TLS rule gives a port an unused name under style.dev (domains.md,
 *   network/tls-inbound.md). The name stays the account's and the rule goes
 *   with the machine. The app must listen on 0.0.0.0;
 * - a plan may delete a VM that hasn't run for a while. The VM itself says so
 *   (`autoDeleteSeconds`), nothing about the account does;
 * - no call says whose account a key is for, or what its plan allows
 *   (pricing-and-limits.md): 429 `LIMIT_EXCEEDED` says it when it matters.
 */
import {
  SandboxError,
  type CreatedSandbox,
  type CreateKey,
  type CreateSandbox,
  type ExecResult,
  type ProviderSize,
  type ResumeOptions,
  type SandboxAction,
  type SandboxCapabilities,
  type SandboxErrorKind,
  type SandboxInfo,
  type SandboxMachine,
  type SandboxProvider,
  type SandboxState
} from "../sandbox-provider";
import type { ProviderDefinition, VerifiedAccount } from "./definition";
import { DEFAULT_TIMEOUT_MS, globalFetch, providerFetch, providerWords, type ProviderFetch, type ProviderReply } from "./http";

export interface FreestyleConfig {
  readonly apiKey: string;
  /** Default `https://api.freestyle.sh`. */
  readonly base?: string;
  readonly capabilities?: SandboxCapabilities;
  readonly fetch?: ProviderFetch;
  /** Between two looks at something that takes a while. */
  readonly wait?: (ms: number) => Promise<void>;
}

const PROVIDER = "freestyle";
const NAME = "Freestyle";
const DEFAULT_BASE = "https://api.freestyle.sh";
const BILLING_URL = "https://dash.freestyle.sh/billing";
const VERIFY_TIMEOUT_MS = 10_000;
/** A rate limit longer than this won't clear while a step waits. */
const SLOW_RETRY_S = 900;
/** A command still running after this long is asked about instead of held. */
const BACKGROUND_AFTER_S = 20;
const BACKGROUND_POLL_MS = 5_000;
/** `poweroff` gets this long, then the machine is paused. */
const POWEROFF_LOOKS = 15;
const PAUSE_LOOKS = 10;
const STOP_POLL_MS = 2_000;

/** $0.04032 a vCPU-hour, $0.0129 a GiB-hour and $0.000086 a GB-hour of disk
 * (pricing-and-limits.md). */
export const FREESTYLE_SIZES: readonly ProviderSize[] = [
  { id: "small", vcpu: 2, memoryGb: 4, price: "$0.13 an hour" },
  { id: "default", vcpu: 4, memoryGb: 8, price: "$0.27 an hour" },
  { id: "large", vcpu: 8, memoryGb: 16, price: "$0.53 an hour" },
  { id: "xlarge", vcpu: 16, memoryGb: 32, price: "$1.07 an hour" }
];

const SNAPSHOTS: Readonly<Record<SandboxMachine, string>> = {
  small: "freestyle/ubuntu-sm",
  default: "freestyle/ubuntu",
  large: "freestyle/ubuntu-lg",
  xlarge: "freestyle/ubuntu-xl"
};

export const FREESTYLE_CAPABILITIES: SandboxCapabilities = {
  supervisor: "systemd",
  linkBind: "all",
  ports: "dynamic",
  createEnv: false,
  ttlRequired: false,
  maxTtlSeconds: null,
  retentionDays: null,
  screen: false,
  gpu: false,
  resizeOnResume: true,
  sizes: FREESTYLE_SIZES
};

/** `Vm.state` → normalized state. */
export const freestyleState = (state: string): SandboxState => {
  switch (state) {
    case "running":
      return "ready";
    case "pausing":
      return "stopping";
    case "paused":
    case "stopped":
      return "stopped";
    default:
      return "provisioning";
  }
};

/** Status + code → normalized kind. `slow`: a rate limit that won't clear
 * while a step waits. */
export const freestyleErrorKind = (status: number, code: string, slow = false): SandboxErrorKind => {
  // Freestyle couldn't check the key, which says nothing about the key.
  if (code === "KEY_RESOLVER_UNAVAILABLE") return "retryable";
  if (status === 401) return "auth";
  if (status === 402 || status === 403) return "refused";
  if (status === 429) return code === "LIMIT_EXCEEDED" || slow ? "refused" : "retryable";
  if (status === 404) return "notFound";
  // It stopped answering during a command. Halterio's can all run twice.
  if (code === "VM_NON_RESPONSIVE") return "retryable";
  if (status === 408 || status === 425 || status >= 500) return "retryable";
  return status === 409 ? "conflict" : "fatal";
};

interface Vm {
  readonly id: string;
  readonly slug?: string | null;
  readonly state: string;
  readonly createdAt?: string;
  readonly metadata?: Readonly<Record<string, string>>;
  readonly resources?: { readonly cpu?: number; readonly memory?: number };
  readonly totalRunSeconds?: number;
  readonly maxRunTotalSeconds?: number | null;
  /** Deleted after this long without running; absent = never. */
  readonly autoDeleteSeconds?: number | null;
}

interface TlsRule {
  readonly domain?: string;
  readonly destination?: { readonly vmId?: string | null; readonly port?: number | null };
}

const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
const record = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const isKind = (e: unknown, ...kinds: SandboxErrorKind[]): boolean => e instanceof SandboxError && kinds.includes(e.kind);
const isOurs = (vm: Vm, { labels }: CreateKey): boolean => Object.entries(labels).every(([key, value]) => vm.metadata?.[key] === value);
const atRest = (vm: Vm): boolean => freestyleState(vm.state) === "stopped";
const ranFor = (vm: Vm): number => vm.totalRunSeconds ?? 0;

/** Whole days a stopped VM is kept: fewer rather than more. */
const keptFor = (vm: Vm): { readonly retentionDays: number | null } => ({
  retentionDays: typeof vm.autoDeleteSeconds === "number" ? Math.floor(vm.autoDeleteSeconds / 86_400) : null
});

/** Less than it has run. One second, not none: 0 isn't documented. */
const SPENT = { maxRunTotalSeconds: 1 };
/** Off until `resume`: its budget is spent. */
const isLocked = (vm: Vm): boolean => typeof vm.maxRunTotalSeconds === "number" && vm.maxRunTotalSeconds <= Math.max(1, ranFor(vm));
/** Auto-stop: never, or after running that much longer. */
const budget = (ttlSeconds: number | null, ran: number) => ({ maxRunTotalSeconds: ttlSeconds === null ? -1 : ran + ttlSeconds });

/** The style.dev name of a machine's port. Those names are shared by all of
 * Freestyle, so it carries the machine's whole id. */
export const freestyleDomain = (sandboxId: string, port: number): string =>
  `hlt-${sandboxId.replace(/^vm-/, "").toLowerCase().replace(/[^a-z0-9]+/g, "").slice(0, 40)}-${port}.style.dev`;

export class FreestyleProvider implements SandboxProvider {
  readonly name = PROVIDER;
  readonly capabilities: SandboxCapabilities;
  private readonly base: string;
  private readonly apiKey: string;
  private readonly doFetch: ProviderFetch;
  private readonly wait: (ms: number) => Promise<void>;

  constructor(config: FreestyleConfig) {
    this.apiKey = config.apiKey;
    this.capabilities = config.capabilities ?? FREESTYLE_CAPABILITIES;
    this.base = (config.base ?? DEFAULT_BASE).replace(/\/+$/, "");
    this.doFetch = config.fetch ?? globalFetch;
    this.wait = config.wait ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  }

  private async send(
    action: SandboxAction,
    method: string,
    path: string,
    body?: unknown,
    timeoutMs = DEFAULT_TIMEOUT_MS,
    headers: Record<string, string> = {}
  ): Promise<ProviderReply> {
    const reply = await providerFetch(
      { id: PROVIDER, name: NAME },
      this.doFetch,
      `${this.base}/v5${path}`,
      {
        method,
        headers: {
          authorization: `Bearer ${this.apiKey}`,
          accept: "application/json",
          ...(body === undefined ? {} : { "content-type": "application/json" }),
          ...headers
        },
        body: body === undefined ? undefined : JSON.stringify(body)
      },
      timeoutMs
    );
    if (!reply.ok) throw failed(reply, action);
    return reply;
  }

  private async vm(action: SandboxAction, method: string, path: string, body?: unknown): Promise<Vm> {
    const { json } = await this.send(action, method, path, body);
    const vm = record(json);
    if (!str(vm.id) || !str(vm.state)) throw new SandboxError("retryable", "Freestyle’s answer had no VM in it.", "invalid_json_response", PROVIDER);
    return json as Vm;
  }

  private path(id: string, suffix = ""): string {
    return `/vms/${encodeURIComponent(id)}${suffix}`;
  }

  async create(request: CreateSandbox): Promise<CreatedSandbox> {
    let vm: Vm;
    try {
      vm = await this.vm("create", "POST", "/vms", {
        slug: request.name,
        displayName: request.name,
        snapshotId: SNAPSHOTS[request.machine],
        metadata: request.labels,
        automaticRestart: true,
        // Out to the internet, and nothing in: a TLS rule needs no more.
        firewall: { rules: [{ action: "allow", source: {}, destination: { public: true } }] },
        ...(request.ttlSeconds === null ? {} : budget(request.ttlSeconds, 0))
      });
    } catch (e) {
      if (!isKind(e, "conflict")) throw e;
      vm = await this.takenBy(request, e);
    }
    const createdAt = Date.parse(vm.createdAt ?? "");
    return { sandboxId: vm.id, ...(Number.isFinite(createdAt) ? { createdAt } : {}), ...keptFor(vm) };
  }

  /** The machine an earlier try made, when its answer was lost. */
  private async takenBy(request: CreateSandbox, refusal: unknown): Promise<Vm> {
    let vm: Vm;
    try {
      vm = await this.vm("create", "GET", this.path(request.name));
    } catch (e) {
      if (!isKind(e, "notFound")) throw e;
      // Nobody has the name, so it was the other 409.
      throw new SandboxError("retryable", (refusal as SandboxError).message, "no_capacity", PROVIDER);
    }
    if (!isOurs(vm, request)) {
      throw new SandboxError("conflict", `Your Freestyle account already has a VM called ${request.name}.`, "CONFLICT", PROVIDER);
    }
    return vm;
  }

  async lookup(key: CreateKey): Promise<string | undefined> {
    try {
      const vm = await this.vm("read", "GET", this.path(key.name));
      return isOurs(vm, key) ? vm.id : undefined;
    } catch (e) {
      if (isKind(e, "notFound")) return undefined;
      throw e;
    }
  }

  async get(sandboxId: string): Promise<SandboxInfo> {
    try {
      const vm = await this.vm("read", "GET", this.path(sandboxId));
      return { state: freestyleState(vm.state), ...keptFor(vm) };
    } catch (e) {
      if (isKind(e, "notFound")) return { state: "deleted" };
      throw e;
    }
  }

  async stop(sandboxId: string): Promise<void> {
    let vm = await this.vm("stop", "GET", this.path(sandboxId));
    if (vm.state === "running") {
      try {
        await this.send("stop", "POST", this.path(sandboxId, "/exec-await"), { command: "sudo -n systemctl poweroff", timeoutMs: 10_000 }, 20_000);
      } catch (e) {
        // It went down before it could answer. A key that no longer works is
        // for the caller.
        if (isKind(e, "auth")) throw e;
      }
      vm = await this.untilAtRest(sandboxId, POWEROFF_LOOKS);
    }
    if (vm.state === "running") {
      try {
        await this.send("stop", "POST", this.path(sandboxId, "/pause"));
      } catch (e) {
        // It stopped by itself just now.
        if (!isKind(e, "conflict")) throw e;
      }
    }
    if (!atRest(vm)) vm = await this.untilAtRest(sandboxId, PAUSE_LOOKS);
    if (!atRest(vm)) throw new SandboxError("retryable", "Freestyle hasn’t stopped the VM yet.", "still_running", PROVIDER);
    if (!isLocked(vm)) await this.lock(sandboxId);
  }

  private async untilAtRest(sandboxId: string, looks: number): Promise<Vm> {
    let vm = await this.vm("stop", "GET", this.path(sandboxId));
    for (let i = 1; i < looks && !atRest(vm); i++) {
      await this.wait(STOP_POLL_MS);
      vm = await this.vm("stop", "GET", this.path(sandboxId));
    }
    return vm;
  }

  /** Traffic can't start it again. It is stopped either way, and nobody asks
   * to stop a stopped one twice: so a second try here, then a warning. */
  private async lock(sandboxId: string): Promise<void> {
    for (let tries = 2; tries > 0; tries--) {
      try {
        await this.send("stop", "PATCH", this.path(sandboxId), SPENT);
        return;
      } catch (e) {
        if (isKind(e, "auth", "notFound")) throw e;
        if (tries === 1) console.warn("freestyle: a stopped machine can still be started by traffic", e instanceof SandboxError ? e.providerCode : "");
        else await this.wait(STOP_POLL_MS);
      }
    }
  }

  async resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    const vm = await this.vm("resume", "GET", this.path(sandboxId));
    await this.send("resume", "PATCH", this.path(sandboxId), budget(options.ttlSeconds, ranFor(vm)));
    try {
      if (options.machine) await this.grow(vm, options.machine);
      await this.send("resume", "POST", this.path(sandboxId, "/start"));
    } catch (e) {
      if (isKind(e, "auth", "notFound", "retryable")) throw e;
      const now = await this.vm("resume", "GET", this.path(sandboxId));
      // Already on: traffic, or an earlier try.
      if (now.state === "running" || now.state === "starting") return;
      if (atRest(now)) await this.lock(sandboxId);
      if (!isKind(e, "conflict")) throw e;
      throw new SandboxError("retryable", (e as SandboxError).message, "no_capacity", PROVIDER);
    }
  }

  private async grow(vm: Vm, machine: SandboxMachine): Promise<void> {
    const size = FREESTYLE_SIZES.find((s) => s.id === machine)!;
    const cpu = Math.max(size.vcpu, vm.resources?.cpu ?? 0);
    const memory = Math.max(size.memoryGb * 1024, vm.resources?.memory ?? 0);
    if (cpu === vm.resources?.cpu && memory === vm.resources?.memory) return;
    await this.send("resume", "POST", this.path(vm.id, "/resize"), { cpu, memory });
  }

  async delete(sandboxId: string): Promise<{ operationId?: string }> {
    await this.send("delete", "DELETE", this.path(sandboxId));
    return {};
  }

  async extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    const vm = await this.vm("update", "GET", this.path(sandboxId));
    // More budget would let traffic start a stopped one.
    if (atRest(vm)) return;
    await this.send("update", "PATCH", this.path(sandboxId), budget(ttlSeconds, ranFor(vm)));
  }

  async exec(sandboxId: string, options: { command: string; timeoutSeconds: number }): Promise<ExecResult> {
    const deadline = Date.now() + (options.timeoutSeconds + 60) * 1000;
    let reply = await this.send(
      "exec",
      "POST",
      this.path(sandboxId, "/exec-await"),
      { command: options.command, timeoutMs: options.timeoutSeconds * 1000 },
      (BACKGROUND_AFTER_S + 60) * 1000,
      { "x-freestyle-background-after-secs": String(BACKGROUND_AFTER_S) }
    );
    if (reply.status === 202) {
      const id = reply.headers.get("x-freestyle-background-request-id") ?? str(record(reply.json).requestId);
      if (!id) throw new SandboxError("retryable", "Freestyle lost the command’s answer.", "invalid_json_response", PROVIDER);
      do {
        if (Date.now() > deadline) throw new SandboxError("retryable", "Freestyle didn’t answer in time.", "network", PROVIDER);
        await this.wait(BACKGROUND_POLL_MS);
        reply = await this.backgroundAnswer(id);
      } while (reply.status === 202);
    }
    const { statusCode, stdout, stderr } = record(reply.json);
    const exitCode = typeof statusCode === "number" ? statusCode : null;
    return { exitCode, stdout: str(stdout) ?? "", stderr: str(stderr) ?? "", timedOut: exitCode === null };
  }

  private async backgroundAnswer(id: string): Promise<ProviderReply> {
    try {
      return await this.send("exec", "GET", `/background-requests/${encodeURIComponent(id)}`);
    } catch (e) {
      // Not the machine: the answer has expired.
      if (e instanceof SandboxError && e.kind === "notFound") {
        throw new SandboxError("retryable", "Freestyle lost the command’s answer.", e.providerCode, PROVIDER);
      }
      throw e;
    }
  }

  /** Always the machine's own interfaces, whatever `localhost` asks: a server
   * on 127.0.0.1 alone isn't reached (`linkBind: "all"`). */
  async hostPort(sandboxId: string, port: number): Promise<string> {
    const domain = freestyleDomain(sandboxId, port);
    if (await this.isPublished(sandboxId, domain, port)) return `https://${domain}`;
    try {
      await this.send("host", "POST", "/tls", {
        action: "allow",
        domain,
        // The two docs name different defaults.
        protocol: "http",
        source: { public: true },
        destination: { vmId: sandboxId, port },
        description: "Opened by Halterio"
      });
    } catch (e) {
      if (!isKind(e, "conflict")) throw e;
      // Its only documented 409 is the account's limit of rules; one made
      // meanwhile by another call would do.
      if (!(await this.isPublished(sandboxId, domain, port))) {
        throw new SandboxError("refused", (e as SandboxError).message, (e as SandboxError).providerCode, PROVIDER, { billingUrl: BILLING_URL });
      }
    }
    return `https://${domain}`;
  }

  private async isPublished(sandboxId: string, domain: string, port: number): Promise<boolean> {
    const { json } = await this.send("host", "GET", `/tls?${new URLSearchParams({ vmId: sandboxId, domain })}`);
    const { rules } = record(json);
    return Array.isArray(rules) && (rules as TlsRule[]).some((rule) => rule.domain === domain && rule.destination?.vmId === sandboxId && rule.destination.port === port);
  }

  /** That the key works (`ProviderDefinition.verify`): all Freestyle says. */
  async account(): Promise<VerifiedAccount> {
    await this.send("read", "GET", "/vms?limit=1&metadata=halterio%3Acomputer", undefined, VERIFY_TIMEOUT_MS);
    return { account: "Freestyle account", capabilities: FREESTYLE_CAPABILITIES };
  }
}

const failed = (reply: ProviderReply, action: SandboxAction): SandboxError => {
  const { status } = reply;
  const body = record(reply.json);
  const code = str(body.code) ?? `http_${status}`;
  const kind = freestyleErrorKind(status, code, (Number(reply.headers.get("retry-after")) || 0) > SLOW_RETRY_S);
  const message = kind === "auth" ? "Freestyle no longer accepts Halterio’s key." : providerWords(str(body.message) ?? `Freestyle answered ${status}.`);
  return new SandboxError(kind, message, code, PROVIDER, {
    ...(status === 403 ? { action } : {}),
    ...(kind === "refused" && status !== 403 ? { billingUrl: BILLING_URL } : {})
  });
};

export const freestyle: ProviderDefinition = {
  info: {
    id: PROVIDER,
    name: NAME,
    uses: ["computers", "sandboxes"],
    connect: ["key"],
    about: "Linux machines, with a free tier to try them.",
    costNote: "Free to start at Freestyle, then from $50 a month.",
    keyUrl: "https://dash.freestyle.sh",
    keyHint: "Make an API key there, or run: npx freestyle@latest tokens create halterio",
    billingUrl: BILLING_URL
  },
  capabilities: FREESTYLE_CAPABILITIES,
  create: ({ credential, capabilities }) => new FreestyleProvider({ apiKey: credential.token, capabilities }),
  verify: (credential) => new FreestyleProvider({ apiKey: credential.token }).account()
};
