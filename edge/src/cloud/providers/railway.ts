/**
 * Railway Sandboxes (https://docs.railway.com/sandboxes) as a
 * `SandboxProvider`, for Cloud sandboxes only. The ONLY module that knows
 * Railway's queries, field names, statuses, errors and account rules.
 *
 * Wire facts (docs.railway.com and the public GraphQL schema, read
 * 2026-12-22; not yet run against a live account):
 * - everything but commands is GraphQL at `backboard.railway.com/graphql/v2`
 *   (/integrations/api). Failures are HTTP 200 with `errors[]`, and "Not
 *   Authorized" is the answer both to a dead token and to a thing this token
 *   can't see, so `denied` asks whose token it is before it says which;
 * - requests are limited per hour: 100 on the free plan, 1,000 on Hobby,
 *   10,000 on Pro. No call here polls GraphQL, and `stop` waits out the
 *   minute in which asking can't help;
 * - a sandbox lives in a project's environment. Halterio's are in one project
 *   of its own, made at the first create and known by its description
 *   (a person may well have another project named “Halterio”). The machine id
 *   is `<environment>:<sandbox>`, so a machine is found whatever the
 *   connection's settings say later;
 * - create has no idempotency key, but a name is unique among the live
 *   sandboxes of an environment: after any failed create the name is looked
 *   up;
 * - public ports are declared at create, with `networkIsolation: PRIVATE`,
 *   and reach only a server on 0.0.0.0 (/sandboxes#public-domains);
 * - there is no stop and no start. A sandbox with `sleepAfterIdleMinutes`
 *   turns its VM off once no command runs and nothing goes out, keeps its
 *   disk, and boots at the next command or public request
 *   (/sandboxes#sleep-when-idle). So a machine that should be up runs one
 *   command that only waits (`AWAKE_SH`), and `stop` ends that and
 *   everything Halterio started. The time limit is that command's own;
 * - an idle sandbox is destroyed after `destroyAfterIdleMinutes`, asleep or
 *   not: 30 days at most on every plan (never, only on the paid ones);
 * - commands go over HTTPS to a gateway with a 5-minute session token
 *   (/sandboxes/http-api). A command's `sessionName` makes sending it again
 *   safe, and a request waits 60 seconds at most;
 * - what a project token may see has no account behind it: only account and
 *   workspace tokens, and OAuth ones, work here;
 * - its rules forbid virtual desktops on sandboxes: no screens.
 */
import {
  SandboxError,
  type CreatedSandbox,
  type CreateKey,
  type CreateSandbox,
  type ExecResult,
  type ProviderSize,
  type ResumeOptions,
  type SandboxCapabilities,
  type SandboxErrorKind,
  type SandboxInfo,
  type SandboxProvider,
  type SandboxState
} from "../sandbox-provider";
import type { ProviderDefinition, VerifiedAccount } from "./definition";
import { DEFAULT_TIMEOUT_MS, globalFetch, providerFetch, providerWords, type ProviderFetch, type ProviderReply } from "./http";

export interface RailwayConfig {
  readonly token: string;
  /** The workspace to make machines in. */
  readonly workspace?: string;
  /** The environment of Halterio's project there, once it exists. */
  readonly environment?: string;
  readonly capabilities?: SandboxCapabilities;
  readonly fetch?: ProviderFetch;
  readonly sleep?: (ms: number) => Promise<void>;
}

const PROVIDER = "railway";
const API = "https://backboard.railway.com";
const PLANS_URL = "https://railway.com/workspace/plans";
const VERIFY_TIMEOUT_MS = 10_000;

/** Railway's rates at full use (docs.railway.com/pricing/plans#vm-pricing):
 * it bills what a machine uses, so this is the most an hour costs. */
const hourly = (vcpu: number, memoryGb: number): string =>
  `Up to $${(Math.ceil(6000 * (vcpu * 0.000926 + memoryGb * 0.000463)) / 100).toFixed(2)} an hour`;
const size = (id: ProviderSize["id"], vcpu: number, memoryGb: number): ProviderSize => ({ id, vcpu, memoryGb, price: hourly(vcpu, memoryGb) });

/** What each plan's largest sandbox leaves room for: 2 vCPU and 2 GB on the
 * free one, 8 and 8 on Hobby, 24 and 24 on Pro. */
const FREE_SIZES = [size("small", 2, 2)];
const HOBBY_SIZES = [size("small", 2, 4), size("default", 4, 8), size("large", 8, 8)];
const PRO_SIZES = [size("small", 2, 4), size("default", 4, 8), size("large", 8, 16), size("xlarge", 16, 24)];

export const railwaySizes = (plan: string | undefined): readonly ProviderSize[] =>
  plan === "PRO" ? PRO_SIZES : plan === "HOBBY" ? HOBBY_SIZES : FREE_SIZES;

/** The free plan takes 100 requests an hour for everything
 * (docs.railway.com/integrations/api#rate-limits). */
const FREE_POLL_SECONDS = 20;

/** The longest an idle sandbox can be kept on every plan. */
const KEEP_DAYS = 30;

export const RAILWAY_CAPABILITIES: SandboxCapabilities = {
  supervisor: "none",
  linkBind: "all",
  ports: "fixed",
  createEnv: true,
  ttlRequired: false,
  maxTtlSeconds: null,
  retentionDays: KEEP_DAYS,
  screen: false,
  gpu: false,
  resizeOnResume: false,
  sizes: HOBBY_SIZES
};

/** Railway's `SandboxStatus` → normalized state. */
export const railwayState = (status: string): SandboxState => {
  switch (status) {
    case "RUNNING":
      return "ready";
    case "SLEEPING":
      return "stopped";
    case "FAILED":
      return "error";
    case "DESTROYING":
    case "DESTROYED":
      return "deleted";
    default:
      return "provisioning";
  }
};

const NOT_AUTHORIZED = /^not authorized\b/i;
/** Railway has no codes for these: it says no in words. */
const PLAN_WORDS = /\b(upgrade|plan|trial|billing|payment|limits?|quota|credits?|usage)\b/i;
const REFUSED_WORDS = /\b(suspended|banned|restricted|verify|forbidden|permission)\b/i;
/** The caller's mistake: asking again gives the same answer. */
const MISTAKES = new Set(["BAD_USER_INPUT", "GRAPHQL_VALIDATION_FAILED", "GRAPHQL_PARSE_FAILED"]);
/** A step waits out a pause of about five minutes; an hour's it can't. */
const LONG_WAIT_SECONDS = 300;

/** HTTP status, `errors[0].extensions.code` and message → normalized kind. */
export const railwayErrorKind = (status: number, code: string, message: string, retryAfter = 0): SandboxErrorKind => {
  if (status === 401) return "auth";
  if (status === 429) return retryAfter > LONG_WAIT_SECONDS ? "refused" : "retryable";
  if (status === 408 || status >= 500 || /\brate limit|\btoo many requests/i.test(message)) return "retryable";
  if (/\bnot found\b/i.test(message) || status === 404) return "notFound";
  if (PLAN_WORDS.test(message) || REFUSED_WORDS.test(message) || status === 402 || status === 403) return "refused";
  if (status === 409) return "conflict";
  if (status >= 400 || MISTAKES.has(code)) return "fatal";
  return "retryable";
};

/** Where Halterio keeps its notes on the machine: the disk outlives a sleep. */
const NOTES = "/var/tmp/halterio";
/** In the environment of everything that runs on the machine: how long it
 * may be up, and the mark of what `QUIET_SH` ends. */
const TTL_ENV = "HALTERIO_TTL_SECONDS";

/**
 * End everything Halterio started here (the engine, its loop, what agents
 * and terminals left running), so that nothing goes out and the machine
 * falls asleep. Asks first, then insists. No single quotes: it is passed
 * inside them. It runs without the mark, so it never ends itself.
 */
const QUIET_SH = `ours() {
  for p in /proc/[0-9]*; do
    case "\${p#/proc/}" in 1 | $$ | $PPID) continue ;; esac
    ! grep -qs ${TTL_ENV}= "$p/environ" || echo "\${p#/proc/}"
  done
}
kill -TERM $(ours) 2>/dev/null
if command -v docker >/dev/null 2>&1; then docker ps -q 2>/dev/null | timeout 15 xargs -r docker stop -t 5 >/dev/null 2>&1; fi
i=0
while [ -n "$(ours)" ] && [ "$i" -lt 10 ]; do sleep 1; i=$((i + 1)); done
kill -KILL $(ours) 2>/dev/null
exit 0`;
const QUIET = `exec env -u ${TTL_ENV} sh -c '${QUIET_SH}'`;

/** `$till`: when the machine is to go quiet (Unix seconds, 0 for never), or
 * `stop` once it was told to. */
const TILL_SH = `mkdir -p ${NOTES}
till=${NOTES}/till
stay() { if [ "$1" -gt 0 ]; then echo $(($(date +%s) + $1)); else echo 0; fi >"$till"; }`;

/** The command that keeps the machine up, once per machine. */
const AWAKE_SH = `exec 9>${NOTES}/awake.lock
flock -w 20 9 || exit 0
while u="$(cat "$till" 2>/dev/null)" && [ -n "$u" ] && [ "$u" != stop ]; do
  if [ "$u" -gt 0 ] && [ "$(date +%s)" -ge "$u" ]; then
    echo stop >"$till"
    exec 9>&-
    ${QUIET}
  fi
  sleep 5 9>&-
done`;

/**
 * Stay up. `start`: for this long. `extend`: for this long, unless it was
 * told to stop meanwhile. `keep`: for as long as it was to; a new machine,
 * or one told to stop that didn't sleep yet, for as long as its create said.
 */
export const railwayAwakeCommand = (how: "start" | "extend" | "keep", ttlSeconds: number | null = null): string => {
  const seconds = Math.max(0, Math.floor(ttlSeconds ?? 0));
  const set =
    how === "start"
      ? `stay ${seconds}`
      : how === "extend"
        ? `[ "$(cat "$till" 2>/dev/null)" = stop ] || stay ${seconds}`
        : `case "$(cat "$till" 2>/dev/null)" in "" | stop) stay "\${${TTL_ENV}:-0}" ;; esac`;
  return `${TILL_SH}\n${set}\n${AWAKE_SH}`;
};

export const railwayStopCommand = (): string => `${TILL_SH}\necho stop >"$till"\n${QUIET}`;
/** A command given this long does more than look (`exec`). */
const STAY_UP_SECONDS = 60;
/** Longer than `QUIET_SH` takes. */
const STOP_TIMEOUT_SECONDS = 35;
/** A machine sleeps a minute after its last command at the earliest: how
 * long `stop` takes, so that nobody asks before. Its callers wait a minute. */
const STOP_MS = 45_000;

/** Halterio's project is known by this, not by its name. */
const PROJECT_MARK = "Halterio makes its Cloud sandboxes here.";
const PROJECT = { name: "Halterio Cloud", description: `${PROJECT_MARK} Keep this description: Halterio finds the project by it.` };

interface GraphqlReply {
  readonly data?: Record<string, unknown> | null;
  readonly errors?: readonly { readonly message?: unknown; readonly extensions?: { readonly code?: unknown } }[];
}

interface Connection<T> {
  readonly edges?: readonly { readonly node: T }[];
  readonly pageInfo?: { readonly hasNextPage?: boolean; readonly endCursor?: string | null };
}

interface RailwaySandbox {
  readonly id: string;
  readonly name?: string | null;
  readonly status: string;
  readonly failureReason?: string | null;
  readonly createdAt?: string;
}

interface Workspace {
  readonly id: string;
  readonly name?: string;
  readonly plan?: string;
}

interface RawProject {
  readonly id: string;
  readonly description?: string | null;
  readonly createdAt?: string;
  readonly deletedAt?: string | null;
  readonly primaryEnvironmentId?: string | null;
  readonly environments?: Connection<{ readonly id: string }>;
}

interface Project {
  readonly ours: boolean;
  readonly createdAt: number;
  readonly environments: readonly string[];
}

/** One machine: `<environment>:<sandbox>`. */
interface Place {
  readonly environmentId: string;
  readonly id: string;
}

interface Shell {
  readonly token: string;
  readonly base: string;
  readonly until: number;
}

const str = (v: unknown): string | undefined => (typeof v === "string" ? v : undefined);
const ID = /^[A-Za-z0-9-]{1,64}$/;

const placeOf = (sandboxId: string): Place | undefined => {
  const [environmentId, id, more] = sandboxId.split(":");
  return environmentId && id && more === undefined && ID.test(environmentId) && ID.test(id) ? { environmentId, id } : undefined;
};

const gone = (): SandboxError => new SandboxError("notFound", "Railway has no such sandbox.", "not_found", PROVIDER);
const odd = (what: string): SandboxError => new SandboxError("retryable", `Railway’s answer had no ${what}.`, "invalid_json_response", PROVIDER);
const denies = (e: unknown): boolean => e instanceof SandboxError && e.providerCode === "not_authorized";

const retryAfterOf = (reply: ProviderReply): number => {
  const seconds = Number(reply.headers.get("retry-after"));
  return Number.isFinite(seconds) && seconds > 0 ? seconds : 0;
};

const railwayError = (reply: ProviderReply, code: string, message: string): SandboxError => {
  const status = reply.ok ? 200 : reply.status;
  if (NOT_AUTHORIZED.test(message)) return new SandboxError("refused", "Railway doesn’t let Halterio do this.", "not_authorized", PROVIDER);
  const wait = retryAfterOf(reply);
  const kind = railwayErrorKind(status, code, message, wait);
  if (status === 429) {
    const again = wait > 60 ? `in ${Math.ceil(wait / 60)} minutes` : "in a minute";
    return new SandboxError(
      kind,
      `Railway takes only so many requests an hour from your account. Try again ${again}.`,
      "rate_limited",
      PROVIDER,
      kind === "refused" ? { billingUrl: PLANS_URL } : {}
    );
  }
  if (kind === "auth") return new SandboxError(kind, "Railway no longer accepts Halterio’s access.", "unauthorized", PROVIDER);
  const pay = kind === "refused" && (PLAN_WORDS.test(message) || status === 402);
  return new SandboxError(kind, providerWords(message), code, PROVIDER, pay ? { billingUrl: PLANS_URL } : {});
};

const pause = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

export class RailwayProvider implements SandboxProvider {
  readonly name = PROVIDER;
  readonly capabilities: SandboxCapabilities;
  private readonly doFetch: ProviderFetch;
  private readonly sleep: (ms: number) => Promise<void>;
  /** Session tokens by machine: this adapter lives for one call, or a few. */
  private readonly shells = new Map<string, Shell>();

  constructor(private readonly config: RailwayConfig) {
    this.capabilities = config.capabilities ?? RAILWAY_CAPABILITIES;
    this.doFetch = config.fetch ?? globalFetch;
    this.sleep = config.sleep ?? pause;
  }

  private post(path: string, body: unknown, timeoutMs = DEFAULT_TIMEOUT_MS): Promise<ProviderReply> {
    return providerFetch(
      { id: PROVIDER, name: "Railway" },
      this.doFetch,
      `${API}${path}`,
      {
        method: "POST",
        headers: { authorization: `Bearer ${this.config.token}`, accept: "application/json", "content-type": "application/json" },
        body: JSON.stringify(body)
      },
      timeoutMs
    );
  }

  /** One query or mutation; `field` is the one it asks for. */
  private async graphql<T>(field: string, query: string, variables: Record<string, unknown> = {}, timeoutMs?: number): Promise<T> {
    const reply = await this.post("/graphql/v2", { query, variables }, timeoutMs);
    const { data, errors } = (reply.json ?? {}) as GraphqlReply;
    const error = errors?.[0];
    if (!reply.ok || error) {
      const code = str(error?.extensions?.code) ?? `http_${reply.status}`;
      throw railwayError(reply, code, str(error?.message) ?? `Railway answered HTTP ${reply.status}.`);
    }
    if (!data || !(field in data)) throw odd("data");
    return data[field] as T;
  }

  /** Whose token it is and the workspaces it reaches. A workspace token has
   * no `me`; an OAuth one lists the workspaces the person ticked. */
  private async who(timeoutMs?: number): Promise<{ readonly email?: string; readonly workspaces: readonly Workspace[] }> {
    let email: string | undefined;
    try {
      const me = await this.graphql<{ email?: string; workspaces?: Workspace[] }>(
        "me",
        "query { me { email workspaces { id name plan } } }",
        {},
        timeoutMs
      );
      email = str(me.email);
      if (me.workspaces?.length) return { email, workspaces: me.workspaces };
    } catch (e) {
      if (!denies(e)) throw e;
    }
    try {
      const token = await this.graphql<{ workspaces?: Workspace[] }>("apiToken", "query { apiToken { workspaces { id name } } }", {}, timeoutMs);
      return { ...(email ? { email } : {}), workspaces: token.workspaces ?? [] };
    } catch (e) {
      if (!denies(e)) throw e;
      if (email) return { email, workspaces: [] };
      throw new SandboxError("auth", "Railway no longer accepts Halterio’s access.", "unauthorized", PROVIDER);
    }
  }

  private async projects(workspaceId: string, timeoutMs?: number): Promise<Project[]> {
    const found: Project[] = [];
    let after: string | null = null;
    for (let page = 0; page < 20; page++) {
      const reply: Connection<RawProject> = await this.graphql(
        "projects",
        `query ($workspaceId: String, $after: String) {
          projects(workspaceId: $workspaceId, first: 100, after: $after) {
            edges { node { id description createdAt deletedAt primaryEnvironmentId environments(first: 50) { edges { node { id } } } } }
            pageInfo { hasNextPage endCursor }
          }
        }`,
        { workspaceId, after },
        timeoutMs
      );
      for (const { node } of reply.edges ?? []) {
        if (node.deletedAt) continue;
        const environments = (node.environments?.edges ?? []).map((e) => e.node.id);
        // The one machines go to comes first.
        const first = node.primaryEnvironmentId;
        found.push({
          ours: node.description?.startsWith(PROJECT_MARK) ?? false,
          createdAt: Date.parse(node.createdAt ?? "") || 0,
          environments: first ? [first, ...environments.filter((id) => id !== first)] : environments
        });
      }
      after = reply.pageInfo?.endCursor ?? null;
      if (!reply.pageInfo?.hasNextPage || !after) break;
    }
    return found;
  }

  /** The environment of Halterio's project. Two creates at once can each
   * make one: the oldest is used from then on. */
  private static home(projects: readonly Project[]): string | undefined {
    const ours = projects.filter((p) => p.ours && p.environments.length);
    return ours.sort((a, b) => a.createdAt - b.createdAt || (a.environments[0]! < b.environments[0]! ? -1 : 1))[0]?.environments[0];
  }

  private async findOrMakeHome(): Promise<string> {
    const workspaceId = this.config.workspace ?? (await this.who()).workspaces[0]?.id;
    if (!workspaceId) throw noWorkspace();
    try {
      const found = RailwayProvider.home(await this.projects(workspaceId));
      if (found) return found;
      await this.graphql("projectCreate", "mutation ($input: ProjectCreateInput!) { projectCreate(input: $input) { id } }", {
        input: { ...PROJECT, workspaceId }
      });
      const made = RailwayProvider.home(await this.projects(workspaceId));
      if (!made) throw odd("project");
      return made;
    } catch (e) {
      throw denies(e) ? await this.denied() : e;
    }
  }

  /**
   * What "Not Authorized" means: the token is dead (`auth`), the workspace
   * was taken away from it (`refused`), the environment is in none of its
   * projects any more (`notFound`), or this one thing isn't allowed.
   */
  private async denied(environmentId?: string): Promise<SandboxError> {
    const { workspaces } = await this.who();
    const here = this.config.workspace;
    if (!workspaces.length || (here && !workspaces.some((w) => w.id === here))) return noWorkspace();
    if (environmentId) {
      for (const id of here ? [here] : workspaces.map((w) => w.id)) {
        if ((await this.projects(id)).some((p) => p.environments.includes(environmentId))) return forbidden();
      }
      return gone();
    }
    return forbidden();
  }

  /** Ask about one environment, with a "Not Authorized" explained. */
  private async inside<T>(environmentId: string, ask: () => Promise<T>): Promise<T> {
    try {
      return await ask();
    } catch (e) {
      throw denies(e) ? await this.denied(environmentId) : e;
    }
  }

  async create(request: CreateSandbox): Promise<CreatedSandbox> {
    const known = this.config.environment;
    if (known) {
      try {
        return await this.make(known, request);
      } catch (e) {
        // The person deleted the project: a new one.
        if (!(e instanceof SandboxError && e.kind === "notFound")) throw e;
      }
    }
    return this.make(await this.findOrMakeHome(), request);
  }

  private async make(environmentId: string, request: CreateSandbox): Promise<CreatedSandbox> {
    const { sizes } = this.capabilities;
    const { vcpu, memoryGb } = sizes.find((s) => s.id === request.machine) ?? sizes[sizes.length - 1]!;
    const input = {
      environmentId,
      name: request.name,
      networkIsolation: "PRIVATE",
      publicDomains: request.ports.map((port) => ({ port })),
      resources: { cpu: vcpu, memoryGB: memoryGb },
      sleepAfterIdleMinutes: 1,
      destroyAfterIdleMinutes: KEEP_DAYS * 24 * 60,
      variables: { ...request.env, [TTL_ENV]: String(request.ttlSeconds ?? 0) }
    };
    const made = await this.inside(environmentId, () =>
      this.graphql<RailwaySandbox>(
        "sandboxCreate",
        "mutation ($input: SandboxCreateInput!) { sandboxCreate(input: $input) { id name status createdAt } }",
        { input }
      )
    ).catch(async (e: unknown) => {
      // The name is taken when an earlier try made the machine, and a lost
      // reply may have left one: it is this one.
      const { kind, providerCode } = e instanceof SandboxError ? e : { kind: "fatal", providerCode: "" };
      if (kind === "auth" || kind === "notFound" || providerCode === "rate_limited") throw e;
      const earlier = await this.named(environmentId, request.name).catch(() => undefined);
      if (!earlier) throw e;
      return earlier;
    });
    if (!made || !ID.test(made.id)) throw odd("sandbox");
    const createdAt = Date.parse(made.createdAt ?? "");
    return { sandboxId: `${environmentId}:${made.id}`, ...(Number.isFinite(createdAt) ? { createdAt } : {}) };
  }

  async lookup(key: CreateKey): Promise<string | undefined> {
    const environmentId = this.config.environment ?? (await this.findHome());
    if (!environmentId) return undefined;
    try {
      const made = await this.inside(environmentId, () => this.named(environmentId, key.name));
      return made && `${environmentId}:${made.id}`;
    } catch (e) {
      if (e instanceof SandboxError && e.kind === "notFound") return undefined;
      throw e;
    }
  }

  private async findHome(): Promise<string | undefined> {
    const workspaceId = this.config.workspace ?? (await this.who()).workspaces[0]?.id;
    if (!workspaceId) throw noWorkspace();
    return RailwayProvider.home(await this.projects(workspaceId));
  }

  /** A live sandbox of Halterio's project by its name, newest first. */
  private async named(environmentId: string, name: string): Promise<RailwaySandbox | undefined> {
    let after: string | null = null;
    for (let page = 0; page < 5; page++) {
      const reply: Connection<RailwaySandbox> = await this.graphql(
        "sandboxes",
        `query ($environmentId: String!, $after: String) {
          sandboxes(environmentId: $environmentId, active: true, first: 100, after: $after) {
            edges { node { id name status createdAt } }
            pageInfo { hasNextPage endCursor }
          }
        }`,
        { environmentId, after }
      );
      const found = reply.edges?.find(({ node }) => node.name === name && railwayState(node.status) !== "deleted");
      if (found) return found.node;
      after = reply.pageInfo?.endCursor ?? null;
      if (!reply.pageInfo?.hasNextPage || !after) return undefined;
    }
    return undefined;
  }

  /** One sandbox; undefined when it is gone. */
  private async read<T extends RailwaySandbox>(sandboxId: string, fields: string): Promise<T | undefined> {
    const place = placeOf(sandboxId);
    if (!place) return undefined;
    try {
      const sandbox = await this.inside(place.environmentId, () =>
        this.graphql<T | null>(
          "sandbox",
          `query ($environmentId: String!, $id: String!) { sandbox(environmentId: $environmentId, id: $id) { ${fields} } }`,
          { ...place }
        )
      );
      return sandbox && railwayState(sandbox.status) !== "deleted" ? sandbox : undefined;
    } catch (e) {
      if (e instanceof SandboxError && e.kind === "notFound") return undefined;
      throw e;
    }
  }

  async get(sandboxId: string): Promise<SandboxInfo> {
    const sandbox = await this.read(sandboxId, "id status failureReason");
    if (!sandbox) return { state: "deleted" };
    const state = railwayState(sandbox.status);
    return state === "error" && sandbox.failureReason ? { state, error: `Railway couldn’t run it (${sandbox.failureReason}).` } : { state };
  }

  /** Quiet the machine; Railway turns it off a minute later. A sleeping one
   * is left alone: a command would boot it. */
  async stop(sandboxId: string): Promise<void> {
    const began = Date.now();
    const sandbox = await this.read(sandboxId, "id status");
    if (!sandbox) throw gone();
    const state = railwayState(sandbox.status);
    if (state === "stopped") return;
    if (state !== "ready") throw new SandboxError("conflict", "The sandbox isn’t running.", sandbox.status.toLowerCase(), PROVIDER);
    await this.run(sandboxId, railwayStopCommand(), STOP_TIMEOUT_SECONDS);
    await this.sleep(Math.max(0, STOP_MS - (Date.now() - began)));
  }

  async resume(sandboxId: string, options: ResumeOptions): Promise<void> {
    await this.awake(sandboxId, railwayAwakeCommand("start", options.ttlSeconds));
  }

  async extendTtl(sandboxId: string, ttlSeconds: number | null): Promise<void> {
    await this.awake(sandboxId, railwayAwakeCommand("extend", ttlSeconds));
  }

  async delete(sandboxId: string): Promise<{ operationId?: string }> {
    const place = placeOf(sandboxId);
    if (!place || !(await this.read(sandboxId, "id status"))) throw gone();
    await this.inside(place.environmentId, () =>
      this.graphql(
        "sandboxDestroy",
        "mutation ($environmentId: String!, $id: String!) { sandboxDestroy(environmentId: $environmentId, id: $id) { id } }",
        { ...place }
      )
    );
    return {};
  }

  /** What installs or starts something needs the machine up afterwards too:
   * a new one begins to stay up here. A short command only looks (the idle
   * check), and must not hold up a machine that is going to sleep. */
  async exec(sandboxId: string, options: { command: string; timeoutSeconds: number }): Promise<ExecResult> {
    if (options.timeoutSeconds >= STAY_UP_SECONDS) await this.awake(sandboxId, railwayAwakeCommand("keep"));
    return this.run(sandboxId, options.command, options.timeoutSeconds);
  }

  async hostPort(sandboxId: string, port: number): Promise<string> {
    const sandbox = await this.read<RailwaySandbox & { domains?: { port?: unknown; domain?: unknown }[] }>(
      sandboxId,
      "id status domains { port domain }"
    );
    if (!sandbox) throw gone();
    // Empty until Railway has published them all.
    if (!sandbox.domains?.length) throw new SandboxError("retryable", "Railway hasn’t published the sandbox’s addresses yet.", "no_domains", PROVIDER);
    const domain = str(sandbox.domains.find((d) => d.port === port)?.domain)?.replace(/^https:\/\//, "").replace(/\/$/, "");
    if (!domain) {
      throw new SandboxError("refused", `Railway opens ports only when a sandbox is made, and ${port} wasn’t one of them.`, "port_not_declared", PROVIDER);
    }
    if (!/^[a-z0-9.-]+$/i.test(domain)) throw odd("address");
    return `https://${domain}`;
  }

  // ── Commands ────────────────────────────────────────────────────────────

  private async shell(sandboxId: string): Promise<Shell> {
    const known = this.shells.get(sandboxId);
    if (known && known.until > Date.now()) return known;
    const place = placeOf(sandboxId);
    if (!place) throw gone();
    const reply = await this.post("/api/v1/shell-sessions", { environmentId: place.environmentId, instanceId: place.id, kind: "sandbox", scope: "shell" });
    const body = (reply.json ?? {}) as { token?: unknown; baseUrl?: unknown; expiresInSec?: unknown; error?: unknown };
    if (!reply.ok) {
      if (reply.status === 403) throw await this.denied(place.environmentId);
      if (reply.status === 404) throw gone();
      throw railwayError(reply, `http_${reply.status}`, str(body.error) ?? `Railway answered HTTP ${reply.status}.`);
    }
    const token = str(body.token);
    const base = gatewayBase(body.baseUrl);
    if (!token || !base) throw odd("command session");
    const seconds = typeof body.expiresInSec === "number" ? body.expiresInSec : 300;
    // Renewed before a request that waits a minute could outlast it.
    const shell = { token, base, until: Date.now() + Math.max(0, seconds - 75) * 1000 };
    this.shells.set(sandboxId, shell);
    return shell;
  }

  /** A gateway request, sent again after a hiccup: a named command never
   * starts twice, and the rest only read. */
  private async gateway(sandboxId: string, path: string, body?: unknown): Promise<ProviderReply> {
    for (let attempt = 1; ; attempt++) {
      const shell = await this.shell(sandboxId);
      let failure: SandboxError;
      let wait = attempt * 2;
      try {
        const reply = await providerFetch(
          { id: PROVIDER, name: "Railway" },
          this.doFetch,
          `${shell.base}/http/exec${path}`,
          {
            method: body === undefined ? "GET" : "POST",
            headers: { authorization: `Bearer ${shell.token}`, ...(body === undefined ? {} : { "content-type": "application/json" }) },
            ...(body === undefined ? {} : { body: JSON.stringify(body) })
          },
          // It holds a waiting request for 60 seconds, and boots a sleeping machine first.
          120_000
        );
        if (reply.ok) return reply;
        failure = gatewayError(reply);
        // A session token that ran out says nothing about the credential.
        if (reply.status === 401) this.shells.delete(sandboxId);
        wait = Math.max(wait, retryAfterOf(reply));
      } catch (e) {
        failure = e instanceof SandboxError ? e : new SandboxError("retryable", "Couldn’t reach Railway.", "network", PROVIDER);
      }
      if (failure.kind !== "retryable" || attempt === 4 || wait > 30) throw failure;
      await this.sleep(wait * 1000);
    }
  }

  /** Start the command that keeps the machine up. It ends at once when one
   * runs already. */
  private async awake(sandboxId: string, command: string): Promise<void> {
    await this.gateway(sandboxId, "", { command, sessionName: sessionName("awake") });
  }

  private async run(sandboxId: string, command: string, timeoutSeconds: number): Promise<ExecResult> {
    const name = sessionName("run");
    const deadline = Date.now() + (timeoutSeconds + 60) * 1000;
    const first = await this.gateway(sandboxId, "", { command, sessionName: name, wait: true, timeoutSec: timeoutSeconds, maxOutputBytes: MAX_OUTPUT });
    let done = (first.json ?? {}) as GatewayStatus;
    if (first.status !== 202) return { ...result(done), stdout: str(done.stdout) ?? "", stderr: str(done.stderr) ?? "" };
    while (done.running !== false) {
      if (Date.now() > deadline) return { exitCode: null, stdout: "", stderr: "", timedOut: true };
      const asked = Date.now();
      done = ((await this.gateway(sandboxId, `/${name}?wait=true`)).json ?? {}) as GatewayStatus;
      // It waits a minute itself; one that doesn't isn't asked in a loop.
      if (done.running !== false && Date.now() - asked < 5_000) await this.sleep(5_000);
    }
    return { ...result(done), ...output((await this.gateway(sandboxId, `/${name}/logs?fromSeq=0`)).text) };
  }

  /** Whose account it is and what it can start (`ProviderDefinition.verify`).
   * The workspace that already has Halterio's project, else the first. */
  async account(): Promise<VerifiedAccount> {
    const { email, workspaces: reached } = await this.who(VERIFY_TIMEOUT_MS);
    // A connection stays in the workspace it was made with.
    const workspaces = reached.filter((w) => !this.config.workspace || w.id === this.config.workspace);
    if (!workspaces.length) throw noWorkspace();
    let picked: { workspace: Workspace; projects: readonly Project[]; home?: string } | undefined;
    for (const workspace of workspaces.slice(0, 10)) {
      const projects = await this.projects(workspace.id, VERIFY_TIMEOUT_MS).catch((e: unknown) => {
        if (denies(e)) return undefined;
        throw e;
      });
      if (!projects) continue;
      const home = RailwayProvider.home(projects);
      if (home || !picked) picked = { workspace, projects, ...(home ? { home } : {}) };
      if (home) break;
    }
    if (!picked) throw noWorkspace();
    const { workspace, projects, home } = picked;
    const plan =
      workspace.plan ??
      (await this.graphql<{ plan?: string }>("workspace", "query ($id: String!) { workspace(workspaceId: $id) { plan } }", { id: workspace.id }, VERIFY_TIMEOUT_MS)).plan;
    const name = str(workspace.name);
    // The free plan has room for one project, and Halterio needs its own.
    const full = plan === "FREE" && !home && projects.length > 0;
    return {
      accountKey: workspace.id,
      account: email ? (name ? `${email} (${name})` : email) : (name ?? "Railway workspace"),
      capabilities: {
        ...RAILWAY_CAPABILITIES,
        sizes: railwaySizes(plan),
        ...(plan === "PRO" || plan === "HOBBY" ? {} : { pollSeconds: FREE_POLL_SECONDS })
      },
      ...(full
        ? { problem: { message: "Railway’s free plan has room for one project, and Halterio needs one of its own.", billingUrl: PLANS_URL } }
        : {}),
      context: { workspace: workspace.id, ...(home ? { environment: home } : {}) }
    };
  }
}

const noWorkspace = (): SandboxError =>
  new SandboxError("refused", "Halterio can’t reach a Railway workspace of yours. Connect Railway again and tick one.", "no_workspace", PROVIDER);
const forbidden = (): SandboxError =>
  new SandboxError(
    "refused",
    "Your Railway account may not do this in the workspace Halterio uses. You need to be a member of it who can make projects.",
    "forbidden",
    PROVIDER
  );

const MAX_OUTPUT = 1_048_576;

interface GatewayStatus {
  readonly running?: unknown;
  readonly exitCode?: unknown;
  readonly timedOut?: unknown;
  readonly stdout?: unknown;
  readonly stderr?: unknown;
}

/** -1 is a signal, null a machine that stopped first: no exit code. */
const result = (status: GatewayStatus): { exitCode: number | null; timedOut: boolean } => ({
  exitCode: typeof status.exitCode === "number" && status.exitCode >= 0 ? status.exitCode : null,
  timedOut: status.timedOut === true
});

const sessionName = (what: string): string => `halterio-${what}-${crypto.randomUUID()}`;

/** The gateway's address, https on Railway's own domain: a command and a
 * session token go nowhere else. */
const gatewayBase = (raw: unknown): string | undefined => {
  try {
    const url = new URL(str(raw) ?? "");
    return url.protocol === "https:" && url.hostname.endsWith(".railway.com") ? url.origin : undefined;
  } catch {
    return undefined;
  }
};

/** A command's log (one JSON record a line) as its two streams. */
const output = (log: string): { stdout: string; stderr: string } => {
  const streams = { stdout: "", stderr: "" };
  for (const line of log.split("\n")) {
    if (!line) continue;
    try {
      const record = JSON.parse(line) as { type?: unknown; data?: unknown };
      if ((record.type === "stdout" || record.type === "stderr") && typeof record.data === "string") streams[record.type] += record.data;
    } catch {
      // The last line of an answer that was cut off.
    }
  }
  return streams;
};

const gatewayError = (reply: ProviderReply): SandboxError => {
  const body = (reply.json ?? {}) as { error?: unknown; message?: unknown };
  const code = str(body.error) ?? `http_${reply.status}`;
  const message = providerWords(str(body.message) ?? `Railway answered HTTP ${reply.status}.`);
  const { status } = reply;
  // 404 is the command's record, not the machine: it went with a restart.
  if (status === 401 || status === 404 || status === 408 || status === 429 || status >= 500) return new SandboxError("retryable", message, code, PROVIDER);
  if (status === 403) return new SandboxError("refused", message, code, PROVIDER);
  return new SandboxError("fatal", message, code, PROVIDER);
};

export const railway: ProviderDefinition = {
  info: {
    id: PROVIDER,
    name: "Railway",
    uses: ["sandboxes"],
    connect: ["browser", "key"],
    about: "Linux machines for sandboxes that sleep when idle.",
    costNote: "You pay Railway for what a sandbox uses while it runs. Halterio needs a project of its own, and Railway’s free plan has room for one.",
    keyUrl: "https://railway.com/account/tokens",
    keyHint: "An account or workspace token. A project’s token doesn’t work.",
    billingUrl: "https://railway.com/workspace/usage"
  },
  capabilities: RAILWAY_CAPABILITIES,
  create: ({ credential, capabilities, context }) => new RailwayProvider({ token: credential.token, capabilities, ...context }),
  verify: (credential, _env, context) => new RailwayProvider({ token: credential.token, workspace: context?.workspace }).account()
};
