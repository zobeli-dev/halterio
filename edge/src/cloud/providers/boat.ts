/**
 * Boat (https://docs.boat.dev) as a `SandboxProvider`. The ONLY module that
 * knows Boat's URLs, field names, state vocabulary, headers, error codes and
 * account rules; everything else speaks sandbox-provider.ts.
 *
 * Wire facts (verified against the live API):
 * - the lifecycle field is `sandbox.state` (action replies also carry a
 *   coarse top-level `status` like "archiving" — not the state);
 * - machines are created `noEnv: true` (nothing of the person's Boat
 *   environment reaches one, for good) unless `signIns` asks for it: then a
 *   machine gets what their default environment passes, by its own switches
 *   (agent sign-ins, GitHub, secrets, a Boat key). Claude's is in the
 *   variables of a login shell, which Boat keeps current, and Codex's in
 *   `~/.codex/auth.json`;
 * - what a machine needs of Halterio's is passed as per-sandbox `env`, which
 *   `exec` commands see, and it carries Halterio's `labels`;
 * - `Idempotency-Key` makes create retry-safe (same key + same body; a
 *   different body is 409 `idempotency_key_reused`), for 24 hours;
 * - `from` takes another account's share code (`bsh_…`): Halterio's base
 *   image (`BOAT_BASE_SHARE`). A machine from a code Boat refuses is made
 *   from the plain image instead, and the installer does the rest;
 * - a machine made from a `noEnv` one's snapshot is `noEnv` too, for good
 *   and whatever the create asks; only `holdsCreatorLogins` says so (seen
 *   live 2026-12-29). The base image is built `noEnv`, so a machine with
 *   `signIns` starts from the plain image;
 * - DELETE requires `X-Ascii-Confirm-Delete: {id}`;
 * - commands are never retried by Boat and may still be running after a
 *   502, so only idempotent scripts go through `exec`;
 * - scoped API keys answer 403 `api_key_action_forbidden` with
 *   `error.details.action` naming the missing permission; an OAuth token
 *   whose scope the person unticked answers the same;
 * - `GET /limits?include=features` says what the account can start: its
 *   machine types, whether it must pay first, and the trial's longest
 *   auto-stop (`trialComputeCapSeconds`; null outside a trial);
 * - an OAuth sign-in with only an organization ticked can't create: the
 *   default environment is in Personal, and Boat answers 403
 *   `api_key_sandbox_forbidden`. `GET /orgs` lists only the ticked places;
 * - a login has several places (Personal and its organizations: `GET /orgs`),
 *   each with its own machines and bill. `X-Boat-Org` names one, and without
 *   it Boat uses whichever the person last made active, so every call of a
 *   connection carries the place it was connected with;
 * - a machine made in an organization is open to all its members unless
 *   create says `visibility: "private"` (ignored for Personal);
 * - `POST …/desktop` and `POST …/browser` (docs.boat.dev/desktop-streaming)
 *   return a page that plays the screen over WebRTC, 1920x1080 at 60 fps:
 *   `desktopUrl` is `https://{sub}-desktop.on.boat.dev/stream.html?…#token=…`
 *   and `browserUrl` is `https://{sub}-8190.on.boat.dev/stream.html?_token=…#token=…`.
 *   The page must be opened within 10 minutes and a reload needs a new one;
 *   the key needs the `desktop` action; a machine still preparing the stream
 *   answers `desktop_not_ready` / `browser_not_ready`. `overlay=0` in the
 *   query hides Boat's own side panel and stats;
 * - the browser view's setup on the machine fails after a long stop until its
 *   Sunshine restarts, so `screen` repairs that first (boat-browser-stream.ts).
 */
import { BOAT_BROWSER_STREAM_REPAIR_TIMEOUT_S, boatBrowserStreamRepairCommand } from "./boat-browser-stream";
import { BOAT_OPEN_LINK_NOT_RUNNING, BOAT_OPEN_LINK_TIMEOUT_S, boatOpenLinkCommand } from "./boat-open-link";
import type { Env } from "../../env";
import {
  SandboxError,
  type CreatedSandbox,
  type CreateKey,
  type CreateSandbox,
  type ExecResult,
  type ResumeOptions,
  type SandboxAction,
  type SandboxCapabilities,
  type SandboxErrorKind,
  type SandboxInfo,
  type SandboxProvider,
  type ProviderSize,
  type SandboxScreen,
  type SandboxState,
  type ScreenTheme,
  type ScreenView
} from "../sandbox-provider";
import { billingLink, type ProviderCredential, type ProviderDefinition, type VerifiedAccount } from "./definition";
import { DEFAULT_TIMEOUT_MS, globalFetch, providerFetch, providerWords, type ProviderFetch } from "./http";

export interface BoatConfig {
  readonly apiKey: string;
  /** Default `https://boat.dev/api/v1`. */
  readonly base?: string;
  /** The place to work in (`X-Boat-Org`): an organization's id, or `personal`.
   * Only Halterio's own account goes without. */
  readonly org?: string;
  /** Signed in at Boat, where the person ticks the places; a key has one. */
  readonly signedIn?: boolean;
  /** Halterio's base image, as a share code. */
  readonly baseShare?: string;
  readonly capabilities?: SandboxCapabilities;
  readonly fetch?: ProviderFetch;
}

/** A machine in the account, for the scan of Halterio's own (cron.ts). */
export interface ListedSandbox {
  readonly sandboxId: string;
  readonly state: SandboxState;
  /** Unix ms, when known (young sandboxes are not orphans yet). */
  readonly createdAt?: number;
}

const PROVIDER = "boat";
const DEFAULT_BASE = "https://boat.dev/api/v1";
const BILLING_URL = "https://boat.dev/dashboard?tab=billing";
/** Where Boat may send someone to pay. */
const BILLING_HOSTS = ["boat.dev", "stripe.com"];

/** Boat's published sizes and prices (docs.boat.dev/pricing), smallest first. */
export const BOAT_SIZES: readonly ProviderSize[] = [
  { id: "small", vcpu: 2, memoryGb: 4, price: "$0.018 an hour" },
  { id: "default", vcpu: 4, memoryGb: 8, price: "$0.036 an hour" },
  { id: "large", vcpu: 8, memoryGb: 16, price: "$0.072 an hour" },
  { id: "xlarge", vcpu: 16, memoryGb: 32, price: "$0.20 an hour" }
];

/** `resume` takes `type` (docs.boat.dev/machines/change-size): a stopped
 * machine comes back on another size with its disk. No GPU machines. */
export const BOAT_CAPABILITIES: SandboxCapabilities = {
  supervisor: "systemd",
  linkBind: "loopback",
  ports: "dynamic",
  createEnv: true,
  ttlRequired: false,
  maxTtlSeconds: 2_592_000,
  retentionDays: 14,
  screen: true,
  gpu: false,
  resizeOnResume: true,
  signIns: true,
  sizes: BOAT_SIZES
};

/** Boat `sandbox.state` → normalized state. */
export const boatState = (state: string): SandboxState => {
  switch (state) {
    case "ready":
    case "idle":
    case "running":
      // `idle`/`running` only reflect Boat's own prompt queue — a sandbox
      // whose engine is busy reads `idle`. Both mean "machine is up".
      return "ready";
    case "archiving":
      return "stopping";
    case "archived":
      return "stopped";
    case "error":
    case "cancelled":
      return "error";
    default:
      // init · provisioning · provisioned · cloning, and anything Boat adds.
      return "provisioning";
  }
};

const ACTIONS: Record<string, SandboxAction> = {
  "sandbox.create": "create",
  "sandbox.read": "read",
  "sandbox.update": "update",
  "sandbox.stop": "stop",
  "sandbox.resume": "resume",
  "sandbox.delete": "delete",
  "sandbox.delete-own": "delete",
  exec: "exec",
  host: "host",
  desktop: "screen"
};

/** A stream page works when opened within this long (Boat's rule). */
export const BOAT_SCREEN_TTL_MS = 10 * 60_000;
/** The stream isn't up yet; Boat prepares it on the first ask. */
const SCREEN_NOT_READY = new Set(["desktop_not_ready", "browser_not_ready"]);

/**
 * A Boat stream page as Halterio embeds it: Boat's own overlay (side panel,
 * stats text) off, everything else as Boat signed it. `undefined` for
 * anything that isn't an https page on Boat's sandbox domain, so a changed
 * reply can never point the app's web view somewhere else.
 */
export const boatScreenUrl = (raw: unknown): string | undefined => {
  if (typeof raw !== "string") return undefined;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return undefined;
  }
  if (url.protocol !== "https:" || !url.hostname.endsWith(".on.boat.dev")) return undefined;
  // Spliced in as text: re-serializing the query could re-encode what Boat signed.
  const hash = raw.indexOf("#");
  const head = hash < 0 ? raw : raw.slice(0, hash);
  const tail = hash < 0 ? "" : raw.slice(hash);
  return `${head}${head.includes("?") ? "&" : "?"}overlay=0${tail}`;
};

/** "At once" limits: they free up as soon as another machine stops, and
 * Boat has answered `limit_reached` to a resume on an account with 1 of 100
 * running (2026-11-10), so a start that hits one is retried with backoff
 * before the person sees it. The daily cap doesn't clear in minutes. */
const AT_ONCE = new Set(["limit_reached", "member_limit_reached"]);
/** Boat says no to this account: its plan, its billing, its limits, or a
 * permission it wasn't given. */
const REFUSED = new Set([
  "forbidden",
  "api_key_action_forbidden",
  "billing_required",
  "org_suspended",
  "plan_required",
  "machine_class_plan_required",
  "daily_limit_reached",
  "trial_compute_limit_reached",
  "trial_auto_stop_required",
  "trial_machine_class_not_allowed",
  "org_required",
  "environment_required"
]);
/** Paying Boat is the way out of these. */
const PAY = new Set(["billing_required", "org_suspended", "plan_required", "machine_class_plan_required", "trial_compute_limit_reached"]);
const STARTING = new Set(["idempotency_in_progress", "boat_starting", "sandbox_starting", "sandbox_stopping"]);

/** Boat HTTP status + code → normalized kind. `slow`: a rate limit that
 * won't clear while a step waits (the day's, or the account's ceiling). */
export const boatErrorKind = (status: number, code: string, slow = false): SandboxErrorKind => {
  if (status === 401 || code === "unauthorized") return "auth";
  if (REFUSED.has(code) || (status === 429 && slow)) return "refused";
  if (status === 0 || status === 408 || status === 425 || status >= 500) return "retryable";
  if (status === 409 && STARTING.has(code)) return "retryable";
  if (status === 400 && code === "machine_not_running") return "retryable";
  if (SCREEN_NOT_READY.has(code)) return "retryable";
  if (status === 429 && (code === "rate_limited" || AT_ONCE.has(code))) return "retryable";
  // The disk of a machine stopped too long is gone, and the machine with it.
  if (status === 404 || code === "snapshot_data_expired") return "notFound";
  if (status === 402 || status === 403) return "refused";
  if (status === 409) return "conflict";
  return "fatal";
};

/** Every machine starts with a Boat environment, `noEnv` or not: the person's
 * default one, which is in Personal, unless one of the organization is named.
 * Halterio can't know their names without the permission that also reads what
 * is in them (`environment.read`), so it asks for Personal instead. */
const NEEDS_PERSONAL = "Boat makes no machine for Halterio while Personal is unticked. Connect Boat again and tick Personal as well as your organization.";

const boatErrorMessage = (code: string, message: string, action?: string, requestId?: string): string => {
  if (code === "environment_required" || (code === "api_key_sandbox_forbidden" && /\benvironment\b/.test(message))) return NEEDS_PERSONAL;
  if (code === "api_key_action_forbidden" || (action && REFUSED.has(code) && !PAY.has(code))) {
    return `Halterio may not do this in your Boat account. Connect Boat again and allow “${action ?? "every permission"}”.`;
  }
  if (code === "unauthorized") return "Boat no longer accepts Halterio’s access.";
  // Boat's own words and request id: what it said, and what to quote to Boat.
  if (AT_ONCE.has(code)) return `Boat refused the start: ${message} (${code}${requestId ? `, ${requestId}` : ""}); try again later`;
  return message;
};

interface Envelope {
  code?: unknown;
  requestId?: unknown;
  message?: unknown;
  retryable?: unknown;
  billingUrl?: unknown;
  window?: unknown;
  cause?: unknown;
  error?: {
    code?: unknown;
    message?: unknown;
    retryable?: unknown;
    details?: { action?: unknown; billingUrl?: unknown; window?: unknown; cause?: unknown };
  };
}

interface BoatSandbox {
  id: string;
  state: string;
  type?: string;
  name?: string | null;
  visibility?: string | null;
  error?: string | null;
  createdAt?: string | null;
}

const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);

const parseTime = (value: string | null | undefined): number | undefined => {
  const t = Date.parse(value ?? "");
  return Number.isFinite(t) ? t : undefined;
};

export class BoatProvider implements SandboxProvider {
  readonly name = PROVIDER;
  readonly capabilities: SandboxCapabilities;
  private readonly base: string;
  private readonly config: BoatConfig;
  private readonly doFetch: ProviderFetch;

  constructor(config: BoatConfig) {
    this.config = config;
    this.capabilities = config.capabilities ?? BOAT_CAPABILITIES;
    this.base = (config.base ?? DEFAULT_BASE).replace(/\/+$/, "");
    this.doFetch = config.fetch ?? globalFetch;
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    headers: Record<string, string> = {},
    timeoutMs = DEFAULT_TIMEOUT_MS
  ): Promise<T> {
    const reply = await providerFetch(
      { id: PROVIDER, name: "Boat" },
      this.doFetch,
      `${this.base}${path}`,
      {
        method,
        headers: {
          authorization: `Bearer ${this.config.apiKey}`,
          accept: "application/json",
          ...(this.config.org ? { "x-boat-org": this.config.org } : {}),
          ...(body === undefined ? {} : { "content-type": "application/json" }),
          ...headers
        },
        body: body === undefined ? undefined : JSON.stringify(body)
      },
      timeoutMs
    );
    if (!reply.ok || (reply.json as { ok?: unknown } | undefined)?.ok === false) {
      const envelope = (reply.json ?? {}) as Envelope;
      const details = envelope.error?.details;
      const status = reply.ok ? 502 : reply.status;
      const code = str(envelope.code) ?? str(envelope.error?.code) ?? `http_${status}`;
      const message = providerWords(str(envelope.message) ?? str(envelope.error?.message) ?? (reply.text || `HTTP ${status}`));
      const action = str(details?.action);
      const slow = (envelope.window ?? details?.window) === "day" || (envelope.cause ?? details?.cause) === "ceiling";
      const hinted = envelope.retryable ?? envelope.error?.retryable;
      let kind = boatErrorKind(status, code, slow);
      // Boat's explicit hint wins for the transient/terminal split, except
      // on an "at once" limit, which we retry regardless (AT_ONCE), and on
      // what only the person can change.
      if (kind !== "auth" && kind !== "refused") {
        if (hinted === true) kind = "retryable";
        else if (hinted === false && kind === "retryable" && !AT_ONCE.has(code)) kind = "conflict";
      }
      const requestId = str(envelope.requestId) ?? reply.headers.get("x-request-id") ?? undefined;
      throw new SandboxError(kind, boatErrorMessage(status === 401 ? "unauthorized" : code, message, action, requestId), code, PROVIDER, {
        ...(action && ACTIONS[action] ? { action: ACTIONS[action] } : {}),
        ...(kind === "refused" && (status === 402 || PAY.has(code))
          ? { billingUrl: billingLink(envelope.billingUrl ?? details?.billingUrl, BILLING_HOSTS, BILLING_URL) }
          : {})
      });
    }
    if (reply.json === undefined) {
      throw new SandboxError("retryable", "Boat returned a non-JSON reply", "invalid_json_response", PROVIDER);
    }
    return reply.json as T;
  }

  private static sandboxOf(reply: { sandbox?: BoatSandbox }): BoatSandbox {
    if (!reply.sandbox || typeof reply.sandbox.id !== "string") {
      throw new SandboxError("retryable", "Boat reply had no sandbox", "invalid_json_response", PROVIDER);
    }
    return reply.sandbox;
  }

  private path(id: string, suffix = ""): string {
    return `/sandboxes/${encodeURIComponent(id)}${suffix}`;
  }

  async create(request: CreateSandbox): Promise<CreatedSandbox> {
    // Nothing made from the base image ever gets the person's sign-ins.
    const share = request.base && request.signIns !== true ? this.config.baseShare : undefined;
    if (share) {
      try {
        return await this.make(request, request.idempotencyKey, share);
      } catch (e) {
        if (!shareRefused(e)) throw e;
        console.warn("boat: the base image's share code was refused; using the plain image", (e as SandboxError).providerCode);
        // Another body, so another key: the same one would be a conflict.
        return this.make(request, `${request.idempotencyKey}-plain`);
      }
    }
    return this.make(request, request.idempotencyKey);
  }

  private async make(request: CreateSandbox, key: string, from?: string): Promise<CreatedSandbox> {
    const sandbox = BoatProvider.sandboxOf(
      await this.request(
        "POST",
        "/sandboxes",
        {
          type: request.machine,
          ttlSeconds: request.ttlSeconds,
          noEnv: request.signIns !== true,
          env: request.env,
          labels: request.labels,
          name: request.name,
          // It holds the person's code and sign-ins, not the organization's.
          visibility: "private",
          ...(from ? { from } : {})
        },
        { "idempotency-key": key }
      )
    );
    const createdAt = parseTime(sandbox.createdAt);
    return createdAt === undefined ? { sandboxId: sandbox.id } : { sandboxId: sandbox.id, createdAt };
  }

  async lookup(key: CreateKey): Promise<string | undefined> {
    const reply = await this.request<{ sandboxes?: BoatSandbox[] }>("GET", `/sandboxes?${new URLSearchParams({ name: key.name, limit: "10" })}`);
    return reply.sandboxes?.find((s) => s.name === key.name)?.id;
  }

  /** One made by hand, or before machines were made private, may be open to
   * the whole organization. */
  async claim(sandboxId: string): Promise<void> {
    const sandbox = BoatProvider.sandboxOf(await this.request("GET", this.path(sandboxId)));
    if (sandbox.visibility === "shared") await this.request("POST", this.path(sandboxId, "/unshare"), {});
  }

  async get(sandboxId: string): Promise<SandboxInfo> {
    try {
      const sandbox = BoatProvider.sandboxOf(await this.request("GET", this.path(sandboxId)));
      const state = boatState(sandbox.state);
      return sandbox.error && state === "error" ? { state, error: sandbox.error } : { state };
    } catch (e) {
      if (e instanceof SandboxError && e.kind === "notFound") return { state: "deleted" as const };
      throw e;
    }
  }

  /** Never `force`: a forced stop discards everything since the last good
   * snapshot. Boat refuses a stop while snapshots fail (billing nothing). */
  async stop(sandboxId: string): Promise<void> {
    await this.request("POST", this.path(sandboxId, "/stop"), {});
  }

  async resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    await this.request("POST", this.path(sandboxId, "/resume"), {
      ttlSeconds: options.ttlSeconds,
      ...(options.machine ? { type: options.machine } : {})
    });
  }

  async delete(sandboxId: string): Promise<{ operationId?: string }> {
    const reply = await this.request<{ operation?: { id?: unknown }; operationId?: unknown }>(
      "DELETE",
      this.path(sandboxId),
      undefined,
      { "x-ascii-confirm-delete": sandboxId }
    );
    const operationId = str(reply.operation?.id) ?? str(reply.operationId);
    return operationId ? { operationId } : {};
  }

  async extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    await this.request("PATCH", this.path(sandboxId), { ttlSeconds });
  }

  async exec(sandboxId: string, options: { command: string; timeoutSeconds: number }): Promise<ExecResult> {
    const reply = await this.request<{ exitCode?: unknown; stdout?: unknown; stderr?: unknown; timedOut?: unknown }>(
      "POST",
      this.path(sandboxId, "/commands"),
      { command: options.command, timeoutSeconds: options.timeoutSeconds },
      {},
      (options.timeoutSeconds + 60) * 1000
    );
    return {
      exitCode: typeof reply.exitCode === "number" ? reply.exitCode : null,
      stdout: str(reply.stdout) ?? "",
      stderr: str(reply.stderr) ?? "",
      timedOut: reply.timedOut === true
    };
  }

  async hostPort(sandboxId: string, port: number, options: { readonly localhost?: boolean } = {}): Promise<string> {
    // `public`: no `_token` gate (the engine's Noise handshake is the gate);
    // `localhost`: Boat relays to 127.0.0.1, so nothing listens on the IP.
    // Without it Boat dials the machine's own address: a server bound to
    // every interface (Boat's loopback relay can't share its port).
    const localhost = options.localhost ?? true;
    const reply = await this.request<{ url?: unknown }>("POST", this.path(sandboxId, "/host"), {
      port,
      public: true,
      localhost,
      title: port === 28655 ? "Halterio Direct Link" : `Port ${port}`
    });
    const url = str(reply.url);
    if (!url || !url.startsWith("https://")) {
      throw new SandboxError("retryable", "Boat host reply had no URL", "invalid_json_response", PROVIDER);
    }
    return url.split("?")[0]!;
  }

  async screen(sandboxId: string, options: { view: ScreenView; theme: ScreenTheme }): Promise<SandboxScreen> {
    if (options.view === "browser") {
      // Boat's own setup for this view fails after a long stop until the
      // stream's Sunshine restarts (boat-browser-stream.ts). Best effort: a
      // repair that could not run never stops the ask.
      await this.exec(sandboxId, {
        command: boatBrowserStreamRepairCommand(),
        timeoutSeconds: BOAT_BROWSER_STREAM_REPAIR_TIMEOUT_S
      }).catch(() => undefined);
    }
    const asked = Date.now();
    const reply = await this.request<{ desktopUrl?: unknown; browserUrl?: unknown }>(
      "POST",
      this.path(sandboxId, `/${options.view}?theme=${options.theme}`),
      {}
    );
    const url = boatScreenUrl(options.view === "desktop" ? reply.desktopUrl : reply.browserUrl);
    if (!url) {
      // No URL in a success reply is the stream still being prepared.
      throw new SandboxError("retryable", "Boat hasn't started the screen stream yet", "screen_not_ready", PROVIDER);
    }
    return { url, expiresAt: asked + BOAT_SCREEN_TTL_MS };
  }

  async openLink(sandboxId: string, url: string): Promise<void> {
    const done = await this.exec(sandboxId, { command: boatOpenLinkCommand(url), timeoutSeconds: BOAT_OPEN_LINK_TIMEOUT_S });
    if (done.exitCode === BOAT_OPEN_LINK_NOT_RUNNING) {
      throw new SandboxError("retryable", "The Cloud browser isn't running yet", "screen_not_ready", PROVIDER);
    }
    if (done.exitCode !== 0) {
      throw new SandboxError("retryable", `Opening a link ended with ${done.exitCode ?? "no exit code"}`, "open_link_failed", PROVIDER);
    }
  }

  /** Whose account it is and what it can start (`ProviderDefinition.verify`). */
  async account(): Promise<VerifiedAccount> {
    const { user } = await this.request<{ user?: { id?: unknown; login?: unknown; email?: unknown } }>("GET", "/me", undefined, {}, VERIFY_TIMEOUT_MS);
    const login = str(user?.login);
    const email = str(user?.email);
    // The login is the person's name at GitHub, which they can change.
    const who = str(user?.id) ?? login ?? email;
    if (!who) throw new SandboxError("retryable", "Boat didn’t say whose account this is.", "invalid_json_response", PROVIDER);
    const { place, limits } = await this.here();
    const label = email ?? login ?? who;
    const problem = boatProblem(limits);
    return {
      // One login's Personal and organizations are different accounts: other
      // machines, another bill.
      accountKey: `${who}/${place.id}`,
      signIn: who,
      account: place.name ? `${label} (${place.name})` : label,
      capabilities: boatCapabilities(limits),
      ...(problem ? { problem } : {}),
      context: { org: place.id }
    };
  }

  /** The place this connection works in, and what it can start there: the one
   * it was connected with (`config.org`), else the one the person has active,
   * else the first the credential may use. */
  private async here(): Promise<{ readonly place: BoatPlace; readonly limits: BoatLimits }> {
    const { orgs } = await this.request<{ orgs?: BoatOrg[] }>("GET", "/orgs", undefined, {}, VERIFY_TIMEOUT_MS);
    const places = [...(orgs ?? [])].sort((a, b) => Number(b.active === true) - Number(a.active === true)).flatMap(placeOf);
    if (this.config.signedIn && places.length > 0 && !places.some((p) => p.id === PERSONAL)) {
      throw new SandboxError("refused", NEEDS_PERSONAL, "environment_required", PROVIDER);
    }
    const wanted = this.config.org;
    const known = wanted ? [places.find((p) => p.id === wanted) ?? { id: wanted }] : places;
    let refusal: unknown = new SandboxError("refused", "Boat lets Halterio work in no place it can use. Connect Boat again and tick one.", "org_required", PROVIDER);
    for (const place of known.slice(0, 10)) {
      const there = new BoatProvider({ ...this.config, org: place.id });
      try {
        const limits = await there.request<BoatLimits>("GET", "/limits?include=features", undefined, {}, VERIFY_TIMEOUT_MS);
        // Proves `sandbox.read`; the other permissions can't be read off a key.
        await there.request("GET", "/sandboxes?limit=1", undefined, {}, VERIFY_TIMEOUT_MS);
        return { place, limits };
      } catch (e) {
        // Listed, and not for this key: an organization's names only its own.
        if (!(e instanceof SandboxError && e.providerCode === "api_key_org_mismatch")) throw e;
        refusal = e;
      }
    }
    throw refusal;
  }

  /** Every machine in the account: only for Halterio's own (the orphan
   * scan). A person's account is never listed. */
  async *list(): AsyncIterable<ListedSandbox> {
    let cursor: string | undefined;
    for (let page = 0; page < 50; page++) {
      const query = new URLSearchParams({ limit: "200" });
      if (cursor) query.set("cursor", cursor);
      const reply = await this.request<{
        sandboxes?: BoatSandbox[];
        pageInfo?: { nextCursor?: string | null; hasMore?: boolean };
      }>("GET", `/sandboxes?${query}`);
      for (const sandbox of reply.sandboxes ?? []) {
        const createdAt = parseTime(sandbox.createdAt);
        yield { sandboxId: sandbox.id, state: boatState(sandbox.state), ...(createdAt === undefined ? {} : { createdAt }) };
      }
      const next = reply.pageInfo?.nextCursor;
      if (!next || reply.pageInfo?.hasMore === false) return;
      cursor = next;
    }
  }
}

const VERIFY_TIMEOUT_MS = 10_000;

/** Boat won't start from the share code (withdrawn, not for this account, or
 * without `snapshot.read`): the plain image does. */
const shareRefused = (e: unknown): boolean =>
  e instanceof SandboxError &&
  (e.kind === "notFound" || e.providerCode.startsWith("snapshot_") || e.providerCode === "invalid_from" || (e.kind === "refused" && /snapshot/.test(e.message)));

interface BoatOrg {
  readonly id?: unknown;
  readonly name?: unknown;
  readonly type?: unknown;
  readonly active?: unknown;
}

interface BoatPlace {
  readonly id: string;
  /** An organization's. */
  readonly name?: string;
}

/** Boat takes the word for the person's own place. */
const PERSONAL = "personal";

const placeOf = (org: BoatOrg): BoatPlace[] => {
  if (org.type === PERSONAL) return [{ id: PERSONAL }];
  if (typeof org.id !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(org.id)) return [];
  return [{ id: org.id, ...(str(org.name) ? { name: str(org.name)! } : {}) }];
};

interface BoatLimits {
  readonly machineTypes?: readonly { readonly type?: unknown; readonly id?: unknown; readonly name?: unknown; readonly available?: unknown }[];
  readonly trialComputeCapSeconds?: unknown;
  readonly canStart?: unknown;
  readonly checkoutRequired?: unknown;
  readonly blockedReason?: unknown;
  readonly startBlockedReason?: unknown;
}

/** The longest a trial's machine may run before Boat stops it. */
const TRIAL_TTL_SECONDS = 7_200;

/** Boat's capabilities as this account has them. */
export const boatCapabilities = (limits: BoatLimits): SandboxCapabilities => {
  const trial = typeof limits.trialComputeCapSeconds === "number";
  const off = new Set((limits.machineTypes ?? []).filter((t) => t.available === false).map((t) => str(t.type) ?? str(t.id) ?? str(t.name)));
  const sizes = BOAT_SIZES.filter((size) => !off.has(size.id));
  return {
    ...BOAT_CAPABILITIES,
    ...(trial ? { ttlRequired: true, maxTtlSeconds: TRIAL_TTL_SECONDS } : {}),
    sizes: sizes.length ? sizes : BOAT_SIZES.slice(0, 1)
  };
};

const boatProblem = (limits: BoatLimits): VerifiedAccount["problem"] => {
  if (limits.checkoutRequired === true) return { message: "Your Boat account has no plan or trial yet. Start one at Boat.", billingUrl: BILLING_URL };
  if (limits.canStart !== false) return undefined;
  const why = (str(limits.startBlockedReason) || str(limits.blockedReason))?.trim();
  return {
    // A sentence of Boat's; one of its codes says nothing to a person.
    message:
      why && /\s/.test(why)
        ? `Boat won’t start a machine in your account right now: ${providerWords(why)}`
        : "Boat won’t start a machine in your account right now. Its billing page says why.",
    billingUrl: BILLING_URL
  };
};

export const boat: ProviderDefinition = {
  info: {
    id: PROVIDER,
    name: "Boat",
    uses: ["computers", "sandboxes"],
    connect: ["browser", "key"],
    about: "Linux machines that sleep when idle. Leave Personal ticked at Boat’s sign-in.",
    costNote: "From $20 a month at Boat.",
    keyUrl: "https://boat.dev/dashboard?tab=api-keys",
    keyHint: "Allow: create, read, update, stop, resume, delete, exec, host, desktop, snapshot read and account read.",
    keyPlaceholder: "boat_…",
    billingUrl: BILLING_URL,
    agentsUrl: "https://boat.dev/dashboard?tab=agents",
    // An organization's sign-ins reach only machines on an environment that
    // names them, and Halterio's run on the person's own.
    agentsHint: "At Boat, sign in to them under Personal, and leave “Safe for third parties” off in your environment."
  },
  capabilities: BOAT_CAPABILITIES,
  create: ({ credential, capabilities, context, env }) => new BoatProvider({ ...boatConfig(credential, env), capabilities, ...(context.org ? { org: context.org } : {}) }),
  verify: (credential, env, context) => new BoatProvider({ ...boatConfig(credential, env), ...(context?.org ? { org: context.org } : {}) }).account()
};

const boatConfig = (credential: ProviderCredential, env: Env): BoatConfig => ({
  apiKey: credential.token,
  ...(credential.kind === "browser" ? { signedIn: true } : {}),
  ...(env.BOAT_API_BASE ? { base: env.BOAT_API_BASE } : {}),
  ...(env.BOAT_BASE_SHARE?.trim() ? { baseShare: env.BOAT_BASE_SHARE.trim() } : {})
});

/** Halterio's own Boat account: the machines made there before people
 * connected their own (cloud-providers.md §4). It makes no new ones. */
export const legacyBoat = (env: Env): BoatProvider | undefined =>
  env.BOAT_API_KEY ? new BoatProvider({ apiKey: env.BOAT_API_KEY, ...(env.BOAT_API_BASE ? { base: env.BOAT_API_BASE } : {}) }) : undefined;
