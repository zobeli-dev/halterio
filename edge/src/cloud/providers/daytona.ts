/**
 * Daytona (https://www.daytona.com/docs/en) as a `SandboxProvider`, for
 * Cloud sandboxes only. The ONLY module that knows Daytona's URLs, field
 * names, states, error codes and account rules.
 *
 * Wire facts (its v2 API: www.daytona.com/docs/openapi.json and
 * /docs/toolbox-openapi.json, read 2026-12-22; not yet run against a live
 * account):
 * - its defaults throw a sandbox away: without `persistent` it has no disk to
 *   come back to, and it is deleted after five minutes. Every create says
 *   `persistent`, how long it may run and `on_timeout: "stop"`
 *   (/docs/lifecycle.md). A project can have defaults of its own, so the
 *   idle timer and waking are turned off in words too;
 * - the lifetime timer can't be turned off: 24 hours at most, or what the
 *   organization allows. It runs whatever the machine does, and each new
 *   `timeout_seconds` starts it again;
 * - `idempotency_key` makes a repeated create return the same sandbox, for as
 *   long as it exists;
 * - `cores_max` counts cores, and a core is two vCPUs. The guarantees (`cpu`,
 *   `memory_mib`) keep their small defaults: they are billed even while
 *   nothing uses them;
 * - stop is a shutdown that keeps the disk, start a cold boot from it, and
 *   nothing starts the engine there (no systemd). Pause also keeps the memory
 *   and bills for it, so it isn't used;
 * - commands go to the sandbox's own `toolbox_proxy_url` with the same API
 *   key (/docs/process-execution.md). A request may wait ten minutes there,
 *   but proxies on the way may not: each waits less than one;
 * - a public port has a stable address of its own, WebSockets included. Its
 *   traffic neither wakes the sandbox nor counts as activity
 *   (/docs/preview.md);
 * - a key belongs to one project and has permissions, one by one
 *   (/docs/api-keys.md).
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
  type SandboxProvider,
  type SandboxState
} from "../sandbox-provider";
import type { ProviderDefinition, VerifiedAccount } from "./definition";
import { DEFAULT_TIMEOUT_MS, globalFetch, providerFetch, providerWords, type ProviderFetch } from "./http";

export interface DaytonaConfig {
  readonly apiKey: string;
  readonly capabilities?: SandboxCapabilities;
  readonly fetch?: ProviderFetch;
}

const PROVIDER = "daytona";
const API = "https://api.daytona.com";
const WALLET_URL = "https://app.daytona.com/dashboard/billing/wallet";
const SPENDING_URL = "https://app.daytona.com/dashboard/spending";
const LIMITS_URL = "https://app.daytona.com/dashboard/limits";
const VERIFY_TIMEOUT_MS = 10_000;

/** Daytona's rates at full use (www.daytona.com/pricing): $0.0706 a core and
 * $0.0113 a GB each hour, rounded up. It bills what a machine uses, and some
 * regions cost more than these. */
const size = (id: ProviderSize["id"], vcpu: number, memoryGb: number): ProviderSize => ({
  id,
  vcpu,
  memoryGb,
  price: `Up to $${(Math.ceil(((vcpu / 2) * 0.0706 + memoryGb * 0.0113) * 100) / 100).toFixed(2)} an hour`
});

export const DAYTONA_SIZES: readonly ProviderSize[] = [size("small", 2, 4), size("default", 4, 8), size("large", 8, 16), size("xlarge", 16, 32)];

export const DAYTONA_CAPABILITIES: SandboxCapabilities = {
  supervisor: "none",
  linkBind: "all",
  ports: "dynamic",
  createEnv: true,
  ttlRequired: true,
  maxTtlSeconds: 86_400,
  retentionDays: null,
  screen: false,
  gpu: false,
  resizeOnResume: false,
  sizes: DAYTONA_SIZES
};

/** Daytona's sandbox `status` → normalized state. */
export const daytonaState = (status: string): SandboxState => {
  switch (status) {
    case "running":
      return "ready";
    case "pausing":
    case "stopping":
      return "stopping";
    // Someone may pause one in Daytona: a start boots it from its disk too.
    case "paused":
    case "stopped":
      return "stopped";
    case "failed":
    case "lost":
      return "error";
    case "deleting":
    case "deleted":
      return "deleted";
    default:
      // queued · pending · assigned · booting, and anything Daytona adds.
      return "provisioning";
  }
};

/** Its state is about to change by itself. */
const PASSING = new Set(["SANDBOX_TRANSITION_IN_PROGRESS", "DISK_NOT_READY"]);
/** Where each of these is sorted out with Daytona. */
const PAY: Readonly<Record<string, string>> = {
  ORG_SUSPENDED: WALLET_URL,
  PROJECT_BUDGET_EXCEEDED: SPENDING_URL,
  LIMIT_EXCEEDED: LIMITS_URL
};

/** Daytona HTTP status + `code` → normalized kind. */
export const daytonaErrorKind = (status: number, code: string): SandboxErrorKind => {
  if (status === 401) return "auth";
  // An organization's ceiling is a 429 too, and no wait lifts it.
  if (status === 402 || status === 403 || Object.hasOwn(PAY, code)) return "refused";
  if (status === 408 || status === 429 || status >= 500 || PASSING.has(code)) return "retryable";
  if (status === 404) return "notFound";
  if (status === 409) return "conflict";
  return "fatal";
};

const PERMISSIONS: Partial<Record<SandboxAction, string>> = { read: "read:sandboxes", delete: "delete:sandboxes" };
const NEEDED = ["read:sandboxes", "write:sandboxes", "delete:sandboxes"];

/** A sandbox's toolbox, as Daytona's API gives it. The key goes there, so
 * https only; which host is Daytona's to say, and differs by region. */
const toolboxOf = (raw: unknown): string | undefined => {
  try {
    const url = new URL(typeof raw === "string" ? raw : "");
    return url.protocol === "https:" && !url.username && !url.password ? `${url.origin}${url.pathname.replace(/\/+$/, "")}` : undefined;
  } catch {
    return undefined;
  }
};

interface DaytonaSandbox {
  readonly id: string;
  readonly status: string;
  readonly error?: unknown;
  readonly toolbox_proxy_url?: unknown;
}

interface LogPage {
  readonly frames?: readonly { readonly channel?: unknown; readonly data?: unknown }[];
  readonly nextCursor?: unknown;
  readonly eof?: unknown;
}

interface DaytonaProcess {
  readonly id?: unknown;
  readonly state?: unknown;
  readonly exitCode?: unknown;
  readonly reason?: unknown;
  readonly logs?: LogPage | null;
}

const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
const odd = (what: string): SandboxError => new SandboxError("retryable", `Daytona’s answer had no ${what}.`, "invalid_json_response", PROVIDER);

/** How long one request waits for a command. */
const WAIT_MS = 50_000;
/** As much of a command's output as is read. */
const MAX_OUTPUT = 1_048_576;

export class DaytonaProvider implements SandboxProvider {
  readonly name = PROVIDER;
  readonly capabilities: SandboxCapabilities;
  private readonly doFetch: ProviderFetch;

  constructor(private readonly config: DaytonaConfig) {
    this.capabilities = config.capabilities ?? DAYTONA_CAPABILITIES;
    this.doFetch = config.fetch ?? globalFetch;
  }

  /** `url`: a path of the API, or a whole address (the toolbox's). */
  private async request<T>(action: SandboxAction, method: string, url: string, body?: unknown, timeoutMs = DEFAULT_TIMEOUT_MS): Promise<T> {
    const reply = await providerFetch(
      { id: PROVIDER, name: "Daytona" },
      this.doFetch,
      url.startsWith("/") ? `${API}${url}` : url,
      {
        method,
        headers: {
          authorization: `Bearer ${this.config.apiKey}`,
          accept: "application/json",
          ...(body === undefined ? {} : { "content-type": "application/json" })
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) })
      },
      timeoutMs
    );
    if (!reply.ok) {
      const error = (reply.json ?? {}) as { code?: unknown; message?: unknown };
      const code = str(error.code) ?? `http_${reply.status}`;
      const kind = daytonaErrorKind(reply.status, code);
      if (kind === "auth") throw new SandboxError(kind, "Daytona no longer accepts Halterio’s key.", code, PROVIDER);
      if (code === "FORBIDDEN") {
        const permission = PERMISSIONS[action] ?? "write:sandboxes";
        throw new SandboxError(kind, `The Daytona key may not do this. Connect Daytona with a key that has “${permission}”.`, code, PROVIDER, { action });
      }
      const billingUrl = PAY[code] ?? (reply.status === 402 ? WALLET_URL : undefined);
      throw new SandboxError(
        kind,
        providerWords(str(error.message) ?? `Daytona answered HTTP ${reply.status}.`),
        code,
        PROVIDER,
        billingUrl ? { billingUrl } : {}
      );
    }
    if (reply.json === undefined) throw odd("JSON");
    return reply.json as T;
  }

  private path(id: string, suffix = ""): string {
    return `/sandboxes/${encodeURIComponent(id)}${suffix}`;
  }

  /** The longest it may run from now. */
  private lifetime(ttlSeconds: number | null): number {
    const most = this.capabilities.maxTtlSeconds ?? DAYTONA_CAPABILITIES.maxTtlSeconds!;
    return Math.max(1, Math.min(ttlSeconds ?? most, most));
  }

  async create(request: CreateSandbox): Promise<CreatedSandbox> {
    const { sizes } = this.capabilities;
    const { vcpu, memoryGb } = sizes.find((s) => s.id === request.machine) ?? sizes[sizes.length - 1]!;
    const made = await this.request<{ id?: unknown }>("create", "POST", "/sandboxes", {
      idempotency_key: request.idempotencyKey,
      name: request.name,
      labels: request.labels,
      env: request.env,
      persistent: true,
      lifecycle_policy: {
        timeout_seconds: this.lifetime(request.ttlSeconds),
        on_timeout: "stop",
        idle_expiry_seconds: -1,
        wake_on_request: false
      },
      cores_max: vcpu / 2,
      memory_max_mib: memoryGb * 1024,
      wait_seconds: 0
    });
    const id = str(made.id);
    if (!id) throw odd("sandbox");
    return { sandboxId: id };
  }

  /** By its labels: Daytona has no call for an idempotency key alone. Its
   * search can be a few seconds behind. */
  async lookup(key: CreateKey): Promise<string | undefined> {
    const reply = await this.request<{ sandboxes?: readonly { id?: unknown; name?: unknown; status?: unknown }[] }>(
      "read",
      "GET",
      `/sandboxes/search?${new URLSearchParams({ labels: JSON.stringify(key.labels), name_prefix: key.name })}`
    );
    const found = (reply.sandboxes ?? []).find((s) => s.name === key.name && daytonaState(str(s.status) ?? "") !== "deleted");
    return str(found?.id);
  }

  private async read(sandboxId: string): Promise<DaytonaSandbox> {
    const sandbox = await this.request<DaytonaSandbox>("read", "GET", this.path(sandboxId));
    if (typeof sandbox.status !== "string") throw odd("status");
    return sandbox;
  }

  async get(sandboxId: string): Promise<SandboxInfo> {
    try {
      const sandbox = await this.read(sandboxId);
      const state = daytonaState(sandbox.status);
      const error = str(sandbox.error);
      return state === "error" && error ? { state, error: providerWords(error) } : { state };
    } catch (e) {
      if (e instanceof SandboxError && e.kind === "notFound") return { state: "deleted" };
      throw e;
    }
  }

  /** Ask for a state. An earlier ask whose reply was lost makes this one a
   * conflict: it is fine when the sandbox is on its way there. */
  private async move(action: "stop" | "start", sandboxId: string, done: readonly SandboxState[]): Promise<void> {
    try {
      await this.request(action === "stop" ? "stop" : "resume", "POST", this.path(sandboxId, `/${action}`));
    } catch (e) {
      if (!(e instanceof SandboxError && e.kind === "conflict")) throw e;
      if (!done.includes((await this.get(sandboxId)).state)) throw e;
    }
  }

  async stop(sandboxId: string): Promise<void> {
    await this.move("stop", sandboxId, ["stopping", "stopped"]);
  }

  /** The timer first: it may have run out while the sandbox was stopped. */
  async resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    await this.extendTtl(sandboxId, options.ttlSeconds);
    await this.move("start", sandboxId, ["provisioning", "ready"]);
  }

  async delete(sandboxId: string): Promise<{ operationId?: string }> {
    await this.request("delete", "DELETE", this.path(sandboxId));
    return {};
  }

  async extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    await this.request("update", "PATCH", this.path(sandboxId, "/lifecycle-policy"), { timeout_seconds: this.lifetime(ttlSeconds) });
  }

  /** Never sent twice: after a lost reply it may still run, so only
   * idempotent scripts go through here. */
  async exec(sandboxId: string, options: { command: string; timeoutSeconds: number }): Promise<ExecResult> {
    const sandbox = await this.read(sandboxId);
    const state = daytonaState(sandbox.status);
    if (state !== "ready") {
      const kind = state === "provisioning" ? "retryable" : state === "deleted" ? "notFound" : "conflict";
      throw new SandboxError(kind, "The sandbox isn’t running.", sandbox.status, PROVIDER);
    }
    const toolbox = toolboxOf(sandbox.toolbox_proxy_url);
    if (!toolbox) throw odd("address for commands");
    const processes = `${toolbox}/${encodeURIComponent(sandboxId)}/processes`;
    const until = Date.now() + (options.timeoutSeconds + 60) * 1000;
    let process = await this.request<DaytonaProcess>("exec", "POST", `${processes}?waitMs=${WAIT_MS}&logs=text`, {
      kind: "exec",
      shellCommand: options.command,
      timeoutMs: options.timeoutSeconds * 1000
    });
    const id = str(process.id);
    if (!id) throw odd("command");
    const one = `${processes}/${encodeURIComponent(id)}`;
    const page = process.state === "terminal" ? process.logs : undefined;
    while (process.state !== "terminal") {
      if (Date.now() > until) return { exitCode: null, stdout: "", stderr: "", timedOut: true };
      // Its own answer can't tell "still running" from "ran out of time".
      await this.request("exec", "GET", `${one}/wait?timeoutMs=${WAIT_MS}`);
      process = await this.request<DaytonaProcess>("exec", "GET", one);
    }
    return {
      exitCode: typeof process.exitCode === "number" ? process.exitCode : null,
      ...(await this.output(one, page)),
      timedOut: process.reason === "timed_out"
    };
  }

  /** A finished command's output, from its first page on. */
  private async output(url: string, first: LogPage | null | undefined): Promise<{ stdout: string; stderr: string }> {
    const streams = { stdout: "", stderr: "" };
    let page = first ?? (await this.request<LogPage>("exec", "GET", `${url}/logs`));
    for (;;) {
      for (const { channel, data } of page.frames ?? []) {
        if ((channel === "stdout" || channel === "stderr") && typeof data === "string") streams[channel] += data;
      }
      const cursor = str(page.nextCursor);
      if (page.eof === true || !page.frames?.length || !cursor || streams.stdout.length + streams.stderr.length > MAX_OUTPUT) return streams;
      page = await this.request<LogPage>("exec", "GET", `${url}/logs?cursor=${encodeURIComponent(cursor)}`);
    }
  }

  async hostPort(sandboxId: string, port: number): Promise<string> {
    // `public`: no token in the address (the engine's Noise handshake is the gate).
    const reply = await this.request<{ url?: unknown }>("host", "PUT", this.path(sandboxId, `/ports/${port}`), { public: true });
    const url = str(reply.url);
    if (!url?.startsWith("https://")) throw odd("address");
    return url.split(/[?#]/)[0]!.replace(/\/+$/, "");
  }

  /** Whose key it is and what it can start (`ProviderDefinition.verify`). */
  async account(): Promise<VerifiedAccount> {
    const key = await this.request<{
      project_id?: unknown;
      project_permissions?: unknown;
      context?: { org_id?: unknown; org_name?: unknown; project_name?: unknown };
    }>("read", "GET", "/api-keys/current", undefined, VERIFY_TIMEOUT_MS);
    const org = str(key.context?.org_id);
    const project = str(key.project_id);
    if (!org || !project) throw odd("account");
    const has = new Set(Array.isArray(key.project_permissions) ? key.project_permissions : []);
    const missing = NEEDED.filter((permission) => !has.has(permission));
    if (missing.length) {
      throw new SandboxError(
        "refused",
        `That Daytona key lacks ${missing.map((p) => `“${p}”`).join(", ")}. Make one that has ${missing.length === 1 ? "it" : "them"}.`,
        "missing_permission",
        PROVIDER
      );
    }
    // Both are optional: without them, Daytona's published values hold.
    const limits = has.has("read:limits") ? await this.request<DaytonaLimits>("read", "GET", `/orgs/${encodeURIComponent(org)}/limits`, undefined, VERIFY_TIMEOUT_MS) : {};
    const budget = has.has("read:spending") ? await this.request<{ exceeded_at?: unknown }>("read", "GET", "/usage/budget", undefined, VERIFY_TIMEOUT_MS) : {};
    const orgName = str(key.context?.org_name);
    const projectName = str(key.context?.project_name);
    return {
      accountKey: `${org}/${project}`,
      account: orgName ? (projectName ? `${orgName} (${projectName})` : orgName) : (projectName ?? "Daytona project"),
      capabilities: daytonaCapabilities(limits),
      ...(budget.exceeded_at ? { problem: { message: "This Daytona project has reached its monthly budget.", billingUrl: SPENDING_URL } } : {})
    };
  }
}

interface DaytonaLimits {
  readonly sandbox_timeout?: { readonly max_seconds?: unknown };
  readonly sandbox_resources?: { readonly max_cores?: unknown; readonly max_memory_mib?: unknown };
}

/** Daytona's capabilities as this organization has them. */
export const daytonaCapabilities = (limits: DaytonaLimits): SandboxCapabilities => {
  const most = (v: unknown): number => (typeof v === "number" && v > 0 ? v : Infinity);
  const longest = most(limits.sandbox_timeout?.max_seconds);
  const cores = most(limits.sandbox_resources?.max_cores);
  const memory = most(limits.sandbox_resources?.max_memory_mib);
  const sizes = DAYTONA_SIZES.filter((s) => s.vcpu / 2 <= cores && s.memoryGb * 1024 <= memory);
  return {
    ...DAYTONA_CAPABILITIES,
    ...(longest === Infinity ? {} : { maxTtlSeconds: longest }),
    sizes: sizes.length ? sizes : DAYTONA_SIZES.slice(0, 1)
  };
};

export const daytona: ProviderDefinition = {
  info: {
    id: PROVIDER,
    name: "Daytona",
    uses: ["sandboxes"],
    connect: ["key"],
    about: "Linux machines for sandboxes, billed by what they use.",
    costNote: "You pay Daytona for what a sandbox uses while it runs, and a little for its disk while it’s stopped. Some of its regions cost more than the prices here.",
    keyUrl: "https://app.daytona.com/dashboard/keys",
    keyHint: "Allow: read:sandboxes, write:sandboxes, delete:sandboxes. Also read:limits and read:spending, to know your limits.",
    billingUrl: WALLET_URL
  },
  capabilities: DAYTONA_CAPABILITIES,
  create: ({ credential, capabilities }) => new DaytonaProvider({ apiKey: credential.token, capabilities }),
  verify: (credential) => new DaytonaProvider({ apiKey: credential.token }).account()
};
