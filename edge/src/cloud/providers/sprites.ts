/**
 * Fly.io Sprites (Sprites 2) as a `SandboxProvider`. The ONLY module that
 * knows its URLs, field names, state vocabulary, headers and error codes.
 *
 * Wire facts, from https://api.sprites.dev/openapi.json?version=2026-12-01
 * and the pages named (read 2026-12-23; no live account has been used):
 * - every call carries `Sprites-Api-Version: 2026-12-01`;
 * - a name is unique in its organization and part of its addresses
 *   (`NAME-ORGCODE` and `SERVICE--NAME--default--ORG`, one DNS label of at
 *   most 63 characters: concepts/services.md), so machines get a short name
 *   made from the idempotency key. A taken one is 409 `already_exists`;
 *   labels say whether it is ours;
 * - `status`: `running` is up; `warm`, `suspended` and `cold` are all
 *   stopped, their disk kept (concepts/lifecycle.md). `deleting` still
 *   answers for a while after DELETE;
 * - a Sprite sleeps after 30 idle seconds unless `auto_idle` is false
 *   (keeping-sprites-running.md). Only commands and open connections count
 *   as use, not what runs by itself;
 * - any request to a public address wakes a stopped Sprite, which then runs
 *   (and bills) with nobody watching. So `stop` closes the addresses first
 *   and `resume` opens them again; the addresses themselves never change;
 * - the base image runs systemd, and its units start at every start. The
 *   user is `sprite`, with sudo. `exec` wakes a stopped Sprite;
 * - an app must listen on 0.0.0.0 to be reached; a connection that is
 *   silent for 5 minutes is closed (concepts/services.md);
 * - start, stop, exec and most updates answer HTTP 200 with NDJSON whose
 *   last line can be `{"type":"error"}`. `url_settings` is sent alone;
 * - CPU and memory are ceilings (use is billed), and change at the next
 *   cold start; there is no env at create;
 * - 402 is `application/problem+json` with a `resolve_url`; 429 comes with
 *   `Retry-After`; `compute_provider_not_enabled` is an organization still
 *   on Sprites 1 (sprites-2/overview.md#get-access).
 */
import { COMPUTER_LINK_PORT } from "../computer-script";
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
import { billingLink, type ProviderDefinition, type VerifiedAccount } from "./definition";
import { DEFAULT_TIMEOUT_MS, globalFetch, providerFetch, providerWords, type ProviderFetch, type ProviderReply } from "./http";

export interface SpritesConfig {
  readonly token: string;
  /** Default `https://api.sprites.dev/v1`. */
  readonly base?: string;
  readonly capabilities?: SandboxCapabilities;
  readonly fetch?: ProviderFetch;
}

const PROVIDER = "sprites";
const NAME = "Fly.io Sprites";
const DEFAULT_BASE = "https://api.sprites.dev/v1";
const API_VERSION = "2026-12-01";
const BILLING_URL = "https://fly.io/dashboard/personal/billing";
const BILLING_HOSTS = ["fly.io"];
const VERIFY_TIMEOUT_MS = 10_000;
/** Create, start and stop answer when they are done; a cold stop gives the
 * machine 90 seconds to write its disk back. */
const LIFECYCLE_TIMEOUT_MS = 110_000;
/** A rate limit longer than this won't clear while a step waits. */
const SLOW_RETRY_S = 900;

/** Ceilings: $0.0385 per CPU-hour and $0.021875 per GB-hour of what is used
 * (sprites-2/overview.md#pricing), here with everything in use and rounded
 * up. The disk is billed too, also while the machine is stopped. */
export const SPRITES_SIZES: readonly ProviderSize[] = [
  { id: "small", vcpu: 2, memoryGb: 4, price: "up to $0.17 an hour" },
  { id: "default", vcpu: 4, memoryGb: 8, price: "up to $0.33 an hour" },
  { id: "large", vcpu: 8, memoryGb: 16, price: "up to $0.66 an hour" },
  { id: "xlarge", vcpu: 16, memoryGb: 32, price: "up to $1.32 an hour" }
];

export const SPRITES_CAPABILITIES: SandboxCapabilities = {
  supervisor: "systemd",
  linkBind: "all",
  ports: "dynamic",
  createEnv: false,
  ttlRequired: false,
  // The longest `idle_timeout_ms`.
  maxTtlSeconds: 86_400,
  retentionDays: null,
  screen: false,
  gpu: false,
  resizeOnResume: true,
  sizes: SPRITES_SIZES
};

/** `Sprite.status` → normalized state. */
export const spritesState = (status: string): SandboxState => {
  switch (status) {
    case "running":
      return "ready";
    case "warm":
    case "suspended":
    case "cold":
      return "stopped";
    case "deleting":
      return "deleted";
    case "error":
      return "error";
    default:
      return "provisioning";
  }
};

/** Paying Fly.io is the way out of these. */
const PAY = new Set(["free_plan_limit", "sprite_spend_limit_reached"]);
/** Worth asking again although the status doesn't say so (in a stream it is
 * always 200). */
const TRANSIENT = new Set([
  "name_being_deleted",
  "rate_limited",
  "org_limit_exceeded",
  "sprite_creation_rate_limited",
  "concurrent_sprite_limit_exceeded",
  "sprite_start_failed",
  "sprite_repairing",
  "storage_busy",
  "operation_timeout",
  "exec_stream_lost"
]);

/** Status + code → normalized kind. `status` is 0 for an error inside a
 * stream; `slow`: a rate limit that won't clear while a step waits. */
export const spritesErrorKind = (status: number, code: string, slow = false): SandboxErrorKind => {
  if (status === 401 || code === "unauthorized") return "auth";
  if (status === 402 || status === 403 || PAY.has(code) || code === "forbidden" || code === "compute_provider_not_enabled") return "refused";
  if (status === 429) return slow ? "refused" : "retryable";
  if (status === 404 || code === "not_found") return "notFound";
  if (TRANSIENT.has(code) || status === 408 || status === 425 || status >= 500) return "retryable";
  if (status === 409 || code === "already_exists" || code === "already_running") return "conflict";
  // A stream that broke off with a code we don't know: the steps ask again.
  return status === 0 ? "retryable" : "fatal";
};

interface Failure {
  readonly code: string;
  readonly message: string;
  readonly retryable?: boolean;
  readonly resolveUrl?: unknown;
}

const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
const record = (v: unknown): Record<string, unknown> => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {});

/** The error shapes of the API: `{error: {code, message}}`, `{error: "words",
 * code?, message?}`, `{errors}` and problem JSON. */
const failureOf = (body: unknown, status: number): Failure => {
  const top = record(body);
  const nested = record(top.error);
  const words = str(top.error);
  // Some answers put the code itself where others put a sentence.
  const wordCode = words && /^[a-z0-9]+(_[a-z0-9]+)+$/.test(words) ? words : undefined;
  const invalid = top.errors === undefined ? undefined : JSON.stringify(top.errors).replace(/["{}[\]]+/g, " ");
  return {
    code: str(nested.code) ?? str(top.code) ?? wordCode ?? `http_${status}`,
    message: providerWords(
      str(nested.message) ?? str(top.detail) ?? str(top.message) ?? (wordCode ? undefined : words) ?? invalid ?? wordCode ?? `Fly.io answered ${status}.`
    ),
    ...(typeof top.retryable === "boolean" ? { retryable: top.retryable } : {}),
    resolveUrl: top.resolve_url ?? top.upgrade_url
  };
};

const failed = (failure: Failure, status: number, action: SandboxAction, retryAfter = 0): SandboxError => {
  const { code } = failure;
  let kind = spritesErrorKind(status, code, retryAfter > SLOW_RETRY_S);
  if (kind === "conflict" && failure.retryable === true) kind = "retryable";
  const pay = kind === "refused" && (status === 402 || status === 429 || PAY.has(code));
  let { message } = failure;
  if (kind === "auth") message = "Fly.io no longer accepts Halterio’s token.";
  else if (code === "compute_provider_not_enabled") message = NEEDS_SPRITES_2;
  else if (kind === "refused" && !pay) {
    message = `The Fly.io token may not do this (${failure.message}). Connect Fly.io Sprites again with a token for the whole organization.`;
  }
  return new SandboxError(kind, message, code, PROVIDER, {
    ...(kind === "refused" && !pay && code !== "compute_provider_not_enabled" ? { action } : {}),
    ...(pay ? { billingUrl: billingLink(failure.resolveUrl, BILLING_HOSTS, BILLING_URL) } : {})
  });
};

const NEEDS_SPRITES_2 = "Your Fly.io organization still makes Sprites 1 machines. An admin can turn on Sprites 2 in its settings at Fly.io.";

interface Sprite {
  readonly id: string;
  readonly name: string;
  readonly status: string;
  readonly url?: string | null;
  readonly labels?: readonly string[];
  readonly created_at_ms?: number;
  readonly url_settings?: { readonly auth?: string; readonly services?: Readonly<Record<string, { readonly auth?: string }>> };
  readonly services?: Readonly<Record<string, { readonly endpoint?: { readonly port?: number } | null; readonly public_url?: string }>>;
  readonly backend?: string | null;
  readonly last_error?: string | null;
  readonly last_error_message?: string | null;
}

/** The service at the Sprite's own address: Direct Link's. */
const LINK_SERVICE = "http";
const portService = (port: number): string => `p${port}`;
const isPortService = (name: string): boolean => /^p\d{1,5}$/.test(name);

/** Everything of ours that answers the internet, set to `auth`. */
const addresses = (sprite: Sprite, auth: "public" | "sprite") => {
  const services = Object.fromEntries(Object.keys(sprite.services ?? {}).filter(isPortService).map((name) => [name, { auth }]));
  return { url_settings: { auth, ...(Object.keys(services).length ? { services } : {}) } };
};

const isOpen = (sprite: Sprite, service: string): boolean =>
  (service === LINK_SERVICE ? sprite.url_settings?.auth : sprite.url_settings?.services?.[service]?.auth) === "public";

const ourServices = (sprite: Sprite): readonly string[] => [LINK_SERVICE, ...Object.keys(sprite.services ?? {}).filter(isPortService)];

const isOurs = (sprite: Sprite, labels: readonly string[]): boolean => labels.every((label) => sprite.labels?.includes(label));

const labelsOf = (labels: CreateSandbox["labels"]): readonly string[] => Object.entries(labels).map(([key, value]) => `${key}=${value}`);

/** Auto-stop: never, or once nothing has used it for that long. */
const idlePolicy = (ttlSeconds: number | null) =>
  ttlSeconds === null
    ? { auto_idle: false }
    : { auto_idle: "warm", idle_timeout_ms: Math.min(86_400, Math.max(10, ttlSeconds)) * 1000 };

const sizeConfig = (machine: SandboxMachine) => {
  const size = SPRITES_SIZES.find((s) => s.id === machine) ?? SPRITES_SIZES[1]!;
  return { max_cpus: size.vcpu, max_ram_gb: size.memoryGb };
};

/** A name that leaves room in a DNS label for a port and the organization. */
export const spriteName = async (idempotencyKey: string): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(idempotencyKey));
  return `halterio-${[...new Uint8Array(digest, 0, 6)].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
};

/** A machine is its name and its id: a name can come back as another one. */
const sandboxIdOf = (sprite: Sprite): string => `${sprite.name}.${sprite.id}`;
const nameOf = (sandboxId: string): string => sandboxId.split(".", 1)[0]!;

const isGone = (e: unknown): boolean => e instanceof SandboxError && e.kind === "notFound";
const hasCode = (e: unknown, code: string): boolean => e instanceof SandboxError && e.providerCode === code;

export class SpritesProvider implements SandboxProvider {
  readonly name = PROVIDER;
  readonly capabilities: SandboxCapabilities;
  private readonly base: string;
  private readonly token: string;
  private readonly doFetch: ProviderFetch;

  constructor(config: SpritesConfig) {
    this.token = config.token;
    this.capabilities = config.capabilities ?? SPRITES_CAPABILITIES;
    this.base = (config.base ?? DEFAULT_BASE).replace(/\/+$/, "");
    this.doFetch = config.fetch ?? globalFetch;
  }

  private async send(action: SandboxAction, method: string, path: string, body?: unknown, timeoutMs = DEFAULT_TIMEOUT_MS): Promise<ProviderReply> {
    const reply = await providerFetch(
      { id: PROVIDER, name: NAME },
      this.doFetch,
      `${this.base}${path}`,
      {
        method,
        headers: {
          authorization: `Bearer ${this.token}`,
          accept: "application/json",
          "sprites-api-version": API_VERSION,
          ...(body === undefined ? {} : { "content-type": "application/json" })
        },
        body: body === undefined ? undefined : JSON.stringify(body)
      },
      timeoutMs
    );
    if (!reply.ok) throw failed(failureOf(reply.json, reply.status), reply.status, action, Number(reply.headers.get("retry-after")) || 0);
    return reply;
  }

  private async sprite(action: SandboxAction, method: string, path: string, body?: unknown, timeoutMs?: number): Promise<Sprite> {
    const { json } = await this.send(action, method, path, body, timeoutMs);
    const sprite = record(json);
    if (!str(sprite.id) || !str(sprite.name) || !str(sprite.status)) {
      throw new SandboxError("retryable", "Fly.io’s answer had no Sprite in it.", "invalid_json_response", PROVIDER);
    }
    return json as Sprite;
  }

  /** A call that answers with NDJSON: its lines, or the error it ended in. */
  private async stream(action: SandboxAction, method: string, path: string, body: unknown, timeoutMs?: number): Promise<Record<string, unknown>[]> {
    const lines = linesOf((await this.send(action, method, path, body, timeoutMs)).text);
    const error = lines.find((line) => line.type === "error");
    if (error) throw failed(failureOf(error, 0), 0, action);
    return lines;
  }

  private path(sandboxId: string, suffix = ""): string {
    return `/sprites/${encodeURIComponent(nameOf(sandboxId))}${suffix}`;
  }

  /** The machine with this id; `notFound` once Fly.io is deleting it, or when
   * another one has its name. */
  private async find(sandboxId: string, action: SandboxAction): Promise<Sprite> {
    const sprite = await this.sprite(action, "GET", this.path(sandboxId));
    if (sprite.status === "deleting" || sandboxIdOf(sprite) !== sandboxId) {
      throw new SandboxError("notFound", "Fly.io has no such Sprite.", "not_found", PROVIDER);
    }
    return sprite;
  }

  private open(sprite: Sprite, action: SandboxAction): Promise<Sprite> {
    return this.sprite(action, "PUT", this.path(sprite.name), addresses(sprite, "public"));
  }

  async create(request: CreateSandbox): Promise<CreatedSandbox> {
    const name = await spriteName(request.idempotencyKey);
    const labels = labelsOf(request.labels);
    let sprite: Sprite;
    try {
      sprite = await this.sprite(
        "create",
        "POST",
        "/sprites",
        {
          name,
          labels,
          config: { ...sizeConfig(request.machine), ...idlePolicy(request.ttlSeconds) },
          services: { [LINK_SERVICE]: { endpoint: { port: COMPUTER_LINK_PORT, protocol: "http" } } },
          url_settings: { auth: "public" },
          start: true
        },
        LIFECYCLE_TIMEOUT_MS
      );
    } catch (e) {
      if (!hasCode(e, "already_exists")) throw e;
      // Made by an earlier try whose answer was lost.
      sprite = await this.sprite("create", "GET", this.path(name));
      if (!isOurs(sprite, labels)) {
        throw new SandboxError("conflict", `Your Fly.io organization already has a Sprite called ${name}.`, "already_exists", PROVIDER);
      }
      // That try may have made it and not started it.
      if (sprite.backend !== "sprites_1" && !["ready", "provisioning"].includes(spritesState(sprite.status))) await this.start(sprite.name);
    }
    if (sprite.backend === "sprites_1") {
      // The older kind can't stay awake or change size: not kept.
      await this.send("delete", "DELETE", this.path(name));
      throw new SandboxError("refused", NEEDS_SPRITES_2, "compute_provider_not_enabled", PROVIDER);
    }
    const sandboxId = sandboxIdOf(sprite);
    return typeof sprite.created_at_ms === "number" ? { sandboxId, createdAt: sprite.created_at_ms } : { sandboxId };
  }

  async lookup(key: CreateKey): Promise<string | undefined> {
    try {
      const sprite = await this.sprite("read", "GET", this.path(await spriteName(key.idempotencyKey)));
      return sprite.status !== "deleting" && isOurs(sprite, labelsOf(key.labels)) ? sandboxIdOf(sprite) : undefined;
    } catch (e) {
      if (isGone(e)) return undefined;
      throw e;
    }
  }

  private async start(sandboxId: string): Promise<void> {
    try {
      await this.stream("resume", "POST", this.path(sandboxId, "/start"), { cold: true }, LIFECYCLE_TIMEOUT_MS);
    } catch (e) {
      if (!hasCode(e, "already_running")) throw e;
    }
  }

  async get(sandboxId: string): Promise<SandboxInfo> {
    let sprite: Sprite;
    try {
      sprite = await this.find(sandboxId, "read");
    } catch (e) {
      if (isGone(e)) return { state: "deleted" };
      throw e;
    }
    const state = spritesState(sprite.status);
    // Up with its address closed: started at Fly.io, or a stop that failed
    // after closing it. A machine that is up is reachable.
    if (state === "ready" && !isOpen(sprite, LINK_SERVICE)) {
      try {
        await this.open(sprite, "resume");
      } catch (e) {
        if (e instanceof SandboxError && e.kind === "auth") throw e;
        console.warn("sprites: couldn't open the address of a running machine", e instanceof SandboxError ? e.providerCode : "");
      }
    }
    const error = state === "error" ? str(sprite.last_error_message) ?? str(sprite.last_error) : undefined;
    return error ? { state, error: providerWords(error) } : { state };
  }

  async stop(sandboxId: string): Promise<void> {
    const sprite = await this.find(sandboxId, "stop");
    await this.close(sprite);
    if (sprite.status === "cold") return;
    // Cold: a warm or suspended one would come back without a boot.
    await this.stream("stop", "POST", this.path(sandboxId, "/stop"), { cold: true }, LIFECYCLE_TIMEOUT_MS);
    // A `get` in between saw it running and closed, and opened it again.
    await this.close(await this.find(sandboxId, "stop"));
  }

  private async close(sprite: Sprite): Promise<void> {
    if (!ourServices(sprite).some((service) => isOpen(sprite, service))) return;
    await this.sprite("stop", "PUT", this.path(sprite.name), addresses(sprite, "sprite"));
  }

  async resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    const sprite = await this.find(sandboxId, "resume");
    await this.stream("resume", "PUT", this.path(sandboxId), {
      config: { ...idlePolicy(options.ttlSeconds), ...(options.machine ? sizeConfig(options.machine) : {}) }
    });
    await this.start(sandboxId);
    // Last, so that one that didn't start stays closed.
    await this.open(sprite, "resume");
  }

  async delete(sandboxId: string): Promise<{ operationId?: string }> {
    await this.find(sandboxId, "delete");
    await this.send("delete", "DELETE", this.path(sandboxId));
    return {};
  }

  async extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    await this.stream("update", "PUT", this.path(sandboxId), { config: idlePolicy(ttlSeconds) });
  }

  async exec(sandboxId: string, options: { command: string; timeoutSeconds: number }): Promise<ExecResult> {
    const { text } = await this.send(
      "exec",
      "POST",
      this.path(sandboxId, "/exec"),
      { command: options.command, timeout_ms: Math.min(options.timeoutSeconds, 600) * 1000, stream: true },
      (options.timeoutSeconds + 60) * 1000
    );
    const lines = linesOf(text);
    const said = (type: "stdout" | "stderr") => lines.filter((line) => line.type === type).map((line) => str(line.data) ?? "").join("");
    const error = lines.find((line) => line.type === "error");
    if (error) {
      const failure = failureOf(error, 0);
      if (failure.code === "exec_timeout") return { exitCode: null, stdout: said("stdout"), stderr: said("stderr"), timedOut: true };
      throw failed(failure, 0, "exec");
    }
    const result = lines.find((line) => line.type === "exec");
    if (!result) throw new SandboxError("retryable", "Fly.io lost the command’s output.", "exec_stream_lost", PROVIDER);
    const whole = result.truncated !== true;
    return {
      exitCode: typeof result.exit_status === "number" ? result.exit_status : null,
      stdout: (whole ? str(result.stdout) : undefined) ?? said("stdout"),
      stderr: (whole ? str(result.stderr) : undefined) ?? said("stderr"),
      timedOut: false
    };
  }

  /** Always the machine's own interfaces, whatever `localhost` asks: Fly.io
   * reaches nothing that listens on 127.0.0.1 alone (`linkBind: "all"`). */
  async hostPort(sandboxId: string, port: number): Promise<string> {
    let sprite = await this.find(sandboxId, "host");
    const service = sprite.services?.[LINK_SERVICE]?.endpoint?.port === port ? LINK_SERVICE : portService(port);
    if (service !== LINK_SERVICE && sprite.services?.[service]?.endpoint?.port !== port) {
      await this.stream("host", "PUT", this.path(sandboxId, `/services/${service}`), {
        endpoint: { port, protocol: "http" },
        description: `Port ${port}, opened by Halterio`
      });
    }
    if (!isOpen(sprite, service)) {
      const url_settings = service === LINK_SERVICE ? { auth: "public" } : { services: { [service]: { auth: "public" } } };
      await this.sprite("host", "PUT", this.path(sandboxId), { url_settings });
      sprite = await this.find(sandboxId, "host");
    }
    const url = str(service === LINK_SERVICE ? sprite.url : sprite.services?.[service]?.public_url);
    if (!url || !/^https:\/\/[^/?#]+\/?$/.test(url)) {
      throw new SandboxError("retryable", "Fly.io hasn’t given this port an address yet.", "invalid_json_response", PROVIDER);
    }
    if (new URL(url).hostname.split(".", 1)[0]!.length > 63) {
      throw new SandboxError("refused", "Your Fly.io organization’s name is too long for the address of another port.", "address_too_long", PROVIDER);
    }
    return url.replace(/\/$/, "");
  }

  /** Whose token it is (`ProviderDefinition.verify`). */
  async account(): Promise<VerifiedAccount> {
    const { json } = await this.send("read", "GET", "/sprites?prefix=halterio-&max_results=1", undefined, VERIFY_TIMEOUT_MS);
    const list = record(json);
    const org = str(list.name) ?? str(record(list.org).name);
    if (!org) throw new SandboxError("retryable", "Fly.io didn’t say which organization this token is for.", "invalid_json_response", PROVIDER);
    // A token made with chosen privileges says so; the rest can't be read
    // off one, and shows as a refusal at the first call it may not make.
    const { privileges, caveats, policy } = record((await this.send("read", "GET", "/tokens/self", undefined, VERIFY_TIMEOUT_MS)).json);
    const limited = LIMITS.some((limit) => (record(policy)[limit] ?? null) !== null);
    if (limited || (Array.isArray(privileges) && !privileges.includes("sprite.full_access")) || (Array.isArray(caveats) && caveats.some(narrows))) {
      throw new SandboxError(
        "refused",
        "This Fly.io token may only do some things or reach some Sprites. Make one on your organization’s Sprites tokens page, for all of it. An expiry date is fine.",
        "forbidden",
        PROVIDER,
        { action: "create" }
      );
    }
    return { accountKey: org, account: org, capabilities: SPRITES_CAPABILITIES };
  }
}

/** Limits a token to some Sprites, names, labels, actions or services, or to
 * a number of Sprites (scoped-tokens.md). Even one for every Sprite and every
 * action then can't change an address or a size, which takes an
 * administrator's token. A date it ends on is none of these. */
const NARROWS = /^(sprites?|sprite.+|name_?prefix|create_?limits?|labels?|services?|connectors?|privileges?|ssh.*)$/i;

const narrows = (raw: unknown): boolean => {
  const { type, body } = record(raw);
  // One the server can't read, which denies everything.
  if (body === null) return true;
  const { ifs } = record(body);
  return (typeof type === "string" && NARROWS.test(type)) || (Array.isArray(ifs) && ifs.some(narrows));
};

/** The same limits as a token made with a policy has them. */
const LIMITS = ["label", "max_sprites_total", "name_prefix", "sprite_id", "sprite_name"];

const linesOf = (text: string): Record<string, unknown>[] =>
  text.split("\n").flatMap((line) => {
    if (!line.trim()) return [];
    try {
      return [record(JSON.parse(line))];
    } catch {
      // Cut off mid-line: what came before still counts.
      return [];
    }
  });

export const sprites: ProviderDefinition = {
  info: {
    id: PROVIDER,
    name: NAME,
    uses: ["computers", "sandboxes"],
    connect: ["key"],
    about: "Linux machines in the US East that cost little asleep.",
    costNote: "No monthly fee at Fly.io: you pay for what runs, and a little for storage.",
    keyUrl: "https://fly.io/dashboard/personal/sprites/tokens",
    keyHint: "Choose your organization there and make a token for all of it. It needs Sprites 2.",
    keyPlaceholder: "fm2_…",
    billingUrl: BILLING_URL
  },
  capabilities: SPRITES_CAPABILITIES,
  create: ({ credential, capabilities }) => new SpritesProvider({ token: credential.token, capabilities }),
  verify: (credential) => new SpritesProvider({ token: credential.token }).account()
};
