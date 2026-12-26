/**
 * An in-memory Daytona: the v2 API calls the adapter makes and a sandbox's
 * toolbox, answering as Daytona's OpenAPI files say. Strict where the real
 * one is: a body with an unknown lifecycle field, or a command on a sandbox
 * that doesn't run, is refused.
 */
import type { ProviderFetch } from "../../src/cloud/providers/http";

interface FakeKey {
  readonly org: string;
  readonly project: string;
  permissions: string[];
}

export interface FakeDaytonaSandbox {
  readonly id: string;
  readonly project: string;
  readonly body: Record<string, unknown>;
  status: string;
  error: string | null;
  timeoutSeconds: number;
  readonly ports: Set<number>;
}

interface FakeProcess {
  readonly id: string;
  readonly body: Record<string, unknown>;
  readonly exitCode: number;
  readonly reason: string;
  readonly frames: { channel: string; data: string }[];
  /** Waits that end with the command still running. */
  waits: number;
}

export interface FakeCall {
  readonly method: string;
  /** The path, with a sandbox's id as `{id}` and a process's as `{pid}`. */
  readonly path: string;
  readonly url: URL;
  readonly headers: Headers;
  readonly body: Record<string, unknown>;
}

export const TOOLBOX = "https://proxy.eu.daytona.test/toolbox";
const PAGE = 2;
const LIFECYCLE = new Set(["timeout_seconds", "on_timeout", "idle_expiry_seconds", "on_idle_timeout", "wake_on_request"]);

export const daytonaJson = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
export const daytonaFailure = (status: number, code: string, message = `${code} happened`): Response =>
  daytonaJson(status, { code, message, source: "DAYTONA_API", trace_id: "t" });

const json = daytonaJson;
const failure = daytonaFailure;

export class FakeDaytona {
  readonly keys = new Map<string, FakeKey>();
  readonly sandboxes = new Map<string, FakeDaytonaSandbox>();
  readonly processes: FakeProcess[] = [];
  readonly calls: FakeCall[] = [];
  limits: unknown = { sandbox_timeout: { max_seconds: 86_400, ceiling_seconds: 86_400 }, sandbox_resources: { max_cores: 16, max_memory_mib: 65_536 } };
  budgetExceededAt: string | null = null;
  /** Answers before the service does; a thrown error is a lost connection. */
  intercept: (call: FakeCall) => Response | undefined = () => undefined;
  /** What a command does. */
  answer: (command: string) => Partial<Omit<FakeProcess, "id" | "body">> = () => ({});
  private serial = 0;

  key(token: string, org: string, project: string, permissions = ["read:sandboxes", "write:sandboxes", "delete:sandboxes"]): this {
    this.keys.set(token, { org, project, permissions });
    return this;
  }

  readonly fetch: ProviderFetch = async (input, init) => {
    const url = new URL(input);
    const headers = new Headers(init?.headers);
    const body = init?.body ? (JSON.parse(init.body as string) as Record<string, unknown>) : {};
    const method = init?.method ?? "GET";
    const call = { method, path: url.pathname.replace(/sbx-\d+/, "{id}").replace(/proc-\d+/, "{pid}"), url, headers, body };
    this.calls.push(call);
    const early = this.intercept(call);
    if (early) return early;
    const key = this.keys.get(headers.get("authorization")?.replace("Bearer ", "") ?? "");
    if (!key) return failure(401, "UNAUTHORIZED", "unauthorized");
    const needs = url.pathname.startsWith("/api-keys")
      ? undefined
      : url.pathname.startsWith("/orgs")
        ? "read:limits"
        : url.pathname.startsWith("/usage")
          ? "read:spending"
          : method === "DELETE"
            ? "delete:sandboxes"
            : method === "GET" && !url.href.startsWith(TOOLBOX)
              ? "read:sandboxes"
              : "write:sandboxes";
    if (needs && !key.permissions.includes(needs)) return failure(403, "FORBIDDEN", "forbidden");
    return this.route(call, key);
  };

  private route({ method, path, url, body }: FakeCall, key: FakeKey): Response {
    if (path === "/api-keys/current") {
      return json(200, {
        id: "key-1",
        name: "Halterio",
        project_id: `${key.project}-id`,
        project_permissions: key.permissions,
        context: { org_id: `${key.org}-id`, org_name: key.org, project_name: key.project }
      });
    }
    if (path.startsWith("/orgs/")) return path === `/orgs/${key.org}-id/limits` ? json(200, this.limits) : failure(404, "NOT_FOUND");
    if (path === "/usage/budget") return json(200, { exceeded_at: this.budgetExceededAt, monthly_limit_cents: null });
    if (path === "/sandboxes" && method === "POST") return this.create(key, body);
    if (path === "/sandboxes/search") {
      const labels = Object.entries(JSON.parse(url.searchParams.get("labels") ?? "{}") as Record<string, string>);
      const found = [...this.sandboxes.values()].filter(
        ({ project, body: made }) =>
          project === key.project &&
          (made.name as string).startsWith(url.searchParams.get("name_prefix") ?? "") &&
          labels.every(([k, v]) => (made.labels as Record<string, string>)[k] === v)
      );
      return json(200, { sandboxes: found.map((s) => ({ id: s.id, name: s.body.name, status: s.status })), next_cursor: null });
    }

    const id = /sbx-\d+/.exec(url.pathname)?.[0] ?? "";
    const sandbox = this.sandboxes.get(id);
    if (!sandbox || sandbox.project !== key.project) return failure(404, "NOT_FOUND", "sandbox not found");
    const accepted = () => json(202, { id, status: sandbox.status });
    if (url.href.startsWith(`${TOOLBOX}/${id}/`)) return this.toolbox(method, path, url, sandbox, body);
    switch (`${method} ${path}`) {
      case "GET /sandboxes/{id}": {
        const { status, error } = sandbox;
        // Time passes between two reads.
        if (status === "pending") sandbox.status = "booting";
        if (status === "booting") sandbox.status = "running";
        if (status === "stopping") sandbox.status = "stopped";
        return json(200, { id, status, error, toolbox_proxy_url: TOOLBOX, persistent: sandbox.body.persistent });
      }
      case "POST /sandboxes/{id}/stop":
        if (sandbox.status !== "running") return failure(409, "CONFLICT", `cannot stop a ${sandbox.status} sandbox`);
        sandbox.status = "stopping";
        return accepted();
      case "POST /sandboxes/{id}/start":
        if (sandbox.status !== "stopped" && sandbox.status !== "paused") return failure(409, "CONFLICT", `cannot start a ${sandbox.status} sandbox`);
        sandbox.status = "booting";
        return accepted();
      case "PATCH /sandboxes/{id}/lifecycle-policy":
        if (Object.keys(body).some((k) => !LIFECYCLE.has(k))) return failure(400, "BAD_REQUEST");
        if (sandbox.status === "deleted") return failure(409, "CONFLICT", "the sandbox is deleted");
        sandbox.timeoutSeconds = body.timeout_seconds as number;
        return json(200, { id, lifecycle_policy: { timeout_seconds: sandbox.timeoutSeconds } });
      case "DELETE /sandboxes/{id}":
        if (sandbox.status === "deleted") return failure(404, "NOT_FOUND", "sandbox not found");
        sandbox.status = "deleted";
        return accepted();
    }
    const port = /^\/sandboxes\/\{id\}\/ports\/(\d+)$/.exec(path)?.[1];
    if (port && method === "PUT") {
      const known = sandbox.ports.has(Number(port));
      sandbox.ports.add(Number(port));
      return json(known ? 200 : 201, { port: Number(port), public: body.public, url: `https://${port}-uuid-of-${id}.preview.daytona.test/` });
    }
    return failure(404, "NOT_FOUND", `no route ${method} ${path}`);
  }

  private create(key: FakeKey, body: Record<string, unknown>): Response {
    const policy = body.lifecycle_policy as Record<string, unknown>;
    if (Object.keys(policy).some((k) => !LIFECYCLE.has(k))) return failure(400, "BAD_REQUEST");
    const earlier = [...this.sandboxes.values()].find(
      (s) => s.project === key.project && s.body.idempotency_key === body.idempotency_key && s.status !== "deleted"
    );
    if (earlier) {
      if (JSON.stringify(earlier.body) !== JSON.stringify(body)) return failure(409, "IDEMPOTENCY_KEY_REUSED");
      return json(202, { id: earlier.id, status: earlier.status, access_token: null });
    }
    const id = `sbx-${++this.serial}`;
    this.sandboxes.set(id, {
      id,
      project: key.project,
      body,
      status: "pending",
      error: null,
      timeoutSeconds: policy.timeout_seconds as number,
      ports: new Set()
    });
    return json(202, { id, status: "pending", access_token: "once-only", toolbox_proxy_url: TOOLBOX });
  }

  private toolbox(method: string, path: string, url: URL, sandbox: FakeDaytonaSandbox, body: Record<string, unknown>): Response {
    if (sandbox.status !== "running") return failure(409, "SANDBOX_NOT_RUNNING");
    const page = (process: FakeProcess, from: number) => ({
      frames: process.frames.slice(from, from + PAGE).map((frame, i) => ({ ...frame, cursor: String(from + i + 1), timestamp: 0 })),
      nextCursor: String(Math.min(from + PAGE, process.frames.length)),
      truncatedHead: false,
      eof: from + PAGE >= process.frames.length
    });
    const view = (process: FakeProcess) =>
      process.waits > 0
        ? { id: process.id, kind: "exec", state: "running", truncatedHead: false }
        : { id: process.id, kind: "exec", state: "terminal", exitCode: process.exitCode, reason: process.reason, truncatedHead: false };
    if (method === "POST") {
      const process = {
        id: `proc-${++this.serial}`,
        body,
        exitCode: 0,
        reason: "exited",
        frames: [],
        waits: 0,
        ...this.answer(body.shellCommand as string)
      };
      this.processes.push(process);
      return json(201, { ...view(process), ...(url.searchParams.get("logs") ? { logs: page(process, 0) } : {}) });
    }
    const process = this.processes.find((p) => url.pathname.includes(`/${p.id}`));
    if (!process) return failure(404, "PROCESS_NOT_FOUND");
    if (path.endsWith("/logs")) return json(200, page(process, Number(url.searchParams.get("cursor") ?? 0)));
    if (path.endsWith("/wait")) {
      process.waits--;
      return json(200, process.waits > 0 ? { id: process.id, reason: "timed_out" } : { id: process.id, reason: process.reason, exitCode: process.exitCode });
    }
    return json(200, view(process));
  }
}
